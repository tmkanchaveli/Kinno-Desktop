//! Profile-scoped debrid integrations. Only explicit foreground resolution
//! may request a playback link. Discovery, ordering and availability never
//! start a download, add a cloud item, or follow provider redirects.
use crate::{model::Profile, net, storage::Result};
use crate::{
    model::{Episode, Source, now},
    tasks,
};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
mod api;
mod files;
pub mod filters;
mod jobs;
#[derive(Clone, Default)]
pub(super) struct Activity {
    // Jobs hold weak references only. A failed Store::edit keeps the live
    // lease, while a committed disconnect invalidates previous jobs.
    session: std::sync::Arc<()>,
    budget: std::sync::Arc<Budget>,
}
#[derive(Default)]
struct Budget {
    starts: std::sync::Mutex<std::collections::VecDeque<std::time::Instant>>,
    resolving: std::sync::Mutex<()>,
}
impl PartialEq for Activity {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Budget {
    fn allocate(&self, wanted: usize) -> usize {
        let Ok(mut starts) = self.starts.lock() else {
            return 0;
        };
        let now = std::time::Instant::now();
        while starts
            .front()
            .is_some_and(|at| now.duration_since(*at).as_secs() >= 3600)
        {
            starts.pop_front();
        }
        let recent = starts
            .iter()
            .filter(|at| now.duration_since(**at).as_secs() < 60)
            .count();
        let n = wanted
            .min(6usize.saturating_sub(recent))
            .min(30usize.saturating_sub(starts.len()));
        starts.extend(std::iter::repeat_n(now, n));
        n
    }
}
mod presentation;
pub(crate) mod projection;
mod settings;
mod template;
pub use jobs::*;
use jobs::{Link, Scope};
pub use presentation::prepare;
use settings::{credential, limit, origin_key, setting};
pub use template::preview;
const INVALID: &str = "The debrid service returned invalid or incomplete data.";
const MISS: &str = "This source is not cached. Choose another source.";
pub use settings::*;
const STALE: &str = "The profile or debrid connection changed. Start again.";
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Provider {
    Torbox,
    Premiumize,
}

impl Provider {
    pub const ALL: [Self; 2] = [Self::Torbox, Self::Premiumize];
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.id().eq_ignore_ascii_case(raw.trim()))
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Torbox => "torbox",
            Self::Premiumize => "premiumize",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Torbox => "Torbox",
            Self::Premiumize => "Premiumize",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Torbox => "debrid_torbox_api_key",
            Self::Premiumize => "debrid_premiumize_api_key",
        }
    }
}

/// Only media-selection metadata survives parsing. Never forward add-on
/// proxies, credentials, arbitrary tracker URLs, or links in a magnet.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    details: std::sync::Arc<Details>,
    checked: Option<std::sync::Arc<Scope>>,
    size: u64,
    pub cached: Option<bool>,
}

#[derive(PartialEq, Eq)]
struct Details {
    direct: Option<Provider>,
    hash: String,
    names: Vec<String>,
    index: Option<usize>,
    episode: Option<(u32, u32)>,
    release: String,
    parsed: Value,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default().trim()
}
fn unsigned(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| text(v).parse().ok())
}

fn hash(raw: &str) -> Option<String> {
    let value = raw.trim().to_ascii_lowercase();
    match value.len() {
        40 if value.bytes().all(|b| b.is_ascii_hexdigit()) => Some(value),
        32 if value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)) =>
        {
            Some(value)
        }
        _ => None,
    }
}

