use super::*;
use serde_json::json;
use std::{cell::RefCell, collections::VecDeque, sync::atomic::AtomicUsize};

const ROUTE: &str = "http://127.0.0.1:49152/stream/one";
const LIMIT: Duration = Duration::from_secs(3);

fn candidate() -> Candidate {
    Candidate::parse(&json!({"infoHash":"ab".repeat(20),"fileIdx":4})).unwrap()
}
fn notice(kind: u32, request: u64) -> Notice {
    Notice {
        kind,
        request,
        torrent: candidate().hash,
        index: 4,
        total: 900,
        id: "one".into(),
        url: ROUTE.into(),
    }
}

#[derive(Default)]
struct Counts {
    started: AtomicUsize,
    prepared: AtomicUsize,
    sampled: AtomicUsize,
    stopped: AtomicUsize,
    destroyed: AtomicUsize,
}
struct Fake {
    queue: RefCell<VecDeque<Notice>>,
    interrupt: Arc<AtomicBool>,
    stop_gate: Option<mpsc::Receiver<()>>,
    counts: Arc<Counts>,
}
impl Fake {
    fn new(events: impl IntoIterator<Item = Notice>) -> Self {
        Self {
            queue: RefCell::new(events.into_iter().collect()),
            interrupt: Arc::default(),
            stop_gate: None,
            counts: Arc::default(),
        }
    }
    fn launch(self, alive: &AtomicBool, timeout: Duration) -> Result<Stream> {
        Stream::launch(candidate(), alive, timeout, move |_, _| Ok(self))
    }
}
impl Engine for Fake {
    fn add(&self) -> Result<u64> {
        self.counts.started.fetch_add(1, Ordering::Release);
        Ok(10)
    }
    fn prepare(&self) -> Result<u64> {
        self.counts.prepared.fetch_add(1, Ordering::Release);
        Ok(11)
    }
    fn event(&self) -> Result<Option<Notice>> {
        if self.interrupt.swap(false, Ordering::AcqRel) {
            return Ok(Some(notice(STOPPED, 0)));
        }
        Ok(self.queue.borrow_mut().pop_front())
    }
    fn sample(&self, id: &str, index: i32, total: u64) -> Result<Stats> {
        assert_eq!(thread::current().name(), Some("peer-playback"));
        assert_eq!((id, index, total), ("one", 4, 900));
        self.counts.sampled.fetch_add(1, Ordering::Release);
        Ok(Stats {
            peers: 5,
            seeds: 2,
            total,
            ready: 60,
            verified: 190,
            downloaded: 212,
            download_rate: 20,
            ..Stats::default()
        })
    }
    fn stop(&self, id: &str) -> Result<u64> {
        assert_eq!(id, "one");
        self.counts.stopped.fetch_add(1, Ordering::Release);
        if let Some(gate) = &self.stop_gate {
            gate.recv_timeout(LIMIT).unwrap()
        }
        self.queue.borrow_mut().push_back(notice(STOPPED, 12));
        Ok(12)
    }
}
#[test]
fn shutdown_does_not_block_the_player_or_publish_stale_stats() {
    let mut fake = Fake::new([notice(METADATA, 10), notice(PREPARED, 11)]);
    let counts = fake.counts.clone();
    let (release, gate) = mpsc::channel();
    fake.stop_gate = Some(gate);
    let stream = fake.launch(&AtomicBool::new(true), LIMIT).unwrap();
    stream.stop();
    until(|| counts.stopped.load(Ordering::Acquire) == 1);
    assert!(stream.stats().stopped);
    drop(stream);
    assert_eq!(counts.destroyed.load(Ordering::Acquire), 0);
    release.send(()).unwrap();
    until(|| counts.destroyed.load(Ordering::Acquire) == 1);
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.counts.destroyed.fetch_add(1, Ordering::Release);
    }
}

