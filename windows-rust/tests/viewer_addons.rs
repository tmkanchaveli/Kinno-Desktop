//! No app or live accounts. The account directory, PIN proof, profile snapshot
//! and add-on table all run on a synthetic loopback authority.
use kinno_windows::{
    model::{Data, now},
    net,
    service::{
        Account,
        addon_preview::{Preview, Request},
        viewers::Directory,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Default)]
struct State {
    mode: &'static str,
    shared: bool,
    primary_pin: bool,
    primary_changed: bool,
    tables: Vec<u8>,
    unexpected: usize,
    auth_reads: usize,
    profile_reads: usize,
}
struct Fixture {
    origin: String,
    agent: ureq::Agent,
    alive: Arc<AtomicBool>,
    data: Data,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

fn read(socket: &TcpStream) -> (String, String, Value) {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut words = line.split_whitespace();
    let method = words.next().unwrap().to_owned();
    let path = words.next().unwrap().to_owned();
    let mut fields = BTreeMap::new();
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        let (k, v) = line.split_once(':').unwrap();
        fields.insert(k.to_ascii_lowercase(), v.trim().to_owned());
    }
    assert!(
        fields
            .get("authorization")
            .is_some_and(|v| v == "Bearer fixture-access")
    );
    assert!(fields.get("apikey").is_some_and(|v| v == "fixture-client"));
    assert!(!fields.contains_key("cookie"));
    let mut body = Vec::new();
    if fields
        .get("transfer-encoding")
        .is_some_and(|s| s == "chunked")
    {
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let n = usize::from_str_radix(line.trim(), 16).unwrap();
            let mut frame = vec![0; n + 2];
            reader.read_exact(&mut frame).unwrap();
            if n == 0 {
                break;
            }
            body.extend_from_slice(&frame[..n]);
        }
    } else if let Some(n) = fields.get("content-length") {
        body.resize(n.parse().unwrap(), 0);
        reader.read_exact(&mut body).unwrap()
    }
    (
        method,
        path,
        if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        },
    )
}

