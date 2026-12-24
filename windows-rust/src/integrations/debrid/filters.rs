//! Typed, reversible edits to the existing per-profile preference document.
//! Unsupported fields are opaque. A malformed document requires recovery.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_LIMIT: u32 = 100;
pub const MAX_GB: u32 = 100;
const LIMIT_FIELDS: [&str; 5] = [
    "maxResults",
    "maxPerResolution",
    "maxPerQuality",
    "sizeMinGb",
    "sizeMaxGb",
];
const MAX_BYTES: usize = 128 * 1024;
const MALFORMED: &str = "The saved stream filters are unreadable. Recover them before editing.";
const INVALID_OPTION: &str = "Choose a supported filter value.";
const INVALID_RANGE: &str =
    "Use 0 to 100 GB, with the maximum at least the minimum, or 0 for no maximum.";
const INVALID_LIMIT: &str = "Choose 0 for no limit or a value from 1 to 100.";
const TOO_LARGE: &str = "The stream filters exceed the supported size.";

type Options = &'static [(&'static str, &'static str)];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Direction {
    Asc,
    Desc,
}
impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Asc => "Ascending",
            Self::Desc => "Descending",
        }
    }
    fn raw(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Mode {
    Prefer,
    Require,
    Exclude,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Prefer => "Prefer",
            Self::Require => "Require",
            Self::Exclude => "Exclude",
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::Prefer => "preferred",
            Self::Require => "required",
            Self::Exclude => "excluded",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Key {
    Resolution,
    Quality,
    Visual,
    Audio,
    Channel,
    Encode,
    Size,
    Language,
    Group,
}
impl Key {
    pub const ALL: [Key; 9] = [
        Self::Resolution,
        Self::Quality,
        Self::Visual,
        Self::Audio,
        Self::Channel,
        Self::Encode,
        Self::Size,
        Self::Language,
        Self::Group,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Resolution => "Resolution",
            Self::Quality => "Quality",
            Self::Visual => "Visual tag",
            Self::Audio => "Audio",
            Self::Channel => "Audio channel",
            Self::Encode => "Encode",
            Self::Size => "Size",
            Self::Language => "Language",
            Self::Group => "Release group",
        }
    }
    pub fn modes(self) -> &'static [Mode] {
        match self {
            Self::Group => &[Mode::Require, Mode::Exclude],
            Self::Size => &[],
            _ => &[Mode::Prefer, Mode::Require, Mode::Exclude],
        }
    }
    pub(super) fn raw(self) -> &'static str {
        match self {
            Self::Resolution => "RESOLUTION",
            Self::Quality => "QUALITY",
            Self::Visual => "VISUAL_TAG",
            Self::Audio => "AUDIO_TAG",
            Self::Channel => "AUDIO_CHANNEL",
            Self::Encode => "ENCODE",
            Self::Size => "SIZE",
            Self::Language => "LANGUAGE",
            Self::Group => "RELEASE_GROUP",
        }
    }
    pub(super) fn field(self, mode: Mode) -> String {
        let name = match self {
            Self::Resolution => "Resolutions",
            Self::Quality => "Qualities",
            Self::Visual => "VisualTags",
            Self::Audio => "AudioTags",
            Self::Channel => "AudioChannels",
            Self::Encode => "Encodes",
            Self::Language => "Languages",
            Self::Group => "ReleaseGroups",
            Self::Size => "",
        };
        format!("{}{name}", mode.prefix())
    }
    /// Screen choices in the same order as the desktop default ranking.
    pub fn options(self) -> Options {
        match self {
            Self::Resolution => &[
                ("P2160", "2160p"),
                ("P1440", "1440p"),
                ("P1080", "1080p"),
                ("P720", "720p"),
                ("P576", "576p"),
                ("P480", "480p"),
                ("P360", "360p"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Quality => &[
                ("BLURAY_REMUX", "BluRay REMUX"),
                ("BLURAY", "BluRay"),
                ("WEB_DL", "WEB-DL"),
                ("WEBRIP", "WEBRip"),
                ("HDRIP", "HDRip"),
                ("HD_RIP", "HC HD-Rip"),
                ("DVDRIP", "DVDRip"),
                ("HDTV", "HDTV"),
                ("CAM", "CAM"),
                ("TS", "TS"),
                ("TC", "TC"),
                ("SCR", "SCR"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Visual => &[
                ("HDR_DV", "HDR+DV"),
                ("DV_ONLY", "DV Only"),
                ("HDR_ONLY", "HDR Only"),
                ("HDR10_PLUS", "HDR10+"),
                ("HDR10", "HDR10"),
                ("DV", "DV"),
                ("HDR", "HDR"),
                ("HLG", "HLG"),
                ("TEN_BIT", "10bit"),
                ("IMAX", "IMAX"),
                ("SDR", "SDR"),
                ("THREE_D", "3D"),
                ("AI", "AI"),
                ("H_OU", "H-OU"),
                ("H_SBS", "H-SBS"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Audio => &[
                ("ATMOS", "Atmos"),
                ("DD_PLUS", "DD+"),
                ("DD", "DD"),
                ("DTS_X", "DTS:X"),
                ("DTS_HD_MA", "DTS-HD MA"),
                ("DTS_HD", "DTS-HD"),
                ("DTS_ES", "DTS-ES"),
                ("DTS", "DTS"),
                ("TRUEHD", "TrueHD"),
                ("OPUS", "OPUS"),
                ("FLAC", "FLAC"),
                ("AAC", "AAC"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Channel => &[
                ("CH_7_1", "7.1"),
                ("CH_6_1", "6.1"),
                ("CH_5_1", "5.1"),
                ("CH_2_0", "2.0"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Encode => &[
                ("AV1", "AV1"),
                ("HEVC", "HEVC"),
                ("AVC", "AVC"),
                ("XVID", "XviD"),
                ("DIVX", "DivX"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Language => &[
                ("EN", "English"),
                ("HI", "Hindi"),
                ("IT", "Italian"),
                ("ES", "Spanish"),
                ("FR", "French"),
                ("DE", "German"),
                ("PT", "Portuguese"),
                ("PL", "Polish"),
                ("CS", "Czech"),
                ("LA", "Latino"),
                ("JA", "Japanese"),
                ("KO", "Korean"),
                ("ZH", "Chinese"),
                ("MULTI", "Multi"),
                ("UNKNOWN", "Unknown"),
            ],
            Self::Size | Self::Group => &[],
        }
    }
    pub(super) fn known(self, v: &str) -> bool {
        self == Self::Group || self.options().iter().any(|(key, _)| *key == v)
    }
    fn default_for(self, mode: Mode) -> Vec<String> {
        if mode == Mode::Prefer && self != Self::Language {
            self.options()
                .iter()
                .map(|(k, _)| (*k).to_owned())
                .collect()
        } else {
            vec![]
        }
    }
}

pub fn best_order() -> Vec<(Key, Direction)> {
    Key::ALL[..7]
        .iter()
        .map(|&key| (key, Direction::Desc))
        .collect()
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct State {
    pub order: Vec<(Key, Direction)>,
    pub max_per_resolution: u32,
    pub max_per_quality: u32,
    pub min_gb: u32,
    pub max_gb: u32,
    pub invalid: bool,
    pub has_unknown: bool,
    values: BTreeMap<(Key, Mode), Vec<String>>,
}
impl State {
    pub fn values(&self, key: Key, mode: Mode) -> &[String] {
        self.values.get(&(key, mode)).map_or(&[], Vec::as_slice)
    }
}
#[derive(Clone)]
pub enum Edit {
    Order(Vec<(Key, Direction)>),
    PerResolution(u32),
    PerQuality(u32),
    Size { min: u32, max: u32 },
    Values(Key, Mode, Vec<String>),
    ResetTemplates,
    Recover,
}

pub(super) fn criterion(v: &Value) -> Option<(Key, Direction)> {
    let key = v.get("key").map_or(Some("RESOLUTION"), Value::as_str)?;
    let dir = match v.get("direction").map_or(Some("DESC"), Value::as_str)? {
        "ASC" => Direction::Asc,
        "DESC" => Direction::Desc,
        _ => return None,
    };
    Some((Key::ALL.into_iter().find(|k| k.raw() == key)?, dir))
}
fn group(p: &Profile, v: &str) -> bool {
    !v.is_empty()
        && v.chars().count() <= 64
        && v.chars().any(char::is_alphanumeric)
        && v.chars()
            .all(|c| c.is_alphanumeric() || "._-+ []()".contains(c))
        && !template::sensitive(p, v)
}
fn checked_number(v: &Value) -> bool {
    v.as_i64().is_some()
}
fn sane_range(doc: &Value) -> bool {
    let max = limit(&doc["sizeMaxGb"]);
    max == 0 || max >= limit(&doc["sizeMinGb"])
}
/// Remove only malformed recognized fields during an explicit recovery.
/// A non-object document has no addressable fields. Its original bytes are
/// retained by Undo for the current session.
pub(super) fn load(p: &Profile) -> (Value, bool) {
    let raw = setting(p, PREFERENCES);
    if raw.is_empty() {
        return (settings::legacy_preferences(p), false);
    }
    let Some(mut doc) = (raw.len() <= MAX_BYTES)
        .then(|| serde_json::from_str::<Value>(raw).ok())
        .flatten()
        .filter(Value::is_object)
    else {
        return (settings::legacy_preferences(p), true);
    };
    if doc.as_object().is_some_and(|obj| obj.is_empty()) {
        return (settings::legacy_preferences(p), false);
    }
    let mut invalid = false;
    let map = doc.as_object_mut().expect("checked preferences");
    for key in LIMIT_FIELDS {
        if map.get(key).is_some_and(|v| !checked_number(v)) {
            map.remove(key);
            invalid = true
        }
    }
    invalid |= repair_list(map, "sortCriteria", |v| {
        v.is_object()
            && v.get("key").is_none_or(Value::is_string)
            && v.get("direction").is_none_or(Value::is_string)
    });
    for key in Key::ALL {
        for &mode in key.modes() {
            invalid |= repair_list(map, &key.field(mode), |v| {
                v.as_str().is_some_and(|s| {
                    !s.trim().is_empty() && (key != Key::Group || group(p, s.trim()))
                })
            });
        }
    }
    if !sane_range(&doc) {
        doc["sizeMinGb"] = json!(0);
        doc["sizeMaxGb"] = json!(0);
        invalid = true
    }
    (doc, invalid)
}
fn repair_list(
    map: &mut serde_json::Map<String, Value>,
    field: &str,
    valid: impl Fn(&Value) -> bool,
) -> bool {
    let Some(raw) = map.get_mut(field) else {
        return false;
    };
    let Some(rows) = raw.as_array_mut() else {
        map.remove(field);
        return true;
    };
    let before = rows.len();
    rows.retain(valid);
    rows.truncate(256);
    rows.len() != before
}

pub fn read(p: &Profile) -> State {
    if p.needs_pin() {
        return State::default();
    }
    let (doc, invalid) = load(p);
    state(&doc, invalid)
}
fn state(doc: &Value, invalid: bool) -> State {
    let mut state = State {
        invalid,
        max_per_resolution: limit(&doc["maxPerResolution"]) as u32,
        max_per_quality: limit(&doc["maxPerQuality"]) as u32,
        min_gb: limit(&doc["sizeMinGb"]) as u32,
        max_gb: limit(&doc["sizeMaxGb"]) as u32,
        ..Default::default()
    };
    let mut known_fields = LIMIT_FIELDS
        .into_iter()
        .chain(["sortCriteria"])
        .filter(|k| doc.get(*k).is_some())
        .count();
    for row in doc["sortCriteria"].as_array().into_iter().flatten() {
        state.has_unknown |= row.as_object().is_some_and(|obj| {
            obj.keys()
                .any(|k| !matches!(k.as_str(), "key" | "direction"))
        });
        if let Some((k, d)) = criterion(row) {
            if !state.order.iter().any(|(key, _)| k == *key) {
                state.order.push((k, d))
            }
        } else {
            state.has_unknown = true
        }
    }
    for key in Key::ALL {
        for &mode in key.modes() {
            let field = key.field(mode);
            known_fields += usize::from(doc.get(&field).is_some());
            let mut seen = BTreeSet::new();
            let mut values = vec![];
            for row in doc[field].as_array().into_iter().flatten() {
                let v = text(row).trim();
                if !key.known(v) {
                    state.has_unknown = true;
                    continue;
                }
                if seen.insert(v.to_lowercase()) {
                    values.push(v.to_owned())
                }
            }
            if values.is_empty() {
                values = key.default_for(mode)
            }
            state.values.insert((key, mode), values);
        }
    }
    state.has_unknown |= doc.as_object().is_some_and(|obj| obj.len() > known_fields);
    state
}

fn legacy_quality() -> Vec<(Key, Direction)> {
    [Key::Resolution, Key::Quality, Key::Size]
        .map(|k| (k, Direction::Desc))
        .to_vec()
}
fn visual_family(key: &str) -> &'static [&'static str] {
    if key == DV {
        &["DV", "DV_ONLY", "HDR_DV"]
    } else {
        &["HDR", "HDR10", "HDR10_PLUS", "HLG", "HDR_ONLY", "HDR_DV"]
    }
}
fn minimum(raw: &str) -> &'static [&'static str] {
    match raw {
        "P720" => &["P2160", "P1440", "P1080", "P720"],
        "P1080" => &["P2160", "P1440", "P1080"],
        "P2160" => &["P2160"],
        _ => &[],
    }
}
fn same_set(values: &[String], preset: &[&str]) -> bool {
    values.len() == preset.len() && values.iter().all(|item| preset.contains(&item.as_str()))
}
fn sort_mode(order: &[(Key, Direction)]) -> Option<&'static str> {
    if order.is_empty() {
        Some("DEFAULT")
    } else if order == best_order() || order == legacy_quality() {
        Some("QUALITY_DESC")
    } else if order == [(Key::Size, Direction::Asc)] {
        Some("SIZE_ASC")
    } else if order == [(Key::Size, Direction::Desc)] {
        Some("SIZE_DESC")
    } else {
        None
    }
}
impl State {
    /// None means the simple preset cannot express this selection.
    pub fn basic(&self, key: &str) -> Option<&'static str> {
        if self.invalid {
            return None;
        }
        match key {
            SORT => sort_mode(&self.order),
            MINIMUM => ["ANY", "P720", "P1080", "P2160"]
                .into_iter()
                .find(|v| same_set(self.values(Key::Resolution, Mode::Require), minimum(v))),
            CODEC => match self.values(Key::Encode, Mode::Require) {
                [] => Some("ANY"),
                [one] => match one.as_str() {
                    "AVC" => Some("H264"),
                    "HEVC" => Some("HEVC"),
                    "AV1" => Some("AV1"),
                    _ => None,
                },
                _ => None,
            },
            DV | HDR => {
                let family = visual_family(key);
                let other = visual_family(if key == DV { HDR } else { DV });
                let full = |set: &[String], group: &[&str]| {
                    group.iter().all(|v| set.iter().any(|s| s == v))
                };
                let membership = |mode| {
                    let set = self.values(Key::Visual, mode);
                    if full(set, family) {
                        Some(true)
                    } else if set.iter().any(|v| {
                        family.contains(&v.as_str()) && (v != "HDR_DV" || !full(set, other))
                    }) {
                        None
                    } else {
                        Some(false)
                    }
                };
                match (membership(Mode::Require)?, membership(Mode::Exclude)?) {
                    (true, false) => Some("ONLY"),
                    (false, true) => Some("EXCLUDE"),
                    (false, false) => Some("ANY"),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
type Changes = BTreeMap<&'static str, Option<String>>;
/// Runtime only. The previous document never enters diagnostics or exports.
#[derive(Clone)]
pub struct Undo {
    before: Changes,
    scope: Scope,
}
impl Undo {
    pub fn changed(&self) -> bool {
        !self.before.is_empty()
    }
    pub fn restore(&self, p: &mut Profile) -> Result<()> {
        if Scope::new(p, Provider::Torbox)? != self.scope {
            return Err(STALE.into());
        }
        install(p, self.before.clone());
        Ok(())
    }
}
fn install(p: &mut Profile, changes: Changes) {
    if changes.is_empty() {
        return;
    }
    for (key, value) in changes {
        if let Some(v) = value {
            p.settings.insert(key.into(), v);
        } else {
            p.settings.remove(key);
        }
    }
    p.fetched.clear()
}
fn commit(p: &mut Profile, mut changes: Changes) -> Result<Undo> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    changes.retain(|&key, value| p.settings.get(key) != value.as_ref());
    let before = changes
        .keys()
        .map(|&k| (k, p.settings.get(k).cloned()))
        .collect();
    install(p, changes);
    // The existing scope covers viewer identity, session and every debrid
    // key, including both providers. No credential is needed for editing.
    Ok(Undo {
        before,
        scope: Scope::new(p, Provider::Torbox)?,
    })
}
fn save(p: &mut Profile, doc: Value, mut changes: Changes) -> Result<Undo> {
    let raw = doc.to_string();
    if raw.len() > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    if !serde_json::from_str::<Value>(setting(p, PREFERENCES)).is_ok_and(|v| v == doc) {
        changes.insert(PREFERENCES, Some(raw));
    }
    commit(p, changes)
}
fn update_order(doc: &mut Value, order: &[(Key, Direction)]) -> Result<()> {
    let mut seen = BTreeSet::new();
    if order.iter().any(|(k, _)| !seen.insert(*k)) {
        return Err("Use each sorting criterion once.".into());
    }
    let mut known = BTreeMap::new();
    let mut unknown = Vec::new();
    for row in doc["sortCriteria"].as_array().into_iter().flatten() {
        if let Some((key, _)) = criterion(row) {
            known.entry(key).or_insert(row);
        } else {
            unknown.push(row.clone())
        }
    }
    let mut revised: Vec<_> = order
        .iter()
        .map(|&(key, direction)| {
            let mut row = known.get(&key).map_or_else(|| json!({}), |r| (*r).clone());
            row["key"] = json!(key.raw());
            row["direction"] = json!(direction.raw());
            row
        })
        .collect();
    revised.extend(unknown);
    if revised.len() > 256 {
        return Err(TOO_LARGE.into());
    }
    doc["sortCriteria"] = Value::Array(revised);
    Ok(())
}

fn update_values(
    p: &Profile,
    doc: &mut Value,
    key: Key,
    mode: Mode,
    values: Vec<String>,
) -> Result<()> {
    if !key.modes().contains(&mode) {
        return Err(INVALID_OPTION.into());
    }
    if values.len() > 256 {
        return Err(TOO_LARGE.into());
    }
    let field = key.field(mode);
    let mut normalized = vec![];
    let mut seen = BTreeSet::new();
    for raw in values {
        let v = raw.trim();
        if key == Key::Group {
            if !group(p, v) {
                return Err(
                    "Use a release group of up to 64 characters without a link or private data."
                        .into(),
                );
            }
        } else if !key.known(v) {
            return Err(INVALID_OPTION.into());
        }
        if seen.insert(v.to_lowercase()) {
            normalized.push(json!(v))
        }
    }
    // Newer enum values cannot be represented in this editor. Retain them.
    normalized.extend(
        doc[&field]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| !key.known(text(v)))
            .cloned(),
    );
    if normalized.len() > 256 {
        return Err(TOO_LARGE.into());
    }
    doc[field] = Value::Array(normalized);
    Ok(())
}

pub fn apply(p: &mut Profile, edit: Edit) -> Result<Undo> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    if matches!(edit, Edit::ResetTemplates) {
        return commit(p, Changes::from([(NAME, None), (DESCRIPTION, None)]));
    }
    let (mut doc, invalid) = load(p);
    if invalid && !matches!(edit, Edit::Recover) {
        return Err(MALFORMED.into());
    }
    let before = state(&doc, invalid);
    let mut changes = Changes::new();
    match edit {
        Edit::Order(order) => {
            update_order(&mut doc, &order)?;
            if let Some(value) = sort_mode(&order) {
                changes.insert(SORT, Some(value.into()));
            }
        }
        Edit::PerResolution(n) | Edit::PerQuality(n) => {
            if n > MAX_LIMIT {
                return Err(INVALID_LIMIT.into());
            }
            doc[if matches!(edit, Edit::PerResolution(_)) {
                "maxPerResolution"
            } else {
                "maxPerQuality"
            }] = json!(n)
        }
        Edit::Size { min, max } => {
            if min > MAX_GB || max > MAX_GB || max > 0 && max < min {
                return Err(INVALID_RANGE.into());
            }
            doc["sizeMinGb"] = json!(min);
            doc["sizeMaxGb"] = json!(max);
        }
        Edit::Values(key, mode, values) => update_values(p, &mut doc, key, mode, values)?,
        Edit::Recover => {
            if !invalid {
                return commit(p, changes);
            }
            if doc.as_object().is_some_and(|obj| obj.is_empty()) {
                doc = settings::legacy_preferences(p)
            }
        }
        Edit::ResetTemplates => unreachable!(),
    }
    // Preserve the exact original bytes (including omitted defaults and
    // opaque row metadata) when the editor leaves the selection unchanged.
    if !invalid && before == state(&doc, false) {
        return commit(p, Changes::new());
    }
    save(p, doc, changes)
}

pub(super) fn basic(p: &mut Profile, key: &str, value: &str) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    let (mut doc, invalid) = load(p);
    if invalid {
        return Err(MALFORMED.into());
    }
    let key = match key {
        MAX_RESULTS => {
            let n = value
                .parse::<u32>()
                .ok()
                .filter(|&n| n <= MAX_LIMIT)
                .ok_or(INVALID_LIMIT)?;
            doc["maxResults"] = json!(n);
            MAX_RESULTS
        }
        SORT => {
            let order = match value {
                "DEFAULT" => vec![],
                "QUALITY_DESC" => legacy_quality(),
                "SIZE_ASC" => vec![(Key::Size, Direction::Asc)],
                "SIZE_DESC" => vec![(Key::Size, Direction::Desc)],
                _ => return Err(INVALID_OPTION.into()),
            };
            update_order(&mut doc, &order)?;
            SORT
        }
        MINIMUM if matches!(value, "ANY" | "P720" | "P1080" | "P2160") => {
            update_values(
                p,
                &mut doc,
                Key::Resolution,
                Mode::Require,
                minimum(value).iter().map(|s| (*s).to_owned()).collect(),
            )?;
            MINIMUM
        }
        CODEC => {
            let list = match value {
                "ANY" => vec![],
                "H264" => vec!["AVC".into()],
                "HEVC" | "AV1" => vec![value.into()],
                _ => return Err(INVALID_OPTION.into()),
            };
            update_values(p, &mut doc, Key::Encode, Mode::Require, list)?;
            CODEC
        }
        DV | HDR if matches!(value, "ANY" | "EXCLUDE" | "ONLY") => {
            let family = visual_family(key);
            let other = visual_family(if key == DV { HDR } else { DV });
            for (field, on) in [
                ("requiredVisualTags", value == "ONLY"),
                ("excludedVisualTags", value == "EXCLUDE"),
            ] {
                let mut tags = doc[field].as_array().cloned().unwrap_or_default();
                let shared = other.iter().all(|name| tags.iter().any(|v| v == name));
                tags.retain(|v| !family.contains(&text(v)) || shared && text(v) == "HDR_DV");
                if on {
                    for &v in family {
                        if !tags.iter().any(|s| s == v) {
                            tags.push(json!(v))
                        }
                    }
                }
                if tags.len() > 256 {
                    return Err(TOO_LARGE.into());
                }
                doc[field] = Value::Array(tags)
            }
            if key == DV { DV } else { HDR }
        }
        _ => return Err(INVALID_OPTION.into()),
    };
    save(p, doc, Changes::from([(key, Some(value.into()))])).map(|_| ())
}
