//! Local tracker connections. The entire Tracking value belongs in a single
//! account-protected Profile. No credentials, responses or pending writes belong
//! in diagnostics, export, inherited add-ons or Kinno account sync.
use crate::{
    model::{Episode, Profile, Progress, Title, now},
    net,
    storage::Result,
    tasks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, atomic::AtomicBool},
};
use url::Url;

pub mod actions;
pub mod addons;
mod auth;
mod automatic;
pub mod badges;
pub mod callback;
pub mod choices;
pub mod comments;
pub mod debrid;
pub mod discord;
mod feeds;
pub mod history;
mod http;
pub mod lists;
mod migration;
pub mod parental;
pub mod personal;
pub mod plugins;
pub mod posters;
pub mod public_lists;
pub mod ratings;
pub mod related;
mod scoped;
mod sources;
mod trakt;
pub use trakt::SyncProgress;
pub fn migrate(p: &mut Profile, legacy: &crate::storage::Legacy) -> Result<()> {
    migration::migrate(p, legacy)?;
    badges::migrate(p, legacy);
    Ok(())
}
mod writes;
use Provider::*;
use http::Client;
use writes::Change;
pub use writes::{Action, Phase};

const INVALID: &str = "The tracker returned incomplete data. Your saved items are unchanged.";
const STALE: &str = "The profile or tracker changed. Start again.";
const MISSING: &str = "Connect this tracker first.";
const EXPIRED: &str = "Access expired. Reconnect the same tracker account.";
const DUPLICATE: &str = "Check the last change on the tracker before retrying or discarding it.";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Trakt,
    Simkl,
    MdbList,
    AniList,
    WeTrakr,
    PublicMetaDb,
}

impl Provider {
    pub const ALL: [Self; 6] = [Trakt, Simkl, MdbList, AniList, WeTrakr, PublicMetaDb];
    pub fn label(self) -> &'static str {
        match self {
            Trakt => "Trakt",
            Simkl => "Simkl",
            MdbList => "MDBList",
            AniList => "AniList",
            WeTrakr => "WeTrakr",
            PublicMetaDb => "PublicMetaDB",
        }
    }
    pub fn device(self) -> bool {
        !matches!(self, AniList | PublicMetaDb)
    }
}

// Runtime identity survives the clone used by Store::edit, never a profile
// replacement or a reload. Equality of persisted data ignores runtime state.
#[derive(Clone, Default)]
struct Lifetime(Arc<Mutex<Vec<Provider>>>);
impl PartialEq for Lifetime {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
struct Lease(Lifetime, Provider);
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.0.0.lock() {
            busy.retain(|p| *p != self.1);
        }
    }
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracking {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    preferences: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rating_viewer: Option<String>,
    pub library: Option<Provider>,
    pub progress: Option<Provider>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    hidden: lists::Hidden,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    authority: BTreeMap<Provider, sources::Binding>,
    copied: Vec<Provider>,
    accounts: BTreeMap<Provider, Account>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    callbacks: BTreeMap<Provider, callback::Pending>,
    revisions: BTreeMap<Provider, u64>,
    #[serde(skip)]
    lifetime: Lifetime,
    #[serde(skip)]
    ratings: ratings::Cache,
    #[serde(skip)]
    comments: comments::Cache,
    #[serde(skip)]
    posters: posters::Cache,
    #[serde(skip)]
    debrid: debrid::Activity,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Login {
    client: String,
    secret: String,
    access: String,
    refresh: String,
    expires_ms: u64,
    subject: String,
    display: String,
    // The test harness must never send a copied live token to a fixture
    // or a synthetic token to the real API.
    fixture: Option<String>,
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Account {
    login: Login,
    snapshot: Option<ArcSnapshot>,
    // History may be refreshed before the first Library read. Never turn that
    // operation into implicit list authorization or duplicate a full snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trakt_history: Option<ArcSnapshot>,
    // A once-complete cache can become ambiguous after a local catalog edit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    trakt_retry: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    trakt_imports: BTreeMap<String, [u64; 4]>,
    changes: VecDeque<Change>,
    reserved: bool,
    last_sent: Option<Change>,
    reporting: Option<actions::Grant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    additional: Option<actions::Grant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automatic: Option<(String, String)>,
    #[serde(skip)]
    gate: automatic::Gate,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    confirmed: VecDeque<Change>,
    retry_ms: u64,
}

#[derive(Clone, PartialEq)]
struct ArcSnapshot(Arc<Snapshot>);
impl Serialize for ArcSnapshot {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(s)
    }
}
impl<'de> Deserialize<'de> for ArcSnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Snapshot::deserialize(d).map(|s| Self(Arc::new(s)))
    }
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trakt: Option<trakt::State>,
    pub titles: Vec<Title>,
    pub progress: BTreeMap<String, Progress>,
    // A newer resume position must not erase an earlier completion.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    rewatching: std::collections::BTreeSet<String>,
    pub lists: Vec<List>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_lists: Vec<List>,
    #[serde(default)]
    pub lists_incomplete: bool,
    pub synced_ms: u64,
    #[serde(default)]
    pub percent: BTreeMap<String, f64>,
    #[serde(default)]
    pub watchlist: Option<String>,
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub id: String,
    pub name: String,
    pub titles: Vec<String>,
}

