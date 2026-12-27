//! Device-wide desktop update state. Checking never downloads the installer.
//! Only a separate decision on About can launch the checked setup program.
use crate::{nav::Page, offline, platform, widgets::*};
use eframe::egui::*;
use kinno_windows::{
    focus, net,
    prefs::Key as Pref,
    storage::Store,
    tasks::{Pool, Ticket},
    theme::*,
    updates::{self, Ready, Release, Verified},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const DAY: Duration = Duration::from_secs(86400);
enum Step {
    Idle,
    Checking(Ticket<Option<Release>>, bool),
    Available(Release),
    Downloading(Ticket<Ready>),
    Ready(Ready),
    Verifying(Ticket<Verified>, Ready),
    Current,
    Failed(String),
}

pub struct Update {
    step: Step,
    root: PathBuf,
    scheduled: bool,
    next: Instant,
    busy: bool,
}
impl Update {
    pub fn new(start: &platform::Start) -> Self {
        let root = start.data.clone();
        let scheduled = if net::isolated() {
            std::env::var_os("KINNO_UPDATE_FIXTURE").is_some()
        } else {
            platform::installed(&root)
        };
        let wait = if scheduled {
            root.join("last-update-check")
                .symlink_metadata()
                .ok()
                .filter(|m| m.is_file() && m.len() == 0)
                .and_then(|m| m.modified().ok()?.elapsed().ok())
                .map_or(Duration::ZERO, |age| DAY.saturating_sub(age))
        } else {
            Duration::ZERO
        };
        Self {
            step: Step::Idle,
            root,
            scheduled,
            next: Instant::now() + wait.max(Duration::from_secs(5)),
            busy: false,
        }
    }
    fn check(&mut self, ctx: &Context, pool: &Pool, automatic: bool) {
        self.step = Step::Checking(pool.submit(ctx, updates::check), automatic);
        self.next = Instant::now() + DAY;
    }
    pub fn tick(
        &mut self,
        ctx: &Context,
        pool: &Pool,
        store: &Store,
        page: &Page,
        busy: bool,
    ) -> Option<String> {
        self.busy = busy;
        let auto = Pref::Updates.on(store.data()) && self.scheduled;
        if !auto && matches!(self.step, Step::Checking(_, true)) {
            self.step = Step::Idle;
            self.next = Instant::now();
        }
        if auto
            && !busy
            && *page == Page::Home
            && matches!(self.step, Step::Idle | Step::Current | Step::Failed(_))
        {
            if Instant::now() >= self.next {
                self.check(ctx, pool, true)
            }
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
        }
        let advance = match &mut self.step {
            Step::Checking(job, automatic) => job.poll().map(|result| match result {
                Ok(Some(release)) => Step::Available(release),
                Ok(None) => {
                    // A zero-byte timestamp only. Do not write through existing files.
                    let path = self.root.join("last-update-check");
                    if path
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == 0)
                    {
                        let _ = std::fs::remove_file(&path);
                    }
                    let _ = std::fs::File::create_new(path);
                    Step::Current
                }
                Err(e) => {
                    if *automatic {
                        Step::Idle
                    } else {
                        Step::Failed(e)
                    }
                }
            }),
            Step::Downloading(job) => job.poll().map(|r| r.map_or_else(Step::Failed, Step::Ready)),
            Step::Verifying(_, ready) if busy || *page != Page::About => {
                Some(Step::Ready(ready.clone()))
            }
            Step::Verifying(job, _) => job.poll().map(|result| match result {
                Ok(file) if !net::isolated() && self.scheduled => {
                    #[cfg(target_os = "macos")]
                    {
                        match std::process::Command::new("/usr/bin/open").arg(file.path()).status() {
                            Ok(status) if status.success() => {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                                Step::Idle
                            }
                            _ => Step::Failed("Couldn't open the disk image.".into()),
                        }
                    }
                    #[cfg(windows)]
                    // Burn runs unelevated first and asks Windows for consent itself.
                    // Retain the file and directory locks until CreateProcess returns.
                    match std::process::Command::new(file.path())
                        .arg("/norestart")
                        .spawn()
                    {
                        Ok(_) => {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                            Step::Idle
                        }
                        Err(_) => Step::Failed(
                            "Windows couldn't open setup. Check permission and try again.".into(),
                        ),
                    }
                }
                Ok(_) => {
                    Step::Failed(if cfg!(windows) { "Install updates from the Windows installation of Kinno." } else { "Open Kinno from Applications to install updates." }.into())
                }
                Err(e) => Step::Failed(e),
            }),
            _ => None,
        };
        if let Some(step) = advance {
            let notice = match &step {
                Step::Available(v) if *page == Page::Home && !busy => Some(format!(
                    "Kinno {} is available. Open About to update.",
                    v.version()
                )),
                _ => None,
            };
            if *page == Page::About
                && matches!(
                    self.step,
                    Step::Checking(_, false) | Step::Downloading(_) | Step::Verifying(..)
                )
            {
                focus::request(match &step {
                    Step::Available(_) => "download-update",
                    Step::Ready(v) if !v.review_only() => "install-update",
                    _ => "check-update",
                });
            }
            self.step = step;
            return notice;
        }
        None
    }
    pub fn show(&mut self, ui: &mut Ui, pool: &Pool) {
        match &self.step {
            Step::Checking(..) | Step::Downloading(_) | Step::Verifying(..) => {
                note(
                    ui,
                    match self.step {
                        Step::Checking(..) => "Checking GitHub for updates…",
                        Step::Downloading(_) => if cfg!(windows) { "Downloading and checking the Windows installer…" } else { "Downloading and checking the disk image…" },
                        _ => "Rechecking the installer…",
                    },
                    FG,
                );
                let r = slot(ui, 54.);
                if text_button(
                    ui,
                    "cancel-update",
                    rect(r.left(), r.top(), 122., 42.),
                    "Cancel",
                    Tone::Neutral,
                ) {
                    self.step = Step::Idle;
                    focus::request("check-update");
                }
                return;
            }
            Step::Available(v) => {
                note(
                    ui,
                    &format!(
                        "Kinno {} is available  ·  {}",
                        v.version(),
                        offline::amount(v.size())
                    ),
                    FOCUS,
                );
                let r = slot(ui, 54.);
                if click(
                    ui,
                    "download-update",
                    rect(r.left(), r.top(), 212., 44.),
                    "Download update",
                    Icon::Download,
                    true,
                    Tone::Primary,
                ) {
                    let v = v.clone();
                    let root = self.root.clone();
                    self.step = Step::Downloading(
                        pool.submit(ui.ctx(), move |_, alive| v.download(&root, alive)),
                    );
                    focus::request("cancel-update");
                }
                return;
            }
            Step::Ready(v) if v.review_only() => note(
                ui,
                "Update verified  ·  Review only. Installation is disabled.",
                FG,
            ),
            Step::Ready(_) if !self.scheduled => {
                note(
                    ui,
                    "Update verified. Run setup from the updates folder to install Kinno.",
                    FG,
                );
            }
            Step::Ready(v) => {
                note(
                    ui,
                    &format!(
                        "Kinno {} is ready. {}",
                        v.version(), if cfg!(windows) { "Setup will ask for Windows permission." }
                        else { "Open the disk image and drag Kinno into Applications." }
                    ),
                    FG,
                );
                if self.busy {
                    note(ui, "Finish your downloads before installing.", DIM);
                    return;
                }
                let r = slot(ui, 54.);
                if text_button(
                    ui,
                    "install-update",
                    rect(r.left(), r.top(), 196., 44.),
                    if cfg!(windows) { "Install and close" } else { "Open and close Kinno" },
                    Tone::Primary,
                ) {
                    let ready = v.clone();
                    self.step = Step::Verifying(
                        pool.submit(ui.ctx(), move |_, alive| ready.verify(alive)),
                        v.clone(),
                    );
                    focus::request("cancel-update");
                }
                return;
            }
            Step::Failed(error) => note(ui, error, ERROR),
            Step::Current => note(ui, "Kinno is up to date.", FG),
            Step::Idle => {}
        }
        let r = slot(ui, 60.);
        if click(
            ui,
            "check-update",
            rect(r.left(), r.top() + 4., 214., 44.),
            "Check for updates",
            Icon::Retry,
            true,
            Tone::Neutral,
        ) {
            self.check(ui.ctx(), pool, false);
            focus::request("cancel-update");
        }
    }
}
