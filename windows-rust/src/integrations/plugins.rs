//! Desktop plugin metadata, review and runtime boundary. Script execution
//! belongs to the cancellable worker. Only profile settings are persisted.
use crate::{
    model::{Data, Episode, Profile, Source, Title, now},
    net,
    storage::Result,
    tasks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::AtomicBool},
};
use url::Url;

const STALE: &str = "The viewer, plugin or permissions changed. Start again.";
const INVALID: &str = "The plugin repository has an invalid manifest.";
const DISABLED: &str = "Enable a reviewed scraper for this profile first.";
const LIMIT: &str = "The plugin exceeds the supported size limit.";
const BAD_SCHEMA: &str = "The plugin returned an unsupported settings form.";
const BAD_VALUE: &str = "Choose valid values for these plugin settings.";
const BAD_RESULT: &str = "The plugin returned invalid sources.";
const MAX_REPOSITORIES: usize = 32;
const MAX_SCRAPERS: usize = 128;
const MAX_CODE: usize = 512 * 1024;
const MAX_PACKAGE: usize = 2 * 1024 * 1024;
const MAX_SETTINGS: usize = 32 * 1024;

fn digest(input: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(input.as_ref()))
}
fn kind(raw: &str) -> String {
    let value = raw.trim().to_ascii_lowercase();
    match value.as_str() {
        "series" | "show" | "other" => "tv".into(),
        _ => value,
    }
}