impl Tracking {
    pub fn connected(&self, p: Provider) -> bool {
        self.accounts
            .get(&p)
            .is_some_and(|a| !a.login.subject.is_empty() && !a.login.access.is_empty())
    }
    pub fn name(&self, p: Provider) -> Option<&str> {
        self.accounts
            .get(&p)
            .map(|a| a.login.display.as_str())
            .filter(|s| !s.is_empty())
    }
    pub fn snapshot(&self, p: Provider) -> Option<&Snapshot> {
        Some(&self.accounts.get(&p)?.snapshot.as_ref()?.0)
    }
    /// Public title identifiers from the current connection, including a
    /// history-only refresh. Looking up an alias does not import the list.
    pub fn trakt_titles(&self) -> &[Title] {
        if !self.connected(Trakt) {
            return &[];
        }
        let account = &self.accounts[&Trakt];
        account
            .snapshot
            .as_ref()
            .or(account.trakt_history.as_ref())
            .map_or(&[], |s| s.0.titles.as_slice())
    }
    pub fn pending(&self, p: Provider) -> usize {
        self.accounts.get(&p).map_or(0, |a| a.changes.len())
    }
    pub fn uncertain(&self, p: Provider) -> bool {
        self.accounts.get(&p).is_some_and(|a| a.reserved)
    }
    pub fn retry_ms(&self, p: Provider) -> u64 {
        self.accounts.get(&p).map_or(0, |a| a.retry_ms)
    }
    fn bump(&mut self, p: Provider) {
        self.callbacks.remove(&p);
        let revision = self.revisions.entry(p).or_default();
        *revision = revision.wrapping_add(1);
    }
    pub fn disconnect(&mut self, p: Provider) -> Result<()> {
        if self.pending(p) > 0 {
            return Err("Sync or discard pending tracker changes first.".into());
        }
        if let Some(mut previous) = self.accounts.remove(&p) {
            previous.revoke_auto();
            self.remember_authority(p, Some(&previous.login))
        }
        if p == Trakt {
            self.comments = comments::Cache::default();
        }
        if p == MdbList {
            self.ratings = ratings::Cache::default();
        }
        self.copied.retain(|other| *other != p);
        self.bump(p);
        Ok(())
    }
    /// Explicit user decision after a timeout, cancellation or interrupted
    /// commit. An ambiguous remote action is never replayed implicitly.
    pub fn resolve(&mut self, p: Provider, retry: bool) -> Result<()> {
        if self.lifetime.0.lock().map_err(|_| STALE)?.contains(&p) {
            return Err("Wait for the current tracker request to finish.".into());
        }
        let a = self.accounts.get_mut(&p).ok_or(MISSING)?;
        if a.changes.is_empty() {
            return Err("No change is waiting.".into());
        }
        a.hold_auto();
        if !retry {
            a.changes.pop_front();
        }
        a.reserved = false;
        self.bump(p);
        Ok(())
    }
}

