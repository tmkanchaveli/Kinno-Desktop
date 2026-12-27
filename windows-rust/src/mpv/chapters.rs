//! Source-local chapter metadata, skip decisions and opt-in service contracts.
//! All times exposed here are media milliseconds. Nothing performs a seek by
//! itself. A successful request must be acknowledged by the player.
use crate::storage::Properties;
use regex::Regex;
use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

mod policy;
pub use policy::{Action, Policy, SkipState, next_prompt};
mod lookup;
pub mod services;
#[cfg(test)]
mod tests;
pub use lookup::Lookup;
pub use services::Services;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    pub start_ms: u64,
    pub title: Option<String>,
}

pub fn index_at(chapters: &[Chapter], position_ms: u64) -> Option<usize> {
    chapters
        .partition_point(|c| c.start_ms <= position_ms)
        .checked_sub(1)
}
pub fn next(chapters: &[Chapter], position_ms: u64) -> Option<u64> {
    chapters
        .get(chapters.partition_point(|c| c.start_ms <= position_ms))
        .map(|c| c.start_ms)
}
pub fn previous(chapters: &[Chapter], position_ms: u64) -> Option<u64> {
    let i = index_at(chapters, position_ms)?;
    let current = chapters[i].start_ms;
    Some(if i > 0 && position_ms - current <= 3000 {
        chapters[i - 1].start_ms
    } else {
        current
    })
}

// Allow delayed chapter metadata during startup. Once present it is immutable
// for this session, including across rebuffering, track changes and seeks.
#[derive(Default)]
pub(super) struct Reader {
    attempts: u8,
    checked: Option<Instant>,
}
impl Reader {
    pub(super) fn poll(
        &mut self,
        mut get: impl FnMut(&str) -> Option<String>,
    ) -> Option<Arc<[Chapter]>> {
        if self.attempts >= 9
            || self
                .checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return None;
        }
        self.attempts += 1;
        self.checked = Some(Instant::now());
        let count = get("chapter-list/count")?.trim().parse::<usize>().ok()?;
        if count < 2 {
            return None;
        }
        self.attempts = 9;
        // Never infer an ending from a truncated chapter list.
        if count > 512 {
            return None;
        }
        let mut chapters = Vec::with_capacity(count);
        for i in 0..count {
            let Some(ms) = get(&format!("chapter-list/{i}/time"))
                .and_then(|s| s.trim().parse::<f64>().ok())
                .and_then(milliseconds)
            else {
                continue;
            };
            let title = get(&format!("chapter-list/{i}/title")).and_then(|s| {
                let raw = s.trim();
                if raw.is_empty() || raw.chars().any(char::is_control) {
                    return None;
                }
                let mut short = raw.chars().take(256).collect::<String>();
                if short.len() < raw.len() {
                    short.push('…')
                }
                Some(short)
            });
            chapters.push(Chapter {
                start_ms: ms,
                title,
            });
        }
        chapters.sort_by_key(|c| c.start_ms);
        chapters.dedup_by_key(|c| c.start_ms);
        (chapters.len() >= 2).then(|| chapters.into())
    }
}

