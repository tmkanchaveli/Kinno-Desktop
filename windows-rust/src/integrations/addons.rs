//! Stremio manifest capabilities shared by Home, search and folder setup.
//! These functions do no network or shell work.
use crate::{
    model::Addon,
    net,
    providers::{self, Catalog},
    storage::Result,
};
use serde_json::Value;
use std::collections::BTreeSet;
use url::Url;

const INVALID: &str = "The add-on returned invalid catalog options.";
const UNAVAILABLE: &str = "This catalog no longer supports that request. Refresh the add-on.";

/// Keep only catalog actions the current UI can satisfy. No automatic
/// substitution of a genre, gap, language or other required parameter.
pub fn constrain(c: &mut Catalog, manifest: &Value) -> Result<()> {
    let extras = match manifest.get("extra") {
        Some(v) if !v.is_null() => v.as_array().ok_or(INVALID)?.as_slice(),
        _ => &[],
    };
    if extras.len() > 128 {
        return Err(INVALID.into());
    }
    let mut seen = BTreeSet::new();
    let mut required = BTreeSet::new();
    for e in extras {
        let name = e["name"].as_str().unwrap_or("").trim();
        if name.is_empty() || name.len() > 128 || !seen.insert(name) {
            return Err(INVALID.into());
        }
        if !e["isRequired"].is_null() && !e["isRequired"].is_boolean() {
            return Err(INVALID.into());
        }
        if e["isRequired"] == true {
            required.insert(name);
        }
    }
    // Older manifests sometimes declare the two string arrays instead.
    // A required field remains required if both representations exist.
    for field in ["extraSupported", "extraRequired"] {
        if manifest[field].is_null() {
            continue;
        }
        let entries = manifest[field].as_array().ok_or(INVALID)?;
        if entries.len() > 128 {
            return Err(INVALID.into());
        }
        for e in entries {
            let name = e.as_str().ok_or(INVALID)?.trim();
            if name.is_empty() || name.len() > 128 {
                return Err(INVALID.into());
            }
            seen.insert(name);
            if field == "extraRequired" {
                required.insert(name);
            }
        }
    }
    c.home = required.is_empty();
    c.search = seen.contains("search") && required.iter().all(|name| *name == "search");
    c.paging = seen.contains("skip");
    let mut genres = BTreeSet::new();
    c.genres
        .retain(|s| !s.is_empty() && genres.insert(s.clone()));
    if required.iter().any(|name| *name != "genre") {
        c.genres.clear();
    }
    Ok(())
}

pub fn folder(c: &Catalog) -> bool {
    c.home || !c.genres.is_empty()
}

/// Validate at the request boundary too. Historical saved folders may refer
/// to a removed option or to a newly disabled, renamed or replaced provider.
pub fn validate(
    a: &Addon,
    c: &Catalog,
    query: &str,
    skip: usize,
    genre: Option<&str>,
) -> Result<()> {
    if !a.enabled || a.needs_setup {
        return Err("Enable and configure this add-on first.".into());
    }
    if !a.catalogs.iter().any(|entry| entry == c) {
        return Err(UNAVAILABLE.into());
    }
    if skip != 0 && !c.paging {
        return Err(UNAVAILABLE.into());
    }
    let searching = !query.is_empty();
    if searching
        && (!c.search
            || query.trim().is_empty()
            || query.len() > 2048
            || query.chars().any(char::is_control))
    {
        return Err("Enter a supported search for this catalog.".into());
    }
    if let Some(g) = genre {
        if !c.genres.iter().any(|option| option == g) {
            return Err("Choose one of the current catalog genres.".into());
        }
    } else if !searching && !c.home {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

/// Configuration is a separately confirmed handoff. Keep any configured
/// path prefix on the same origin. Never forward transport query parameters.
pub fn configuration(addon: &Addon) -> Result<Url> {
    if !addon.configurable && !addon.needs_setup {
        return Err("This add-on has no setup page.".into());
    }
    let mut url = providers::normalize(&addon.manifest)?;
    let prefix = url.path().strip_suffix("/manifest.json").ok_or(INVALID)?;
    let path = format!("{prefix}/configure");
    url.set_path(&path);
    url.set_query(None);
    net::endpoint(url.as_str())
}