#[derive(Clone)]
struct Scope {
    lifetime: Lifetime,
    slot: u8,
    owner: String,
    server: String,
    remote_id: String,
    kinno_account: Option<(String, String)>,
    provider: Provider,
    revision: u64,
}
impl Scope {
    fn new(p: &Profile, provider: Provider) -> Result<Self> {
        if p.needs_pin() {
            return Err("Unlock this profile first.".into());
        }
        Ok(Self {
            lifetime: p.tracking.lifetime.clone(),
            slot: p.slot,
            owner: p.identity.owner.clone(),
            server: p.identity.server.clone(),
            remote_id: p.identity.remote_id.clone(),
            kinno_account: p.account.as_ref().map(|a| (a.base.clone(), a.user.clone())),
            provider,
            revision: p
                .tracking
                .revisions
                .get(&provider)
                .copied()
                .unwrap_or_default(),
        })
    }
    fn check(&self, p: &Profile) -> Result<()> {
        let next = Self::new(p, self.provider)?;
        if !Arc::ptr_eq(&self.lifetime.0, &next.lifetime.0)
            || self.slot != next.slot
            || self.owner != next.owner
            || self.server != next.server
            || self.remote_id != next.remote_id
            || self.kinno_account != next.kinno_account
            || self.revision != next.revision
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    fn acquire(&self) -> Result<Lease> {
        let mut busy = self.lifetime.0.lock().map_err(|_| STALE)?;
        if busy.contains(&self.provider) {
            return Err("This tracker is already updating.".into());
        }
        busy.push(self.provider);
        Ok(Lease(self.lifetime.clone(), self.provider))
    }
}

#[derive(Clone)]
pub struct Device {
    pub code: String,
    pub url: String,
    pub next_ms: u64,
    pub expires_ms: u64,
    interval_ms: u64,
    device: String,
    scope: Arc<Scope>,
    login: Arc<Login>,
}
pub enum Outcome {
    Device(Device),
    Connected,
    Synced { titles: usize, progress: usize },
    Sent,
    Failed(String),
}

enum Request {
    Begin,
    Restore,
    Poll(Device),
    Sync(Box<lists::Plan>),
    Send(Change),
    Automatic(Change, automatic::Permit),
}

pub struct Job {
    scope: Scope,
    login: Login,
    request: Request,
    lease: Lease,
}
pub struct Reply {
    permission: Option<automatic::Permit>,
    scope: Scope,
    _lease: Lease,
    login: Login,
    outcome: Outcome,
    snapshot: Option<Snapshot>,
    retry_ms: u64,
    attempted: bool,
    sending: bool,
    revealed_list: Option<String>,
}

impl Job {
    pub fn connect(
        p: &Profile,
        provider: Provider,
        client_id: &str,
        client_secret: &str,
    ) -> Result<Self> {
        let scope = Scope::new(p, provider)?;
        let id = auth::credential(client_id)?;
        let mut login = Login::default();
        if provider.device() {
            login.client = id;
            if provider == Trakt && !client_secret.trim().is_empty() {
                login.secret = auth::credential(client_secret)?;
            }
        } else {
            login.access = id
        }
        let lease = scope.acquire()?;
        Ok(Self {
            scope,
            lease,
            login,
            request: Request::Begin,
        })
    }
    pub fn poll(p: &Profile, d: &Device) -> Result<Self> {
        d.scope.check(p)?;
        let scope = d.scope.as_ref().clone();
        let lease = scope.acquire()?;
        Ok(Self {
            scope,
            lease,
            login: d.login.as_ref().clone(),
            request: Request::Poll(d.clone()),
        })
    }
    pub fn sync(p: &Profile, provider: Provider) -> Result<Self> {
        let mut job = Self::prepare(p, provider)?;
        if provider == Trakt
            && let Request::Sync(plan) = &mut job.request
        {
            plan.trakt = Some(trakt::Plan::new(p));
        }
        Ok(job)
    }
    pub fn progress(&self) -> Option<SyncProgress> {
        match &self.request {
            Request::Sync(plan) => Some(plan.trakt.as_ref()?.progress.clone()),
            _ => None,
        }
    }
    fn prepare(p: &Profile, provider: Provider) -> Result<Self> {
        let scope = Scope::new(p, provider)?;
        if !p.tracking.connected(provider) {
            return Err(MISSING.into());
        }
        let account = p.tracking.accounts.get(&provider).ok_or(MISSING)?;
        if account.retry_ms > now() {
            return Err("The tracker asked Kinno to wait. Try again later.".into());
        }
        let lease = scope.acquire()?;
        Ok(Self {
            scope,
            lease,
            login: account.login.clone(),
            request: Request::Sync(Box::new(lists::Plan::new(&p.tracking, provider, account))),
        })
    }
    /// Call inside Store::edit and dispatch only after the reservation commits.
    pub fn send(p: &mut Profile, provider: Provider) -> Result<Self> {
        Self::reserve(p, provider, false)
    }
    fn reserve(p: &mut Profile, provider: Provider, retry: bool) -> Result<Self> {
        Self::reserve_inner(p, provider, retry, false)
    }
    fn reserve_inner(
        p: &mut Profile,
        provider: Provider,
        retry: bool,
        automatic: bool,
    ) -> Result<Self> {
        let mut job = Self::prepare(p, provider)?;
        if let Some(change) = p
            .tracking
            .accounts
            .get(&provider)
            .and_then(|a| a.changes.front())
        {
            actions::can_send(p, provider, change)?
        }
        let account = p.tracking.accounts.get_mut(&provider).ok_or(MISSING)?;
        if account.reserved != retry {
            return Err(DUPLICATE.into());
        }
        job.request = Request::Send(
            account
                .changes
                .front()
                .ok_or("There are no pending changes.")?
                .clone(),
        );
        if !automatic {
            account.hold_auto()
        }
        account.reserved = true;
        if retry {
            // An interrupted retry must invalidate its confirmation even when
            // the durable reservation was already set before this attempt.
            p.tracking.bump(provider);
            job.scope.revision = p.tracking.revisions[&provider];
        }
        Ok(job)
    }
    pub fn fixture(mut self, base: &str) -> Result<Self> {
        let url = net::endpoint(base)?;
        if !net::isolated() || url.path() != "/" || url.query().is_some() {
            return Err(STALE.into());
        }
        let origin = url.origin().ascii_serialization();
        if !matches!(self.request, Request::Begin) && self.login.fixture.as_ref() != Some(&origin) {
            return Err(STALE.into());
        }
        self.login.fixture = Some(origin);
        Ok(self)
    }
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        self.environment()?;
        let Self {
            scope,
            mut login,
            request,
            lease,
        } = self;
        let sending = matches!(request, Request::Send(_) | Request::Automatic(..));
        let revealed_list = match &request {
            Request::Sync(plan) => plan.reveal.clone(),
            _ => None,
        };
        let mut client = Client::new(agent, alive, scope.provider, &mut login);
        if let Request::Automatic(_, permit) = &request {
            permit.check()?;
            client.permission = Some(permit.clone());
        }
        let mut snapshot = None;
        let result = (|| match request {
            Request::Begin => client.begin(&scope),
            Request::Restore => {
                client.verify()?;
                Ok(Outcome::Connected)
            }
            Request::Poll(d) => client.poll(d),
            Request::Sync(plan) => {
                client.verify()?;
                let value = client.read(&plan)?;
                plan.validate(&value)?;
                let report = Outcome::Synced {
                    titles: value.titles.len(),
                    progress: value.progress.len(),
                };
                snapshot = Some(value);
                Ok(report)
            }
            Request::Send(change) | Request::Automatic(change, _) => {
                client.verify()?;
                client.write(&change)?;
                Ok(Outcome::Sent)
            }
        })();
        tasks::check(alive)?;
        let (attempted, retry_ms) = (client.attempted, client.retry_ms);
        if let Some(permit) = &client.permission {
            permit.check()?;
        }
        Ok(Reply {
            permission: client.permission.clone(),
            scope,
            _lease: lease,
            login,
            outcome: result.unwrap_or_else(Outcome::Failed),
            snapshot,
            retry_ms,
            attempted,
            sending,
            revealed_list,
        })
    }
}

