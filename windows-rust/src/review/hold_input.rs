//! Alternate Windows desktops can send WM_MOUSELEAVE on the first synthetic
//! move even with capture. Supply a deterministic egui input for the isolated
//! hold fixture. Never filter a real leave, key, focus or button event.
use crate::{Player, Start};
use eframe::egui::{Event, Modifiers, PointerButton, RawInput, Rect, pos2};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Pointer {
    media: PathBuf,
    request: PathBuf,
    hover: bool,
}

fn small_file(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 {
        return None;
    }
    fs::read_to_string(path)
        .ok()
        .filter(|s| s.len() <= 64 && s.is_ascii())
}

impl Pointer {
    pub(super) fn for_fixture(start: &Start) -> Option<Self> {
        let dir = start.review.as_ref()?;
        if !start.muted
            || start.file.is_some()
            || !start.links.is_empty()
            || start.data != dir.join("review-data")
        {
            return None;
        }
        let path = start.fixture.as_ref()?;
        if path.canonicalize().ok()? != dir.join("fixture")
            || small_file(&path.join("hold-pointer-enabled"))?.trim() != "review-only"
        {
            return None;
        }
        let media = path.join("Motion.mkv");
        if !media.symlink_metadata().ok()?.is_file() {
            return None;
        }
        Some(Self {
            media,
            hover: path.join("display-test").is_file(),
            request: dir.join("hold-pointer.txt"),
        })
    }

    // Reuse the fenced review fixture on inactive desktops. Allow movement
    // and leave only. Never swallow OS events or synthesize a click.
    pub(super) fn hover(&self, input: &mut RawInput, area: Rect) {
        if !self.hover { return; }
        let Some(command) = small_file(&self.request) else { return };
        if (command.starts_with("move ") || command.trim() == "gone") && fs::remove_file(&self.request).is_ok() {
            append(&command, area, &mut input.events);
        }
    }

    pub(super) fn poll(&self, input: &mut RawInput, area: Rect, player: &Player) {
        if !player.is_hold_fixture(&self.media) {
            return;
        }
        let Some(command) = small_file(&self.request) else {
            return;
        };
        if fs::remove_file(&self.request).is_ok() {
            append(&command, area, &mut input.events);
        }
    }
}

fn append(command: &str, area: Rect, events: &mut Vec<Event>) {
    let mut words = command.split_ascii_whitespace();
    let action = words.next();
    if action == Some("gone") && words.next().is_none() {
        events.push(Event::PointerGone);
        return;
    }
    let Some(kind @ ("down" | "move" | "up")) = action else {
        return;
    };
    let mut number = || words.next()?.parse::<u16>().ok();
    let (Some(x), Some(y)) = (number(), number()) else {
        return;
    };
    let pos = pos2(x as f32, y as f32);
    if words.next().is_some() || !area.contains(pos) {
        return;
    }
    events.push(Event::PointerMoved(pos));
    if kind != "move" {
        events.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: kind == "down",
            modifiers: Modifiers::NONE,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_input_is_bounded_and_never_removes_native_events() {
        let area = Rect::from_min_max(pos2(0., 0.), pos2(520., 660.));
        let mut events = vec![Event::PointerGone];
        for invalid in [
            "",
            "gone 1",
            "up -1 3",
            "key A B",
            "down 33 661",
            "down 8 2 up",
            "move NaN 9",
        ] {
            append(invalid, area, &mut events);
        }
        assert!(matches!(events.as_slice(), [Event::PointerGone]));
        for cmd in ["down 170 230", "move 179 230", "gone", "up 179 230"] {
            append(cmd, area, &mut events);
        }
        assert!(matches!(
            events.as_slice(),
            [
                Event::PointerGone,
                Event::PointerMoved(_),
                Event::PointerButton { pressed: true, .. },
                Event::PointerMoved(_),
                Event::PointerGone,
                Event::PointerMoved(_),
                Event::PointerButton { pressed: false, .. }
            ]
        ));
    }
}
