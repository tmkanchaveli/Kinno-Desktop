//! Optional public portraits for a verified directory. No avatar lookup can
//! invalidate sign-in. Never share a catalog between sessions or servers.
use super::{Account, host};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use ureq::Agent;
use url::Url;

const PUBLIC: &str = "/storage/v1/object/public/avatars/";

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && !matches!(id, "." | "..")
}

// Decode a path component once. Reject encoded separators, double escapes and
// traversal before passing anything to URL parsing or normalization.
fn component(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut value = Vec::with_capacity(text.len());
    while let Some(c) = bytes.next() {
        value.push(if c == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            c
        });
    }
    let value = String::from_utf8(value).ok()?;
    if value.is_empty()
        || value.trim() != value
        || value.starts_with('.')
        || value.ends_with('.')
        || !value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_. ()".contains(c))
    {
        return None;
    }
    Some(value)
}

fn image(account: &Account, raw: &str, catalog: bool) -> Option<String> {
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return None;
    }
    let prefix = format!("{}{PUBLIC}", account.base);
    // Only the standard catalog can supply a relative storage_path. An
    // avatar_url is always absolute and must belong to this exact project.
    let text = raw.trim();
    let path = text
        .strip_prefix(&prefix)
        .or_else(|| catalog.then_some(text))?;
    let mut url = Url::parse(&prefix).ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.pop_if_empty();
        for part in path.split('/') {
            let value = component(part)?;
            if [&account.access, &account.refresh, &account.client]
                .iter()
                .any(|s| !s.is_empty() && value.contains(s.as_str()))
            {
                return None;
            }
            segments.push(&value);
        }
    }
    let uri = url.as_str();
    (uri.len() <= 2048 && uri.starts_with(&prefix)).then(|| uri.to_owned())
}

