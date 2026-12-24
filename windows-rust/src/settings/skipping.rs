//! Timing lookups and public contributions grant different permissions.
use crate::{nav::Act, widgets::*};
use eframe::egui::{Key, Ui};
use kinno_windows::{
    focus,
    mpv::chapters::{
        Services,
        services::{self, KeyCheck},
    },
    prefs::Key as Pref,
    storage::{Result, Store},
    tasks::{Pool, Ticket},
    theme::*,
};

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Anime,
    Intro,
}

impl Source {
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Anime => ("animeskip_enabled", "animeskip_client_id"),
            Self::Intro => ("intro_submit_enabled", "introdb_api_key"),
        }
    }
    fn button(self) -> &'static str {
        match self {
            Self::Anime => "anime-id",
            Self::Intro => "intro-key",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Anime => "AnimeSkip client ID",
            Self::Intro => "IntroDB API key",
        }
    }
}

#[derive(Default)]
pub struct Panel {
    editing: Option<Source>,
    draft: String,
    error: String,
    checking: Option<Ticket<KeyCheck>>,
    removing: bool,
}

impl Panel {
    pub fn back(&mut self) -> bool {
        let Some(source) = self.editing else {
            return false;
        };
        if self.checking.take().is_some() {
            focus::request("skip-key");
        } else {
            *self = Self::default();
            focus::request(source.button());
        }
        true
    }

