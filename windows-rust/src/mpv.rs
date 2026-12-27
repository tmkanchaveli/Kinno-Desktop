//! A session has its own mailbox and detached event stream. Replacing the session
//! disconnects both, so old callbacks cannot affect a new title or another profile.
pub mod chapters;
pub mod dialogue;
#[cfg(windows)]
mod endpoint;
#[cfg(target_os = "macos")]
#[path = "mpv/coreaudio.rs"]
mod endpoint;
mod ffi;
mod startup;
mod style;
mod vod;
use crate::subtitles::{self, Cue, Timeline};
use eframe::{egui, egui_glow};
use ffi::{Api, Core, Notice, Renderer};
use std::{
    cell::RefCell,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
pub use style::SubtitleStyle;

#[derive(Clone)]
pub struct Engine(Arc<Api>);
impl Engine {
    pub fn load(path: &Path) -> Result<Self, String> {
        Api::load(path).map(Self)
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn check_bundle() -> Result<(), String> {
        // Use the actual Kinno option list and ABI. Do not load a media file.
        let engine = Self::bundled()?;
        let options = Options { paused: true, muted: true, network_vod: true, ..Default::default() };
        let mut args = options.arguments()?;
        let resources = crate::macos::libraries::directory()?.with_file_name("Resources");
        args.push(("sub-fonts-dir", resources.to_str().ok_or("Invalid Mac resource folder.")?.into()));
        let core = Core::init(engine.0, &args, None)?;
        if core.get("mpv-version").is_none() { return Err("Missing player version.".into()) }
        Ok(())
    }

    pub fn bundled() -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        return Self::load(&crate::macos::libraries::directory()?.join("libmpv.2.dylib"));
        #[cfg(windows)]
        let exe = std::env::current_exe().map_err(|_| "Can't find Kinno.")?;
        #[cfg(windows)]
        Self::load(&exe.with_file_name("libmpv-2.dll"))
    }
}
#[derive(Default, Clone)]
pub struct Options {
    pub start: f64,
    pub paused: bool,
    pub muted: bool,
    pub decoder: Decoder,
    pub network_vod: bool,
    /// One short-lived companion audio URL for an in-app studio trailer.
    pub trailer_audio: Option<String>,
    pub audio: String,
    pub secondary_audio: String,
    pub subtitles: String,
    pub secondary_subtitles: String,
    pub forced: bool,
    pub strip_sdh: bool,
    pub subtitle_size: u16,
    pub subtitle_pos: u8,
    pub headers: Vec<(String, String)>,
    pub external_subs: Vec<String>,
    /// Optional trusted display metadata keyed by the corresponding
    /// external_subs index. Never expose private addresses in track titles.
    pub external_labels: std::collections::BTreeMap<usize, (String, String)>,
    pub bold: bool,
    pub border: Option<f64>,
    pub resize: String,
    pub style: SubtitleStyle,
    pub font_dir: Option<Arc<crate::font_import::ActiveFont>>,
    pub audio_delay: f64,
    pub delay: f64,
    pub speed: f64,
    pub volume: Option<f64>,
    pub output_delays: Option<std::collections::BTreeMap<String, f64>>,
    pub restore_audio: Option<Track>,
    pub restore_sub: Option<Track>,
}
impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Do not expose the private font path, source headers or subtitle URLs.
        f.debug_struct("Options")
            .field("decoder", &self.decoder)
            .field("custom_font", &self.font_dir.is_some())
            .finish_non_exhaustive()
    }
}
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub enum Decoder {
    Hardware,
    #[default]
    Automatic,
    Software,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub kind: String,
    pub language: String,
    pub label: String,
    pub forced: bool,
    pub external: bool,
}
#[derive(Default, Debug, Clone)]
pub struct Snapshot {
    pub position: f64,
    pub cache_end: f64,
    pub duration: Option<f64>,
    pub paused: bool,
    pub muted: bool,
    pub volume: f64,
    pub speed: f64,
    pub delay: f64,
    pub audio_delay: f64,
    pub audio: Option<i64>,
    pub sub: Option<i64>,
    pub tracks: Arc<[Track]>,
    pub loaded: bool,
    pub playing: bool,
    pub seekable: bool,
    pub eof: bool,
    pub buffering: bool,
    pub seeking: bool,
    pub error: Option<String>,
    pub http_status: Option<u16>,
    pub warning: Option<String>,
    pub codec: String,
    pub decoder: String,
    pub video_size: (u32, u32),
    pub output: Option<String>,
    pub file_audio: Option<i64>,
    pub drops: u64,
    pub ao: String,
    pub version: String,
    pub cue: bool,
    pub style: Arc<std::collections::BTreeMap<String, String>>,
    /// libmpv reports cue boundaries in media milliseconds before sub-delay.
    pub cue_range: Option<Cue>,
    pub provider_sub: Option<i64>,
    pub decoder_drops: u64,
    pub sub_codec: Option<String>,
    pub caption_changes: u64,
    pub caption_error: Option<String>,
    pub text_subs: Arc<[i64]>,
    pub chapters: Arc<[chapters::Chapter]>,
}
// The worker samples position less frequently than the UI paints. Publish
// once per sample so every intervening paint only takes a shared reference.
type SharedSnapshot = Arc<Mutex<Arc<Snapshot>>>;
fn publish(out: &SharedSnapshot, snap: &Snapshot) {
    let next = Arc::new(snap.clone());
    let previous = {
        let mut slot = out.lock().unwrap();
        // A renderer failure is terminal, even if the worker is still polling.
        if slot.error.is_some() {
            return;
        }
        std::mem::replace(&mut *slot, next)
    };
    drop(previous);
}
#[derive(Debug)]
enum Action {
    Dialogue(dialogue::Request),
    Set(&'static str, String),
    Seek(f64),
    Sub(String),
    Text(String, String, String, Option<Timeline>),
    Close,
    Render,
}
#[derive(Default)]
struct Flags {
    pending: std::sync::atomic::AtomicBool,
    closed: std::sync::atomic::AtomicBool,
}
impl Flags {
    fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}
struct Wake {
    tx: mpsc::Sender<Action>,
    flags: Arc<Flags>,
}
impl Wake {
    fn notify(&self) {
        if !self.flags.closed() && !self.flags.pending.swap(true, Ordering::AcqRel) {
            let _ = self.tx.send(Action::Render);
        }
    }
}
static GENERATION: AtomicU64 = AtomicU64::new(1);
// Teardown may wait on a network demuxer. The UI frees the GL renderer first,
// then transfers the worker's join handle to a UI-owned retirement list.
thread_local! {static RETIRED:RefCell<Vec<thread::JoinHandle<()>>>=const{RefCell::new(Vec::new())};}
pub fn retiring() -> bool {
    RETIRED.with_borrow(|jobs| !jobs.is_empty())
}
pub fn reap(all: bool) {
    RETIRED.with_borrow_mut(|jobs| {
        for i in (0..jobs.len()).rev() {
            if all || jobs[i].is_finished() {
                let _ = jobs.swap_remove(i).join();
            }
        }
    });
}
thread_local! {static SURFACE:RefCell<Option<(u64,Renderer)>>=const{RefCell::new(None)};}
pub struct Session {
    generation: u64,
    tx: mpsc::Sender<Action>,
    state: SharedSnapshot,
    worker: Option<thread::JoinHandle<()>>,
    paints: Arc<AtomicU64>,
    updates: Arc<AtomicU64>,
    flags: Arc<Flags>,
    // Renderer belongs to this thread only, including when the session is dropped.
    _local: std::marker::PhantomData<std::rc::Rc<()>>,
}
fn yn(b: bool) -> String {
    if b { "yes" } else { "no" }.into()
}
impl Options {
    fn arguments(&self) -> Result<Vec<(&'static str, String)>, String> {
        let opts = self;
        let mut options = vec![
            ("config", "no".into()),
            ("load-scripts", "no".into()),
            ("input-default-bindings", "no".into()),
            ("input-vo-keyboard", "no".into()),
            ("osc", "no".into()),
            ("terminal", "no".into()),
            ("ytdl", "no".into()),
            ("screenshot-template", "".into()),
            ("save-position-on-quit", "no".into()),
            ("resume-playback", "no".into()),
            ("sub-auto", "no".into()),
            ("audio-file-auto", "no".into()),
            ("osd-level", "0".into()),
            ("vo", "libmpv".into()),
            ("network-timeout", "10".into()),
            ("idle", "yes".into()),
            ("keep-open", "no".into()),
            (
                "hwdec",
                match opts.decoder {
                    Decoder::Software => "no",
                    _ => "auto-copy",
                }
                .into(),
            ),
            ("pause", yn(opts.paused)),
            ("mute", yn(opts.muted)),
            ("sub-filter-sdh", yn(opts.strip_sdh)),
            ("sub-pos", opts.subtitle_pos.min(100).to_string()),
            ("sub-bold", yn(opts.bold)),
            (
                "sub-outline-size",
                opts.border.unwrap_or(2.).clamp(0., 10.).to_string(),
            ),
            ("audio-delay", opts.audio_delay.to_string()),
            ("sub-delay", opts.delay.to_string()),
            (
                "speed",
                if opts.speed > 0. {
                    opts.speed.clamp(0.25, 4.)
                } else {
                    1.
                }
                .to_string(),
            ),
            ("volume-max", "200".into()),
            (
                "volume",
                opts.volume.unwrap_or(100.).clamp(0., 200.).to_string(),
            ),
            (
                "panscan",
                if opts.resize == "Fill" { "1" } else { "0" }.into(),
            ),
            (
                "video-zoom",
                if opts.resize == "Zoom" { "0.2" } else { "0" }.into(),
            ),
            ("keepaspect", yn(opts.resize != "Stretch")),
            (
                "sub-font-size",
                opts.subtitle_size.clamp(12, 96).to_string(),
            ),
            ("sub-ass-override", "no".into()),
        ];
        if let Some(audio) = &opts.trailer_audio {
            if audio.contains([';', '\n', '\r', '\0']) {
                return Err("The trailer has an invalid audio track.".into());
            }
            options.push(("audio-files", audio.clone()));
        }
        if opts.network_vod {
            // Keep the full forward byte allowance. Rewind has a separate
            // ceiling, adjusted once if the loaded file warrants it.
            options.push(("cache-secs", "30".into()));
            options.push(("demuxer-donate-buffer", "no".into()));
        }
        if let Some(font) = &opts.font_dir {
            let dir = font
                .dir()
                .to_str()
                .ok_or("Can't read the subtitle font path.")?;
            options.push(("sub-fonts-dir", dir.into()));
        }
        opts.style.apply(&mut options);
        if opts.decoder == Decoder::Hardware {
            options.push(("vd-lavc-software-fallback", "no".into()))
        }
        if opts.start > 0. && opts.start.is_finite() {
            options.push(("start", format!("{:.3}", opts.start)))
        }
        if !opts.headers.is_empty() {
            let mut list = vec![];
            for (name, value) in &opts.headers {
                if name.is_empty()
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || value.contains(['\r', '\n', '\0'])
                    || matches!(
                        name.to_ascii_lowercase().as_str(),
                        "host" | "connection" | "content-length" | "transfer-encoding"
                    )
                {
                    return Err("The provider supplied an invalid header.".into());
                }
                list.push(format!(
                    "{name}: {}",
                    value.replace('\\', "\\\\").replace(',', "\\,")
                ));
            }
            options.push(("http-header-fields", list.join(",")));
        }
        Ok(options)
    }
}
impl Session {
    pub fn open(
        ctx: &egui::Context,
        engine: &Engine,
        source: String,
        mut opts: Options,
    ) -> Result<Self, String> {
        if source.is_empty() || source.contains('\0') {
            return Err("Choose a playable source.".into());
        }
        if SURFACE.with(|cell| cell.borrow().is_some()) {
            return Err("Close the previous video first.".into());
        }
        let core = Core::init(engine.0.clone(), &opts.arguments()?, opts.font_dir.take())?;
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        let flags = Arc::new(Flags::default());
        let render = Renderer::new(
            core.clone(),
            Wake {
                tx: tx.clone(),
                flags: flags.clone(),
            },
        )?;
        let signal = ctx.clone();
        let state = Arc::new(Mutex::new(Arc::new(Snapshot {
            position: opts.start,
            paused: opts.paused,
            muted: opts.muted,
            ..Snapshot::default()
        })));
        let mirror = state.clone();
        let worker_flags = flags.clone();
        let worker = thread::Builder::new()
            .name(format!("video-{generation}"))
            .spawn(move || drive(core, source, opts, rx, mirror, signal, worker_flags))
            .map_err(|_| "Can't start the video worker.")?;
        SURFACE.with(|cell| cell.replace(Some((generation, render))));
        Ok(Self {
            generation,
            tx,
            state,
            worker: Some(worker),
            flags,
            paints: Default::default(),
            updates: Default::default(),
            _local: Default::default(),
        })
    }
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.state.lock().unwrap().clone()
    }
    pub fn frame_count(&self) -> u64 {
        self.paints.load(Ordering::Relaxed)
    }
    /// Distinguish mpv render update flags from UI redraws. A flag may
    /// include a subtitle redraw and does not prove a new frame was visible.
    pub fn render_updates(&self) -> u64 {
        self.updates.load(Ordering::Relaxed)
    }
    pub fn property(&self, key: &'static str, val: impl ToString) {
        let _ = self.tx.send(Action::Set(key, val.to_string()));
    }
    pub fn pause(&self, b: bool) {
        self.property("pause", yn(b))
    }
    pub fn seek(&self, time: f64) {
        if time.is_finite() {
            let _ = self.tx.send(Action::Seek(time.max(0.)));
        }
    }
    pub fn add_caption_text(&self, body: String, title: String, lang: String) {
        let _ = self.tx.send(Action::Text(body, title, lang, None));
    }
    pub fn add_caption_aligned(
        &self,
        body: String,
        title: String,
        lang: String,
        timeline: Timeline,
    ) {
        let _ = self
            .tx
            .send(Action::Text(body, title, lang, Some(timeline)));
    }
    pub fn add_subtitle(&self, file: String) {
        let _ = self.tx.send(Action::Sub(file));
    }
    pub fn paint(&self, ui: &egui::Ui) {
        self.paint_region(ui, ui.ctx().viewport_rect().size())
    }
    /// The destination starts at OpenGL's lower left. Reducing the logical
    /// render area leaves a native side or top panel without scaling an image
    /// of the player. mpv lays out tracks at the new decoded picture bounds.
    pub fn paint_region(&self, ui: &egui::Ui, size: egui::Vec2) {
        let id = self.generation;
        let state = self.state.clone();
        let paints = self.paints.clone();
        let updates = self.updates.clone();
        ui.painter().add(egui::PaintCallback {
            rect: ui.ctx().viewport_rect(),
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                SURFACE.with(|cell| {
                    let slot = cell.borrow();
                    if let Some((owner, render)) = &*slot
                        && *owner == id
                    {
                        let [w, h] = info.screen_size_px;
                        let width = w.min((size.x * info.pixels_per_point).round() as u32);
                        let height = h.min((size.y * info.pixels_per_point).round() as u32);
                        match render.paint(painter.gl(), width as i32, height as i32) {
                            Ok(new) => {
                                if width > 0 && height > 0 {
                                    paints.fetch_add(1, Ordering::Relaxed);
                                    if new {
                                        updates.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                            Err(e) => Arc::make_mut(&mut *state.lock().unwrap()).error = Some(e),
                        }
                    }
                });
            })),
        });
    }
    fn finish(&mut self) {
        if let Some(worker) = self.worker.take() {
            SURFACE.with(|cell| {
                let mut s = cell.borrow_mut();
                if s.as_ref().is_some_and(|(id, _)| *id == self.generation) {
                    s.take();
                }
            });
            // No mpv client call is made under the UI lock. Detach only after render
            // destruction. The worker owns the last client and reports no more UI events.
            // Close also bypasses queued seeks and slow sidecar additions.
            self.flags.closed.store(true, Ordering::Release);
            let _ = self.tx.send(Action::Close);
            RETIRED.with_borrow_mut(|jobs| jobs.push(worker));
            reap(false);
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.finish()
    }
}
fn refresh_tracks(core: &Core, snap: &mut Snapshot) {
    let count = number(core, "track-list/count").min(512.) as usize;
    let mut text_subs = Vec::new();
    snap.tracks = (0..count)
        .filter_map(|i| {
            let get = |p: &str| core.get(&format!("track-list/{i}/{p}"));
            let kind = get("type")?;
            if !matches!(kind.as_str(), "audio" | "sub") {
                return None;
            }
            let id = get("id")?.parse().ok()?;
            let external = get("external").as_deref() == Some("yes");
            if kind == "sub"
                && !external
                && matches!(
                    get("codec").as_deref(),
                    Some("subrip" | "srt" | "ass" | "ssa" | "webvtt" | "mov_text" | "tx3g")
                )
            {
                text_subs.push(id);
            }
            Some(Track {
                id,
                language: get("lang").unwrap_or_default(),
                // libmpv can put the full remote path in an external audio title.
                label: if external && kind == "audio" {
                    String::new()
                } else {
                    get("title").unwrap_or_default()
                },
                kind,
                forced: get("forced").as_deref() == Some("yes"),
                external,
            })
        })
        .collect();
    snap.text_subs = text_subs.into();
}
pub fn language(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    match lower.split(['-', '_']).next().unwrap_or("") {
        "eng" => "en",
        "spa" => "es",
        "fre" | "fra" => "fr",
        "deu" | "ger" => "de",
        "ita" => "it",
        "rus" => "ru",
        "geo" | "kat" => "ka",
        "jpn" => "ja",
        "kor" => "ko",
        "chi" | "zho" => "zh",
        "por" => "pt",
        "ara" => "ar",
        "dut" | "nld" => "nl",
        "tur" => "tr",
        "hin" => "hi",
        "pol" => "pl",
        "ukr" => "uk",
        "swe" => "sv",
        "ell" | "gre" => "el",
        "heb" => "he",
        "ces" | "cze" => "cs",
        "ron" | "rum" => "ro",
        "dan" => "da",
        x => x,
    }
    .into()
}
fn restore(tracks: &[Track], requested: &Option<Track>) -> Option<i64> {
    let old = requested.as_ref()?;
    let matches_language =
        |t: &&Track| old.language.is_empty() || language(&old.language) == language(&t.language);
    let pool = || {
        tracks
            .iter()
            .filter(|t| t.kind == old.kind && t.external == old.external && t.forced == old.forced)
            .filter(matches_language)
    };
    let label = |t: &&Track| !old.label.is_empty() && old.label.eq_ignore_ascii_case(&t.label);
    pool()
        .find(|t| t.id == old.id && (old.label.is_empty() || label(t)))
        .or_else(|| pool().find(label))
        .or_else(|| pool().find(|t| t.id == old.id && !old.language.is_empty()))
        .or_else(|| pool().find(|_| !old.language.is_empty()))
        .map(|t| t.id)
}
pub fn preferred(
    tracks: &[Track],
    kind: &str,
    primary: &str,
    secondary: &str,
    forced: bool,
) -> Option<i64> {
    let candidates = || tracks.iter().filter(|t| t.kind == kind);
    // Keep a saved second language dormant when its Settings control is
    // unavailable. Off still allows the separate forced-caption preference.
    if primary == "default" || (matches!(primary, "" | "none") && !forced) {
        return None;
    }
    if primary == "forced" || matches!(primary, "" | "none") {
        return candidates().find(|t| t.forced).map(|t| t.id);
    }
    for pref in [primary, secondary] {
        if matches!(pref, "" | "none" | "default" | "original" | "device") {
            continue;
        }
        let exact = |t: &&Track| t.language.eq_ignore_ascii_case(pref);
        if let Some(t) = candidates()
            .find(exact)
            .or_else(|| candidates().find(|t| language(&t.language) == language(pref)))
        {
            return Some(t.id);
        }
    }
    if forced {
        return candidates().find(|t| t.forced).map(|t| t.id);
    }
    None
}
fn number(core: &Core, s: &str) -> f64 {
    core.get(s)
        .and_then(|x| x.parse::<f64>().ok())
        .filter(|x| x.is_finite())
        .unwrap_or(0.)
}
fn flag(core: &Core, s: &str) -> bool {
    core.get(s).as_deref() == Some("yes")
}
// A PGS display set may only have a start timestamp. For these local
// tracks seek far enough back to recover an active bitmap. Keep the normal
// seek path for text tracks, Off, network media and network shares.
fn pgs_preroll(source: &str) -> impl Fn(Option<&str>) -> bool + '_ {
    // Check the volume once per stream, only if a bitmap track is selected.
    let local = std::cell::LazyCell::new(move || {
        let path = Path::new(source);
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            path.is_absolute() && matches!(path.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        }
        #[cfg(target_os = "macos")]
        {
            crate::macos::open_local(path, false).is_ok()
        }
    });
    move |codec| codec == Some("hdmv_pgs_subtitle") && *local
}
fn current_cue(core: &Core) -> Option<Cue> {
    let stamp = |key: &str| {
        let seconds = core.get(key)?.parse::<f64>().ok()?;
        (seconds.is_finite() && seconds >= 0.).then(|| (seconds * 1000.).round() as i64)
    };
    let cue = Cue {
        start: stamp("sub-start")?,
        end: stamp("sub-end")?,
    };
    (cue.end > cue.start).then_some(cue)
}
fn attach_text(
    core: &Core,
    snap: &mut Snapshot,
    body: String,
    title: &str,
    lang: &str,
    timing: Option<Timeline>,
) -> Result<(), String> {
    if body.trim().is_empty() {
        return Err("The subtitle is empty.".into());
    }
    let text = match timing {
        Some(t) => subtitles::retime(&body, &t).ok_or("This subtitle could not be retimed.")?,
        None => body,
    };
    let label = if title.trim().is_empty() {
        "Subtitles"
    } else {
        title
    };
    core.command(&[
        "sub-add",
        &format!("memory://{text}"),
        "select",
        label,
        lang,
    ])?;
    let current = core
        .get("sid")
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or("The subtitle was not selected.")?;
    // Retiming or replacing an online caption should leave one owned memory
    // track. Keep the previous choice until libmpv has accepted the new one.
    if let Some(previous) = snap.provider_sub.replace(current)
        && previous != current
    {
        core.command(&["sub-remove", &previous.to_string()])?;
    }
    refresh_tracks(core, snap);
    Ok(())
}
fn drive(
    core: Arc<Core>,
    source: String,
    opts: Options,
    rx: mpsc::Receiver<Action>,
    out: SharedSnapshot,
    signal: egui::Context,
    flags: Arc<Flags>,
) {
    if flags.closed() {
        return;
    }
    let mut snap = (**out.lock().unwrap()).clone();
    let mut status = None;
    let observe_http = source.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    if observe_http {
        core.startup_warnings(true);
    }
    if let Err(e) = core.command(&["loadfile", &source, "replace"]) {
        snap.error = Some(e)
    }
    snap.version = core.get("mpv-version").unwrap_or_default();
    snap.style = Arc::new(style::observed(&core));
    let mut last = Instant::now();
    let mut last_details = last;
    let mut dirty = true;
    let mut pending_preferences = true;
    let mut output_pending = true;
    let wants_preroll = pgs_preroll(&source);
    let mut preroll = false;
    let mut output_delays = opts.output_delays;
    let mut chapters = chapters::Reader::default();
    let mut dialogue = dialogue::Monitor::default();
    while !flags.closed() {
        let resting =
            snap.loaded && snap.playing && snap.paused && !snap.seeking && !snap.buffering;
        match rx.recv_timeout(Duration::from_millis(if resting { 200 } else { 50 })) {
            Ok(Action::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(Action::Render) => {
                flags.pending.store(false, Ordering::Release);
                signal.request_repaint();
            }
            Ok(action) => {
                let result = match action {
                    Action::Dialogue(request) => dialogue.start(&core, request),
                    Action::Set(key, value) => {
                        if key == "aid" {
                            dialogue.cancel(&core);
                        }
                        let result = core.set(key, &value);
                        if result.is_ok()
                            && snap.style.contains_key(key)
                            && let Some(readback) = core.get(key)
                        {
                            Arc::make_mut(&mut snap.style).insert(key.to_string(), readback);
                        }
                        if result.is_ok()
                            && key == "audio-delay"
                            && let Some(device) = &snap.output
                            && let Some(map) = &mut output_delays
                            && let Ok(v) = value.parse::<f64>()
                        {
                            map.insert(device.clone(), v);
                        }
                        result
                    }
                    Action::Seek(t) => {
                        dialogue.cancel(&core);
                        core.command(&["seek", &format!("{t:.3}"), "absolute+exact"])
                    }
                    Action::Text(body, title, lang, timing) => {
                        let result = attach_text(&core, &mut snap, body, &title, &lang, timing);
                        snap.caption_changes = snap.caption_changes.wrapping_add(1);
                        snap.caption_error = result.as_ref().err().cloned();
                        result
                    }
                    Action::Sub(path) => core
                        .command(&["sub-add", &path, "select"])
                        .map(|_| refresh_tracks(&core, &mut snap)),
                    Action::Close | Action::Render => unreachable!(),
                };
                snap.warning = result.err();
                dirty = true;
            }
        }
        if flags.closed() {
            break;
        }
        let mut failed = None;
        for _ in 0..64 {
            let Some(notice) = core.next() else { break };
            match notice {
                Notice::Http(code) => {
                    if !snap.loaded {
                        status = Some(code)
                    }
                }
                Notice::Loaded => {
                    // External captions and later segments are separate
                    // requests and must never trigger a media-open retry.
                    if observe_http {
                        core.startup_warnings(false);
                        status = None;
                    }
                    if !snap.loaded
                        && opts.network_vod
                        && let Some(bytes) = vod::rewind_target(|key| {
                            (!flags.closed()).then(|| core.get(key)).flatten()
                        })
                        && !flags.closed()
                    {
                        // An unsupported runtime change leaves the original budget in use.
                        let _ = core.set(vod::BACK, &bytes.to_string());
                    }
                    snap.loaded = true;
                    for (index, file) in opts.external_subs.iter().enumerate() {
                        if flags.closed() {
                            return;
                        }
                        let lang = std::path::Path::new(file)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(|stem| stem.rsplit_once('.'))
                            .map(|(_, lang)| lang)
                            .filter(|lang| {
                                (2..=3).contains(&lang.len())
                                    && lang.bytes().all(|b| b.is_ascii_alphabetic())
                            });
                        let result = match opts.external_labels.get(&index) {
                            Some((label, code)) if !code.is_empty() => {
                                core.command(&["sub-add", file, "auto", label, code])
                            }
                            Some((label, _)) => core.command(&["sub-add", file, "auto", label]),
                            None => match lang {
                                Some(code) => core.command(&["sub-add", file, "auto", "", code]),
                                None => core.command(&["sub-add", file, "auto"]),
                            },
                        };
                        if let Err(e) = result {
                            snap.warning = Some(e)
                        }
                    }
                    refresh_tracks(&core, &mut snap);
                    if pending_preferences {
                        snap.file_audio = core.get("aid").and_then(|v| v.parse().ok());
                        if let Some(id) = restore(&snap.tracks, &opts.restore_audio).or_else(|| {
                            preferred(
                                &snap.tracks,
                                "audio",
                                &opts.audio,
                                &opts.secondary_audio,
                                false,
                            )
                        }) && let Err(e) = core.set("aid", &id.to_string())
                        {
                            snap.warning = Some(e)
                        }
                        let sub = restore(&snap.tracks, &opts.restore_sub).or_else(|| {
                            preferred(
                                &snap.tracks,
                                "sub",
                                &opts.subtitles,
                                &opts.secondary_subtitles,
                                opts.forced,
                            )
                        });
                        if let Err(e) = core.set(
                            "sid",
                            &sub.map(|id| id.to_string()).unwrap_or_else(|| "no".into()),
                        ) {
                            snap.warning = Some(e)
                        }
                        pending_preferences = false;
                    }
                    dirty = true;
                }
                Notice::Playing => {
                    snap.playing = true;
                    dirty = true;
                }
                Notice::AudioOutput => {
                    output_pending = true;
                    dirty = true;
                }
                Notice::Changed => {
                    if snap.loaded {
                        refresh_tracks(&core, &mut snap)
                    }
                    dirty = true;
                }
                Notice::Finished => {
                    snap.eof = true;
                    dirty = true;
                }
                Notice::Failure(code) => {
                    failed = Some(code);
                }
                Notice::Stop | Notice::Overflow => {
                    if !snap.eof && snap.error.is_none() {
                        snap.error =
                            Some("Playback was interrupted. Try this source again.".into());
                        dirty = true;
                    }
                }
                Notice::Other => {}
            }
        }
        // mpv prioritizes END_FILE over pending log messages. Finish draining
        // this bounded batch before publishing the immutable terminal error.
        if let Some(code) = failed {
            snap.http_status = status;
            snap.error = Some(startup::message(code, status));
            dirty = true;
        }
        // Playback position and buffering change frequently. Track, output and
        // preference state refresh on commands/events with a slower fallback.
        let details = dirty || last_details.elapsed() >= Duration::from_secs(1);
        if details || (!resting && last.elapsed() >= Duration::from_millis(65)) {
            if snap.loaded && !snap.eof && snap.error.is_none() {
                if let Some(t) = core
                    .get("time-pos")
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|x| x.is_finite())
                {
                    snap.position = t.max(0.)
                }
                if output_pending && let Some(map) = &output_delays {
                    let backend = core.get("current-ao").unwrap_or_default();
                    if !backend.is_empty() {
                        output_pending = false;
                        let output = if backend == endpoint::BACKEND {
                            endpoint::key()
                        } else {
                            None
                        };
                        if snap.output != output {
                            let delay = output
                                .as_ref()
                                .and_then(|id| map.get(id))
                                .copied()
                                .unwrap_or(0.);
                            if let Err(e) = core.set("audio-delay", &delay.to_string()) {
                                snap.warning = Some(e)
                            } else {
                                snap.output = output;
                                snap.audio_delay = number(&core, "audio-delay");
                            }
                        }
                    }
                }
                if details {
                    if let Some(list) =
                        chapters.poll(|key| (!flags.closed()).then(|| core.get(key)).flatten())
                    {
                        snap.chapters = list;
                        dirty = true;
                    }
                    let duration = number(&core, "duration");
                    if duration > 0. {
                        snap.duration = Some(duration)
                    }
                    snap.paused = flag(&core, "pause");
                    snap.muted = flag(&core, "mute");
                    snap.volume = number(&core, "volume");
                    snap.speed = number(&core, "speed");
                    snap.audio = core.get("aid").and_then(|s| s.parse().ok());
                    snap.sub = core.get("sid").and_then(|s| s.parse().ok());
                    snap.sub_codec = snap.sub.and_then(|_| core.get("current-tracks/sub/codec"));
                    let want_preroll = wants_preroll(snap.sub_codec.as_deref());
                    if want_preroll != preroll {
                        match core.set(
                            "hr-seek-demuxer-offset",
                            if want_preroll { "8" } else { "0" },
                        ) {
                            Ok(()) => preroll = want_preroll,
                            Err(e) => snap.warning = Some(e),
                        }
                    }
                    snap.delay = number(&core, "sub-delay");
                    snap.audio_delay = number(&core, "audio-delay");
                    snap.seekable = flag(&core, "seekable") && !flag(&core, "partially-seekable");
                    snap.drops = number(&core, "frame-drop-count") as u64;
                    snap.decoder_drops = number(&core, "decoder-frame-drop-count") as u64;
                }
                snap.buffering = flag(&core, "paused-for-cache");
                snap.seeking = flag(&core, "seeking");
                snap.cache_end = number(&core, "demuxer-cache-time");
                snap.cue =
                    snap.sub.is_some() && core.get("sub-text").is_some_and(|v| !v.is_empty());
                snap.cue_range = if snap.cue { current_cue(&core) } else { None };
                if dirty || snap.video_size.0 == 0 {
                    snap.codec = core.get("video-format").unwrap_or_default();
                    snap.decoder = core.get("hwdec-current").unwrap_or_default();
                    snap.ao = core.get("current-ao").unwrap_or_default();
                    snap.video_size = (
                        number(&core, "width") as u32,
                        number(&core, "height") as u32,
                    );
                }
            }
            if dialogue.poll(&core, &snap) {
                dirty = true;
            }
            if details {
                last_details = Instant::now();
            }
            publish(&out, &snap);
            if dirty {
                signal.request_repaint();
            }
            dirty = false;
            last = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paints_share_one_snapshot_until_the_next_sample_and_keep_terminal_errors() {
        let session = Session {
            generation: 0,
            tx: mpsc::channel().0,
            state: SharedSnapshot::default(),
            worker: None,
            flags: Default::default(),
            paints: Default::default(),
            updates: Default::default(),
            _local: Default::default(),
        };
        let mut sample = Snapshot {
            position: 12.,
            codec: "h264".into(),
            decoder: "fixture".into(),
            ao: "null".into(),
            version: "fixture".into(),
            ..Default::default()
        };
        publish(&session.state, &sample);
        let first = session.snapshot();
        for _ in 0..120 {
            assert!(Arc::ptr_eq(&first, &session.snapshot()));
        }
        sample.position = 12.083;
        publish(&session.state, &sample);
        let next = session.snapshot();
        assert_eq!(first.position, 12.);
        assert_eq!(next.position, 12.083);
        assert_eq!(Arc::strong_count(&first), 1);
        Arc::make_mut(&mut *session.state.lock().unwrap()).error = Some("render".into());
        publish(&session.state, &sample);
        assert!(next.error.is_none());
        assert_eq!(session.snapshot().error.as_deref(), Some("render"));
    }

    #[test]
    fn custom_face_is_scoped_to_the_session_and_preserves_ass() {
        use crate::{font_import, model::Profile};
        fn worker_safe<T: Send + Sync>() {}
        worker_safe::<font_import::ActiveFont>();
        let root = tempfile::tempdir().unwrap();
        let mut profile = Profile::new(1, "Test");
        let mut batch = font_import::Batch::new(root.path());
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Inter-Regular.ttf");
        let item = batch.add(&mut profile, &input).unwrap();
        batch.publish().unwrap();
        batch.finish();
        let face = font_import::activate(root.path(), &profile, &item.id).unwrap();
        let dir = face.dir().to_owned();
        let mut options = Options::default();
        assert!(
            !options
                .arguments()
                .unwrap()
                .iter()
                .any(|(k, _)| *k == "sub-fonts-dir")
        );
        options.style.font = face.family.clone();
        options.font_dir = Some(Arc::new(face));
        let args: std::collections::BTreeMap<_, _> =
            options.arguments().unwrap().into_iter().collect();
        assert_eq!(args["sub-fonts-dir"], dir.to_str().unwrap());
        assert_eq!(args["sub-font"], "Inter");
        assert_eq!(args["sub-ass-override"], "no");
        let lease = options.font_dir.take();
        drop(options);
        assert!(dir.join("face.ttf").is_file());
        drop(lease);
        assert!(!dir.exists());
    }
    #[test]
    fn preroll_only_for_active_local_pgs() {
        let pgs = Some("hdmv_pgs_subtitle");
        #[cfg(windows)]
        let movie = r"D:\Library\Movie.mkv";
        #[cfg(target_os = "macos")]
        let dir = tempfile::tempdir().unwrap();
        #[cfg(target_os = "macos")]
        let path = dir.path().canonicalize().unwrap().join("Movie.mkv");
        #[cfg(target_os = "macos")]
        let movie = {
            std::fs::write(&path, b"media").unwrap();
            let link = path.with_extension("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(!pgs_preroll(link.to_str().unwrap())(pgs));
            path.to_str().unwrap()
        };
        let active = pgs_preroll(movie);
        assert!(active(pgs));
        for codec in [None, Some("ass"), Some("subrip"), Some("webvtt")] {
            assert!(!active(codec))
        }
        for source in [
            r"\\media\video.mkv",
            "https://example.org/clip",
            "http://127.0.0.1:9000/clip",
        ] {
            assert!(!pgs_preroll(source)(pgs))
        }
    }
    #[test]
    fn language_and_forced() {
        let tracks = [
            Track {
                id: 1,
                kind: "sub".into(),
                language: "eng".into(),
                forced: false,
                label: String::new(),
                external: false,
            },
            Track {
                id: 2,
                kind: "sub".into(),
                language: "spa".into(),
                forced: true,
                label: String::new(),
                external: true,
            },
        ];
        assert_eq!(preferred(&tracks, "sub", "en-US", "", false), Some(1));
        assert_eq!(preferred(&tracks, "sub", "ka", "es", false), Some(2));
        assert_eq!(preferred(&tracks, "sub", "none", "es", false), None);
        assert_eq!(preferred(&tracks, "sub", "forced", "", false), Some(2));
    }
    #[test]
    fn dormant_fallback_never_overrides_off_or_file_default() {
        let track = |kind: &str, id, lang: &str, forced| Track {
            kind: kind.to_owned(),
            id,
            language: lang.to_owned(),
            label: String::new(),
            external: false,
            forced,
        };
        let tracks = [
            track("audio", 1, "eng", false),
            track("audio", 2, "spa", false),
            track("sub", 1, "eng", false),
            track("sub", 2, "spa", false),
            track("sub", 3, "ita", true),
        ];
        assert_eq!(preferred(&tracks, "audio", "default", "es", false), None);
        assert_eq!(preferred(&tracks, "sub", "none", "es", true), Some(3));
        assert_eq!(preferred(&tracks, "sub", "none", "es", false), None);
        assert_eq!(preferred(&tracks[..4], "sub", "none", "es", true), None);
        assert_eq!(preferred(&tracks, "sub", "forced", "es", false), Some(3));
        assert_eq!(preferred(&tracks, "audio", "fr", "es", false), Some(2));
        assert_eq!(preferred(&tracks, "sub", "fr", "es", true), Some(2));
    }
    #[test]
    fn selected_track_follows_language_and_label_not_position() {
        let old = Track {
            id: 1,
            kind: "audio".into(),
            language: "es".into(),
            label: "Studio".into(),
            external: false,
            forced: false,
        };
        let main = Track {
            id: 3,
            language: "spa".into(),
            ..old.clone()
        };
        let available = [
            Track {
                language: "eng".into(),
                ..old.clone()
            },
            Track {
                id: 2,
                label: "Commentary".into(),
                ..main.clone()
            },
            main,
        ];
        assert_eq!(restore(&available, &Some(old.clone())), Some(3));
        assert_eq!(restore(&available[..1], &Some(old)), None);
    }
    #[test]
    fn reject_untrusted_dll() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("libmpv-2.dll");
        assert!(Engine::load(&path).is_err());
        std::fs::write(&path, b"MZ incorrect").unwrap();
        assert!(Engine::load(&path).is_err());
    }
}

#[test]
fn on_demand_cache_only_changes_time_and_sharing() {
    let ordinary = Options::default().arguments().unwrap();
    let mut vod = Options {
        network_vod: true,
        ..Default::default()
    }
    .arguments()
    .unwrap();
    assert!(vod.contains(&("cache-secs", "30".into())));
    assert!(vod.contains(&("demuxer-donate-buffer", "no".into())));
    vod.retain(|(key, _)| !matches!(*key, "cache-secs" | "demuxer-donate-buffer"));
    assert_eq!(ordinary, vod);
}
