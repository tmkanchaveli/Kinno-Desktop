//! Parse the desktop URI contracts without navigating, connecting, or opening files.
//! Only the app owner can decide when the active, unlocked profile may use a route.
use crate::{integrations::callback, storage::Result};
use std::collections::BTreeMap;
use url::Url;
const INVALID: &str = "This Kinno link is invalid or unsupported.";

// No Debug or Serialize. Configuration URLs and callbacks can contain credentials.
pub enum Route {
    Callback(callback::Return),
    Addon(String),
    Downloads,
    Party(String),
    Meta { kind: String, id: String },
}

fn media_kind(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "movie" | "movies" | "film" | "films" => Some("movie"),
        "series" | "show" | "shows" | "tv" | "tvshow" | "tvshows" => Some("series"),
        _ => None,
    }
}
fn meta(kind: &str, raw: &str, tmdb: bool) -> Result<Route> {
    let kind = media_kind(kind).ok_or(INVALID)?.to_owned();
    let key = raw
        .strip_prefix(if tmdb { "tmdb:" } else { "imdb:" })
        .unwrap_or(raw);
    if key.is_empty()
        || key.len() > 512
        || matches!(key, "." | "..")
        || key
            .chars()
            .any(|c| !(c.is_alphanumeric() || "-_.:~".contains(c)))
    {
        return Err(INVALID.into());
    }
    let id = if tmdb {
        format!("tmdb:{key}")
    } else {
        key.to_owned()
    };
    Ok(Route::Meta { kind, id })
}
fn segment(raw: &str) -> Result<String> {
    // query form decoding would treat a literal plus in a path as space.
    let bytes = raw.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            result.push(
                u8::from_str_radix(raw.get(i + 1..i + 3).ok_or(INVALID)?, 16)
                    .map_err(|_| INVALID)?,
            );
            i += 3;
        } else {
            result.push(bytes[i]);
            i += 1
        }
    }
    let part = String::from_utf8(result).map_err(|_| INVALID)?;
    if matches!(part.as_str(), "." | "..")
        || part.contains(['/', '\\'])
        || part.chars().any(char::is_control)
    {
        return Err(INVALID.into());
    }
    Ok(part)
}
pub fn route(raw: &str) -> Result<Route> {
    if super::normalize(raw) != Some(raw) {
        return Err(INVALID.into());
    }
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    let host = url.host_str().ok_or(INVALID)?.to_ascii_lowercase();
    let tail = raw.split_once("://").ok_or(INVALID)?.1;
    let authority = tail.split(['/', '?', '#']).next().ok_or(INVALID)?;
    if host == "auth" {
        return callback::parse(raw).map(Route::Callback);
    }
    if url.scheme() == "nuviofork" || url.fragment().is_some() {
        return Err(INVALID.into());
    }
    // A misspelled auth host or an implicit token must never be offered as an add-on.
    if url.query_pairs().any(|(k, _)| {
        matches!(
            k.to_ascii_lowercase().as_str(),
            "access_token" | "refresh_token" | "state" | "code_verifier" | "client_secret"
        ) || (host != "party" && k.eq_ignore_ascii_case("code"))
    }) {
        return Err(INVALID.into());
    }
    if host.contains('.') || host == "localhost" || host.bytes().any(|b| b.is_ascii_digit()) {
        let target = Url::parse(&format!("https://{tail}")).map_err(|_| INVALID)?;
        if target.host_str().is_none()
            || target.password().is_some()
            || !target.username().is_empty()
        {
            return Err(INVALID.into());
        }
        return Ok(Route::Addon(target.into()));
    }
    if url.scheme() != "nuvio" || !host.eq_ignore_ascii_case(authority) {
        return Err(INVALID.into());
    }
    let path = tail[authority.len()..].split('?').next().unwrap_or("");
    let parts = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(segment)
        .collect::<Result<Vec<_>>>()?;
    let mut query = BTreeMap::new();
    for (k, v) in url.query_pairs() {
        if k.is_empty()
            || v.contains('\u{fffd}')
            || v.chars().any(char::is_control)
            || query.insert(k.into_owned(), v.into_owned()).is_some()
        {
            return Err(INVALID.into());
        }
    }
    let get = |names: &[&str]| {
        names.iter().find_map(|name| {
            query
                .get(*name)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        })
    };
    let qkind = get(&["type", "mediaType", "media_type"]);
    let path_meta = || {
        meta(
            parts.first().ok_or(INVALID)?,
            parts.get(1).ok_or(INVALID)?,
            false,
        )
    };
    match host.as_str() {
        "downloads" if parts.is_empty() && query.is_empty() => Ok(Route::Downloads),
        "party" => {
            let raw = match (parts.as_slice(), get(&["code"])) {
                ([item], None) => item.as_str(),
                ([], Some(item)) => item,
                _ => return Err(INVALID.into()),
            };
            let code = crate::party::code(raw);
            if code.len() != 6 || code != raw.replace([' ', '-'], "").to_ascii_uppercase() {
                return Err(INVALID.into());
            }
            Ok(Route::Party(code))
        }
        "meta" => {
            if let Some(kind) = qkind {
                if let Some(id) = get(&["id", "imdb", "imdbId", "imdb_id"]) {
                    return meta(kind, id, false);
                }
                if let Some(id) = get(&["tmdb", "tmdbId", "tmdb_id"]) {
                    return meta(kind, id, true);
                }
            }
            path_meta()
        }
        "detail" | "details" | "open" | "watch" => path_meta(),
        "imdb" | "tmdb" => {
            let first = parts.first().ok_or(INVALID)?;
            let (kind, id) = if let Some(kind) = media_kind(first) {
                (kind, parts.get(1).ok_or(INVALID)?)
            } else {
                (qkind.ok_or(INVALID)?, first)
            };
            meta(kind, id, host == "tmdb")
        }
        _ => meta(&host, parts.first().ok_or(INVALID)?, false),
    }
}
