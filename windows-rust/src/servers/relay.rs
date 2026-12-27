//! One short-lived, loopback-only reader per negotiated edition. libmpv
//! receives neither the upstream credentials nor ambient request headers.
//! A local request can select only a route registered by the negotiation
//! or by a same-item HLS playlist. There is no user-supplied upstream URL.
use super::*;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::Duration,
};
const INVALID: &str = "The server did not return a safe link for this edition.";
const UNAVAILABLE: &str = "Could not open the local media reader.";
const MAX_PLAYLIST: usize = 2 * 1024 * 1024;
const MAX_ROUTES: usize = 32_768;
const MAX_WORKERS: usize = 8;

/// Shared by just this explicit playback and any restarts of the same edition.
/// A fresh selection obtains a new grant. Neither reporting nor the local
/// reader can keep a retired viewer alive.
#[derive(Clone, Default)]
pub(super) struct Access {
    viewer: Option<std::sync::Weak<()>>,
    revoked: Arc<AtomicBool>,
}
impl Access {
    pub(super) fn for_profile(profile: &Profile) -> Self {
        Self {
            viewer: Some(Arc::downgrade(&profile.viewer_lifetime)),
            ..Default::default()
        }
    }
    pub(super) fn matches(&self, profile: &Profile) -> bool {
        self.viewer
            .as_ref()
            .is_none_or(|v| v.ptr_eq(&Arc::downgrade(&profile.viewer_lifetime)))
    }
    pub(super) fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    pub(super) fn revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
            || self.viewer.as_ref().is_some_and(|v| v.strong_count() == 0)
    }
    pub(super) fn check(&self) -> Result<()> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(EXPIRED.into());
        }
        if self.viewer.as_ref().is_some_and(|v| v.strong_count() == 0) {
            return Err(REMOVED.into());
        }
        Ok(())
    }
}

pub(super) struct Scope {
    server: Connection,
    item: String,
    edition: String,
    session: String,
}
impl Scope {
    pub fn new(server: &Connection, item: &str, edition: &str, session: &str) -> Self {
        Self {
            server: server.clone(),
            item: item.to_owned(),
            edition: edition.to_owned(),
            session: session.to_owned(),
        }
    }
    pub fn resolve(&self, raw: &str, parent: Option<&Url>) -> Result<Url> {
        if raw.is_empty()
            || raw.len() > 8192
            || raw.contains(['\\', '#'])
            || raw.starts_with("//")
            || raw.chars().any(char::is_control)
        {
            return Err(INVALID.into());
        }
        let root = net::endpoint(&self.server.root())?;
        let base = root.path().trim_end_matches('/');
        let mut url = if let Some(relative) = raw.strip_prefix('/') {
            if raw.starts_with(&format!("{base}/")) {
                root.join(raw)
            } else {
                let route = if self.server.emby() {
                    relative.strip_prefix("emby/").unwrap_or(relative)
                } else {
                    relative
                };
                root.join(&format!("{base}/{route}"))
            }
        } else if let Some(parent) = parent {
            parent.join(raw)
        } else {
            Url::parse(raw)
        }
        .map_err(|_| INVALID)?;
        if url.origin() != root.origin()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(INVALID.into());
        }
        let path = url
            .path()
            .strip_prefix(&format!("{base}/"))
            .ok_or(INVALID)?;
        let mut parts = path.split('/');
        let videos = parts.next().ok_or(INVALID)?;
        let item = parts.next().ok_or(INVALID)?;
        let tail = parts.collect::<Vec<_>>();
        let same = |part: &str, original: &str| part == original || part == segment(original);
        if !videos.eq_ignore_ascii_case("videos")
            || !same(item, &self.item)
            || tail.is_empty()
            || tail.iter().any(|s| {
                s.is_empty()
                    || s.len() > 512
                    || s.contains('%') && !same(s, &self.edition)
                    || s.contains(['\\', '?', '#', '@'])
                    || s.contains(&self.server.token)
            })
        {
            return Err(INVALID.into());
        }
        let leaf = tail.last().ok_or(INVALID)?.to_ascii_lowercase();
        let hls = tail[0].to_ascii_lowercase();
        let playlist = leaf.ends_with(".m3u8") || leaf.ends_with(".m3u");
        let stream = leaf == "stream" || leaf.starts_with("stream.");
        let segment = parent.is_some()
            && [
                ".ts", ".m4s", ".mp4", ".aac", ".vtt", ".webvtt", ".mp3", ".ac3",
            ]
            .iter()
            .any(|s| leaf.ends_with(s));
        let main = tail.len() == 1 && (stream || playlist || segment);
        let part = matches!(hls.as_str(), "hls" | "hls1" | "hls2") && (playlist || segment);
        let subtitle = tail.len() >= 4
            && same(tail[0], &self.edition)
            && tail[1].eq_ignore_ascii_case("subtitles")
            && tail[2].parse::<u32>().is_ok()
            && stream;
        if !(main || part || subtitle) {
            return Err(INVALID.into());
        }
        let mut query = Vec::new();
        let mut unique = BTreeSet::new();
        for (key, value) in url.query_pairs() {
            let key_lc = key.to_ascii_lowercase();
            if matches!(
                key_lc.as_str(),
                "api_key"
                    | "apikey"
                    | "token"
                    | "access_token"
                    | "x-emby-token"
                    | "x-mediabrowser-token"
                    | "authorization"
            ) {
                continue;
            }
            // The playlist may omit identity parameters on relative links.
            // If supplied, they must still name this one negotiated session.
            let expected = match key_lc.as_str() {
                "mediasourceid" => Some(&self.edition),
                "playsessionid" => Some(&self.session),
                "itemid" => Some(&self.item),
                "userid" => Some(&self.server.remote_user_id),
                "serverid" => Some(&self.server.remote_server_id),
                "deviceid" => Some(&self.server.device),
                _ => None,
            };
            if (expected.is_some()
                || matches!(key_lc.as_str(), "audiostreamindex" | "subtitlestreamindex"))
                && !unique.insert(key_lc.clone())
            {
                return Err(INVALID.into());
            }
            if query.len() >= 128
                || key.len() > 128
                || value.len() > 4096
                || !self.server.safe_label(&value)
                || !self.server.safe_label(&key)
                || expected.is_some_and(|expected| value.as_ref() != expected)
            {
                return Err(INVALID.into());
            }
            query.push((key.into_owned(), value.into_owned()));
        }
        url.set_query(None);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        self.server.check_origin(&url)?;
        net::endpoint(url.as_str())
    }
}

