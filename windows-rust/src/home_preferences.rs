//! Windows Home preferences. No network, image loading or playback is started here.
mod artwork;
pub use artwork::*;

use crate::{
    model::{Data, Profile, Shelf},
    prefs::Key,
    providers, sets,
    storage::{Legacy, Result},
};
use serde_json::{Value as V, json};
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str =
    "The Home preferences are incomplete. Keep the original copy and check the catalog settings.";
const LOCKED: &str = "Unlock this profile to manage Home.";
const DEFAULTS: [(&str, bool); 3] = [
    ("heroEnabled", true),
    ("showCatalogType", true),
    ("hideUnreleasedContent", false),
];

fn valid_key(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

fn rows(v: &V) -> Result<Vec<V>> {
    let array = v.as_array().ok_or(INVALID)?;
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(array.len());
    // Kotlin associateBy uses the last preference for a duplicated key.
    for row in array.iter().rev() {
        let key = row["key"]
            .as_str()
            .filter(|key| valid_key(key))
            .ok_or(INVALID)?;
        if ["enabled", "heroSourceEnabled"]
            .iter()
            .any(|k| row.get(k).is_some_and(|x| !x.is_boolean()))
            || row.get("customTitle").is_some_and(|v| !v.is_string())
            || row
                .get("order")
                .is_some_and(|n| n.as_i64().and_then(|x| i32::try_from(x).ok()).is_none())
        {
            return Err(INVALID.into());
        }
        if seen.insert(key) {
            result.push(row.clone())
        }
    }
    result.reverse();
    Ok(result)
}

fn stored(p: &Profile) -> Result<Vec<V>> {
    match p.settings.get("items") {
        Some(raw) => rows(&serde_json::from_str(raw).map_err(|_| INVALID)?),
        None => Ok(Vec::new()),
    }
}

/// Accept both the original array and the later scoped preferences envelope.
/// Only project known keys into active settings. Data.legacy retains the entire
/// original, including unknown top-level fields that could shadow other stores.
pub fn migrate(p: &mut Profile, payload: &V) -> Result<()> {
    let items = if payload.is_array() {
        rows(payload)?
    } else {
        payload
            .as_object()
            .ok_or(INVALID)?
            .get("items")
            .map(rows)
            .transpose()?
            .unwrap_or_default()
    };
    let mut prefs = DEFAULTS;
    for (k, b) in &mut prefs {
        if let Some(v) = payload.get(*k) {
            *b = v.as_bool().ok_or(INVALID)?
        }
    }
    for (key, flag) in prefs {
        p.settings.insert(key.into(), flag.to_string());
    }
    p.settings
        .insert("items".into(), V::Array(items).to_string());
    Ok(())
}

const FOCUS: &str = "collection_mobile_settings";
/// An independent profile store on desktop despite the historical "mobile"
/// name. Never activate an override embedded in a shared folder definition.
pub fn migrate_motion(p: &mut Profile, legacy: &Legacy) -> Result<()> {
    let Some(raw) = legacy
        .get("nuvio_collection_mobile_settings")
        .and_then(|v| v.get(&format!("{FOCUS}_{}", p.slot)))
    else {
        return Ok(());
    };
    if raw.trim().is_empty() {
        p.settings.remove(FOCUS);
        return Ok(());
    }
    let value: V = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if let Some(list) = value
        .as_object()
        .ok_or(INVALID)?
        .get("folder_gif_overrides")
    {
        for entry in list.as_array().ok_or(INVALID)? {
            if ["collection_id", "folder_id"]
                .iter()
                .any(|key| !entry[key].is_string())
                || entry.get("enabled").is_some_and(|b| !b.is_boolean())
            {
                return Err(INVALID.into());
            }
        }
    }
    p.settings.insert(FOCUS.into(), raw.to_owned());
    Ok(())
}

pub fn focus_enabled(p: &Profile, collection: &str, folder: &str) -> bool {
    if p.needs_pin() || !valid_key(collection) || !valid_key(folder) {
        return false;
    }
    let Some(raw) = p.settings.get(FOCUS) else {
        return true;
    };
    let Ok(v) = serde_json::from_str::<V>(raw) else {
        return false;
    };
    let Some(map) = v.as_object() else {
        return false;
    };
    let Some(list) = map.get("folder_gif_overrides") else {
        return true;
    };
    let Some(list) = list.as_array() else {
        return false;
    };
    let item = list.iter().rev().find(|e| {
        e["collection_id"].as_str().map(str::trim) == Some(collection.trim())
            && e["folder_id"].as_str().map(str::trim) == Some(folder.trim())
    });
    item.is_none_or(|e| e.get("enabled").is_none_or(|flag| flag == true))
}

/// Hidden rows reserve no visible slots on Windows. Retain their requested
/// inclusion when saving unrelated edits, even if currently filtered out.
pub fn saved_hero(s: &Shelf, previous: &V) -> bool {
    s.source != "collection"
        && if s.hidden {
            previous["heroSourceEnabled"]
                .as_bool()
                .unwrap_or(previous.get("key").is_some() || !s.exclude_hero)
        } else {
            !s.exclude_hero
        }
}

/// A reset kept only extension data for an unavailable catalog. Its sentinel
/// must not outrank other new rows when the provider becomes available again.
pub(crate) fn reset_placeholder(row: &V) -> bool {
    row["order"] == i32::MAX && row.get("enabled").is_none() && row.get("customTitle").is_none()
}

/// Restore the active profile's catalog preferences in a single Store::edit.
/// Do not change collection pinning, genre filters, subscriptions, cached
/// pages or incoming conflicts. Those belong to independent source records.
pub fn reset(d: &mut Data) -> Result<()> {
    d.validate()?;
    let p = d.active();
    if p.needs_pin() {
        return Err(LOCKED.into());
    }
    let rows = stored(p)?;
    let mut previous = BTreeMap::new();
    for row in rows {
        previous.insert(row["key"].as_str().ok_or(INVALID)?.to_owned(), row);
    }
    // Validate the entire payload before making the first change. Reproject
    // from manifests, selected libraries and collection definitions only.
    d.active_mut().settings.remove("items");
    providers::project_rows(d);
    let p = d.active_mut();
    let mut items = Vec::new();
    for s in &p.shelves {
        if !(s.source.starts_with("addon-")
            || s.source.starts_with("server-")
            || s.source == "collection")
        {
            // A custom shelf's ID may look like a stale provider catalog key.
            if let Some(item) = previous.remove(&s.id) {
                items.push(item);
            }
            continue;
        }
        let mut item = previous
            .remove(&s.id)
            .unwrap_or_else(|| json!({"key":s.id}));
        item["customTitle"] = "".into();
        item["order"] = items.len().into();
        item["enabled"] = true.into();
        item["heroSourceEnabled"] = (!s.exclude_hero).into();
        if let Some(server) = s.source.strip_prefix("server-") {
            item["serverConnectionId"] = server.into()
        }
        if s.source == "collection" {
            item["isCollection"] = true.into();
            item["collectionId"] = s.catalog.as_str().into()
        }
        items.push(item)
    }
    // Stale preferences must not resurrect after re-enabling a provider.
    // Keep future fields where present, but remove all recognized overrides.
    for (key, mut row) in previous {
        if let Some(obj) = row.as_object_mut() {
            if key.starts_with("collection_") || key.matches(':').count() >= 2 {
                for field in [
                    "customTitle",
                    "order",
                    "enabled",
                    "heroSourceEnabled",
                    "serverConnectionId",
                    "isCollection",
                    "collectionId",
                ] {
                    obj.remove(field);
                }
                if obj.len() == 1 {
                    continue;
                }
                obj.insert("order".into(), i32::MAX.into());
            }
            items.push(row)
        }
    }
    for (key, flag) in DEFAULTS {
        p.settings.insert(key.into(), flag.to_string());
    }
    p.settings
        .insert("items".into(), V::Array(items).to_string());
    Ok(())
}

/// Ordered, loaded fallback candidates only. Browse filters eligibility and
/// takes eight after deduplication. No provider fetch or carousel reseeding.
pub fn collection_keys(d: &Data) -> Vec<String> {
    let p = d.active();
    if p.needs_pin() || !Key::Hero.on(d) {
        return Vec::new();
    }
    let pages = p
        .shelves
        .iter()
        .filter(|s| s.source == "collection" && !s.hidden)
        .filter_map(|s| sets::find(p, &s.catalog))
        .flat_map(sets::folders)
        .flat_map(sets::sources)
        .take(6)
        .filter_map(|source| sets::page(d, source))
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for index in 0..8 {
        for page in &pages {
            if let Some(k) = page.keys.get(index)
                && seen.insert(k.as_str())
            {
                result.push(k.clone())
            }
        }
    }
    result
}

/// Candidate for the legacy shared-settings RPC, with no transport, account
/// or implicit sync. Merge only into a same-profile snapshot after its pull.
/// Server addresses, hero decisions and folder animation settings stay local.
pub fn sync_payload(d: &Data) -> Result<V> {
    d.validate()?;
    let p = d.active();
    if p.needs_pin() {
        return Err(LOCKED.into());
    }
    let mut rows = stored(p)?;
    rows.sort_by_key(|v| v["order"].as_i64().unwrap_or_default());
    let mut items = Vec::new();
    for row in rows {
        let key = row["key"].as_str().ok_or(INVALID)?;
        if key.starts_with("server:")
            || row.get("serverConnectionId").is_some()
            || reset_placeholder(&row)
        {
            continue;
        }
        let collection = key.strip_prefix("collection_");
        let (addon, kind, catalog) = if collection.is_some() {
            ("", "", "")
        } else if let Some(s) = p
            .shelves
            .iter()
            .find(|s| s.id == key && s.source.starts_with("addon-"))
        {
            let suffix = format!(":{}:{}", s.kind, s.catalog);
            (
                key.strip_suffix(&suffix).ok_or(INVALID)?,
                s.kind.as_str(),
                s.catalog.as_str(),
            )
        } else {
            let mut parts = key.splitn(3, ':');
            let (Some(a), Some(t), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            (a, t, c)
        };
        if key.contains("://") || key.contains(['?', '#']) {
            return Err(INVALID.into());
        }
        items.push(json!({"addon_id":addon,"type":kind,"catalog_id":catalog,
            "enabled":row["enabled"].as_bool().unwrap_or(true),
            "order":row["order"].as_i64().unwrap_or_default(),
            "custom_title":row["customTitle"].as_str().unwrap_or_default(),
            "is_collection":collection.is_some(),"collection_id":collection.unwrap_or_default(),"key":key}));
    }
    Ok(
        json!({"show_catalog_type":Key::CatalogType.on(d),"hide_unreleased_content":Key::Upcoming.on(d),"items":items}),
    )
}
