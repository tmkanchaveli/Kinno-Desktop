//! Approval uses the existing per-viewer tracker transaction. A request can
//! outlive the UI and survive a cold launch, but it can be consumed only once.
use super::*;
use kinno_windows::integrations::callback;

#[derive(Default)]
pub(super) struct Browser {
    pub enabled: bool,
    pub waiting: bool,
    pub exchange: bool,
    opening: Option<Ticket<()>>,
}
impl Setup {
    pub fn after_return(&self) -> &'static str {
        if self.busy.is_some() {
            "tracker-cancel"
        } else if self.selected.is_some() {
            "tracker-id"
        } else {
            "back"
        }
    }
    pub fn accept(
        &mut self,
        ctx: &Context,
        store: &mut Store,
        pool: &Pool,
        returned: callback::Return,
    ) -> Result<()> {
        let provider = returned.provider();
        if self.busy.is_some()
            || self.device.is_some()
            || self.review.is_some()
            || !self.entry.is_empty()
            || !self.secret.is_empty()
        {
            return Err("Finish the current tracker action before signing in again.".into());
        }
        let exchange = store.edit(|d| callback::take(d.active_mut(), returned))?;
        *self = Self {
            selected: Some(provider),
            direct: true,
            ..Default::default()
        };
        match exchange {
            Some(job) => {
                self.browser.exchange = true;
                self.busy = Some(pool.submit(ctx, move |agent, alive| job.run(agent, alive)));
                focus::request("tracker-cancel");
            }
            None => {
                self.error = "Sign-in was declined. Your previous settings are unchanged.".into();
                self.browser.enabled = true;
                focus::request(request(provider, &store.data().active().tracking))
            }
        }
        Ok(())
    }
    pub(super) fn browser_tick(&mut self, ctx: &Context, store: &mut Store, p: Provider) {
        if let Some(Err(e)) = Ticket::take(&mut self.browser.opening) {
            self.stop_browser(store, p);
            if self.error.is_empty() {
                self.error = e
            }
        }
        let waiting = callback::pending(store.data().active(), p);
        if waiting {
            ctx.request_repaint_after(Duration::from_secs(1));
            if !self.browser.waiting {
                focus::request("browser-cancel")
            }
        } else if self.browser.waiting {
            self.error = "Sign-in expired. Start again when you’re ready.".into();
            focus::request(request(p, &store.data().active().tracking))
        }
        self.browser.waiting = waiting;
    }
    pub(super) fn start_browser(
        &mut self,
        ctx: &Context,
        pool: &Pool,
        store: &mut Store,
        p: Provider,
    ) {
        self.error.clear();
        self.notice.clear();
        if !crate::platform::owns_callback(
            store.root(),
            if p == AniList { "nuviofork" } else { "nuvio" },
        ) {
            self.error = if p == AniList {
                if cfg!(windows) { "Windows cannot return to this copy of Kinno. Use an access token instead." } else { "macOS cannot return to this copy of Kinno. Use an access token instead." }
            } else {
                if cfg!(windows) { "Windows cannot return to this copy of Kinno. Use a sign-in code instead." } else { "macOS cannot return to this copy of Kinno. Use a sign-in code instead." }
            }
            .into();
            focus::request("browser-mode");
            return;
        }
        let address =
            match store.edit(|d| callback::begin(d.active_mut(), p, &self.entry, &self.secret)) {
                Err(e) => {
                    self.error = e;
                    focus::request(if p == Trakt && !self.entry.trim().is_empty() {
                        "tracker-secret"
                    } else {
                        "tracker-id"
                    });
                    return;
                }
                Ok(a) => a,
            };
        self.entry.clear();
        self.secret.clear();
        self.browser.waiting = true;
        focus::request("browser-cancel");
        if net::isolated() {
            self.browser.opening = Some(pool.submit(ctx, move |_, alive| {
                kinno_windows::tasks::check(alive)?;
                if !address.starts_with(&format!("{}/authorize/", fixture()?)) {
                    return Err("Review sign-in was unavailable.".into());
                }
                let response = net::client(4).get(&address).call().map_err(net::failure)?;
                net::status(response.status().as_u16())
            }));
        } else if let Err(e) = crate::platform::open_https(&address) {
            self.stop_browser(store, p);
            if self.error.is_empty() {
                self.error = e
            }
        }
    }
    pub(super) fn stop_browser(&mut self, store: &mut Store, p: Provider) {
        self.error.clear();
        match store.edit(|d| callback::cancel(d.active_mut(), p)) {
            Ok(()) => {
                self.browser = Browser {
                    enabled: true,
                    ..Default::default()
                };
                self.notice = "Sign-in cancelled.".into();
                self.busy = None;
                self.busy_focus = None;
                focus::request(if self.screen == Screen::Reconnect {
                    "tracker-id"
                } else {
                    request(p, &store.data().active().tracking)
                });
            }
            Err(error) => self.error = error,
        }
    }
    pub(super) fn waiting(&mut self, ui: &mut Ui, store: &mut Store, p: Provider) {
        caption(ui, "Finish in your browser");
        note(
            ui,
            if cfg!(windows) { "Approve access, then allow Windows to open Kinno. This request expires after five minutes. You can leave this page while you wait." } else { "Approve access, then allow macOS to open Kinno. This request expires after five minutes. You can leave this page while you wait." },
            DIM,
        );
        let r = slot(ui, 59.);
        if text_button(
            ui,
            "browser-cancel",
            rect(r.left(), r.top() + 5., r.width().min(182.), 47.),
            "Cancel sign-in",
            Tone::Neutral,
        ) {
            self.stop_browser(store, p)
        }
    }
    pub(super) fn switch_method(&mut self, ui: &mut Ui, p: Provider) {
        if !matches!(p, AniList | Trakt | Simkl) {
            return;
        }
        let label = if !self.browser.enabled {
            "Sign in with a browser"
        } else if p == AniList {
            "Use an access token"
        } else {
            "Use a sign-in code"
        };
        let r = slot(ui, 55.);
        if text_button(
            ui,
            "browser-mode",
            rect(r.left() + 1., r.top(), r.width().min(199.), 46.),
            label,
            Tone::Neutral,
        ) {
            self.browser.enabled = !self.browser.enabled;
            // A personal access token must never be used as an OAuth client ID.
            self.entry.clear();
            self.secret.clear();
            self.error.clear();
            self.notice.clear();
            focus::request("tracker-id")
        }
    }
}
