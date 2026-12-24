//! Resolve the profile's configured artwork without changing the original
//! Title or sending service credentials to another origin.
use super::*;
use std::collections::BTreeSet;
pub const PATTERN: &str = "custom_poster_url_pattern";
pub const ENABLED: &str = "custom_poster_enabled_screens";
pub const SCREENS: [&str; 6] = [
    "home",
    "continue_watching",
    "collections",
    "library",
    "search",
    "details",
];
const BAD: &str = "Use a supported HTTPS or local poster address with valid placeholders.";
const NAMES: [&str; 7] = ["imdb", "tmdb", "tvdb", "kitsu", "anilist", "mal", "anidb"];

fn selection(p: &Profile) -> Option<BTreeSet<String>> {
    match p.settings.get(ENABLED) {
        Some(v) => serde_json::from_str(v).ok(),
        None => Some(SCREENS.into_iter().map(str::to_owned).collect()),
    }
}
pub fn enabled(p: &Profile, screen: &str) -> bool {
    SCREENS.contains(&screen)
        && p.settings
            .get(ENABLED)
            .is_none_or(|_| selection(p).is_some_and(|s| s.contains(screen)))
}
pub fn set_enabled(p: &mut Profile, screen: &str, on: bool) -> Result<()> {
    if !SCREENS.contains(&screen) || p.needs_pin() {
        return Err(STALE.into());
    }
    let mut set = selection(p).ok_or("Reset the saved poster screens first.")?;
    if on {
        set.insert(screen.into());
    } else {
        set.remove(screen);
    }
    p.settings.insert(
        ENABLED.into(),
        serde_json::to_string(&set).map_err(|_| BAD)?,
    );
    Ok(())
}
fn decoded(pattern: &str) -> String {
    let mut result = pattern.to_owned();
    if result.contains('%') {
        for (k, v) in [
            ("%7B", "{"),
            ("%7b", "{"),
            ("%7D", "}"),
            ("%7d", "}"),
            ("%7C", "|"),
            ("%7c", "|"),
        ] {
            result = result.replace(k, v)
        }
    }
    result
}
fn origin(pattern: &str) -> Option<String> {
    if pattern.len() > 8192
        || pattern.contains(['\\', '#'])
        || pattern.chars().any(char::is_control)
    {
        return None;
    }
    let (scheme, rest) = pattern.split_once("://")?;
    let host = rest.split(['/', '?']).next()?;
    if host.contains(['{', '}', '%']) {
        return None;
    }
    Some(
        net::endpoint(&format!("{scheme}://{host}"))
            .ok()?
            .origin()
            .ascii_serialization(),
    )
}
fn known(key: &str) -> bool {
    matches!(key, "id" | "id_type" | "typed_id" | "type" | "shape")
        || key.strip_suffix("_id").is_some_and(|k| NAMES.contains(&k))
}
fn substitute(mut pattern: &str, mut value: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    while let Some((left, rest)) = pattern.split_once('{') {
        if left.contains('}') {
            return None;
        }
        let (token, tail) = rest.split_once('}')?;
        let name = token.strip_suffix('?').unwrap_or(token);
        if !name.split('|').all(known) {
            return None;
        }
        out.push_str(left);
        match name.split('|').find_map(&mut value) {
            Some(v) => out.push_str(&v),
            None if token.ends_with('?') => {}
            None => return None,
        }
        pattern = tail;
    }
    if pattern.contains('}') {
        return None;
    }
    out.push_str(pattern);
    Some(out)
}

pub fn set_pattern(p: &mut Profile, raw: &str) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let pattern = raw.trim();
    if pattern.is_empty() {
        p.settings.remove(PATTERN);
        p.tracking.posters = Cache::default();
        return Ok(());
    }
    let decoded = decoded(pattern);
    let host = origin(&decoded).ok_or(BAD)?;
    let probe = substitute(&decoded, |_| Some("sample".into())).ok_or(BAD)?;
    if net::endpoint(&probe)?.origin().ascii_serialization() != host {
        return Err(BAD.into());
    }
    p.settings.insert(PATTERN.into(), pattern.into());
    p.tracking.posters = Cache::default();
    Ok(())
}
fn identifier(id: &str) -> Option<(&str, &str)> {
    let (name, raw) = id.split_once(':').unwrap_or(("imdb", id));
    let digits = if name == "imdb" {
        raw.strip_prefix("tt")?
    } else {
        raw
    };
    if digits.is_empty()
        || digits.len() > 18
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || !(NAMES.contains(&name) || matches!(name, "trakt" | "simkl"))
    {
        return None;
    }
    Some((name, raw))
}
pub(super) fn imdb(t: &Title) -> Option<&str> {
    let mut found = None;
    for id in std::iter::once(&t.id).chain(t.external_ids.iter()) {
        if let Some(("imdb", v)) = identifier(id) {
            if found.is_some_and(|value| value != v) {
                return None;
            }
            found = Some(v);
        }
    }
    found
}

