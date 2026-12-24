//! A timing is sent only from the confirmation page for this exact episode.
use super::*;
use chapters::services::{Contribution, SubmitError};

const SEGMENTS: [(Kind, &str); 3] = [
    (Kind::Intro, "Intro"),
    (Kind::Recap, "Recap"),
    (Kind::Outro, "Outro"),
];

#[derive(Default)]
pub(super) struct Draft {
    kind: Option<Kind>,
    start: String,
    end: String,
    preview: Option<Contribution>,
    pending: Option<Ticket<std::result::Result<(), SubmitError>>>,
    result: Option<&'static str>,
    error: String,
}

fn display(at: u64) -> String {
    format!("{}:{:02}.{:03}", at / 60000, at / 1000 % 60, at % 1000)
}

fn parse(text: &str) -> Option<u64> {
    let (minutes, rest) = text.trim().split_once(':')?;
    let (seconds, fraction) = rest.split_once('.').unwrap_or((rest, "0"));
    if fraction.len() > 3 || fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes = minutes.parse::<u32>().ok()?;
    let seconds = seconds.parse::<u32>().ok()?;
    if seconds >= 60 {
        return None;
    }
    let millis = fraction.parse::<u64>().ok()? * 10u64.pow(3 - fraction.len() as u32);
    Some(minutes as u64 * 60000 + seconds as u64 * 1000 + millis)
}

impl Player {
    pub(in crate::player) fn share_height(&self) -> f32 {
        let d = &self.chapters.share;
        if d.result.is_some() || d.pending.is_some() {
            182.
        } else if d.preview.is_some() {
            266.
        } else if d.error.is_empty() {
            312.
        } else {
            382.
        }
    }

    fn share_target(&self) -> Option<Lookup> {
        let ep = self.title.episodes.get(self.ep)?;
        Lookup::submission(&self.title.id, &ep.id, ep.season, ep.number)
    }

    pub(in crate::player) fn share_entry(&mut self, ui: &mut Ui, d: &Data) {
        if self.slot != d.active_slot
            || self.chapters.duration == 0
            || self.share_target().is_none()
            || !Services::for_profile(d.active())
                .capabilities()
                .submit_ready
        {
            return;
        }
        let r = slot(ui, 62.);
        if row(
            ui,
            "share-times",
            r,
            "Share timings",
            "IntroDB",
            Some(Icon::Clock),
            None,
        )
        .clicked()
        {
            let draft = &mut self.chapters.share;
            if draft.start.is_empty() {
                draft.start = display(0);
                draft.end = display(ms(self.snap.position));
            }
            self.open_menu(Menu::Share);
        }
    }

    pub(in crate::player) fn close_share(&mut self) {
        self.chapters.share.preview = None;
    }

