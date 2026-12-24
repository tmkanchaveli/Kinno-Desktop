use super::*;
use regex::RegexSet;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use super::filters::{Direction, Key, Mode};

pub(super) const DIMENSIONS: [Key; 8] = [
    Key::Resolution,
    Key::Quality,
    Key::Visual,
    Key::Audio,
    Key::Channel,
    Key::Encode,
    Key::Language,
    Key::Group,
];

// Detect single-valued properties in order of specificity. Preference
// ranking is separate and comes from the same tables as the editor.
const TAGS: &[(usize, &str, &str)] = &[
    (0, "P2160", "2160p?|4k|uhd"),
    (0, "P1440", "1440p?|qhd|2k"),
    (0, "P1080", "1080[pi]?|fhd"),
    (0, "P720", "720p?|hd"),
    (0, "P576", "576p?"),
    (0, "P480", "480p?|sd"),
    (0, "P360", "360p?"),
    (1, "BLURAY_REMUX", "remux"),
    (1, "BLURAY", "blu[ .-]?ray|bdrip|brrip"),
    (1, "WEB_DL", "web[ ._-]?dl"),
    (1, "WEBRIP", "web[ ._-]?rip"),
    (1, "HD_RIP", "hc[ .-]?hd[ .-]?rip|hd[ ._-]rip|hcrip"),
    (1, "HDRIP", "hdrip"),
    (1, "DVDRIP", "dvd[ .-]?rip"),
    (1, "HDTV", "hdtv"),
    (1, "CAM", "hdcam|cam|camrip"),
    (1, "TS", "hdts|telesync|ts"),
    (1, "TC", "hdtc|telecine|tc"),
    (1, "SCR", "scr|screener"),
    (2, "HDR10_PLUS", r"hdr10\+|hdr10plus"),
    (2, "HDR10", "hdr10|hdr10plus"),
    (2, "DV", "dv|dovi|dolby[ ._-]*vision"),
    (2, "HDR", "hdr|hdr10|hdr10plus|hlg"),
    (2, "HLG", "hlg"),
    (2, "TEN_BIT", "10[ .-]?bit"),
    (2, "IMAX", "imax"),
    (2, "SDR", "sdr"),
    (2, "THREE_D", "3d"),
    (2, "AI", "ai"),
    (2, "H_OU", "h[ ._-]?ou"),
    (2, "H_SBS", "h[ ._-]?sbs"),
    (3, "ATMOS", "atmos"),
    (
        3,
        "DD_PLUS",
        r"dd\+|ddp|e[ .-]?ac[ .-]?3|dolby digital plus",
    ),
    (3, "DD", "dd|ac[ .-]?3|dolby digital"),
    (3, "DTS_X", "dts[: .-]?x"),
    (3, "DTS_HD_MA", "dts[ .-]?hd[ .-]?ma"),
    (3, "DTS_HD", "dts[ .-]?hd"),
    (3, "DTS_ES", "dts[ .-]?es"),
    (3, "DTS", "dts"),
    (3, "TRUEHD", "true[ .-]?hd"),
    (3, "OPUS", "opus"),
    (3, "FLAC", "flac"),
    (3, "AAC", "aac"),
    (4, "CH_7_1", r"7\.1"),
    (4, "CH_6_1", r"6\.1"),
    (4, "CH_5_1", r"5\.1|6ch"),
    (4, "CH_2_0", r"2\.0|stereo"),
    (5, "AV1", "av1"),
    (5, "HEVC", "hevc|[xh][ .-]?265"),
    (5, "AVC", "avc|[xh][ .-]?264"),
    (5, "XVID", "xvid"),
    (5, "DIVX", "divx"),
    (6, "EN", "en|eng|english"),
    (6, "HI", "hi|hin|hindi"),
    (6, "IT", "it|ita|italian|italiano"),
    (6, "ES", "es|spa|esp|spanish|espanol|castellano"),
    (6, "FR", "fr|fre|french|truefrench"),
    (6, "DE", "de|ger|deu|german|deutsch"),
    (6, "PT", "pt|portuguese|portugues"),
    (6, "PL", "pl|pol|polish"),
    (6, "CS", "cs|cze|czech"),
    (6, "LA", "la|latino"),
    (6, "JA", "ja|jpn|japanese"),
    (6, "KO", "ko|kor|korean"),
    (6, "ZH", "zh|chinese"),
    (6, "MULTI", "multi|dual[ .-]?audio"),
    (6, "UNKNOWN", "unknown"),
];
static PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new(
        TAGS.iter()
            .map(|(_, _, p)| format!("(?i)(?:^|[^a-z0-9])(?:{p})(?:$|[^a-z0-9])")),
    )
    .expect("debrid release labels")
});

