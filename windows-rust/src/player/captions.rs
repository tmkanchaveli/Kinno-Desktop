//! Text tracks are the primary task. Keep the adjustment controls outside
//! the list so neither long catalogs nor a search failure can bury them.
use super::menus::counter;
use super::*;

// The timeline is 90 logical pixels from the bottom with a 44px hit area.
// mpv also reserves its own text margin. Keep enough clearance for outlines
// without raising subtitles by a fixed fraction of a large desktop display.
fn position(offset: i32, height: f32, toolbar: bool) -> u8 {
    let authored = (100 - offset / 2).clamp(0, 100) as u8;
    if !toolbar {
        return authored;
    }
    let limit = (100. * (height - 120.) / (0.96 * height.max(1.))).floor();
    authored.min(limit.clamp(0., 100.) as u8)
}

fn tab(ui: &Ui, id: &str, r: Rect, title: &str, on: bool) -> bool {
    let response = hit(ui, id, r, title, Some(on));
    let p = ui.painter();
    if response.hovered() || response.has_focus() {
        p.rect_filled(r.shrink(2.), 8, HOVER);
    }
    let color = if on { FG } else { DIM };
    p.text(
        r.center() - vec2(0., 2.),
        Align2::CENTER_CENTER,
        title,
        medium(15.),
        color,
    );
    if on {
        p.rect_filled(
            rect(r.left() + 9., r.bottom() - 3., r.width() - 18., 3.),
            2,
            ACCENT,
        );
    }
    if response.has_focus() {
        outline(p, r, 8)
    }
    response.clicked()
}

impl Player {
    pub(super) fn caption_position(&self, b: Bounds) -> u8 {
        let base = position(self.intent.height, b.h, !self.hidden && self.menu.is_none());
        if let Some(menu) = self.menu {
            if menu == Menu::Party {
                return base;
            }
            let r = self.menu_bounds(menu, b);
            // Give unusually high saved positions room above the panel when
            // there is no room below it. Never change the saved setting.
            let anchor = b.h * base as f32 / 100.;
            if anchor > r.top() && anchor < r.bottom() + b.h * 0.20 {
                if r.top() > b.h * 0.3 {
                    return base.min(((r.top() - 18.).max(1.) / b.h * 100.) as u8);
                }
                return base.max(((r.bottom() / b.h + 0.25) * 100.).ceil().min(100.) as u8);
            }
        }
        base
    }

    pub(super) fn caption_bounds(&self, menu: Menu, b: Bounds) -> Rect {
        let width = if menu == Menu::Timing {
            434.0_f32
        } else {
            390.
        }
        .min(b.w - 24.);
        let target = match menu {
            Menu::Style => 308.,
            Menu::Captions if self.transport.adaptive().is_none() => {
                let native = self
                    .snap
                    .tracks
                    .iter()
                    .filter(|t| t.kind == "sub" && Some(t.id) != self.snap.provider_sub)
                    .count()
                    + usize::from(self.online.selected.as_ref().is_some_and(|t| t.local));
                let providers = self.online.has_provider_choices();
                let lines = native.max(self.online.items.len()).max(1);
                let base = if providers { 178. } else { 132. };
                (base + lines as f32 * 60. + if self.online.failed() { 108. } else { 0. }).min(480.)
            }
            Menu::Timing if !self.has_text() => {
                if self.intent.delay.abs() > 0.0005 {
                    250.
                } else {
                    207.
                }
            }
            _ => 485.,
        };
        let margin = if b.h < 400. { 8. } else { 14. };
        // A short window still needs a complete 60px result, including
        // its focus ring, between the two 44px action rows.
        let min_h = if menu == Menu::Timing && self.online.sync.captured.is_some() {
            245.0_f32
        } else {
            235.0_f32
        };
        let saved_clearance = (self.intent.height as f32 / 200. + 0.24).clamp(0.29, 0.58);
        let available = (b.h * (1. - saved_clearance) - margin)
            .max(min_h)
            .min(b.h - 2. * margin);
        let h = target.min(available);
        rect(b.w - width - 12., margin, width, h)
    }