// Avoid parsing both URIs and substituting template tokens on every frame.
// Never persist resolved URLs, which can contain a user's provider key.
type Key = (String, String, String, Vec<String>);
#[derive(Default)]
struct Resolved {
    template: String,
    isolated: bool,
    items: BTreeMap<Key, Option<String>>,
}
#[derive(Default, Clone)]
pub(super) struct Cache(Arc<Mutex<Resolved>>);
impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// None means use the original provider art. A resolved URL may contain a
/// user key in the configured path and must not be used as a display label.
pub fn resolve(p: &Profile, t: &Title, screen: &str, shape: &str) -> Option<String> {
    let pattern = p.settings.get(PATTERN)?.trim();
    if p.needs_pin()
        || pattern.is_empty()
        || !enabled(p, screen)
        || !matches!(shape, "poster" | "landscape" | "square")
        || t.server.is_some()
        || matches!(t.provider.as_str(), "local" | "fixture")
        || t.id.starts_with("srv1:")
    {
        return None;
    }
    let kind = match t.kind.as_str() {
        "movie" => "movie",
        "series" | "show" | "anime" | "tv" => "series",
        _ => return None,
    };
    let key = (
        t.id.clone(),
        kind.into(),
        shape.into(),
        t.external_ids.clone(),
    );
    let mut cache = p.tracking.posters.0.lock().ok()?;
    if cache.template != pattern || cache.isolated != net::isolated() {
        cache.items.clear();
        cache.template = pattern.into();
        cache.isolated = net::isolated();
    }
    if let Some(result) = cache.items.get(&key) {
        return result.clone();
    }
    if cache.items.len() >= 256 {
        cache.items.clear()
    }
    let result = expand(pattern, t, kind, shape);
    cache.items.insert(key, result.clone());
    result
}

fn expand(pattern: &str, t: &Title, kind: &str, shape: &str) -> Option<String> {
    let pattern = decoded(pattern);
    let base = origin(&pattern)?;
    let (namespace, primary) = identifier(&t.id).or_else(|| {
        if t.id.starts_with("local-") || !writes::valid_id(&t.id) {
            None
        } else {
            Some(("unknown", t.id.as_str()))
        }
    })?;
    let mut ids = BTreeMap::new();
    for id in std::iter::once(&t.id).chain(t.external_ids.iter()) {
        if let Some((name, v)) = identifier(id)
            && ids.insert(name, v).is_some_and(|old| old != v)
        {
            return None;
        }
    }
    let fill = |template: &str| {
        let s = substitute(template, |key| {
            Some(match key {
                "id" => t.id.clone(),
                "id_type" => namespace.into(),
                "type" => kind.into(),
                "shape" => shape.into(),
                "typed_id" if matches!(namespace, "tmdb" | "tvdb") => format!("{kind}-{primary}"),
                "typed_id" => primary.into(),
                _ => ids.get(key.strip_suffix("_id")?)?.to_string(),
            })
        })?;
        let u = net::endpoint(&s).ok()?;
        (u.origin().ascii_serialization() == base).then(|| u.to_string())
    };
    if let Some(full) = fill(&pattern) {
        return Some(full);
    }
    let host = Url::parse(&base).ok()?;
    let domain = host.domain()?;
    if ![
        "ratingposterdb.com",
        "aioratings.com",
        "top-posters.com",
        "btttr.cc",
    ]
    .iter()
    .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
    {
        return None;
    }
    for desired in ["imdb", "tmdb", "tvdb"] {
        let key = format!("{{{desired}_id}}");
        if !pattern.contains(&key) || ids.contains_key(desired) {
            continue;
        }
        for alt in ["imdb", "tmdb", "tvdb"] {
            let Some(raw) = ids.get(alt) else { continue };
            let mut candidate = pattern.replace(&format!("/{desired}/"), &format!("/{alt}/"));
            let replacement = if alt == "imdb" {
                candidate = candidate
                    .replace(&format!("{{type}}-{key}"), &key)
                    .replace(&format!("{kind}-{key}"), &key);
                raw.to_string()
            } else if desired == "imdb" {
                format!("{kind}-{raw}")
            } else {
                raw.to_string()
            };
            if let Some(url) = fill(&candidate.replace(&key, &replacement)) {
                return Some(url);
            }
        }
    }
    None
}

pub(super) fn import(p: &mut Profile, legacy: &crate::storage::Legacy) -> Result<()> {
    let Some(values) = legacy.get("nuvio_custom_poster_url") else {
        return Ok(());
    };
    for k in [PATTERN, ENABLED] {
        let Some(value) = values.get(&format!("{k}_{}", p.slot)) else {
            continue;
        };
        if k == ENABLED {
            let screens: Vec<String> = serde_json::from_str(value)
                .map_err(|_| "The copied poster screen list is invalid.")?;
            // Legacy 'fromKeys' interprets an empty saved set as all screens.
            if screens.is_empty() {
                continue;
            }
        }
        // Carry forward unresolved settings verbatim. resolve validates each
        // address locally, including for an isolated review session.
        p.settings.insert(k.into(), value.trim().to_owned());
    }
    Ok(())
}