#[derive(Default)]
struct Routes {
    routes: Vec<Url>,
    keys: HashMap<Url, usize>,
    bytes: usize,
}
struct Session {
    scope: Scope,
    access: Access,
    agent: ureq::Agent,
    host: String,
    prefix: String,
    routes: Mutex<Routes>,
    alive: AtomicBool,
    clients: Mutex<HashMap<SocketAddr, TcpStream>>,
}

pub(super) struct Reader {
    state: Arc<Session>,
    thread: thread::Thread,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.state.alive.store(false, Ordering::Release);
        self.thread.unpark()
    }
}
impl Reader {
    pub fn open(
        scope: Scope,
        url: Url,
        subs: Vec<Url>,
        access: Access,
    ) -> Result<(Self, String, Vec<String>)> {
        let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| UNAVAILABLE)?;
        socket.set_nonblocking(true).map_err(|_| UNAVAILABLE)?;
        let host = socket.local_addr().map_err(|_| UNAVAILABLE)?.to_string();
        let prefix = format!("/{}/", crate::sets::uid()?);
        let timeout = Some(Duration::from_secs(10));
        // A full direct-play response may run much longer than an API call.
        // Limit each blocking operation without imposing a movie-length timer.
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_resolve(timeout)
                .timeout_connect(timeout)
                .timeout_send_request(timeout)
                .timeout_recv_response(timeout)
                .timeout_per_read(timeout)
                .timeout_per_write(timeout)
                .max_redirects(0)
                .http_status_as_error(false)
                .user_agent(crate::net::USER_AGENT)
                .build(),
        );
        let state = Arc::new(Session {
            scope,
            access,
            agent,
            host,
            prefix,
            routes: Mutex::default(),
            alive: AtomicBool::new(true),
            clients: Mutex::default(),
        });
        let uri = state.register(url)?;
        let subtitles = subs
            .into_iter()
            .map(|url| state.register(url))
            .collect::<Result<Vec<_>>>()?;
        let worker = state.clone();
        let handle = thread::Builder::new()
            .name("server-reader".into())
            .spawn(move || worker.listen(socket))
            .map_err(|_| UNAVAILABLE)?;
        Ok((
            Self {
                state,
                thread: handle.thread().clone(),
            },
            uri,
            subtitles,
        ))
    }
}
fn extension(url: &Url) -> &str {
    url.path()
        .rsplit('/')
        .next()
        .and_then(|s| s.rsplit_once('.'))
        .map(|(_, ext)| ext)
        .filter(|s| s.len() <= 8 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("bin")
}
fn is_playlist(url: &Url) -> bool {
    ["m3u", "m3u8"]
        .iter()
        .any(|s| extension(url).eq_ignore_ascii_case(s))
}
struct Permit(Arc<Session>, SocketAddr);
impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut sockets) = self.0.clients.lock() {
            sockets.remove(&self.1);
        }
    }
}
impl Session {
    fn register(&self, url: Url) -> Result<String> {
        let mut map = self.routes.lock().map_err(|_| INVALID)?;
        let i = if let Some(i) = map.keys.get(&url) {
            *i
        } else {
            let i = map.routes.len();
            if i >= MAX_ROUTES || map.bytes + url.as_str().len() > 16 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            map.bytes += url.as_str().len();
            map.keys.insert(url.clone(), i);
            map.routes.push(url);
            i
        };
        Ok(format!(
            "http://{}{}{}.{}",
            self.host,
            self.prefix,
            i,
            extension(&map.routes[i])
        ))
    }
    fn route(&self, path: &str) -> Option<Url> {
        let (id, ext) = path.strip_prefix(&self.prefix)?.split_once('.')?;
        let map = self.routes.lock().ok()?;
        let url = map.routes.get(id.parse::<usize>().ok()?)?;
        (extension(url) == ext).then(|| url.clone())
    }
    fn listen(self: Arc<Self>, listener: TcpListener) {
        while self.alive.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((socket, peer)) => {
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    let Ok(mut sockets) = self.clients.lock() else {
                        break;
                    };
                    if sockets.len() >= MAX_WORKERS {
                        continue;
                    }
                    let Ok(cancel) = socket.try_clone() else {
                        continue;
                    };
                    sockets.insert(peer, cancel);
                    drop(sockets);
                    let permit = Permit(self.clone(), peer);
                    let _ = thread::Builder::new()
                        .name("server-media-request".into())
                        .spawn(move || {
                            permit.0.serve(socket);
                        });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::park_timeout(Duration::from_millis(15))
                }
                Err(_) => break,
            }
        }
        // Relinquish all accepted player sockets on the listener thread. The
        // caller dropping its session never waits for a blocked network read.
        if let Ok(mut clients) = self.clients.lock() {
            for (_, client) in clients.drain() {
                let _ = client.shutdown(Shutdown::Both);
            }
        }
    }
    fn serve(&self, mut socket: TcpStream) {
        let timeout = Some(Duration::from_secs(5));
        if socket.set_nonblocking(false).is_err()
            || socket.set_write_timeout(timeout).is_err()
            || socket.set_read_timeout(timeout).is_err()
        {
            return;
        }
        let mut started = false;
        if self.send(&mut socket, &mut started).is_err() && !started {
            let _ = socket.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        let _ = socket.shutdown(Shutdown::Both);
    }
    fn request(&self, socket: &mut TcpStream) -> Option<(Url, bool, Option<String>)> {
        let mut lines = BufReader::new(socket.take(16 * 1024)).lines();
        let first = lines.next()?.ok()?;
        let mut fields = first.split_ascii_whitespace();
        let head = match fields.next()? {
            "HEAD" => true,
            "GET" => false,
            _ => return None,
        };
        let url = self.route(fields.next()?)?;
        if !matches!(fields.next()?, "HTTP/1.0" | "HTTP/1.1") || fields.next().is_some() {
            return None;
        }
        let mut host = false;
        let mut range = None;
        for line in lines {
            let line = line.ok()?;
            if line.is_empty() {
                return host.then_some((url, head, range));
            }
            let (key, value) = line.split_once(':')?;
            let value = value.trim();
            match key.to_ascii_lowercase().as_str() {
                "host" if !host && value == self.host => host = true,
                "range" if range.is_none() && valid_range(value) => range = Some(value.to_owned()),
                "host" | "range" | "cookie" | "authorization" | "origin" | "referer"
                | "transfer-encoding" | "content-length" => return None,
                _ => {}
            }
        }
        None
    }
    fn send(&self, socket: &mut TcpStream, started: &mut bool) -> Result<()> {
        let (url, head, range) = self.request(socket).ok_or(INVALID)?;
        let playlist = is_playlist(&url);
        let (key, value) = self.scope.server.auth()?;
        crate::tasks::check(&self.alive)?;
        self.access.check()?;
        let mut request = if head && !playlist {
            self.agent.head(url.as_str())
        } else {
            self.agent.get(url.as_str())
        }
        .header(key, value)
        .header("Accept-Encoding", "identity");
        if !playlist && let Some(range) = &range {
            request = request.header("Range", range.as_str())
        }
        let mut response = request.call().map_err(net::failure)?;
        crate::tasks::check(&self.alive)?;
        let status = response.status().as_u16();
        if status == 401
            || (status == 403 && !url.path().to_ascii_lowercase().contains("/subtitles/"))
        {
            self.access.revoke();
            return Err(INVALID.into());
        }
        if !matches!(status, 200 | 206) {
            return Err(INVALID.into());
        }
        let header = |key: &str| response.headers().get(key).and_then(|h| h.to_str().ok());
        let content_type = header("content-type")
            .unwrap_or("application/octet-stream")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if content_type.len() > 100
            || !content_type
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/+.-_".contains(&b))
            || header("content-encoding").is_some_and(|s| !s.eq_ignore_ascii_case("identity"))
        {
            return Err(INVALID.into());
        }
        if playlist || content_type.contains("mpegurl") {
            if status != 200 || !playlist {
                return Err(INVALID.into());
            }
            let raw = response
                .body_mut()
                .with_config()
                .limit(MAX_PLAYLIST as u64)
                .read_to_vec()
                .map_err(|_| INVALID)?;
            let body = self.rewrite(&url, std::str::from_utf8(&raw).map_err(|_| INVALID)?)?;
            crate::tasks::check(&self.alive)?;
            self.access.check()?;
            *started = true;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",body.len()).map_err(|_|INVALID)?;
            if !head {
                socket.write_all(body.as_bytes()).map_err(|_| INVALID)?
            }
            return Ok(());
        }
        if matches!(
            content_type.as_str(),
            "text/html"
                | "application/json"
                | "application/dash+xml"
                | "application/xml"
                | "text/xml"
        ) {
            return Err(INVALID.into());
        }
        let mut lines = format!(
            "HTTP/1.1 {}\r\nContent-Type: {content_type}\r\nConnection: close\r\nCache-Control: no-store\r\n",
            if status == 206 {
                "206 Partial Content"
            } else {
                "200 OK"
            }
        );
        if let Some(len) = header("content-length") {
            let n = len.parse::<u64>().map_err(|_| INVALID)?;
            lines.push_str(&format!("Content-Length: {n}\r\n"));
        }
        if status == 206 {
            let range = header("content-range")
                .filter(|v| {
                    range
                        .as_deref()
                        .is_some_and(|asked| partial_matches(asked, v, header("content-length")))
                })
                .ok_or(INVALID)?;
            lines.push_str(&format!("Content-Range: {range}\r\n"));
        }
        if status == 206 || header("accept-ranges") == Some("bytes") {
            lines.push_str("Accept-Ranges: bytes\r\n")
        }
        lines.push_str("\r\n");
        let mut media = response.body_mut().as_reader();
        let mut peek = Vec::new();
        if !head {
            media
                .by_ref()
                .take(16)
                .read_to_end(&mut peek)
                .map_err(|_| INVALID)?;
            if peek.starts_with(b"#EXTM3U") || peek.starts_with(b"\xef\xbb\xbf#EXTM3U") {
                return Err(INVALID.into());
            }
        }
        crate::tasks::check(&self.alive)?;
        self.access.check()?;
        *started = true;
        socket.write_all(lines.as_bytes()).map_err(|_| INVALID)?;
        if head {
            return Ok(());
        }
        socket.write_all(&peek).map_err(|_| INVALID)?;
        let mut buffer = [0u8; 64 * 1024];
        while self.alive.load(Ordering::Acquire) {
            let n = media.read(&mut buffer).map_err(|_| INVALID)?;
            if n == 0 {
                break;
            }
            crate::tasks::check(&self.alive)?;
            self.access.check()?;
            socket.write_all(&buffer[..n]).map_err(|_| INVALID)?;
        }
        Ok(())
    }
    fn rewrite(&self, parent: &Url, raw: &str) -> Result<String> {
        let raw = raw.trim_start_matches('\u{feff}');
        if raw.lines().next() != Some("#EXTM3U") {
            return Err(INVALID.into());
        }
        let mut out = String::new();
        for line in raw.lines() {
            crate::tasks::check(&self.alive)?;
            let line = line.trim();
            if line.len() > 8192 || line.chars().any(char::is_control) {
                return Err(INVALID.into());
            }
            let local = |s: &str| self.register(self.scope.resolve(s, Some(parent))?);
            if !line.is_empty() && !line.starts_with('#') {
                out.push_str(&local(line)?)
            } else {
                let tag = line.split(':').next().unwrap_or("");
                if matches!(
                    tag,
                    "#EXT-X-KEY"
                        | "#EXT-X-SESSION-KEY"
                        | "#EXT-X-DEFINE"
                        | "#EXT-X-CONTENT-STEERING"
                ) {
                    return Err(INVALID.into());
                }
                let mut safe = line.to_owned();
                if let Some((left, rest)) = line.split_once("URI=\"") {
                    if !matches!(
                        tag,
                        "#EXT-X-MEDIA"
                            | "#EXT-X-MAP"
                            | "#EXT-X-I-FRAME-STREAM-INF"
                            | "#EXT-X-PART"
                            | "#EXT-X-PRELOAD-HINT"
                            | "#EXT-X-RENDITION-REPORT"
                    ) {
                        return Err(INVALID.into());
                    }
                    let (child, right) = rest.split_once('"').ok_or(INVALID)?;
                    safe = format!("{left}URI=\"{}\"{right}", local(child)?);
                    if right.to_ascii_uppercase().contains("URI")
                        || !self.scope.server.safe_label(left)
                        || !self.scope.server.safe_label(right)
                    {
                        return Err(INVALID.into());
                    }
                } else if line.to_ascii_uppercase().contains("URI=")
                    || !self.scope.server.safe_label(line)
                {
                    return Err(INVALID.into());
                }
                out.push_str(&safe)
            }
            out.push('\n');
            if out.len() > MAX_PLAYLIST * 2 {
                return Err(INVALID.into());
            }
        }
        Ok(out)
    }
}
fn valid_range(s: &str) -> bool {
    let Some((a, b)) = s.strip_prefix("bytes=").and_then(|v| v.split_once('-')) else {
        return false;
    };
    if a.is_empty() {
        return decimal(b).is_some_and(|n| n > 0);
    }
    decimal(a).is_some_and(|start| b.is_empty() || decimal(b).is_some_and(|end| end >= start))
}
fn decimal(s: &str) -> Option<u64> {
    (s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}
/// Never serve a seek with a different starting position or a contradictory
/// length. The upstream may limit a response to a shorter contiguous chunk.
fn partial_matches(request: &str, reply: &str, length: Option<&str>) -> bool {
    let Some((first, last)) = request
        .strip_prefix("bytes=")
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    let Some((bounds, size)) = reply.strip_prefix("bytes ").and_then(|s| s.split_once('/')) else {
        return false;
    };
    let Some((a, b)) = bounds.split_once('-') else {
        return false;
    };
    let (Some(start), Some(end)) = (decimal(a), decimal(b)) else {
        return false;
    };
    let Some(span) = end.checked_sub(start).and_then(|n| n.checked_add(1)) else {
        return false;
    };
    if length.is_some_and(|s| decimal(s) != Some(span))
        || size != "*" && decimal(size).is_none_or(|n| n <= end)
    {
        return false;
    }
    if first.is_empty() {
        return decimal(size)
            .zip(decimal(last))
            .is_some_and(|(n, amount)| start == n.saturating_sub(amount) && end == n - 1);
    }
    decimal(first) == Some(start) && (last.is_empty() || decimal(last).is_some_and(|n| end <= n))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(provider: &str) -> Scope {
        let c = Connection {
            provider_id: provider.into(),
            address: "https://media.invalid/base".into(),
            token: "fixture-secret".into(),
            ..Default::default()
        };
        Scope::new(&c, "item:1", "edition", "session")
    }
    #[test]
    fn server_paths_must_stay_in_the_selected_origin_and_edition() {
        for provider in ["jellyfin", "emby"] {
            let scope = sample(provider);
            let path = "/Videos/item:1/master.m3u8?api_key=discard&skip=5";
            let host = scope.server.root();
            let master = scope.resolve(path, None).unwrap();
            assert_eq!(
                master.as_str(),
                format!("{host}/Videos/item:1/master.m3u8?skip=5")
            );
            let child = scope
                .resolve("hls1/main/0.ts?token=discard", Some(&master))
                .unwrap();
            assert_eq!(
                child.as_str(),
                format!("{host}/Videos/item:1/hls1/main/0.ts")
            );
            let direct = scope.resolve("/Videos/item%3A1/stream", None).unwrap();
            assert!(direct.as_str().starts_with(&host));
            if provider == "emby" {
                for path in [
                    "/emby/Videos/item:1/master.m3u8",
                    "/base/emby/Videos/item:1/master.m3u8",
                ] {
                    assert_eq!(
                        scope.resolve(path, None).unwrap().as_str(),
                        format!("{host}/Videos/item:1/master.m3u8")
                    )
                }
            }
            for bad in [
                "https://media.invalid:99/base/Videos/item:1/master.m3u8",
                "https://elsewhere.invalid/video",
                "//elsewhere.invalid/audio",
                "file:///D:/test",
                "http://media.invalid/",
                "https://media.invalid@elsewhere.invalid/",
                "/../other/product",
                "/Videos/sibling/stream",
                "/Videos/item:1/not-this/Subtitles/1/Stream.srt",
                "/Videos/item:1/stream?mediaSourceId=other",
                "/Videos/item:1/stream?playSessionId=other",
                "/Videos/item:1/stream?leak=fixture-secret",
                "/Users/AuthenticateByName",
                "/Videos/item:1/hls1/%252e%252e/0.ts",
                "/Videos/item:1/hls1/%2f/0.ts",
                "https://media.invalid/other/Videos/item:1/master.m3u8",
                "../../Users/AuthenticateByName",
            ] {
                assert!(scope.resolve(bad, Some(&master)).is_err())
            }
        }
    }
    #[test]
    fn explicit_session_parameters_must_agree_on_playlist_and_children() {
        for provider in ["jellyfin", "emby"] {
            let mut scope = sample(provider);
            scope.server.device = "reader".into();
            scope.server.remote_server_id = "server".into();
            scope.server.remote_user_id = "person".into();
            let url = scope.resolve("/Videos/item:1/master.m3u8?UserId=person&DeviceId=reader&ItemId=item%3A1&ServerId=server",None).unwrap();
            for key in [
                "UserId",
                "DeviceId",
                "ItemId",
                "ServerId",
                "MediaSourceId",
                "PlaySessionId",
            ] {
                let child = format!("hls1/main/0.ts?{key}=other");
                assert!(scope.resolve(&child, Some(&url)).is_err());
            }
            assert!(
                scope
                    .resolve("hls1/main/0.ts?UserId=person&userid=person", Some(&url))
                    .is_err()
            );
            assert!(
                scope
                    .resolve(
                        "hls1/main/0.ts?userId=person&PlaySessionId=session",
                        Some(&url)
                    )
                    .is_ok()
            );
        }
    }
    #[test]
    fn partial_response_must_match_seek() {
        assert!(partial_matches("bytes=23-", "bytes 23-42/700", Some("20")));
        assert!(partial_matches("bytes=23-40", "bytes 23-32/*", None));
        assert!(partial_matches("bytes=-50", "bytes 0-7/8", Some("8")));
        assert!(!partial_matches("bytes=-5", "bytes 1-5/8", None));
        assert!(!partial_matches("bytes=20-", "bytes 0-7/8", None));
        assert!(!partial_matches("bytes=0-6", "bytes 0-7/8", None));
        assert!(!partial_matches("bytes=0-", "bytes 0-7/7", Some("8")));
        assert!(!partial_matches("bytes=0-", "bytes 0-7/8", Some("9")));
    }
    #[test]
    fn only_single_byte_ranges_are_forwarded() {
        for good in ["bytes=0-", "bytes=5-723", "bytes=-8"] {
            assert!(valid_range(good))
        }
        for bad in [
            "",
            "bytes=-",
            "bytes=-0",
            "bytes=10-3",
            "bytes=0-1,3-4",
            "bytes=0-\r\nx:other",
            "bytes=six-",
            "bytes=999999999999999999999-",
        ] {
            assert!(!valid_range(bad))
        }
    }
}