fn reply(mut socket: TcpStream, base: &str, state: &Mutex<State>, alive: &AtomicBool) {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let (method, path, body) = read(&socket);
    let u = url::Url::parse(&format!("{base}{path}")).unwrap();
    let mut s = state.lock().unwrap();
    let mode = s.mode;
    let mut status = 200;
    let mut header = String::new();
    let data = match (method.as_str(), u.path()) {
        ("GET", "/auth/v1/user") => {
            s.auth_reads += 1;
            json!({"id":if mode=="foreign-login"{"another"}else{"test-owner"},"email":"study@example.invalid"})
        }
        ("POST", "/rest/v1/rpc/sync_pull_profiles") => {
            s.profile_reads += 1;
            assert_eq!(body, json!({}));
            let viewer = |index: u8| {
                json!({
                    "id":if index==5&&mode=="wrong-id"{"replacement".to_owned()}else{format!("viewer-{index}")},
                    "user_id":"test-owner","name":format!("Study {index}"),"profile_index":index,
                    "pin_enabled":if index==1{s.primary_pin}else{mode!="pin-cleared"},
                    "uses_primary_addons":index==5&&s.shared,
                    "created_at":if index==5&&mode=="recreated"{"2025-01-02T10:00:00Z"}else{"2025-01-01T10:00:00Z"},
                    "updated_at":if index==5&&mode=="revision"||index==1&&s.primary_changed{"2026-10-01T00:00:00Z"}else{"2026-01-01T00:00:00Z"}
                })
            };
            if mode == "missing-primary" {
                json!([viewer(5)])
            } else {
                json!([viewer(1), viewer(5)])
            }
        }
        ("POST", "/rest/v1/rpc/sync_pull_home_catalog_settings") => {
            assert_eq!(body,json!({"p_profile_id":5,"p_platform":"home_catalog_shared"}));
            json!([])
        }
        ("POST", "/rest/v1/rpc/verify_profile_pin") => {
            assert_eq!(body["p_profile_id"], 5);
            json!([{"unlocked":true}])
        }
        (
            "POST",
            "/rest/v1/rpc/sync_pull_library"
            | "/rest/v1/rpc/sync_pull_watch_progress"
            | "/rest/v1/rpc/sync_pull_watched_items"
            | "/rest/v1/rpc/sync_pull_collections",
        ) => {
            assert_eq!(body["p_profile_id"], 5);
            json!([])
        }
        ("GET", "/rest/v1/addons") => {
            assert!(body.is_null());
            let pairs = u.query_pairs().collect::<BTreeMap<_, _>>();
            let index = if s.shared { 1 } else { 5 };
            assert_eq!(pairs["profile_id"], format!("eq.{index}"));
            assert_eq!(pairs["order"], "sort_order.asc");
            assert_eq!(
                pairs["select"],
                "user_id,profile_id,url,name,enabled,sort_order"
            );
            assert_eq!(pairs["limit"], "201");
            assert_eq!(pairs.len(), 4);
            s.tables.push(index);
            let row = |name: &str, url: &str, sort: i32, enabled: bool| {
                json!({
                    "profile_id":index,"user_id":"test-owner","name":name,"url":format!("{base}/{url}"),
                    "enabled":enabled,"sort_order":sort
                })
            };
            let mut rows = vec![
                row("Hidden Field", "b", 3, false),
                row("Field Notes", "a/?mode=one%2Ftwo&flag=1&flag=2", 1, true),
                row(
                    "Duplicate",
                    "a/manifest.json?mode=one%2Ftwo&flag=1&flag=2",
                    2,
                    true,
                ),
                row("Secret Auth Value", "a?mode=other", 4, true),
                row("token=never-print", "c", 5, true),
            ];
            match mode {
                "cross-owner" => rows[0]["user_id"] = "other".into(),
                "missing-owner" => {
                    rows[0].as_object_mut().unwrap().remove("user_id");
                }
                "cross-slot" => rows[2]["profile_id"] = 2.into(),
                "foreign-url" => rows[0]["url"] = "https://remote.invalid".into(),
                "invalid" => rows[0]["url"] = "file:///untrusted".into(),
                "dot" => rows[0]["url"] = format!("{base}/%2e%2e/path").into(),
                "malformed" => rows[0]["url"] = format!("{base}/bad%").into(),
                "userinfo" => rows[0]["url"] = base.replace("://", "://name@").into(),
                "fragment" => rows[0]["url"] = format!("{base}/a#fragment").into(),
                "changed" => rows[1]["url"] = format!("{base}/replacement").into(),
                "changed-after-table" => s.mode = "revision",
                "revoke" => s.shared = false,
                "cancel" => alive.store(false, Ordering::Release),
                "disabled" => rows[1]["enabled"] = false.into(),
                "too-many" => rows = vec![rows[0].clone(); 201],
                "large" => rows[0]["name"] = "z".repeat(1024 * 1024).into(),
                "missing-column" => status = 400,
                "denied" => status = 403,
                "offline" => status = 503,
                "redirect" => {
                    status = 302;
                    header = format!("Location: {base}/redirected\r\n")
                }
                "partial" => header = "Content-Range: 0-4/96\r\n".into(),
                "empty" => rows.clear(),
                _ => {}
            }
            Value::Array(rows)
        }
        _ => {
            s.unexpected += 1;
            status = 500;
            json!({})
        }
    };
    let value = data.to_string();
    drop(s);
    let _ = write!(
        socket,
        "HTTP/1.1 {status} Test\r\n{header}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{value}",
        value.len()
    );
}

impl Fixture {
    fn new() -> Self {
        net::isolate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let agent = net::client(4);
        let alive = Arc::new(AtomicBool::new(true));
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (closed, server, acts, request) =
            (stop.clone(), origin.clone(), state.clone(), alive.clone());
        let worker = thread::spawn(move || {
            while !closed.load(Ordering::Acquire) {
                if let Ok((socket, _)) = listener.accept() {
                    reply(socket, &server, &acts, &request)
                } else {
                    thread::sleep(Duration::from_millis(1))
                }
            }
        });
        let mut f = Self {
            origin,
            agent,
            alive,
            data: Data::default(),
            state,
            stop,
            worker: Some(worker),
        };
        let a:Account=serde_json::from_value(json!({"user":"test-owner","base":f.origin,
            "device":"test-device","client":"fixture-client","access":"fixture-access","expires":now()+3600000})).unwrap();
        let directory = Directory::resume(&f.agent, &f.alive, a).unwrap();
        let admission = directory
            .open(&f.agent, &f.alive, 5, "1234".into())
            .unwrap();
        assert_eq!(admission.apply(&mut f.data).unwrap(), 2);
        assert_eq!(f.data.active().identity.remote_index, Some(5));
        assert!(f.data.active().admitted && f.data.active().locked);
        assert!(f.state.lock().unwrap().tables.is_empty());
        f
    }
    fn mode(&self, mode: &'static str) {
        self.state.lock().unwrap().mode = mode
    }
    fn preview(&self) -> Result<Preview, String> {
        Request::start(&self.data)?.load(&self.agent, &self.alive)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let joined = self.worker.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
            assert_eq!(self.state.lock().unwrap().unexpected, 0)
        }
    }
}