fn milliseconds(seconds: f64) -> Option<u64> {
    let ms = seconds * 1000.;
    (ms.is_finite() && ms >= 0. && ms < i64::MAX as f64).then(|| ms.round() as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Intro,
    Recap,
    Outro,
    MovieCredits,
    PostCredits,
}
impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Intro => "intro",
            Self::Recap => "recap",
            Self::Outro => "outro",
            Self::MovieCredits => "movie-credits",
            Self::PostCredits => "post-credits",
        }
    }
    fn closing(self) -> bool {
        matches!(self, Self::Outro | Self::MovieCredits)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub start_ms: u64,
    pub end_ms: u64,
    pub kind: Kind,
    pub provider: &'static str,
}
impl Interval {
    fn valid(self) -> bool {
        self.start_ms < self.end_ms
            && (self.end_ms < i64::MAX as u64
                || self.end_ms == u64::MAX
                    && self.kind == Kind::Outro
                    && self.provider == "animeskip")
    }
    fn contains(self, position: u64) -> bool {
        (self.start_ms..self.end_ms).contains(&position)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Label {
    Ordinary,
    GenericIntro,
    Credits,
}
fn classify(title: &str) -> Option<(Kind, Label)> {
    // Anchor all labels except the post-credits qualifier. A chapter named
    // "The Opening" or "An Alternate Ending" usually contains the story.
    static LABELS: LazyLock<[(Regex, Kind, Label); 5]> = LazyLock::new(|| {
        // A song needs a separator. Ordinary titles such as "Opening Night"
        // should never activate an automatic skip.
        let song = |base| {
            Regex::new(&format!(
                r#"(?i)^{base}(\s*(credits|theme))?\s*\d*(\s*[-:|("–—]\s*\S.*)?$"#
            ))
            .unwrap()
        };
        [
            (
                Regex::new(r"(?i)\b(post|mid|after)[\s-]*credits?\b").unwrap(),
                Kind::PostCredits,
                Label::Ordinary,
            ),
            (song("op(ening)?"), Kind::Intro, Label::Ordinary),
            (song("(ed|ending)"), Kind::Outro, Label::Ordinary),
            (
                Regex::new(r"(?i)^(end|closing)?\s*credits$").unwrap(),
                Kind::Outro,
                Label::Credits,
            ),
            (
                Regex::new(r"(?i)^(recap|previously(\s+on.*)?)$").unwrap(),
                Kind::Recap,
                Label::Ordinary,
            ),
        ]
    });
    let title = title.trim();
    if title.eq_ignore_ascii_case("intro") {
        return Some((Kind::Intro, Label::GenericIntro));
    }
    LABELS
        .iter()
        .find(|(pattern, ..)| pattern.is_match(title))
        .map(|(_, kind, label)| (*kind, *label))
}

fn derived(chapters: &[Chapter], duration: u64) -> Vec<Interval> {
    if chapters.len() < 2
        || duration == 0
        || !chapters.windows(2).all(|w| w[0].start_ms < w[1].start_ms)
    {
        return vec![];
    }
    let tags = chapters
        .iter()
        .map(|c| classify(c.title.as_deref().unwrap_or("")))
        .collect::<Vec<_>>();
    let opening = tags.contains(&Some((Kind::Intro, Label::Ordinary)));
    tags.into_iter()
        .enumerate()
        .filter_map(|(i, tag)| {
            let (kind, label) = tag?;
            if label == Label::GenericIntro && opening {
                return None;
            }
            let start_ms = chapters[i].start_ms;
            let end_ms = chapters
                .get(i + 1)
                .map_or(duration, |c| c.start_ms)
                .min(duration);
            let span = end_ms.checked_sub(start_ms)?;
            let limit = if label == Label::Credits {
                900_000
            } else {
                240_000
            };
            // Even a brief scene is a stop marker, never a skip candidate.
            if span == 0 || kind != Kind::PostCredits && !(5000..=limit).contains(&span) {
                return None;
            }
            Some(Interval {
                start_ms,
                end_ms,
                kind,
                provider: "chapters",
            })
        })
        .collect()
}

/// Chapters win by category in episodes. IntroDB has the authoritative
/// movie credit boundaries when present. Keep explicit scene markers.
pub fn intervals(
    chapters: &[Chapter],
    duration_ms: u64,
    api: &[Interval],
    movie: bool,
) -> Vec<Interval> {
    let mut local = derived(chapters, duration_ms);
    let valid = |i: &&Interval| i.valid() && (duration_ms == 0 || i.start_ms < duration_ms);
    let api = api.iter().filter(valid).copied().collect::<Vec<_>>();
    if !api.is_empty() {
        if movie || local.is_empty() {
            local.retain(|i| i.kind == Kind::PostCredits);
            local.extend(api);
        } else {
            let mut seen = BTreeSet::new();
            local.extend(api);
            local.retain(|i| {
                matches!(i.kind, Kind::PostCredits | Kind::MovieCredits) || seen.insert(i.kind)
            });
        }
    }
    // Never jump over a scene, even if two sources disagree on its boundary.
    let scenes: Vec<_> = local
        .iter()
        .filter(|i| i.kind == Kind::PostCredits)
        .copied()
        .collect();
    for interval in local.iter_mut().filter(|i| i.kind.closing()) {
        for scene in &scenes {
            if scene.start_ms < interval.end_ms && scene.end_ms > interval.start_ms {
                interval.end_ms = scene.start_ms;
            }
        }
    }
    local.retain(|i| i.valid());
    local
}
