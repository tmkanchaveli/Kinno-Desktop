//! Read and stage actions on the selected private tracker. Rendering a choice,
//! recording a playback event or opening the outbox never sends a request.
pub use super::automatic::{
    automatic, automatic_ready, reserve_automatic, set_automatic, suspend_automatic,
};
use super::*;
use sha2::{Digest, Sha256};
const REFRESH: &str = "Refresh this tracker to check its latest status.";
const HIDDEN: &str = "The list is hidden or no longer available. Show it and refresh first.";
const PRIVATE: &str = "This title has no unique tracker ID.";
const REVOKED: &str = "Playback reporting changed. Discard this event.";
const ORDER: &str = "Review the earlier change first.";
const RESELECT: &str = "Select this tracker again before sending.";
const REVIEW: &str = "This change is waiting for review.";
const UNAVAILABLE: &str = "Select a released episode first.";

pub(super) fn safe(raw: &str, login: &Login) -> String {
    if raw.len() > 1024
        || raw.contains(['\\', '/', '?', '#', '='])
        || raw.contains("Bearer ")
        || [&login.access, &login.refresh, &login.secret, &login.client]
            .into_iter()
            .any(|s| s.len() >= 8 && raw.contains(s.as_str()))
    {
        return String::new();
    }
    raw.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(140)
        .collect::<String>()
        .trim()
        .into()
}

