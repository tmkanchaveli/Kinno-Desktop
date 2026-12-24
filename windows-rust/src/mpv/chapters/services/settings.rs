//! The four legacy keys and the Windows lookup choice are per viewer. The read-only import
//! snapshot is kept intact even if an invalid active value is discarded.
use super::{Properties, Services, endpoint, token};
use crate::storage::{Legacy, Result};

pub const KEYS: [&str; 5] = [
    "introdb_lookup_enabled",
    "animeskip_enabled",
    "animeskip_client_id",
    "intro_submit_enabled",
    "introdb_api_key",
];

/// Local syntax only. It does not establish that a service accepts this value.
pub fn valid_key(value: &str) -> bool {
    value.len() <= 4096 && token(value.trim_matches(' '))
}
pub fn set(values: &mut Properties, key: &str, value: Option<&str>) -> Result<()> {
    if !KEYS.contains(&key) {
        return Err("Unknown skip setting.".into());
    }
    let Some(raw) = value else {
        values.remove(key);
        return Ok(());
    };
    let clean = match key {
        "animeskip_enabled" | "intro_submit_enabled" | "introdb_lookup_enabled"
            if matches!(raw, "true" | "false") =>
        {
            raw
        }
        "animeskip_client_id" | "introdb_api_key" if valid_key(raw) => raw.trim_matches(' '),
        "animeskip_enabled" | "intro_submit_enabled" | "introdb_lookup_enabled" => {
            return Err("Choose on or off.".into());
        }
        _ => return Err("Enter a key without spaces or control characters.".into()),
    };
    values.insert(key.to_owned(), clean.to_owned());
    Ok(())
}
pub fn import(legacy: &Legacy, slot: u8, values: &mut Properties) {
    if !(1..=6).contains(&slot) {
        return;
    }
    let Some(source) = legacy.get("nuvio_player_settings") else {
        return;
    };
    for key in KEYS {
        let Some(value) = source.get(&format!("{key}_{slot}")) else {
            continue;
        };
        // Preserve a later explicit choice. Generic import may have copied
        // this same raw value first, including a malformed credential.
        if values.get(key).is_some_and(|present| present != value) {
            continue;
        }
        if set(values, key, Some(value)).is_err() {
            values.remove(key);
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub anime_enabled: bool,
    pub anime_key: bool,
    pub anime_ready: bool,
    pub intro_configured: bool,
    pub intro_enabled: bool,
    pub submit_enabled: bool,
    pub submit_key: bool,
    pub submit_ready: bool,
    pub lookup_ready: bool,
}
impl Services {
    pub fn capabilities(&self) -> Capabilities {
        if !self.current() {
            return Capabilities::default();
        }
        let intro_configured = self.configured();
        let anime_ready = self.anime_enabled
            && token(&self.anime_client)
            && endpoint(&self.graphql, "graphql").is_some();
        Capabilities {
            anime_enabled: self.anime_enabled,
            anime_key: self.anime_key,
            anime_ready,
            intro_configured,
            intro_enabled: self.intro_enabled && intro_configured,
            submit_enabled: self.submit_enabled,
            submit_key: self.has_submit_key,
            submit_ready: self.submit_enabled && token(&self.submit_key) && intro_configured,
            lookup_ready: self.enabled && ((self.intro_enabled && intro_configured) || anime_ready),
        }
    }
}