impl Reply {
    /// Apply on the active profile, even on Outcome::Failed. A refresh may
    /// have rotated credentials before a later request failed.
    pub fn apply(self, p: &mut Profile) -> Result<Outcome> {
        self.scope.check(p)?;
        if let Some(permit) = self.permission {
            permit.check()?;
        }
        let provider = self.scope.provider;
        let mut snapshot = self.snapshot;
        let mut outcome = self.outcome;
        if let Some(feed) = &mut snapshot
            && let Err(message) = choices::prepare(p, provider, feed)
        {
            snapshot = None;
            outcome = Outcome::Failed(message);
        }
        let tracker = &mut p.tracking;
        if provider == MdbList
            && let Some(feed) = &snapshot
        {
            lists::commit(tracker, &self.login, feed);
        }
        match outcome {
            Outcome::Device(_) => return Ok(outcome),
            Outcome::Connected => {
                let account = tracker.accounts.entry(provider).or_default();
                if !account.login.subject.is_empty()
                    && (account.login.subject != self.login.subject
                        || account.login.fixture != self.login.fixture)
                {
                    return Err(
                        "Disconnect the previous tracker account before switching accounts.".into(),
                    );
                }
                account.login = self.login;
                account.revoke_auto();
                account.reporting = None;
                account.additional = None;
                account.retry_ms = 0;
                if provider == Trakt {
                    tracker.comments = comments::Cache::default();
                }
                tracker.copied.retain(|p| *p != provider);
            }
            _ => {
                if let Some(account) = tracker.accounts.get_mut(&provider)
                    && !account.login.subject.is_empty()
                    && account.login.subject == self.login.subject
                {
                    account.login = self.login;
                    account.retry_ms = self.retry_ms;
                    if let Some(snapshot) = snapshot {
                        account.trakt_history = None;
                        account.trakt_retry = false;
                        account.snapshot = Some(ArcSnapshot(Arc::new(snapshot)));
                        // A single-list reveal only replaces that destination.
                        if let Some(key) = self.revealed_list {
                            account.confirmed.retain(|change|
                                !matches!(&change.action, Action::List(id,_) if lists::key(id).as_ref()==Some(&key))
                            );
                        } else {
                            account.confirmed.clear();
                        }
                    }
                    if self.sending {
                        if !matches!(outcome, Outcome::Sent) {
                            account.hold_auto()
                        }
                        if matches!(outcome, Outcome::Sent) {
                            account.last_sent = account.changes.pop_front();
                            actions::record_success(account);
                            account.reserved = false;
                        } else if !self.attempted {
                            account.reserved = false;
                        } else {
                            outcome = Outcome::Failed(DUPLICATE.into());
                        }
                    }
                }
            }
        }
        tracker.bump(provider);
        Ok(outcome)
    }
}

