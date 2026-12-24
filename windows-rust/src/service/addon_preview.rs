//! Explicit, read-only account add-on previews for admitted Windows viewers.
//! No subscriptions, manifests or arbitrary resource URLs are requested here.
use super::{Account, viewers::Viewer};
use crate::{
    home_preferences,
    model::Data,
    net,
    profiles::{Identity, timestamp},
    providers,
    storage::Result,
    tasks,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    sync::{Arc, Weak, atomic::AtomicBool},
    time::{Duration, Instant},
};
use ureq::Agent;
use url::Url;

const UNAVAILABLE: &str = "Open your account profile again to see its add-ons.";
const CHANGED: &str = "The account or add-on list changed. Show account add-ons again.";
const OWNER: &str = "This server could not confirm who owns the add-ons. Check its compatibility or add a provider manually.";
const INVALID: &str = "The account add-on list is incomplete or contains an invalid address.";
const LOCKED: &str = "These shared add-ons require access to the primary account profile.";
const DISABLED: &str = "This add-on is disabled on the account.";
const MAX_ROWS: usize = 200;
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(300);

/// A short-lived, in-memory proof of who asked to view the list. No Debug or
/// serialization on request or result types containing credentials.
#[derive(Clone)]
pub struct Request {
    account: Account,
    slot: u8,
    viewer: Weak<()>,
    identity: Identity,
    locked: bool,
    started: Instant,
}

