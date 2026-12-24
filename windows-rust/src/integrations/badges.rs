//! Profile-local stream badge rules. Match plain metadata locally and never
//! fetch a badge image. URLs remain exclusively in the protected settings.
mod engine;
mod inputs;
mod network;
pub use engine::{Engine, Projection};
pub use inputs::inputs;
pub use network::{Job, Review};

use super::Lifetime;
use crate::{
    model::{Profile, Source},
    net, release,
    storage::{Legacy, Properties, Result},
    tasks,
};
use serde_json::{Map, Value};
use std::sync::{Arc, atomic::AtomicBool};

pub const LIMIT: usize = 3;
pub const RULES: &str = "stream_badge_rules";
pub const SIZE: &str = "show_file_size_badges";
pub const LOGO: &str = "show_addon_logo";
pub const PLAYER: &str = "show_badges_in_player";
pub const PLAYER_SOURCE: &str = "player_badge_source";
pub const BACKGROUND: &str = "stream_background_mode";
pub const PLACEMENT: &str = "stream_badge_placement";
const KEYS: [&str; 7] = [
    RULES,
    SIZE,
    LOGO,
    PLAYER,
    PLAYER_SOURCE,
    BACKGROUND,
    PLACEMENT,
];
const UNKNOWN: &str = "This badge format is unsupported. The saved rules are unchanged.";
const STALE: &str = "The viewer or badge settings changed. Start again.";
const FULL: &str = "Remove one of the three badge sets before adding another.";
const TOO_LARGE: &str = "This badge set exceeds the supported size.";
const INVALID: &str = "This badge set contains no supported filters.";
const MAX_BYTES: usize = 192 * 1024;
const MAX_SAVED: usize = 768 * 1024;
const MAX_FILTERS: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub label: String,
    pub examples: Vec<String>,
    pub active: bool,
    pub enabled: usize,
    pub skipped: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub size: bool,
    pub logo: bool,
    pub player: bool,
    pub top: bool,
    pub cinematic: bool,
    pub imports: Vec<Summary>,
    pub player_source: Option<usize>,
}

fn value<'a>(settings: &'a Properties, key: &str) -> &'a str {
    settings.get(key).map_or("", |s| s.trim())
}

impl Settings {
    /// Pure read. Unknown modes and unavailable player selections retain
    /// their original value on disk and have safe presentation defaults.
    pub fn read(p: &Profile) -> Self {
        if p.needs_pin() {
            return Self::from_rules(&Properties::new(), &Rules::default());
        }
        Self::from_rules(&p.settings, &Rules::read(&p.settings).unwrap_or_default())
    }

    fn from_rules(settings: &Properties, rules: &Rules) -> Self {
        let is = |key, v: &str| value(settings, key).eq_ignore_ascii_case(v);
        Self {
            size: !is(SIZE, "false"),
            logo: is(LOGO, "true"),
            player: is(PLAYER, "true"),
            top: is(PLACEMENT, "TOP"),
            cinematic: is(BACKGROUND, "cinematic"),
            imports: rules
                .entries
                .iter()
                .enumerate()
                .map(|(i, item)| summary(i, item))
                .collect(),
            player_source: rules.index(value(settings, PLAYER_SOURCE)),
        }
    }
}

fn source(item: &Value) -> &str {
    item["sourceUrl"].as_str().unwrap_or("").trim()
}
fn filters(item: &Value) -> &[Value] {
    item["filters"].as_array().map_or(&[], Vec::as_slice)
}
fn enabled(f: &Value) -> bool {
    f["isEnabled"].as_bool().unwrap_or(true)
}
fn usable(f: &Value) -> bool {
    f["name"]
        .as_str()
        .is_some_and(|name| name.len() <= 128 && inputs::text(name).is_some())
        && f["pattern"]
            .as_str()
            .is_some_and(|pattern| !pattern.trim().is_empty() && pattern.len() <= 512)
}
fn summary(index: usize, item: &Value) -> Summary {
    Summary {
        // Host names and path components may themselves be secret.
        label: format!("Badge set {}", index + 1),
        examples: filters(item).iter().filter(|f|enabled(f)&&usable(f)).filter_map(|f|inputs::text(f["name"].as_str()?)).take(3).collect(),
        active: item["isActive"].as_bool().unwrap_or(true),
        enabled: filters(item)
            .iter()
            .filter(|f| enabled(f) && usable(f))
            .count(),
        skipped: filters(item).iter().filter(|f| !usable(f)).count(),
    }
}

// Preserve additional Fusion properties and unknown settings across local
// edits. Never rewrite the protected original just to read it.
#[derive(Default)]
struct Rules {
    entries: Vec<Value>,
    extra: Map<String, Value>,
}
impl Rules {
    fn read(settings: &Properties) -> Result<Self> {
        Self::decode(value(settings, RULES))
    }

