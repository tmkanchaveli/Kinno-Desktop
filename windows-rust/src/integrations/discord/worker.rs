use super::ipc::{Destination, Pipe};
use super::*;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Off,
    Connecting,
    Active,
    Retrying,
    Unavailable,
}
#[derive(Clone)]
struct Request {
    application_id: String,
    viewer: u8,
    snapshot: Snapshot,
}
#[derive(Default)]
struct Mailbox {
    latest: Option<Request>,
    status: Status,
    epoch: u64,
    version: u64,
    stop: bool,
}
#[derive(Default)]
struct Shared {
    state: Mutex<Mailbox>,
    wake: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, Mailbox> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn wait(&self, version: u64, duration: Duration) {
        let _wait = self
            .wake
            .wait_timeout_while(self.lock(), duration, |s| !s.stop && s.version == version);
    }
    fn status(&self, epoch: u64, status: Status) {
        let mut state = self.lock();
        if state.epoch == epoch && !state.stop && state.latest.is_some() {
            state.status = status
        }
    }
}

/// Calling new() never opens a pipe. Supply a fixture suffix only in an
/// isolated review. The first explicitly authorized publish starts the worker.
pub struct Presence {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    destination: Option<Destination>,
}
impl Presence {
    pub fn new(review_suffix: Option<&str>) -> Self {
        Self {
            shared: Arc::default(),
            worker: None,
            destination: Some(Destination::new(review_suffix)),
        }
    }
    pub fn status(&self) -> Status {
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            return Status::Unavailable;
        }
        self.shared.lock().status
    }
    pub fn publish(&mut self, application_id: &str, viewer: u8, snapshot: Snapshot) -> Result<()> {
        if !valid_id(application_id) || !(1..=6).contains(&viewer) {
            self.cancel(Status::Unavailable, false);
            return Err("Choose a viewer and enter a valid Discord application ID.".into());
        }
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            self.cancel(Status::Unavailable, false);
            return Err("Discord activity is unavailable.".into());
        }
        if self.worker.is_none() {
            let Some(dest) = self
                .destination
                .take()
                .filter(|t| !matches!(t, Destination::Blocked))
            else {
                self.cancel(Status::Unavailable, false);
                return Err("Discord activity is unavailable in this session.".into());
            };
            let shared = self.shared.clone();
            self.worker = Some(
                thread::Builder::new()
                    .name("discord-ipc".into())
                    .spawn(move || work(shared, dest))
                    .map_err(|_| {
                        self.cancel(Status::Unavailable, false);
                        "Couldn't start Discord activity."
                    })?,
            );
        }
        let mut state = self.shared.lock();
        if state.stop {
            return Err("Discord activity has stopped.".into());
        }
        if let Some(current) = &state.latest
            && current.viewer == viewer
            && current.application_id == application_id
        {
            if current.snapshot.same(&snapshot) {
                return Ok(());
            }
        } else {
            state.epoch = state.epoch.wrapping_add(1);
            state.status = Status::Connecting;
        }
        state.latest = Some(Request {
            application_id: application_id.to_owned(),
            viewer,
            snapshot,
        });
        state.version = state.version.wrapping_add(1);
        drop(state);
        self.shared.wake.notify_one();
        Ok(())
    }
    fn cancel(&self, status: Status, stop: bool) {
        let mut state = self.shared.lock();
        if !stop && state.latest.is_none() && state.status == status {
            return;
        }
        state.latest = None;
        state.epoch = state.epoch.wrapping_add(1);
        state.version = state.version.wrapping_add(1);
        state.status = status;
        state.stop |= stop;
        drop(state);
        self.shared.wake.notify_one();
    }
    /// Called on disable, viewer lock or departure. A rapid re-enable can
    /// replace a pending snapshot but cannot erase the clear boundary.
    pub fn clear(&mut self) {
        self.cancel(Status::Off, false)
    }
    /// Call once at final app exit. The UI does not wait during normal use.
    pub fn shutdown(&mut self) {
        self.cancel(Status::Off, true);
        self.destination = None;
        if let Some(worker) = self.worker.take() {
            let until = Instant::now() + Duration::from_millis(350);
            while !worker.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(3))
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}
impl Drop for Presence {
    fn drop(&mut self) {
        self.shutdown()
    }
}

fn close(pipe: &mut Option<Pipe>) {
    if let Some(mut prior) = pipe.take() {
        prior.clear()
    }
}

fn work(shared: Arc<Shared>, destination: Destination) {
    let fixture = matches!(destination, Destination::Fixture(_));
    let reconnect = if fixture {
        Duration::from_millis(240)
    } else {
        Duration::from_secs(15)
    };
    let minimum = if fixture {
        Duration::from_millis(75)
    } else {
        Duration::from_secs(2)
    };
    let mut epoch = 0;
    let mut pipe: Option<Pipe> = None;
    let mut sent: Option<Snapshot> = None;
    let mut next = Instant::now();
    loop {
        let (scope, version, current, stop) = {
            let state = shared.lock();
            (state.epoch, state.version, state.latest.clone(), state.stop)
        };
        if stop || epoch != scope {
            close(&mut pipe);
            if stop {
                return;
            }
            epoch = scope;
            sent = None;
            next = Instant::now();
            // A newer request may have arrived during the old clear.
            continue;
        }
        let Some(current) = current else {
            shared.wait(version, Duration::from_secs(3600));
            continue;
        };
        let cancelled = || shared.lock().epoch != scope;
        let now = Instant::now();
        if let Some(delay) = next.checked_duration_since(now) {
            shared.wait(version, delay);
            continue;
        }
        if pipe.is_none() {
            shared.status(scope, Status::Connecting);
            pipe = Pipe::connect(&destination, &current.application_id, &cancelled);
            if pipe.is_none() {
                shared.status(scope, Status::Retrying);
                next = Instant::now() + reconnect;
            }
            // Ignore the snapshot captured before a slow handshake.
            continue;
        }
        let active = pipe.as_mut().expect("connected");
        if sent
            .as_ref()
            .is_some_and(|last| last.same(&current.snapshot))
        {
            if active.poll(&cancelled).is_some() {
                shared.wait(version, Duration::from_millis(250));
                continue;
            }
        } else {
            if shared.lock().version != version {
                continue;
            }
            if active.send(&current.snapshot, &cancelled).is_some() {
                sent = Some(current.snapshot);
                shared.status(scope, Status::Active);
                next = Instant::now() + minimum;
                continue;
            }
        }
        close(&mut pipe);
        sent = None;
        shared.status(scope, Status::Retrying);
        next = Instant::now() + reconnect;
    }
}