#[derive(Clone, Default, PartialEq)]
struct Script(Arc<str>);
impl Serialize for Script {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Script {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        if value.len() > MAX_CODE {
            return Err(serde::de::Error::custom(LIMIT));
        }
        Ok(Self(Arc::from(value)))
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plugins {
    pub enabled: bool,
    pub group_by_repository: bool,
    pub repositories: Vec<Repository>,
    revision: u64,
    shared: BTreeMap<String, Grant>,
}
impl Default for Plugins {
    fn default() -> Self {
        Self {
            enabled: true,
            group_by_repository: false,
            repositories: Vec::new(),
            revision: 0,
            shared: BTreeMap::new(),
        }
    }
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub origin: String,
    pub enabled: bool,
    pub network: bool,
    pub updated_ms: u64,
    pub scrapers: Vec<Scraper>,
    manifest: String,
    consent: u64,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scraper {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub origin: String,
    pub types: Vec<String>,
    pub languages: Vec<String>,
    pub formats: Vec<String>,
    pub platforms: Vec<String>,
    pub disabled_platforms: Vec<String>,
    pub external_player: Option<bool>,
    pub limited: Option<bool>,
    pub has_settings: bool,
    pub manifest_enabled: bool,
    pub compatible: bool,
    pub enabled: bool,
    pub network: bool,
    pub schema: Vec<Field>,
    pub digest: String,
    key: String,
    filename: String,
    expected_digest: Option<String>,
    code: Script,
    pending: Option<(String, Value)>,
    settings: Value,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub kind: FieldKind,
    pub key: String,
    pub label: String,
    pub description: String,
    pub password: bool,
    pub options: Vec<(String, String)>,
    pub default: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Header,
    Info,
    Text,
    Select,
    Toggle,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Grant {
    signature: String,
    enabled: bool,
    network: bool,
    schema: Vec<Field>,
    settings: Value,
}

impl Scraper {
    pub fn supports(&self, media_type: &str) -> bool {
        let target = kind(media_type);
        self.types.iter().any(|v| kind(v) == target)
    }
    pub fn installed(&self) -> bool {
        !self.code.0.is_empty()
            && !self.digest.is_empty()
            && self.compatible
            && self.manifest_enabled
    }
    pub fn values(&self) -> &Value {
        &self.settings
    }
    pub fn has_saved_settings(&self) -> bool {
        self.pending.is_some()
    }
    pub fn expected_digest(&self) -> Option<&str> {
        self.expected_digest.as_deref()
    }
}
impl Plugins {
    pub fn repository(&self, id: &str) -> Option<&Repository> {
        self.repositories.iter().find(|r| r.id == id)
    }
    pub fn scraper(&self, id: &str) -> Option<&Scraper> {
        self.repositories
            .iter()
            .flat_map(|r| r.scrapers.iter())
            .find(|s| s.id == id)
    }
    pub fn selected(&self, media_type: &str) -> impl Iterator<Item = &Scraper> {
        self.repositories
            .iter()
            .filter(|r| self.enabled && r.enabled)
            .flat_map(|r| r.scrapers.iter())
            .filter(move |s| s.enabled && s.installed() && s.supports(media_type))
    }
    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1)
    }
}

fn check_local(p: &Profile) -> Result<()> {
    if p.needs_pin() || p.inherited_plugins && p.slot != 1 {
        Err(STALE.into())
    } else {
        Ok(())
    }
}

#[derive(Clone)]
struct Scope {
    lifetime: super::Lifetime,
    identity: (u8, String, String, String, Option<(String, String)>),
    revision: u64,
    active: bool,
    inherited: bool,
}
impl Scope {
    fn capture(p: &Profile) -> Result<Self> {
        if p.needs_pin() {
            return Err(STALE.into());
        }
        Ok(Self {
            lifetime: p.tracking.lifetime.clone(),
            identity: (
                p.slot,
                p.identity.owner.clone(),
                p.identity.server.clone(),
                p.identity.remote_id.clone(),
                p.account.as_ref().map(|a| (a.base.clone(), a.user.clone())),
            ),
            active: p.plugins.enabled,
            revision: p.plugins.revision,
            inherited: p.inherited_plugins,
        })
    }
    fn check(&self, p: &Profile) -> Result<()> {
        let next = Self::capture(p)?;
        if !Arc::ptr_eq(&self.lifetime.0, &next.lifetime.0)
            || self.identity != next.identity
            || self.revision != next.revision
            || self.inherited != next.inherited
            || self.active != next.active
        {
            return Err(STALE.into());
        }
        Ok(())
    }
}

mod access;
mod diagnostics;
mod form;
mod manifest;
mod migration;
pub use access::{configure_shared, effective, restore_values, set_shared_values, set_values};
pub use diagnostics::{ScraperTest, TestReply, TestSummary, test_data};
pub(super) use migration::import;

/// Derive the same opaque IDs as the import of the primary profile. The
/// inherited flag prevents even a temporary copy of a saved scraper form.
pub(crate) fn inherited_inventory(legacy: &crate::storage::Legacy) -> Plugins {
    let mut owner = Profile::new(1, "Primary");
    owner.inherited_plugins = true;
    migration::import(&mut owner, legacy);
    owner.plugins
}
mod network;
mod runtime;
pub use network::{Job, Outcome, Reply, Review};
pub use runtime::{Invocation, layout, layout_data, prepare, prepare_data};

impl Plugins {
    fn validate_size(&self) -> Result<()> {
        let count = self
            .repositories
            .iter()
            .map(|r| r.scrapers.len())
            .sum::<usize>();
        if count > MAX_SCRAPERS
            || self.repositories.len() > MAX_REPOSITORIES
            || self.shared.len() > MAX_REPOSITORIES + MAX_SCRAPERS
            || serde_json::to_vec(self).map_err(|_| LIMIT)?.len() > MAX_PACKAGE + 1024 * 1024
        {
            return Err(LIMIT.into());
        }
        Ok(())
    }
}

pub fn set_enabled(p: &mut Profile, on: bool) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    if on != p.plugins.enabled {
        p.plugins.enabled = on;
        p.plugins.bump();
        if !on {
            for r in &mut p.plugins.repositories {
                r.network = false;
                r.consent = p.plugins.revision;
                for s in &mut r.scrapers {
                    s.network = false;
                }
            }
            for g in p.plugins.shared.values_mut() {
                g.network = false;
            }
        }
    }
    Ok(())
}
pub fn set_grouped(p: &mut Profile, on: bool) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    if on != p.plugins.group_by_repository {
        p.plugins.group_by_repository = on;
        p.plugins.bump()
    }
    Ok(())
}
pub fn remove(p: &mut Profile, repository: &str) -> Result<()> {
    check_local(p)?;
    let i = p
        .plugins
        .repositories
        .iter()
        .position(|r| r.id == repository)
        .ok_or(STALE)?;
    p.plugins.repositories.remove(i);
    p.plugins.bump();
    Ok(())
}
pub fn configure(
    p: &mut Profile,
    repository: &str,
    scraper: Option<&str>,
    enabled: bool,
    network: bool,
) -> Result<()> {
    check_local(p)?;
    let next = p.plugins.revision.wrapping_add(1);
    let r = p
        .plugins
        .repositories
        .iter_mut()
        .find(|r| r.id == repository)
        .ok_or(STALE)?;
    if let Some(id) = scraper {
        let s = r.scrapers.iter_mut().find(|s| s.id == id).ok_or(STALE)?;
        if (enabled || network) && (!s.installed() || digest(s.code.0.as_bytes()) != s.digest) {
            return Err(DISABLED.into());
        }
        if s.enabled != enabled || s.network != (network && enabled) {
            r.consent = next
        }
        s.enabled = enabled;
        s.network = network && enabled;
    } else {
        if enabled && !r.scrapers.iter().any(Scraper::installed) {
            return Err(DISABLED.into());
        }
        if r.enabled != enabled || r.network != (network && enabled) {
            r.consent = next
        }
        r.enabled = enabled;
        r.network = network && enabled;
        if !r.network {
            for s in &mut r.scrapers {
                s.network = false
            }
        }
    }
    p.plugins.bump();
    Ok(())
}
