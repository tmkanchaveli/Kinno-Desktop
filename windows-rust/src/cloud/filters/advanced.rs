use super::*;
use rules::{Direction, Mode, State};

#[derive(Default)]
pub(super) struct Advanced {
    field: Option<Field>,
    mode: Option<Mode>,
    values: Vec<String>,
    groups: String,
    order: Vec<(Field, Direction)>,
    error: String,
}
impl Advanced {
    pub fn step(&self) -> usize {
        if self.field.is_none() {
            30
        } else if self.mode.is_none() {
            31
        } else {
            32
        }
    }
    pub fn back(&mut self) -> bool {
        self.error.clear();
        if let Some(m) = self.mode.take() {
            focus::request(format!("rule-{m:?}"));
            return true;
        }
        if let Some(f) = self.field.take() {
            focus::request(format!("rules-{f:?}"));
            return true;
        }
        false
    }
    pub fn sorting(state: &State) -> Self {
        focus::request("sort-Resolution");
        Self {
            order: state.order.clone(),
            ..Self::default()
        }
    }
    fn actions(&mut self, ui: &mut Ui) -> (bool, bool) {
        if !self.error.is_empty() {
            note(ui, &self.error, ERROR)
        }
        let r = slot(ui, 67.);
        let save = text_button(
            ui,
            "rules-save",
            rect(r.left(), r.top() + 8., 112., 47.),
            "Save",
            Tone::Primary,
        );
        let clear = text_button(
            ui,
            "rules-clear",
            rect(r.left() + 124., r.top() + 8., 116., 47.),
            "Clear",
            Tone::Neutral,
        );
        (save, clear)
    }
    pub fn sort(&mut self, ui: &mut Ui, store: &mut Store) -> bool {
        caption(ui, "Custom order");
        note(
            ui,
            "Choose in priority order. Select again to reverse the order, then once more to remove.",
            DIM,
        );
        for k in Field::ALL {
            let pos = self.order.iter().position(|(x, _)| *x == k);
            let detail = pos
                .map(|i| format!("{}   ·   {}", i + 1, self.order[i].1.label()))
                .unwrap_or_default();
            let r = slot(ui, if pos.is_some() { 64. } else { 49. });
            if row(
                ui,
                &format!("sort-{k:?}"),
                r,
                k.label(),
                &detail,
                None,
                Some(pos.is_some()),
            )
            .clicked()
            {
                match pos {
                    None => self.order.push((k, Desc)),
                    Some(i) if self.order[i].1 == Desc => self.order[i].1 = Direction::Asc,
                    Some(i) => {
                        self.order.remove(i);
                    }
                }
            }
        }
        let (save, clear) = self.actions(ui);
        if clear {
            self.order.clear()
        }
        if save {
            match store
                .edit(|d| rules::apply(d.active_mut(), Edit::Order(self.order.clone())).map(|_| ()))
            {
                Ok(()) => return true,
                Err(e) => self.error = e,
            }
        }
        false
    }
    pub fn show(&mut self, ui: &mut Ui, store: &mut Store) {
        let s = rules::read(store.data().active());
        let Some(k) = self.field else {
            caption(ui, "Advanced rules");
            for f in Field::ALL.into_iter().filter(|f| !f.modes().is_empty()) {
                let count = |m| s.values(f, m).len();
                let r = slot(ui, 66.);
                let detail = format!(
                    "{} required   ·   {} excluded",
                    count(Mode::Require),
                    count(Mode::Exclude)
                );
                if row(
                    ui,
                    &format!("rules-{f:?}"),
                    r,
                    f.label(),
                    &detail,
                    None,
                    None,
                )
                .clicked()
                {
                    self.field = Some(f);
                    focus::request("rule-Require");
                    return;
                }
            }
            return;
        };
        let Some(mode) = self.mode else {
            caption(ui, k.label());
            for &m in k.modes() {
                let labels = s
                    .values(k, m)
                    .iter()
                    .map(|x| {
                        k.options()
                            .iter()
                            .find(|(id, _)| id == x)
                            .map_or(x.as_str(), |o| o.1)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let r = slot(ui, 76.);
                if row(
                    ui,
                    &format!("rule-{m:?}"),
                    r,
                    m.label(),
                    if labels.is_empty() { "None" } else { &labels },
                    None,
                    None,
                )
                .clicked()
                {
                    self.mode = Some(m);
                    self.values = s.values(k, m).to_vec();
                    self.groups = labels;
                    focus::request(if k == Field::Group {
                        "rules-entry"
                    } else {
                        "rule-value-0"
                    });
                    return;
                }
            }
            return;
        };
        caption(ui, &format!("{}   ·   {}", k.label(), mode.label()));
        match mode {
            Mode::Prefer => {
                note(
                    ui,
                    "Clear and choose in priority order. Saving adds this sort first if it isn’t in use. An empty list uses the default order.",
                    DIM,
                );
            }
            Mode::Require => note(
                ui,
                "Keep results matching any selected value. Leave empty to allow all.",
                DIM,
            ),
            Mode::Exclude if k == Field::Language => note(
                ui,
                "Hide results when all reported languages are excluded.",
                DIM,
            ),
            Mode::Exclude => note(ui, "Hide results matching any selected value.", DIM),
        }
        if k == Field::Group {
            note(ui, "Separate release groups with commas.", DIM);
            let r = slot(ui, 56.).shrink2(vec2(2., 5.));
            let input = edit_line(
                ui,
                "rules-entry",
                r,
                &mut self.groups,
                "Release groups",
                false,
                false,
            );
            name_field(&input, "Release groups");
        } else {
            for (i, &(value, label)) in k.options().iter().enumerate() {
                let pos = self.values.iter().position(|v| v == value);
                let title = match pos {
                    Some(i) if mode == Mode::Prefer => format!("{}   ·   {label}", i + 1),
                    _ => label.to_owned(),
                };
                let r = slot(ui, 53.).shrink2(vec2(0., 2.));
                if row(
                    ui,
                    &format!("rule-value-{i}"),
                    r,
                    &title,
                    "",
                    None,
                    Some(pos.is_some()),
                )
                .clicked()
                {
                    if let Some(j) = pos {
                        self.values.remove(j);
                    } else {
                        self.values.push(value.into())
                    }
                }
            }
        }
        let (save, clear) = self.actions(ui);
        if clear {
            self.groups.clear();
            self.values.clear();
            self.error.clear();
        }
        if save {
            let values = if k == Field::Group {
                self.groups
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                self.values.clone()
            };
            let sort = mode == Mode::Prefer
                && !values.is_empty()
                && !s.order.iter().any(|(key, _)| *key == k);
            match store.edit(|d| {
                let p = d.active_mut();
                rules::apply(p, Edit::Values(k, mode, values))?;
                if sort {
                    let mut order = s.order;
                    order.insert(0, (k, Desc));
                    rules::apply(p, Edit::Order(order))?;
                }
                Ok(())
            }) {
                Ok(()) => {
                    self.back();
                }
                Err(e) => self.error = e,
            }
        }
    }
}