pub(super) fn same_lane(a: &Change, b: &Change) -> bool {
    a.ids == b.ids
        && a.movie == b.movie
        && a.episode == b.episode
        && a.grant == b.grant
        && match (&a.action, &b.action) {
            (Action::List(k, _), Action::List(v, _)) => k == v,
            (Action::Rating { .. }, Action::Rating { .. })
            | (Action::Watched(_), Action::Watched(_))
            | (Action::Watchlist(_), Action::Watchlist(_))
            | (Action::Scrobble(..), Action::Scrobble(..)) => true,
            _ => false,
        }
}
pub(super) fn record_success(account: &mut Account) {
    let Some(change) = &account.last_sent else {
        return;
    };
    if matches!(change.action, Action::Scrobble(..)) {
        return;
    }
    account.confirmed.retain(|v| !same_lane(v, change));
    while account.confirmed.len() >= 512 {
        account.confirmed.pop_front();
    }
    account.confirmed.push_back(change.clone());
}
pub(super) fn can_send(p: &Profile, provider: Provider, change: &Change) -> Result<()> {
    if matches!(change.action, Action::Rating { .. }) {
        return personal::validate(p, provider, change);
    }
    let tracking = &p.tracking;
    if let Some(id) = &change.grant {
        let playback = matches!(change.action, Action::Scrobble(..))
            || matches!(provider, AniList | PublicMetaDb)
                && matches!(change.action, Action::Watched(true));
        if !change.selected || !playback || grant(p, provider).is_none_or(|grant| grant.id != *id) {
            return Err(REVOKED.into());
        }
        return change.payload(provider).map(|_| ());
    }
    tracking.destination(provider, change.library())?;
    let a = tracking.accounts.get(&provider).ok_or(MISSING)?;
    if change.selected && (change.viewer.is_none() || viewer(p, provider) != change.viewer) {
        return Err(STALE.into());
    }
    if change.selected
        && Some(provider)
            != if change.library() {
                tracking.effective_library()
            } else {
                tracking.effective_progress()
            }
    {
        return Err(RESELECT.into());
    }
    if let Action::List(id, _) = &change.action {
        let list = tracking
            .snapshot(provider)
            .and_then(|s| s.lists.iter().find(|l| &l.id == id))
            .ok_or(HIDDEN)?;
        if change.selected
            && (change.list_name.is_empty() || safe(&list.name, &a.login) != change.list_name)
        {
            return Err("The list changed. Discard this change and choose the list again.".into());
        }
    }
    if change.selected
        && matches!(change.action, Action::Watchlist(_))
        && matches!(provider, AniList | Simkl | WeTrakr)
    {
        let s = tracking.snapshot(provider).ok_or(REFRESH)?;
        let current = lookup(s, change.movie, &change.ids, provider)?;
        if status_changed(s, provider, current) {
            return Err("The title has a different status. Check it before changing lists.".into());
        }
    }
    change.payload(provider).map(|_| ())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Grant {
    pub(super) id: String,
    viewer: String,
}
fn context(p: &Profile, provider: Provider, secondary: bool) -> Option<String> {
    if p.needs_pin()
        || !p.tracking.connected(provider)
        || if secondary {
            p.tracking.progress == Some(provider)
        } else {
            p.tracking.effective_progress() != Some(provider)
        }
    {
        return None;
    }
    viewer(p, provider)
}
pub(super) fn viewer(p: &Profile, provider: Provider) -> Option<String> {
    let login = &p.tracking.accounts.get(&provider)?.login;
    let kinno = p.account.as_ref().map(|a| (&a.base, &a.user, &a.device));
    let state = serde_json::to_vec(&(
        p.slot,
        &p.identity.owner,
        &p.identity.remote_id,
        &p.identity.server,
        kinno,
        provider,
        sources::fingerprint(login),
    ))
    .ok()?;
    Some(format!("{:x}", Sha256::digest(state)))
}
pub fn reporting(p: &Profile, provider: Provider) -> bool {
    p.tracking.progress == Some(provider) && grant(p, provider).is_some()
}
pub fn additional(p: &Profile, provider: Provider) -> bool {
    p.tracking.progress != Some(provider) && grant(p, provider).is_some()
}
pub(super) fn grant(p: &Profile, provider: Provider) -> Option<&Grant> {
    let a = p.tracking.accounts.get(&provider)?;
    let secondary = p.tracking.progress != Some(provider);
    let grant = if secondary {
        a.additional.as_ref()
    } else {
        a.reporting.as_ref()
    }?;
    (!grant.id.is_empty() && context(p, provider, secondary).as_ref() == Some(&grant.viewer))
        .then_some(grant)
}
pub fn set_reporting(p: &mut Profile, provider: Provider, on: bool) -> Result<()> {
    set_grant(p, provider, on, false)
}
pub fn set_additional(p: &mut Profile, provider: Provider, on: bool) -> Result<()> {
    set_grant(p, provider, on, true)
}
fn set_grant(p: &mut Profile, provider: Provider, on: bool, secondary: bool) -> Result<()> {
    let scope = Scope::new(p, provider)?;
    let secondary_slot = p.tracking.progress != Some(provider);
    if secondary != secondary_slot {
        return if on {
            Err(if secondary {
                "This account already handles progress."
            } else {
                RESELECT
            }
            .into())
        } else {
            Ok(())
        };
    }
    let _lease = if !on && automatic(p, provider) {
        None
    } else {
        Some(scope.acquire()?)
    };
    if on && grant(p, provider).is_some() {
        return Ok(());
    }
    let next = if on {
        let viewer =
            context(p, provider, secondary).ok_or(if secondary { MISSING } else { RESELECT })?;
        let id = crate::instance::nonce().map_err(|_| "Unable to enable playback reporting.")?;
        Some(Grant { id, viewer })
    } else {
        None
    };
    let account = p.tracking.accounts.get_mut(&provider).ok_or(MISSING)?;
    if (if secondary {
        &account.additional
    } else {
        &account.reporting
    }) != &next
    {
        account.revoke_auto();
        if secondary {
            account.additional = next
        } else {
            account.reporting = next
        }
        p.tracking.bump(provider);
    }
    Ok(())
}
#[derive(Clone)]
pub struct Playback {
    pub provider: Provider,
    grant: String,
    epoch: u64,
    automatic: Option<(String, u64)>,
    lifetime: Lifetime,
}
pub fn playback(p: &Profile) -> Option<Playback> {
    let provider = p.tracking.effective_progress()?;
    recorder(p, provider)
}
/// Primary first, then only specifically approved secondary destinations.
/// Capture once per playback session. Do not add newly enabled recipients
/// to a player which was already running.
pub fn playbacks(p: &Profile) -> Vec<Playback> {
    playback(p)
        .into_iter()
        .chain(
            Provider::ALL
                .into_iter()
                .filter(|&v| Some(v) != p.tracking.progress)
                .filter_map(|v| recorder(p, v)),
        )
        .collect()
}
fn recorder(p: &Profile, provider: Provider) -> Option<Playback> {
    let grant = grant(p, provider)?.id.clone();
    let epoch = p.tracking.accounts.get(&provider)?.gate.current();
    Some(Playback {
        provider,
        grant,
        epoch,
        automatic: super::automatic::stamp(p, provider),
        lifetime: p.tracking.lifetime.clone(),
    })
}
impl Playback {
    pub fn provider(&self) -> Provider {
        self.provider
    }
    pub fn restart_on_seek(&self) -> bool {
        matches!(self.provider, Trakt | MdbList)
    }
    pub fn queue(
        &self,
        p: &mut Profile,
        t: &Title,
        ep: Option<&Episode>,
        phase: Phase,
        progress: &Progress,
    ) -> Result<bool> {
        if !Arc::ptr_eq(&self.lifetime.0, &p.tracking.lifetime.0)
            || recorder(p, self.provider).is_none_or(|next| {
                next.epoch != self.epoch
                    || next.provider != self.provider
                    || next.grant != self.grant
                    || self.automatic.is_some() && next.automatic != self.automatic
            })
        {
            return Err(REVOKED.into());
        }
        if progress.duration_ms == 0 || progress.position_ms > progress.duration_ms {
            return Err("Wait for measured playback time.".into());
        }
        let percent = 100. * progress.position_ms as f64 / progress.duration_ms as f64;
        let before = p.tracking.pending(self.provider);
        coordinate(t, ep)?;
        p.tracking.queue(
            self.provider,
            t,
            ep,
            Action::Scrobble(phase, percent),
            progress.duration_ms,
            Some(&self.grant),
        )?;
        let added = p.tracking.pending(self.provider) > before;
        if added
            && let Some(stamp) = self.automatic.as_ref()
            && super::automatic::stamp(p, self.provider).as_ref() == Some(stamp)
        {
            let account = p.tracking.accounts.get_mut(&self.provider).ok_or(STALE)?;
            let live = account
                .changes
                .iter()
                .take(before)
                .take_while(|c| c.automatic.as_ref() == Some(stamp))
                .count();
            // Keep held Trakt playback for manual review, behind fresh measured
            // events. Never overtake a manual edit or an uncertain reservation.
            let held_only = self.provider == Trakt && (!account.reserved || live > 0)
                && account.changes.iter().take(before).skip(live).all(|c| {
                    c.auto_playback && c.grant.as_ref() == Some(&self.grant)
                        && matches!(c.action, Action::Scrobble(..))
                });
            if live == before || held_only {
                let mut change = account.changes.pop_back().ok_or(STALE)?;
                change.automatic = Some(stamp.clone());
                change.auto_playback = self.provider == Trakt;
                account.changes.insert(live, change);
            }
        }
        Ok(added)
    }
}

#[derive(Clone)]
pub struct Pending {
    pub provider: Provider,
    pub title: String,
    pub label: String,
    pub queued_ms: u64,
    pub uncertain: bool,
    pub playback: bool,
    pub can_send: bool,
    pub reason: String,
    scope: Arc<Scope>,
    index: usize,
    original: Change,
}
fn code(ep: Option<(u32, u32)>) -> String {
    ep.map_or_else(String::new, |(s, n)| format!(" · S{s} E{n}"))
}
fn description(c: &Change) -> String {
    let action = match &c.action {
        Action::Rating {
            value: Some(n),
            create_completed: true,
            ..
        } => format!("Rate {n}/10 and mark completed if new"),
        Action::Rating { value: Some(n), .. } => format!("Rate {n}/10"),
        Action::Rating { value: None, .. } => "Remove personal rating".into(),
        Action::Watchlist(true) => "Add to watchlist".into(),
        Action::Watchlist(false) => "Remove from watchlist".into(),
        Action::List(_, on) => {
            let list = if c.list_name.is_empty() {
                "list"
            } else {
                &c.list_name
            };
            format!("{} {list}", if *on { "Add to" } else { "Remove from" })
        }
        Action::Watched(true) => "Mark watched".into(),
        Action::Watched(false) => "Mark unwatched".into(),
        Action::Scrobble(phase, n) => {
            let verb = match phase {
                Phase::Start => "Started",
                Phase::Pause => "Paused",
                Phase::Stop => "Stopped",
            };
            format!("{verb} · {n:.1}%")
        }
    };
    format!("{action}{}", code(c.episode))
}
pub fn pending(p: &Profile, provider: Provider) -> Vec<Pending> {
    let Ok(scope) = Scope::new(p, provider) else {
        return vec![];
    };
    let scope = Arc::new(scope);
    let Some(account) = p.tracking.accounts.get(&provider) else {
        return vec![];
    };
    let busy = scope
        .lifetime
        .0
        .lock()
        .map_or(true, |busy| busy.contains(&provider));
    account
        .changes
        .iter()
        .enumerate()
        .map(|(index, c)| {
            let reason = if index != 0 {
                ORDER.into()
            } else if busy {
                "Wait for the current request.".into()
            } else if account.retry_ms > now() {
                "The tracker asked Kinno to wait.".into()
            } else {
                can_send(p, provider, c).err().unwrap_or_default()
            };
            let mut title = safe(&c.title, &account.login);
            if title.is_empty() {
                title = if c.movie {
                    "Movie".into()
                } else {
                    "Series".into()
                };
                for field in [
                    "imdb", "tmdb", "anilist", "tvdb", "mal", "simkl", "trakt", "kitsu",
                ] {
                    let id = c.ids[field]
                        .as_u64()
                        .map(|n| n.to_string())
                        .or_else(|| c.ids[field].as_str().map(String::from));
                    if let Some(id) = id
                        && id.len() <= 24
                        && writes::numeric(id.strip_prefix("tt").unwrap_or(&id))
                    {
                        title = format!("{title} · {} {id}", field.to_uppercase());
                        break;
                    }
                }
            }
            Pending {
                provider,
                title,
                label: description(c),
                queued_ms: c.at_ms,
                uncertain: index == 0 && account.reserved,
                playback: c.grant.is_some() || matches!(c.action, Action::Scrobble(..)),
                can_send: reason.is_empty(),
                reason,
                scope: scope.clone(),
                index,
                original: c.clone(),
            }
        })
        .collect()
}
impl Pending {
    fn check(&self, p: &Profile) -> Result<()> {
        self.scope.check(p)?;
        if self.provider != self.scope.provider
            || p.tracking
                .accounts
                .get(&self.provider)
                .and_then(|a| a.changes.get(self.index))
                != Some(&self.original)
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    pub fn discard(&self, p: &mut Profile) -> Result<()> {
        self.check(p)?;
        if self.index == 0 {
            return p.tracking.resolve(self.provider, false);
        }
        let _lease = self.scope.acquire()?;
        p.tracking
            .accounts
            .get_mut(&self.provider)
            .ok_or(MISSING)?
            .changes
            .remove(self.index)
            .ok_or(STALE)?;
        p.tracking.bump(self.provider);
        Ok(())
    }
    pub fn send(&self, p: &mut Profile, retry: bool) -> Result<Job> {
        self.check(p)?;
        if self.index != 0 {
            return Err(ORDER.into());
        }
        let uncertain = p.tracking.uncertain(self.provider);
        if uncertain != retry || self.uncertain != uncertain {
            return Err(DUPLICATE.into());
        }
        Job::reserve(p, self.provider, retry)
    }
}

#[derive(Clone, PartialEq)]
enum Kind {
    Watchlist,
    List(String),
    Watched,
}
#[derive(Clone)]
pub struct Choice {
    pub provider: Provider,
    pub label: String,
    pub present: Option<bool>,
    pub pending: bool,
    pub enabled: bool,
    pub reason: String,
    pub watched: bool,
    scope: Arc<Scope>,
    key: String,
    ids: Value,
    episode: Option<(u32, u32)>,
    kind: Kind,
}
fn coordinate(t: &Title, ep: Option<&Episode>) -> Result<Option<(u32, u32)>> {
    if t.kind == "movie" {
        if ep.is_some_and(|e| {
            e.unavailable
                || e.number != 0
                || !t.episodes.is_empty()
                    && !t
                        .episodes
                        .iter()
                        .any(|v| v.id == e.id && !v.unavailable && v.number == 0)
        }) || !t.episodes.is_empty() && t.episodes.iter().all(|e| e.unavailable)
        {
            return Err("This movie is not available yet.".into());
        }
        return Ok(None);
    }
    if !matches!(t.kind.as_str(), "show" | "series" | "anime") {
        return Err(PRIVATE.into());
    }
    let ep = ep
        .filter(|ep| !ep.unavailable && ep.number > 0 && !ep.id.is_empty())
        .ok_or(UNAVAILABLE)?;
    let mut matches = t
        .episodes
        .iter()
        .filter(|e| e.id == ep.id || e.season == ep.season && e.number == ep.number);
    let found = matches.next().ok_or(UNAVAILABLE)?;
    if matches.next().is_some()
        || found.unavailable
        || found.id != ep.id
        || found.season != ep.season
        || found.number != ep.number
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(Some((ep.season, ep.number)))
}
fn overlap(a: &Value, b: &Value) -> Result<bool> {
    let Some(ids) = a.as_object() else {
        return Ok(false);
    };
    let mut matched = false;
    let mut conflict = false;
    for (key, id) in ids {
        if !b[key].is_null() {
            if b[key] == *id {
                matched = true
            } else {
                conflict = true
            }
        }
    }
    if matched && conflict {
        return Err(PRIVATE.into());
    }
    Ok(matched)
}
fn lookup<'a>(
    s: &'a Snapshot,
    movie: bool,
    ids: &Value,
    provider: Provider,
) -> Result<Option<&'a Title>> {
    let mut matched = None;
    for other in &s.titles {
        if (other.kind == "movie") != movie {
            continue;
        }
        if !std::iter::once(&other.id)
            .chain(&other.external_ids)
            .any(|raw| {
                let (kind, value) = raw.split_once(':').unwrap_or(("imdb", raw));
                let id = &ids[kind];
                id.as_str() == Some(value)
                    || id.as_u64().is_some_and(|v| value.parse::<u64>() == Ok(v))
            })
        {
            continue;
        }
        let other_ids = writes::target(provider, other)?;
        if !overlap(ids, &other_ids)? || matched.replace(other).is_some() {
            return Err(PRIVATE.into());
        }
    }
    Ok(matched)
}
fn watchlist(provider: Provider, s: &Snapshot) -> Option<&str> {
    match provider {
        Trakt | MdbList => Some("watchlist"),
        WeTrakr => Some("planning"),
        Simkl => Some("plantowatch"),
        AniList => Some("PLANNING"),
        PublicMetaDb => s.watchlist.as_deref(),
    }
}
fn status_changed(s: &Snapshot, provider: Provider, title: Option<&Title>) -> bool {
    title.is_some_and(|t| {
        let key = t.key();
        s.lists
            .iter()
            .any(|l| Some(l.id.as_str()) != watchlist(provider, s) && l.titles.contains(&key))
    })
}
impl Kind {
    fn action(&self, on: bool) -> Action {
        match self {
            Kind::Watchlist => Action::Watchlist(on),
            Kind::List(id) => Action::List(id.clone(), on),
            Kind::Watched => Action::Watched(on),
        }
    }
    fn projects(
        &self,
        v: &Change,
        provider: Provider,
        feed: &Snapshot,
        ep: Option<(u32, u32)>,
    ) -> Option<bool> {
        match (self, &v.action) {
            (Self::Watchlist, Action::Watchlist(on)) => Some(*on),
            (Self::Watchlist, Action::Watched(true))
                if matches!(provider, AniList | Simkl | WeTrakr) =>
            {
                Some(false)
            }
            (Self::Watchlist, Action::List(id, on)) if watchlist(provider, feed) == Some(id) => {
                Some(*on)
            }
            (Self::List(id), Action::List(other, on)) if id == other => Some(*on),
            (Self::Watched, Action::Watched(true))
                if provider == AniList
                    && ep
                        .zip(v.episode)
                        .is_some_and(|((s, n), (a, b))| s == a && n <= b) =>
            {
                Some(true)
            }
            (Self::Watched, Action::Watched(on)) if ep == v.episode => Some(*on),
            _ => None,
        }
    }
}
struct View<'a> {
    provider: Provider,
    account: &'a Account,
    current: Option<&'a Title>,
    movie: bool,
    ids: Value,
    problem: String,
    episode: Option<(u32, u32)>,
}
impl View<'_> {
    fn projection(&self, kind: &Kind) -> Result<(bool, bool)> {
        let snapshot = &self.account.snapshot.as_ref().ok_or(REFRESH)?.0;
        let key = self.current.map(Title::key);
        let in_list = |l: &List| key.as_ref().is_some_and(|k| l.titles.contains(k));
        let mut present = match kind {
            Kind::Watched => self.current.is_some_and(|title| {
                title.episodes.iter().any(|ep| {
                    let matching = match self.episode {
                        Some((s, n)) => {
                            ep.season == s
                                && (ep.number == n || self.provider == AniList && ep.number >= n)
                        }
                        None => self.movie && ep.number == 0,
                    };
                    if !matching {
                        return false;
                    }
                    let key = title.episode_key(ep);
                    snapshot.rewatching.contains(&key)
                        || snapshot.progress.get(&key).is_some_and(|v| v.completed)
                })
            }),
            _ => {
                let id = match kind {
                    Kind::List(id) => id.as_str(),
                    _ => watchlist(self.provider, snapshot)
                        .ok_or("This account has no watchlist.")?,
                };
                let list = snapshot.lists.iter().find(|l| l.id == id);
                if list.is_none() && !matches!(self.provider, Simkl | AniList | WeTrakr) {
                    return Err(REFRESH.into());
                }
                list.is_some_and(in_list)
            }
        };
        let mut pending = false;
        for (c, waiting) in self
            .account
            .confirmed
            .iter()
            .map(|c| (c, false))
            .chain(self.account.changes.iter().map(|c| (c, true)))
        {
            let Some(on) = kind.projects(c, self.provider, snapshot, self.episode) else {
                continue;
            };
            if c.movie == self.movie && overlap(&self.ids, &c.ids)? {
                present = on;
                pending = waiting;
            }
        }
        Ok((present, pending))
    }
    fn restriction(&self, kind: &Kind, present: bool) -> Option<&'static str> {
        if self.account.changes.len() >= 512 {
            return Some("Review pending changes before adding more.");
        }
        match kind {
            Kind::Watched if self.provider == AniList => {
                if self.episode.is_some_and(|(s, n)| s != 1 || n > 10000) {
                    return Some("AniList requires verified season one numbering.");
                }
                if present {
                    return Some("AniList progress can only move forward here.");
                }
            }
            Kind::Watchlist if matches!(self.provider, Simkl | AniList | WeTrakr) => {
                if present && matches!(self.provider, Simkl | AniList) {
                    return Some("Remove this on the service to preserve viewing history.");
                }
                if self
                    .account
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| status_changed(&s.0, self.provider, self.current))
                    || (!present
                        && self.account.confirmed.iter().any(|v| {
                            matches!(v.action, Action::Watched(true))
                                && v.movie == self.movie
                                && overlap(&self.ids, &v.ids).unwrap_or(true)
                        }))
                {
                    return Some("This title already has a status on the service.");
                }
            }
            _ => {}
        }
        None
    }
}

