use super::*;
use service::filters::{self as rules, Edit, State};

const FIELDS: [(&str, &str); 4] = [
    ("limit-resolution", "Per resolution"),
    ("limit-quality", "Per quality"),
    ("limit-min", "Minimum size (GB)"),
    ("limit-max", "Maximum size (GB)"),
];

pub(super) fn summary(s: &State) -> String {
    let mut parts = vec![];
    if s.max_per_resolution > 0 {
        parts.push(format!("{} per resolution", s.max_per_resolution))
    }
    if s.max_per_quality > 0 {
        parts.push(format!("{} per quality", s.max_per_quality))
    }
    match (s.min_gb, s.max_gb) {
        (0, 0) => {}
        (0, b) => parts.push(format!("Up to {b} GB")),
        (a, 0) => parts.push(format!("{a} GB or more")),
        (a, b) => parts.push(format!("{a}–{b} GB")),
    }
    if parts.is_empty() {
        "No group or size limits".into()
    } else {
        parts.join("  ·  ")
    }
}

pub(super) struct Limits {
    fields: [String; 4],
    error: String,
}
impl Limits {
    pub fn new(s: &State) -> Self {
        let fields = [s.max_per_resolution, s.max_per_quality, s.min_gb, s.max_gb]
            .map(|v| if v == 0 { String::new() } else { v.to_string() });
        focus::request(FIELDS[0].0);
        Self {
            fields,
            error: String::new(),
        }
    }
    fn submit(&self, store: &mut Store, reset: bool) -> Result<()> {
        let mut values = [0; 4];
        if !reset {
            for (i, x) in self.fields.iter().enumerate() {
                let raw = x.trim();
                if raw.is_empty() {
                    continue;
                }
                values[i] = raw
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n <= 100)
                    .ok_or_else(|| {
                        focus::request(FIELDS[i].0);
                        format!("{} needs a whole number from 0 to 100.", FIELDS[i].1)
                    })?;
            }
        }
        let [resolution, quality, min, max] = values;
        store.edit(|d| {
            let p = d.active_mut();
            for change in [
                Edit::Size { min, max },
                Edit::PerResolution(resolution),
                Edit::PerQuality(quality),
            ] {
                rules::apply(p, change)?;
            }
            p.fetched.clear();
            Ok(())
        })
    }
    pub fn show(&mut self, ui: &mut Ui, store: &mut Store) -> bool {
        let r = slot(ui, 41.);
        line(ui.painter(), r, "Result limits", bold(21.), FG);
        describe(ui, r, "Result limits", true);
        note(
            ui,
            "Limit each group within an add-on. Leave a field blank or use 0 for no limit.",
            DIM,
        );
        if !self.error.is_empty() {
            note(ui, &self.error, ERROR)
        }
        let mut enter = false;
        for (i, (id, label)) in FIELDS.iter().enumerate() {
            let r = slot(ui, 57.).shrink2(vec2(2., 6.));
            let width = r.width().min(138.).min(r.width() * 0.4);
            let text = rect(r.left(), r.top(), r.width() - width - 6., r.height());
            line(ui.painter(), text, label, medium(15.), FG);
            let field = edit_line(
                ui,
                id,
                rect(r.right() - width, r.top(), width, r.height()),
                &mut self.fields[i],
                "No limit",
                false,
                false,
            );
            name_field(&field, label);
            if field.changed() {
                self.error.clear()
            }
            enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        }
        let r = slot(ui, 68.);
        let save = click(
            ui,
            "limit-save",
            rect(r.left(), r.top() + 10., 144., 48.),
            "Save limits",
            Icon::Check,
            true,
            Tone::Primary,
        );
        let reset = click(
            ui,
            "limit-reset",
            rect(r.left() + 156., r.top() + 10., 126., 48.),
            "Reset",
            Icon::Retry,
            true,
            Tone::Neutral,
        );
        if enter || save || reset {
            match self.submit(store, reset) {
                Ok(()) => return true,
                Err(e) => self.error = e,
            }
        }
        false
    }
}
