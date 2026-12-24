//! Loopback-only review transport. It cannot return an engine-selected URL,
//! access candidate hints or create a native engine. The existing session
//! continues to own approval, cancellation, deadlines and stream retirement.
use super::{
    Candidate, ERROR, Engine, FAILED, METADATA, Notice, PREPARED, Result, STOPPED, Settings, Stats,
};
use crate::peer::{abi::Config, cache::Lease, native::Claim};
use serde::Deserialize;
use std::{
    cell::Cell,
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};

const DENIED: &str = "Peer playback is unavailable in isolated mode.";
const PORT: &str = "KINNO_REVIEW_PEER_PORT";
const ROUTE: &str = "/stream/review.mkv";

fn transport(isolated: bool, value: Option<&OsStr>, candidate: &Candidate) -> Result<Option<u16>> {
    if !isolated {
        return if value.is_some() {
            Err(DENIED.into())
        } else {
            Ok(None)
        };
    }
    let raw = value.and_then(OsStr::to_str).ok_or(DENIED)?;
    let port = raw
        .parse::<u16>()
        .ok()
        .filter(|p| *p >= 1024 && p.to_string() == raw)
        .ok_or(DENIED)?;
    if !matches!(
        candidate.hash.as_str(),
        "1111111111111111111111111111111111111111" | "2222222222222222222222222222222222222222"
    ) || candidate.index.is_some_and(|n| n != 0)
    {
        return Err(DENIED.into());
    }
    Ok(Some(port))
}
pub(super) fn port(candidate: &Candidate) -> Result<Option<u16>> {
    transport(
        crate::net::isolated(),
        std::env::var_os(PORT).as_deref(),
        candidate,
    )
}

#[derive(Deserialize, Copy, Clone, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum State {
    Pending,
    Ready,
    Rejected,
    Failed,
    Stopped,
}
#[derive(Deserialize, Copy, Clone)]
#[serde(deny_unknown_fields)]
struct Reply {
    state: State,
    total: u64,
    delivered: u64,
}