impl Request {
    /// Snapshot only the already admitted viewer. No login, refresh or I/O.
    pub fn start(d: &Data) -> Result<Self> {
        d.validate()?;
        let p = d.active();
        let id = &p.identity;
        let account = p.account.as_ref().ok_or(UNAVAILABLE)?;
        if !p.admitted
            || p.needs_pin()
            || p.inherited_addons
            || !id.accepts(account)
            || !matches!(id.remote_index, Some(1..=6))
            || id.remote_id.trim().is_empty()
            || !dated(&id.created_at, &id.revision)
            || account.expires_soon()
            || account.client.is_empty()
            || account.device.is_empty()
            || account.access.is_empty()
            || !accepted_origin(&account.base)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(Self {
            account: account.clone(),
            identity: id.clone(),
            slot: p.slot,
            viewer: Arc::downgrade(&p.viewer_lifetime),
            locked: p.locked,
            started: Instant::now(),
        })
    }
    fn fresh(&self) -> bool {
        self.started.elapsed() < MAX_AGE
            && self.viewer.strong_count() > 0
            && !self.account.expires_soon()
    }
    fn current(&self, d: &Data) -> bool {
        if d.active_slot != self.slot || d.validate().is_err() || !self.fresh() {
            return false;
        }
        let p = d.active();
        p.admitted
            && !p.needs_pin()
            && !p.inherited_addons
            && p.locked == self.locked
            && p.identity == self.identity
            && p.account.as_ref() == Some(&self.account)
            && self.viewer.ptr_eq(&Arc::downgrade(&p.viewer_lifetime))
    }
    fn check(&self, agent: &Agent, alive: &AtomicBool) -> Result<()> {
        tasks::check(alive)?;
        if !self.fresh() || agent.config().max_redirects() != 0 {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    /// Reuse the signed-in user and profile-directory readers. No PIN checks
    /// are bypassed or submitted here. A secondary cannot unlock the primary.
    fn confirm(&self, agent: &Agent, alive: &AtomicBool) -> Result<Authority> {
        self.check(agent, alive)?;
        self.account.verified_email(agent)?;
        self.check(agent, alive)?;
        let viewers = self.account.viewers(agent)?;
        self.check(agent, alive)?;
        let active = viewers
            .iter()
            .find(|v| {
                v.matches(&self.identity, &self.account)
                    && v.updated_at == self.identity.revision
                    && v.pin_enabled == self.locked
                    && v.wait() == 0
            })
            .ok_or(CHANGED)?;
        let shared = active.profile_index != 1 && active.uses_primary_addons;
        let source = if shared {
            let primary = viewers
                .iter()
                .find(|v| v.profile_index == 1)
                .ok_or(LOCKED)?;
            if primary.pin_enabled
                || primary.wait() != 0
                || !dated(&primary.created_at, &primary.updated_at)
            {
                return Err(LOCKED.into());
            }
            primary
        } else {
            active
        };
        Ok(Authority {
            active: active.clone(),
            source: source.clone(),
        })
    }

    /// Run once in the existing worker pool after the explicit preview action.
    pub fn load(self, agent: &Agent, alive: &AtomicBool) -> Result<Preview> {
        let proof = self.confirm(agent, alive)?;
        let mut table = self.read(&proof, agent, alive)?;
        // A preview needs only its safe labels and a snapshot fingerprint.
        // Recover the selected private URL from the fresh, confirmed read.
        table.addresses.clear();
        if self.confirm(agent, alive)? != proof {
            return Err(CHANGED.into());
        }
        Ok(Preview {
            request: self,
            proof,
            table,
        })
    }

    fn read(&self, proof: &Authority, agent: &Agent, alive: &AtomicBool) -> Result<Table> {
        self.check(agent, alive)?;
        let account = &self.account;
        let index = proof.source.profile_index;
        let mut url = net::endpoint(&format!("{}/rest/v1/addons", account.base))?;
        url.query_pairs_mut()
            .append_pair("select", "user_id,profile_id,url,name,enabled,sort_order")
            .append_pair("profile_id", &format!("eq.{index}"))
            .append_pair("order", "sort_order.asc")
            .append_pair("limit", &(MAX_ROWS + 1).to_string());
        let mut response = agent
            .get(url.as_str())
            .header("apikey", &account.client)
            .header("authorization", format!("Bearer {}", account.access))
            .header("accept", "application/json")
            .header("prefer", "count=exact")
            .call()
            .map_err(net::failure)?;
        self.check(agent, alive)?;
        match response.status().as_u16() {
            200 => {}
            400 | 403 | 404 => return Err(OWNER.into()),
            201..=299 => return Err(INVALID.into()),
            status => net::status(status)?,
        }
        let count = response
            .headers()
            .get("content-range")
            .map(|h| {
                h.to_str()
                    .ok()
                    .and_then(|s| s.rsplit_once('/'))
                    .and_then(|(_, total)| total.parse::<usize>().ok())
                    .ok_or(INVALID)
            })
            .transpose()?;
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BYTES)
            .read_to_vec()
            .map_err(|_| INVALID)?;
        self.check(agent, alive)?;
        Table::decode(&bytes, index, account, count)
    }
}

fn dated(created: &str, revision: &str) -> bool {
    matches!((timestamp(created),timestamp(revision)),(Ok(c),Ok(r)) if c>0&&r>=c)
}

fn accepted_origin(base: &str) -> bool {
    super::host(base).is_ok_and(|url| {
        url.as_str().trim_end_matches('/') == base
            && (url.scheme() == "https" || net::isolated())
            && url.query().is_none()
    })
}

#[derive(Clone, PartialEq)]
struct Authority {
    active: Viewer,
    source: Viewer,
}

/// Safe labels only. Rows remain in source order, with the first exact
/// normalized address determining enabled state.
pub struct Row {
    pub name: String,
    pub host: String,
    pub enabled: bool,
}

pub struct Preview {
    request: Request,
    proof: Authority,
    table: Table,
}
impl Preview {
    pub fn current(&self, d: &Data) -> bool {
        self.request.current(d)
    }
    pub fn shared(&self) -> bool {
        self.proof.source.profile_index != self.proof.active.profile_index
    }
    pub fn rows(&self) -> &[Row] {
        &self.table.rows
    }