    fn decode(encoded: &str) -> Result<Self> {
        if encoded.trim().is_empty() {
            return Ok(Self::default());
        }
        if encoded.len() > MAX_SAVED {
            return Err(TOO_LARGE.into());
        }
        let Value::Object(mut root) = serde_json::from_str(encoded).map_err(|_| UNKNOWN)? else {
            return Err(UNKNOWN.into());
        };
        let items = match root.remove("imports") {
            Some(Value::Array(items)) => items,
            None if root.contains_key("sourceUrl") => {
                vec![Value::Object(std::mem::take(&mut root))]
            }
            None if root.is_empty() => Vec::new(),
            _ => return Err(UNKNOWN.into()),
        };
        let mut rules = Self {
            entries: Vec::new(),
            extra: root,
        };
        for mut item in items {
            let url = source(&item);
            if url.is_empty() || filters(&item).is_empty() {
                continue;
            }
            if url.len() > 8192 || filters(&item).len() > MAX_FILTERS {
                return Err(TOO_LARGE.into());
            }
            validate_shapes(&item)?;
            let at = rules.index(url);
            item["sourceUrl"] = Value::String(url.into());
            if let Some(i) = at {
                rules.entries[i] = item;
            } else if rules.entries.len() < LIMIT {
                rules.entries.push(item);
            }
        }
        let active = rules
            .entries
            .iter()
            .position(|v| v["isActive"].as_bool().unwrap_or(true))
            .unwrap_or(0);
        rules.select(active);
        Ok(rules)
    }
    fn index(&self, url: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|v| source(v).eq_ignore_ascii_case(url.trim()))
    }
    fn select(&mut self, index: usize) {
        for (i, item) in self.entries.iter_mut().enumerate() {
            item["isActive"] = Value::Bool(i == index);
        }
    }
    fn encode(mut self) -> Result<String> {
        if self.entries.is_empty() && self.extra.is_empty() {
            return Ok(String::new());
        }
        self.extra
            .insert("imports".into(), Value::Array(self.entries));
        let saved = serde_json::to_string(&self.extra).map_err(|_| UNKNOWN)?;
        if saved.len() > MAX_SAVED {
            return Err(TOO_LARGE.into());
        }
        Ok(saved)
    }
}

fn validate_shapes(item: &Value) -> Result<()> {
    let valid = |entry: &Value, strings: &[&str], flag: &str| {
        entry.is_object()
            && strings
                .iter()
                .all(|&k| entry[k].is_null() || entry[k].is_string())
            && (entry[flag].is_null() || entry[flag].is_boolean())
    };
    if !item.is_object()
        || !item["filters"].is_array()
        || !filters(item).iter().all(|f| {
            valid(
                f,
                &[
                    "id",
                    "groupId",
                    "pattern",
                    "name",
                    "imageURL",
                    "tagStyle",
                    "tagColor",
                    "borderColor",
                    "textColor",
                ],
                "isEnabled",
            )
        })
        || !item["groups"].is_null()
            && !item["groups"].as_array().is_some_and(|groups| {
                groups.len() <= MAX_FILTERS
                    && groups
                        .iter()
                        .all(|g| valid(g, &["id", "name", "color"], "isExpanded"))
            })
    {
        return Err(UNKNOWN.into());
    }
    Ok(())
}

pub fn activate(p: &mut Profile, index: usize) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let mut rules = Rules::read(&p.settings)?;
    if index >= rules.entries.len() {
        return Err(STALE.into());
    }
    rules.select(index);
    p.settings.insert(RULES.into(), rules.encode()?);
    Ok(())
}
pub fn remove(p: &mut Profile, index: usize) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let mut rules = Rules::read(&p.settings)?;
    if index >= rules.entries.len() {
        return Err(STALE.into());
    }
    let selected = rules.index(value(&p.settings, PLAYER_SOURCE)) == Some(index);
    let old = rules.entries.remove(index);
    if old["isActive"] == true {
        rules.select(0);
    }
    let saved = rules.encode()?;
    p.settings.insert(RULES.into(), saved);
    if selected {
        p.settings.remove(PLAYER_SOURCE);
    }
    Ok(())
}
pub fn set_player_source(p: &mut Profile, index: Option<usize>) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let rules = Rules::read(&p.settings)?;
    if let Some(i) = index {
        p.settings.insert(
            PLAYER_SOURCE.into(),
            source(rules.entries.get(i).ok_or(STALE)?).into(),
        );
    } else {
        p.settings.remove(PLAYER_SOURCE);
    }
    Ok(())
}

pub(super) fn migrate(p: &mut Profile, legacy: &Legacy) {
    let get = |store: &str, key: &str| legacy.get(store)?.get(&format!("{key}_{}", p.slot));
    let current = |key: &str| get("nuvio_stream_badge_settings", key);
    for key in KEYS {
        let mut raw = current(key);
        if key == RULES
            && raw.is_none_or(|v| v.trim().is_empty() || Rules::decode(v).is_err())
            && let Some(old) = get("nuvio_debrid_settings", "debrid_stream_badge_rules")
            && Rules::decode(old).is_ok_and(|r| !r.entries.is_empty())
        {
            raw = Some(old);
        }
        if let Some(v) = raw
            && v.len() <= if key == RULES { MAX_SAVED } else { 8192 }
        {
            p.settings.entry(key.into()).or_insert_with(|| v.clone());
        }
    }
}

/// Immutable worker input. Bind to the same runtime profile as other
/// integration jobs. Store::edit clones retain this identity, reloads do not.
#[derive(Clone)]
pub struct Plan {
    lifetime: Lifetime,
    slot: u8,
    settings: Properties,
}
impl Plan {
    pub fn new(p: &Profile) -> Self {
        Self {
            lifetime: p.tracking.lifetime.clone(),
            slot: p.slot,
            settings: KEYS
                .into_iter()
                .filter(|_| !p.needs_pin())
                .filter_map(|key| p.settings.get(key).map(|v| (key.into(), v.clone())))
                .collect(),
        }
    }
    pub fn current(&self, p: &Profile) -> bool {
        !p.needs_pin()
            && self.slot == p.slot
            && Arc::ptr_eq(&self.lifetime.0, &p.tracking.lifetime.0)
            && KEYS
                .iter()
                .all(|&key| self.settings.get(key) == p.settings.get(key))
    }
}
#[cfg(test)]
mod tests;