    pub fn show(&mut self, ui: &mut Ui, store: &mut Store, pool: &Pool) -> Act {
        let active = store.data().active();
        if active.needs_pin() {
            *self = Self::default();
            return Act::Back;
        }
        let service = Services::for_profile(active);
        let caps = service.capabilities();
        let b = Bounds::get(ui);
        let width = b.inner().min(630.);
        let x = (b.w - width) * 0.5;
        let title = self.editing.map_or("Intro services", Source::label);
        if click(
            ui,
            "back",
            rect(x, 16., 44., 44.),
            "Back",
            Icon::Back,
            false,
            Tone::Neutral,
        ) {
            return Act::Back;
        }
        let h = rect(x + 56., 14., width - 56., 48.);
        line(
            ui.painter(),
            h,
            title,
            bold(if width < 425. { 23. } else { 30. }),
            FG,
        );
        describe(ui, h, title, true);
        let area = rect(x - 4., 76., width + 10., b.h - 84.);
        if let Some(source) = self.editing {
            let has_key = if source == Source::Anime {
                caps.anime_key
            } else {
                caps.submit_key
            };
            if let Some(result) = Ticket::take(&mut self.checking) {
                let save = match result {
                    Ok(KeyCheck::Accepted) => store.edit(|d| {
                        services::set(
                            &mut d.active_mut().settings,
                            source.keys().1,
                            Some(&self.draft),
                        )
                    }),
                    Ok(KeyCheck::Invalid) => Err("Check the format and remove any spaces.".into()),
                    Ok(KeyCheck::Rejected) => {
                        Err("Access denied. Check your entry and try again.".into())
                    }
                    Ok(KeyCheck::Unavailable) => Err(
                        "Couldn’t verify access. Try again when the service is available.".into(),
                    ),
                    Ok(KeyCheck::Cancelled) => {
                        Err("Check cancelled. Your saved choice is unchanged.".into())
                    }
                    Err(e) => Err(e),
                };
                self.finish(save);
                return Act::Idle;
            }
            vertical(ui, "skip-access", area, |ui| {
                if !self.error.is_empty() {
                    note(ui, &self.error, ERROR)
                }
                if self.removing {
                    note(
                        ui,
                        "Remove this profile’s saved credential and turn off this service?",
                        FG,
                    );
                    let r = slot(ui, 60.);
                    if text_button(
                        ui,
                        "keep-skip",
                        rect(r.left(), r.top() + 4., 116., 48.),
                        "Keep",
                        Tone::Neutral,
                    ) {
                        self.back();
                    }
                    if text_button(
                        ui,
                        "remove-skip",
                        rect(r.left() + 128., r.top() + 4., 124., 48.),
                        "Remove",
                        Tone::Danger,
                    ) {
                        let (enabled, key) = source.keys();
                        self.finish(store.edit(|d| {
                            let settings = &mut d.active_mut().settings;
                            services::set(settings, key, None)?;
                            services::set(settings, enabled, None)
                        }));
                    }
                    return;
                }
                if self.checking.is_some() {
                    note(ui, "Checking access…", FG);
                    let r = slot(ui, 60.);
                    if text_button(
                        ui,
                        "cancel-skip",
                        rect(r.left(), r.top() + 4., 116., 48.),
                        "Cancel",
                        Tone::Neutral,
                    ) {
                        self.back();
                    }
                    return;
                }
                let tip = if source == Source::Anime {
                    "Use your client ID to find opening and ending times for anime."
                } else {
                    "Verification sends an empty request. Sharing an episode always needs your confirmation."
                };
                note(ui, tip, FG);
                if has_key {
                    note(
                        ui,
                        "The saved credential stays in place until the new one is verified.",
                        DIM,
                    )
                }
                let r = slot(ui, 62.);
                let response = edit_line(
                    ui,
                    "skip-key",
                    r.shrink2(eframe::egui::vec2(2., 7.)),
                    &mut self.draft,
                    if source == Source::Anime {
                        "Paste client ID"
                    } else {
                        "Paste API key"
                    },
                    false,
                    true,
                );
                name_field(&response, source.label());
                if response.changed() {
                    self.error.clear()
                }
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let r = slot(ui, 62.);
                if click(
                    ui,
                    "check-skip",
                    rect(r.left(), r.top() + 6., 180., 48.),
                    "Verify and save",
                    Icon::Check,
                    true,
                    Tone::Primary,
                ) || enter
                {
                    self.error.clear();
                    let draft = self.draft.trim_matches(' ').to_string();
                    if !services::valid_key(&draft) {
                        self.error = "Enter a value without spaces or control characters.".into();
                        focus::request("skip-key");
                    } else {
                        self.checking = Some(pool.submit(ui.ctx(), move |agent, active| {
                            Ok(match source {
                                Source::Anime => service.check_anime(agent, active, &draft),
                                Source::Intro => service.check_intro(agent, active, &draft),
                            })
                        }));
                        focus::request("cancel-skip")
                    }
                }
                if text_button(
                    ui,
                    "cancel-edit-skip",
                    rect(r.left() + 190., r.top() + 6., 97., 48.),
                    "Cancel",
                    Tone::Neutral,
                ) {
                    self.back();
                }
                if has_key {
                    let r = slot(ui, 56.);
                    if text_button(
                        ui,
                        "forget-skip",
                        rect(r.left(), r.top() + 5., 172., 44.),
                        "Remove saved key",
                        Tone::Quiet,
                    ) {
                        self.removing = true;
                        self.error.clear();
                        focus::request("keep-skip")
                    }
                }
            });
            return Act::Idle;
        }
        vertical(ui, "skip-services", area, |ui| {
            caption(ui, &format!("Profile   ·   {}", store.data().active().name));
            if !self.error.is_empty() {
                note(ui, &self.error, ERROR)
            }
            if !Pref::Skip.on(store.data()) {
                note(
                    ui,
                    "Turn on Show skip buttons in Playback to use intro timings.",
                    FOCUS,
                )
            }
            for (source, id, title, detail, on, saved) in [
                (
                    Source::Anime,
                    "skip-anime",
                    "AnimeSkip",
                    "Find anime intro times",
                    caps.anime_enabled,
                    caps.anime_key,
                ),
                (
                    Source::Intro,
                    "skip-intro",
                    "Share with IntroDB",
                    "Review each submission",
                    caps.submit_enabled,
                    caps.submit_key,
                ),
            ] {
                if source == Source::Intro {
                    ui.add_space(12.);
                    if !caps.intro_configured && !on && !saved {
                        caption(ui, "IntroDB");
                        note(ui, "IntroDB isn’t configured in this build.", DIM);
                        continue;
                    }
                    if caps.intro_configured {
                        let r = slot(ui, 74.).shrink(3.);
                        if toggle_row(
                            ui,
                            "intro-lookup",
                            r,
                            "IntroDB timings",
                            "Look up by video ID",
                            caps.intro_enabled,
                        )
                        .clicked()
                        {
                            self.error = store
                                .edit(|d| {
                                    services::set(
                                        &mut d.active_mut().settings,
                                        "introdb_lookup_enabled",
                                        Some(if caps.intro_enabled { "false" } else { "true" }),
                                    )
                                })
                                .err()
                                .unwrap_or_default();
                            focus::request("intro-lookup");
                        }
                    } else {
                        note(
                            ui,
                            "IntroDB is unavailable. You can still remove your saved key.",
                            DIM,
                        );
                    }
                }
                if source != Source::Intro || caps.intro_configured || on {
                    let r = slot(ui, 74.).shrink(3.);
                    if toggle_row(ui, id, r, title, detail, on).clicked() {
                        self.error = store
                            .edit(|d| {
                                services::set(
                                    &mut d.active_mut().settings,
                                    source.keys().0,
                                    Some(if on { "false" } else { "true" }),
                                )
                            })
                            .err()
                            .unwrap_or_default();
                        focus::request(id)
                    }
                }
                if on || saved {
                    let description = if saved && !on {
                        "Remove saved credential"
                    } else if saved {
                        "Saved for this profile"
                    } else {
                        "Required for access"
                    };
                    let r = slot(ui, 82.).shrink(3.);
                    if row(
                        ui,
                        source.button(),
                        r,
                        source.label(),
                        description,
                        Some(Icon::Lock),
                        None,
                    )
                    .clicked()
                    {
                        let unavailable = source == Source::Intro && !caps.intro_configured;
                        if !on || unavailable {
                            if !saved {
                                self.error = "This service is unavailable.".into();
                                continue;
                            }
                            self.removing = true;
                        }
                        self.editing = Some(source);
                        self.error.clear();
                        focus::request(if self.removing {
                            "keep-skip"
                        } else {
                            "skip-key"
                        })
                    }
                }
            }
        });
        Act::Idle
    }
    fn finish(&mut self, result: Result<()>) {
        match result {
            Ok(()) => {
                self.removing = false;
                self.back();
            }
            Err(e) => {
                self.error = e;
                focus::request(if self.removing {
                    "keep-skip"
                } else {
                    "skip-key"
                });
            }
        }
    }
}
