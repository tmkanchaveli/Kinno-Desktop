//! Read sparse media indexes from one open file or one approved URL. Never
//! follow a redirect or accept an unbounded response to a range request.
use crate::model::Source;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
const BUDGET: u64 = 24 * 1024 * 1024;
const MAX_REQUESTS: usize = 16;
const DEADLINE: Duration = Duration::from_secs(7);

pub(super) fn allowed(key: &str) -> bool {
    !matches!(
        key.to_ascii_lowercase().as_str(),
        "range"
            | "if-range"
            | "if-none-match"
            | "if-modified-since"
            | "accept-encoding"
            | "host"
            | "connection"
            | "content-length"
            | "transfer-encoding"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "upgrade"
            | "expect"
            | "keep-alive"
    )
}

enum Input<'a> {
    File(File),
    Http {
        agent: &'a ureq::Agent,
        source: &'a Source,
        validator: Option<String>,
    },
}

pub(super) struct Reader<'a> {
    input: Input<'a>,
    alive: &'a AtomicBool,
    start: Instant,
    bytes: u64,
    chunks: Vec<(u64, Vec<u8>)>,
    pub len: u64,
}

impl<'a> Reader<'a> {
    fn new(input: Input<'a>, len: u64, alive: &'a AtomicBool) -> Self {
        Self {
            input,
            alive,
            start: Instant::now(),
            bytes: 0,
            chunks: vec![],
            len,
        }
    }
    pub fn local(path: &Path, alive: &'a AtomicBool) -> Option<Self> {
        if !alive.load(Ordering::Acquire) {
            return None;
        }
        #[cfg(windows)]
        let file = {
            use std::path::{Component, Prefix};
            if !path.is_absolute()
                || !matches!(path.components().next(), Some(Component::Prefix(p))
                    if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            {
                return None;
            }
            File::open(path).ok()?
        };
        #[cfg(target_os = "macos")]
        let file = crate::macos::open_local(path, false).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() < 16 {
            return None;
        }
        Some(Self::new(Input::File(file), meta.len(), alive))
    }
    pub fn open(agent: &'a ureq::Agent, source: &'a Source, alive: &'a AtomicBool) -> Option<Self> {
        if !alive.load(Ordering::Acquire) {
            return None;
        }
        let path = Path::new(&source.uri);
        if path.is_absolute() {
            let reader = Self::local(path, alive)?;
            return (source.video_size == 0 || source.video_size == reader.len).then_some(reader);
        }
        crate::net::endpoint(&source.uri).ok()?;
        let mut reader = Self::new(
            Input::Http {
                agent,
                source,
                validator: None,
            },
            source.video_size,
            alive,
        );
        reader.read(0, 16)?;
        Some(reader)
    }
    pub fn active(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.start.elapsed() < DEADLINE
    }
    pub fn read(&mut self, offset: u64, len: u64) -> Option<&[u8]> {
        let end = offset.checked_add(len)?;
        if len == 0 || !self.active() || (self.len != 0 && end > self.len) {
            return None;
        }
        let hit = self
            .chunks
            .iter()
            .position(|(pos, data)| *pos <= offset && end - *pos <= data.len() as u64);
        let i = match hit {
            Some(index) => index,
            None => {
                if self.chunks.len() >= MAX_REQUESTS {
                    return None;
                }
                let count = len.max(4096).min(if self.len == 0 {
                    4096
                } else {
                    self.len - offset
                });
                if count < len || count > BUDGET - self.bytes {
                    return None;
                }
                let mut data = vec![0u8; count as usize];
                match &mut self.input {
                    Input::File(file) => {
                        file.seek(SeekFrom::Start(offset)).ok()?;
                        file.read_exact(&mut data).ok()?;
                    }
                    Input::Http {
                        agent,
                        source,
                        validator,
                    } => {
                        let remaining = DEADLINE.checked_sub(self.start.elapsed())?;
                        let last = offset.checked_add(count - 1)?;
                        let url = crate::net::endpoint(&source.uri).ok()?;
                        let mut request = agent
                            .get(url.as_str())
                            .config()
                            .max_redirects(0)
                            .timeout_global(Some(remaining))
                            .timeout_per_read(Some(remaining.min(Duration::from_secs(2))))
                            .build()
                            .header("Range", format!("bytes={offset}-{last}"))
                            .header("Accept-Encoding", "identity");
                        for (k, v) in &source.headers {
                            if !allowed(k) {
                                continue;
                            }
                            request = request.header(k.as_str(), v.as_str());
                        }
                        if let Some(etag) = validator
                            .as_deref()
                            .filter(|s| s.starts_with('"') && s.ends_with('"'))
                        {
                            request = request.header("If-Range", etag);
                        }
                        let mut response = request.call().ok()?;
                        if response.status() != 206 {
                            return None;
                        }
                        let headers = response.headers();
                        let field = |name: &str| headers.get(name)?.to_str().ok();
                        if field("content-encoding")
                            .is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
                        {
                            return None;
                        }
                        let (start, stop, total) = range(field("content-range")?)?;
                        if start != offset
                            || stop != last.min(total - 1)
                            || end > total
                            || self.len != 0 && total != self.len
                        {
                            return None;
                        }
                        let size = stop - start + 1;
                        if let Some(raw) = field("content-length")
                            && raw.parse::<u64>().ok()? != size
                        {
                            return None;
                        }
                        let tag = field("etag")
                            .or_else(|| field("last-modified"))
                            .map(str::to_owned);
                        if self.bytes > 0 && *validator != tag {
                            return None;
                        }
                        *validator = tag;
                        self.len = total;
                        data.truncate(size as usize);
                        let mut body = response.body_mut().as_reader();
                        for chunk in data.chunks_mut(32 * 1024) {
                            if !self.active() {
                                return None;
                            }
                            body.read_exact(chunk).ok()?;
                        }
                        if body.read(&mut [0u8]).ok()? != 0 {
                            return None;
                        }
                    }
                }
                self.bytes += data.len() as u64;
                self.chunks.push((offset, data));
                self.chunks.len() - 1
            }
        };
        if !self.active() {
            return None;
        }
        let (pos, data) = &self.chunks[i];
        data.get((offset - pos) as usize..(end - pos) as usize)
    }
}

fn range(raw: &str) -> Option<(u64, u64, u64)> {
    let (unit, rest) = raw.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (bounds, len) = rest.split_once('/')?;
    let (a, b) = bounds.split_once('-')?;
    let (a, b, len) = (a.parse().ok()?, b.parse().ok()?, len.parse().ok()?);
    (a <= b && b < len).then_some((a, b, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::Arc,
        thread,
    };
    #[test]
    fn rejects_non_ranges_wrong_versions_and_cancelled_requests() {
        for issue in [
            "ignored",
            "redirect",
            "position",
            "length",
            "compressed",
            "tag",
            "cancel",
            "metadata",
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("http://{}/movie", listener.local_addr().unwrap());
            let alive = Arc::new(AtomicBool::new(true));
            let probe = alive.clone();
            let source = Source {
                uri: url.clone(),
                video_size: if issue == "metadata" { 11_111 } else { 0 },
                ..Default::default()
            };
            let worker = thread::spawn(move || {
                for i in 0..if issue == "tag" { 2 } else { 1 } {
                    let (mut conn, _) = listener.accept().unwrap();
                    conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let _ = BufReader::new(&conn)
                        .lines()
                        .map_while(Result::ok)
                        .take_while(|s| !s.is_empty())
                        .count();
                    let a = if issue == "position" { 1 } else { i * 4096 };
                    let b = 4095 + i * 4096;
                    let size = if issue == "length" { 4095 } else { 4096 };
                    let status = match issue {
                        "ignored" => 200,
                        "redirect" => 302,
                        _ => 206,
                    };
                    let encoding = if issue == "compressed" {
                        "gzip"
                    } else {
                        "identity"
                    };
                    if issue == "cancel" {
                        probe.store(false, Ordering::Release)
                    }
                    let _ = write!(
                        conn,
                        "HTTP/1.1 {status} probe\r\nLocation: {url}/next\r\nETag: \"v{i}\"\r\nContent-Range: bytes {a}-{b}/20000\r\nContent-Encoding: {encoding}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = conn.write_all(&[0; 4096]);
                }
                listener.set_nonblocking(true).unwrap();
                assert!(listener.accept().is_err());
            });
            let agent = crate::net::client(4);
            let mut first = Reader::open(&agent, &source, &alive);
            if issue == "tag" {
                let reader = first.as_mut().unwrap();
                assert!(reader.read(4096, 32).is_none());
            } else {
                assert!(first.is_none(), "{issue}")
            }
            worker.join().unwrap();
        }
    }
    #[test]
    fn local_read_budget_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("test.mkv");
        let file = File::create(&path).unwrap();
        file.set_len(BUDGET * 2).unwrap();
        let token = AtomicBool::new(true);
        #[cfg(target_os = "macos")]
        {
            let alias = path.with_extension("link");
            std::os::unix::fs::symlink(&path, &alias).unwrap();
            assert!(Reader::local(&alias, &token).is_none());
        }
        let mut reader = Reader::local(&path, &token).unwrap();
        assert!(reader.read(0, BUDGET + 1).is_none());
        assert!(reader.read(u64::MAX, 1).is_none());
        for i in 0..MAX_REQUESTS {
            assert!(reader.read((i * 4096) as u64, 10).is_some())
        }
        assert!(reader.read(0, 64).is_some());
        assert!(reader.read((MAX_REQUESTS * 4096) as u64, 16).is_none());
        token.store(false, Ordering::Release);
        assert!(reader.read(0, 16).is_none());
        assert!(Reader::local(&path, &token).is_none());
    }
}