impl Candidate {
    pub fn parse(stream: &Value) -> Option<Self> {
        if !projection::supported(stream) {
            return None;
        }
        let resolve = &stream["clientResolve"];
        let direct = if resolve.is_null() {
            None
        } else {
            if !text(&resolve["type"]).eq_ignore_ascii_case("debrid") || resolve["isCached"] != true
            {
                return None;
            }
            Some(Provider::parse(text(&resolve["service"]))?)
        };
        let mut key = None;
        let mut index = None;
        let mut consider = |raw: &str| {
            let next = hash(raw)?;
            if key.as_ref().is_some_and(|k| *k != next) {
                return None;
            }
            key = Some(next);
            Some(())
        };
        for owner in [resolve, stream] {
            if !owner["infoHash"].is_null() {
                consider(text(&owner["infoHash"]))?
            }
            if !owner["fileIdx"].is_null() {
                let raw = &owner["fileIdx"];
                if let Some(s) = raw.as_str()
                    && !s.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let next = usize::try_from(unsigned(raw)?).ok()?;
                if next > i32::MAX as usize {
                    return None;
                }
                if index.is_some_and(|i| i != next) {
                    return None;
                }
                index = Some(next);
            }
        }
        for field in [
            &resolve["magnetUri"],
            &stream["magnetUri"],
            &stream["url"],
            &stream["externalUrl"],
        ] {
            if field.is_null() {
                continue;
            }
            let raw = field.as_str()?;
            if raw.is_empty() {
                continue;
            }
            if raw.len() > 8192 || raw.chars().any(char::is_control) {
                return None;
            }
            let url = Url::parse(raw).ok()?;
            if url.fragment().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
            {
                return None;
            }
            match url.scheme() {
                "magnet" => {
                    if !url.path().is_empty() || url.host().is_some() {
                        return None;
                    }
                    let mut found = false;
                    for (k, v) in url.query_pairs() {
                        if k.eq_ignore_ascii_case("xt") {
                            let normalized = v.to_ascii_lowercase();
                            consider(normalized.strip_prefix("urn:btih:")?)?;
                            found = true;
                        }
                    }
                    if !found {
                        return None;
                    }
                }
                "torrent" => {
                    consider(url.host_str()?)?;
                    let segment = url.path().trim_matches('/');
                    if !segment.is_empty() {
                        if !segment.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        let next = segment.parse::<usize>().ok()?;
                        if next > i32::MAX as usize {
                            return None;
                        }
                        if index.is_some_and(|i| i != next) {
                            return None;
                        }
                        index = Some(next)
                    }
                }
                _ => return None,
            }
        }
        let hints = &stream["behaviorHints"];
        let raw = &resolve["stream"]["raw"];
        let mut names = Vec::new();
        for name in [&resolve["filename"], &raw["filename"], &hints["filename"]] {
            let name = text(name);
            if name.len() > 1024 || name.chars().any(char::is_control) || !projection::safe(name) {
                return None;
            }
            if !name.is_empty() && !names.iter().any(|n| n == name) {
                names.push(name.to_owned())
            }
        }
        let episode = match (unsigned(&resolve["season"]), unsigned(&resolve["episode"])) {
            (Some(s), Some(e)) if e > 0 => Some((u32::try_from(s).ok()?, u32::try_from(e).ok()?)),
            _ => None,
        };
        let release = [
            text(&resolve["torrentName"]),
            text(&raw["torrentName"]),
            text(&stream["name"]),
            text(&stream["title"]),
            text(&stream["description"]),
        ]
        .into_iter()
        .filter(|s| !s.is_empty() && projection::safe(s))
        .collect::<Vec<_>>()
        .join("\n");
        let mut parsed = json!({});
        for k in [
            "parsed_title",
            "group",
            "quality",
            "resolution",
            "codec",
            "hdr",
            "audio",
            "channels",
            "languages",
            "bit_depth",
            "year",
            "network",
            "edition",
            "duration",
            "seasons",
            "episodes",
        ] {
            if projection::metadata(&raw["parsed"][k]) {
                parsed[k] = raw["parsed"][k].clone()
            }
        }
        for (key, value) in [
            ("parsed_title", &raw["parsed"]["parsedTitle"]),
            ("parsed_title", &resolve["title"]),
            ("parsed_title", &stream["title"]),
            ("folderSize", &raw["folderSize"]),
            ("indexer", &raw["indexer"]),
            ("network", &raw["network"]),
        ] {
            if parsed[key].is_null() && projection::metadata(value) {
                parsed[key] = value.clone()
            }
        }
        if release.len() > 8192 || parsed.to_string().len() > 8192 {
            return None;
        }
        Some(Self {
            checked: None,
            details: std::sync::Arc::new(Details {
                direct,
                hash: key?,
                names,
                index,
                episode,
                release,
                parsed,
            }),
            size: unsigned(&raw["size"])
                .or_else(|| unsigned(&hints["videoSize"]))
                .unwrap_or_default(),
            cached: direct.map(|_| true),
        })
    }

    pub(crate) fn matches_episode(&self, ep: &Episode) -> bool {
        !ep.unavailable
            && self
                .details
                .episode
                .is_none_or(|(season, number)| ep.number == number && ep.season == season)
    }
    pub fn filename(&self) -> &str {
        self.details.names.first().map_or("", String::as_str)
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn provider(&self) -> Option<Provider> {
        self.details.direct
    }
}
