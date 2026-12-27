use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    name: String,
    version: String,
    description: Option<String>,
    author: Option<String>,
    scrapers: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    name: String,
    version: String,
    filename: String,
    description: Option<String>,
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    has_settings: bool,
    #[serde(default = "default_types")]
    supported_types: Vec<String>,
    supported_platforms: Option<Vec<String>>,
    disabled_platforms: Option<Vec<String>>,
    content_language: Option<Vec<String>>,
    supported_formats: Option<Vec<String>>,
    formats: Option<Vec<String>>,
    supports_external_player: Option<bool>,
    limited: Option<bool>,
    sha256: Option<String>,
    integrity: Option<String>,
}

fn default_enabled() -> bool {
    true
}
fn default_types() -> Vec<String> {
    vec!["movie".into(), "tv".into()]
}

pub(super) fn normalize(raw: &str) -> Result<Url> {
    let url = crate::providers::normalize(raw).map_err(|_| "Enter a valid plugin manifest URL.")?;
    permitted(&url)?;
    Ok(url)
}

fn permitted(url: &Url) -> Result<()> {
    if matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback())
        || url.host_str() == Some("localhost")
    {
        return Ok(());
    }
    if url.scheme() != "https" || net::local(url) || url.domain().is_none() {
        return Err("Use HTTPS or an explicit loopback plugin repository.".into());
    }
    Ok(())
}

pub(super) fn code_url(base: &Url, name: &str) -> Result<Url> {
    let value = name.trim();
    if value.is_empty()
        || value.len() > 4096
        || value.starts_with("//")
        || value.contains(['\\', '#'])
        || value.chars().any(char::is_control)
    {
        return Err(INVALID.into());
    }
    let path = value
        .split('?')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if path.split('/').any(|p| matches!(p, "." | ".."))
        || ["%2e", "%2f", "%5c", "%00"]
            .iter()
            .any(|k| path.contains(k))
    {
        return Err(INVALID.into());
    }
    let raw = if value.contains("://") {
        value.to_owned()
    } else {
        if path.contains(':') {
            return Err(INVALID.into());
        }
        let mut folder = base.clone();
        folder.set_query(None);
        folder
            .join(value.trim_start_matches('/'))
            .map_err(|_| INVALID)?
            .to_string()
    };
    let url = net::endpoint(&raw).map_err(|_| INVALID)?;
    permitted(&url)?;
    if (net::local(&url) || net::local(base)) && base.origin() != url.origin() {
        return Err(INVALID.into());
    }
    Ok(url)
}
fn safe(raw: String, max: usize) -> Result<String> {
    if raw.contains("://") {
        return Err(INVALID.into());
    }
    text(raw, max)
}
fn text(raw: String, max: usize) -> Result<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.len() > max
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(INVALID.into());
    }
    Ok(raw.into())
}
fn description(v: Option<String>) -> Result<String> {
    let Some(raw) = v.filter(|s| !s.trim().is_empty()) else {
        return Ok(String::new());
    };
    text(raw.split_whitespace().collect::<Vec<_>>().join(" "), 4096)
}
fn labels(list: Option<Vec<String>>) -> Result<Vec<String>> {
    let list = list.unwrap_or_default();
    if list.len() > 64 {
        return Err(INVALID.into());
    }
    list.into_iter().map(|s| safe(s, 80)).collect()
}
fn integrity(entry: &Entry) -> Result<Option<String>> {
    let mut expected = None;
    if let Some(s) = &entry.sha256 {
        if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID.into());
        }
        expected = Some(s.to_ascii_lowercase())
    }
    if let Some(s) = &entry.integrity {
        let raw = STANDARD
            .decode(s.strip_prefix("sha256-").ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        if raw.len() != 32 {
            return Err(INVALID.into());
        }
        let hex = raw.iter().map(|v| format!("{v:02x}")).collect::<String>();
        if expected.as_ref().is_some_and(|v| *v != hex) {
            return Err(INVALID.into());
        }
        expected = Some(hex)
    }
    Ok(expected)
}
pub(super) fn parse(url: &Url, bytes: &[u8]) -> Result<Repository> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if manifest.scrapers.is_empty() || manifest.scrapers.len() > MAX_SCRAPERS {
        return Err(INVALID.into());
    }
    let mut repository = Repository {
        id: format!("plugin-repo-{}", digest(url.as_str())),
        manifest: url.as_str().to_owned(),
        origin: url.origin().ascii_serialization(),
        name: safe(manifest.name, 180)?,
        version: safe(manifest.version, 96)?,
        author: description(manifest.author)?,
        description: description(manifest.description)?,
        ..Default::default()
    };
    let mut seen = BTreeSet::new();
    for e in manifest.scrapers {
        let expected_digest = integrity(&e)?;
        let key = safe(e.id, 180)?;
        if !seen.insert(key.to_ascii_lowercase()) {
            return Err(INVALID.into());
        }
        let url = code_url(url, &e.filename)?;
        let platforms = labels(e.supported_platforms)?;
        let disabled_platforms = labels(e.disabled_platforms)?;
        let matches = |s: &String| {
            let name = s.to_ascii_lowercase();
            matches!(name.as_str(), "desktop" | "jvm")
                || name.eq_ignore_ascii_case(crate::SYSTEM_NAME)
                || (cfg!(target_os = "macos") && matches!(name.as_str(), "mac" | "darwin" | "osx"))
        };
        let compatible = (platforms.is_empty() || platforms.iter().any(matches))
            && !disabled_platforms.iter().any(matches);
        let types = labels(Some(e.supported_types))?;
        repository.scrapers.push(Scraper {
            id: format!("plugin-{}", digest(format!("{}\0{}", repository.id, key))),
            key,
            name: safe(e.name, 180)?,
            version: safe(e.version, 96)?,
            description: description(e.description)?,
            origin: url.origin().ascii_serialization(),
            filename: e.filename,
            expected_digest,
            compatible: compatible && !types.is_empty(),
            manifest_enabled: e.enabled,
            has_settings: e.has_settings,
            types,
            platforms,
            disabled_platforms,
            languages: labels(e.content_language)?,
            formats: labels(e.formats.or(e.supported_formats))?,
            external_player: e.supports_external_player,
            limited: e.limited,
            settings: json!({}),
            ..Default::default()
        })
    }
    Ok(repository)
}
