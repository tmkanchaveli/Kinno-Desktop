//! Account-private snapshot state. No credentials in progress reports.
use super::*;
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use time::{Date, macros::format_description};

pub(super) const UNMAPPED: &str =
    "Could not verify this Trakt episode. Refresh episode details and try again.";
#[derive(Clone)]
pub struct SyncProgress(Arc<Mutex<&'static str>>);
impl SyncProgress {
    pub fn label(&self) -> String {
        self.0.lock().map(|v| v.to_string()).unwrap_or_default()
    }
    pub(super) fn set(&self, label: &'static str) {
        if let Ok(mut state) = self.0.lock() {
            *state = label;
        }
    }
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct State {
    activity: [u64; 5],
    layout: u64,
    checked_ms: u64,
    pub resets: BTreeMap<String, u64>,
    // A partial History read is never cached. Retry it even when activity is unchanged.
    #[serde(skip)]
    pub deferred: BTreeSet<String>,
}
impl State {
    pub fn from_activity(data: &Value, plan: &Plan) -> Result<Self> {
        let mut result = Self {
            layout: plan.layout,
            checked_ms: now(),
            ..Default::default()
        };
        for (dst, field) in result.activity.iter_mut().zip([
            &data["all"],
            &data["movies"]["watched_at"],
            &data["episodes"]["watched_at"],
            &data["movies"]["paused_at"],
            &data["episodes"]["paused_at"],
        ]) {
            if !field.is_null() {
                *dst = feeds::stamp(field).filter(|v| *v > 0).ok_or(INVALID)?;
            }
        }
        if result.activity == [0; 5] {
            return Err(INVALID.into());
        }
        Ok(result)
    }
    pub fn matches(&self, new: &Self) -> bool {
        self.activity[0] > 0 && self.activity == new.activity && self.layout == new.layout
    }
}

// A completed local play can end during the credits. Keep the measured
// runtime and pending local edit when Trakt confirms the same completion.
pub(super) fn confirms_played_end(local: &Progress, incoming: &Progress) -> bool {
    local.completed
        && !local.source_identity.is_empty()
        && local.duration_ms > 1
        && local.position_ms <= local.duration_ms
        && local.duration_ms - local.position_ms <= (local.duration_ms / 20).max(1)
        && incoming.completed
        && incoming.source_identity.is_empty()
        && incoming.duration_ms > 0
        && incoming.position_ms == incoming.duration_ms
        && incoming.updated_ms >= local.updated_ms
}

pub(super) fn same_watch_different_runtime(local: &Progress, incoming: &Progress) -> bool {
    let at_end = |v: &Progress| {
        v.completed && v.position_ms == v.duration_ms && v.source_identity.is_empty()
    };
    local.updated_ms > 0
        && local.updated_ms == incoming.updated_ms
        && local.duration_ms != incoming.duration_ms
        && at_end(local)
        && at_end(incoming)
}

pub(super) fn receipt(value: &Progress) -> [u64; 4] {
    [
        value.updated_ms,
        value.position_ms,
        value.duration_ms,
        u64::from(value.completed),
    ]
}
// Only retract values this Trakt account actually imported. The external
// marker alone could equally describe another tracker.
pub(super) fn apply_reset(p: &mut Profile, index: usize, reset: u64) -> usize {
    let Some(account) = p.tracking.accounts.get_mut(&Trakt) else {
        return 0;
    };
    let title = &p.titles[index];
    let mut changed = 0;
    for ep in &title.episodes {
        let key = title.episode_key(ep);
        let Some(&imported) = account.trakt_imports.get(&key) else {
            continue;
        };
        if imported[0] >= reset || p.pending.contains(&key) || p.conflicts.contains_key(&key) {
            continue;
        }
        account.trakt_imports.remove(&key);
        if p.replica.external.contains(&key)
            && p.progress
                .get(&key)
                .is_some_and(|v| v.source_identity.is_empty() && receipt(v) == imported)
        {
            p.progress.remove(&key);
            p.replica.external.remove(&key);
            if p.interrupted.as_ref() == Some(&key) {
                p.interrupted = None;
            }
            changed += 1;
        }
    }
    changed
}

type Number = (u32, u32);
type Entries = BTreeMap<Number, Hint>;
#[derive(Clone, PartialEq, Serialize, Deserialize, Hash)]
pub(super) struct Hint {
    title: String,
    day: Option<i32>,
}
impl Hint {
    fn new(title: &str, released: &str) -> Self {
        let mut title = title
            .chars()
            .take(160)
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>();
        if title.chars().all(|c| c.is_ascii_digit())
            || ["episode", "ep", "special", "chapter", "part"]
                .into_iter()
                .any(|prefix| {
                    title
                        .strip_prefix(prefix)
                        .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
                })
        {
            title.clear();
        }
        let day = released
            .get(..10)
            .and_then(|s| Date::parse(s, format_description!("[year]-[month]-[day]")).ok())
            .map(|d| d.to_julian_day());
        Self { title, day }
    }
    fn resolve(&self, source: Number, dest: &Entries) -> Result<Number> {
        // Never flatten seasons. A missing special can shift every later episode.
        let mut best = 0;
        let mut result = None;
        for (&key, hint) in dest {
            if (source.0 == 0) != (key.0 == 0) {
                continue;
            }
            let date = self.day.zip(hint.day).map(|(a, b)| a.abs_diff(b));
            if date.is_some_and(|d| d > 2) {
                continue;
            }
            let comparable = !self.title.is_empty() && !hint.title.is_empty();
            let title = comparable && self.title == hint.title;
            let score = match (title, date) {
                (true, Some(0)) => 6,
                (true, Some(_)) => 5,
                (true, None) => 4,
                (_, Some(_)) => 2,
                _ if key == source && !comparable => 1,
                _ => continue,
            };
            if score > best {
                best = score;
                result = Some(key);
            } else if score == best {
                result = None;
            }
        }
        result.ok_or_else(|| UNMAPPED.into())
    }
}
fn anime(t: &Title) -> bool {
    t.kind == "anime"
        || t.genres.iter().any(|g| g.eq_ignore_ascii_case("anime"))
        || std::iter::once(&t.id).chain(&t.external_ids).any(|id| {
            matches!(
                id.split_once(':').map(|p| p.0),
                Some("anilist" | "kitsu" | "mal" | "anidb")
            )
        })
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Mapping {
    Direct,
    Check(Hint),
}
pub(super) fn mapping(t: &Title, e: &Episode) -> Result<Mapping> {
    let mut matches = t
        .episodes
        .iter()
        .filter(|item| item.id == e.id || (item.season, item.number) == (e.season, e.number));
    let entry = matches.next().ok_or(UNMAPPED)?;
    if matches.next().is_some()
        || entry.unavailable
        || entry.id != e.id
        || (entry.season, entry.number) != (e.season, e.number)
    {
        return Err(UNMAPPED.into());
    }
    let canonical = e.id == format!("{}:{}:{}", t.id, e.season, e.number);
    if canonical
        && (t.provider == "tracker" && !t.metadata
            || e.season == 1 && !anime(t) && t.episodes.iter().all(|item| item.season <= 1))
    {
        return Ok(Mapping::Direct);
    }
    Ok(Mapping::Check(Hint::new(&entry.title, &entry.released)))
}
pub(super) fn outgoing(client: &mut Client<'_>, change: &Change) -> Result<Option<Change>> {
    let Some(number) = change.episode else {
        return Ok(None);
    };
    match change.trakt.as_ref().ok_or(UNMAPPED)? {
        Mapping::Direct => Ok(None),
        Mapping::Check(hint) => {
            let remote = catalog(client, &change.ids)?;
            let mut mapped = change.clone();
            mapped.episode = Some(hint.resolve(number, &remote)?);
            Ok(Some(mapped))
        }
    }
}
fn catalog(client: &mut Client<'_>, ids: &Value) -> Result<Entries> {
    let id = if let Some(v) = ids["trakt"].as_u64().filter(|v| *v > 0) {
        v.to_string()
    } else {
        ids["imdb"]
            .as_str()
            .filter(|v| crate::tmdb::imdb(v))
            .ok_or(UNMAPPED)?
            .to_owned()
    };
    let data = client.get(&format!("/shows/{id}/seasons?extended=full,episodes"))?;
    let mut remote = Entries::new();
    for season in feeds::rows(&data)? {
        let s = season["number"]
            .as_u64()
            .filter(|n| *n <= 100_000)
            .ok_or(UNMAPPED)? as u32;
        for ep in feeds::rows(&season["episodes"])? {
            let n = ep["number"]
                .as_u64()
                .filter(|n| (1..=100_000).contains(n))
                .ok_or(UNMAPPED)? as u32;
            let hint = Hint::new(
                ep["title"].as_str().unwrap_or_default(),
                ep["first_aired"].as_str().unwrap_or_default(),
            );
            if (!ep["season"].is_null() && ep["season"] != s)
                || remote.len() >= 10_000
                || remote.insert((s, n), hint).is_some()
            {
                return Err(UNMAPPED.into());
            }
        }
    }
    if remote.is_empty() {
        return Err(UNMAPPED.into());
    }
    Ok(remote)
}

pub(super) struct Plan {
    pub progress: SyncProgress,
    pub previous: Option<ArcSnapshot>,
    pub can_reuse: bool,
    layout: u64,
    local: HashMap<String, Vec<Arc<Entries>>>,
    verify: BTreeSet<String>,
}
impl Plan {
    pub fn new(p: &Profile) -> Self {
        let a = &p.tracking.accounts[&Trakt];
        let previous = a.snapshot.clone().or_else(|| a.trakt_history.clone());
        let mut local: HashMap<String, Vec<Arc<Entries>>> = HashMap::new();
        let mut verify = BTreeSet::new();
        // The same Trakt activity can map differently after an add-on refresh.
        // This is a cache invalidator only, never evidence of title identity.
        let mut layout = DefaultHasher::new();
        for t in &p.titles {
            if t.kind != "series"
                || t.server.is_some()
                || matches!(
                    t.provider.as_str(),
                    "local" | "fixture" | "server" | "offline"
                )
                || !(anime(t) || t.metadata && t.episodes.iter().any(|e| e.season > 1))
            {
                continue;
            }
            let entries = Arc::new(
                t.episodes
                    .iter()
                    .filter(|e| e.number > 0)
                    .map(|e| ((e.season, e.number), Hint::new(&e.title, &e.released)))
                    .collect::<Entries>(),
            );
            let check = anime(t);
            entries.hash(&mut layout);
            check.hash(&mut layout);
            for id in std::iter::once(&t.id).chain(&t.external_ids) {
                id.hash(&mut layout);
                if check {
                    verify.insert(id.clone());
                }
                let layouts = local.entry(id.clone()).or_default();
                if !layouts.last().is_some_and(|v| Arc::ptr_eq(v, &entries)) {
                    layouts.push(entries.clone());
                }
            }
        }
        let can_reuse = !a.trakt_retry
            && previous
                .as_ref()
                .and_then(|s| s.0.trakt.as_ref())
                .is_some_and(|s| a.last_sent.as_ref().is_none_or(|c| c.at_ms < s.checked_ms));
        Self {
            progress: SyncProgress(Arc::new(Mutex::new("Checking Trakt account…"))),
            previous,
            can_reuse,
            layout: layout.finish(),
            local,
            verify,
        }
    }
    pub fn map(&self, client: &mut Client<'_>, feed: &mut Snapshot, history: bool) -> Result<()> {
        let mut requests = 0;
        let mut defer = |title: &Title| -> Result<()> {
            let state = feed.trakt.as_mut().filter(|_| history).ok_or(UNMAPPED)?;
            state.deferred.insert(title.key());
            Ok(())
        };
        for t in &mut feed.titles {
            if t.kind != "series" || t.episodes.is_empty() {
                continue;
            }
            let mut matching = std::iter::once(&t.id)
                .chain(&t.external_ids)
                .filter_map(|id| self.local.get(id))
                .flatten();
            let Some(dest) = matching.next() else {
                continue;
            };
            // Identical numbering and hints let History verify episodes once.
            // Only project_feed can authorize the actual IMDb/TMDB pair.
            if dest.is_empty() || !matching.all(|v| Arc::ptr_eq(v, dest) || history && v == dest) {
                defer(t)?;
                continue;
            }
            // Standard numbered episodes need no extra network round trip.
            if !std::iter::once(&t.id)
                .chain(&t.external_ids)
                .any(|k| self.verify.contains(k))
                && t.episodes
                    .iter()
                    .all(|e| dest.contains_key(&(e.season, e.number)))
            {
                continue;
            }
            if requests >= 16 {
                return Err(
                    "Too many series need Trakt verification. Your last snapshot is unchanged."
                        .into(),
                );
            }
            self.progress.set("Checking Trakt episode numbers…");
            requests += 1;
            let remote = catalog(client, &writes::target(Trakt, t)?)?;
            // Resolve the entire series before moving any keys or applying a reset.
            let mut seen = BTreeSet::new();
            let numbers = t
                .episodes
                .iter()
                .map(|ep| {
                    let from = (ep.season, ep.number);
                    let to = remote.get(&from)?.resolve(from, dest).ok()?;
                    (dest[&to].resolve(to, &remote).ok()? == from && seen.insert(to)).then_some(to)
                })
                .collect::<Option<Vec<_>>>();
            let Some(numbers) = numbers else {
                defer(t)?;
                continue;
            };
            let mut remapped = Vec::new();
            let prefix = t.key();
            for (ep, to) in t.episodes.iter_mut().zip(numbers) {
                let from = (ep.season, ep.number);
                if from == to {
                    continue;
                }
                let key = format!("{prefix}|{}", ep.id);
                ep.season = to.0;
                ep.number = to.1;
                ep.id = format!("{}:{}:{}", t.id, to.0, to.1);
                remapped.push((
                    format!("{prefix}|{}", ep.id),
                    feed.progress.remove(&key).ok_or(INVALID)?,
                    feed.percent.remove(&key),
                    feed.rewatching.remove(&key),
                ));
            }
            for (key, value, percent, rewatching) in remapped {
                if let Some(n) = percent {
                    feed.percent.insert(key.clone(), n);
                }
                if rewatching {
                    feed.rewatching.insert(key.clone());
                }
                feed.progress.insert(key, value);
            }
        }
        self.progress.set("Checking viewing progress…");
        Ok(())
    }
}
