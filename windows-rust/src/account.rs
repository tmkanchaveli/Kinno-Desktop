//! Native email sign-in and server viewer admission. Until the selected viewer
//! and the complete read have been checked, the local store stays untouched.
use crate::{
    art::Art,
    nav::{Act, Page},
    widgets::*,
};
use eframe::egui::*;
use kinno_windows::{
    focus,
    model::{Data, Profile, now},
    profiles::Identity,
    service::{
        Account,
        viewers::{Admission, Directory, OFFICIAL, official_available},
    },
    storage::{Result, Store},
    tasks::{Pool, Ticket},
    theme::*,
};
use std::time::Duration;

#[cfg(test)]
mod switching;

const CHANGED: &str = "This profile changed. Go back and choose a profile again.";

// Only a deliberate portrait click captures a target. A local slot is not a
// server index, and neither a name nor a saved PIN flag authenticates a viewer.
struct Portrait {
    slot: u8,
    identity: Identity,
    device: String,
}
impl Portrait {
    fn profile<'a>(&self, data: &'a Data) -> Result<&'a Profile> {
        data.profiles
            .iter()
            .find(|p| {
                p.slot == self.slot
                    && p.identity == self.identity
                    && p.account.as_ref().is_some_and(|a| {
                        a.device == self.device && self.identity.accepts(a)
                    })
            })
            .ok_or_else(|| CHANGED.into())
    }
}

