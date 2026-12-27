//! Optional desktop peer playback. Reading a profile or listing a source never
//! loads a library, opens a connection or grants permission to start a stream.
use crate::storage::{Legacy, Properties, Result};
mod abi;
mod native;
mod selection;
mod session;
pub use native::verify_installation;
#[cfg(target_os = "macos")]
pub(crate) use native::check_abi;
pub use session::{Stats, Stream};
mod cache;
#[cfg(test)]
mod tests;
pub use cache::{CacheOwner, CacheState, Scope, cache_state_for, clear_cache_for, scope};
#[cfg(test)]
pub use cache::{cache_state, clear_cache};
pub use selection::{Candidate, Consent, Review};

pub const KEYS: [&str; 5] = [
    "p2p_enabled",
    "enable_upload",
    "hide_torrent_stats",
    "torrent_profile",
    "cache_size",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    Soft,
    #[default]
    Balanced,
    Fast,
}
impl Profile {
    pub const ALL: [Self; 3] = [Self::Soft, Self::Balanced, Self::Fast];

    pub fn key(self) -> &'static str {
        match self {
            Self::Soft => "SOFT",
            Self::Balanced => "BALANCED",
            Self::Fast => "FAST",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cache {
    None,
    #[default]
    Gb2,
    Gb5,
    Gb10,
}
impl Cache {
    pub const ALL: [Self; 4] = [Self::None, Self::Gb2, Self::Gb5, Self::Gb10];

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Gb2 => "GB_2",
            Self::Gb5 => "GB_5",
            Self::Gb10 => "GB_10",
        }
    }
    pub fn bytes(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Gb2 => 2 << 30,
            Self::Gb5 => 5 << 30,
            Self::Gb10 => 10 << 30,
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub upload: bool,
    pub hide_stats: bool,
    pub profile: Profile,
    pub cache: Cache,
}
impl From<&Properties> for Settings {
    fn from(values: &Properties) -> Self {
        let get = |key| values.get(key).map(String::as_str);
        Self {
            enabled: get("p2p_enabled") == Some("true"),
            upload: get("enable_upload") == Some("true"),
            hide_stats: get("hide_torrent_stats") == Some("true"),
            profile: get("torrent_profile")
                .and_then(Profile::parse)
                .unwrap_or_default(),
            cache: get("cache_size").and_then(Cache::parse).unwrap_or_default(),
        }
    }
}

/// Keep original values for rollback, including unknown future modes. Existing
/// profile choices take precedence. A setting never represents session consent.
pub fn import(legacy: &Legacy, slot: u8, values: &mut Properties) {
    if !(1..=6).contains(&slot) {
        return;
    }
    if let Some(source) = legacy.get("torrent_settings") {
        for key in KEYS {
            if let Some(value) = source.get(&format!("{key}_{slot}")) {
                values.entry(key.into()).or_insert_with(|| value.clone());
            }
        }
    }
}

/// None resets just this control to its safe default.
pub fn set(values: &mut Properties, key: &str, value: Option<&str>) -> Result<()> {
    let valid = match (key, value) {
        ("p2p_enabled" | "enable_upload" | "hide_torrent_stats", Some("true" | "false")) => true,
        ("torrent_profile", Some(s)) => Profile::parse(s).is_some(),
        ("cache_size", Some(s)) => Cache::parse(s).is_some(),
        (_, None) => KEYS.contains(&key),
        _ => false,
    };
    if !valid {
        return Err("Choose one of the available peer playback options.".into());
    }
    if let Some(s) = value {
        values.insert(key.into(), s.into());
    } else {
        values.remove(key);
    }
    Ok(())
}
