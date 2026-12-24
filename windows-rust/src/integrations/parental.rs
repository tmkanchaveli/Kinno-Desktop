//! Optional Windows player guide. The worker reads typed catalog identifiers
//! only. Nothing from provider prose, individual reports or voters reaches UI.
use super::{Episode, Lifetime, Profile, Title, net, tasks};
use crate::{providers, storage::Result, tmdb};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

mod network;
use network::Endpoints;
pub const KEY: &str = "show_parental_guide";
const INVALID: &str = "The parental guide is unavailable for this title.";
const TTL: Duration = Duration::from_secs(60 * 60);
const LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Nudity,
    Violence,
    Profanity,
    Alcohol,
    Frightening,
}
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Nudity => "Nudity",
            Self::Violence => "Violence",
            Self::Profanity => "Profanity",
            Self::Alcohol => "Alcohol/Drugs",
            Self::Frightening => "Frightening",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Severity {
    Severe,
    Moderate,
    Mild,
}
impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Severe => "Severe",
            Self::Moderate => "Moderate",
            Self::Mild => "Mild",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Warning {
    pub category: Category,
    pub severity: Severity,
}

#[derive(Deserialize)]
struct Guide {
    #[serde(rename = "parentsGuide")]
    categories: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    category: String,
    #[serde(rename = "severityBreakdowns")]
    votes: Option<Vec<Vote>>,
}
#[derive(Deserialize)]
struct Vote {
    #[serde(rename = "severityLevel")]
    level: String,
    #[serde(rename = "voteCount", default)]
    count: u32,
}

fn parse(body: &[u8]) -> Result<Vec<Warning>> {
    use Category::*;
    let guide: Guide = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if guide.categories.len() > 64 {
        return Err(INVALID.into());
    }
    let mut warnings = Vec::new();
    for (key, category) in [
        ("SEXUAL_CONTENT", Nudity),
        ("VIOLENCE", Violence),
        ("PROFANITY", Profanity),
        ("ALCOHOL_DRUGS", Alcohol),
        ("FRIGHTENING_INTENSE_SCENES", Frightening),
    ] {
        let Some(votes) = guide
            .categories
            .iter()
            .rev()
            .find(|r| r.category.eq_ignore_ascii_case(key))
            .and_then(|r| r.votes.as_deref())
        else {
            continue;
        };
        if votes.len() > 32 {
            return Err(INVALID.into());
        }
        let mut none = 0;
        let mut best = None;
        for vote in votes {
            if vote.level.eq_ignore_ascii_case("none") {
                none = none.max(vote.count);
                continue;
            }
            let Some(level) = [Severity::Severe, Severity::Moderate, Severity::Mild]
                .into_iter()
                .find(|level| level.label().eq_ignore_ascii_case(&vote.level))
            else {
                continue;
            };
            // For a tie within a category keep the first level in the response.
            if best.is_none_or(|(v, _)| vote.count > v) {
                best = Some((vote.count, level));
            }
        }
        if let Some((count, severity)) = best
            && count > none
        {
            warnings.push(Warning { category, severity });
        }
    }
    // Stable sort preserves desktop category order within a severity.
    warnings.sort_by_key(|w| w.severity);
    Ok(warnings)
}

#[derive(Clone, Eq, PartialEq)]
enum Lookup {
    Imdb(String),
    Tmdb { movie: bool, id: u32 },
}

fn imdb(s: &str) -> Option<&str> {
    let digits = s.strip_prefix("tt")?;
    (!digits.is_empty() && digits.len() <= 19 && digits.bytes().all(|c| c.is_ascii_digit()))
        .then_some(s)
}
fn numeric(s: &str) -> Option<u32> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>()
        .ok()
        .filter(|id| *id > 0 && *id <= i32::MAX as u32)
}