type AliasIndex<'a> = BTreeMap<(&'a str, &'a str), Option<usize>>;
fn aliases(p: &Profile) -> AliasIndex<'_> {
    // Keep local keys and episode IDs when the tracker returns a different
    // primary ID for the same title. A name alone never establishes identity.
    let mut aliases: BTreeMap<(&str, &str), Option<usize>> = BTreeMap::new();
    for (i, t) in p.titles.iter().enumerate() {
        if t.id.starts_with("srv1:") || matches!(t.provider.as_str(), "local" | "fixture") {
            continue;
        }
        for id in std::iter::once(&t.id).chain(t.external_ids.iter()) {
            aliases
                .entry((&t.kind, id))
                .and_modify(|seen| {
                    if *seen != Some(i) {
                        *seen = None
                    }
                })
                .or_insert(Some(i));
        }
    }
    aliases
}

fn target(p: &Profile, aliases: &AliasIndex<'_>, title: &Title) -> Result<Option<usize>> {
    let ambiguous =
        "Multiple local titles share this tracker ID. Check the title before importing.";
    let mut target = None;
    for id in std::iter::once(&title.id).chain(title.external_ids.iter()) {
        if let Some(existing) = aliases.get(&(title.kind.as_str(), id.as_str())) {
            if existing.is_none() || target.is_some() && target != *existing {
                return Err(ambiguous.into());
            }
            target = *existing;
        }
    }
    if let Some(i) = target {
        let local = &p.titles[i];
        for id in std::iter::once(&title.id).chain(title.external_ids.iter()) {
            let family = id.split_once(':').map_or("imdb", |x| x.0);
            if std::iter::once(&local.id)
                .chain(local.external_ids.iter())
                .any(|other| {
                    let other_family = other
                        .split_once(':')
                        .map(|x| x.0)
                        .or_else(|| other.starts_with("tt").then_some("imdb"));
                    other_family == Some(family) && id != other
                })
            {
                return Err(ambiguous.into());
            }
        }
    }
    Ok(target)
}

/// Match an external list row against this viewer's local metadata. Identity
/// and ambiguity checks are identical to the additive snapshot importer.
pub fn local_key(p: &Profile, title: &Title) -> Result<Option<String>> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    Ok(target(p, &aliases(p), title)?.map(|i| p.titles[i].key()))
}

