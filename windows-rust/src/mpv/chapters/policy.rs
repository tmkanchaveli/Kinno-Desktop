use super::{BTreeSet, Interval, Kind, Properties};
use std::collections::VecDeque;

/// PlayerNextEpisodeRules. The caller supplies the user's ordinary trigger
/// position, for either percentage watched or time remaining. A real scene
/// defers the card until its end. A possible short scene suppresses it.
pub fn next_prompt(
    intervals: &[Interval],
    position_ms: u64,
    duration_ms: u64,
    threshold_ms: u64,
) -> bool {
    if duration_ms < 121_000 {
        return false;
    }
    let threshold = threshold_ms.min(duration_ms);
    let mut outros = intervals
        .iter()
        .filter(|i| i.kind == Kind::Outro && i.valid() && i.start_ms < duration_ms);
    let Some(last) = outros.clone().max_by_key(|i| i.end_ms) else {
        return position_ms >= threshold;
    };
    let scene = intervals
        .iter()
        .filter(|i| {
            i.kind == Kind::PostCredits
                && i.valid()
                && i.start_ms >= last.end_ms
                && i.start_ms < duration_ms
        })
        .min_by_key(|i| i.start_ms);
    if let Some(scene) = scene {
        return position_ms >= threshold.max(scene.end_ms.min(duration_ms));
    }
    let gap = duration_ms.saturating_sub(last.end_ms);
    let lead = duration_ms - threshold;
    if gap > 5000 {
        return gap >= lead && position_ms >= threshold;
    }
    if gap > lead {
        return position_ms >= threshold;
    }
    outros.any(|i| position_ms >= i.start_ms)
}

fn flag(settings: &Properties, key: &str, default: bool) -> bool {
    settings
        .get(key)
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub show_chapters: bool,
    pub show_title: bool,
    pub auto: BTreeSet<Kind>,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: true,
            show_chapters: true,
            show_title: true,
            auto: BTreeSet::new(),
        }
    }
}
impl From<&Properties> for Policy {
    fn from(settings: &Properties) -> Self {
        let mut auto = BTreeSet::new();
        if let Some(types) = settings.get("auto_skip_segment_types") {
            if let Ok(names) = serde_json::from_str::<Vec<String>>(types) {
                for kind in [Kind::Intro, Kind::Recap, Kind::Outro, Kind::MovieCredits] {
                    if names.iter().any(|v| v == kind.key()) {
                        auto.insert(kind);
                    }
                }
            }
        } else if flag(settings, "auto_skip_movie_credits", false) {
            auto.insert(Kind::MovieCredits);
        }
        Self {
            enabled: flag(settings, "skip_intro_enabled", true),
            show_chapters: flag(settings, "android_exo_chapters_enabled", true),
            show_title: flag(settings, "chapter_title_enabled", true),
            auto,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: Kind,
    pub start_ms: u64,
    pub end_ms: u64,
    pub target_ms: u64,
    pub post_credits: bool,
    pub automatic: bool,
}

fn action(i: Interval, all: &[Interval], duration: u64) -> Option<Action> {
    if !i.valid()
        || i.kind == Kind::PostCredits
        || (1..121_000).contains(&duration)
        || (i.end_ms == u64::MAX && duration == 0)
    {
        return None;
    }
    let scene = if i.kind.closing() {
        all.iter()
            .filter(|s| {
                s.kind == Kind::PostCredits
                    && s.valid()
                    && s.start_ms >= i.end_ms
                    && (duration == 0 || s.start_ms < duration)
            })
            .map(|s| s.start_ms)
            .min()
    } else {
        None
    };
    let end_ms = if duration > 0 {
        i.end_ms.min(duration)
    } else {
        i.end_ms
    };
    // A chapter boundary is exact. A later post-credit marker must not
    // cause a song skip to jump across intervening story chapters.
    let mut target_ms = if i.provider == "chapters" {
        end_ms
    } else {
        scene.unwrap_or(end_ms)
    };
    if duration > 0 {
        target_ms = target_ms.min(duration - 1)
    }
    (target_ms > i.start_ms).then_some(Action {
        kind: i.kind,
        start_ms: i.start_ms,
        end_ms,
        target_ms,
        post_credits: scene.is_some() || i.kind.closing() && duration.saturating_sub(end_ms) > 5000,
        automatic: false,
    })
}

/// One instance per playing title. A manual seek consumes both touched
/// intervals, including any delivered later by a background service. The
/// prompt is still available on a rewind. A failed auto seek is retryable.
#[derive(Default, Debug)]
pub struct SkipState {
    initial: u64,
    manual: VecDeque<(u64, u64)>,
    consumed: BTreeSet<(Kind, u64, u64)>,
    active: Option<Kind>,
    dismissed: bool,
}
impl SkipState {
    pub fn new(initial_ms: u64) -> Self {
        Self {
            initial: initial_ms,
            ..Self::default()
        }
    }
    pub fn user_seek(&mut self, from_ms: u64, to_ms: u64) {
        if self.manual.len() == 32 {
            self.manual.pop_front();
        }
        self.manual.push_back((from_ms, to_ms));
        self.active = None;
        self.dismissed = false;
    }
    pub fn dismiss(&mut self) {
        self.dismissed = true
    }
    pub fn accepted(&mut self, action: Action) {
        self.consumed
            .insert((action.kind, action.start_ms, action.end_ms));
        self.active = Some(action.kind);
        self.dismissed = true;
    }
    /// Only set allow_auto for the current, unlocked, seekable session after
    /// initial positioning, while playing without buffering or scrubbing.
    pub fn update(
        &mut self,
        intervals: &[Interval],
        position_ms: u64,
        duration_ms: u64,
        policy: &Policy,
        allow_auto: bool,
    ) -> Option<Action> {
        if !policy.enabled
            || (1..121_000).contains(&duration_ms)
            || duration_ms > 0 && position_ms >= duration_ms
        {
            self.active = None;
            self.dismissed = false;
            return None;
        }
        for &i in intervals {
            if i.valid()
                && i.kind != Kind::PostCredits
                && (i.end_ms <= self.initial
                    || self
                        .manual
                        .iter()
                        .any(|&(a, b)| i.contains(a) || i.contains(b)))
            {
                self.consumed.insert((i.kind, i.start_ms, i.end_ms));
            }
        }
        let current = intervals
            .iter()
            .filter(|i| i.contains(position_ms))
            .find_map(|&i| action(i, intervals, duration_ms));
        let Some(mut a) = current.or_else(|| {
            // During a chapter/API swap keep the previous manual prompt
            // across a small timing gap. Do not auto-seek before its start.
            let kind = self.active?;
            intervals
                .iter()
                .filter(|i| {
                    i.kind == kind && i.start_ms > position_ms && i.start_ms - position_ms <= 2000
                })
                .find_map(|&i| action(i, intervals, duration_ms))
        }) else {
            self.active = None;
            self.dismissed = false;
            return None;
        };
        if self.active != Some(a.kind) {
            self.dismissed = false;
        }
        self.active = Some(a.kind);
        if self.dismissed || a.target_ms <= position_ms {
            return None;
        }
        a.automatic = allow_auto
            && position_ms >= a.start_ms
            && policy.auto.contains(&a.kind)
            && !self
                .consumed
                .iter()
                .any(|&(kind, start, end)| kind == a.kind && start < a.end_ms && end > a.start_ms);
        Some(a)
    }
}
