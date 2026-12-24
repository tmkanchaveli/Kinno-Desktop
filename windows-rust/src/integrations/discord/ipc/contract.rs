use super::super::tests::{ID, sample};
use super::*;
use std::os::windows::io::FromRawHandle;
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS,
    },
};
const WAIT: Duration = Duration::from_secs(3);
fn bound() -> Deadline<'static> {
    Deadline::new(WAIT, &|| false)
}
fn wait(check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < WAIT, "worker timeout");
        thread::sleep(STEP)
    }
}
struct Fixture {
    suffix: String,
    server: Pipe,
}
impl Fixture {
    fn new() -> Self {
        let suffix = nonce().unwrap().replace('-', "");
        let dest = Destination::new(Some(&suffix));
        let path = dest.path(0).unwrap();
        assert!(path.starts_with(r"\\.\pipe\KinnoReviewDiscord-") && dest.path(1).is_none());
        let name = path.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        // SAFETY: the private fixture supplies a valid UTF-16 name and
        // requests a unique local-only, non-inheritable byte pipe.
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                300,
                ptr::null(),
            )
        };
        assert_ne!(raw, INVALID_HANDLE_VALUE);
        // SAFETY: the fixture exclusively owns this valid new handle.
        let file = unsafe { File::from_raw_handle(raw) };
        Self {
            suffix,
            server: Pipe::from_file(file).unwrap(),
        }
    }
    fn worker(&self) -> Presence {
        Presence::new(Some(&self.suffix))
    }
    fn accept(&self) {
        wait(|| {
            // SAFETY: the server owns its live synchronous handle.
            if unsafe { ConnectNamedPipe(self.server.file.as_raw_handle(), ptr::null_mut()) } != 0 {
                return true;
            }
            let error = std::io::Error::last_os_error().raw_os_error().unwrap() as u32;
            match error {
                ERROR_PIPE_CONNECTED => true,
                ERROR_PIPE_LISTENING => false,
                _ => panic!("Unexpected local pipe error {error}"),
            }
        });
    }
    fn disconnect(&mut self) {
        // SAFETY: the fixture owns this server handle for its full lifetime.
        let _ = unsafe { DisconnectNamedPipe(self.server.file.as_raw_handle()) };
    }
    fn receive(&mut self, opcode: u32) -> Value {
        let (op, raw) = self
            .server
            .frame(&bound())
            .expect("expected a bounded IPC frame");
        assert_eq!(op, opcode);
        serde_json::from_slice(&raw).unwrap()
    }
    fn send(&mut self, op: u32, body: Value) {
        self.server
            .write_frame(&bound(), op, &serde_json::to_vec(&body).unwrap())
            .unwrap()
    }
    fn hello(&mut self) {
        self.accept();
        assert_eq!(self.receive(0), json!({"v":1,"client_id":ID}));
    }
    fn ready(&mut self) {
        self.hello();
        self.send(1, json!({"evt":"READY"}));
    }
    fn message(&mut self) -> Value {
        let msg = self.receive(1);
        assert_eq!(msg["cmd"], "SET_ACTIVITY");
        assert_eq!(msg["args"]["pid"], std::process::id());
        assert_eq!(msg["nonce"].as_str().unwrap().len(), 36);
        assert_eq!(msg.as_object().unwrap().len(), 3);
        assert_eq!(msg["args"].as_object().unwrap().len(), 2);
        // Test-only wire evidence. Never record a client ID, nonce or PID.
        println!("Synthetic receiver {}", msg["args"]["activity"]);
        msg
    }
    fn ack(&mut self, want: Option<Snapshot>) -> Value {
        let msg = self.message();
        assert_eq!(msg["args"]["activity"], json!(want));
        self.send(
            1,
            json!({"cmd":"SET_ACTIVITY","evt":null,"nonce":msg["nonce"]}),
        );
        msg["nonce"].clone()
    }
    fn stop(&mut self, p: &mut Presence) {
        thread::scope(|s| {
            s.spawn(|| p.shutdown());
            self.ack(None);
        });
        assert_eq!(p.status(), Status::Off)
    }
}

#[test]
fn latest_snapshot_wins_without_blocking_the_ui_in_a_slow_handshake() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    worker.publish(ID, 1, Snapshot::idle()).unwrap();
    server.hello();
    let t = Instant::now();
    for i in 0..1000 {
        worker
            .publish(
                ID,
                1,
                Snapshot::browsing(if i % 2 == 0 { "Home" } else { "Library" }),
            )
            .unwrap();
    }
    assert!(t.elapsed() < Duration::from_millis(250));
    server.send(3, json!({"probe":true}));
    assert_eq!(server.receive(4), json!({"probe":true}));
    server.send(1, json!({"evt":"READY"}));
    let first = server.ack(Some(Snapshot::browsing("Library")));
    wait(|| worker.status() == Status::Active);
    for _ in 0..20 {
        worker
            .publish(ID, 1, Snapshot::browsing("Library"))
            .unwrap()
    }
    thread::sleep(Duration::from_millis(170));
    assert_eq!(server.server.available(), Some(0));
    let pause = Snapshot::player(&sample(), 0, false, 0, 0);
    worker.publish(ID, 1, pause.clone()).unwrap();
    assert_ne!(first, server.ack(Some(pause)));
    server.stop(&mut worker)
}