// Browsing can open either catalog listing of a verified pair. This is not
// permission to import data into either one. Keep local_key and project strict.
fn browse_target(
    p: &Profile,
    index: &AliasIndex<'_>,
    title: &Title,
    provider: Provider,
) -> Result<Option<usize>> {
    target(p, index, title).or_else(|error| {
        let Some((imdb, tmdb)) = (provider == Trakt)
            .then(|| linked_title_pair(p, title, true))
            .flatten()
        else {
            return Err(error);
        };
        if p.hidden.contains(&p.titles[imdb].id) || p.hidden.contains(&p.titles[tmdb].id) {
            return Err(error);
        }
        Ok(Some(if p.saved.contains(&p.titles[imdb].key()) {
            imdb
        } else {
            tmdb
        }))
    })
}

pub fn preview_key(p: &Profile, title: &Title, provider: Provider) -> Result<Option<String>> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    Ok(browse_target(p, &aliases(p), title, provider)?.map(|i| p.titles[i].key()))
}

/// User-requested additive copy only. Retain private provider data in its
/// snapshot. Do not flag remote saves as Kinno writes or erase local edits.
pub fn project(p: &mut Profile, provider: Provider) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let library = p.tracking.effective_library() == Some(provider);
    let progress = p.tracking.effective_progress() == Some(provider);
    if !library && !progress {
        return Err("Select this tracker for Library or Progress first.".into());
    }
    let arc = p
        .tracking
        .accounts
        .get(&provider)
        .and_then(|a| a.snapshot.clone())
        .ok_or("Sync the tracker first.")?;
    project_feed(p, &arc.0, library, progress, false).map(|_| ())
}
fn numbered_series(t: &Title) -> bool {
    t.kind == "series"
        && t.server.is_none()
        && crate::tmdb::imdb(&t.id)
        && t.episodes
            .iter()
            .all(|e| e.id == format!("{}:{}:{}", t.id, e.season, e.number))
}

// A Trakt response can establish the exact IMDb/TMDB pair even when one
// local catalog entry is only a stub. Never infer it from names.
fn linked_title_pair(p: &Profile, title: &Title, trakt_read: bool) -> Option<(usize, usize)> {
    let from_trakt = trakt_read
        && title
            .external_ids
            .iter()
            .any(|id| id.strip_prefix("trakt:").is_some_and(writes::numeric));
    if !(numbered_series(title)
        || from_trakt
            && title.kind == "movie"
            && crate::tmdb::imdb(&title.id)
            && title.episodes.len() == 1
            && title.episodes[0].id == title.id)
    {
        return None;
    }
    fn ids(t: &Title) -> impl Iterator<Item = &String> {
        std::iter::once(&t.id).chain(&t.external_ids)
    }
    let mut matches = p.titles.iter().enumerate().filter(|(_, t)| {
        t.kind == title.kind && ids(t).any(|id| id == &title.id || title.external_ids.contains(id))
    });
    let mut direct = matches.next()?;
    let mut linked = matches.next()?;
    if linked.1.id == title.id {
        std::mem::swap(&mut direct, &mut linked);
    }
    if matches.next().is_some()
        || direct.1.id != title.id
        || crate::tmdb::tmdb_id(&linked.1.id).is_none()
        || !title.external_ids.contains(&linked.1.id)
        || !from_trakt
            && (!numbered_series(direct.1)
                || linked.1.linked_series()? != title.id
                || !linked
                    .1
                    .episodes
                    .iter()
                    .all(|ep| linked.1.linked_episode(ep).is_some()))
    {
        return None;
    }
    let mut families = BTreeMap::new();
    for t in [title, direct.1, linked.1] {
        if t.server.is_some() || matches!(t.provider.as_str(), "local" | "fixture") {
            return None;
        }
        if from_trakt
            && t.episodes.iter().any(|e| {
                // Some synced series retain a title-level (0,0) record. It is
                // never a numbered episode or a destination for its progress.
                if e.season == 0 && e.number == 0 {
                    return e.id != t.id && (t.kind != "movie" || e.id != title.id);
                }
                t.kind != "series"
                    || e.number == 0
                    || (e.id != format!("{}:{}:{}", t.id, e.season, e.number)
                        && e.id != format!("{}:{}:{}", title.id, e.season, e.number))
            })
        {
            return None;
        }
        for id in ids(t) {
            let family = id.split_once(':').map_or("imdb", |x| x.0);
            if families.insert(family, id).is_some_and(|old| old != id) {
                return None;
            }
        }
    }
    Some((direct.0, linked.0))
}