    /// Only a deliberate row choice should construct a second worker job.
    pub fn select(&self, d: &Data, index: usize) -> Result<Selection> {
        if !self.current(d) {
            return Err(CHANGED.into());
        }
        self.table.enabled(index)?;
        Ok(Selection {
            request: self.request.clone(),
            proof: self.proof.clone(),
            index,
            digest: self.table.digest,
        })
    }
}

pub struct Selection {
    request: Request,
    proof: Authority,
    index: usize,
    digest: [u8; 32],
}
impl Selection {
    /// Re-read the table after the click. Require the exact selected snapshot,
    /// even if a replacement would have the same name and host.
    pub fn verify(self, agent: &Agent, alive: &AtomicBool) -> Result<Verified> {
        let req = self.request;
        if req.confirm(agent, alive)? != self.proof {
            return Err(CHANGED.into());
        }
        let mut table = req.read(&self.proof, agent, alive)?;
        if table.digest != self.digest {
            return Err(CHANGED.into());
        }
        table.enabled(self.index)?;
        if req.confirm(agent, alive)? != self.proof {
            return Err(CHANGED.into());
        }
        Ok(Verified {
            request: req,
            address: table.addresses.swap_remove(self.index),
            at: Instant::now(),
        })
    }
}

/// Never put this object into persistent state or a diagnostic.
pub struct Verified {
    request: Request,
    address: String,
    at: Instant,
}
impl Verified {
    /// Consume immediately on return to the same viewer. The address is for
    /// the existing install review only. No account headers accompany it.
    pub fn into_address(self, d: &Data) -> Result<String> {
        if !self.request.current(d) || self.at.elapsed() > Duration::from_secs(30) {
            return Err(CHANGED.into());
        }
        Ok(self.address)
    }
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    user_id: serde_json::Value,
    #[serde(default)]
    profile_id: serde_json::Value,
    url: String,
    name: Option<String>,
    #[serde(default = "enabled")]
    enabled: bool,
    #[serde(default)]
    sort_order: i32,
}
fn enabled() -> bool {
    true
}

struct Table {
    rows: Vec<Row>,
    addresses: Vec<String>,
    digest: [u8; 32],
}
impl Table {
    fn decode(bytes: &[u8], index: u8, account: &Account, count: Option<usize>) -> Result<Self> {
        let mut entries: Vec<Entry> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if entries.len() > MAX_ROWS || count.is_some_and(|n| n != entries.len()) {
            return Err(INVALID.into());
        }
        if entries.iter().any(|row| {
            row.profile_id != index || row.user_id.as_str() != Some(account.user.as_str())
        }) {
            return Err(OWNER.into());
        }
        entries.sort_by_key(|entry| entry.sort_order);
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        let mut addresses = Vec::new();
        for entry in entries {
            let url = manifest(&entry.url)?;
            if !seen.insert(url.clone()) {
                continue;
            }
            let host = url.host_str().ok_or(INVALID)?.to_owned();
            let name = entry
                .name
                .as_deref()
                .and_then(|s| safe_name(s, &url, account))
                .map(str::to_string)
                .unwrap_or_else(|| format!("Add-on {}", rows.len() + 1));
            rows.push(Row {
                name,
                host,
                enabled: entry.enabled,
            });
            addresses.push(url.into());
        }
        Ok(Self {
            rows,
            addresses,
            digest: Sha256::digest(bytes).into(),
        })
    }
    fn enabled(&self, index: usize) -> Result<()> {
        if !self.rows.get(index).ok_or(CHANGED)?.enabled {
            return Err(DISABLED.into());
        }
        Ok(())
    }
}

/// Account URLs are remote data. Never turn a local path, bare address,
/// embedded credentials, fragment, or ambiguous path into an install offer.
pub(crate) fn manifest(raw: &str) -> Result<Url> {
    if raw.len() > 8192
        || !(raw.starts_with("https://") || net::isolated() && raw.starts_with("http://"))
        || raw.contains(['\\', '#', '"', '<', '>'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(INVALID.into());
    }
    let (_, rest) = raw.split_once("://").ok_or(INVALID)?;
    let (authority, tail) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains(['@', '%']) || authority.ends_with(':') {
        return Err(INVALID.into());
    }
    let path = tail.split('?').next().unwrap_or_default();
    if path.split('/').any(|s| {
        matches!(
            s.to_ascii_lowercase().replace("%2e", ".").as_str(),
            "." | ".."
        )
    }) {
        return Err(INVALID.into());
    }
    for (index, _) in raw.match_indices('%') {
        if raw
            .get(index + 1..index + 3)
            .filter(|pair| pair.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .is_none_or(|n| n.is_ascii_control())
        {
            return Err(INVALID.into());
        }
    }
    let raw = home_preferences::public_media(raw).ok_or(INVALID)?;
    let url = providers::normalize(raw).map_err(|_| INVALID)?;
    let host = url.host_str().ok_or(INVALID)?;
    if url.as_str().len() > 8192 || url.port() == Some(0) {
        return Err(INVALID.into());
    }
    if !net::isolated()
        && (host.ends_with('.')
            || host.ends_with(".internal")
            || host.ends_with(".lan")
            || host.ends_with(".home")
            || host.ends_with(".home.arpa")
            || host.ends_with(".localdomain"))
    {
        return Err(INVALID.into());
    }
    Ok(url)
}

/// Untrusted display names may be copied URLs or credentials. Only show
/// short, plain title words. Give anything else a local ordinal caption.
fn safe_name<'a>(raw: &'a str, url: &Url, account: &Account) -> Option<&'a str> {
    let s = raw.trim();
    if !(2..=48).contains(&s.len()) || s.split(' ').count() > 5 {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if [
        "token",
        "apikey",
        "password",
        "secret",
        "authorization",
        "bearer",
        "auth",
        "private",
        "credential",
        "key",
        "session",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        return None;
    }
    let mut first = true;
    for word in s.split(' ') {
        if !(2..=14).contains(&word.len())
            || !word.bytes().all(|b| b.is_ascii_alphabetic())
            || (first && !word.as_bytes()[0].is_ascii_uppercase())
            || !word.as_bytes()[1..].iter().all(u8::is_ascii_lowercase)
        {
            return None;
        }
        first = false;
    }
    if [
        &account.access,
        &account.client,
        &account.refresh,
        &account.user,
        &account.device,
    ]
    .iter()
    .any(|value| !value.is_empty() && lower.contains(&value.to_ascii_lowercase()))
    {
        return None;
    }
    if url.query_pairs().any(|(_, v)| v.eq_ignore_ascii_case(s))
        || url
            .path_segments()
            .is_some_and(|mut it| it.any(|part| part.eq_ignore_ascii_case(s)))
    {
        return None;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_url_validation_is_parse_only() {
        let url = manifest("https://example.invalid/space%20here/?format=one%2Ftwo&mode=1&mode=2")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.invalid/space%20here/manifest.json?format=one%2Ftwo&mode=1&mode=2"
        );
        for raw in [
            "http://example.invalid",
            "http://127.0.0.1:4000",
            "https://127.0.0.1",
            "https://10.18.2.1",
            "https://169.254.20.19",
            "https://[::1]",
            "https://[fe80::a]",
            "https://home.local",
            "https://machine",
            "https://server.internal",
            "https://example.invalid:0/",
            "file:///fixture",
            "https://@example.invalid/a",
            "https://viewer@example.invalid",
            "https://example.invalid/?q=space text",
            "https://example.invalid/%00",
            "https://example.invalid/%0a",
            "https://example.invalid/%+1",
            "https://example.invalid/a/../b",
            "https://example.invalid/some#fragment",
            "https:///example.invalid/a",
            "/relative",
        ] {
            assert!(manifest(raw).is_err())
        }
    }
    #[test]
    fn reject_credential_labels_and_opaque_names() {
        let account = Account {
            access: "Example".into(),
            ..Default::default()
        };
        let url = manifest("https://example.invalid/Hidden?alias=After%20Hours").unwrap();
        for name in [
            "opaque",
            "Hidden",
            "Example",
            "After Hours",
            "Bearer Test",
            "Token Name",
            "https://origin.invalid",
            "NotAKey1234",
            "A\u{202e}Title",
            "LongOpaQueVALUE",
        ] {
            assert!(safe_name(name, &url, &account).is_none())
        }
        assert_eq!(
            safe_name("Field Notes", &url, &account),
            Some("Field Notes")
        );
    }
}
