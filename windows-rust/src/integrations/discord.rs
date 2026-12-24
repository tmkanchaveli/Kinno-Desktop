//! Opt-in Windows rich presence. Only a sanitized activity crosses IPC.
//! The UI owns consent, viewer changes and the explicit shutdown call.
use crate::{
    model::{Title, now},
    net, providers,
    storage::Result,
};
use serde::Serialize;
use std::time::{Duration, Instant};

mod ipc;
mod worker;
pub use worker::{Presence, Status};
#[cfg(test)]
mod tests;

/// Accept a Discord application snowflake, never an OAuth token or URL.
pub fn valid_id(raw: &str) -> bool {
    (17..=20).contains(&raw.len())
        && !raw.starts_with('0')
        && raw.bytes().all(|c| c.is_ascii_digit())
        && raw.parse::<u64>().is_ok()
}

fn short(text: &str, limit: usize) -> String {
    let mut last = limit.min(text.len());
    while !text.is_char_boundary(last) {
        last -= 1
    }
    text[..last].trim().to_owned()
}
fn label(text: &str) -> Option<String> {
    if text.len() > 1024
        || text.trim().is_empty()
        || text.contains(['\\', '/', '?', '@', '=', '%', '#', '|'])
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    let low = text.trim().to_ascii_lowercase();
    if low.as_bytes().get(1) == Some(&b':')
        || [
            "file:",
            "http:",
            "https:",
            "magnet:",
            "token:",
            "password:",
            "key:",
            "bearer ",
            "authorization:",
            "localhost",
            "www.",
        ]
        .iter()
        .any(|q| low.contains(q))
        || [
            ".mkv", ".mp4", ".avi", ".mov", ".webm", ".m3u8", ".ts", ".m4v",
        ]
        .iter()
        .any(|q| low.ends_with(q))
        || low
            .split_whitespace()
            .any(|word| word.len() > 32 && word.is_ascii())
    {
        return None;
    }
    Some(short(text, 120))
}

fn public_title(t: &Title) -> Option<String> {
    if !matches!(t.kind.as_str(), "movie" | "series" | "anime" | "show")
        || matches!(t.provider.as_str(), "" | "local")
        || t.server.is_some()
        || t.id.starts_with("srv1:")
        || t.id.starts_with("local-")
        || t.name.trim() == t.id
        || t.external_ids.iter().any(|v| v == t.name.trim())
        || (t.kind == "movie"
            && t.episodes
                .first()
                .is_some_and(|e| e.unavailable || providers::future(&e.released)))
        || providers::future(&t.released)
        || providers::future(&t.year)
        || t.year
            .get(..4)
            .and_then(|v| v.parse::<i32>().ok())
            .is_some_and(|v| v > time::OffsetDateTime::now_utc().year())
    {
        return None;
    }
    label(&t.name)
}

fn artwork(url: &str) -> Option<String> {
    let path = url.strip_prefix("https://image.tmdb.org/t/p/")?;
    let (size, name) = path.split_once('/')?;
    let (stem, extension) = name.split_once('.')?;
    if !matches!(
        size,
        "w92" | "w154" | "w185" | "w342" | "w500" | "w780" | "original"
    ) || !matches!(extension, "jpg" | "png" | "webp")
        || !(12..=40).contains(&stem.len())
        || !stem.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(url.into())
}

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Times {
    start: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u64>,
}
#[derive(Clone, PartialEq, Eq, Serialize)]
struct Assets {
    large_image: String,
    large_text: String,
}

/// Private fields keep paths, provider IDs, episode IDs, user settings and
/// authentication data out of the public payload. Do not derive Deserialize.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    #[serde(rename = "type")]
    kind: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    details: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamps: Option<Times>,
    #[serde(skip_serializing_if = "Option::is_none")]
    assets: Option<Assets>,
}
impl Snapshot {
    pub fn idle() -> Self {
        Self {
            kind: 3,
            name: None,
            details: "Browsing Kinno".into(),
            state: None,
            timestamps: None,
            assets: None,
        }
    }
    /// Use static tab names only. A search term is never a valid tab.
    pub fn browsing(tab: &str) -> Self {
        let topic = match tab.to_ascii_lowercase().as_str() {
            "home" => "Home",
            "search" => "Search",
            "library" => "Library",
            "settings" => "Settings",
            "live" | "live tv" => "Live TV",
            "sports" => "Sports",
            "history" => "History",
            "downloads" => "Downloads",
            "collections" => "Collections",
            "upcoming" => "Upcoming",
            "watching" => "Watching",
            "browse" => "Browse",
            "discover" => "Discover",
            _ => return Self::idle(),
        };
        Self {
            details: format!("Browsing {topic}"),
            ..Self::idle()
        }
    }
    pub fn details(title: &Title) -> Self {
        let Some(name) = public_title(title) else {
            return Self::idle();
        };
        Self {
            details: short(&format!("Viewing {name}"), 128),
            ..Self::idle()
        }
    }
    pub fn player(
        title: &Title,
        ep: usize,
        playing: bool,
        position_ms: u64,
        duration_ms: u64,
    ) -> Self {
        let Some(name) = public_title(title) else {
            return Self::idle();
        };
        let Some(item) = title.episodes.get(ep) else {
            return Self::idle();
        };
        if item.unavailable || providers::future(&item.released) {
            return Self::idle();
        }
        let mut state = if item.number > 0 {
            let base = format!("S{}, E{}", item.season, item.number);
            match label(&item.title).filter(|n| n != &name && n != &item.id) {
                Some(episode) => short(&format!("{base}: {episode}"), 112),
                None => base,
            }
        } else {
            String::new()
        };
        if !playing {
            if !state.is_empty() {
                state.push_str(" • ")
            }
            state.push_str("Paused");
        }
        let timestamps = playing.then(|| {
            let position = if duration_ms > 0 {
                position_ms.min(duration_ms)
            } else {
                position_ms
            };
            let start = now().saturating_sub(position) / 1000;
            Times {
                start,
                end: (duration_ms >= 1000).then(|| start.saturating_add(duration_ms / 1000)),
            }
        });
        let assets = artwork(&title.poster).map(|large_image| Assets {
            large_image,
            large_text: name.clone(),
        });
        Self {
            kind: 3,
            name: Some(name.clone()),
            details: name,
            state: (!state.is_empty()).then_some(state),
            timestamps,
            assets,
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.name == other.name
            && self.details == other.details
            && self.state == other.state
            && self.assets == other.assets
            && match (&self.timestamps, &other.timestamps) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.start.abs_diff(b.start) <= 2
                        && a.end.map(|v| v - a.start) == b.end.map(|v| v - b.start)
                }
                _ => false,
            }
    }
}
