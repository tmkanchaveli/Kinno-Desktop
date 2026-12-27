#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, target_os = "macos"))]
mod state_envelope;
#[cfg(test)]
#[path = "../tests/support/deny_save.rs"]
mod test_store;

/// Compose fixed UI copy at compile time. Never substitute user or provider text.
#[cfg(windows)]
#[macro_export]
macro_rules! device_text {
    ($before:literal $(, $after:literal)?) => { concat!($before, "PC" $(, $after)?) };
}
#[cfg(target_os = "macos")]
#[macro_export]
macro_rules! device_text {
    ($before:literal $(, $after:literal)?) => { concat!($before, "Mac" $(, $after)?) };
}

pub const SYSTEM_NAME: &str = if cfg!(windows) { "Windows" } else { "macOS" };

pub mod hold;
pub mod home_preferences;
pub mod mpv;
pub mod theme;
pub mod storage;
pub mod model;

pub mod instance;
pub mod labels;
pub mod prefs;
pub mod focus;
pub mod font_import;
pub mod caption_fonts;
pub mod net;
pub mod customization;
pub mod translation;
pub mod updates;
pub mod notices;
pub mod selection;

pub mod providers;
pub mod tasks;

pub mod release;

pub mod subtitles;

pub mod websocket;

pub mod service;

pub mod party;

pub mod downloads;

pub mod guide;

pub mod sports;

pub mod profiles;

pub mod sync;
pub mod sets;
pub mod servers;


pub mod tmdb;

pub mod shuffle;

pub mod tracks;

pub mod integrations;
pub mod peer;

pub mod appearance;

/// Offline packaging gate. This runs before storage, account, window or IPC setup.
#[cfg(target_os = "macos")]
pub fn verify_macos_bundle() -> storage::Result<()> {
    net::isolate();
    let credits = notices::Catalog::packaged()?;
    for index in 0..credits.entries().len() {
        credits.text(index)?;
    }
    if credits.partial() { return Err("Incomplete local package notices.".into()) }
    peer::check_abi()?;
    mpv::Engine::check_bundle()?;
    Ok(())
}