#[test]
fn preview_requires_explicit_action_then_click_requires_fresh_proof() {
    let f = Fixture::new();
    let before = f.data.clone();
    let request = Request::start(&f.data).unwrap();
    assert!(f.state.lock().unwrap().tables.is_empty());
    let preview = request.load(&f.agent, &f.alive).unwrap();
    assert!(!preview.shared() && preview.current(&f.data));
    let rows = preview.rows();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].name, "Field Notes");
    assert_eq!(rows[1].name, "Hidden Field");
    assert_eq!(rows[2].name, "Add-on 3");
    assert_eq!(rows[3].name, "Add-on 4");
    assert!(rows.iter().all(|r| r.host == "127.0.0.1"));
    assert!(!rows[1].enabled);
    assert!(preview.select(&f.data, 1).is_err());
    assert!(preview.select(&f.data, 99).is_err());
    let click = preview.select(&f.data, 0).unwrap();
    assert_eq!(f.state.lock().unwrap().tables, [5]);
    let verified = click.verify(&f.agent, &f.alive).unwrap();
    assert_eq!(f.state.lock().unwrap().tables, [5, 5]);
    let chosen = verified.into_address(&f.data).unwrap();
    assert!(chosen == format!("{}/a/manifest.json?mode=one%2Ftwo&flag=1&flag=2", f.origin));
    assert!(f.data == before && f.data.active().addons.is_empty());
    f.mode("disabled");
    let disabled = f.preview().unwrap();
    assert!(!disabled.rows()[0].enabled && disabled.select(&f.data, 0).is_err());
}

#[test]
fn guest_lock_expiry_replaced_viewer_and_account_change_are_denied() {
    let mut f = Fixture::new();
    assert!(Request::start(&Data::default()).is_err());
    let preview = f.preview().unwrap();
    for mode in [
        "guest", "reopen", "revoked", "session", "locked", "remote", "rotated", "old", "shared",
    ] {
        let mut d = f.data.clone();
        match mode {
            "guest" => d.switch(1).unwrap(),
            "reopen" => {
                d = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
                d.active_mut().admitted = true;
            }
            "revoked" => d.active_mut().admitted = false,
            "session" => d.active_mut().account.as_mut().unwrap().device = "another".into(),
            "locked" => d.active_mut().locked = false,
            "remote" => d.active_mut().identity.remote_index = Some(4),
            "rotated" => d.active_mut().identity.revision = "2026-03-01T00:00:00Z".into(),
            "old" => d.active_mut().account.as_mut().unwrap().expires = 0,
            "shared" => d.active_mut().inherited_addons = true,
            _ => unreachable!(),
        }
        assert!(!preview.current(&d));
        assert!(preview.select(&d, 0).is_err());
    }
    let release = preview
        .select(&f.data, 0)
        .unwrap()
        .verify(&f.agent, &f.alive)
        .unwrap();
    f.data.active_mut().viewer_lifetime = Arc::new(());
    assert!(release.into_address(&f.data).is_err());
    f.data.active_mut().admitted = false;
    assert!(Request::start(&f.data).is_err())
}

