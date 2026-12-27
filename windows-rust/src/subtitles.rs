//! Sidecar ownership and text timing. Retiming changes timestamp ranges in
//! the original text, leaving cue settings, positioning and style markup alone.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, ops::Range, sync::LazyLock};
mod alignment;
mod dialogue;
mod embedded;
mod mp4;
mod provider;
mod ranges;
pub use alignment::{Alignment, align};
pub use dialogue::align_dialogue;
pub use embedded::embedded;
mod labels;
pub use labels::lines;
pub use provider::matches_release;

/// Decode a user-selected sidecar without reading an unbounded file. The
/// original file remains untouched and is never used as an output target.
pub fn decode_file(path: &std::path::Path) -> crate::storage::Result<String> {
    use std::io::Read;
    let file =
        std::fs::File::open(path).map_err(|_| "The selected subtitle could not be opened.")?;
    let info = file.metadata().map_err(|_| provider::INCOMPLETE)?;
    if !info.is_file() || info.len() > provider::MAX_BYTES {
        return Err(provider::INCOMPLETE.into());
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(provider::MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| provider::INCOMPLETE)?;
    provider::decode(bytes, "")
}

/// Use the current source only, on a cancellable background task.
pub fn reference(
    agent: &ureq::Agent,
    source: &crate::model::Source,
    alive: &std::sync::atomic::AtomicBool,
    sub_id: i64,
) -> Option<Vec<Cue>> {
    if !(1..=512).contains(&sub_id) {
        return None;
    }
    let mut reader = ranges::Reader::open(agent, source, alive)?;
    let cues = embedded::extract(&mut reader, sub_id)?;
    reader.active().then_some(cues)
}
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Caption {
    pub lang: String,
    pub name: String,
    pub uri: String,
}
pub fn local(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    // A synced Windows caption path stays local even on a Mac. It must
    // never be offered to an add-on or interpreted as a remote endpoint.
    let drive = matches!(lower.as_bytes(), [b'a'..=b'z', b':', b'/' | b'\\', ..]);
    drive
        || lower.starts_with(r"\\")
        || lower.starts_with('/')
        || lower.starts_with("file://")
        || lower.starts_with("content://")
        || lower.starts_with("android.resource://")
        || std::path::Path::new(uri).is_absolute()
}
pub fn merge(sidecars: &[Caption], addons: &[Caption]) -> Vec<Caption> {
    let mut seen = BTreeSet::new();
    sidecars
        .iter()
        .chain(addons)
        .filter(|s| {
            !local(&s.uri) && crate::net::endpoint(&s.uri).is_ok() && seen.insert(s.uri.as_str())
        })
        .take(300)
        .cloned()
        .collect()
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
}
#[derive(Clone, Debug)]
pub struct Timeline {
    starts: Vec<(i64, i64)>,
    ends: Vec<(i64, i64)>,
    scale: f64,
    offset: f64,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            starts: vec![],
            ends: vec![],
            scale: 1.,
            offset: 0.,
        }
    }
}
fn valid(c: Cue) -> bool {
    c.start >= 0 && c.start < c.end && c.end < 36_000_000_000
}
impl Timeline {
    /// Anchor original cue starts to two playback positions, or use a single
    /// point for a constant shift. Do not snap unrelated nearby lines to an
    /// anchor. Unlike a full reference alignment this is a global correction.
    pub fn aligned(anchors: &[(Cue, Cue)]) -> Option<Self> {
        if !anchors.iter().all(|&(a, b)| valid(a) && valid(b)) {
            return None;
        }
        let (from, to, scale) = match *anchors {
            [(a, b)] => (a.start, b.start, 1.),
            [(a, b), (c, d)] if c.start != a.start => (
                a.start,
                b.start,
                (d.start - b.start) as f64 / (c.start - a.start) as f64,
            ),
            _ => return None,
        };
        Self::new(scale, to as f64 - from as f64 * scale, &[])
    }
    pub fn new(scale: f64, offset: f64, pairs: &[(Cue, Cue)]) -> Option<Self> {
        if !(0.5..=2.0).contains(&scale) || !offset.is_finite() || offset.abs() > 86_400_000. {
            return None;
        }
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        for (a, b) in pairs {
            if !valid(*a) || !valid(*b) {
                return None;
            }
            starts.push((a.start, b.start));
            ends.push((a.end, b.end))
        }
        starts.sort_unstable();
        ends.sort_unstable();
        Some(Self {
            starts,
            ends,
            scale,
            offset,
        })
    }
    fn map(&self, ms: i64, end: bool) -> i64 {
        let table = if end { &self.ends } else { &self.starts };
        let pos = table.partition_point(|v| v.0 < ms);
        let close = table
            .get(pos.saturating_sub(1)..(pos + 1).min(table.len()))
            .unwrap_or(&[])
            .iter()
            .min_by_key(|v| v.0.abs_diff(ms));
        if let Some(v) = close
            && v.0.abs_diff(ms) <= 500
        {
            return v.1.max(0);
        }
        (ms as f64 * self.scale + self.offset).round().max(0.) as i64
    }
}
#[derive(Clone, Debug)]
struct Stamp {
    range: Range<usize>,
    ms: i64,
    hours: usize,
    precision: usize,
    sep: char,
}
impl Stamp {
    fn parse(line: &str, start: usize, end: usize) -> Option<Self> {
        let raw = line.get(start..end)?;
        let clean = raw.trim();
        let start = start + raw.len() - raw.trim_start().len();
        let (clock, frac, sep) = if let Some(p) = clean.find([',', '.']) {
            (&clean[..p], &clean[p + 1..], clean.as_bytes()[p] as char)
        } else {
            (clean, "", '.')
        };
        let mut parts = clock.rsplit(':');
        let seconds = parts.next()?.parse::<i64>().ok()?;
        let minutes = parts.next()?.parse::<i64>().ok()?;
        let h = parts.next().unwrap_or("");
        let hours = if h.is_empty() {
            0
        } else {
            h.parse::<i64>().ok()?
        };
        if parts.next().is_some()
            || !(0..=59).contains(&seconds)
            || !(0..=59).contains(&minutes)
            || !(0..=9999).contains(&hours)
            || frac.len() > 9
            || !frac.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let mil = format!("{frac}000")[..3].parse::<i64>().ok()?;
        Some(Self {
            range: start..start + clean.len(),
            ms: ((hours * 60 + minutes) * 60 + seconds) * 1000 + mil,
            hours: h.len(),
            precision: frac.len(),
            sep,
        })
    }
    fn unit(&self) -> i64 {
        10_i64.pow(3 - self.precision.min(3) as u32)
    }
    fn rounded(&self, ms: i64) -> i64 {
        let unit = self.unit();
        ((ms + unit / 2) / unit) * unit
    }
    fn display(&self, ms: i64) -> String {
        let mut out = String::new();
        if self.hours > 0 || ms >= 3600000 {
            out.push_str(&format!(
                "{:0w$}:",
                ms / 3600000,
                w = if self.hours == 0 { 2 } else { self.hours }
            ))
        }
        out.push_str(&format!("{:02}:{:02}", ms / 60000 % 60, ms / 1000 % 60));
        if self.precision > 0 {
            out.push(self.sep);
            out.push_str(&format!("{:03}000000", ms % 1000)[..self.precision])
        }
        out
    }
}
static TIMING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*((?:\d+:)?\d{1,2}:\d{2}(?:[.,]\d+)?)\s*-->\s*((?:\d+:)?\d{1,2}:\d{2}(?:[.,]\d+)?)(?:\s|$)").unwrap()
});
struct Entry {
    line: usize,
    from: Stamp,
    to: Stamp,
    text_field: Option<usize>,
}
fn split_lines(body: &str) -> Option<Vec<&str>> {
    if body.len() > 8 * 1024 * 1024 || body.contains('\0') {
        return None;
    }
    let lines = body
        .trim_start_matches('\u{feff}')
        .split('\n')
        .take(250_001)
        .collect::<Vec<_>>();
    (lines.len() <= 250_000).then_some(lines)
}
fn entries(lines: &[&str]) -> Vec<Entry> {
    let vtt = lines
        .first()
        .is_some_and(|s| s.trim_start().starts_with("WEBVTT"));
    let ass = !vtt
        && lines
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case("[Events]"));
    let (mut events, mut begin, mut finish) = (false, 1, 2);
    let mut text_field = ass.then_some(9);
    let mut comment = false;
    let mut times = vec![];
    for (index, &line) in lines.iter().enumerate() {
        let item = line.trim_start();
        if vtt {
            if item.is_empty() {
                comment = false
            }
            if item.trim_end() == "NOTE" || item.starts_with("NOTE ") || item.starts_with("NOTE\t")
            {
                comment = true
            }
            if comment {
                continue;
            }
        }
        let (a, b) = if ass {
            if item.starts_with('[') {
                events = item.trim_end().eq_ignore_ascii_case("[Events]");
                continue;
            }
            if !events {
                continue;
            }
            let Some((key, rest)) = item.split_once(':') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("Format") {
                let props = rest
                    .split(',')
                    .take(64)
                    .map(|v| v.trim().to_lowercase())
                    .collect::<Vec<_>>();
                text_field = props.iter().position(|v| v == "text");
                if let Some(i) = props.iter().position(|v| v == "start") {
                    begin = i
                }
                if let Some(i) = props.iter().position(|v| v == "end") {
                    finish = i
                }
                continue;
            }
            if !key.trim().eq_ignore_ascii_case("Dialogue") || begin == finish {
                continue;
            }
            let mut pos = line.len() - rest.len();
            let mut a = None;
            let mut b = None;
            for (n, field) in rest.split(',').take(begin.max(finish) + 1).enumerate() {
                if n == begin {
                    a = Stamp::parse(line, pos, pos + field.len())
                }
                if n == finish {
                    b = Stamp::parse(line, pos, pos + field.len())
                }
                pos += field.len() + 1;
            }
            (a, b)
        } else {
            let Some(captures) = TIMING.captures(line) else {
                continue;
            };
            let stamp = |i| {
                let m = captures.get(i)?;
                Stamp::parse(line, m.start(), m.end())
            };
            (stamp(1), stamp(2))
        };
        if let (Some(from), Some(to)) = (a, b)
            && to.ms > from.ms
        {
            if times.len() >= 50_000 {
                return vec![];
            }
            times.push(Entry {
                line: index,
                from,
                to,
                text_field,
            })
        }
    }
    times
}
pub fn cues(text: &str) -> Vec<Cue> {
    let Some(lines) = split_lines(text) else {
        return vec![];
    };
    entries(&lines)
        .into_iter()
        .map(|e| Cue {
            start: e.from.ms,
            end: e.to.ms,
        })
        .collect()
}
pub fn retime(body: &str, timeline: &Timeline) -> Option<String> {
    if body.len() > 8 * 1024 * 1024
        || body.contains('\0')
        || body
            .chars()
            .take(512)
            .collect::<String>()
            .to_lowercase()
            .contains("<tt ")
    {
        return None;
    }
    let body = body
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines = split_lines(&body)?;
    let entries = entries(&lines);
    if entries.is_empty() {
        return None;
    }
    let mut result = lines.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    for (index, e) in entries.iter().enumerate() {
        let start = e.from.rounded(timeline.map(e.from.ms, false));
        // Retiming must not collapse whole-second or centisecond cues
        // after serialization, including when a shift clips them at zero.
        let unit = e.to.unit();
        let earliest = (start / unit + 1) * unit;
        let mut end = e.to.rounded(timeline.map(e.to.ms, true)).max(earliest);
        if let Some(next) = entries.get(index + 1)
            && e.to.ms <= next.from.ms
        {
            let limit = next.from.rounded(timeline.map(next.from.ms, false)) / unit * unit;
            if limit >= earliest {
                end = end.min(limit)
            }
        }
        let first = (&e.from, start);
        let last = (&e.to, end);
        let order = if e.from.range.start < e.to.range.start {
            [last, first]
        } else {
            [first, last]
        };
        for (stamp, ms) in order {
            result[e.line].replace_range(stamp.range.clone(), &stamp.display(ms))
        }
    }
    Some(result.join("\n"))
}
/// External text is fetched separately. Headers for a video source apply only
/// to sidecars on the same origin. Never pass an untrusted URL to sub-add.
pub fn read(
    agent: &ureq::Agent,
    s: &crate::model::Source,
    c: &Caption,
) -> crate::storage::Result<String> {
    let url = crate::net::endpoint(&c.uri)?;
    let mut request = agent.get(url.as_str()).config().max_redirects(0).build();
    if s.remote.contains(c)
        && crate::net::endpoint(&s.uri).is_ok_and(|u| u.origin() == url.origin())
    {
        for (k, v) in &s.headers {
            if ranges::allowed(k) {
                request = request.header(k.as_str(), v.as_str())
            }
        }
    }
    let mut result = request.call().map_err(crate::net::failure)?;
    crate::net::status(result.status().as_u16())?;
    if result.status() == 206 {
        return Err(provider::INCOMPLETE.into());
    }
    let content_type = result
        .headers()
        .get("content-type")
        .and_then(|s| s.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let raw = result
        .body_mut()
        .with_config()
        .limit(provider::MAX_BYTES)
        .read_to_vec()
        .map_err(|_| provider::INCOMPLETE)?;
    provider::decode(raw, &content_type)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shift(body: &str, ms: f64) -> String {
        retime(body, &Timeline::new(1., ms, &[]).unwrap()).unwrap()
    }
    #[test]
    fn local_uri_classification() {
        for item in [
            "file:///storage/Movie.en.srt",
            "content://downloads/captions.vtt",
            "android.resource://com.nuvio.app/raw/sample",
            "/storage/Movie.en.srt",
            r"C:\Cinema\test.ass",
            "D:/Cinema/test.srt",
            r"\\server\cinema\test.srt",
        ] {
            assert!(local(item))
        }
        for item in ["https://example.org/12345", "http://example.org/sub.srt"] {
            assert!(!local(item))
        }
    }
    #[test]
    fn keep_addons_after_stream_sidecars() {
        let make = |uri: &str| Caption {
            uri: uri.into(),
            lang: "en".into(),
            name: "English".into(),
        };
        let a = make("https://addon.example/en.srt");
        let s = make("https://stream.example/en.srt");
        let v = merge(
            &[s.clone(), make("file:///storage/Movie.en.srt")],
            &[a.clone(), s.clone()],
        );
        assert!(v == [s, a])
    }
    #[test]
    fn srt_text_unchanged() {
        assert_eq!(
            shift(
                "1\n00:00:01,000 --> 00:00:02,500\n<i>Hello</i>\n\n2\n00:00:04,000 --> 00:00:05,000\nWorld",
                1500.
            ),
            "1\n00:00:02,500 --> 00:00:04,000\n<i>Hello</i>\n\n2\n00:00:05,500 --> 00:00:06,500\nWorld"
        )
    }
    #[test]
    fn vtt_preserves_settings() {
        assert_eq!(
            shift(
                "WEBVTT\n\n59:59.000 --> 01:00:00.500 align:start line:10%\nLate line",
                2000.
            ),
            "WEBVTT\n\n01:00:01.000 --> 01:00:02.500 align:start line:10%\nLate line"
        )
    }
    #[test]
    fn ass_dialogue_only() {
        let text = "[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Default,{\\an8}Top, with comma\nComment: 0,0:00:03.00,0:00:04.00,Default,note";
        assert_eq!(
            shift(text, 250.),
            text.replace("0:00:01.00,0:00:02.50", "0:00:01.25,0:00:02.75")
        );
    }
    #[test]
    fn embedded_ass_fonts() {
        let text = format!(
            "[Script Info]\n[Fonts]\nfontname: example.ttf\n{}\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Default,Line",
            "fontrow_m2k79\n".repeat(3000)
        );
        assert_eq!(
            shift(&text, 250.),
            text.replace("0:00:01.00,0:00:02.50", "0:00:01.25,0:00:02.75")
        );
        assert_eq!(cues(&text).len(), 1)
    }
    #[test]
    fn distant_boundaries_use_whole_film_scale() {
        let point = Cue {
            start: 1000,
            end: 2000,
        };
        let map = Timeline::new(1.001, -400., &[(point, point)]).unwrap();
        assert_eq!(
            retime("00:10:00,000 --> 00:10:01,000", &map).unwrap(),
            "00:10:00,200 --> 00:10:01,201"
        )
    }
    #[test]
    fn clip_only_new_overlap() {
        let pairs = [
            (
                Cue {
                    start: 1000,
                    end: 2000,
                },
                Cue {
                    start: 1000,
                    end: 2600,
                },
            ),
            (
                Cue {
                    start: 2000,
                    end: 3000,
                },
                Cue {
                    start: 2400,
                    end: 3400,
                },
            ),
        ];
        let map = Timeline::new(1., 0., &pairs).unwrap();
        let result = retime(
            "00:00:01,000 --> 00:00:02,000\nOne\n\n00:00:02,000 --> 00:00:03,000\nTwo",
            &map,
        )
        .unwrap();
        assert_eq!(
            cues(&result),
            [
                Cue {
                    start: 1000,
                    end: 2400
                },
                Cue {
                    start: 2400,
                    end: 3400
                }
            ]
        )
    }
    #[test]
    fn unsupported_returns_none() {
        let t = Timeline::new(1., 1000., &[]).unwrap();
        for raw in [
            "<tt xmlns='http://www.w3.org/ns/ttml'><p begin='1s'>x</p></tt>",
            "no timing here",
        ] {
            assert!(retime(raw, &t).is_none())
        }
    }
    #[test]
    fn aligned_two_points_never_snap_a_nearby_caption() {
        let mark = |start| Cue {
            start,
            end: start + 1200,
        };
        let map =
            Timeline::aligned(&[(mark(1000), mark(2000)), (mark(101000), mark(103000))]).unwrap();
        assert_eq!(map.map(1200, false), 2202);
        assert_eq!(map.map(101000, false), 103000);
        assert!(Timeline::aligned(&[(mark(1000), mark(2000)), (mark(1000), mark(2100))]).is_none());
        assert!(Timeline::aligned(&[(mark(1000), mark(2000)), (mark(3000), mark(1100))]).is_none());
        assert_eq!(
            cues(&shift("00:01 --> 00:02\nLine", -2500.)),
            [Cue {
                start: 0,
                end: 1000
            }]
        );
        assert_eq!(
            cues(&shift("00:01.00 --> 00:02.00\nLine", -2500.)),
            [Cue { start: 0, end: 10 }]
        );
    }
}
