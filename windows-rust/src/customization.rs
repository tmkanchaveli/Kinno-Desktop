//! Windows display choices backed only by the existing protected properties.
//! Legacy JSON is copied verbatim once. Edits patch the corresponding member,
//! leaving unrelated and future data intact. No call reads an external profile.
use crate::{
    model::{Data, Profile},
    storage::{Legacy, Result},
};
use serde_json::{Map, Value};

mod details;
mod locale;
mod style;
pub use details::{Background, Details, EpisodeStyle, Ratings, Row, Section};
pub use locale::{LANGUAGES, effective_language, language, resolve_language};
pub use style::{Artwork, CORNERS, Depth, Style, Surface, WIDTHS};

const STYLE: &str = "poster_card_style";
const DEPTH: &str = "card_depth_style_payload";
const DETAILS: &str = "meta_screen_settings";
const LANGUAGE: &str = "selected_app_language";
const PROJECTED: &str = "kinno.windows.customization.v1";
const MAX_JSON: usize = 256 * 1024;
const REPAIR: &str =
    "These saved options cannot be edited. Reset this section to use the defaults.";
const INVALID: &str = "Choose a supported value for this setting.";
const BLOCKED: &str = "This option is unavailable with the current settings.";
type Object = Map<String, Value>;

fn belongs(profile: &Profile, source: &Legacy) -> bool {
    let Some(raw) = source.get("nuvio_profiles").and_then(|p| p.get("profiles")) else {
        return profile.slot == 1
            && profile.identity.remote_id.is_empty()
            && profile.identity.owner.is_empty();
    };
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let Some(rows) = root["profiles"].as_array() else {
        return false;
    };
    let mut matches = rows.iter().filter(|r| {
        r.get("profile_index").map_or(Some(1), Value::as_u64) == Some(u64::from(profile.slot))
    });
    let Some(row) = matches.next() else {
        return false;
    };
    if matches.next().is_some() {
        return false;
    }
    let id = row["id"].as_str().unwrap_or_default();
    let owner = row["user_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| root["userId"].as_str())
        .unwrap_or_default();
    id == profile.identity.remote_id
        && owner == profile.identity.owner
        && (!id.is_empty() || row["name"].as_str() == Some(&profile.name))
}

/// Call after the approved legacy copy and when opening earlier native data.
/// One marker covers *all* slots, including missing entries. Deleted slots,
/// explicitly reset choices and damaged fields cannot repopulate on reopen.
pub fn project(data: &mut Data) {
    let sources = [
        ("nuvio_poster_card_style", STYLE),
        ("nuvio_card_depth_style", DEPTH),
        ("nuvio_meta_screen_settings", DETAILS),
    ];
    if data.device.contains_key(PROJECTED)
        || !(data.legacy.contains_key("nuvio_theme_settings")
            || sources
                .iter()
                .any(|(name, _)| data.legacy.contains_key(*name)))
    {
        return;
    }
    if let Some(code) = data
        .legacy
        .get("nuvio_theme_settings")
        .and_then(|p| p.get(LANGUAGE))
        .filter(|s| s.len() <= 128)
    {
        data.device
            .entry(LANGUAGE.into())
            .or_insert_with(|| code.clone());
    }
    for p in &mut data.profiles {
        if !(1..=6).contains(&p.slot) || !belongs(p, &data.legacy) {
            continue;
        }
        for (owner, key) in sources {
            if let Some(raw) = data
                .legacy
                .get(owner)
                .and_then(|v| v.get(&format!("{key}_{}", p.slot)))
                .filter(|s| s.len() <= MAX_JSON)
            {
                p.settings.entry(key.into()).or_insert_with(|| raw.clone());
            }
        }
    }
    data.device.insert(PROJECTED.into(), "1".into());
}

fn object(p: &Profile, key: &str) -> Result<Object> {
    let Some(raw) = p.settings.get(key) else {
        return Ok(Object::new());
    };
    if raw.len() > MAX_JSON {
        return Err(REPAIR.into());
    }
    if raw.trim().is_empty() {
        return Ok(Object::new());
    }
    serde_json::from_str(raw).map_err(|_| REPAIR.into())
}
fn value(p: &Profile, key: &str) -> Value {
    Value::Object(object(p, key).unwrap_or_default())
}
fn integer(v: &Value) -> Option<i32> {
    i32::try_from(v.as_i64()?).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Language(String),
    Hover(bool),
    Delay(i32),
    Width(i32),
    Corners(i32),
    Landscape(bool),
    HideLabels(bool),
    Clearlogo(bool),
    Artwork(Artwork),
    Depth(bool),
    Edge(i32),
    Coverage(i32),
    Sheen(i32),
    Surface(Surface, bool),
    Background(Background),
    Tabs(bool),
    Episodes(EpisodeStyle),
    Blur(bool),
    Overall(bool),
    Ratings(Ratings),
    Visible(Section, bool),
    Move(Section, Section),
    Group(Section, Option<u8>),
    ResetStyle,
    ResetDepth,
    ResetDetails,
}
impl Change {
    /// Includes dependencies and valid target checks. Read on the active slot
    /// again at commit, including checks for locked or switched profiles.
    pub fn available(&self, data: &Data) -> bool {
        let Some(p) = data.profiles.iter().find(|p| p.slot == data.active_slot) else {
            return false;
        };
        if p.needs_pin() {
            return false;
        }
        match *self {
            Self::Language(ref code) => locale::exact(code).is_some(),
            Self::Delay(ms) => Style::read(p).hover && (500..=5000).contains(&ms) && ms % 500 == 0,
            Self::Width(v) => WIDTHS.contains(&v),
            Self::Corners(v) => CORNERS.contains(&v),
            Self::Edge(v) | Self::Coverage(v) | Self::Sheen(v) => {
                Depth::read(p).enabled && (0..=100).contains(&v)
            }
            Self::Surface(..) => Depth::read(p).enabled,
            Self::Visible(id, _) => id.editable(),
            Self::Move(a, b) => a.editable() && b.editable() && a != b,
            Self::Group(id, group) => Details::read(p).can_group(id, group),
            _ => true,
        }
    }
    fn key(&self) -> &'static str {
        match self {
            Self::Language(_) => LANGUAGE,
            Self::Depth(_)
            | Self::Edge(_)
            | Self::Coverage(_)
            | Self::Sheen(_)
            | Self::Surface(..)
            | Self::ResetDepth => DEPTH,
            Self::Background(_)
            | Self::Tabs(_)
            | Self::Episodes(_)
            | Self::Blur(_)
            | Self::Overall(_)
            | Self::Ratings(_)
            | Self::Visible(..)
            | Self::Move(..)
            | Self::Group(..)
            | Self::ResetDetails => DETAILS,
            _ => STYLE,
        }
    }
}

/// Use inside Store::edit. A rejected change leaves every property untouched.
pub fn apply(data: &mut Data, change: Change) -> Result<()> {
    if !change.available(data) {
        return Err(BLOCKED.into());
    }
    let key = change.key();
    if let Change::Language(code) = change {
        data.device
            .insert(key.into(), locale::exact(&code).ok_or(INVALID)?.into());
        return Ok(());
    }
    let p = data.active_mut();
    let mut obj = match object(p, key) {
        Ok(obj) => obj,
        Err(_)
            if matches!(
                change,
                Change::ResetDetails | Change::ResetDepth | Change::ResetStyle
            ) =>
        {
            Object::new()
        }
        Err(e) => return Err(e),
    };
    if key == DETAILS {
        details::edit(p, &mut obj, change)?
    } else {
        style::edit(&mut obj, change)?
    }
    let encoded = serde_json::to_string(&obj).map_err(|_| REPAIR)?;
    if encoded.len() > MAX_JSON {
        return Err(REPAIR.into());
    }
    p.settings.insert(key.into(), encoded);
    Ok(())
}