pub(super) struct Facts {
    pub(super) tags: [Vec<String>; 8],
    pub(super) size: u64,
    ranks: [usize; 8],
    group: String,
}

// The editor retains newer enum values on disk. Only apply rules a viewer
// can see and change, especially when a requirement has no known entries.
fn options<'a>(prefs: &'a Value, field: &str, key: Key) -> impl Iterator<Item = &'a str> {
    prefs[field]
        .as_array()
        .into_iter()
        .flatten()
        .take(256)
        .map(text)
        .filter(move |v| !v.is_empty() && key.known(v))
}

// Look for a title once per release field. The title may use different
// punctuation and separators than the release filename. Never compile a
// provider-supplied regular expression.
fn language_text(c: &Candidate) -> String {
    let words = |s: &str| {
        s.split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let title = words(text(&c.details.parsed["parsed_title"]));
    let marker = format!(" {title} ");
    c.details
        .names
        .iter()
        .map(String::as_str)
        .chain(c.details.release.lines())
        .map(|s| format!(" {} ", words(s)).replacen(&marker, " ", 1))
        .collect::<Vec<_>>()
        .join(" ")
}

fn language_tags(c: &Candidate) -> Vec<String> {
    static ALIASES: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new(
            TAGS.iter()
                .filter(|(i, _, _)| *i == 6)
                .map(|(_, _, pattern)| format!("(?i)^(?:{pattern})$")),
        )
        .expect("release language names")
    });
    let raw = &c.details.parsed["languages"];
    let mut tags = Vec::new();
    for lang in std::iter::once(raw).chain(raw.as_array().into_iter().flatten()) {
        if let Some(index) = ALIASES.matches(text(lang)).iter().next() {
            let key = TAGS
                .iter()
                .filter(|(i, _, _)| *i == 6)
                .nth(index)
                .expect("release language pattern")
                .1;
            if !tags.iter().any(|tag| tag == key) {
                tags.push(key.to_owned())
            }
        }
    }
    if tags.is_empty() {
        for index in PATTERNS.matches(&language_text(c)).iter() {
            let (i, tag, _) = TAGS[index];
            if i == 6 {
                tags.push(tag.to_owned())
            }
        }
    }
    tags
}

fn release_group(c: &Candidate) -> &str {
    let parsed = text(&c.details.parsed["group"]);
    if !parsed.is_empty() {
        return parsed;
    }
    // The final suffix of a release may be a dotted group name. Do not
    // mistake a hyphenated format (e.g. WEB-DL) for the release group.
    c.details
        .names
        .iter()
        .map(String::as_str)
        .chain(c.details.release.lines())
        .find_map(|name| {
            let (_, tail) = name.trim().rsplit_once('-')?;
            let suffix = match tail.rsplit_once('.') {
                Some((stem, ext))
                    if matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "mp4"
                            | "mkv"
                            | "m4v"
                            | "webm"
                            | "mov"
                            | "ts"
                            | "avi"
                            | "mpg"
                            | "mpeg"
                            | "wmv"
                            | "m2ts"
                    ) =>
                {
                    stem
                }
                _ => tail,
            };
            let head = suffix.split('.').next()?;
            (suffix.len() <= 64
                && head.starts_with(char::is_alphanumeric)
                && suffix
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.')
                && !matches!(
                    head.to_ascii_lowercase().as_str(),
                    "dl" | "rip" | "ray" | "hd" | "sbs" | "ou"
                ))
            .then_some(suffix)
        })
        .unwrap_or_default()
}