#[test]
fn sharing_requires_exact_remote_grant_and_an_unlocked_primary() {
    let f = Fixture::new();
    f.state.lock().unwrap().shared = true;
    let preview = f.preview().unwrap();
    assert!(preview.shared());
    assert_eq!(f.state.lock().unwrap().tables, [1]);
    f.state.lock().unwrap().primary_changed = true;
    assert!(
        preview
            .select(&f.data, 0)
            .unwrap()
            .verify(&f.agent, &f.alive)
            .is_err()
    );
    f.state.lock().unwrap().primary_pin = true;
    assert!(f.preview().is_err());
    f.state.lock().unwrap().primary_pin = false;
    f.mode("missing-primary");
    assert!(f.preview().is_err());
    assert_eq!(f.state.lock().unwrap().tables, [1]);
    f.mode("revoke");
    assert!(f.preview().is_err());
    assert_eq!(f.state.lock().unwrap().tables, [1, 1]);
}

#[test]
fn identity_changes_or_remote_changes_after_click_cannot_substitute_a_manifest() {
    let f = Fixture::new();
    let preview = f.preview().unwrap();
    for mode in [
        "foreign-login",
        "wrong-id",
        "pin-cleared",
        "recreated",
        "revision",
    ] {
        f.mode(mode);
        assert!(
            preview
                .select(&f.data, 0)
                .unwrap()
                .verify(&f.agent, &f.alive)
                .is_err()
        )
    }
    assert_eq!(f.state.lock().unwrap().tables, [5]);
    for mode in ["changed", "disabled", "changed-after-table"] {
        f.mode(mode);
        assert!(
            preview
                .select(&f.data, 0)
                .unwrap()
                .verify(&f.agent, &f.alive)
                .is_err()
        )
    }
    f.mode("changed-after-table");
    assert!(f.preview().is_err());
}

#[test]
fn table_malformed_offline_redirect_or_incomplete_fails_closed_then_retry_works() {
    let f = Fixture::new();
    for mode in [
        "cross-owner",
        "missing-owner",
        "cross-slot",
        "foreign-url",
        "invalid",
        "dot",
        "malformed",
        "userinfo",
        "fragment",
        "too-many",
        "large",
        "missing-column",
        "denied",
        "offline",
        "redirect",
        "partial",
    ] {
        f.mode(mode);
        let error = f.preview().err().expect(mode);
        assert!(
            !error.contains("fixture") && !error.contains("never-print") && !error.contains("://")
        );
        if matches!(
            mode,
            "cross-owner" | "missing-column" | "missing-owner" | "cross-slot"
        ) {
            assert!(error.contains("owns"))
        }
    }
    f.mode("empty");
    assert!(f.preview().unwrap().rows().is_empty());
    f.mode("ok");
    assert_eq!(f.preview().unwrap().rows().len(), 4)
}
#[test]
fn cancellation_and_redirect_enabled_agents_stop_before_dispensing_an_address() {
    let f = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let before = f.state.lock().unwrap().auth_reads;
    assert!(
        Request::start(&f.data)
            .unwrap()
            .load(&f.agent, &cancelled)
            .is_err()
    );
    assert!(
        Request::start(&f.data)
            .unwrap()
            .load(&ureq::Agent::new_with_defaults(), &f.alive)
            .is_err()
    );
    assert_eq!(f.state.lock().unwrap().auth_reads, before);
    let preview = f.preview().unwrap();
    f.mode("cancel");
    assert!(
        preview
            .select(&f.data, 0)
            .unwrap()
            .verify(&f.agent, &f.alive)
            .is_err()
    );
    assert!(!f.alive.load(Ordering::Acquire));
}

#[test]
fn same_user_readmission_after_switch_must_not_revive_an_old_preview() {
    let mut f = Fixture::new();
    let preview = f.preview().unwrap();
    let verified = preview
        .select(&f.data, 0)
        .unwrap()
        .verify(&f.agent, &f.alive)
        .unwrap();
    let account = f.data.active().account.clone().unwrap();
    f.data.switch(1).unwrap();
    assert!(Request::start(&f.data).is_err());
    assert!(!preview.current(&f.data));
    let directory = Directory::resume(&f.agent, &f.alive, account).unwrap();
    let latest = directory
        .open(&f.agent, &f.alive, 5, "1234".into())
        .unwrap();
    assert_eq!(latest.apply(&mut f.data).unwrap(), 2);
    assert!(!preview.current(&f.data));
    assert!(verified.into_address(&f.data).is_err());
    assert!(f.preview().unwrap().current(&f.data))
}