    pub(in crate::player) fn share_times(&mut self, ui: &mut Ui, d: &Data) {
        let Some(lookup) = self.share_target() else {
            self.dismiss();
            return;
        };
        let service = Services::for_profile(d.active());
        if !service.capabilities().submit_ready || self.slot != d.active_slot {
            self.dismiss();
            return;
        }
        let slot_id = self.slot;
        let duration = self.chapters.duration;
        let draft = &mut self.chapters.share;
        if let Some(reply) = Ticket::take(&mut draft.pending) {
            match reply {
                Ok(Ok(())) => draft.result = Some("Timings sent to IntroDB."),
                Ok(Err(SubmitError::Unknown)) | Err(_) => {
                    draft.result = Some(SubmitError::Unknown.message())
                }
                Ok(Err(error)) => draft.error = error.message().into(),
            }
            focus::request(if draft.result.is_some() {
                "share-done"
            } else {
                "share-start"
            });
        }
        if draft.pending.is_some() {
            note(ui, "Sending to IntroDB…", FG);
            return;
        }
        if let Some(status) = draft.result {
            note(ui, status, FG);
            let r = slot(ui, 48.);
            if text_button(ui, "share-done", r.shrink(2.), "Done", Tone::Neutral) {
                self.dismiss()
            }
            return;
        }
        if let Some(request) = &draft.preview {
            note(
                ui,
                &format!(
                    "{}  ·  S{} E{}",
                    self.title.name,
                    request.season(),
                    request.episode()
                ),
                FG,
            );
            note(
                ui,
                &format!(
                    "{}   {} – {}",
                    SEGMENTS
                        .iter()
                        .find(|(k, _)| *k == request.kind())
                        .map_or("Segment", |(_, label)| *label),
                    display(request.start_ms()),
                    display(request.end_ms())
                ),
                FG,
            );
            note(
                ui,
                "Share the episode ID and these times with IntroDB?",
                DIM,
            );
            let r = slot(ui, 54.).shrink(3.);
            let width = (r.width() - 10.) / 2.;
            if text_button(
                ui,
                "share-edit",
                rect(r.left(), r.top(), width, r.height()),
                "Edit",
                Tone::Neutral,
            ) {
                draft.preview = None;
                focus::request("share-start");
            } else if text_button(
                ui,
                "share-confirm",
                rect(r.right() - width, r.top(), width, r.height()),
                "Send",
                Tone::Primary,
            ) && let Some(approved) = draft.preview.take()
            {
                draft.pending = Some(self.pool.submit(ui.ctx(), move |agent, alive| {
                    Ok(service.confirm(agent, alive, slot_id, &lookup, duration, approved))
                }));
                focus::request("close-menu");
            }
            return;
        }
        if !draft.error.is_empty() {
            note(ui, &draft.error, ERROR)
        }
        let r = slot(ui, 54.).shrink(3.);
        let w = (r.width() - 12.) / 3.;
        for (i, (kind, label)) in SEGMENTS.into_iter().enumerate() {
            let tone = if draft.kind.unwrap_or(Kind::Intro) == kind {
                Tone::Selected
            } else {
                Tone::Neutral
            };
            if text_button(
                ui,
                &format!("share-{}", kind.key()),
                rect(r.left() + i as f32 * (w + 6.), r.top(), w, 44.),
                label,
                tone,
            ) {
                draft.kind = Some(kind)
            }
        }
        for (id, label, value) in [
            ("share-start", "Start", &mut draft.start),
            ("share-end", "End", &mut draft.end),
        ] {
            let r = slot(ui, 60.).shrink(3.);
            line(ui.painter(), r, label, medium(15.), FG);
            let input = rect(r.left() + 55., r.top() + 3., r.width() - 140., 46.);
            let field = edit_line(ui, id, input, value, "m:ss", false, false);
            name_field(&field, &format!("{label} time in minutes and seconds"));
            if text_button(
                ui,
                &format!("{id}-now"),
                rect(r.right() - 76., input.top(), 76., 46.),
                "Now",
                Tone::Neutral,
            ) {
                *value = display(ms(self.snap.position));
            }
        }
        let r = slot(ui, 62.).shrink(4.);
        if text_button(ui, "share-review", r, "Review timings", Tone::Primary) {
            let (Some(start), Some(end)) = (parse(&draft.start), parse(&draft.end)) else {
                draft.error = "Use minutes and seconds, such as 1:30.".into();
                return;
            };
            match service.prepare(
                slot_id,
                &lookup,
                draft.kind.unwrap_or(Kind::Intro),
                start,
                end,
                duration,
            ) {
                Ok(request) => {
                    draft.error.clear();
                    draft.preview = Some(request);
                    focus::request("share-edit");
                }
                Err(e) => draft.error = e,
            }
        }
    }
}

#[test]
fn exact_times_and_invalid_seconds() {
    for n in [0, 1, 12000, 43456, 6000000] {
        assert_eq!(parse(&display(n)), Some(n))
    }
    assert_eq!(parse("1:02.5"), Some(62500));
    for t in ["1:60", "0:00.0001", "0:-1", "1.0", "0:00."] {
        assert_eq!(parse(t), None)
    }
}
