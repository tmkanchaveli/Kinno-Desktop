//! One alternative User-Agent for a rejected direct VOD open. Never cache
//! host decisions across sources, episodes, profiles or credentials.
use super::*;

impl Player {
    pub(super) fn agent_compatible(&self) -> bool {
        let source = &self.sources[self.index];
        self.title.kind != "tv"
            && self.peer.is_none()
            && source.peer.is_none()
            && source.server.is_none()
            && source.debrid.is_none()
            && eligible(&source.uri, &source.headers)
    }

    pub(super) fn should_retry_agent(&self, snap: &Snapshot) -> bool {
        matches!(snap.http_status, Some(403 | 428))
            && !snap.loaded
            && !self.opened
            && !self.alternate_agent
            && !self.recovery.pending()
            && self.agent_compatible()
    }
}

fn eligible(uri: &str, headers: &[(String, String)]) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let mut seen = false;
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("User-Agent") {
            if seen
                || !value
                    .trim()
                    .get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("Mozilla/"))
            {
                return false;
            }
            seen = true;
        } else if matches!(
            key.to_ascii_lowercase().as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "x-api-key" | "x-emby-token"
        ) {
            return false;
        }
    }
    true
}

pub(super) fn apply(headers: &mut Vec<(String, String)>, alternate: bool) {
    if alternate {
        headers.retain(|(key, _)| !key.eq_ignore_ascii_case("User-Agent"));
        headers.push(("User-Agent".into(), "Kinno/Windows".into()));
    } else if !headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("User-Agent"))
    {
        headers.push((
            "User-Agent".into(),
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Kinno/Windows".into(),
        ));
    }
}

#[test]
fn only_direct_vod_browser_agents_can_be_replaced() {
    let uri = "https://example.invalid/video";
    let mut headers = vec![("Referer".into(), "https://example.invalid/".into())];
    assert!(!eligible("file:///test.mkv", &headers));
    assert!(!eligible("https://user@example.invalid/", &headers));
    assert!(eligible(uri, &headers));
    apply(&mut headers, false);
    headers[1] = ("User-AGENT".into(), "Mozilla/fixture".into());
    apply(&mut headers, false);
    assert_eq!(headers[1].1, "Mozilla/fixture");
    assert!(eligible(uri, &headers));
    headers.push(headers[1].clone());
    assert!(!eligible(uri, &headers));
    headers.pop();
    for key in [
        "Cookie",
        "Authorization",
        "Proxy-Authorization",
        "X-Api-Key",
    ] {
        headers.push((key.into(), "fixture".into()));
        assert!(!eligible(uri, &headers));
        headers.pop();
    }
    apply(&mut headers, true);
    assert_eq!(headers.len(), 2);
    assert_eq!(headers[0].0, "Referer");
    assert_eq!(headers[1].1, "Kinno/Windows");
    assert!(!eligible(uri, &headers));
}