impl Facts {
    pub(super) fn parse(c: &Candidate, prefs: &Value) -> Option<Self> {
        let size = c.size;
        let min = limit(&prefs["sizeMinGb"]) as u64 * 1_000_000_000;
        let max = limit(&prefs["sizeMaxGb"]) as u64 * 1_000_000_000;
        if size > 0 && (size < min || max > 0 && size > max) {
            return None;
        }
        let parsed = &c.details.parsed;
        let mut words = format!("{} {}", c.details.names.join(" "), c.details.release);
        for key in [
            "quality",
            "resolution",
            "codec",
            "hdr",
            "audio",
            "channels",
            "bit_depth",
        ] {
            let field = &parsed[key];
            for value in std::iter::once(field).chain(field.as_array().into_iter().flatten()) {
                words.push(' ');
                words.push_str(text(value))
            }
        }
        // A channel count commonly follows its audio format without a
        // separator (DDP5.1, AAC2.0, DD+7.1).
        static AUDIO_CHANNEL: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\b(ddp|dd\+?|aac|ac3|eac3|truehd|dts)([2567]\.[01])\b")
                .expect("combined audio and channel labels")
        });
        let words = AUDIO_CHANNEL.replace_all(&words, "$1 $2");
        let mut tags: [Vec<String>; 8] = Default::default();
        for key in ["resolution", "quality"] {
            if let Some(index) = PATTERNS
                .matches(text(&parsed[key]))
                .iter()
                .find(|&index| TAGS[index].0 == 0)
            {
                tags[0].push(TAGS[index].1.into());
                break;
            }
        }
        for matching in PATTERNS.matches(&words).iter() {
            let (i, name, _) = TAGS[matching];
            if i == 6 || (matches!(i, 0 | 1 | 5) && !tags[i].is_empty()) {
                continue;
            }
            tags[i].push(name.into());
        }
        tags[6] = language_tags(c);
        let dv = tags[2].iter().any(|s| s == "DV");
        let hdr = tags[2].iter().any(|s| matches!(s.as_str(), "HDR" | "HLG"));
        if dv || hdr {
            tags[2].insert(
                0,
                match (dv, hdr) {
                    (true, true) => "HDR_DV",
                    (true, false) => "DV_ONLY",
                    _ => "HDR_ONLY",
                }
                .into(),
            )
        }
        let group = release_group(c);
        if !group.is_empty() {
            tags[7].push(group.into())
        }
        let mut ranks = [usize::MAX; 8];
        for (i, key) in DIMENSIONS.into_iter().enumerate() {
            if tags[i].is_empty() && !matches!(key, Key::Group | Key::Language) {
                tags[i].push("UNKNOWN".into())
            }
            let has = |v: &str| {
                tags[i].iter().any(|s| {
                    if key == Key::Group {
                        s.to_lowercase() == v.to_lowercase()
                    } else {
                        s.eq_ignore_ascii_case(v)
                    }
                })
            };
            let field = key.field(Mode::Require);
            let mut required = options(prefs, &field, key).peekable();
            if required.peek().is_some() && !required.any(has) {
                return None;
            }
            let excluded = key.field(Mode::Exclude);
            let reject = if key == Key::Language {
                !tags[i].is_empty()
                    && tags[i]
                        .iter()
                        .all(|s| options(prefs, &excluded, key).any(|v| s.eq_ignore_ascii_case(v)))
            } else {
                options(prefs, &excluded, key).any(has)
            };
            if reject {
                return None;
            }
            let field = key.field(Mode::Prefer);
            let mut preferred = options(prefs, &field, key).peekable();
            let rank = if preferred.peek().is_some() {
                preferred.position(has)
            } else if key != Key::Language {
                key.options().iter().position(|(k, _)| has(k))
            } else {
                None
            };
            ranks[i] = rank.unwrap_or(usize::MAX);
        }
        Some(Self {
            tags,
            size,
            ranks,
            group: group.to_lowercase(),
        })
    }
    fn compare(&self, other: &Self, criteria: &[(Key, Direction)]) -> Ordering {
        for &(key, direction) in criteria {
            let order = match key {
                Key::Size => other.size.cmp(&self.size),
                Key::Group => other.group.cmp(&self.group),
                _ => {
                    let index = DIMENSIONS
                        .iter()
                        .position(|&k| k == key)
                        .expect("known sort dimension");
                    self.ranks[index].cmp(&other.ranks[index])
                }
            };
            if !order.is_eq() {
                return if direction == Direction::Asc {
                    order.reverse()
                } else {
                    order
                };
            }
        }
        Ordering::Equal
    }
}

