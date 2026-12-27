//! One recovery attempt per direct VOD open. Never cache host decisions
//! across sources, episodes, profiles or credentials.
use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Retry {
    #[default]
    Unused,
    AlternateAgent,
    SameAgentAfter(Instant),
}

impl Retry {
    pub(super) fn alternate(self) -> bool {
        self == Self::AlternateAgent
    }
    pub(super) fn waiting(self, now: Instant) -> bool {
        matches!(self, Self::SameAgentAfter(deadline) if now < deadline)
    }
}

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

    pub(super) fn startup_retry(&self, snap: &Snapshot) -> Option<Retry> {
        if snap.loaded
            || self.opened
            || snap.seeking
            || self.seek.active()
            || self.defer_seek.is_some()
            || self.open_retry != Retry::Unused
            || self.recovery.pending()
            || !self.agent_compatible()
        {
            return None;
        }
        match snap.http_status? {
            403 | 428 => Some(Retry::AlternateAgent),
            // Prefer the viewer's configured fallback order. Only the final
            // direct source gets a delayed retry, with the exact same headers.
            // No worker or timer survives Back or a source change.
            408 | 502 | 503 | 504
                if self.attempt + 1 == self.order.len()
                    && matches!(self.title.kind.as_str(), "movie" | "series" | "show" | "anime")
                    && !self.sources[self.index].provider.starts_with("debrid:") =>
            {
                Some(Retry::SameAgentAfter(Instant::now() + Duration::from_secs(1)))
            }
            _ => None,
        }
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
        headers.push(("User-Agent".into(), kinno_windows::net::USER_AGENT.into()));
    } else if !headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("User-Agent"))
    {
        headers.push((
            "User-Agent".into(),
            if cfg!(windows) { "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Kinno/Windows" }
            else { "Mozilla/5.0 (Macintosh; Mac OS X) Kinno/macOS" }.into(),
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
    assert_eq!(headers[1].1, kinno_windows::net::USER_AGENT);
    assert!(!eligible(uri, &headers));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(d: &Data, order: Vec<usize>) -> Player {
        let title = Title {
            kind: "movie".into(),
            id: "sample".into(),
            episodes: vec![Episode::default()],
            ..Default::default()
        };
        let sources = ["first", "second"].map(|path| Source {
            uri: format!("https://example.invalid/{path}"),
            provider: "fixture".into(),
            headers: vec![("Referer".into(), "https://example.invalid/".into())],
            ..Default::default()
        });
        Player::new(d, &title, 0, sources.into(), order, true, kinno_windows::tasks::Pool::start()).unwrap()
    }

    fn status(code: u16) -> Snapshot {
        Snapshot { http_status: Some(code), ..Default::default() }
    }

    #[test]
    fn temporary_open_reuses_position_headers_and_one_shared_retry_budget() {
        let mut p = player(&Data::default(), vec![0]);
        let ctx = Context::default();
        let root = std::path::Path::new(".");
        p.intent.start = 42.25;
        p.intent.paused = true;
        let headers = p.sources[0].headers.clone();
        let now = Instant::now();
        p.playback_error(&status(503), "unavailable".into(), &ctx, root);
        let Retry::SameAgentAfter(deadline) = p.open_retry else { panic!() };
        assert!(deadline >= now + Duration::from_secs(1));
        assert!(p.open_retry.waiting(now));
        assert!(!p.open_retry.waiting(deadline));
        assert_eq!(p.snap.position, 42.25);
        assert!(p.snap.paused && p.snap.muted && !p.ended && !p.loaded_once);
        assert_eq!(p.sources[0].headers, headers);
        assert!(!p.open_retry.alternate());
        p.playback_error(&status(403), "refused".into(), &ctx, root);
        assert_eq!(p.error.as_deref(), Some("refused"));
        assert_eq!(p.reopens, 1);
        p.select(1);
        assert_eq!(p.open_retry, Retry::Unused);
        p.playback_error(&status(403), "refused".into(), &ctx, root);
        assert!(p.open_retry.alternate());
        assert_eq!(p.startup_retry(&status(503)), None);
    }

    #[test]
    fn rate_limits_stop_fallback_and_gateway_failures_prefer_configured_sources() {
        let mut p = player(&Data::default(), vec![0, 1]);
        let ctx = Context::default();
        let root = std::path::Path::new(".");
        p.playback_error(&status(429), "wait".into(), &ctx, root);
        assert_eq!(p.error.as_deref(), Some("wait"));
        assert_eq!((p.index, p.reopens), (0, 0));
        p.playback_error(&status(502), "temporary".into(), &ctx, root);
        assert_eq!((p.index, p.reopens), (1, 1));
        assert_eq!(p.open_retry, Retry::Unused);
        for code in [408, 502, 503, 504] {
            assert!(matches!(p.startup_retry(&status(code)), Some(Retry::SameAgentAfter(_))));
        }
        for code in [400, 401, 404, 410, 429, 500, 501] {
            assert_eq!(p.startup_retry(&status(code)), None);
        }
    }

    #[test]
    fn startup_recovery_excludes_private_requests_seeks_and_established_streams() {
        let mut p = player(&Data::default(), vec![0]);
        let s = status(504);
        for kind in ["tv", "trailer", "cloud"] {
            p.title.kind = kind.into();
            assert_eq!(p.startup_retry(&s), None);
        }
        p.title.kind = "series".into();
        p.sources[0].provider = "debrid:fixture".into();
        assert_eq!(p.startup_retry(&s), None);
        p.sources[0].provider = "fixture".into();
        p.sources[0].headers.push(("Authorization".into(), "fixture".into()));
        assert_eq!(p.startup_retry(&s), None);
        p.sources[0].headers.pop();
        p.seek.preview(65., 120.);
        assert_eq!(p.startup_retry(&s), None);
        p.seek.cancel();
        assert_eq!(p.startup_retry(&Snapshot { loaded: true, ..status(504) }), None);
        assert!(p.recovery.arm(60., Some(120.), true));
        assert_eq!(p.startup_retry(&s), None);
    }

    #[test]
    fn cancelled_or_retired_viewer_cannot_reopen_or_overwrite_progress() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut p = player(store.data(), vec![0]);
        let ctx = Context::default();
        assert!(p.retry_open(&status(503), &ctx, dir.path()));
        assert!(matches!(p.close(&ctx, &mut store), Exit::Back));
        assert!(store.data().active().progress.is_empty());
        let mut p = player(store.data(), vec![0]);
        assert!(p.retry_open(&status(503), &ctx, dir.path()));
        store.edit(|d| {
            d.active_mut().viewer_lifetime = Arc::new(());
            d.active_mut().name = "Replacement".into();
            Ok(())
        }).unwrap();
        p.tick(&mut store, None, Bounds { w: 640., h: 360., side: 0., end: 0. }, &ctx);
        assert!(p.error.is_some() && p.session.is_none());
        p.loaded_once = true;
        p.intent.start = 60.;
        assert!(p.save(&mut store, false).is_err());
        assert!(store.data().active().progress.is_empty());
    }
}
