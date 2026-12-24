//! Transient player rate changes. Route primary presses on the video surface
//! and unmodified Space here only after ordinary controls have had first use.
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

pub const DELAY: Duration = Duration::from_millis(220);
pub const CHOICES: [f64; 6] = [1.25, 1.5, 1.75, 2., 2.5, 3.];
const SLOP: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub speed: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            speed: 2.,
        }
    }
}

impl Settings {
    /// Values from the active viewer's player settings. Only missing keys
    /// inherit defaults. Leave invalid stored values untouched for recovery.
    pub fn parse(enabled: Option<&str>, speed: Option<&str>) -> Option<Self> {
        let enabled = enabled.unwrap_or("true").parse().ok()?;
        let speed = speed.unwrap_or("2").parse().ok()?;
        let config = Self { enabled, speed };
        config.valid().then_some(config)
    }

    fn valid(self) -> bool {
        (1.0..=4.0).contains(&self.speed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub speed: f64,
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Space,
    /// Logical coordinates in the same space from press through release.
    Pointer(f32, f32),
}

impl Input {
    fn pointer(self) -> bool {
        matches!(self, Self::Pointer(..))
    }

    fn valid(self) -> bool {
        match self {
            Self::Pointer(x, y) => x.is_finite() && y.is_finite(),
            Self::Space => true,
        }
    }

    fn within(self, start: Self) -> bool {
        match (self, start) {
            (Self::Space, Self::Space) => true,
            (Self::Pointer(x, y), Self::Pointer(a, b)) => {
                (x - a).abs() <= SLOP && (y - b).abs() <= SLOP
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[must_use]
pub enum Action {
    /// No gesture owns this event. Continue ordinary input handling.
    Pass,
    /// No transport change. Suppress any associated click or toggle.
    Consume,
    /// Space toggles once. A pointer may use its normal click/double-click path.
    Tap,
    /// Apply temporarily, without persisting a speed or publishing to a party.
    Start(State),
    /// Apply to the original session only, suppressing the click.
    Restore(State),
}

#[derive(Debug)]
struct Gesture {
    input: Input,
    pressed: Instant,
    before: State,
    target: f64,
    active: bool,
}

impl Gesture {
    fn start(&mut self) -> Action {
        if self.active {
            return Action::Consume;
        }
        self.active = true;
        Action::Start(State {
            speed: self.target,
            paused: false,
        })
    }
}

#[derive(Default, Debug)]
pub struct Hold {
    gesture: Option<Gesture>,
    // Lost releases may arrive after a blur or a session change. A new,
    // nonrepeat press clears only its own suppression.
    suppress_space: bool,
    suppress_pointer: bool,
}

impl Hold {
    pub fn active(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.active)
    }

    pub fn pending(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| !g.active)
    }

    pub fn held_by_pointer(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.input.pointer())
    }

    pub fn held_by_space(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| !g.input.pointer())
    }

    /// Schedule one wake at the threshold. No polling is needed while active.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let g = self.gesture.as_ref()?;
        (!g.active).then(|| DELAY.saturating_sub(now.saturating_duration_since(g.pressed)))
    }

    fn suppression(&mut self, input: Input) -> &mut bool {
        if input.pointer() {
            &mut self.suppress_pointer
        } else {
            &mut self.suppress_space
        }
    }

    /// The first eligible input owns the gesture through release. A second
    /// held input cannot restart it or cause a delayed pause when released.
    pub fn press(
        &mut self,
        now: Instant,
        input: Input,
        repeat: bool,
        current: State,
        settings: Settings,
        party: bool,
    ) -> Action {
        if let Some(g) = &mut self.gesture {
            if g.input.pointer() != input.pointer() {
                *self.suppression(input) = true;
            } else if repeat && input == Input::Space {
                if party
                    || !settings.enabled
                    || settings.speed != g.target
                    || (!g.active && current != g.before)
                {
                    return self.cancel();
                }
                // The desktop shortcut also recognizes the OS repeat event.
                return g.start();
            }
            return Action::Consume;
        }
        let suppressed = self.suppression(input);
        if repeat && *suppressed {
            return Action::Consume;
        }
        *suppressed = false;
        if party
            || !settings.enabled
            || !settings.valid()
            || !(0.25..=4.).contains(&current.speed)
            || (!current.paused && current.speed == settings.speed)
            || !input.valid()
        {
            return Action::Pass;
        }
        if repeat {
            return Action::Consume;
        }
        self.gesture = Some(Gesture {
            input,
            pressed: now,
            before: current,
            target: settings.speed,
            active: false,
        });
        Action::Consume
    }

    pub fn tick(&mut self, now: Instant) -> Action {
        let Some(g) = &mut self.gesture else {
            return Action::Pass;
        };
        if now.saturating_duration_since(g.pressed) >= DELAY {
            g.start()
        } else {
            Action::Consume
        }
    }

    /// Movement is relative to the original press. Crossing either axis
    /// cancels both pending and active gestures, even if the pointer returns.
    pub fn moved(&mut self, x: f32, y: f32) -> Action {
        let Some(g) = self.gesture.as_ref().filter(|g| g.input.pointer()) else {
            return Action::Pass;
        };
        if Input::Pointer(x, y).within(g.input) {
            Action::Consume
        } else {
            self.cancel()
        }
    }

    pub fn release(&mut self, now: Instant, input: Input) -> Action {
        if std::mem::take(self.suppression(input)) {
            return Action::Consume;
        }
        let Some(g) = self
            .gesture
            .take_if(|g| g.input.pointer() == input.pointer())
        else {
            return Action::Pass;
        };
        if g.active {
            Action::Restore(g.before)
        } else if input.within(g.input)
            && now
                .checked_duration_since(g.pressed)
                .is_some_and(|d| d < DELAY)
        {
            Action::Tap
        } else {
            // A late wake must never start a boost after the release.
            Action::Consume
        }
    }

    /// Call on blur, capture loss, policy change or before replacing a
    /// session. Apply any restoration before discarding the old transport.
    pub fn cancel(&mut self) -> Action {
        let Some(g) = self.gesture.take() else {
            return Action::Pass;
        };
        *self.suppression(g.input) = true;
        if g.active {
            Action::Restore(g.before)
        } else {
            Action::Consume
        }
    }
}