#[derive(Default)]
pub struct AccountPage {
    address: String,
    client: String,
    email: String,
    password: String,
    pin: String,
    custom: bool,
    confirm: bool,
    connecting: bool,
    choice: Option<u8>,
    error: Option<String>,
    directory: Option<Directory>,
    offered: Vec<u8>,
    provider_recipient: Option<u8>,
    discovery: Option<Ticket<Directory>>,
    opening: Option<Ticket<Admission>>,
    renewing: Option<Ticket<Account>>,
    rotated: Option<Account>,
    refresh_failed: bool,
    entry: Option<u8>,
    direct: Option<Portrait>,
}
fn same_login(candidate: &Account, a: &Account) -> bool {
    candidate.device == a.device && candidate.base == a.base && candidate.user == a.user
}
#[test]
fn local_disconnect_covers_linked_logins_only() {
    let mut data = Data::default();
    let mut page = AccountPage::default();
    for (slot, server, user) in [
        (2, "server-a", "owner"),
        (3, "server-a", "owner"),
        (4, "server-b", "owner"),
        (5, "server-a", "other"),
    ] {
        let mut p = Profile::new(slot, "Same name");
        let mut login = Account::default();
        login.base = server.into();
        login.user = user.into();
        login.device = slot.to_string();
        p.identity.managed = true;
        p.identity.server = server.into();
        p.identity.owner = user.into();
        p.identity.remote_index = Some(slot);
        p.account = Some(login);
        p.admitted = true;
        p.replica.enabled = true;
        p.replica.automatic = true;
        p.saved.insert("local-title".into());
        data.profiles.push(p);
    }
    let before = data.clone();
    assert!(page.disconnect(&mut data).is_err());
    assert!(data == before);
    data.active_slot = 2;
    page.disconnect(&mut data).unwrap();
    for (p, old) in data.profiles.iter().zip(&before.profiles) {
        if matches!(p.slot, 2 | 3) {
            assert!(p.account.is_none() && p.needs_pin());
            assert!(!p.replica.enabled && !p.replica.automatic);
            assert!(!std::sync::Arc::ptr_eq(&p.viewer_lifetime, &old.viewer_lifetime));
            assert!(p.saved == old.saved && p.identity == old.identity);
        } else {
            assert!(p == old);
        }
    }
}
fn service_name(url: &str) -> String {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .to_owned()
}
fn heading(ui: &mut Ui, title: &str) {
    let area = slot(ui, 48.);
    describe(ui, area, title, true);
    line(
        ui.painter(),
        area,
        title,
        bold(if area.width() < 390. { 26. } else { 32. }),
        FG,
    );
}
fn input(ui: &mut Ui, id: &str, label: &str, hint: &str, value: &mut String, secret: bool) -> bool {
    let r = slot(ui, 34.);
    describe(ui, r, label, false);
    line(ui.painter(), r, label, medium(15.), FG);
    let r = slot(ui, 60.);
    let response = edit_line(
        ui,
        id,
        rect(r.left(), r.top(), r.width(), 48.),
        value,
        hint,
        false,
        secret,
    );
    name_field(&response, label);
    (response.has_focus() || response.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter))
}
impl AccountPage {
    pub fn resume(&mut self, slot: u8) {
        *self = Self {
            entry: Some(slot),
            connecting: true,
            ..Default::default()
        };
    }
    pub fn open_viewer(&mut self, data: &Data, slot: u8) -> Result<()> {
        let p = data
            .profiles
            .iter()
            .find(|p| p.slot == slot && p.identity.remote_index.is_some())
            .ok_or(CHANGED)?;
        self.resume(slot);
        // Signing in again can mean a different account. In that case the
        // verified server directory always requires a fresh explicit choice.
        if let Some(a) = &p.account {
            if !p.identity.accepts(a) || p.identity.remote_id.is_empty() {
                return Err(CHANGED.into());
            }
            self.direct = Some(Portrait {
                slot,
                identity: p.identity.clone(),
                device: a.device.clone(),
            });
        }
        Ok(())
    }
    fn clear_form(&mut self) {
        self.pin.clear();
        self.password.clear();
        self.email.clear();
        self.address.clear();
        self.client.clear();
    }
    fn leave(&mut self) {
        self.clear_form();
        self.choice = None;
        self.directory = None;
        self.discovery = None;
        self.opening = None;
        self.entry = None;
        self.direct = None;
        self.custom = false;
        self.confirm = false;
        self.connecting = false;
        if !self.refresh_failed {
            self.error = None
        }
    }
    fn remember_rotation(&mut self, store: &mut Store, account: Account) -> Result<()> {
        store.edit(|d| {
            if !d
                .active()
                .account
                .as_ref()
                .is_some_and(|a| same_login(a, &account))
                || d.active().needs_pin()
            {
                return Err("Choose your Kinno profile again.".into());
            }
            for p in &mut d.profiles {
                if p.account.as_ref().is_some_and(|a| same_login(a, &account)) {
                    p.account = Some(account.clone())
                }
            }
            Ok(())
        })?;
        self.rotated = None;
        self.refresh_failed = false;
        self.error = None;
        Ok(())
    }
    pub fn tick(&mut self, ctx: &Context, store: &mut Store, pool: &Pool, page: &Page) {
        if *page != Page::Account {
            self.leave()
        }
        if *page == Page::Profiles || store.data().active().needs_pin() {
            return;
        }
        if let Some(result) = Ticket::take(&mut self.renewing) {
            match result {
                Ok(a) => self.rotated = Some(a),
                Err(e) => {
                    self.error = Some(e);
                    self.refresh_failed = true
                }
            }
        }
        if !self.refresh_failed
            && let Some(a) = self.rotated.clone()
            && let Err(e) = self.remember_rotation(store, a)
        {
            self.error = Some(e);
            self.refresh_failed = true
        }
        if self.renewing.is_some()
            || self.refresh_failed
            || self.connecting
            || self.discovery.is_some()
            || self.directory.is_some()
            || self.opening.is_some()
        {
            return;
        }
        if let Some(a) = store.data().active().account.as_ref() {
            if !a.expires_soon() {
                ctx.request_repaint_after(Duration::from_millis(
                    a.expires
                        .saturating_sub(now())
                        .saturating_sub(59_950)
                        .min(600_000),
                ));
                return;
            }
            let account = a.clone();
            self.renewing = Some(pool.submit(ctx, move |agent, _| account.renew(agent)))
        }
    }
    pub fn back(&mut self) -> bool {
        if self.direct.is_some() {
            self.leave();
            return false;
        }
        if self.confirm {
            self.confirm = false;
            focus::request("disconnect");
            return true;
        }
        if self.opening.take().is_some() || self.discovery.take().is_some() {
            self.error = None;
            self.pin.clear();
            self.password.clear();
            self.return_focus();
            return true;
        }
        if let Some(n) = self.choice.take() {
            self.error = None;
            self.pin.clear();
            focus::request(format!("viewer-{n}"));
            return true;
        }
        if self.directory.take().is_some() {
            self.error = None;
            self.custom = false;
            self.clear_form();
            self.connecting = false;
            focus::request("email");
            return true;
        }
        if self.custom && official_available() {
            self.change_server(false);
            return true;
        }
        self.leave();
        false
    }
    fn return_focus(&self) {
        if self.choice.is_some() {
            focus::request("viewer-pin")
        } else if self.directory.is_some() {
            focus::request("refresh-viewers")
        } else {
            focus::request("email")
        }
    }
    fn change_server(&mut self, custom: bool) {
        self.clear_form();
        self.error = None;
        self.custom = custom;
        focus::request(if custom { "server-url" } else { "email" });
    }
    fn resume_login(&mut self, ui: &Ui, pool: &Pool, a: Account) {
        self.connecting = true;
        self.error = None;
        self.choice = None;
        self.pin.clear();
        self.discovery = Some(pool.submit(ui.ctx(), move |agent, active| {
            Directory::resume(agent, active, a)
        }));
    }
    fn discovered(
        &mut self,
        directory: Directory,
        data: &Data,
        root: &std::path::Path,
    ) -> Result<Option<u8>> {
        self.clear_form();
        self.error = None;
        let mut open = None;
        if let Some(target) = &self.direct {
            let viewer = directory.linked_viewer(target.profile(data)?)?;
            let n = viewer.profile_index;
            directory.check_target(data, n)?;
            if viewer.wait() > 0 {
                return Err("This profile is temporarily locked. Try again later.".into());
            }
            if viewer.pin_enabled {
                self.choice = Some(n);
                focus::request("viewer-pin");
            } else {
                open = Some(n);
            }
        } else {
            focus::request(format!("viewer-{}", directory.profiles[0].profile_index));
            self.offered = directory.pending_discovery(root);
            self.provider_recipient = directory.pending_providers(root, data);
        }
        self.directory = Some(directory);
        Ok(open)
    }
    fn select(&mut self, ui: &Ui, pool: &Pool, n: u8) {
        let Some(directory) = self.directory.clone() else {
            return;
        };
        let pin = std::mem::take(&mut self.pin);
        self.opening = Some(pool.submit(ui.ctx(), move |agent, active| {
            directory.open(agent, active, n, pin)
        }));
        self.error = None;
    }
    fn form(&mut self, ui: &mut Ui, pool: &Pool, short: bool) {
        let custom = self.custom || !official_available();
        if !short {
            heading(
                ui,
                if custom {
                    "Connect to a server"
                } else {
                    "Sign in to Kinno"
                },
            );
            note(
                ui,
                if custom {
                    "Use only a server you trust. It will receive your sign-in details."
                } else {
                    "Choose an existing profile to open your library and continue watching."
                },
                DIM,
            );
        } else if custom {
            note(ui, "Only enter sign-in details on a server you trust.", DIM)
        }
        if custom {
            input(
                ui,
                "server-url",
                "Server address",
                "https://…",
                &mut self.address,
                false,
            );
            input(
                ui,
                "project-key",
                "Public project key",
                "Publishable or anonymous key",
                &mut self.client,
                true,
            );
        }
        if input(
            ui,
            "email",
            "Email",
            "Your account email",
            &mut self.email,
            false,
        ) {
            focus::request("password")
        }
        let enter = input(
            ui,
            "password",
            "Password",
            "Account password",
            &mut self.password,
            true,
        );
        if let Some(err) = &self.error {
            note(ui, err, ERROR)
        }
        ui.add_space(8.);
        let r = slot(ui, 61.);
        if click(
            ui,
            "sign-in",
            rect(r.left(), r.top(), r.width(), 54.),
            "Sign in",
            Icon::Profile,
            true,
            Tone::Primary,
        ) || enter
        {
            if !self.email.trim().contains('@') || self.password.is_empty() {
                self.error = Some("Enter your email and password.".into());
                focus::request(if self.email.trim().contains('@') {
                    "password"
                } else {
                    "email"
                });
                return;
            }
            let service = custom.then(|| (self.address.clone(), self.client.clone()));
            let email = self.email.clone();
            let password = std::mem::take(&mut self.password);
            self.error = None;
            self.connecting = true;
            self.discovery = Some(pool.submit(ui.ctx(), move |agent, active| {
                Directory::login(agent, active, service, &email, &password)
            }));
        }
        if official_available() {
            let r = slot(ui, 49.);
            if !custom {
                let host = service_name(OFFICIAL);
                let host_area = rect(r.left(), r.top(), r.width() - 148., 44.);
                icon(
                    ui.painter(),
                    host_area.left_center() + vec2(12., 0.),
                    16.,
                    DIM,
                    Icon::Lock,
                );
                line(
                    ui.painter(),
                    host_area.shrink2(vec2(25., 0.)),
                    &host,
                    body(14.),
                    DIM,
                );
                describe(ui, host_area, &format!("Kinno server {host}"), false)
            }
            if text_button(
                ui,
                "custom-server",
                rect(r.right() - 148., r.top(), 148., 44.),
                if custom { "Use Kinno" } else { "Other server" },
                Tone::Quiet,
            ) {
                self.change_server(!custom)
            }
        }
    }

