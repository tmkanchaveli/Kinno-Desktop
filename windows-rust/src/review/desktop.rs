//! Deterministic egui inputs for the bundled desktop smoke test. This only
//! targets the review window. There is no system input or clipboard access.
use crate::Start;
use eframe::egui::{Context, Event, Key, Modifiers, PointerButton, RawInput, ViewportCommand};
use kinno_windows::{focus, net};
use std::{fs, path::PathBuf};

pub(super) struct Script {
    command: PathBuf,
    release: Option<Event>,
}

impl Script {
    pub(super) fn new(start: &Start) -> Option<Self> {
        let dir = start.review.as_ref()?;
        if !net::isolated()
            || !start.muted
            || start.fixture.as_ref()?.canonicalize().ok()? != dir.join("media")
            || start.data != dir.join("review-data")
            || start.file.is_some()
            || !dir
                .join("desktop-smoke")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        {
            return None;
        }
        Some(Self {
            command: dir.join("step"),
            release: None,
        })
    }

    pub(super) fn poll(&mut self, ctx: &Context, input: &mut RawInput) {
        if let Some(release) = self.release.take() {
            input.events.push(release);
            return;
        }
        if !self
            .command
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 32)
        {
            return;
        }
        let Ok(action) = fs::read_to_string(&self.command) else {
            return;
        };
        if action.len() > 32 || fs::remove_file(&self.command).is_err() {
            return;
        }
        // Only the fixed fixture's navigation, playback and exit actions.
        let key = match action.as_str() {
            "details" | "sources" | "source-0" | "menu" | "settings" => {
                let Some((_, rect)) = focus::widgets()
                    .into_iter()
                    .find(|(name, _)| name == &action)
                else {
                    return;
                };
                let pos = rect.center();
                if !ctx.content_rect().contains(pos) {
                    return;
                }
                let event = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                };
                input.events.push(Event::PointerMoved(pos));
                input.events.push(event(true));
                self.release = Some(event(false));
                return;
            }
            "pause" => Key::Space,
            "seek" => Key::L,
            "audio" => Key::A,
            "captions" => Key::S,
            "escape" => Key::Escape,
            "close" => {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            _ => return,
        };
        let event = |pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        input.events.push(event(true));
        if key == Key::Space {
            // A tap is one native input batch. A slow frame between press
            // and release would turn the fixture's pause into a speed hold.
            input.events.push(event(false));
        } else {
            self.release = Some(event(false));
        }
    }
}
