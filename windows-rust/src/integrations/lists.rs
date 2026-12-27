//! MDBList visibility is a local per-account filter. Hidden lists keep only a
//! description in the private snapshot. Revealing a list needs a fresh read.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
const ABSENT: &str = "Refresh MDBList to check which lists are available.";
pub(super) type Hidden = BTreeMap<String, BTreeSet<String>>;
#[derive(Clone, PartialEq)]
pub struct OptionRow {
    pub key: String,
    pub name: String,
    pub visible: bool,
}
fn owner(subject: &str, fixture: Option<&str>) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}", fixture.unwrap_or_default(), subject))
    )
}

pub(super) fn migrate(p: &mut Profile, legacy: &crate::storage::Legacy) {
    let Some(raw) = legacy
        .get("nuvio_mdblist_sync")
        .and_then(|v| v.get(&format!("mdblist_sync_snapshot_{}", p.slot)))
    else {
        return;
    };
    let Ok(snapshot) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(subject) = snapshot["accountId"].as_u64().filter(|n| *n > 0) else {
        return;
    };
    let Some(keys) = snapshot["library"]["hiddenListKeys"].as_array() else {
        return;
    };
    let keys = keys
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|entry| {
            let (kind, n) = entry.strip_prefix("mdblist:")?.split_once(':')?;
            if !matches!(kind, "list" | "external" | "liked" | "dynamic") || !writes::numeric(n) {
                return None;
            }
            Some(format!("mdblist:{kind}:{}", n.parse::<u64>().ok()?))
        })
        .collect::<BTreeSet<_>>();
    if !keys.is_empty() {
        p.tracking
            .hidden
            .entry(owner(&subject.to_string(), None))
            .or_insert(keys);
    }
}

pub(super) fn key(id: &str) -> Option<String> {
    let (kind, n) = id.split_once('-').unwrap_or(("list", id));
    (matches!(kind, "list" | "dynamic" | "liked" | "external") && writes::numeric(n))
        .then(|| format!("mdblist:{kind}:{n}"))
}
pub fn writable(id: &str) -> bool {
    id == "watchlist" || writes::numeric(id)
}

fn rows(s: &Snapshot) -> impl Iterator<Item = OptionRow> + '_ {
    s.lists
        .iter()
        .map(|l| (l, true))
        .chain(s.hidden_lists.iter().map(|l| (l, false)))
        .filter_map(|(l, visible)| {
            Some(OptionRow {
                key: key(&l.id)?,
                name: l.name.clone(),
                visible,
            })
        })
}
pub fn options(p: &Profile) -> Vec<OptionRow> {
    if p.needs_pin() || !p.tracking.connected(MdbList) {
        return Vec::new();
    }
    let Some(snapshot) = p.tracking.snapshot(MdbList) else {
        return Vec::new();
    };
    let mut choices = rows(snapshot).collect::<Vec<_>>();
    choices.sort_by_cached_key(|row| (row.name.to_lowercase(), row.key.clone()));
    choices
}

pub fn hide(p: &mut Profile, choice: &str) -> Result<()> {
    let scope = Scope::new(p, MdbList)?;
    let _lease = scope.acquire()?;
    if !p.tracking.connected(MdbList) {
        return Err(MISSING.into());
    }
    let track = &mut p.tracking;
    let account = track.accounts.get_mut(&MdbList).ok_or(MISSING)?;
    let arc = account.snapshot.as_mut().ok_or(ABSENT)?;
    if arc
        .0
        .hidden_lists
        .iter()
        .any(|l| key(&l.id).as_deref() == Some(choice))
    {
        return Ok(());
    }
    let index = arc
        .0
        .lists
        .iter()
        .position(|l| key(&l.id).as_deref() == Some(choice))
        .ok_or(ABSENT)?;
    let owner = owner(&account.login.subject, account.login.fixture.as_deref());
    let snapshot = Arc::make_mut(&mut arc.0);
    let mut list = snapshot.lists.remove(index);
    list.titles.clear();
    snapshot.hidden_lists.push(list);
    let visible = snapshot
        .lists
        .iter()
        .flat_map(|l| l.titles.iter())
        .collect::<HashSet<_>>();
    snapshot.titles.retain(|t| {
        visible.contains(&t.key())
            || t.episodes
                .iter()
                .any(|e| snapshot.progress.contains_key(&t.episode_key(e)))
    });
    track.hidden.entry(owner).or_default().insert(choice.into());
    track.bump(MdbList);
    Ok(())
}

#[derive(Default)]
pub(super) struct Plan {
    pub trakt: Option<trakt::Plan>,
    pub hidden: BTreeSet<String>,
    pub previous: Option<ArcSnapshot>,
    pub reveal: Option<String>,
}
impl Plan {
    pub fn new(t: &Tracking, p: Provider, account: &Account) -> Self {
        if p != MdbList {
            return Self::default();
        }
        let owner = owner(&account.login.subject, account.login.fixture.as_deref());
        Self {
            trakt: None,
            hidden: t.hidden.get(&owner).cloned().unwrap_or_default(),
            previous: account.snapshot.clone(),
            reveal: None,
        }
    }
    pub fn validate(&self, s: &Snapshot) -> Result<()> {
        if let Some(choice) = &self.reveal
            && !s.lists.iter().any(|l| key(&l.id).as_ref() == Some(choice))
        {
            return Err(ABSENT.into());
        }
        Ok(())
    }
}
pub(super) fn commit(t: &mut Tracking, login: &Login, feed: &Snapshot) {
    let account = owner(&login.subject, login.fixture.as_deref());
    if let Some(hidden) = t.hidden.get_mut(&account) {
        for choice in feed.lists.iter().filter_map(|l| key(&l.id)) {
            hidden.remove(&choice);
        }
        if hidden.is_empty() {
            t.hidden.remove(&account);
        }
    }
}
impl Job {
    pub fn show_list(p: &Profile, choice: &str) -> Result<Self> {
        let mut job = Self::sync(p, MdbList)?;
        let Request::Sync(plan) = &mut job.request else {
            return Err(STALE.into());
        };
        if !plan.hidden.remove(choice)
            || !plan.previous.as_ref().is_some_and(|s| {
                s.0.hidden_lists
                    .iter()
                    .any(|l| key(&l.id).as_deref() == Some(choice))
            })
        {
            return Err(ABSENT.into());
        }
        plan.reveal = Some(choice.to_owned());
        Ok(job)
    }
}