    fn picker(&mut self, ui: &mut Ui, pool: &Pool, data: &Data, art: &mut Art) -> bool {
        let Some(d) = self.directory.as_ref() else {
            return false;
        };
        let mut open = None;
        if let Some(n) = self.choice
            && let Some(viewer) = d.profiles.iter().find(|v| v.profile_index == n)
        {
            heading(ui, "Profile PIN");
            note(
                ui,
                &format!("Unlock {} on {}.", viewer.name, service_name(d.host())),
                FG,
            );
            let submit = input(
                ui,
                "viewer-pin",
                "Four-digit PIN",
                "PIN",
                &mut self.pin,
                true,
            );
            self.pin.retain(|c| c.is_ascii_digit());
            self.pin.truncate(4);
            if let Some(e) = &self.error {
                note(ui, e, ERROR)
            }
            let r = slot(ui, 62.);
            if click(
                ui,
                "verify-viewer",
                rect(r.left(), r.top(), r.width(), 54.),
                "Unlock profile",
                Icon::Lock,
                true,
                Tone::Primary,
            ) || submit
            {
                open = Some(n)
            }
            let r = slot(ui, 54.);
            if text_button(
                ui,
                "other-viewer",
                rect(r.left(), r.top(), 176., 46.),
                "Choose another",
                Tone::Neutral,
            ) {
                if self.direct.is_some() {
                    return true;
                }
                self.choice = None;
                self.pin.clear();
                self.error = None;
                focus::request(format!("viewer-{n}"));
            }
        } else {
            use crate::viewers::portraits::{Face, Grid};
            let mut grid = Grid::chooser(ui, d.profiles.len());
            let sync = d.profiles.iter().any(|v| d.previously_enabled(v, data));
            let status = if sync { "Sync on for marked profiles" } else { "Sync off" };
            let mut account = d.email.clone();
            if d.host() != OFFICIAL {
                account.push_str("   ·   ");
                account.push_str(&service_name(d.host()));
            }
            let width = ui.available_width() - 8.;
            let mut caption = format!("{account}   ·   {status}");
            if text_width(ui.painter(), &caption, body(14.)) > width {
                caption = format!("{account}\n{status}");
            }
            let mut job = eframe::egui::text::LayoutJob::simple(caption, body(14.), DIM, width);
            job.halign = Align::Center;
            let galley = ui.painter().layout_job(job);
            ui.add_space(2.);
            let r = slot(ui, galley.size().y + 6.);
            ui.painter().galley(r.center_top(), galley, DIM);
            let status_area = Rect::from_min_max(r.center_top(), r.right_bottom());
            describe(ui, Rect::from_min_max(r.left_top(), r.center_bottom()), &account, false);
            describe(ui, status_area, if sync {
                "Only profiles marked Sync on will sync changes."
            } else {
                "Open a profile to read its library and progress. Sync stays off."
            }, false);
            ui.add_space(if ui.clip_rect().height() < 480. { 14. } else { 26. });
            for (index, v) in d.profiles.iter().enumerate() {
                let duplicate = d
                    .profiles
                    .iter()
                    .filter(|other| other.name.trim().eq_ignore_ascii_case(v.name.trim()))
                    .count()
                    > 1;
                let clicked = grid.face(
                    ui,
                    art,
                    index,
                    &format!("viewer-{}", v.profile_index),
                    Face {
                        name: &v.name,
                        image: d.portrait(v),
                        colour: crate::viewers::colour(v.colour()),
                        primary: v.profile_index == 1,
                        current: d.current(v, data),
                        locked: v.pin_enabled,
                        status: if d.previously_enabled(v, data) {
                            "Sync on"
                        } else if self.provider_recipient == Some(v.profile_index) {
                            "Add-ons ready"
                        } else {
                            ""
                        },
                        discovery: self.offered.contains(&v.profile_index),
                        reference: Some(&v.id[v.id.len().saturating_sub(8)..]),
                        identifier: duplicate.then_some(&v.id[v.id.len().saturating_sub(8)..]),
                    },
                );
                if clicked {
                    self.error = None;
                    if let Err(e) = d.check_target(data, v.profile_index) {
                        self.error = Some(e)
                    } else if v.wait() > 0 {
                        self.error = Some("This profile is locked. Refresh after the wait.".into())
                    } else if v.pin_enabled {
                        self.choice = Some(v.profile_index);
                        self.pin.clear();
                        focus::request("viewer-pin")
                    } else {
                        open = Some(v.profile_index)
                    }
                }
            }
            if let Some(e) = &self.error {
                note(ui, e, ERROR)
            }
        }
        if let Some(slot) = open {
            self.select(ui, pool, slot)
        }
        false
    }
    fn connected(&mut self, ui: &mut Ui, pool: &Pool, p: &Profile, a: &Account) -> bool {
        if self.confirm {
            heading(ui, "Disconnect account?");
            note(
                ui,
                kinno_windows::device_text!("This signs out the linked profiles on this ", ". Sign in again to reopen their local data. Nothing will be deleted on the server."),
                DIM,
            );
            if let Some(e) = &self.error {
                note(ui, e, ERROR)
            }
            let r = slot(ui, 57.);
            if text_button(
                ui,
                "keep-account",
                rect(r.left(), r.top(), 128., 48.),
                "Cancel",
                Tone::Neutral,
            ) {
                self.back();
            }
            return text_button(
                ui,
                "confirm-disconnect",
                rect(r.right() - 156., r.top(), 156., 48.),
                "Disconnect",
                Tone::Danger,
            );
        }
        heading(ui, &p.name);
        note(ui, &service_name(&a.base), FG);
        if let Some(e) = &self.error {
            note(ui, e, ERROR)
        }
        if self.renewing.is_some() {
            note(ui, "Checking your session…", DIM);
            return false;
        }
        if self.rotated.is_some() {
            let r = slot(ui, 58.);
            if text_button(
                ui,
                "retry-store",
                rect(r.left(), r.top(), 150., 48.),
                "Retry save",
                Tone::Primary,
            ) {
                self.refresh_failed = false
            }
            return false;
        }
        let must_login = self.refresh_failed || p.identity.remote_index.is_none();
        if !p.replica.incomplete.clear() {
            note(ui, &p.replica.incomplete.message(), FOCUS);
        }
        note(
            ui,
            if must_login {
                "Sign in again to choose your Kinno profile."
            } else if p.replica.enabled {
                "Library and progress sync is on for this viewer."
            } else {
                kinno_windows::device_text!("Sync is off. Open a profile again to read its latest library and progress. Your changes stay on this ", ".")
            },
            DIM,
        );
        let r = slot(ui, 64.);
        if click(
            ui,
            "account-viewers",
            rect(r.left(), r.top(), r.width(), 54.),
            if must_login {
                "Sign in again"
            } else {
                "Choose a profile"
            },
            Icon::Users,
            true,
            Tone::Primary,
        ) {
            if must_login {
                self.connecting = true;
                self.error = None;
                self.change_server(false)
            } else {
                self.resume_login(ui, pool, a.clone())
            }
        }
        let r = slot(ui, 57.);
        if text_button(
            ui,
            "disconnect",
            rect(r.left(), r.top(), 150., 48.),
            "Disconnect",
            Tone::Neutral,
        ) {
            self.confirm = true;
            focus::request("keep-account")
        }
        false
    }
    fn disconnect(&mut self, d: &mut Data) -> Result<()> {
        let account = d
            .active()
            .account
            .clone()
            .ok_or("This account is already disconnected.")?;
        // A fresh password login issues a different device ID. Rotation stays
        // session-specific, but this confirmation covers all linked viewers
        // for the authenticated account on this PC.
        for p in &mut d.profiles {
            if p.account.as_ref().is_some_and(|a| {
                same_login(a, &account)
                    || (p.identity.accepts(&account) && p.identity.accepts(a))
            }) {
                p.account = None;
                p.replica.enabled = false;
                p.replica.automatic = false;
                p.viewer_lifetime = std::sync::Arc::new(());
                p.admitted = false;
                p.hits.clear();
                p.fetched.clear()
            }
        }
        Ok(())
    }
    fn direct_failure(&mut self, error: String) {
        self.entry = None;
        self.discovery = None;
        self.opening = None;
        self.directory = None;
        self.choice = None;
        self.clear_form();
        self.error = Some(error);
        focus::request("back-to-profiles");
    }
    pub fn show(&mut self, ui: &mut Ui, store: &mut Store, pool: &Pool, art: &mut Art, brand:&kinno_windows::theme::Brand) -> Act {
        // Recheck before starting a read, accepting a PIN or applying a
        // completed admission. Dropping a ticket also cancels its reply.
        if let Some(target) = &self.direct
            && (self.entry.is_some() || self.discovery.is_some() || self.directory.is_some())
            && let Err(e) = target.profile(store.data())
        {
            self.direct_failure(e);
        }
        if let Some(slot) = self.entry.take() {
            if let Some(a) = store
                .data()
                .profiles
                .iter()
                .find(|p| p.slot == slot && p.identity.remote_index.is_some())
                .and_then(|p| p.account.as_ref().filter(|a| p.identity.accepts(a)))
            {
                self.resume_login(ui, pool, a.clone())
            } else {
                self.change_server(false)
            }
        }
        if let Some(result) = Ticket::take(&mut self.discovery) {
            match result.and_then(|dir| self.discovered(dir, store.data(), store.root())) {
                Ok(Some(n)) => self.select(ui, pool, n),
                Ok(None) => {}
                Err(e) if self.direct.is_some() => self.direct_failure(e),
                Err(e) => {
                    self.error = Some(e);
                    self.password.clear();
                    focus::request(if self.email.is_empty() {
                        "email"
                    } else {
                        "password"
                    })
                }
            }
        }
        if let Some(result) = Ticket::take(&mut self.opening) {
            match result.and_then(|admission| store.admit(admission)) {
                Ok(_) => {
                    *self = Self::default();
                    return Act::ViewerReady;
                }
                Err(e) if self.direct.is_some() && self.choice.is_none() => self.direct_failure(e),
                Err(e) => {
                    self.error = Some(e);
                    self.return_focus()
                }
            }
        }
        let b = Bounds::get(ui);
        if self.opening.is_some() || self.discovery.is_some() {
            // Keep the transition independent of form width, scroll and focus.
            let screen = ui.max_rect();
            let scale = (b.w.min(b.h * 1.6) / 800.).clamp(1., 1.55);
            ui.painter().rect_filled(screen, 0, BG);
            brand.loading(ui.painter(), screen.center() + vec2(0., 67. * scale), scale);
            describe(ui, screen, "Loading. Press Escape to go back.", false);
            return Act::Idle;
        }
        let p = store.data().active();
        let connected = p
            .account
            .as_ref()
            .filter(|_| !p.needs_pin() && !self.connecting);
        let failed = self.direct.is_some() && self.directory.is_none();
        if connected.is_some() && focus::waiting_for("email") {
            focus::request("account-viewers")
        }
        let wide = b.w >= 920.;
        let choosing = self.directory.is_some() && self.choice.is_none();
        let b = if choosing { Bounds::media(ui) } else { b };
        if wide && !choosing {
            crate::browse::setup_backdrop(ui.painter(), art, rect(0., 0., b.w, b.h));
            fade(
                ui.painter(),
                rect(0., 0., b.w, b.h),
                BG,
                Color32::from_black_alpha(40),
                false,
            );
        }
        let short = b.h < 540.;
        let title = if short && !failed && self.directory.is_none() && connected.is_none() {
            if self.custom || !official_available() {
                "Other server"
            } else {
                "Sign in to Kinno"
            }
        } else {
            "Kinno account"
        };
        if choosing {
            if click(ui, "back", rect(b.side, 8., 42., 42.), "Back", Icon::Back, false, Tone::Glass) {
                return Act::Back;
            }
            if b.inner() >= 366. {
                brand.paint(ui.painter(), rect(b.side + 48., 12., 100., 34.));
            }
            let switch = rect(b.end - 154., 8., 154., 42.);
            let refresh = rect(switch.left() - 50., switch.top(), 42., 42.);
            if click(ui, "refresh-viewers", refresh, "Refresh", Icon::Retry, false, Tone::Glass) {
                if let Some(dir) = self.directory.take() {
                    self.error = None;
                    self.discovery = Some(pool.submit(ui.ctx(), move |agent, active| dir.refresh(agent, active)));
                }
                return Act::Idle;
            }
            if click(ui, "change-account", switch, "Switch account", Icon::Users, true, Tone::Neutral) {
                self.directory = None;
                self.error = None;
                self.connecting = true;
                self.change_server(false);
                return Act::Idle;
            }
        } else if head(ui, title, None) {
            return Act::Back;
        }
        let width = if choosing {
            b.inner()
        } else {
            b.inner().min(if wide {
                (b.w * 0.46).clamp(420., 535.)
            } else {
                535.
            })
        };
        let x = if wide { b.side } else { (b.w - width) * 0.5 };
        let top = if choosing { 62. } else { 84. };
        let mut disconnect = false;
        let mut back = false;
        let mode = if failed {
            "account-busy"
        } else if self.choice.is_some() {
            "account-pin"
        } else if self.directory.is_some() {
            "account-viewers"
        } else if connected.is_some() {
            "connected"
        } else if self.custom {
            "account-service"
        } else {
            "account-login"
        };
        vertical(
            ui,
            mode,
            rect(x - 4., top, width + 9., (b.h - top - 6.).max(1.)),
            |ui| {
                let wanted = if failed {
                    200.
                } else if self.choice.is_some() {
                    320.
                } else if choosing {
                    b.h
                } else if connected.is_some() {
                    340.
                } else if self.custom || !official_available() {
                    636.
                } else {
                    445.
                };
                ui.add_space(((b.h - top - wanted) * 0.36).clamp(3., 140.));
                if failed {
                    heading(ui, "Couldn’t open profile");
                    if let Some(error) = &self.error {
                        note(ui, error, ERROR);
                    }
                    let r = slot(ui, 56.);
                    back = text_button(
                        ui,
                        "back-to-profiles",
                        rect(r.left(), r.top(), 185., 48.),
                        "Back to profiles",
                        Tone::Primary,
                    );
                    let r = slot(ui, 56.);
                    if text_button(
                        ui,
                        "sign-in-again",
                        rect(r.left(), r.top(), 185., 48.),
                        "Sign in again",
                        Tone::Neutral,
                    ) {
                        self.direct = None;
                        self.change_server(false);
                    }
                } else if self.directory.is_some() {
                    back = self.picker(ui, pool, store.data(), art)
                } else if let Some(a) = connected {
                    disconnect = self.connected(ui, pool, p, a)
                } else {
                    self.form(ui, pool, short)
                }
            },
        );
        if back {
            return Act::Back;
        }
        if disconnect {
            match store.edit(|d| self.disconnect(d)) {
                Ok(()) => {
                    *self = Self::default();
                    return Act::ViewerReady;
                }
                Err(e) => self.error = Some(e),
            }
        }
        Act::Idle
    }
}
