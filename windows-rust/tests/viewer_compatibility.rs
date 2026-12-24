//! Compatibility through the real account admission and sync boundary.
//! A synthetic service accepts only scoped reads. No player, disk profile or
//! server writes are required for these checks.
use kinno_windows::{
    model::{Data, Profile, now},
    net,
    service::{Account, viewers::Directory},
    sync::{Replica, Session},
};
use serde_json::{Value as V, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const SLOT: u8 = 5;
const LIB: &str = "sync_pull_library";
const RESUME: &str = "sync_pull_watch_progress";
const HISTORY: &str = "sync_pull_watched_items";
const SETS: &str = "sync_pull_collections";

#[derive(Default)]
struct Snapshot {
    saved: Vec<V>,
    resume: Vec<V>,
    watched: Vec<V>,
    sets: Vec<V>,
    requests: Vec<(&'static str, usize)>,
    fault: &'static str,
}
fn page(rows: &[V], offset: usize, length: usize) -> V {
    V::Array(rows.iter().skip(offset).take(length).cloned().collect())
}

impl Snapshot {
    fn reply(&mut self, route: &str, params: V) -> (u16, V) {
        if route == "GET /auth/v1/user" {
            return (
                200,
                json!({"id":"synthetic-owner","email":"remote@example.test"}),
            );
        }
        let op = route
            .strip_prefix("POST /rest/v1/rpc/")
            .expect("only account reads");
        if op == "sync_pull_profiles" {
            let changed = !self.requests.is_empty() && self.fault == "replaced";
            return (
                200,
                json!([{"profile_index":SLOT,"id":if changed{"replacement"}else{"viewer"},
                "user_id":"synthetic-owner","name":"Studio","pin_enabled":false,
                "created_at":"2025-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}]),
            );
        }
        assert_eq!(params["p_profile_id"], SLOT);
        let value = match op {
            LIB => {
                let offset = params["p_offset"].as_u64().unwrap() as usize;
                assert_eq!(
                    params,
                    json!({"p_limit":200,"p_offset":offset,"p_profile_id":SLOT})
                );
                self.requests.push((LIB, offset));
                if self.fault == "late" && offset > 0 {
                    return (503, json!({}));
                }
                if self.fault == "wrapper" {
                    return (200, json!({"items":[]}));
                }
                page(
                    &self.saved,
                    if self.fault == "repeated" { 0 } else { offset },
                    200,
                )
            }
            RESUME => {
                assert_eq!(params, json!({"p_limit":20000,"p_profile_id":SLOT}));
                self.requests.push((RESUME, 0));
                V::Array(self.resume.clone())
            }
            HISTORY => {
                let n = params["p_page"].as_u64().unwrap() as usize;
                assert!(n >= 1);
                assert_eq!(
                    params,
                    json!({"p_page":n,"p_page_size":200,"p_profile_id":SLOT})
                );
                self.requests.push((HISTORY, n));
                page(&self.watched, (n - 1) * 200, 200)
            }
            SETS => {
                assert_eq!(params, json!({"p_profile_id":SLOT}));
                self.requests.push((SETS, 0));
                V::Array(self.sets.clone())
            }
            "sync_pull_home_catalog_settings" => {
                assert_eq!(
                    params,
                    json!({"p_profile_id":SLOT,"p_platform":"home_catalog_shared"})
                );
                json!([])
            }
            _ => panic!("Unexpected endpoint"),
        };
        if self.fault == op {
            return (200, V::Null);
        }
        if op == SETS && self.fault == "single" {
            return (200, value[0].clone());
        }
        (200, value)
    }
}

fn serve(mut s: TcpStream, snapshot: &Mutex<Snapshot>) {
    s.set_nonblocking(false).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut input = BufReader::new(&s);
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    let route = line
        .trim_end()
        .strip_suffix(" HTTP/1.1")
        .unwrap()
        .to_owned();
    assert!(!route.contains('?'));
    let (mut auth, mut project, mut chunked, mut length) = (false, false, false, 0);
    loop {
        line.clear();
        input.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        let (k, v) = line.split_once(':').unwrap();
        match k.to_ascii_lowercase().as_str() {
            "authorization" => auth = v.trim() == "Bearer fixture-access",
            "apikey" => project = v.trim() == "fixture-client",
            "cookie" | "proxy-authorization" => panic!("Unexpected forwarded headers"),
            "content-length" => length = v.trim().parse::<usize>().unwrap(),
            "transfer-encoding" => chunked = v.trim() == "chunked",
            _ => {}
        }
    }
    assert!(auth && project && length < 8192);
    let mut body = vec![0; length];
    input.read_exact(&mut body).unwrap();
    if chunked {
        loop {
            line.clear();
            input.read_line(&mut line).unwrap();
            let size = usize::from_str_radix(line.trim(), 16).unwrap();
            assert!(size + body.len() < 8192);
            let mut chunk = vec![0; size + 2];
            input.read_exact(&mut chunk).unwrap();
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    }
    let params = if body.is_empty() {
        V::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    let (status, value) = snapshot.lock().unwrap().reply(&route, params);
    let response = serde_json::to_vec(&value).unwrap();
    let _ = write!(
        s,
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
        response.len()
    );
    let _ = s.write_all(&response);
}

struct Fixture {
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    account: Account,
    agent: ureq::Agent,
}

impl Fixture {
    fn new(wire: Snapshot) -> Self {
        net::isolate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let account=serde_json::from_value(json!({
            "base":origin,"user":"synthetic-owner","device":"isolated",
            "client":"fixture-client","access":"fixture-access","refresh":"unused","expires":now()+600_000,
        })).unwrap();
        let snapshot = Arc::new(Mutex::new(wire));
        let stop = Arc::new(AtomicBool::new(false));
        let (close, state) = (stop.clone(), snapshot.clone());
        let worker = thread::spawn(move || {
            while !close.load(Ordering::Acquire) {
                if let Ok((stream, _)) = listener.accept() {
                    serve(stream, &state)
                } else {
                    thread::sleep(Duration::from_millis(1))
                }
            }
        });
        Self {
            snapshot,
            stop,
            worker: Some(worker),
            account,
            agent: net::client(5),
        }
    }
    fn admit(&self, out: &mut Data) -> Result<(), String> {
        let active = AtomicBool::new(true);
        let directory = Directory::resume(&self.agent, &active, self.account.clone())?;
        let admission = directory.open(&self.agent, &active, SLOT, String::new())?;
        // Apply to a candidate just as Store::edit does. No filesystem state.
        let mut candidate = out.clone();
        let slot = admission.apply(&mut candidate)?;
        candidate.validate()?;
        assert_eq!(slot, 2);
        assert_eq!(candidate.active().identity.remote_index, Some(SLOT));
        assert!(candidate.profiles[0].account.is_none());
        *out = candidate;
        Ok(())
    }
    fn profile(&self) -> Profile {
        let mut data = Data::default();
        self.admit(&mut data).unwrap();
        data.profiles.remove(1)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap()
        }
    }
}
fn movie(id: &str) -> V {
    json!({"content_id":id,"content_type":"movie","name":"Example"})
}

fn episode(id: &str, when: u64) -> V {
    json!({"content_id":"tt101","content_type":"series","season":2,"episode":7,"video_id":id,
        "progress_key":"tt101_s2e7","position":45_000,"duration":180_000,"last_watched":when})
}

fn collection(id: &str) -> V {
    json!({"id":id,"title":"Sample","pinToTop":true,"viewMode":"TABBED_GRID","folders":[
        {"id":"folder","title":"","hideTitle":true,"catalogSources":[
            {"addonId":"fixture","catalogId":"group","type":"movie","genre":"Mystery"}
        ],"future":{"preserve":true}}
    ]})
}
fn sets(entries: V) -> Vec<V> {
    vec![json!({"profile_id":SLOT,"user_id":"synthetic-owner","collections_json":entries})]
}

#[test]
fn equivalent_legacy_progress_ids_use_newest_timestamp() {
    let older = episode("old-video", 1_700_000_000_000);
    let mut newer = episode("new-video", 1_700_000_001_000);
    newer["position"] = json!(66_000);
    for resume in [vec![newer.clone(), older.clone()], vec![older, newer]] {
        let mut p = Fixture::new(Snapshot {
            resume,
            ..Default::default()
        })
        .profile();
        assert_eq!(p.progress.len(), 1, "{:?}", p.replica.incomplete);
        assert_eq!(p.progress.values().next().unwrap().position_ms, 66_000);
        assert_eq!(p.replica.incomplete.progress, 1);
        assert!(Replica::enable(&mut p).is_err());
    }
}

#[test]
fn equivalent_legacy_saved_aliases_do_not_hide_different_rows() {
    let mut alias = movie("tt101");
    alias["content_type"] = json!("film");
    let mut p = Fixture::new(Snapshot {
        saved: vec![movie("tt101"), alias, movie("tt102")],
        ..Default::default()
    })
    .profile();
    assert_eq!(p.saved.len(), 2);
    assert!(p.saved.contains("movie:tt101") && p.saved.contains("movie:tt102"));
    assert_eq!(p.replica.incomplete.saved, 1);
    assert!(Replica::enable(&mut p).is_err());
}

#[test]
fn exact_page_multiple_fetches_empty_tail_and_history_pages_start_at_one() {
    let f = Fixture::new(Snapshot {
        saved: (0..400).map(|i| movie(&format!("saved-{i}"))).collect(),
        watched: (0..401).map(|i| movie(&format!("history-{i}"))).collect(),
        ..Default::default()
    });
    let p = f.profile();
    assert_eq!(p.saved.len(), 400);
    assert_eq!(p.progress.len(), 401);
    assert!(p.replica.incomplete.clear());
    assert_eq!(
        f.snapshot.lock().unwrap().requests,
        [
            (LIB, 0),
            (LIB, 200),
            (LIB, 400),
            (RESUME, 0),
            (HISTORY, 1),
            (HISTORY, 2),
            (HISTORY, 3),
            (SETS, 0)
        ]
    );
}

#[test]
fn real_wire_defaults_sentinels_calendar_timestamps_and_media_kinds() {
    let wire = Snapshot {
        saved: vec![
            json!({"content_id":"tt101","content_type":"tvshow","name":"Name","genres":["Drama"],"added_at":"2024-02-29T12:34:56Z"}),
            json!({"content_id":"tmdb:23","content_type":"film","added_at":"1709210096"}),
            json!({"content_id":"kitsu:87","content_type":"anime","added_at":null}),
            json!({"content_id":"tt900","content_type":"other","added_at":1709210096000_i64}),
        ],
        resume: vec![
            json!({"content_id":"tt101","content_type":"show","video_id":"special","season":0,"episode":2,
                "position":12_000,"duration":-9223372036854775807_i64,"last_watched":"1709210096000"}),
            json!({"content_id":"tmdb:23","content_type":"movie","season":-1,"episode":-1,
                "duration":-1,"last_watched":null}),
            json!({"content_id":"tt222","content_type":"movie","video_id":"tt222"}),
            episode("release", 1_709_210_095_000),
        ],
        watched: vec![
            json!({"content_id":"tt101","content_type":"episode","season":2,"episode":7,"watched_at":20240229123456_i64}),
            json!({"content_id":"kitsu:87","content_type":"anime","watched_at":"2024-02-29T12:34:56+00:00"}),
        ],
        sets: sets(json!(
            serde_json::to_string(&[collection("first")]).unwrap()
        )),
        ..Default::default()
    };
    let p = Fixture::new(wire).profile();
    assert!(p.replica.incomplete.clear(), "{:?}", p.replica.incomplete);
    assert_eq!(p.saved.len(), 4);
    assert_eq!(p.replica.added["series:tt101"], 1_709_210_096_000);
    assert_eq!(p.replica.added["movie:tmdb:23"], 1_709_210_096_000);
    assert_eq!(p.replica.added["anime:kitsu:87"], 0);
    assert_eq!(p.replica.keys["series:tt101|special"], "tt101_s0e2");
    assert_eq!(p.progress["series:tt101|special"].duration_ms, 0);
    assert_eq!(p.progress["series:tt101|special"].position_ms, 12_000);
    assert_eq!(p.replica.keys["movie:tmdb:23|tmdb:23"], "tmdb:23");
    assert_eq!(p.progress["movie:tt222|tt222"].duration_ms, 0);
    let watched = &p.progress["series:tt101|release"];
    assert!(watched.completed);
    assert_eq!(watched.updated_ms, 1_709_210_096_000);
    assert_eq!(watched.position_ms, 180_000);
    assert_eq!(
        p.progress["anime:kitsu:87|kitsu:87"].updated_ms,
        watched.updated_ms
    );
    assert_eq!(p.replica.collections, [collection("first")]);
    assert_eq!(p.shelves[0].id, "collection_first");
}

#[test]
fn malformed_rows_are_quarantined_without_suppressing_healthy_sections() {
    let mut partial = collection("bad-folder");
    partial["folders"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"rejected","title":"Invalid","sources":[null]}));
    let f = Fixture::new(Snapshot {
        saved: vec![
            movie("tt1"),
            json!({"content_type":"film","content_id":"tt2","added_at":"not a timestamp"}),
            json!({"content_type":"movie","content_id":null}),
            movie("srv1:private"),
            movie("bad|id"),
        ],
        resume: vec![
            episode("valid", 1_700_000_000_000),
            json!({"content_id":"tt3","content_type":"movie","position":200,"duration":100}),
            json!({"content_id":"tt4","content_type":"movie","duration":-123}),
            json!({"content_id":"tt5","content_type":"movie","last_watched":"not-a-date"}),
            json!({"content_id":"tt6","content_type":"movie","video_id":"invalid|key"}),
        ],
        watched: vec![
            movie("tt7"),
            json!({"content_type":"movie","content_id":"tt8","watched_at":20240230123456_i64}),
            json!({"content_type":"series","content_id":"tt9","season":-2,"episode":3}),
        ],
        sets: sets(json!([partial,collection("valid"),collection("valid"),{"id":"broken"}])),
        ..Default::default()
    });
    let mut p = f.profile();
    let count = p.replica.incomplete;
    assert_eq!(
        (
            count.saved,
            count.progress,
            count.watched,
            count.collections
        ),
        (4, 4, 2, 3)
    );
    assert_eq!(p.saved.len(), 2);
    assert_eq!(p.replica.added["movie:tt2"], 0);
    assert_eq!(p.progress.len(), 2);
    assert!(p.progress["movie:tt7|tt7"].completed);
    assert_eq!(p.replica.collections.len(), 2);
    assert_eq!(
        p.replica.collections[0]["folders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        p.replica.collections[0]["folders"][0]["future"]["preserve"],
        true
    );
    assert!(!p.replica.enabled && !p.replica.automatic);
    assert!(Session::start(&p).is_err() && Replica::enable(&mut p).is_err());
    let message = count.message();
    for bad in [
        "tt1",
        "invalid|key",
        "fixture-access",
        "private",
        "not-a-date",
    ] {
        assert!(!message.contains(bad))
    }
    assert!(message.contains("saved titles (4)") && message.contains("collections (3)"));
}

#[test]
fn ambiguous_episode_and_progress_keys_reject_all_conflicting_rows() {
    for conflict in ["content", "episode", "video"] {
        let mut second = episode("second", 1_700_000_500_000);
        match conflict {
            "content" => second["content_id"] = json!("tt202"),
            "episode" => second["episode"] = json!(8),
            _ => {
                second["video_id"] = json!("first");
                second["episode"] = json!(8);
                second["progress_key"] = json!("tt101_s2e8");
            }
        }
        let p = Fixture::new(Snapshot {
            resume: vec![episode("first", 1_700_000_000_000), second],
            watched: vec![movie("tt1000")],
            ..Default::default()
        })
        .profile();
        assert_eq!(p.replica.incomplete.progress, 2);
        assert_eq!(p.progress.len(), 1);
        assert!(p.progress["movie:tt1000|tt1000"].completed);
        assert!(Session::start(&p).is_err());
    }
}

#[test]
fn retry_retains_user_edits_and_recovery_requires_explicit_sync() {
    let f = Fixture::new(Snapshot {
        saved: vec![movie("tt1")],
        resume: vec![episode("video", 1_700_000_000_000)],
        sets: sets(json!([collection("existing")])),
        ..Default::default()
    });
    let mut data = Data::default();
    f.admit(&mut data).unwrap();
    let p = data.active_mut();
    Replica::enable(p).unwrap();
    p.replica.automatic = true;
    let session = Session::start(p).unwrap();
    Replica::saved(p, "movie:tt1", false);
    let key = "series:tt101|video";
    p.pending.insert(key.into());
    p.progress.get_mut(key).unwrap().position_ms = 91_000;
    let mut broken = collection("existing");
    broken["folders"][0]["sources"] = json!("wrong");
    {
        let mut wire = f.snapshot.lock().unwrap();
        wire.resume[0]["last_watched"] = json!(1_710_000_000_000_i64);
        wire.sets = sets(json!([broken, collection("second")]));
    }
    f.admit(&mut data).unwrap();
    let p = data.active();
    assert!(p.replica.incomplete.collections > 0);
    assert!(!p.replica.enabled && !p.replica.automatic && !session.current(p));
    assert!(!p.saved.contains("movie:tt1"));
    assert_eq!(p.progress[key].position_ms, 91_000);
    assert!(p.pending.contains(key));
    assert_eq!(
        p.replica.collections,
        [collection("existing"), collection("second")]
    );
    {
        let mut wire = f.snapshot.lock().unwrap();
        wire.sets = sets(json!([]));
        wire.resume.clear();
    }
    f.admit(&mut data).unwrap();
    let p = data.active_mut();
    assert!(p.replica.incomplete.clear());
    assert!(!p.replica.enabled && !p.replica.automatic);
    assert_eq!(p.replica.collections.len(), 2);
    assert_eq!(p.progress[key].position_ms, 91_000);
    assert!(!p.saved.contains("movie:tt1"));
    Replica::enable(p).unwrap();
    assert!(Session::start(p).is_ok());
    assert!(!p.replica.automatic);
}

#[test]
fn all_four_scoped_sections_reject_wrong_owner_or_remote_slot() {
    for wrong in [
        json!({"user_id":"not-owner"}),
        json!({"profile_id":2}),
        json!({"profile_id":"5"}),
    ] {
        for section in [LIB, RESUME, HISTORY, SETS] {
            let mut wire = Snapshot::default();
            let rows = match section {
                LIB => &mut wire.saved,
                RESUME => &mut wire.resume,
                HISTORY => &mut wire.watched,
                _ => &mut wire.sets,
            };
            rows.push(wrong.clone());
            let f = Fixture::new(wire);
            let mut data = Data::default();
            let prior = serde_json::to_value(&data).unwrap();
            assert!(f.admit(&mut data).is_err());
            assert!(serde_json::to_value(&data).unwrap() == prior);
        }
    }
}

#[test]
fn late_page_failure_repeated_page_wrong_shape_and_viewer_replacement_do_not_commit() {
    for fault in ["late", "repeated", "wrapper", "replaced"] {
        let f = Fixture::new(Snapshot {
            saved: (0..201).map(|i| movie(&format!("id-{i}"))).collect(),
            fault,
            ..Default::default()
        });
        let mut data = Data::default();
        data.active_mut().saved.insert("movie:keep".into());
        let prior = serde_json::to_value(&data).unwrap();
        let err = f.admit(&mut data).unwrap_err();
        assert!(!err.contains("fixture-access"));
        if fault == "wrapper" {
            assert!(err.contains("incomplete viewing data"))
        }
        assert!(serde_json::to_value(&data).unwrap() == prior);
    }
}

#[test]
fn admission_does_not_broaden_the_write_capable_sync_contract() {
    for (tag, wire) in [
        (
            "date",
            Snapshot {
                saved: vec![
                    json!({"content_id":"tt1","content_type":"movie","added_at":"2024-01-02T03:04:05Z"}),
                ],
                ..Default::default()
            },
        ),
        (
            "absent",
            Snapshot {
                resume: vec![movie("tt1")],
                ..Default::default()
            },
        ),
        (
            "sentinel",
            Snapshot {
                resume: vec![
                    json!({"content_id":"tt1","content_type":"movie","season":-1,"episode":-1,"position":1,"duration":-1}),
                ],
                ..Default::default()
            },
        ),
        (
            "nested",
            Snapshot {
                sets: sets(json!("[]")),
                ..Default::default()
            },
        ),
    ] {
        let f = Fixture::new(wire);
        let mut p = f.profile();
        assert!(p.replica.incomplete.clear());
        Replica::enable(&mut p).unwrap();
        let mut candidate = p.clone();
        let step = Session::start(&p)
            .unwrap()
            .pull(&f.agent, &AtomicBool::new(true))
            .and_then(|r| r.reconcile(&mut candidate));
        assert!(
            step.is_err(),
            "unexpectedly created a send plan from {tag} compatibility data"
        );
        assert!(Session::start(&p).unwrap().current(&p));
    }
}

#[test]
fn null_result_marks_exactly_one_section_unread_and_prevents_sending() {
    for fault in [LIB, RESUME, HISTORY, SETS] {
        let f = Fixture::new(Snapshot {
            saved: vec![movie("tt1")],
            resume: vec![episode("video", 1_700_000_000_000)],
            watched: vec![movie("tt2")],
            sets: sets(json!([collection("existing")])),
            ..Default::default()
        });
        let mut data = Data::default();
        f.admit(&mut data).unwrap();
        let p = data.active_mut();
        Replica::enable(p).unwrap();
        p.replica.automatic = true;
        f.snapshot.lock().unwrap().fault = fault;
        let session = Session::start(p).unwrap();
        assert!(
            session
                .clone()
                .pull(&f.agent, &AtomicBool::new(true))
                .is_err()
        );
        f.admit(&mut data).unwrap();
        let p = data.active_mut();
        assert!(!session.current(p));
        assert!(!p.replica.enabled && !p.replica.automatic);
        let count = p.replica.incomplete;
        assert_eq!(
            [
                count.saved,
                count.progress,
                count.watched,
                count.collections
            ],
            [LIB, RESUME, HISTORY, SETS].map(|section| usize::from(fault == section))
        );
        assert!(Replica::enable(p).is_err());
        assert_eq!(p.progress.len(), 2);
        assert_eq!(p.saved.len(), 1);
        assert_eq!(p.replica.collections.len(), 1);
    }
}

#[test]
fn single_collection_record_supported_only_for_verified_read() {
    let f = Fixture::new(Snapshot {
        sets: sets(json!([collection("single")])),
        fault: "single",
        ..Default::default()
    });
    let mut p = f.profile();
    assert_eq!(p.replica.collections, [collection("single")]);
    assert!(p.replica.incomplete.clear());
    Replica::enable(&mut p).unwrap();
    let session = Session::start(&p).unwrap();
    assert!(session.pull(&f.agent, &AtomicBool::new(true)).is_err());
    f.snapshot.lock().unwrap().sets[0]["profile_id"] = json!(2);
    assert!(f.admit(&mut Data::default()).is_err());
}

#[test]
fn reopening_same_verified_viewer_invalidates_old_sync_work() {
    let f = Fixture::new(Snapshot::default());
    let mut data = Data::default();
    f.admit(&mut data).unwrap();
    Replica::enable(data.active_mut()).unwrap();
    let session = Session::start(data.active()).unwrap();
    let prior = data.active().clone();
    assert!(session.current(&prior));
    f.admit(&mut data).unwrap();
    assert!(data.active().replica.enabled);
    assert!(Session::start(data.active()).is_ok());
    assert!(!session.current(data.active()));
    drop(prior);
    let before = f.snapshot.lock().unwrap().requests.len();
    assert!(session.pull(&f.agent, &AtomicBool::new(true)).is_err());
    assert_eq!(f.snapshot.lock().unwrap().requests.len(), before);
}
