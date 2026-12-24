//! Media sources are inert descriptors. Only the selected edition is
//! negotiated. Stream URLs and credentials stay out of title and source caches.
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::Ordering,
    mpsc::{self, SyncSender},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
#[derive(Clone, PartialEq)]
pub struct Candidate {
    pub item: Item,
    pub edition: String,
    pub(super) binding: [u8; 32],
}
pub struct Prepared {
    pub uri: String,
    pub subtitles: Vec<String>,
    pub subtitle_labels: Vec<(String, String)>,
    pub report: Report,
    pub info: Playback,
}
#[derive(Clone)]
pub struct Report {
    pub(super) server: Connection,
    pub(super) item: String,
    pub(super) edition: String,
    pub(super) session: String,
    pub(super) method: &'static str,
    pub(super) relay: Option<Arc<relay::Reader>>,
    pub(super) access: relay::Access,
}
pub(super) const NO_SOURCE: &str = "This server has no playable edition for this item.";
fn filename(s: &str) -> String {
    if s.contains("://") || s.contains('?') {
        return String::new();
    }
    s.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(250)
        .collect()
}
fn resolution(track: &V) -> Option<String> {
    // Widescreen crops often lose height while retaining the source width.
    let width = track["Width"].as_u64().unwrap_or_default();
    let height = track["Height"].as_u64().unwrap_or_default();
    if width >= 3200 || height >= 2000 {
        Some("4K".into())
    } else if width >= 1800 || height >= 1000 {
        Some("1080p".into())
    } else if width >= 1200 || height >= 700 {
        Some("720p".into())
    } else {
        (height > 0).then(|| format!("{height}p"))
    }
}
impl Connection {
    pub fn versions(&self, agent: &ureq::Agent, target: &Item) -> Result<Vec<Source>> {
        self.authorize(target)?;
        let raw = self.get(agent, &target.id, "MediaSources")?;
        let server_name = if self.safe_label(&self.name) {
            &self.name
        } else {
            self.provider()
        };
        if raw["IsMissing"] == true {
            return Err(NO_SOURCE.into());
        }
        let sources = array(&raw, "MediaSources");
        let single = sources
            .iter()
            .filter(|s| s["IsPlaceholder"] != true)
            .nth(1)
            .is_none();
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        for s in sources
            .iter()
            .filter(|s| s["IsPlaceholder"] != true)
            .take(100)
        {
            let edition = required(s, "Id")?;
            if !self.safe_id(&edition) || !seen.insert(edition.clone()) {
                return Err(BAD.into());
            }
            let mut label = name(s, "Name");
            let streams = array(s, "MediaStreams");
            let mut hints = vec![];
            for kind in ["Video", "Audio"] {
                let Some(track) = streams
                    .iter()
                    .find(|t| text(t, "Type").eq_ignore_ascii_case(kind))
                else {
                    continue;
                };
                let description = name(track, "DisplayTitle");
                if !description.is_empty() {
                    hints.push(description)
                }
                if kind == "Video"
                    && (label.is_empty() || single)
                    && let Some(quality) = resolution(track)
                {
                    label = quality;
                }
            }
            let container = name(s, "Container").to_uppercase();
            if !container.is_empty() {
                hints.push(container)
            }
            if label.is_empty() {
                label = self.provider().to_owned()
            }
            let id = target.encode();
            hints.retain(|s| self.safe_label(s));
            if !self.safe_label(&label) {
                label = self.provider().into()
            }
            let file = filename(text(s, "Path"));
            let file = if self.safe_label(&file) {
                file
            } else {
                String::new()
            };
            out.push(Source {
                name: format!("{server_name} · {label}"),
                provider: self.row_source(),
                uri: format!("{id}#{}", segment(&edition)),
                group: format!("{}-{label}", self.row_source()),
                filename: file,
                video_size: s["Size"].as_u64().unwrap_or_default(),
                server: Some(Candidate {
                    item: target.clone(),
                    binding: self.candidate_binding(target, &edition),
                    edition,
                }),
                detail: hints.join(" · "),
                ..Default::default()
            });
        }
        if out.is_empty() {
            return Err(NO_SOURCE.into());
        }
        Ok(out)
    }
}
#[derive(Clone, Copy, Default)]
struct State {
    ticks: u64,
    paused: bool,
}
impl Report {
    fn event(&self, agent: &ureq::Agent, action: &str, state: State) -> Result<()> {
        self.access.check()?;
        let route = match action {
            "Start" => "/Sessions/Playing",
            "Stop" => "/Sessions/Playing/Stopped",
            _ => "/Sessions/Playing/Progress",
        };
        let mut body = json!({"ItemId":self.item,"MediaSourceId":self.edition,"PlaySessionId":self.session,
            "PlayMethod":self.method,"PositionTicks":state.ticks,"IsPaused":state.paused,"CanSeek":true});
        if !matches!(action, "Start" | "Stop") {
            body["EventName"] = V::from(action)
        }
        self.server
            .request(agent, self.server.url(route)?, Method::Post(body))
            .inspect_err(|e| {
                if e == EXPIRED {
                    self.access.revoke();
                }
            })?;
        Ok(())
    }
}
static WORKERS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
pub fn finish_reports(block: bool) {
    let mut list = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    let mut index = 0;
    while index < list.len() {
        if block || list[index].is_finished() {
            let _ = list.swap_remove(index).join();
        } else {
            index += 1
        }
    }
}
// Only consecutive position updates can supersede one another. Coalesce
// them in place so a burst of seeks cannot queue stale positions ahead
// of pause, resume or stop. Never hold this lock during network I/O.
type ProgressSlot = Arc<Mutex<Option<State>>>;
enum Update {
    Control(State),
    Position(ProgressSlot),
}
/// One serial receiver per session keeps Stop after the final play event.
/// The newest position survives a full queue, even during shutdown.
pub struct Reporter {
    // The relay ends with the player rather than the last network report.
    _relay: Option<Arc<relay::Reader>>,
    sender: SyncSender<Update>,
    pending: Option<ProgressSlot>,
    last: Arc<Mutex<State>>,
    error: Arc<AtomicBool>,
    at: Instant,
    sent: Option<State>,
}
impl Reporter {
    pub fn new(mut report: Report) -> Result<Self> {
        let relay = report.relay.take();
        let (sender, receiver) = mpsc::sync_channel::<Update>(8);
        let last = Arc::new(Mutex::new(State::default()));
        let final_state = last.clone();
        let error = Arc::new(AtomicBool::new(false));
        let failed = error.clone();
        let worker = std::thread::Builder::new()
            .name("server-playback".into())
            .spawn(move || {
                let agent = net::client(4);
                let mut previous: Option<State> = None;
                let mut accepted = false;
                for update in &receiver {
                    let value = match update {
                        Update::Control(value) => value,
                        Update::Position(slot) => {
                            let Some(value) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
                            else {
                                continue;
                            };
                            value
                        }
                    };
                    let action = match previous {
                        None => "Start",
                        Some(v) if v.paused != value.paused => {
                            if value.paused {
                                "Pause"
                            } else {
                                "Unpause"
                            }
                        }
                        _ => "TimeUpdate",
                    };
                    if let Err(error) = report.event(&agent, action, value) {
                        failed.store(true, Ordering::Release);
                        if !accepted || error == EXPIRED || error == DENIED {
                            // Never retry against a revoked session or report a start that failed.
                            return;
                        }
                    } else {
                        previous = Some(value);
                        accepted = true;
                    }
                }
                if accepted {
                    let mut state = *final_state.lock().unwrap_or_else(|e| e.into_inner());
                    state.paused = true;
                    let _ = report.event(&agent, "Stop", state);
                }
            })
            .map_err(|_| "Could not start playback reporting.")?;
        finish_reports(false);
        WORKERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(worker);
        Ok(Self {
            _relay: relay,
            sender,
            pending: None,
            last,
            error,
            at: Instant::now(),
            sent: None,
        })
    }
    fn enqueue(&mut self, value: State) -> bool {
        if self.sent.is_none_or(|prior| prior.paused != value.paused) {
            self.pending = None;
            return self.sender.try_send(Update::Control(value)).is_ok();
        }
        if let Some(slot) = self.pending.as_ref() {
            let mut pending = slot.lock().unwrap_or_else(|e| e.into_inner());
            if pending.is_some() {
                *pending = Some(value);
                return true;
            }
        }
        let slot = Arc::new(Mutex::new(Some(value)));
        if self
            .sender
            .try_send(Update::Position(slot.clone()))
            .is_err()
        {
            return false;
        }
        self.pending = Some(slot);
        true
    }
    pub fn position(&mut self, seconds: f64, paused: bool) -> bool {
        if !seconds.is_finite() {
            return false;
        }
        let state = State {
            ticks: (seconds.max(0.) * 10_000_000.).round() as u64,
            paused,
        };
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = state;
        let elapsed = self.at.elapsed();
        let due = match self.sent {
            None => !paused,
            Some(v) => {
                let advance = if v.paused {
                    0
                } else {
                    (elapsed.as_secs_f64() * 10_000_000.) as u64
                };
                v.paused != paused
                    || v.ticks.saturating_add(advance).abs_diff(state.ticks) > 50_000_000
                    || (!paused && elapsed >= Duration::from_secs(10))
            }
        };
        if due && self.enqueue(state) {
            self.sent = Some(state);
            self.at = Instant::now()
        }
        !self.error.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_paths_are_not_source_labels() {
        assert_eq!(filename(r#"Z:\Folder\test.mp4"#), "test.mp4");
        assert_eq!(filename("https://secret.invalid/file"), "");
        assert_eq!(filename("folder.mp4?api_key=foo"), "");
    }
}
