//! Deliberate account list → individual provider check → existing local review.
//! A configured manifest address is never displayed or copied into an edit field.
use super::*;
use kinno_windows::service::addon_preview::{Preview, Request, Verified};

#[derive(Default)]
pub(super) struct AccountProviders {
    rows: Option<Preview>,
    load: Option<Ticket<Preview>>,
    selected: Option<usize>,
    verifying: Option<Ticket<Verified>>,
    inspecting: Option<Ticket<Addon>>,
    error: Option<String>,
}
impl AccountProviders {
    pub fn active(&self) -> bool {
        self.rows.is_some()
    }
    pub fn current(&self, d: &Data) -> bool {
        self.rows.as_ref().is_some_and(|p| p.current(d))
    }
    fn fail(&mut self, e: String) {
        *self = Self {
            error: Some(e),
            ..Self::default()
        };
        focus::request("reload-account-addons")
    }
    pub fn load(&mut self, ui: &Ui, pool: &Pool, d: &Data) {
        *self = Self::default();
        match Request::start(d) {
            Ok(request) => {
                self.load =
                    Some(pool.submit(ui.ctx(), move |agent, active| request.load(agent, active)));
                focus::request("cancel-account-addons");
            }
            Err(e) => self.fail(e),
        }
    }
    pub fn review_back(&mut self) {
        if let Some(i) = self.selected.take() {
            focus::request(format!("account-addon-{i}"))
        }
    }
    pub fn back(&mut self) -> bool {
        if self.selected.is_some() {
            self.verifying = None;
            self.inspecting = None;
            self.error = None;
            self.review_back();
            return true;
        }
        false
    }
    pub fn show(&mut self, ui: &mut Ui, pool: &Pool, d: &Data) -> Option<Addon> {
        if let Some(result) = Ticket::take(&mut self.load) {
            match result {
                Ok(preview) if preview.current(d) => {
                    let first = preview.rows().iter().position(|r| r.enabled);
                    focus::request(first.map_or_else(
                        || "reload-account-addons".into(),
                        |i| format!("account-addon-{i}"),
                    ));
                    self.rows = Some(preview)
                }
                Ok(_) => self.fail("Your profile changed. Reload the add-ons.".into()),
                Err(e) => self.fail(e),
            }
        }
        if self.active() && !self.current(d) {
            self.fail("Your account or session changed. Reload the add-ons.".into())
        }
        if let Some(result) = Ticket::take(&mut self.verifying) {
            match result.and_then(|proof| proof.into_address(d)) {
                Ok(address) => {
                    self.inspecting = Some(pool.submit(ui.ctx(), move |agent, active| {
                        tasks::check(active)?;
                        api::inspect(agent, &address)
                    }));
                }
                Err(e) => self.fail(e),
            }
        }
        if let Some(result) = Ticket::take(&mut self.inspecting) {
            match result {
                Ok(mut addon) if self.current(d) => {
                    let row = self.rows.as_ref()?.rows().get(self.selected?)?;
                    addon.alias = row.name.clone();
                    return Some(addon);
                }
                Ok(_) => self.fail("Your profile changed. Open the list again.".into()),
                Err(e) => {
                    self.error = Some(e);
                    focus::request("check-account-addon")
                }
            }
        }
        if let Some(e) = &self.error {
            note(ui, e, ERROR)
        }
        if self.load.is_some() || self.verifying.is_some() || self.inspecting.is_some() {
            note(
                ui,
                if self.load.is_some() {
                    "Reading your account add-ons…"
                } else if self.verifying.is_some() {
                    "Checking your profile and provider…"
                } else {
                    "Reading the provider’s manifest…"
                },
                FG,
            );
            let r = slot(ui, 56.);
            if text_button(
                ui,
                "cancel-account-addons",
                rect(r.left(), r.top(), 135., 48.),
                "Cancel",
                Tone::Neutral,
            ) {
                if self.load.is_some() {
                    self.load = None;
                    focus::request("reload-account-addons")
                } else {
                    self.back();
                }
            }
            return None;
        }
        if let Some(preview) = &self.rows {
            if let Some(i) = self.selected {
                let item = preview.rows().get(i)?;
                caption(ui, &item.name);
                note(
                    ui,
                    &format!(
                        "Connect to {} to check what this provider offers? You can review it before adding it.",
                        item.host
                    ),
                    FG,
                );
                note(
                    ui,
                    "Only check providers you trust. Your account password and session stay private.",
                    DIM,
                );
                let r = slot(ui, 60.);
                if text_button(
                    ui,
                    "check-account-addon",
                    rect(r.left(), r.top(), 171., 48.),
                    "Check provider",
                    Tone::Primary,
                ) {
                    match preview.select(d, i) {
                        Ok(selected) => {
                            self.error = None;
                            self.verifying = Some(pool.submit(ui.ctx(), move |agent, active| {
                                selected.verify(agent, active)
                            }));
                            focus::request("cancel-account-addons")
                        }
                        Err(e) => self.fail(e),
                    }
                } else if text_button(
                    ui,
                    "cancel-provider",
                    rect(r.left() + 181., r.top(), 115., 48.),
                    "Cancel",
                    Tone::Neutral,
                ) {
                    self.back();
                }
                return None;
            }
            if preview.rows().is_empty() {
                note(ui, "No add-ons were found for this profile.", FG)
            } else {
                note(
                    ui,
                    if preview.shared() {
                        kinno_windows::device_text!("Shared by the primary profile. Choose a provider to review it for this ", ".")
                    } else {
                        "Choose a provider to review it. Kinno will ask before contacting it."
                    },
                    DIM,
                );
                for (i, item) in preview.rows().iter().enumerate() {
                    let r = slot(ui, 80.);
                    if item.enabled {
                        if row(
                            ui,
                            &format!("account-addon-{i}"),
                            r,
                            &item.name,
                            &item.host,
                            Some(Icon::Grid),
                            None,
                        )
                        .clicked()
                        {
                            self.selected = Some(i);
                            self.error = None;
                            focus::request("check-account-addon")
                        }
                    } else {
                        icon(
                            ui.painter(),
                            r.left_center() + vec2(25., 0.),
                            19.,
                            DIM,
                            Icon::Grid,
                        );
                        let a = rect(
                            r.left() + 49.,
                            r.top() + 11.,
                            r.width() - 62.,
                            r.height() - 22.,
                        );
                        let subtitle = format!("Disabled on your account   ·   {}", item.host);
                        line(
                            ui.painter(),
                            rect(a.left(), a.top(), a.width(), 28.),
                            &item.name,
                            medium(16.),
                            DIM,
                        );
                        line(
                            ui.painter(),
                            rect(a.left(), a.top() + 30., a.width(), 24.),
                            &subtitle,
                            body(14.),
                            DIM,
                        );
                        describe(ui, r, &format!("{}, {subtitle}", item.name), false)
                    }
                }
            }
        }
        ui.add_space(12.);
        let r = slot(ui, 60.);
        if click(
            ui,
            "reload-account-addons",
            rect(r.left(), r.top(), 153., 48.),
            "Reload list",
            Icon::Retry,
            true,
            Tone::Neutral,
        ) {
            self.load(ui, pool, d)
        }
        None
    }
}
