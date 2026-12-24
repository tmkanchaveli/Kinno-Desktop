use super::*;
use crate::storage::Legacy;

pub const ENABLED: &str = "debrid_enabled";
pub const CLOUD: &str = "debrid_cloud_library_enabled";
pub const PREFERRED: &str = "debrid_preferred_resolver_provider_id";
pub const LIMIT: &str = "debrid_instant_playback_preparation_limit";
pub const PREFERENCES: &str = "debrid_stream_preferences";
pub const MAX_RESULTS: &str = "debrid_stream_max_results";
pub const SORT: &str = "debrid_stream_sort_mode";
pub const MINIMUM: &str = "debrid_stream_minimum_quality";
pub const DV: &str = "debrid_stream_dolby_vision_filter";
pub const HDR: &str = "debrid_stream_hdr_filter";
pub const CODEC: &str = "debrid_stream_codec_filter";
pub const NAME: &str = "debrid_stream_name_template";
pub const DESCRIPTION: &str = "debrid_stream_description_template";

pub(in crate::integrations) fn import(p: &mut Profile, legacy: &Legacy) -> Result<()> {
    let Some(map) = legacy.get("nuvio_debrid_settings") else {
        return Ok(());
    };
    // Same slot only. Never resume device pairing, copy an unknown provider
    // token, or expose the hidden Real-Debrid account as an active resolver.
    for key in [
        ENABLED,
        CLOUD,
        PREFERRED,
        LIMIT,
        PREFERENCES,
        MAX_RESULTS,
        SORT,
        MINIMUM,
        DV,
        HDR,
        CODEC,
        NAME,
        DESCRIPTION,
        Provider::Torbox.key(),
        Provider::Premiumize.key(),
        "debrid_real_debrid_api_key",
    ] {
        if let Some(v) = map.get(&format!("{key}_{}", p.slot)) {
            if v.len() > 128 * 1024 {
                return Err("The copied debrid settings exceed the supported size.".into());
            }
            p.settings.entry(key.into()).or_insert_with(|| v.clone());
        }
    }
    Ok(())
}

pub(super) fn setting<'a>(p: &'a Profile, key: &str) -> &'a str {
    p.settings.get(key).map_or("", |v| v.trim())
}

pub(super) fn credential(raw: &str) -> Result<String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 2048 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Enter a valid debrid credential.".into());
    }
    Ok(value.to_owned())
}

pub(super) fn origin_key(provider: Provider) -> String {
    format!("debrid_{}_fixture", provider.id())
}

#[derive(Clone)]
pub struct Settings {
    pub enabled: bool,
    pub cloud_library_enabled: bool,
    pub provider: Option<Provider>,
    pub preparation_limit: usize,
    pub max_results: usize,
    pub(super) preferences: Value,
    connected: Vec<Provider>,
}

impl Settings {
    pub fn from_profile(p: &Profile) -> Self {
        let connected: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|&pr| {
                !p.needs_pin()
                    && credential(setting(p, pr.key())).is_ok()
                    && (setting(p, &origin_key(pr)).is_empty() || cfg!(test) || net::isolated())
            })
            .collect();
        let preferred = Provider::parse(setting(p, PREFERRED));
        let provider = preferred
            .filter(|pr| connected.contains(pr))
            .or_else(|| connected.first().copied());
        let (preferences, _) = filters::load(p);
        Self {
            enabled: provider.is_some() && setting(p, ENABLED).eq_ignore_ascii_case("true"),
            cloud_library_enabled: !setting(p, CLOUD).eq_ignore_ascii_case("false"),
            provider,
            preparation_limit: setting(p, LIMIT)
                .parse::<usize>()
                .unwrap_or_default()
                .min(5),
            max_results: limit(&preferences["maxResults"]),
            preferences,
            connected,
        }
    }
    pub fn connected(&self, provider: Provider) -> bool {
        self.connected.contains(&provider)
    }
}

pub(super) fn limit(v: &Value) -> usize {
    unsigned(v).unwrap_or_default().min(100) as usize
}

pub(super) fn legacy_preferences(p: &Profile) -> Value {
    let mut prefs =
        json!({"maxResults":setting(p,MAX_RESULTS).parse::<u32>().unwrap_or_default().min(100)});
    prefs["sortCriteria"] = match setting(p, SORT) {
        "QUALITY_DESC" => json!([{"key":"RESOLUTION"},{"key":"QUALITY"},{"key":"SIZE"}]),
        "SIZE_ASC" => json!([{"key":"SIZE","direction":"ASC"}]),
        "SIZE_DESC" => json!([{"key":"SIZE"}]),
        _ => json!([]),
    };
    prefs["requiredResolutions"] = match setting(p, MINIMUM) {
        "P720" => json!(["P2160", "P1440", "P1080", "P720"]),
        "P1080" => json!(["P2160", "P1440", "P1080"]),
        "P2160" => json!(["P2160"]),
        _ => json!([]),
    };
    prefs["requiredEncodes"] = match setting(p, CODEC) {
        "H264" => json!(["AVC"]),
        c @ ("HEVC" | "AV1") => json!([c]),
        _ => json!([]),
    };
    let mut required: Vec<&str> = Vec::new();
    let mut excluded: Vec<&str> = Vec::new();
    for (key, tags) in [
        (DV, &["DV", "DV_ONLY", "HDR_DV"][..]),
        (
            HDR,
            &["HDR", "HDR10", "HDR10_PLUS", "HLG", "HDR_ONLY", "HDR_DV"],
        ),
    ] {
        match setting(p, key) {
            "ONLY" => required.extend(tags),
            "EXCLUDE" => excluded.extend(tags),
            _ => {}
        }
    }
    prefs["requiredVisualTags"] = json!(required);
    prefs["excludedVisualTags"] = json!(excluded);
    prefs
}

/// Edit legacy controls without dropping the other dimensions of a saved
/// advanced-preferences object. Direct writes are sufficient for basic keys.
pub fn set_filter(p: &mut Profile, key: &str, value: &str) -> Result<()> {
    filters::basic(p, key, value)
}

pub fn disconnect(p: &mut Profile, provider: Provider) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    p.tracking.debrid.session = std::sync::Arc::new(());
    p.settings.remove(provider.key());
    p.settings.remove(&origin_key(provider));
    let next = Settings::from_profile(p).provider;
    p.settings
        .insert(PREFERRED.into(), next.map_or("", Provider::id).into());
    if next.is_none() {
        p.settings.insert(ENABLED.into(), "false".into());
    }
    Ok(())
}
