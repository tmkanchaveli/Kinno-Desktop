use super::{Candidate, Consent, Result, Settings, abi::FAILED};
mod review;
#[cfg(test)]
mod tests;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const CANCELED: &str = "Peer playback was cancelled.";
const TIMEOUT: &str = "This peer source took too long to respond. Try another source.";
const STARTUP: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(20);
const SAMPLE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub peers: u32,
    pub seeds: u32,
    pub downloaded: u64,
    pub uploaded: u64,
    /// Rates in bytes per second. All other quantities are bytes.
    pub download_rate: u64,
    pub upload_rate: u64,
    pub ready: u64,
    pub verified: u64,
    pub delivered: u64,
    pub total: u64,
    pub cache_used: u64,
    pub cache_protected: u64,
    pub stopped: bool,
}

pub(super) struct Notice {
    pub kind: u32,
    pub request: u64,
    pub torrent: String,
    pub index: i32,
    pub total: u64,
    pub id: String,
    pub url: String,
}
pub(super) trait Engine {
    fn add(&self) -> Result<u64>;
    fn prepare(&self) -> Result<u64>;
    fn event(&self) -> Result<Option<Notice>>;
    fn sample(&self, id: &str, index: i32, total: u64) -> Result<Stats>;
    fn stop(&self, id: &str) -> Result<u64>;
}

#[derive(Default)]
struct Monitor {
    cancel: AtomicBool,
    failed: AtomicBool,
    counters: Mutex<Stats>,
}
impl Monitor {
    fn running(&self) -> bool {
        !self.cancel.load(Ordering::Acquire)
    }
    fn check(&self, deadline: Instant) -> Result<()> {
        if !self.running() {
            return Err(CANCELED.into());
        }
        if Instant::now() >= deadline {
            return Err(TIMEOUT.into());
        }
        Ok(())
    }
}