/// Build once when the menu opens and again when its state changes.
pub fn options(p: &Profile, t: &Title, ep: Option<&Episode>) -> Vec<Choice> {
    let mut rows = vec![];
    let tracking = &p.tracking;
    let movie = t.kind == "movie";
    for (watched, provider) in [
        (false, tracking.effective_library()),
        (true, tracking.effective_progress()),
    ] {
        let Some(provider) = provider else { continue };
        let Ok(scope) = Scope::new(p, provider) else {
            continue;
        };
        let scope = Arc::new(scope);
        let Some(account) = tracking.accounts.get(&provider) else {
            continue;
        };
        let feed = account.snapshot.as_ref().map(|s| s.0.as_ref());
        let mut view = View {
            provider,
            account,
            current: None,
            ids: Value::Null,
            movie,
            problem: String::new(),
            episode: None,
        };
        if let Err(error) = (|| -> Result<()> {
            if !matches!(t.kind.as_str(), "movie" | "series" | "show" | "anime") {
                return Err(PRIVATE.into());
            }
            view.ids = writes::target(provider, t)?;
            if watched {
                view.episode = coordinate(t, ep)?;
            }
            view.current = lookup(feed.ok_or(REFRESH)?, movie, &view.ids, provider)?;
            Ok(())
        })() {
            view.problem = error;
        }
        let mut add = |kind: Kind, label: String| {
            let mut reason = view.problem.clone();
            let mut present = None;
            let mut pending = false;
            if reason.is_empty() {
                match view.projection(&kind) {
                    Ok((on, waiting)) => {
                        present = Some(on);
                        pending = waiting;
                        if pending {
                            reason = REVIEW.into()
                        } else if let Some(problem) = view.restriction(&kind, on) {
                            reason = problem.into()
                        }
                    }
                    Err(error) => reason = error,
                }
            }
            rows.push(Choice {
                provider,
                label,
                present,
                pending,
                enabled: reason.is_empty(),
                reason,
                watched,
                scope: scope.clone(),
                key: t.key(),
                ids: view.ids.clone(),
                episode: view.episode,
                kind,
            })
        };
        if watched {
            add(Kind::Watched, format!("Watched{}", code(view.episode)));
            continue;
        }
        add(Kind::Watchlist, "Watchlist".into());
        if let Some(feed) = feed {
            for list in &feed.lists {
                if Some(list.id.as_str()) == watchlist(provider, feed) {
                    continue;
                }
                let writable = match provider {
                    Trakt | MdbList => writes::numeric(&list.id),
                    PublicMetaDb => writes::valid_id(&list.id),
                    _ => false,
                };
                if writable {
                    let name = safe(&list.name, &account.login);
                    if !name.is_empty() {
                        add(Kind::List(list.id.clone()), name);
                    }
                }
            }
        }
    }
    rows
}
impl Choice {
    pub fn enqueue(&self, p: &mut Profile, t: &Title, ep: Option<&Episode>) -> Result<bool> {
        self.scope.check(p)?;
        if self.provider != self.scope.provider || self.key != t.key() {
            return Err(STALE.into());
        }
        let current = options(p, t, ep)
            .into_iter()
            .find(|c| {
                c.provider == self.provider
                    && c.kind == self.kind
                    && c.ids == self.ids
                    && c.episode == self.episode
            })
            .ok_or(STALE)?;
        if current.pending {
            return Ok(false);
        }
        if !current.enabled {
            return Err(current.reason);
        }
        if !self.enabled || self.present != current.present {
            return Err(STALE.into());
        }
        let provider = self.provider;
        let identity = viewer(p, provider).ok_or(STALE)?;
        let before = p.tracking.pending(provider);
        p.tracking.enqueue(
            provider,
            t,
            ep,
            self.kind.action(!current.present.ok_or(REFRESH)?),
        )?;
        let changed = p.tracking.pending(provider) > before;
        if changed
            && let Some(last) = p
                .tracking
                .accounts
                .get_mut(&provider)
                .and_then(|a| a.changes.back_mut())
        {
            last.selected = true;
            last.viewer = Some(identity);
        }
        Ok(changed)
    }
}
