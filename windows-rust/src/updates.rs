//! Only the application can request installation. Here we check the public
//! release, stage bytes, and lock the verified file across the caller's spawn.
use crate::{net, storage::Result, tasks};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
use url::Url;

mod files;
pub use files::Verified;

const LATEST: &str = "/repos/tmkanchaveli/Kinno-Desktop/releases/latest";
const BASE: &str = "https://github.com/tmkanchaveli/Kinno-Desktop/releases/download";
#[cfg(target_os = "macos")]
const MAX_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(windows)]
const MAX_BYTES: u64 = 128 * 1024 * 1024;
#[cfg(target_os = "macos")]
const INVALID: &str = "Kinno couldn't verify the Mac release. Try again later.";
#[cfg(windows)]
const INVALID: &str = "Kinno couldn't verify the Windows release. Try again later.";
const DOWNLOAD: &str = "The update download is incomplete or has changed. Try again.";
const REVIEW: &str = "Installation is unavailable in review mode.";

#[derive(Clone)]
pub struct Release {
    // The trailer helper has a compile-time pin and cannot be supplied by
    // the release feed. Share only the bounded download and locked file I/O.
    trailer: bool,
    version: String,
    size: u64,
    digest: String,
    fixture: Option<u16>,
}

#[derive(Clone)]
pub struct Ready {
    release: Release,
    root: PathBuf,
}
impl Ready {
    pub fn version(&self) -> &str {
        self.release.version()
    }
    pub fn review_only(&self) -> bool {
        self.release.fixture.is_some()
    }
    /// Recheck the staged file on a worker immediately before handing it
    /// to the native installer or disk-image opener.
    pub fn verify(&self, alive: &AtomicBool) -> Result<Verified> {
        tasks::check(alive)?;
        if net::isolated() || self.review_only() {
            return Err(REVIEW.into());
        }
        files::verify(self, alive)
    }
}

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}
fn triplet(raw: &str) -> Result<[u32; 3]> {
    let mut parts = raw.split('.');
    let mut result = [0; 3];
    for value in &mut result {
        let item = parts.next().ok_or(INVALID)?;
        if item.is_empty()
            || item.len() > 1 && item.starts_with('0')
            || !item.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(INVALID.into());
        }
        *value = item.parse().map_err(|_| INVALID)?;
    }
    if parts.next().is_some() {
        return Err(INVALID.into());
    }
    Ok(result)
}
#[cfg(any(test, target_os = "macos"))]
fn mac_filename(version: &str, arch: &str) -> String {
    format!("Kinno-{version}-macOS-{arch}.dmg")
}
#[cfg(target_os = "macos")]
fn filename(version: &str) -> String {
    mac_filename(version, if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" })
}
#[cfg(windows)]
fn filename(version: &str) -> String {
    format!("Kinno-{version}-Windows-x64-Setup.exe")
}
fn canonical(version: &str) -> String {
    format!("{BASE}/v{version}/{}", filename(version))
}
fn parse(bytes: &[u8], current: &str, fixture: Option<u16>) -> Result<Option<Release>> {
    let latest: Latest = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if latest.draft || latest.prerelease {
        return Err(INVALID.into());
    }
    let version = latest.tag_name.strip_prefix('v').ok_or(INVALID)?;
    if triplet(version)? <= triplet(current)? {
        return Ok(None);
    }
    let name = filename(version);
    let mut matches = latest.assets.into_iter().filter(|a| a.name == name);
    #[cfg(target_os = "macos")]
    let Some(asset) = matches.next() else { return Ok(None) };
    #[cfg(windows)]
    let asset = matches.next().ok_or(INVALID)?;
    if matches.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != canonical(version)
        || !(1..=MAX_BYTES).contains(&asset.size)
    {
        return Err(INVALID.into());
    }
    let digest = asset
        .digest
        .as_deref()
        .and_then(|v| v.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(INVALID)?;
    Ok(Some(Release {
        trailer: false,
        version: version.into(),
        size: asset.size,
        digest: digest.to_ascii_lowercase(),
        fixture,
    }))
}

fn environment() -> Result<Option<u16>> {
    if !net::isolated() {
        return Ok(None);
    }
    let port = std::env::var("KINNO_UPDATE_FIXTURE")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| *n >= 1024)
        .ok_or(REVIEW)?;
    Ok(Some(port))
}
// An update never needs cookies, a provider's configured proxy, account
// headers or automatic redirects. Use a dedicated client on the shared pool.
fn client(seconds: u64) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .timeout_connect(Some(Duration::from_secs(6)))
            .timeout_per_read(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(seconds)))
            .user_agent(crate::net::USER_AGENT)
            .build(),
    )
}
pub fn check(_: &ureq::Agent, alive: &AtomicBool) -> Result<Option<Release>> {
    probe(environment()?, alive)
}
fn probe(fixture: Option<u16>, alive: &AtomicBool) -> Result<Option<Release>> {
    tasks::check(alive)?;
    let origin = fixture.map_or_else(
        || "https://api.github.com".to_string(),
        |port| format!("http://127.0.0.1:{port}"),
    );
    let url = net::endpoint(&format!("{origin}{LATEST}"))?;
    let mut response = client(14)
        .get(url.as_str())
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(net::failure)?;
    if response.status().as_u16() != 200 {
        return Err(INVALID.into());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(|_| INVALID)?;
    tasks::check(alive)?;
    parse(&bytes, env!("CARGO_PKG_VERSION"), fixture)
}
impl Release {
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn download(&self, root: &Path, alive: &AtomicBool) -> Result<Ready> {
        if self.fixture != environment()? {
            return Err(REVIEW.into());
        }
        files::stage(self, root, alive)
    }
    fn source(&self) -> String {
        if self.trailer {
            format!(
                "https://github.com/yt-dlp/yt-dlp/releases/download/{}/{}",
                self.version, TRAILER_ASSET
            )
        } else {
            canonical(&self.version)
        }
    }
    fn redirect(&self, raw: &str) -> Result<Url> {
        if self.fixture.is_some()
            || raw.len() > 8192
            || raw.contains('\\')
            || raw.chars().any(char::is_control)
            || !(raw.starts_with("https://release-assets.githubusercontent.com/")
                || raw == self.source())
        {
            return Err(INVALID.into());
        }
        let url = net::endpoint(raw)?;
        if url.scheme() != "https"
            || url.port().is_some()
            || !matches!(
                url.host_str(),
                Some("github.com" | "release-assets.githubusercontent.com")
            )
        {
            return Err(INVALID.into());
        }
        Ok(url)
    }
    fn stream(&self, alive: &AtomicBool) -> Result<impl std::io::Read> {
        let public = self.source();
        let mut url = net::endpoint(&self.fixture.map_or_else(
            || public.clone(),
            |port| public.replacen("https://github.com", &format!("http://127.0.0.1:{port}"), 1),
        ))?;
        let agent = client(120);
        for hop in 0..=2 {
            tasks::check(alive)?;
            let response = agent
                .get(url.as_str())
                .header("Accept-Encoding", "identity")
                .call()
                .map_err(net::failure)?;
            match response.status().as_u16() {
                301 | 302 | 303 | 307 | 308 if hop < 2 => {
                    let location = response
                        .headers()
                        .get("location")
                        .and_then(|h| h.to_str().ok())
                        .ok_or(INVALID)?;
                    url = self.redirect(location)?;
                }
                200 => {
                    if let Some(raw) = response.headers().get("content-length")
                        && raw.to_str().ok().and_then(|s| s.parse::<u64>().ok()) != Some(self.size)
                    {
                        return Err(DOWNLOAD.into());
                    }
                    return Ok(response.into_body().into_reader());
                }
                _ => return Err(DOWNLOAD.into()),
            }
        }
        Err(DOWNLOAD.into())
    }
}
#[cfg(windows)]
const TRAILER_ASSET: &str = "yt-dlp.exe";
#[cfg(target_os = "macos")]
const TRAILER_ASSET: &str = "yt-dlp_macos";
#[cfg(target_os = "macos")]
const HELPER: &str = "yt-dlp-2026.12.12-macos";
#[cfg(windows)]
const HELPER: &str = "yt-dlp-2026.12.12.exe";
pub fn trailer_cached(root: &Path) -> bool {
    root.join("updates").join(HELPER).is_file()
}
/// A fixed public binary, used only after the user requests YouTube playback.
/// Neither a provider nor an update response can choose this program.
pub fn trailer_helper(root: &Path, install: bool, alive: &AtomicBool) -> Result<Verified> {
    if net::isolated() {
        return Err(REVIEW.into());
    }
    let release = Release {
        trailer: true,
        version: "2026.12.12".into(),
        #[cfg(target_os = "macos")]
        size: 37_929_376,
        #[cfg(target_os = "macos")]
        digest: "1f5896e8d8f6a29c97ce1b9831923284cbe852d086a52b9d7286065e5bbed619".into(),
        #[cfg(windows)]
        size: 23_676_803,
        #[cfg(windows)]
        digest: "4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6".into(),
        fixture: None,
    };
    if install {
        release.download(root, alive)?.verify(alive)
    } else {
        Ready {
            release,
            root: root.to_owned(),
        }
        .verify(alive)
    }
}

#[cfg(all(test, windows))]
mod tests;
#[test]
fn mac_release_names_distinguish_each_architecture() {
    for arch in ["arm64", "x86_64"] {
        assert_eq!(mac_filename("1.2.0", arch), format!("Kinno-1.2.0-macOS-{arch}.dmg"));
    }
}
#[cfg(all(test, target_os = "macos"))]
#[test]
fn only_a_matching_mac_disk_image_is_an_update() {
    let asset = |name: &str| serde_json::json!({
        "tag_name":"v2.0.0", "draft":false, "prerelease":false, "assets":[{
            "name":name, "state":"uploaded","size":1024,"digest":format!("sha256:{}", "d".repeat(64)),
            "browser_download_url":format!("{BASE}/v2.0.0/{name}")
        }]
    }).to_string();
    let current = filename("2.0.0");
    let other = mac_filename("2.0.0", if cfg!(target_arch="aarch64") {"x86_64"} else {"arm64"});
    for name in ["Kinno-2.0.0-Windows-x64-Setup.exe", other.as_str()] {
        assert!(parse(asset(name).as_bytes(), "1.2.0", None).unwrap().is_none());
    }
    assert!(parse(asset(&current).as_bytes(), "1.2.0", None).unwrap().is_some());
}