/// A private playback lease. The route may contain a capability, so it must
/// never enter profile state, diagnostics, party messages, or a remote source.
pub struct Stream {
    url: String,
    monitor: Arc<Monitor>,
    worker: thread::JoinHandle<()>,
}
impl Stream {
    #[cfg(test)]
    pub fn open(
        consent: Consent,
        slot: u8,
        settings: &Settings,
        root: &Path,
        alive: &AtomicBool,
    ) -> Result<Self> {
        Self::open_for(consent, super::Scope::fixture(slot), settings, root, alive)
    }
    /// Call on a worker. The task's cancellation token guards preparation.
    /// Once delivered, ownership transfers to the player until stop or drop.
    pub fn open_for(
        consent: Consent,
        scope: super::Scope,
        settings: &Settings,
        root: &Path,
        alive: &AtomicBool,
    ) -> Result<Self> {
        let source = consent.take_for(scope, settings)?;
        let root = root.to_owned();
        let settings = *settings;
        if let Some(port) = review::port(&source)? {
            return Self::launch(source, alive, STARTUP, move |source, check| {
                review::ReviewEngine::open(source, settings, &root, scope, port, check)
            });
        }
        Self::launch(source, alive, STARTUP, move |source, check| {
            super::native::Native::open(source, settings, &root, scope, check)
        })
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn stats(&self) -> Stats {
        let mut snapshot = *self
            .monitor
            .counters
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        snapshot.stopped |= !self.monitor.running() || self.worker.is_finished();
        snapshot
    }
    pub fn stop(&self) {
        self.monitor.cancel.store(true, Ordering::Release);
        self.worker.thread().unpark();
    }
    /// Never expose native errors or the private route. An ordinary user
    /// cancellation is distinct from an unexpected worker termination.
    pub fn terminal_error(&self) -> Option<&'static str> {
        (self.monitor.failed.load(Ordering::Acquire)
            || self.worker.is_finished() && self.monitor.running())
        .then_some("This peer stream stopped. Choose another source.")
    }
    fn launch<E: Engine + 'static>(
        source: Candidate,
        alive: &AtomicBool,
        timeout: Duration,
        factory: impl FnOnce(&Candidate, &dyn Fn() -> Result<()>) -> Result<E> + Send + 'static,
    ) -> Result<Self> {
        if !alive.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        let monitor = Arc::new(Monitor::default());
        let deadline = Instant::now() + timeout;
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = {
            let monitor = monitor.clone();
            thread::Builder::new()
                .name("peer-playback".into())
                .spawn(move || {
                    let check = || monitor.check(deadline);
                    let result = check()
                        .and_then(|_| factory(&source, &check))
                        .and_then(|engine| run(engine, &source, &monitor, deadline, &tx));
                    if let Err(error) = result {
                        let _ = tx.try_send(Err(error));
                    }
                })
                .map_err(|_| FAILED)?
        };
        // No join on UI/drop. If a native call blocks, cancellation stays
        // latched and exclusive ownership stays with its thread through destroy.
        let mut stream = Self {
            url: String::new(),
            monitor,
            worker: handle,
        };
        loop {
            if !alive.load(Ordering::Acquire) {
                return Err(CANCELED.into());
            }
            stream.monitor.check(deadline)?;
            match rx.recv_timeout(POLL) {
                Ok(result) => {
                    stream.url = result?;
                    stream.monitor.check(deadline)?;
                    if !alive.load(Ordering::Acquire) {
                        return Err(CANCELED.into());
                    }
                    return Ok(stream);
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(FAILED.into()),
            }
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.stop()
    }
}

const METADATA: u32 = 2;
const ERROR: u32 = 3;
const PREPARED: u32 = 4;
const REMOVED: u32 = 5;
const STOPPED: u32 = 6;

fn wait(
    engine: &impl Engine,
    monitor: &Monitor,
    deadline: Instant,
    request: u64,
    kind: u32,
) -> Result<Notice> {
    if request == 0 {
        return Err(FAILED.into());
    }
    loop {
        monitor.check(deadline)?;
        match engine.event()? {
            Some(e)
                if matches!(e.kind, ERROR | REMOVED | STOPPED)
                    && (e.request == 0 || e.request == request) =>
            {
                return Err(FAILED.into());
            }
            Some(e) if e.kind == kind && e.request == request => return Ok(e),
            Some(_) => {}
            None => thread::park_timeout(POLL),
        }
    }
}

fn safe_route(raw: &str) -> bool {
    if raw.len() > 511
        || !raw.is_ascii()
        || raw
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        || raw.contains(['\\', '@', '#'])
        || !raw.starts_with("http://127.0.0.1:")
    {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    url.host_str() == Some("127.0.0.1")
        && url.port().is_some_and(|port| port != 0)
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .path()
            .strip_prefix("/stream/")
            .is_some_and(|tail| !tail.is_empty())
        && url.as_str() == raw
}

fn run(
    engine: impl Engine,
    source: &Candidate,
    monitor: &Monitor,
    deadline: Instant,
    tx: &SyncSender<Result<String>>,
) -> Result<()> {
    monitor.check(deadline)?;
    let meta = wait(&engine, monitor, deadline, engine.add()?, METADATA)?;
    if !meta.torrent.eq_ignore_ascii_case(&source.hash) {
        return Err(FAILED.into());
    }
    monitor.check(deadline)?;
    let prepared = wait(&engine, monitor, deadline, engine.prepare()?, PREPARED)?;
    if prepared.id.is_empty() || prepared.id.chars().any(char::is_control) {
        return Err(FAILED.into());
    }
    let result = (|| {
        monitor.check(deadline)?;
        if (!prepared.torrent.is_empty() && !prepared.torrent.eq_ignore_ascii_case(&source.hash))
            || prepared.index < 0
            || source.index.is_some_and(|i| i != prepared.index)
            || prepared.total == 0
            || !safe_route(&prepared.url)
        {
            return Err(FAILED.into());
        }
        let mut first = true;
        while monitor.running() {
            // Never make native calls under the UI-visible snapshot lock.
            for _ in 0..16 {
                let Some(e) = engine.event()? else { break };
                if matches!(e.kind, ERROR | STOPPED | REMOVED)
                    && (e.id == prepared.id
                        || e.torrent.eq_ignore_ascii_case(&source.hash)
                        || e.request == 0)
                {
                    return Err(FAILED.into());
                }
            }
            let snapshot = engine.sample(&prepared.id, prepared.index, prepared.total)?;
            *monitor.counters.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
            if first {
                monitor.check(deadline)?;
                tx.send(Ok(prepared.url.clone())).map_err(|_| CANCELED)?;
                first = false;
            }
            thread::park_timeout(SAMPLE);
        }
        Ok(())
    })();
    // A slow native stop/destroy must not keep showing a stale live route.
    if result.is_err() && monitor.running() {
        monitor.failed.store(true, Ordering::Release);
    }
    monitor
        .counters
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .stopped = true;
    if let Ok(request) = engine.stop(&prepared.id) {
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end {
            match engine.event() {
                Err(_) => break,
                Ok(Some(e)) if e.request == request && matches!(e.kind, ERROR | STOPPED) => break,
                Ok(_) => thread::park_timeout(POLL),
            }
        }
    }
    result
}
