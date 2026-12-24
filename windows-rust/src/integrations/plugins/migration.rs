//! The former Windows store used per-slot repository snapshots and script
//! caches but global settings_<scraperId> entries. Never activate old code,
//! contact a repository, or assume ownership of a shared secret.
use super::*;
use crate::storage::Legacy;

// Do not use the networking policy during an offline import. A review can
// preserve HTTPS repository metadata while the process is loopback-only.
fn known(raw: &str) -> Option<Url> {
    if raw.len() > 8192 || raw.contains('\\') || raw.chars().any(char::is_control) {
        return None;
    }
    let mut url = Url::parse(raw.trim()).ok()?;
    if !url.username().is_empty() || url.password().is_some() || url.host().is_none() {
        return None;
    }
    if !(url.scheme() == "https" || url.scheme() == "http" && net::local(&url)) {
        return None;
    }
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/manifest.json") {
        url.set_path(&format!("{path}/manifest.json"))
    }
    Some(url)
}
fn label(v: &Value) -> String {
    v.as_str()
        .filter(|s| !s.contains("://"))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(180)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .take(64)
        .map(label)
        .filter(|s| !s.is_empty())
        .collect()
}

pub(in crate::integrations) fn import(p: &mut Profile, legacy: &Legacy) {
    let Some(store) = legacy.get("nuvio_plugins") else {
        return;
    };
    let Some(raw) = store.get(&format!("plugins_state_{}", p.slot)) else {
        return;
    };
    if raw.len() > 4 * 1024 * 1024 {
        return;
    }
    let Ok(state) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if !state.is_object() {
        return;
    }
    let only_viewer = p.slot == 1
        && !p.inherited_plugins
        && !store
            .keys()
            .any(|k| k.starts_with("plugins_state_") && k != "plugins_state_1")
        && legacy
            .get("nuvio_profiles")
            .and_then(|props| props.get("profiles"))
            .is_none_or(|raw| {
                serde_json::from_str::<Value>(raw)
                    .is_ok_and(|v| v["profiles"].as_array().is_some_and(|a| a.len() == 1))
            });
    let mut next = Plugins {
        enabled: state["pluginsEnabled"].as_bool().unwrap_or(true),
        group_by_repository: state["groupStreamsByRepository"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    let mut count = 0;
    for stored in state["repositories"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_REPOSITORIES)
    {
        let Some(raw) = stored["manifestUrl"].as_str() else {
            continue;
        };
        let Some(url) = known(raw) else { continue };
        let id = format!("plugin-repo-{}", digest(url.as_str()));
        let name = label(&stored["name"]);
        if name.is_empty() || next.repository(&id).is_some() {
            continue;
        }
        let mut r = Repository {
            id,
            name,
            manifest: url.to_string(),
            origin: url.origin().ascii_serialization(),
            version: label(&stored["version"]),
            description: label(&stored["description"]),
            updated_ms: stored["lastUpdated"].as_u64().unwrap_or_default(),
            ..Default::default()
        };
        let prefix = format!("{}:", raw.to_lowercase());
        for entry in state["scrapers"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_SCRAPERS)
        {
            if count >= MAX_SCRAPERS {
                break;
            }
            if entry["repositoryUrl"] != raw {
                continue;
            }
            let Some(old_id) = entry["id"].as_str() else {
                continue;
            };
            let Some(key) = old_id.strip_prefix(&prefix) else {
                continue;
            };
            let name = label(&entry["name"]);
            if name.is_empty()
                || key.trim().is_empty()
                || key.len() > 180
                || key.chars().any(char::is_control)
                || r.scrapers.iter().any(|s| s.key.eq_ignore_ascii_case(key))
            {
                continue;
            }
            let old_hash = digest(old_id);
            let code = store
                .get(&format!("scraper_code_{}_{}", p.slot, old_hash))
                .map(String::as_str)
                .or_else(|| entry["code"].as_str())
                .filter(|s| !s.is_empty() && s.len() <= MAX_CODE);
            let hash = code.map(digest).unwrap_or_default();
            let has_settings = entry["hasSettings"] == true;
            let pending = if only_viewer
                && has_settings
                && !hash.is_empty()
                && !store.keys().any(|k| {
                    k.starts_with("scraper_code_")
                        && !k.starts_with("scraper_code_1_")
                        && k.ends_with(&old_hash)
                }) {
                store
                    .get(&format!("settings_{old_id}"))
                    .filter(|s| s.len() <= MAX_SETTINGS)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .filter(Value::is_object)
                    .map(|v| (hash.clone(), v))
            } else {
                None
            };
            r.scrapers.push(Scraper {
                id: format!("plugin-{}", digest(format!("{}\0{}", r.id, key))),
                key: key.into(),
                name,
                version: label(&entry["version"]),
                description: label(&entry["description"]),
                types: strings(&entry["supportedTypes"]),
                formats: strings(&entry["formats"]),
                languages: strings(&entry["contentLanguage"]),
                has_settings,
                manifest_enabled: entry["manifestEnabled"] == true,
                digest: hash,
                pending,
                settings: json!({}),
                ..Default::default()
            });
            count += 1;
        }
        next.repositories.push(r)
    }
    // Oversized snapshots remain in Data.legacy for explicit recovery.
    if next.validate_size().is_ok() {
        p.plugins = next
    }
}