fn catalog(account: &Account, agent: &Agent, active: &AtomicBool) -> Option<Vec<Value>> {
    if agent.config().max_redirects() != 0 || !active.load(Ordering::Acquire) {
        return None;
    }
    // AvatarRepository.fetchStandardCatalog uses this empty, read-only RPC.
    // Do not send viewer IDs or ask for membership assets or signed links.
    let mut response = agent
        .post(format!("{}/rest/v1/rpc/get_avatar_catalog", account.base))
        .config()
        .timeout_global(Some(Duration::from_millis(900)))
        .build()
        .header("apikey", &account.client)
        .header("authorization", format!("Bearer {}", account.access))
        .header("content-type", "application/json")
        .send(b"{}".as_slice())
        .ok()?;
    if response.status().as_u16() != 200 || !active.load(Ordering::Acquire) {
        return None;
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .ok()?;
    if !active.load(Ordering::Acquire) {
        return None;
    }
    let rows: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
    (rows.len() <= 4096).then_some(rows)
}

/// Input pairs are (avatar_id, avatar_url). An empty entry means the UI
/// should keep its initials. Results retain the verified profile order.
pub(super) fn resolve(
    account: &Account,
    agent: &Agent,
    active: &AtomicBool,
    items: &[(String, String)],
) -> Vec<String> {
    let mut output = vec![String::new(); items.len()];
    if items.is_empty()
        || items.len() > 6
        || !active.load(Ordering::Acquire)
        || account.access.is_empty()
        || account.client.is_empty()
        || account.user.is_empty()
        || account.expires_soon()
        || !host(&account.base).is_ok_and(|u| u.as_str().trim_end_matches('/') == account.base)
    {
        return output;
    }
    let mut needed = false;
    for ((id, raw), slot) in items.iter().zip(&mut output) {
        if let Some(uri) = image(account, raw, false) {
            *slot = uri;
        } else if valid_id(id) {
            needed = true;
        }
    }
    if needed && let Some(rows) = catalog(account, agent, active) {
        for ((id, _), slot) in items.iter().zip(&mut output) {
            if !slot.is_empty() || !valid_id(id) {
                continue;
            }
            let mut matching = rows
                .iter()
                .filter(|v| v["id"].as_str() == Some(id.as_str()));
            let Some(row) = matching.next() else { continue };
            if matching.next().is_some()
                || row.get("is_active").is_some_and(|v| v != true)
                || row.get("member_only").is_some_and(|v| v != false)
                || row.get("user_id").is_some_and(|v| v != &account.user)
            {
                continue;
            }
            if let Some(uri) = row["storage_path"]
                .as_str()
                .and_then(|p| image(account, p, true))
            {
                *slot = uri;
            }
        }
    }
    if !active.load(Ordering::Acquire) {
        output.fill(String::new());
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        net::TcpListener,
        thread,
        time::Instant,
    };

    struct Fixture {
        socket: TcpListener,
        account: Account,
        active: AtomicBool,
        agent: Agent,
    }

    impl Fixture {
        fn new() -> Self {
            let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            socket.set_nonblocking(true).unwrap();
            let port = socket.local_addr().unwrap().port();
            let account = Account {
                base: format!("http://127.0.0.1:{port}/project"),
                client: format!("fixture-client-{port}"),
                user: format!("viewer-{port}"),
                access: format!("fixture-access-{port}"),
                refresh: format!("fixture-refresh-{port}"),
                expires: u64::MAX,
                ..Default::default()
            };
            Self {
                socket,
                account,
                active: AtomicBool::new(true),
                agent: crate::net::client(3),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("{}{PUBLIC}{path}", self.account.base)
        }

        fn resolve(&self, pairs: &[(String, String)]) -> Vec<String> {
            resolve(&self.account, &self.agent, &self.active, pairs)
        }

        fn no_requests(&self) {
            assert!(matches!(self.socket.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock));
        }

        fn lookup(
            &self,
            pairs: &[(String, String)],
            status: u16,
            body: &str,
            cancel: bool,
        ) -> Vec<String> {
            let result = thread::scope(|scope| {
                let request = scope.spawn(|| self.resolve(pairs));
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    if let Ok((s, addr)) = self.socket.accept() {
                        assert!(addr.ip().is_loopback());
                        break s;
                    }
                    assert!(!request.is_finished() && Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(2));
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(headers.len() < 4096 && reader.read_line(&mut headers).unwrap() > 0);
                }
                let lower = headers.to_ascii_lowercase();
                assert!(
                    lower.starts_with("post /project/rest/v1/rpc/get_avatar_catalog http/1.1\r\n")
                );
                assert!(lower.contains(&format!("\r\napikey: {}\r\n", self.account.client)));
                assert!(lower.contains(&format!(
                    "\r\nauthorization: bearer {}\r\n",
                    self.account.access
                )));
                assert!(
                    !headers.contains(&self.account.refresh)
                        && !headers.contains(&self.account.user)
                );
                assert!(lower.contains("\r\ncontent-length: 2\r\n"));
                let mut data = [0; 2];
                reader.read_exact(&mut data).unwrap();
                assert!(data == *b"{}");
                if cancel {
                    self.active.store(false, Ordering::Release);
                }
                let redirect = if status == 302 {
                    format!("Location: {}/other\r\n", self.account.base)
                } else {
                    String::new()
                };
                if status != 0 {
                    write!(stream, "HTTP/1.1 {status} Test\r\n{redirect}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                    // A cancelled or oversized response can close before the last byte.
                    let _ = stream.write_all(body.as_bytes());
                }
                request.join().unwrap()
            });
            self.no_requests();
            result
        }
    }

    fn pair(id: &str, url: &str) -> (String, String) {
        (id.to_owned(), url.to_owned())
    }

    #[test]
    fn trusted_url_wins_without_catalog() {
        let f = Fixture::new();
        let full = f.url("studio/First%20light.png");
        let values = f.resolve(&[
            pair("unused", &full),
            pair("", ""),
            pair("../bad", "file:///x"),
        ]);
        assert!(values == [full, String::new(), String::new()]);
        f.no_requests();
    }

    #[test]
    fn untrusted_paths_and_encoded_credentials_never_escape() {
        let f = Fixture::new();
        for bad in [
            "",
            "../x",
            "/a",
            "x//a",
            "x/./a",
            "%2e%2e/a",
            "%252e/a",
            "x%2Fy",
            "x%5cy",
            "x\\y",
            "x?token=value",
            "a#x",
            "a%3ftoken",
            "%00",
            "x%0d%0a",
            "x%ff",
            "x%1",
            "a/b:secret",
            "x\ny",
        ] {
            assert!(image(&f.account, &f.url(bad), false).is_none());
            assert!(image(&f.account, bad, true).is_none());
        }
        for secret in [&f.account.access, &f.account.refresh, &f.account.client] {
            let encoded = secret.replace('f', "%66");
            assert!(image(&f.account, &f.url(&format!("{encoded}.webp")), false).is_none());
        }
        for bad in [
            f.url("ok.png").replace("127.0.0.1", "localhost"),
            f.url("ok.png").replace("/project/", "/another/"),
            f.url("ok.png").replace("/public/", "/sign/"),
            f.url("ok.png")
                .replace("avatars/", "membership-profile-avatars/"),
            f.url("ok.png").replace("http://", "http://user@"),
            "file:///a.png".into(),
            "//elsewhere.test/x.png".into(),
        ] {
            assert!(image(&f.account, &bad, false).is_none());
            assert!(image(&f.account, &bad, true).is_none());
        }
        f.no_requests();
    }

    #[test]
    fn one_catalog_request_preserves_order_and_duplicates() {
        let f = Fixture::new();
        let raw = json!([
            {"id":"A","storage_path":"people/First light.webp","is_active":true},
            {"id":"B","storage_path":f.url("characters/night.png"),"user_id":f.account.user},
            {"id":"C","storage_path":"disabled.png","is_active":false},
            {"id":"D","storage_path":"https://elsewhere.test/image.png"}
        ]);
        let values = f.lookup(
            &[
                pair("B", "https://elsewhere.test/x"),
                pair("A", ""),
                pair("C", ""),
                pair("D", ""),
                pair("A", ""),
                pair("A", &f.url("direct.png")),
            ],
            200,
            &raw.to_string(),
            false,
        );
        assert!(
            values
                == [
                    f.url("characters/night.png"),
                    f.url("people/First%20light.webp"),
                    String::new(),
                    String::new(),
                    f.url("people/First%20light.webp"),
                    f.url("direct.png"),
                ]
        );
    }

    #[test]
    fn missing_ambiguous_foreign_and_private_rows_stay_empty() {
        let f = Fixture::new();
        let raw = json!([
            {"id":"A","storage_path":"1.jpg"}, {"id":"A","storage_path":"2.jpg"},
            {"id":"B","storage_path":"other.jpg","user_id":"other"},
            {"id":"C","storage_path":"private.jpg","member_only":true},
            {"id":"D","storage_path":false}, {"id":"E","storage_path":"a.png","is_active":"true"},
        ]);
        let items = ["A", "B", "C", "D", "E", "F"].map(|id| pair(id, ""));
        assert!(
            f.lookup(&items, 200, &raw.to_string(), false)
                .iter()
                .all(String::is_empty)
        );
    }

    #[test]
    fn catalog_failure_preserves_direct_portraits_and_does_not_follow_redirects() {
        let f = Fixture::new();
        let direct = f.url("kept.png");
        let pairs = [pair("A", ""), pair("", &direct)];
        let oversized = " ".repeat(1024 * 1024 + 1);
        for (code, body) in [
            (302, "[]"),
            (503, "[]"),
            (200, "{}"),
            (200, "["),
            (200, &oversized[..]),
            (0, ""),
        ] {
            let start = Instant::now();
            let values = f.lookup(&pairs, code, body, false);
            assert!(values[0].is_empty() && values[1] == direct);
            assert!(start.elapsed() < Duration::from_millis(2750));
        }
    }

    #[test]
    fn cancellation_and_expired_sessions_never_return_art() {
        let mut f = Fixture::new();
        let items = [pair("A", ""), pair("", &f.url("ok.jpg"))];
        let result = f.lookup(&items, 200, r#"[{"id":"A","storage_path":"ok.jpg"}]"#, true);
        assert!(result.iter().all(String::is_empty));
        assert!(f.resolve(&items).iter().all(String::is_empty));
        f.active.store(true, Ordering::Release);
        f.account.expires = 0;
        assert!(f.resolve(&items).iter().all(String::is_empty));
        f.no_requests();
    }
}