// Accept actual title and episode keys (including prefixed TMDB forms).
// Never search an arbitrary path, query, filename or free text for digits.
fn identifier(raw: &str, movie: bool) -> Option<Lookup> {
    let raw = raw.trim();
    if raw.len() > 160 || raw.contains("://") {
        return None;
    }
    let mut parts = raw.split([':', '/', '|']);
    let mut token = parts.next()?;
    if matches!(token, "movie" | "series" | "tv" | "show" | "anime") {
        token = parts.next()?;
    }
    let id = if token.eq_ignore_ascii_case("tmdb") {
        Lookup::Tmdb {
            movie,
            id: numeric(parts.next()?)?,
        }
    } else if token.eq_ignore_ascii_case("imdb") {
        Lookup::Imdb(imdb(parts.next()?)?.into())
    } else if let Some(id) = imdb(token) {
        Lookup::Imdb(id.into())
    } else if raw == token {
        Lookup::Tmdb {
            movie,
            id: numeric(token)?,
        }
    } else {
        return None;
    };
    for (n, suffix) in parts.enumerate() {
        if n >= 2 || suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    Some(id)
}

fn lookup(title: &Title, ep: &Episode) -> Option<Lookup> {
    if !matches!(
        title.kind.as_str(),
        "movie" | "series" | "show" | "anime" | "tv"
    ) || title.server.is_some()
        || title.id.is_empty()
        || matches!(title.provider.as_str(), "local" | "offline")
        || title.id.starts_with("local-")
        || title.id.starts_with("srv1:")
        || ep.unavailable
        || providers::future(&ep.released)
        || providers::future(&title.released)
        || title
            .year
            .get(..4)
            .and_then(|n| n.parse::<i32>().ok())
            .is_some_and(|year| year > time::OffsetDateTime::now_utc().year())
    {
        return None;
    }
    let mut fallback = None;
    for raw in [&title.id, &ep.id]
        .into_iter()
        .chain(title.external_ids.iter().take(32))
    {
        match identifier(raw, title.kind == "movie") {
            Some(key @ Lookup::Imdb(_)) => return Some(key),
            Some(key) if fallback.is_none() => fallback = Some(key),
            _ => {}
        }
    }
    fallback
}

pub fn enabled(p: &Profile) -> bool {
    !p.needs_pin()
        && p.settings
            .get(KEY)
            .is_none_or(|v| v.trim().eq_ignore_ascii_case("true"))
}

#[derive(Clone)]
struct Scope {
    lifetime: Lifetime,
    identity: [u8; 32],
    target: Lookup,
}
impl Scope {
    fn new(p: &Profile, t: &Title, ep: &Episode) -> Option<Self> {
        if !enabled(p) {
            return None;
        }
        let target = lookup(t, ep)?;
        let credential = match target {
            Lookup::Tmdb { .. } => Some(network::credential(p)?),
            Lookup::Imdb(_) => None,
        };
        // Keep account identity and credentials out of cached values.
        let mut hash = Sha256::new();
        hash.update([p.slot]);
        for part in [
            p.identity.owner.as_str(),
            &p.identity.server,
            &p.identity.remote_id,
            p.account.as_ref().map_or("", |a| &a.base),
            p.account.as_ref().map_or("", |a| &a.user),
            credential.unwrap_or(""),
        ] {
            hash.update(part.len().to_le_bytes());
            hash.update(part.as_bytes());
        }
        Some(Self {
            lifetime: p.tracking.lifetime.clone(),
            identity: hash.finalize().into(),
            target,
        })
    }
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.lifetime.0, &other.lifetime.0)
            && self.identity == other.identity
            && self.target == other.target
    }
}
fn session(title: &Title, ep: &Episode) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [&title.kind, &title.provider, &title.id, &ep.id] {
        hash.update(part.len().to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(ep.season.to_le_bytes());
    hash.update(ep.number.to_le_bytes());
    hash.finalize().into()
}

struct Entry {
    scope: Scope,
    endpoints: Endpoints,
    warnings: Vec<Warning>,
    expires: Instant,
}
#[derive(Clone, Default)]
pub struct Cache {
    entries: Arc<Mutex<VecDeque<Entry>>>,
    #[cfg(test)]
    fixture: Option<Endpoints>,
}
pub struct Job {
    cache: Cache,
    scope: Scope,
    session: [u8; 32],
    endpoints: Endpoints,
    credential: Option<String>,
}
pub struct Reply {
    scope: Scope,
    session: [u8; 32],
    warnings: Vec<Warning>,
}

impl Cache {
    /// Start only for an online catalog session. Drop the ticket on stop,
    /// disable or viewer switch. Review mode requires an explicit local port.
    pub fn job(&self, p: &Profile, t: &Title, ep: &Episode) -> Option<Job> {
        let scope = Scope::new(p, t, ep)?;
        let map = matches!(scope.target, Lookup::Tmdb { .. });
        #[cfg(test)]
        let endpoints = self.fixture.clone()?;
        #[cfg(not(test))]
        let endpoints = Endpoints::current(map)?;
        Some(Job {
            cache: self.clone(),
            scope,
            session: session(t, ep),
            endpoints,
            credential: if map {
                Some(network::credential(p)?.into())
            } else {
                None
            },
        })
    }
}

impl Job {
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        let cached = {
            let mut entries = self.cache.entries.lock().map_err(|_| INVALID)?;
            entries.retain(|e| e.expires > Instant::now());
            entries
                .iter()
                .find(|e| e.scope.matches(&self.scope) && e.endpoints == self.endpoints)
                .map(|e| e.warnings.clone())
        };
        let warnings = match cached {
            Some(w) => w,
            None => {
                let rows = network::fetch(&self, agent, alive)?;
                tasks::check(alive)?;
                // Absence, unsupported reports and failures should be retried
                // on the next playback instead of poisoning a session cache.
                if !rows.is_empty() {
                    let mut entries = self.cache.entries.lock().map_err(|_| INVALID)?;
                    entries
                        .retain(|e| !e.scope.matches(&self.scope) || e.endpoints != self.endpoints);
                    while entries.len() >= LIMIT {
                        entries.pop_front();
                    }
                    entries.push_back(Entry {
                        scope: self.scope.clone(),
                        endpoints: self.endpoints,
                        warnings: rows.clone(),
                        expires: Instant::now() + TTL,
                    });
                }
                rows
            }
        };
        tasks::check(alive)?;
        Ok(Reply {
            scope: self.scope,
            session: self.session,
            warnings,
        })
    }
}
impl Reply {
    pub fn warnings(&self, p: &Profile, t: &Title, ep: &Episode) -> Option<&[Warning]> {
        if self.warnings.is_empty()
            || session(t, ep) != self.session
            || !self.scope.matches(&Scope::new(p, t, ep)?)
        {
            return None;
        }
        Some(&self.warnings)
    }
}
#[cfg(test)]
mod tests;