/// Apply this only to a single add-on group, before merging source lists.
/// Ordinary HTTP and local sources pass through unchanged.
pub fn prepare(p: &Profile, rows: &mut Vec<Source>) {
    if !rows.iter().any(|r| r.debrid.is_some()) {
        return;
    }
    let settings = Settings::from_profile(p);
    let Some(provider) = settings.provider.filter(|_| settings.enabled) else {
        rows.retain(|s| s.debrid.is_none());
        return;
    };
    let Ok(scope) = Scope::new(p, provider) else {
        rows.retain(|s| s.debrid.is_none());
        return;
    };
    let prefs = &settings.preferences;
    let mut ordinary = Vec::new();
    let mut managed = Vec::new();
    for mut row in rows.drain(..) {
        let Some(c) = row.debrid.as_ref() else {
            ordinary.push(row);
            continue;
        };
        if row.peer.is_some()
            || !scope.accepts(c)
            || c.cached == Some(false)
            || c.details.direct.is_some_and(|d| d != provider)
            || !row.uri.is_empty()
            || row.server.is_some()
        {
            continue;
        }
        row.headers.clear();
        if row.filename.is_empty() {
            row.filename = c.filename().to_owned()
        }
        if row.video_size == 0 {
            row.video_size = c.size
        }
        let Some(facts) = Facts::parse(c, prefs) else {
            continue;
        };
        managed.push((row, facts));
    }
    let criteria: Vec<_> = prefs["sortCriteria"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(filters::criterion)
        .collect();
    managed.sort_by(|(_, a), (_, b)| a.compare(b, &criteria));
    let per_res = limit(&prefs["maxPerResolution"]);
    let per_quality = limit(&prefs["maxPerQuality"]);
    let mut resolutions = BTreeMap::<String, usize>::new();
    let mut qualities = BTreeMap::<String, usize>::new();
    for (mut row, facts) in managed {
        if settings.max_results > 0 && rows.len() >= settings.max_results {
            break;
        }
        let res = resolutions.entry(facts.tags[0][0].clone()).or_default();
        let qual = qualities.entry(facts.tags[1][0].clone()).or_default();
        if per_res > 0 && *res >= per_res || per_quality > 0 && *qual >= per_quality {
            continue;
        }
        *res += 1;
        *qual += 1;
        if row.name.is_empty() {
            row.name = provider.label().into()
        }
        template::format(p, &mut row, provider, &facts);
        rows.push(row)
    }
    rows.extend(ordinary);
}

#[cfg(test)]
mod tests {
    use super::*;
    use filters::{Edit, apply, read};

    #[test]
    fn unknown_rules_survive_edits_without_hiding_picker_results() {
        let mut p = Profile::new(1, "Fixture");
        p.settings
            .insert(Provider::Torbox.key().into(), "synthetic".into());
        p.settings.insert(ENABLED.into(), "true".into());
        p.settings.insert(
            PREFERENCES.into(),
            json!({
                "requiredQualities":["FUTURE"],
                "excludedResolutions":["p1080"]
            })
            .to_string(),
        );
        let rows = ["WEB-DL", "BluRay"].map(|quality| Source {
            provider: "addon-fixture".into(),
            debrid: Candidate::parse(&json!({
                "infoHash":"11".repeat(20),
                "behaviorHints":{"filename":format!("Title.1080p.{quality}.mkv")}
            })),
            ..Default::default()
        });
        let picker = |p: &Profile| projection::project(p, rows.to_vec());
        let state = read(&p);
        assert!(state.has_unknown && state.values(Key::Quality, Mode::Require).is_empty());
        assert!(state.values(Key::Resolution, Mode::Exclude).is_empty());
        assert_eq!(picker(&p).len(), 2);
        let require = |values| Edit::Values(Key::Quality, Mode::Require, values);
        apply(&mut p, require(vec!["BLURAY".into()])).unwrap();
        let filtered = picker(&p);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].filename, "Title.1080p.BluRay.mkv");
        apply(&mut p, require(vec![])).unwrap();
        assert_eq!(picker(&p).len(), 2);
        let saved: Value = serde_json::from_str(&p.settings[PREFERENCES]).unwrap();
        assert_eq!(saved["requiredQualities"], json!(["FUTURE"]));
        assert_eq!(saved["excludedResolutions"], json!(["p1080"]));
    }
}
