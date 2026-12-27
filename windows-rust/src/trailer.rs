//! A trailer is a transient media request. All playback remains native. Only
//! the public video ID is passed to the optional, hash-pinned URL resolver.
use eframe::egui::Context;
use kinno_windows::{
    net,
    storage::Result,
    tasks::{self, Pool, Ticket},
    updates,
};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const FAILED: &str = "This trailer couldn't open in Kinno.";
const HELPER_FAILED: &str = "Couldn't check the YouTube helper.";
pub fn youtube(raw: &str) -> Option<String> {
    let url = crate::platform::external(raw).ok()?;
    if url.port().is_some() {
        return None;
    }
    let mut ids = url.query_pairs().filter(|(k, _)| k == "v");
    let id = match (url.host_str()?, url.path()) {
        ("www.youtube.com" | "youtube.com" | "m.youtube.com", "/watch") => {
            let id = ids.next()?.1.into_owned();
            if ids.next().is_some() {
                return None;
            }
            id
        }
        ("youtu.be", path) => path.strip_prefix('/')?.to_owned(),
        ("www.youtube.com" | "www.youtube-nocookie.com", path) => {
            path.strip_prefix("/embed/")?.to_owned()
        }
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(id)
}
fn media(bytes: &[u8]) -> Result<String> {
    let row = std::str::from_utf8(bytes).map_err(|_| FAILED)?.trim();
    let url = net::endpoint(row).map_err(|_| FAILED)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url
            .host_str()
            .is_some_and(|host| host.ends_with(".googlevideo.com"))
        || !(url.path().starts_with("/api/manifest/hls") || url.path() == "/videoplayback")
    {
        return Err(FAILED.into());
    }
    Ok(url.to_string())
}
pub struct Stream {
    pub id: String,
    pub video: String,
    pub audio: Option<String>,
}
fn streams(id: &str, bytes: &[u8]) -> Result<Stream> {
    let output = std::str::from_utf8(bytes).map_err(|_| FAILED)?;
    let mut lines = output.lines();
    let video = media(lines.next().ok_or(FAILED)?.as_bytes())?;
    let audio = lines.next().map(|s| media(s.as_bytes())).transpose()?;
    if lines.next().is_some()
        || audio
            .as_deref()
            .is_some_and(|s| s == video || s.contains(';'))
    {
        return Err(FAILED.into());
    }
    Ok(Stream { id: id.into(), video, audio })
}
pub(crate) fn resolve(root: &Path, id: &str, install: bool, alive: &AtomicBool) -> Result<Stream> {
    let helper = updates::trailer_helper(root, install, alive).map_err(|_| HELPER_FAILED)?;
    tasks::check(alive)?;
    let mut cmd = Command::new(helper.path());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    cmd.current_dir(helper.path().parent().ok_or(FAILED)?)
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped())
        .args(["--ignore-config","--no-plugin-dirs","--no-cache-dir","--no-playlist","--no-js-runtimes",
            "--no-remote-components","--no-warnings","--socket-timeout","6","--retries","0","--extractor-retries","0",
            "--check-formats","--simulate","-f","bv[protocol=https][ext=mp4][vcodec^=avc1][height<=1080]+ba[protocol=https][ext=m4a]/b[protocol=https][height<=1080]",
            "--get-url","--"])
        .arg(format!("https://www.youtube.com/watch?v={id}"));
    let mut child = cmd.spawn().map_err(|_| FAILED)?;
    let pipe = child.stdout.take().ok_or(FAILED)?;
    let read = std::thread::spawn(move || {
        let mut bytes = vec![];
        pipe.take(8193).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= 8192).then_some(bytes)
    });
    let start = Instant::now();
    loop {
        if tasks::check(alive).is_err() || start.elapsed() > Duration::from_secs(22) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Trailer request timed out.".into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(60)),
            _ => return Err(FAILED.into()),
        }
    }
    streams(id, &read.join().ok().flatten().ok_or(FAILED)?)
}

#[derive(Default)]
pub struct Trailer {
    pending: Option<Ticket<Stream>>,
    pub error: Option<String>,
    pub enable: bool,
}
impl Trailer {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn open(&mut self, ctx: &Context, pool: &Pool, root: &Path, url: &str, confirmed: bool) {
        if self.busy() {
            return;
        }
        *self = Self::default();
        let Some(id) = youtube(url) else { return };
        if !confirmed && !updates::trailer_cached(root) {
            self.enable = true;
            return;
        }
        let root = root.to_path_buf();
        self.pending =
            Some(pool.submit(ctx, move |_, alive| resolve(&root, &id, confirmed, alive)));
    }
    pub fn take(&mut self) -> Option<Stream> {
        match Ticket::take(&mut self.pending)? {
            Ok(url) => Some(url),
            Err(error) => {
                self.enable = error == HELPER_FAILED;
                self.error = Some(error);
                kinno_windows::focus::request(if self.enable {
                    "play-trailer"
                } else {
                    "cancel-handoff"
                });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_public_ids_and_single_media_urls() {
        for base in [
            "https://youtu.be/",
            "https://www.youtube.com/watch?v=",
            "https://www.youtube-nocookie.com/embed/",
        ] {
            assert_eq!(
                youtube(&format!("{base}abc123_DEF-")).as_deref(),
                Some("abc123_DEF-")
            );
        }
        for bad in [
            "https://youtu.be/abc123_DEF-/a",
            "https://youtube.com.evil.invalid/watch?v=abc123_DEF-",
            "https://www.youtube.com/watch?v=abc123_DEF-&v=01234567890",
            "https://youtu.be/xx",
            "https://user@youtu.be/abc123_DEF-",
        ] {
            assert!(youtube(bad).is_none());
        }
        assert!(
            media(b"https://manifest.googlevideo.com/api/manifest/hls_playlist/example\n").is_ok()
        );
        assert!(media(b"https://video.googlevideo.com/videoplayback?a=b").is_ok());
        for bad in [
            "file:///test",
            "https://notgooglevideo.com/videoplayback",
            "https://x.googlevideo.com/videoplayback\nhttps://x.googlevideo.com/videoplayback",
            "http://video.googlevideo.com/videoplayback",
            "https://x.googlevideo.com:123/videoplayback",
        ] {
            assert!(media(bad.as_bytes()).is_err());
        }
    }
    #[test]
    #[ignore = "uses the public trailer and a dedicated ephemeral helper directory"]
    fn public_trailer() {
        let scratch = tempfile::tempdir().unwrap();
        let alive = AtomicBool::new(true);
        let pair = resolve(scratch.path(), "Way9Dexny3w", true, &alive).unwrap();
        assert!(updates::trailer_cached(scratch.path()));
        assert!(updates::trailer_helper(scratch.path(), false, &alive).is_ok());
        for (uri, mime) in [(pair.video, "video/"), (pair.audio.unwrap(), "audio/")] {
            let res = net::client(12)
                .get(uri)
                .header("Range", "bytes=0-511")
                .call()
                .map_err(|_| "media probe did not succeed")
                .expect("public stream");
            assert_eq!(res.status().as_u16(), 206);
            assert!(
                res.headers()
                    .get("content-type")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(mime)
            );
        }
    }
}