    pub(super) fn caption_picker(&mut self, ui: &mut Ui, r: Rect, d: &Data) {
        let tabs = self.online.has_provider_choices();
        let mut list = r;
        if !tabs && focus::waiting_for("provider-entry") {
            focus::request("close-menu")
        }
        if tabs {
            let bar = rect(r.left() + 4., r.top(), r.width() - 8., 44.);
            ui.painter()
                .hline(bar.x_range(), bar.bottom() - 1., Stroke::new(1., LINE));
            let w = bar.width() / 2.;
            for (i, id, title) in [
                (0, "caption-providers", "Providers"),
                (1, "caption-embedded", "In video"),
            ] {
                let item = rect(bar.left() + i as f32 * w, bar.top(), w, 44.);
                if tab(ui, id, item, title, self.embedded_tab == (i == 1)) {
                    self.embedded_tab = i == 1;
                }
            }
            list.min.y += 48.;
        }
        list.max.y -= 54.;
        if tabs && !self.embedded_tab {
            vertical(ui, "player-provider-tracks", list, |ui| {
                self.caption_catalog(ui, d)
            });
        } else {
            vertical(ui, "player-video-tracks", list, |ui| {
                self.track_menu(ui, false, d)
            });
        }
        if self.menu != Some(Menu::Captions) {
            return;
        }
        let y = r.bottom() - 45.;
        let start = r.left() + 3.;
        let end = r.right() - 3.;
        let width = end - start;
        ui.painter()
            .hline(start..=end, y - 7., Stroke::new(1., LINE));
        let off = rect(start, y, 57., 44.);
        let file = rect(end - 47., y, 47., 44.);
        let middle = (width - off.width() - file.width() - 12.) / 2.;
        let sync = rect(off.right() + 4., y, middle, 44.);
        let style = rect(sync.right() + 4., y, middle, 44.);
        if text_button(
            ui,
            "sub-off",
            off,
            "Off",
            if self.snap.sub.is_none() {
                Tone::Selected
            } else {
                Tone::Neutral
            },
        ) {
            self.last_sub = self.snap.sub.or(self.last_sub);
            self.tracks.pick(false, None);
            self.online.suspend();
            self.intent.sub = Some("none".into());
            self.intent.sub_track = None;
            self.select_subtitle(None);
            self.dismiss();
        } else if click(
            ui,
            "sync-captions",
            sync,
            "Sync",
            Icon::Clock,
            true,
            Tone::Neutral,
        ) {
            self.open_menu(Menu::Timing)
        } else if click(
            ui,
            "style",
            style,
            "Style",
            Icon::Sliders,
            true,
            Tone::Neutral,
        ) {
            self.open_menu(Menu::Style)
        } else if click(
            ui,
            "sub-add",
            file,
            "Load subtitle file",
            Icon::Folder,
            false,
            Tone::Neutral,
        ) {
            match crate::platform::pick(true) {
                Ok(Some(path)) => self.load_caption(ui.ctx(), path),
                Ok(None) => {}
                Err(e) => self.warning = Some(e),
            }
        }
    }

    pub(super) fn caption_style(&mut self, ui: &mut Ui, d: &Data) {
        let step = counter(ui, "size", "Size", &self.intent.size.to_string());
        let height = counter(
            ui,
            "height",
            "Height",
            &format!("{}%", self.intent.height / 2),
        );
        if height != 0 {
            self.intent.height = (self.intent.height + 2 * height).clamp(0, 200)
        }
        let r = slot(ui, 50.);
        let reset = click(
            ui,
            "reset-style",
            r,
            "Use profile style",
            Icon::Retry,
            true,
            Tone::Neutral,
        );
        if reset {
            self.intent.height = Pref::Offset.number(d)
        }
        if reset || step != 0 {
            self.intent.size = if reset {
                Pref::Size.number(d) as u16
            } else {
                (self.intent.size as i32 + step).clamp(6, 32) as u16
            };
            if let Some(s) = &self.session {
                s.property("sub-font-size", (self.intent.size * 3).clamp(18, 96))
            }
        }
        note(
            ui,
            "Larger heights move text up. Changes last until you leave this video.",
            DIM,
        );
    }

    pub(super) fn change_delay(&mut self, delay: f64) {
        self.online.sync.interrupt();
        self.intent.delay = if delay.abs() < 0.0005 {
            0.
        } else {
            delay.clamp(-60., 60.)
        };
        self.tracks.timing(None, self.intent.delay);
        if let Some(s) = &self.session {
            s.property("sub-delay", self.intent.delay)
        }
    }

    pub(super) fn delay_control(&mut self, ui: &mut Ui) {
        let step = counter(
            ui,
            "delay",
            "Delay",
            &format!("{:+.1} s", self.intent.delay),
        );
        if step != 0 {
            self.change_delay(self.intent.delay + 0.1 * step as f64)
        }
        if self.intent.delay.abs() >= 0.0005 {
            let r = slot(ui, 49.);
            if click(
                ui,
                "reset-delay",
                r,
                "Reset delay",
                Icon::Retry,
                true,
                Tone::Neutral,
            ) {
                self.change_delay(0.);
                focus::request("more-delay")
            }
        }
        note(
            ui,
            if self.tracks.enabled() {
                "Positive delay shows text later. Saved for this video."
            } else {
                "Positive delay shows text later. Resets when you leave."
            },
            DIM,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::position;

    #[test]
    fn position_follows_controls_and_preserves_explicit_offsets() {
        for h in [252., 320., 360., 480., 720., 800., 1080., 1440., 2160.] {
            let base = position(4, h, true);
            assert!(f32::from(base) * 0.0096 * h <= h - 119.99);
            assert_eq!(position(4, h, false), 98);
            assert_eq!(position(20, h, false), 90);
            assert!(position(108, h, true) <= 46);
            assert!(position(0, h, true) >= base);
            assert_eq!(position(200, h, true), 0);
        }
        assert!(position(4, 1080., true) > position(4, 720., true));
    }
}
