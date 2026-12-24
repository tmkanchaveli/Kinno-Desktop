//! Account discovery is deliberately separate from local viewer creation.
//! Only a verified, explicitly selected server record can admit an account.
//! There is no push, profile creation or bearer transfer from another client.
use super::{Account, host, token};
use crate::{
    model::{Data, Profile, now},
    profiles::{Identity, timestamp},
    storage::Result,
    sync::{Remote, Session},
    tasks,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::atomic::AtomicBool};
use ureq::Agent;

pub const OFFICIAL: &str = "https://api.nuvio.tv";
const PUBLIC: &str = include_str!(concat!(env!("OUT_DIR"), "/project.bin"));
const CHANGED: &str = "This viewer changed on the server. Refresh the profiles and choose again.";
const ACCOUNT: &str = "The signed-in account could not be confirmed. Sign in again.";
const PROFILES: &str = "The profile list is incomplete or belongs to another account. Try again.";
const FULL: &str = "All six local viewer spaces are in use. No profile has been replaced.";

pub fn official_available() -> bool {
    !PUBLIC.is_empty()
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct Viewer {
    pub id: String,
    pub(super) user_id: String,
    pub profile_index: u8,
    pub name: String,
    #[serde(default)]
    avatar_color_hex: Option<String>,
    #[serde(default, deserialize_with = "visual")]
    avatar_url: Option<String>,
    #[serde(default, deserialize_with = "visual")]
    avatar_id: Option<String>,
    pub pin_enabled: bool,
    #[serde(default)]
    pub(super) uses_primary_addons: bool,
    #[serde(default)]
    pin_locked_until: Option<String>,
    #[serde(default)]
    pub(super) created_at: String,
    #[serde(default)]
    pub(super) updated_at: String,
}

fn visual<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?
        .as_str()
        .filter(|s| s.len() <= 2048)
        .map(str::to_owned))
}
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn label(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
impl Viewer {
    pub fn colour(&self) -> &str {
        self.avatar_color_hex
            .as_deref()
            .filter(|s| {
                s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
            .unwrap_or("#1E88E5")
    }
    pub fn wait(&self) -> u64 {
        timestamp(self.pin_locked_until.as_deref().unwrap_or_default())
            .unwrap_or(u64::MAX)
            .saturating_sub(now())
            .div_ceil(1000)
    }
    pub(super) fn matches(&self, id: &Identity, account: &Account) -> bool {
        id.accepts(account)
            && id.remote_id == self.id
            && id.remote_index == Some(self.profile_index)
            && id.created_at == self.created_at
            && self.user_id == account.user
    }
    fn prior_consent(&self, p: &Profile, a: &Account) -> bool {
        self.matches(&p.identity, a)
            && p.identity.revision == self.updated_at
            && p.locked == self.pin_enabled
            && p.account.as_ref().is_some_and(|old| old.device == a.device)
            && p.replica.matches(a)
            && p.replica.enabled
    }
    fn destination(&self, d: &Data, a: &Account) -> Result<Option<u8>> {
        let mut found = None;
        for p in &d.profiles {
            if p.identity.remote_index.is_none() || !p.identity.accepts(a) {
                continue;
            }
            if p.identity.remote_id == self.id
                || p.identity.remote_index == Some(self.profile_index)
            {
                if !self.matches(&p.identity, a) || found.is_some() {
                    return Err(CHANGED.into());
                }
                found = Some(p.slot);
            }
        }
        if found.is_none() && d.profiles.len() >= 6 {
            return Err(FULL.into());
        }
        Ok(found)
    }
    fn attach(&self, p: &mut Profile, account: Account) {
        let mut id = Identity::new(p.slot);
        id.remote_index = Some(self.profile_index);
        id.remote_id = self.id.clone();
        id.owner = account.user.clone();
        id.server = account.base.clone();
        id.colour = self.colour().to_owned();
        id.managed = true;
        id.created_at = self.created_at.clone();
        id.revision = self.updated_at.clone();
        p.viewer_lifetime = std::sync::Arc::new(());
        p.identity = id;
        p.account = Some(account);
        p.locked = self.pin_enabled;
        p.admitted = true;
        p.name = self.name.clone();
        // A server's primary profile is unrelated to the local Guest profile.
        p.inherited_addons = false;
        p.inherited_plugins = false;
        p.replica.enabled = false;
        p.replica.automatic = false;
    }
}

fn parse_profiles(value: Value, owner: &str) -> Result<Vec<Viewer>> {
    let mut list: Vec<Viewer> = serde_json::from_value(value).map_err(|_| PROFILES)?;
    if list.is_empty() {
        return Err("No profiles were returned. Check the account and try again.".into());
    }
    if list.len() > 6 || !valid_id(owner) {
        return Err(PROFILES.into());
    }
    let (mut ids, mut slots) = (HashSet::new(), HashSet::new());
    for v in &list {
        if !valid_id(&v.id)
            || !ids.insert(v.id.as_str())
            || v.user_id != owner
            || !(1..=6).contains(&v.profile_index)
            || !slots.insert(v.profile_index)
            || !label(&v.name, 80)
            || timestamp(&v.created_at).is_err()
            || timestamp(&v.updated_at).is_err()
            || timestamp(v.pin_locked_until.as_deref().unwrap_or_default()).is_err()
        {
            return Err(PROFILES.into());
        }
    }
    list.sort_by_key(|v| v.profile_index);
    Ok(list)
}

#[derive(Clone)]
pub struct Directory {
    account: Account,
    pub email: String,
    pub profiles: Vec<Viewer>,
    portraits: Vec<String>,
}
impl Account {
    pub fn official(&self) -> bool {
        official_available() && self.base == OFFICIAL && self.client == PUBLIC
    }
    pub(super) fn verified_email(&self, agent: &Agent) -> Result<String> {
        let url = host(&self.base)?;
        if url.as_str().trim_end_matches('/') != self.base
            || agent.config().max_redirects() != 0
            || !valid_id(&self.user)
            || self.access.is_empty()
        {
            return Err(ACCOUNT.into());
        }
        let mut response = agent
            .get(format!("{}/auth/v1/user", self.base))
            .header("apikey", &self.client)
            .header("authorization", format!("Bearer {}", self.access))
            .call()
            .map_err(crate::net::failure)?;
        crate::net::status(response.status().as_u16())?;
        let raw = response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| ACCOUNT)?;
        let user: Value = serde_json::from_slice(&raw).map_err(|_| ACCOUNT)?;
        let email = token(&user, "email")?;
        if user["id"] != self.user
            || user["is_anonymous"] == true
            || !label(&email, 320)
            || !email.contains('@')
        {
            return Err(ACCOUNT.into());
        }
        Ok(email)
    }
    pub(super) fn viewers(&self, agent: &Agent) -> Result<Vec<Viewer>> {
        parse_profiles(
            self.rpc(agent, "sync_pull_profiles", json!({}))?,
            &self.user,
        )
    }
    pub(crate) fn confirm_identity(
        &self,
        agent: &Agent,
        id: &Identity,
        locked: bool,
        active: &AtomicBool,
    ) -> Result<()> {
        tasks::check(active)?;
        self.verified_email(agent)?;
        tasks::check(active)?;
        let directory = self.viewers(agent)?;
        tasks::check(active)?;
        if directory.iter().any(|v| {
            v.matches(id, self)
                && v.updated_at == id.revision
                && v.pin_enabled == locked
                && v.wait() == 0
        }) {
            Ok(())
        } else {
            Err(CHANGED.into())
        }
    }
}

impl Directory {
    pub fn login(
        agent: &Agent,
        active: &AtomicBool,
        custom: Option<(String, String)>,
        email: &str,
        password: &str,
    ) -> Result<Self> {
        let (base, client) = match custom.as_ref() {
            Some((b, c)) => (b.as_str(), c.as_str()),
            None if official_available() => (OFFICIAL, PUBLIC),
            None => return Err("The official server is unavailable in this build.".into()),
        };
        let account = Account::login(agent, base, client, email, password)?;
        let directory = Self::load(agent, active, account, Some(email.trim()))?;
        Ok(directory)
    }
    pub fn resume(agent: &Agent, active: &AtomicBool, account: Account) -> Result<Self> {
        Self::load(agent, active, account, None)
    }
    fn load(
        agent: &Agent,
        active: &AtomicBool,
        mut account: Account,
        expected: Option<&str>,
    ) -> Result<Self> {
        tasks::check(active)?;
        if account.expires_soon() {
            account = account.renew(agent)?;
        }
        tasks::check(active)?;
        let email = account.verified_email(agent)?;
        if expected.is_some_and(|s| !s.eq_ignore_ascii_case(&email)) {
            return Err(ACCOUNT.into());
        }
        tasks::check(active)?;
        let profiles = account.viewers(agent)?;
        tasks::check(active)?;
        let items = profiles
            .iter()
            .map(|p| {
                (
                    p.avatar_id.clone().unwrap_or_default(),
                    p.avatar_url.clone().unwrap_or_default(),
                )
            })
            .collect::<Vec<_>>();
        let portraits = super::portraits::resolve(&account, agent, active, &items);
        tasks::check(active)?;
        Ok(Self {
            account,
            email,
            profiles,
            portraits,
        })
    }
    pub fn portrait(&self, v: &Viewer) -> &str {
        self.profiles
            .iter()
            .position(|row| row == v)
            .and_then(|i| self.portraits.get(i))
            .map(String::as_str)
            .unwrap_or_default()
    }
    pub fn pending_discovery(&self, root: &std::path::Path) -> Vec<u8> {
        self.profiles
            .iter()
            .filter(|v| {
                crate::storage::discovery::matches_offer(
                    root,
                    &self.account,
                    &v.id,
                    v.profile_index,
                )
            })
            .map(|v| v.profile_index)
            .collect()
    }
    /// The picker can identify a pending, already requested local restore
    /// only after reloading the official directory for the same active user.
    pub fn pending_providers(&self, root: &std::path::Path, d: &Data) -> Option<u8> {
        let p = d.active();
        let row = self
            .profiles
            .iter()
            .find(|v| v.matches(&p.identity, &self.account))?;
        if row.pin_enabled
            || row.wait() != 0
            || row.updated_at != p.identity.revision
            || row.created_at != p.identity.created_at
            || !self.account.official()
            || !crate::storage::discovery::provider_offer_matches(root, p)
        {
            return None;
        }
        Some(row.profile_index)
    }
    pub fn current(&self, v: &Viewer, d: &Data) -> bool {
        let p = d.active();
        p.admitted && v.matches(&p.identity, &self.account)
    }
    pub fn host(&self) -> &str {
        &self.account.base
    }
    pub fn refresh(&self, agent: &Agent, active: &AtomicBool) -> Result<Self> {
        Self::load(agent, active, self.account.clone(), Some(&self.email))
    }
    fn confirm(&self, agent: &Agent, active: &AtomicBool, row: &Viewer) -> Result<()> {
        tasks::check(active)?;
        if self.account.expires_soon() || self.account.verified_email(agent)? != self.email {
            return Err(ACCOUNT.into());
        }
        tasks::check(active)?;
        if !self.account.viewers(agent)?.contains(row) {
            return Err(CHANGED.into());
        }
        Ok(())
    }
    pub fn previously_enabled(&self, viewer: &Viewer, d: &Data) -> bool {
        d.profiles
            .iter()
            .any(|p| viewer.prior_consent(p, &self.account))
    }
    pub fn linked_viewer(&self, p: &Profile) -> Result<&Viewer> {
        self.profiles.iter().find(|v| v.matches(&p.identity, &self.account))
            .ok_or_else(|| CHANGED.into())
    }

    pub fn check_target(&self, d: &Data, n: u8) -> Result<()> {
        self.profiles
            .iter()
            .find(|v| v.profile_index == n)
            .ok_or(CHANGED)?
            .destination(d, &self.account)?;
        Ok(())
    }
    pub fn open(
        &self,
        agent: &Agent,
        active: &AtomicBool,
        selected: u8,
        pin: String,
    ) -> Result<Admission> {
        let row = self
            .profiles
            .iter()
            .find(|v| v.profile_index == selected)
            .ok_or(CHANGED)?;
        if row.wait() != 0 {
            return Err("This profile is temporarily locked. Refresh after the wait.".into());
        }
        if row.pin_enabled && (pin.len() != 4 || !pin.bytes().all(|c| c.is_ascii_digit())) {
            return Err("Enter the four-digit profile PIN.".into());
        }
        self.confirm(agent, active, row)?;
        if row.pin_enabled {
            tasks::check(active)?;
            let result = self.account.rpc(
                agent,
                "verify_profile_pin",
                json!({"p_profile_id":selected,"p_pin":pin}),
            )?;
            let check = match result.as_array() {
                Some(items) if items.len() == 1 => &items[0],
                None if result.is_object() => &result,
                _ => return Err("The server could not verify the PIN.".into()),
            };
            let wait = check["retry_after_seconds"].as_u64().unwrap_or(0);
            if wait != 0 {
                return Err(format!(
                    "Try again in {wait} {}.",
                    if wait == 1 { "second" } else { "seconds" }
                ));
            }
            if check["unlocked"] != true {
                return Err("The PIN was not accepted. Try again.".into());
            }
            // A PIN check and the first read must address the same viewer.
            self.confirm(agent, active, row)?;
        }
        tasks::check(active)?;
        let snapshot = Session::snapshot(&self.account, selected, agent, active)?;
        let layout = super::home_layout::pull(&self.account, agent, active, row)
            .ok()
            .flatten();
        self.confirm(agent, active, row)?;
        tasks::check(active)?;
        Ok(Admission {
            account: self.account.clone(),
            row: row.clone(),
            portrait: self.portrait(row).to_owned(),
            layout,
            snapshot,
        })
    }
}

pub struct Admission {
    account: Account,
    row: Viewer,
    portrait: String,
    layout: Option<super::home_layout::Layout>,
    snapshot: Remote,
}
impl Admission {
    /// Invoked once, inside Store::edit. No login is attached to Guest. The
    /// local slot is selected independently of the server's numeric index.
    pub fn apply(self, d: &mut Data) -> Result<u8> {
        let Self {
            account,
            row,
            portrait,
            layout,
            snapshot,
        } = self;
        if account.expires_soon() {
            return Err(ACCOUNT.into());
        }
        let found = row.destination(d, &account)?;
        let slot = match found {
            Some(slot) => slot,
            None => {
                let available = (1..=6)
                    .find(|s| d.profiles.iter().all(|p| p.slot != *s))
                    .ok_or(FULL)?;
                d.profiles.push(Profile::new(available, &row.name));
                available
            }
        };
        // When sharing one authenticated session, keep a rotated credential in
        // isolation from every other login (including the same user's other PC).
        for p in &mut d.profiles {
            if p.identity.remote_index.is_some()
                && p.identity.accepts(&account)
                && p.account
                    .as_ref()
                    .is_some_and(|a| a.device == account.device)
            {
                p.account = Some(account.clone());
            }
        }
        let p = d
            .profiles
            .iter_mut()
            .find(|p| p.slot == slot)
            .ok_or(CHANGED)?;
        let prior = row.prior_consent(p, &account);
        let automatic = prior && p.replica.automatic;
        row.attach(p, account);
        p.identity.avatar_url = portrait;
        p.identity.avatar_id = row
            .avatar_id
            .clone()
            .filter(|id| valid_id(id))
            .unwrap_or_default();
        snapshot.apply_snapshot(p)?;
        if let Some(layout) = layout {
            let _ = layout.apply(p);
        }
        p.replica.enabled = prior && p.replica.incomplete.clear();
        p.replica.automatic = automatic && p.replica.enabled;
        d.switch(slot)?;
        crate::providers::project_rows(d);
        Ok(slot)
    }
}