fn project_feed(
    p: &mut Profile,
    feed: &Snapshot,
    library: bool,
    progress: bool,
    report_skips: bool,
) -> Result<(usize, usize)> {
    let mut changed = 0;
    let listed: std::collections::BTreeSet<_> =
        feed.lists.iter().flat_map(|l| l.titles.iter()).collect();
    let mut relevant = 0;
    let mut targets = {
        let index = aliases(p);
        let mut targets = Vec::new();
        for title in &feed.titles {
            if progress
                && !library
                && feed.trakt.is_some()
                && !feed
                    .trakt
                    .as_ref()
                    .is_some_and(|s| s.resets.contains_key(&title.key()))
                && !title
                    .episodes
                    .iter()
                    .any(|e| feed.progress.contains_key(&title.episode_key(e)))
            {
                continue;
            }
            relevant += 1;
            if feed
                .trakt
                .as_ref()
                .is_some_and(|s| s.deferred.contains(&title.key()))
            {
                if !report_skips {
                    return Err(trakt::UNMAPPED.into());
                }
                continue;
            }
            match target(p, &index, title) {
                Ok(i) => targets.push((title, i, None)),
                Err(error) if progress && !library => {
                    if let Some((i, other)) = linked_title_pair(p, title, report_skips) {
                        targets.push((title, Some(i), Some(other)));
                    } else if !report_skips {
                        return Err(error);
                    }
                    // An unresolved title has no safe destination. Never insert
                    // a third copy or let it block independent episode updates.
                }
                Err(error) => return Err(error),
            }
        }
        targets
    };
    // Check every destination before applying even a reset. If two records
    // claim the same title, hold both regardless of their order in the feed.
    let mut matched = std::collections::BTreeSet::new();
    let mut blocked = std::collections::BTreeSet::new();
    for i in targets.iter().flat_map(|(_, a, b)| a.iter().chain(b)) {
        if !matched.insert(i) {
            blocked.insert(*i);
            continue;
        }
        if progress {
            let mut coordinates = std::collections::BTreeSet::new();
            let mut videos = std::collections::BTreeSet::new();
            if p.titles[*i]
                .episodes
                .iter()
                .any(|ep| !coordinates.insert((ep.season, ep.number)) || !videos.insert(&ep.id))
            {
                blocked.insert(*i);
            }
        }
    }
    if !blocked.is_empty() {
        if !report_skips {
            return Err(INVALID.into());
        }
        targets.retain(|(_, a, b)| !a.iter().chain(b).any(|i| blocked.contains(i)));
    }
    let skipped = relevant - targets.len();
    if targets.is_empty() && skipped > 0 {
        return Err("No progress was imported. Check the title and episode matches.".into());
    }
    for (title, target, linked) in targets {
        let k = target.map_or_else(|| title.key(), |i| p.titles[i].key());
        let wanted =
            library && listed.contains(&title.key()) && !p.replica.saved_dirty.contains(&k);
        let reset = feed
            .trakt
            .as_ref()
            .and_then(|s| s.resets.get(&title.key()))
            .copied();
        let has_history = title
            .episodes
            .iter()
            .any(|e| feed.progress.contains_key(&title.episode_key(e)));
        if !wanted && !(progress && (has_history || target.is_some() && reset.is_some())) {
            continue;
        }
        let idx = target.unwrap_or_else(|| {
            p.titles.push(title.clone());
            p.titles.len() - 1
        });
        if wanted {
            p.saved.insert(k.clone());
        }
        if !progress {
            continue;
        }
        if let Some(reset) = reset {
            changed += trakt::apply_reset(p, idx, reset);
            if let Some(other) = linked {
                changed += trakt::apply_reset(p, other, reset);
            }
        }
        let linked = linked.map(|i| p.titles[i].id.clone());
        let t = &mut p.titles[idx];
        let extend =
            !t.metadata || (t.id == title.id && numbered_series(t) && numbered_series(title));
        let mut updates = vec![];
        for ep in &title.episodes {
            let remote = title.episode_key(ep);
            let Some(mut value) = feed.progress.get(&remote).cloned() else {
                continue;
            };
            // Progress survives catalog refreshes. Check both standard video
            // keys even when the secondary listing has lost its episodes.
            let mut alias = None;
            if let Some(id) = &linked {
                let prefix = format!("{}:{id}|", title.kind);
                let suffix = if title.kind == "movie" {
                    id.clone()
                } else {
                    format!("{id}:{}:{}", ep.season, ep.number)
                };
                let keys = [format!("{prefix}{}", ep.id), format!("{prefix}{suffix}")];
                if keys
                    .iter()
                    .any(|key| p.pending.contains(key) || p.conflicts.contains_key(key))
                {
                    continue;
                }
                // Let the usual timestamp and conflict checks run on the sole
                // owner. Never pick a winner between different storage keys.
                let mut owners = keys.into_iter().filter(|key| p.progress.contains_key(key));
                alias = owners.next();
                if alias.is_some()
                    && (owners.next().is_some()
                        || p.progress.contains_key(&remote)
                        || p.pending.contains(&remote)
                        || p.conflicts.contains_key(&remote))
                {
                    continue;
                }
            }
            let local = t
                .episodes
                .iter()
                .find(|e| e.season == ep.season && e.number == ep.number);
            // If progress already belongs to the TMDB video, preserve its
            // storage key instead of creating a second History row.
            let key = if let Some(existing) = alias {
                existing
            } else if let Some(e) = local {
                t.episode_key(e)
            } else if extend {
                let mut attached = ep.clone();
                if t.id != title.id {
                    attached.id = if t.kind == "movie" {
                        t.id.clone()
                    } else {
                        format!("{}:{}:{}", t.id, ep.season, ep.number)
                    };
                }
                let key = t.episode_key(&attached);
                t.episodes.push(attached);
                key
            } else {
                continue;
            };
            if let Some(fraction) = feed.percent.get(&remote) {
                let Some(duration) = p
                    .progress
                    .get(&key)
                    .map(|v| v.duration_ms)
                    .filter(|n| *n > 0)
                else {
                    continue;
                };
                value.duration_ms = duration;
                value.position_ms = (duration as f64 * fraction / 100.).round() as u64;
            }
            updates.push((key, value));
        }
        for (key, value) in updates {
            // Two services can record the very same watch at different
            // runtimes. Keep the local duration, including on a cached read.
            let pending = p.pending.contains(&key);
            if feed.trakt.is_some()
                && p.progress.get(&key).is_some_and(|local| {
                    if pending {
                        // Preserve the local edit and its pending sync to Kinno.
                        trakt::confirms_played_end(local, &value)
                    } else {
                        p.replica.external.contains(&key)
                            && trakt::same_watch_different_runtime(local, &value)
                    }
                })
            {
                // Older builds recorded this exact incoming endpoint for
                // review. Never dismiss a different conflict or a local edit.
                if p.conflicts.get(&key) == Some(&value) {
                    p.conflicts.remove(&key);
                }
                continue;
            }
            if p.pending.contains(&key) || p.conflicts.contains_key(&key) {
                if p.progress.get(&key).is_some_and(|v| {
                    v.updated_ms <= value.updated_ms
                        && (v.completed != value.completed || v.position_ms != value.position_ms)
                }) && p
                    .conflicts
                    .get(&key)
                    .is_none_or(|v| v.updated_ms < value.updated_ms)
                {
                    p.conflicts.insert(key, value);
                }
                continue;
            }
            if p.progress.get(&key).is_some_and(|v| {
                v.updated_ms == value.updated_ms
                    && v.position_ms == value.position_ms
                    && v.completed == value.completed
            }) {
                continue;
            }
            let old = p.progress.get(&key).map_or(0, |v| v.updated_ms);
            p.merge_remote(&key, value);
            if p.progress.get(&key).is_some_and(|v| v.updated_ms > old) {
                if feed.trakt.is_some()
                    && title.kind == "series"
                    && let Some(a) = p.tracking.accounts.get_mut(&Trakt)
                {
                    a.trakt_imports
                        .insert(key.clone(), trakt::receipt(&p.progress[&key]));
                }
                p.replica.external.insert(key);
                changed += 1;
            }
        }
    }
    Ok((changed, skipped))
}

#[cfg(test)]
mod tests;