pub(super) struct ReviewEngine {
    agent: ureq::Agent,
    origin: String,
    hash: String,
    settings: Settings,
    phase: Cell<u32>,
    total: Cell<u64>,
    last: Cell<(Instant, u64)>,
    registered: Cell<bool>,
    cached: Cell<u64>,
    lease: Lease,
    _claim: Claim,
}
impl ReviewEngine {
    pub(super) fn open(
        source: &Candidate,
        settings: Settings,
        root: &Path,
        scope: crate::peer::Scope,
        number: u16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        if !crate::net::isolated() || !settings.enabled || port(source)? != Some(number) {
            return Err(DENIED.into());
        }
        check()?;
        let claim = Claim::acquire()?;
        let lease = Lease::open_for(root, scope, check)?;
        check()?;
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_millis(750)))
                .build(),
        );
        Ok(Self {
            agent,
            origin: format!("http://127.0.0.1:{number}"),
            hash: source.hash.clone(),
            phase: Cell::new(0),
            total: Cell::new(0),
            last: Cell::new((Instant::now(), 0)),
            cached: Cell::new(0),
            registered: Cell::new(false),
            settings,
            lease,
            _claim: claim,
        })
    }
    fn exchange(&self, action: &str, body: Option<String>) -> Result<Reply> {
        let address = format!("{}/review/{action}", self.origin);
        let mut response = if let Some(body) = body {
            self.agent
                .post(&address)
                .header("X-Kinno-Review", "peer-v1")
                .header("Content-Type", "application/json")
                .send(body)
        } else {
            self.agent
                .get(&address)
                .header("X-Kinno-Review", "peer-v1")
                .call()
        }
        .map_err(|_| FAILED)?;
        if response.status() != 200 {
            return Err(FAILED.into());
        }
        let raw = response
            .body_mut()
            .with_config()
            .limit(1024)
            .read_to_vec()
            .map_err(|_| FAILED)?;
        let reply: Reply = serde_json::from_slice(&raw).map_err(|_| FAILED)?;
        if !(1..=1u64 << 32).contains(&reply.total)
            || self.total.get() != 0 && reply.total != self.total.get()
            || reply.delivered < self.last.get().1
            || reply.delivered > 1u64 << 48
        {
            return Err(FAILED.into());
        }
        Ok(reply)
    }
    fn finish(&self) -> Result<()> {
        if self.registered.replace(false)
            && self.exchange("stop", Some("{}".into()))?.state != State::Stopped
        {
            return Err(FAILED.into());
        }
        Ok(())
    }
}
impl Engine for ReviewEngine {
    fn add(&self) -> Result<u64> {
        self.registered.set(true);
        let reply = self.exchange(
            "start",
            Some(Config::review_options(self.settings).to_string()),
        )?;
        self.total.set(reply.total);
        self.phase.set(match reply.state {
            State::Pending => 1,
            State::Ready => 2,
            _ => 3,
        });
        Ok(1)
    }
    fn prepare(&self) -> Result<u64> {
        self.cached
            .set(self.lease.review_block(self.settings.cache.bytes())?);
        self.phase.set(4);
        Ok(2)
    }
    fn event(&self) -> Result<Option<Notice>> {
        let (kind, request) = match self.phase.replace(0) {
            1 => match self.exchange("state", None)?.state {
                State::Pending => {
                    self.phase.set(1);
                    return Ok(None);
                }
                State::Ready => (METADATA, 1),
                _ => (ERROR, 1),
            },
            2 => (METADATA, 1),
            3 => (ERROR, 1),
            4 => (PREPARED, 2),
            5 => (STOPPED, 3),
            _ => return Ok(None),
        };
        Ok(Some(Notice {
            kind,
            request,
            torrent: self.hash.clone(),
            index: 0,
            total: self.total.get(),
            id: "review".into(),
            url: format!("{}{ROUTE}", self.origin),
        }))
    }
    fn sample(&self, id: &str, index: i32, total: u64) -> Result<Stats> {
        if id != "review" || index != 0 || total != self.total.get() {
            return Err(FAILED.into());
        }
        let reply = self.exchange("state", None)?;
        if reply.state != State::Ready {
            return Err(FAILED.into());
        }
        let delivered = reply.delivered;
        let (last, prior) = self.last.replace((Instant::now(), delivered));
        let elapsed = last.elapsed().as_secs_f64().max(0.001);
        // Peer counts are deliberately synthetic. Delivered bytes are the
        // fixture's actual HTTP writes and can include repeated seek ranges.
        Ok(Stats {
            peers: 4,
            seeds: 2,
            downloaded: delivered.min(total),
            uploaded: 0,
            download_rate: ((delivered - prior) as f64 / elapsed) as u64,
            upload_rate: 0,
            ready: total,
            verified: delivered.min(total),
            delivered,
            total,
            cache_used: self.cached.get(),
            cache_protected: 0,
            stopped: false,
        })
    }
    fn stop(&self, id: &str) -> Result<u64> {
        if id != "review" {
            return Err(FAILED.into());
        }
        self.finish()?;
        self.phase.set(5);
        Ok(3)
    }
}
impl Drop for ReviewEngine {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[test]
fn transport_requires_isolation_exact_numeric_port_and_a_synthetic_source() {
    use serde_json::json;
    let sample = Candidate::parse(&json!({"infoHash":"1".repeat(40),"fileIdx":0})).unwrap();
    let value = Some(OsStr::new("34001"));
    assert_eq!(transport(false, None, &sample).unwrap(), None);
    assert!(transport(false, value, &sample).is_err());
    assert!(transport(true, None, &sample).is_err());
    assert_eq!(transport(true, value, &sample).unwrap(), Some(34001));
    for invalid in [
        "0",
        "1023",
        "65536",
        "-1",
        "+3000",
        "03000",
        "3000\n",
        "http://127.0.0.1:3000",
        "3000/route",
    ] {
        assert!(transport(true, Some(OsStr::new(invalid)), &sample).is_err());
    }
    for row in [
        json!({"infoHash":"a".repeat(40)}),
        json!({"infoHash":"2".repeat(40),"fileIdx":2}),
    ] {
        assert!(transport(true, value, &Candidate::parse(&row).unwrap()).is_err());
    }
}