fn until(check: impl Fn() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !check() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn prepare_publish_sample_and_stop_once() {
    let fake = Fake::new([
        notice(METADATA, 9),
        notice(1, 10),
        notice(METADATA, 10),
        notice(PREPARED, 11),
    ]);
    let counts = fake.counts.clone();
    let alive = AtomicBool::new(true);
    let stream = fake.launch(&alive, LIMIT).unwrap();
    alive.store(false, Ordering::Release); // Ticket delivered. Stream now owns cancellation.
    assert_eq!(stream.url(), ROUTE);
    let snapshot = stream.stats();
    assert_eq!(
        (
            snapshot.peers,
            snapshot.seeds,
            snapshot.ready,
            snapshot.total
        ),
        (5, 2, 60, 900)
    );
    for _ in 0..1000 {
        assert_eq!(stream.stats(), snapshot)
    }
    assert_eq!(counts.started.load(Ordering::Acquire), 1);
    assert_eq!(counts.prepared.load(Ordering::Acquire), 1);
    stream.stop();
    assert!(stream.stats().stopped);
    drop(stream);
    until(|| counts.destroyed.load(Ordering::Acquire) == 1);
    assert_eq!(counts.stopped.load(Ordering::Acquire), 1);
}

#[test]
fn unexpected_stop_and_drop_release_the_session() {
    for interrupted in [false, true] {
        let fake = Fake::new([notice(METADATA, 10), notice(PREPARED, 11)]);
        let counts = fake.counts.clone();
        let signal = fake.interrupt.clone();
        let stream = fake.launch(&AtomicBool::new(true), LIMIT).unwrap();
        if interrupted {
            signal.store(true, Ordering::Release);
            until(|| stream.stats().stopped);
        }
        drop(stream);
        until(|| counts.destroyed.load(Ordering::Acquire) == 1);
        assert_eq!(counts.stopped.load(Ordering::Acquire), 1);
    }
}

#[test]
fn cancel_before_create_and_during_metadata() {
    let dead = AtomicBool::new(false);
    let never = Stream::launch::<Fake>(candidate(), &dead, LIMIT, |_, _| {
        panic!("cancelled before startup")
    });
    assert_eq!(never.err().as_deref(), Some(CANCELED));
    let fake = Fake::new([]);
    let counts = fake.counts.clone();
    let alive = Arc::new(AtomicBool::new(true));
    let worker = alive.clone();
    let task = thread::spawn(move || fake.launch(&worker, LIMIT));
    until(|| counts.started.load(Ordering::Acquire) == 1);
    alive.store(false, Ordering::Release);
    assert_eq!(task.join().unwrap().err().as_deref(), Some(CANCELED));
    until(|| counts.destroyed.load(Ordering::Acquire) == 1);
    assert_eq!(counts.prepared.load(Ordering::Acquire), 0);
}

#[test]
fn expired_and_unmatched_requests_fail_closed() {
    let fake = Fake::new([notice(METADATA, 12)]);
    let counts = fake.counts.clone();
    let timeout = fake.launch(&AtomicBool::new(true), Duration::from_millis(75));
    assert_eq!(timeout.err().as_deref(), Some(TIMEOUT));
    until(|| counts.destroyed.load(Ordering::Acquire) == 1);
    assert_eq!(counts.prepared.load(Ordering::Acquire), 0);
    let mut bad = notice(METADATA, 10);
    bad.torrent = "cd".repeat(20);
    for events in [
        vec![bad],
        vec![notice(ERROR, 10)],
        vec![notice(METADATA, 10), notice(ERROR, 11)],
    ] {
        let fake = Fake::new(events);
        assert_eq!(
            fake.launch(&AtomicBool::new(true), LIMIT).err().as_deref(),
            Some(FAILED)
        )
    }
}

#[test]
fn reject_malformed_routes_and_wrong_file_without_exposing_native_values() {
    for bad in [
        "http://invalid.example:49152/stream/one",
        "https://127.0.0.1:49152/stream/one",
        "http://127.0.0.1:0/stream/one",
        "http://127.0.0.1:80@invalid.example/stream/one",
        "http://127.0.0.1:49152/stream/../secret",
        "http://127.0.0.1:49152/stream/",
        "http://127.0.0.1:49152/control/one",
        "http://127.0.0.1:49152/stream/one#token",
        ROUTE,
    ] {
        let mut file = notice(PREPARED, 11);
        file.url = bad.into();
        if bad == ROUTE {
            file.index = 7
        }
        let fake = Fake::new([notice(METADATA, 10), file]);
        let counts = fake.counts.clone();
        assert_eq!(
            fake.launch(&AtomicBool::new(true), LIMIT).err().as_deref(),
            Some(FAILED)
        );
        assert_eq!(counts.sampled.load(Ordering::Acquire), 0);
        assert_eq!(counts.stopped.load(Ordering::Acquire), 1);
        assert_eq!(counts.destroyed.load(Ordering::Acquire), 1);
    }
}