#[test]
fn viewer_change_and_disable_clear_the_previous_session_even_without_a_gap() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    let first = Snapshot::details(&sample());
    worker.publish(ID, 1, first.clone()).unwrap();
    server.ready();
    server.ack(Some(first.clone()));
    let next = Snapshot::browsing("Home");
    worker.publish(ID, 2, next.clone()).unwrap();
    server.ack(None);
    server.disconnect();
    server.ready();
    server.ack(Some(next));
    worker.clear();
    worker.publish(ID, 1, first.clone()).unwrap();
    server.ack(None);
    server.disconnect();
    server.ready();
    server.ack(Some(first));
    worker.clear();
    server.ack(None);
    assert_eq!(worker.status(), Status::Off);
    server.disconnect();
    worker.shutdown();
    assert!(worker.publish(ID, 1, Snapshot::idle()).is_err())
}

#[test]
fn bad_nonce_and_disconnected_receiver_trigger_bounded_reconnect() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    worker.publish(ID, 1, Snapshot::idle()).unwrap();
    server.ready();
    server.message();
    server.send(1, json!({"cmd":"SET_ACTIVITY","nonce":"wrong","evt":null}));
    server.ack(None);
    wait(|| worker.status() == Status::Retrying);
    server.disconnect();
    let final_state = Snapshot::browsing("Sports");
    worker.publish(ID, 1, final_state.clone()).unwrap();
    server.ready();
    server.ack(Some(final_state.clone()));
    wait(|| worker.status() == Status::Active);
    server.disconnect();
    wait(|| worker.status() == Status::Retrying);
    server.ready();
    server.ack(Some(final_state));
    server.stop(&mut worker)
}

#[test]
fn stalled_and_malformed_receivers_cannot_hold_the_worker() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    worker.publish(ID, 1, Snapshot::idle()).unwrap();
    server.hello();
    wait(|| worker.status() == Status::Retrying);
    server.disconnect();
    server.hello();
    server
        .server
        .file
        .write_all(&[1, 0, 0, 0, 255, 255, 255, 255])
        .unwrap();
    wait(|| worker.status() == Status::Retrying);
    server.disconnect();
    server.ready();
    server.message();
    // Never acknowledge the first activity. A clear must still be attempted.
    let stopped = Instant::now();
    worker.shutdown();
    assert!(stopped.elapsed() < Duration::from_millis(500));
    assert_eq!(server.message()["args"]["activity"], Value::Null);
}

#[test]
fn nonreading_peer_cannot_block_a_bounded_write() {
    let mut server = Fixture::new();
    let path = Destination::new(Some(&server.suffix)).path(0).unwrap();
    let _reader = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_ANONYMOUS)
        .open(path)
        .unwrap();
    server.accept();
    let limit = Deadline::new(Duration::from_millis(100), &|| false);
    let start = Instant::now();
    let data = vec![b'x'; MAX_FRAME];
    let blocked = (0..16).any(|_| server.server.write_frame(&limit, 4, &data).is_none());
    assert!(blocked && start.elapsed() < Duration::from_secs(1))
}

#[test]
fn revoke_while_playing_drains_only_the_known_late_reply() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    let playing = Snapshot::player(&sample(), 0, true, 5000, 91000);
    worker.publish(ID, 1, playing.clone()).unwrap();
    server.ready();
    let first = server.message();
    assert_eq!(first["args"]["activity"], json!(playing));
    worker.clear();
    let clear = server.message();
    assert_eq!(clear["args"]["activity"], Value::Null);
    server.send(
        1,
        json!({"cmd":"SET_ACTIVITY","nonce":first["nonce"],"evt":null}),
    );
    thread::sleep(Duration::from_millis(20));
    assert_eq!(server.server.available(), Some(0));
    server.send(
        1,
        json!({"cmd":"SET_ACTIVITY","nonce":clear["nonce"],"evt":null}),
    );
    wait(|| server.server.available().is_none());
    assert_eq!(worker.status(), Status::Off);
}

#[test]
fn wrong_event_never_reports_success_and_a_fresh_connection_can_recover() {
    let mut server = Fixture::new();
    let mut worker = server.worker();
    worker.publish(ID, 1, Snapshot::idle()).unwrap();
    server.hello();
    server.send(1, json!({"evt":"ERROR"}));
    wait(|| worker.status() == Status::Retrying);
    server.disconnect();
    server.ready();
    let original = server.message();
    server.send(
        1,
        json!({"cmd":"SET_ACTIVITY","nonce":original["nonce"],"evt":"ERROR"}),
    );
    server.ack(None);
    wait(|| worker.status() == Status::Retrying);
    server.disconnect();
    server.ready();
    server.ack(Some(Snapshot::idle()));
    wait(|| worker.status() == Status::Active);
    server.stop(&mut worker)
}
