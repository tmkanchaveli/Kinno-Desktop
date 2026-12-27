//! Protocol contracts over TCP, using only synthetic loopback data. Never
//! toggle the process-global isolation flag in library tests.
use super::*;
mod actions;
mod debrid;
mod plugins;
mod refresh;
mod tracking;
mod trakt37;
mod trakt49;
use crate::storage::Store;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::atomic::Ordering,
    thread,
    time::Duration,
};

struct Call {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}
impl Call {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn route(&self) -> &str {
        self.path.split('?').next().unwrap()
    }
    fn read(socket: &TcpStream) -> Self {
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap().to_owned();
        let path = parts.next().unwrap().to_owned();
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            let (k, v) = line.split_once(':').unwrap();
            headers.insert(k.to_ascii_lowercase(), v.trim().to_owned());
        }
        let mut body = vec![];
        if let Some(len) = headers.get("content-length") {
            body.resize(len.parse().unwrap(), 0);
            reader.read_exact(&mut body).unwrap();
        } else if headers.contains_key("transfer-encoding") {
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                let len = usize::from_str_radix(line.trim(), 16).unwrap();
                if len == 0 {
                    break;
                }
                let n = body.len();
                body.resize(n + len, 0);
                reader.read_exact(&mut body[n..]).unwrap();
                reader.read_exact(&mut [0u8; 2]).unwrap();
            }
        }
        Self {
            method,
            path,
            headers,
            body,
        }
    }
}
type Answer = (u16, Value, &'static str);
fn ok(data: Value) -> Answer {
    (200, data, "")
}
fn err(code: u16) -> Answer {
    (code, json!({"detail":"private-diagnostic"}), "")
}
struct Server {
    base: String,
    stopping: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<usize>>,
}
impl Server {
    fn new(mut respond: impl FnMut(Call) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stopping = Arc::new(AtomicBool::new(false));
        let end = stopping.clone();
        let worker = thread::spawn(move || {
            let mut count = 0;
            while !end.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let call = Call::read(&socket);
                let (code, value, extra) = respond(call);
                let payload = value.to_string();
                let _ = write!(
                    &mut socket,
                    "HTTP/1.1 {code} test\r\nConnection: close\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{payload}",
                    payload.len()
                );
                count += 1;
            }
            count
        });
        Self {
            base,
            stopping,
            worker: Some(worker),
        }
    }
    fn finish(&mut self) -> usize {
        self.stopping.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap()
    }
    fn run(&self, mut job: Job) -> Result<Reply> {
        if matches!(job.request, Request::Begin) {
            job.login.fixture = Some(self.base.clone());
        }
        assert!(job.login.fixture.as_deref() == Some(&self.base));
        job.run(&net::client(4), &AtomicBool::new(true))
    }
    fn apply(&self, job: Job, p: &mut Profile) -> Outcome {
        self.run(job).unwrap().apply(p).unwrap()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if self.worker.is_some() && !thread::panicking() {
            self.finish();
        } else {
            self.stopping.store(true, Ordering::Release);
        }
    }
}
fn identity() -> Answer {
    ok(json!({"user":{"ids":{"trakt":4},"username":"viewer"}}))
}
fn account(s: &Server, provider: Provider) -> Profile {
    let mut p = Profile::new(1, "Test");
    let a = Account {
        login: Login {
            subject: "4".into(),
            client: "unit".into(),
            access: "unit-access".into(),
            refresh: "unit-refresh".into(),
            fixture: Some(s.base.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    p.tracking.accounts.insert(provider, a);
    p
}
fn movie() -> Title {
    Title {
        id: "tt1234567".into(),
        kind: "movie".into(),
        name: "Test".into(),
        ..Default::default()
    }
}
fn episode() -> Title {
    Title {
        id: "tt2222222".into(),
        kind: "series".into(),
        name: "Series".into(),
        episodes: vec![Episode {
            id: "tt2222222:1:3".into(),
            season: 1,
            number: 3,
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn trakt_code_pending_slowdown_identity_and_profile_binding() {
    let mut polls = 0;
    let mut server = Server::new(move |c| {
        if c.route().starts_with("/oauth") {
            assert!(!c.headers.contains_key("authorization"));
            assert_eq!(c.method, "POST");
        }
        match c.route() {
            "/oauth/device/code" => {
                ok(json!({"user_code":"AB-1","device_code":"opaque","expires_in":300,"interval":1}))
            }
            "/oauth/device/token" => {
                assert!(
                    c.json()["code"] == "opaque"
                        && c.json()["client_id"] == "unit"
                        && c.json()["client_secret"] == "private"
                );
                polls += 1;
                match polls {
                    1 => err(400),
                    2 => (429, json!({}), "Retry-After: 9\r\n"),
                    _ => ok(
                        json!({"access_token":"rotated","refresh_token":"rotated-r","expires_in":3600}),
                    ),
                }
            }
            "/users/settings" => {
                assert!(c.headers["authorization"] == "Bearer rotated");
                assert!(
                    c.headers["trakt-api-version"] == "2" && c.headers["trakt-api-key"] == "unit"
                );
                identity()
            }
            _ => panic!(),
        }
    });
    let mut p = Profile::new(1, "Test");
    let other = Profile::new(1, "Test");
    let first = Job::connect(&p, Trakt, "unit", "private").unwrap();
    assert!(Job::connect(&p, Trakt, "unit", "").is_err());
    let Outcome::Device(mut d) = server.apply(first, &mut p) else {
        panic!()
    };
    assert_eq!(d.code, "AB-1");
    assert_eq!(d.url, "https://trakt.tv/activate");
    assert!(Job::poll(&other, &d).is_err());
    assert!(matches!(
        server.apply(Job::poll(&p, &d).unwrap(), &mut p),
        Outcome::Device(_)
    ));
    for attempt in 1..=2 {
        d.next_ms = 0;
        let Outcome::Device(next) = server.apply(Job::poll(&p, &d).unwrap(), &mut p) else {
            panic!()
        };
        if attempt == 2 {
            assert!(next.next_ms >= now() + 8000);
        }
        d = next;
    }
    d.next_ms = 0;
    assert!(matches!(
        server.apply(Job::poll(&p, &d).unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(p.tracking.connected(Trakt));
    assert_eq!(p.tracking.name(Trakt), Some("viewer"));
    assert!(Job::poll(&p, &d).is_err());
    assert_eq!(server.finish(), 5);
}

#[test]
fn trakt_pages_lists_history_playback_and_explicit_projection() {
    let mut s = Server::new(|c| {
        let movie = json!({"title":"Film","runtime":100,"ids":{"imdb":"tt1234567","tmdb":8}});
        let show = json!({"title":"Series","ids":{"imdb":"tt2222222"}});
        match c.route() {
            "/users/settings" => identity(),
            "/users/me/watchlist/movies/rank" => {
                let item = if c.path.contains("page=1&") {
                    movie
                } else {
                    json!({"title":"Film 2","ids":{"tmdb":9}})
                };
                (
                    200,
                    json!([{"movie":item}]),
                    "X-Pagination-Page-Count: 2\r\n",
                )
            }
            "/users/me/lists" => ok(json!([{"ids":{"trakt":7},"name":"Personal"}])),
            "/users/me/lists/7/items/show" => ok(json!([{"show":show}])),
            "/sync/last_activities" => err(404),
            "/sync/history/movies" => {
                ok(json!([{"movie":movie,"watched_at":"2021-01-01T00:00:00Z"}]))
            }
            "/sync/history/episodes" => ok(
                json!([{"show":show,"episode":{"season":1,"number":3},"watched_at":"2022-01-01T00:00:00Z"}]),
            ),
            "/sync/playback/movies" => {
                ok(json!([{"movie":movie,"progress":30,"paused_at":"2024-01-01T00:00:00Z"}]))
            }
            "/sync/playback/episodes" => ok(
                json!([{"show":show,"episode":{"season":1,"number":4},"progress":35,"paused_at":"2024-01-01T00:00:00Z"}]),
            ),
            "/users/me/watchlist/shows/rank" | "/users/me/lists/7/items/movie" => ok(json!([])),
            _ => panic!(),
        }
    });
    let mut p = account(&s, Trakt);
    let reply = s.run(Job::sync(&p, Trakt).unwrap()).unwrap();
    assert!(matches!(
        reply.apply(&mut p).unwrap(),
        Outcome::Synced {
            titles: 3,
            progress: 3
        }
    ));
    assert!(p.saved.is_empty() && p.progress.is_empty());
    let snap = p.tracking.snapshot(Trakt).unwrap();
    assert_eq!(snap.lists[0].titles.len(), 2);
    assert_eq!(snap.lists[1].id, "7");
    let key = "movie:tt1234567|tt1234567";
    assert_eq!(snap.progress[key].position_ms, 1800000);
    assert!(!snap.progress[key].completed);
    assert_eq!(snap.percent["series:tt2222222|tt2222222:1:4"], 35.);
    assert!(project(&mut p, Trakt).is_err());
    p.tracking.library = Some(Trakt);
    project(&mut p, Trakt).unwrap();
    assert_eq!(p.saved.len(), 3);
    assert!(p.progress.is_empty());
    p.record(
        key,
        Progress {
            updated_ms: 1,
            position_ms: 100,
            ..Default::default()
        },
    );
    p.tracking.progress = Some(Trakt);
    project(&mut p, Trakt).unwrap();
    assert_eq!(p.progress[key].position_ms, 100);
    assert!(p.pending.contains(key));
    assert_eq!(p.conflicts[key].position_ms, 1800000);
    assert!(p.progress["series:tt2222222|tt2222222:1:3"].completed);
    assert!(!p.progress.contains_key("series:tt2222222|tt2222222:1:4"));
    assert!(p.replica.saved_dirty.is_empty());
    assert_eq!(s.finish(), 12);
}

#[test]
fn token_rotation_survives_later_failure_without_overwriting_snapshot() {
    let mut s = Server::new(|c| match c.route() {
        "/oauth/token" => {
            assert!(!c.headers.contains_key("authorization"));
            assert!(c.json()["grant_type"] == "refresh_token");
            ok(json!({"access_token":"rotated","refresh_token":"new-r","expires_in":3000}))
        }
        "/users/settings" => {
            assert!(c.headers["authorization"] == "Bearer rotated");
            identity()
        }
        "/users/me/watchlist/movies/rank" if c.path.contains("page=1&") => (
            200,
            json!([{"movie":{"ids":{"imdb":"tt1111111"}}}]),
            "X-Pagination-Page-Count: 2\r\n",
        ),
        "/users/me/watchlist/movies/rank" => err(503),
        _ => panic!(),
    });
    let mut p = account(&s, Trakt);
    let a = p.tracking.accounts.get_mut(&Trakt).unwrap();
    a.login.expires_ms = 1;
    a.snapshot = Some(ArcSnapshot(Arc::new(Snapshot {
        synced_ms: 4,
        ..Default::default()
    })));
    let Outcome::Failed(error) = s.apply(Job::sync(&p, Trakt).unwrap(), &mut p) else {
        panic!()
    };
    assert!(!error.contains("private-diagnostic"));
    assert!(p.tracking.accounts[&Trakt].login.refresh == "new-r");
    assert_eq!(p.tracking.snapshot(Trakt).unwrap().synced_ms, 4);
    assert_eq!(s.finish(), 4);
}

#[test]
fn queue_persists_reservation_and_prevents_replaying_ambiguous_writes() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => identity(),
        "/sync/watchlist" => {
            assert!(c.json()["movies"][0]["ids"]["imdb"] == "tt1234567");
            err(503)
        }
        "/scrobble/pause" => {
            let v = c.json();
            assert!(
                v["episode"]["number"] == 3
                    && v["progress"] == 45.0
                    && v["show"]["ids"]["imdb"] == "tt2222222"
            );
            ok(json!({"action":"pause","progress":45.0,"episode":{"season":1,"number":3}}))
        }
        _ => panic!(),
    });
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let mut p = account(&s, Trakt);
    let t = episode();
    for _ in 0..2 {
        p.tracking
            .enqueue(Trakt, &movie(), None, Action::Watchlist(true))
            .unwrap();
    }
    p.tracking
        .enqueue(
            Trakt,
            &t,
            t.episodes.first(),
            Action::Scrobble(Phase::Pause, 45.),
        )
        .unwrap();
    assert_eq!(p.tracking.pending(Trakt), 2);
    store
        .edit(move |d| {
            *d.active_mut() = p;
            Ok(())
        })
        .unwrap();
    let job = store.edit(|d| Job::send(d.active_mut(), Trakt)).unwrap();
    let bytes = std::fs::read(dir.path().join("kinno.state")).unwrap();
    assert!(bytes.starts_with(crate::storage::PREFIX) && !bytes.windows(11).any(|w| w == b"unit-access"));
    let reply = s.run(job).unwrap();
    assert!(matches!(
        store.edit(|d| reply.apply(d.active_mut())).unwrap(),
        Outcome::Failed(_)
    ));
    drop(store);
    let mut store = Store::open(dir.path()).unwrap();
    assert!(store.data().active().tracking.uncertain(Trakt));
    assert!(store.edit(|d| Job::send(d.active_mut(), Trakt)).is_err());
    assert!(
        store
            .edit(|d| d.active_mut().tracking.disconnect(Trakt))
            .is_err()
    );
    store
        .edit(|d| d.active_mut().tracking.resolve(Trakt, false))
        .unwrap();
    let job = store.edit(|d| Job::send(d.active_mut(), Trakt)).unwrap();
    let response = s.run(job).unwrap();
    assert!(matches!(
        store.edit(|d| response.apply(d.active_mut())).unwrap(),
        Outcome::Sent
    ));
    assert_eq!(store.data().active().tracking.pending(Trakt), 0);
    assert_eq!(s.finish(), 4)
}
#[test]
fn per_slot_migration_keeps_payload_inert_and_does_not_inherit_authorizations() {
    use crate::storage::Legacy;
    let mut legacy = Legacy::new();
    let auth = legacy.entry("nuvio_trakt_auth".into()).or_default();
    auth.insert("trakt_auth".into(),json!({"accessToken":"import-access","refreshToken":"unit-refresh","userSlug":"account-a","createdAt":1,"expiresIn":200}).to_string());
    auth.insert(
        "trakt_auth_payload_3".into(),
        json!({"pendingDeviceCode":"pending-code"}).to_string(),
    );
    let settings = legacy.entry("nuvio_trakt_settings".into()).or_default();
    settings.insert(
        "trakt_settings_1".into(),
        json!({"librarySourceMode":"TRAKT","watchProgressSource":"ANILIST"}).to_string(),
    );
    settings.insert(
        "trakt_settings_2".into(),
        json!({"librarySourceMode":"LOCAL","watchProgressSource":"NUVIO_SYNC"}).to_string(),
    );
    let mut p = Profile::new(1, "A");
    migrate(&mut p, &legacy).unwrap();
    assert_eq!(p.tracking.library, Some(Trakt));
    assert_eq!(p.tracking.progress, Some(AniList));
    assert!(p.tracking.imported(Trakt) && !p.tracking.connected(Trakt));
    assert!(!serde_json::to_string(&p).unwrap().contains("import-access"));
    let mut q = Profile::new(2, "B");
    q.inherited_addons = true;
    migrate(&mut q, &legacy).unwrap();
    assert_eq!(q.tracking.library, None);
    assert_eq!(q.tracking.progress, None);
    assert!(!q.tracking.imported(Trakt));
    assert!(Job::restore(&q, Trakt, &legacy, "unit", "").is_err());
    let mut r = Profile::new(3, "C");
    migrate(&mut r, &legacy).unwrap();
    assert!(!r.tracking.imported(Trakt));
    p.tracking.disconnect(Trakt).unwrap();
    assert!(!p.tracking.imported(Trakt));
}

#[test]
fn simkl_pin_bootstrap_watched_only_and_resume() {
    let mut s = Server::new(|c| {
        assert!(c.path.contains("client_id=unit") && c.path.contains("app-name=Kinno"));
        match c.route() {
            "/oauth/pin" => ok(
                json!({"result":"OK","user_code":"1234","verification_uri":"https://simkl.com/pin"}),
            ),
            "/oauth/pin/1234" => ok(json!({"result":"OK","access_token":"unit-token"})),
            "/users/settings" => {
                assert_eq!(c.method, "POST");
                assert!(c.headers["authorization"] == "Bearer unit-token");
                ok(json!({"account":{"id":11},"user":{"name":"Viewer"}}))
            }
            "/sync/all-items" => ok(
                json!({"shows":[{"show":{"title":"Show","ids":{"simkl":42}},"status":"watching","seasons":[{"number":2,
                "episodes":[{"number":3,"watched_at":"2023-01-01T00:00:00Z"},{"number":4}]}]}],"movies":[],"anime":[]}),
            ),
            "/sync/playback" => ok(
                json!([{"show":{"title":"Show","ids":{"simkl":42}},"episode":{"season":2,"number":4,"runtime":30},"paused_at":"2024-01-01T00:00:00Z","progress":25}]),
            ),
            _ => panic!(),
        }
    });
    let mut p = Profile::new(1, "A");
    let Outcome::Device(mut device) = s.apply(Job::connect(&p, Simkl, "unit", "").unwrap(), &mut p)
    else {
        panic!()
    };
    device.next_ms = 0;
    assert!(matches!(
        s.apply(Job::poll(&p, &device).unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, Simkl).unwrap(), &mut p),
        Outcome::Synced {
            titles: 1,
            progress: 2
        }
    ));
    let snap = p.tracking.snapshot(Simkl).unwrap();
    assert!(snap.progress["series:simkl:42|simkl:42:2:3"].completed);
    assert_eq!(
        snap.progress["series:simkl:42|simkl:42:2:4"].position_ms,
        450_000
    );
    assert_eq!(s.finish(), 6);
}

#[test]
fn mdblist_form_oauth_user_id_and_cursor_paging() {
    let mut s = Server::new(|c| match c.route() {
        "/oauth/device-authorization/" => {
            assert!(c.headers["content-type"] == "application/x-www-form-urlencoded");
            assert!(String::from_utf8_lossy(&c.body).contains("client_id=test%2Bclient"));
            ok(
                json!({"verification_uri":"https://mdblist.com/device","device_code":"hidden-code","user_code":"TEST"}),
            )
        }
        "/oauth/token/" => {
            assert!(String::from_utf8_lossy(&c.body).contains("device_code=hidden-code"));
            ok(
                json!({"access_token":"unit-token","refresh_token":"unit-refresh","expires_in":600,"scope":"read write"}),
            )
        }
        "/user" => ok(json!({"user_id":4,"username":"Viewer"})),
        "/lists/user" => ok(
            json!([{"type":"static","id":2,"user_id":4,"name":"Own"},{"type":"static","user_id":5,"id":7,"name":"Other"}]),
        ),
        "/watchlist/items" if !c.path.contains("cursor=") => (
            200,
            json!([{"imdb":"tt1234567","mediatype":"movie","title":"Movie"}]),
            "X-Next-Cursor: a/b\r\n",
        ),
        "/watchlist/items" => {
            assert!(c.path.contains("cursor=a%2Fb"));
            ok(json!([{"tmdb":7,"mediatype":"show","title":"Series"}]))
        }
        "/lists/2/items" | "/external/lists/user" => ok(json!([])),
        "/lists/liked" => ok(json!({"lists":[]})),
        "/sync/watched" => ok(
            json!({"movies":[{"movie":{"ids":{"imdb":"tt1234567"}},"watched_at":"2024-06-01T00:00:00Z"}]}),
        ),
        "/sync/playback" => ok(json!([])),
        _ => panic!(),
    });
    let mut p = Profile::new(2, "B");
    let Outcome::Device(mut d) = s.apply(
        Job::connect(&p, MdbList, "test+client", "").unwrap(),
        &mut p,
    ) else {
        panic!()
    };
    d.next_ms = 0;
    assert!(matches!(
        s.apply(Job::poll(&p, &d).unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, MdbList).unwrap(), &mut p),
        Outcome::Synced {
            titles: 2,
            progress: 1
        }
    ));
    assert_eq!(
        p.tracking.snapshot(MdbList).unwrap().lists[0].titles.len(),
        2
    );
    assert_eq!(s.finish(), 12);
}

#[test]
fn anilist_viewer_pagination_and_write_receipt() {
    let mut s = Server::new(|c| {
        assert!(c.headers["authorization"] == "Bearer unit-token");
        let v = c.json();
        let query = v["query"].as_str().unwrap();
        if query.contains("Viewer") {
            return ok(json!({"data":{"Viewer":{"id":4,"name":"Viewer"}}}));
        }
        if query.contains("SaveMediaListEntry") {
            assert!(v["variables"]["mediaId"] == 27 && v["variables"]["status"] == "PLANNING");
            return ok(
                json!({"data":{"SaveMediaListEntry":{"id":123,"mediaId":27,"status":"PLANNING"}}}),
            );
        }
        let first = v["variables"]["page"] == 1;
        assert!(v["variables"]["user"] == 4);
        let entries = if first {
            json!([{"status":"CURRENT","progress":3,"updatedAt":1700000000,"media":{"id":27,"title":{"romaji":"Series"},"format":"TV","duration":24}}])
        } else {
            json!([])
        };
        ok(json!({"data":{"Page":{"pageInfo":{"hasNextPage":first},"mediaList":entries}}}))
    });
    let mut p = Profile::new(3, "C");
    assert!(matches!(
        s.apply(Job::connect(&p, AniList, "unit-token", "").unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, AniList).unwrap(), &mut p),
        Outcome::Synced {
            titles: 1,
            progress: 1
        }
    ));
    let title = p.tracking.snapshot(AniList).unwrap().titles[0].clone();
    assert_eq!(title.id, "anilist:27");
    p.tracking
        .enqueue(AniList, &title, None, Action::Watchlist(true))
        .unwrap();
    assert!(matches!(
        s.apply(Job::send(&mut p, AniList).unwrap(), &mut p),
        Outcome::Sent
    ));
    assert_eq!(s.finish(), 6);
}

#[test]
fn public_meta_key_scope_and_absolute_resume() {
    let mut s = Server::new(|c| {
        assert!(c.headers["authorization"] == "Bearer unit-key");
        assert!(!c.path.contains("unit-key"));
        match c.route() {
            "/api/external/lists" => ok(json!({"lists":[{"id":"list-a","name":"Films"}]})),
            "/api/external/lists/list-a/items" => {
                ok(json!({"items":[{"media_type":"movie","tmdb_id":50,"title":"Movie"}]}))
            }
            "/api/external/watched" => ok(json!({"watched_history":[]})),
            "/api/external/resume" => ok(
                json!({"items":[{"tmdb_id":50,"media_type":"movie","runtime_ms":600000,"position_ms":12345,"updated_at":"2024-01-01T00:00:00Z"}]}),
            ),
            _ => panic!(),
        }
    });
    let mut p = Profile::new(4, "D");
    assert!(matches!(
        s.apply(
            Job::connect(&p, PublicMetaDb, "unit-key", "").unwrap(),
            &mut p
        ),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, PublicMetaDb).unwrap(), &mut p),
        Outcome::Synced {
            titles: 1,
            progress: 1
        }
    ));
    assert_eq!(
        p.tracking.snapshot(PublicMetaDb).unwrap().progress["movie:tmdb:50|tmdb:50"].position_ms,
        12345
    );
    assert_eq!(s.finish(), 6);
}

#[test]
fn wetrakr_codes_auth_headers_and_episode_projection() {
    let mut s = Server::new(|c| {
        assert!(c.headers["wetrakr-api-key"] == "unit" && c.headers["wetrakr-api-version"] == "1");
        match c.route() {
            "/oauth/device/code" => ok(json!({"device_code":"device","user_code":"LINK"})),
            "/oauth/device/token" => {
                assert!(c.json()["code"] == c.json()["device_code"]);
                ok(json!({"access_token":"token","new_refresh_token":"refresh"}))
            }
            "/account/settings" => ok(json!({"info":{"id":4,"username":"Viewer"}})),
            "/sync/tracking/watching/shows" => {
                ok(json!({"items":[{"ids":{"tvdb":5},"title":"Show"}]}))
            }
            "/sync/tracking/watched/episodes" => ok(
                json!({"items":[{"show_ids":{"tvdb":5},"season_number":1,"episode_number":3,"tracked_at":"2021-01-01T00:00:00Z"}]}),
            ),
            "/sync/tracking/playing/episodes" => ok(
                json!([{"show":{"ids":{"tvdb":5}},"season":1,"number":4,"playback":{"progress_percent":50,"runtime_seconds":1800,"tracked_at":"2024-01-01T00:00:00Z"}}]),
            ),
            path if path.starts_with("/sync/tracking/") => ok(json!([])),
            _ => panic!(),
        }
    });
    let mut p = Profile::new(5, "E");
    let Outcome::Device(mut d) = s.apply(Job::connect(&p, WeTrakr, "unit", "").unwrap(), &mut p)
    else {
        panic!()
    };
    d.next_ms = 0;
    assert!(matches!(
        s.apply(Job::poll(&p, &d).unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, WeTrakr).unwrap(), &mut p),
        Outcome::Synced {
            titles: 1,
            progress: 2
        }
    ));
    assert_eq!(
        p.tracking.snapshot(WeTrakr).unwrap().progress["series:tvdb:5|tvdb:5:1:4"].position_ms,
        900000
    );
    assert_eq!(s.finish(), 19);
}

#[test]
fn untrusted_activation_redirect_rate_limit_and_no_credential_echo() {
    let mut step = 0;
    let mut s = Server::new(move |_| {
        step += 1;
        match step {
            1 => ok(
                json!({"user_code":"SIGN-IN","device_code":"opaque","verification_uri":"https://evil.invalid/activate"}),
            ),
            2 => (302, json!({}), "Location: http://127.0.0.1:1/forbidden\r\n"),
            _ => (429, json!({}), "Retry-After: 30\r\n"),
        }
    });
    let mut p = Profile::new(1, "A");
    for _ in 0..2 {
        let Outcome::Failed(reason) = s.apply(Job::connect(&p, Trakt, "unit", "").unwrap(), &mut p)
        else {
            panic!()
        };
        assert!(
            !reason.contains("opaque")
                && !reason.contains("evil.invalid")
                && !reason.contains("127.0.0.1")
        );
    }
    let mut p = account(&s, Trakt);
    assert!(matches!(
        s.apply(Job::sync(&p, Trakt).unwrap(), &mut p),
        Outcome::Failed(_)
    ));
    assert!(p.tracking.retry_ms(Trakt) >= now() + 29_000);
    assert!(Job::sync(&p, Trakt).is_err());
    assert_eq!(s.finish(), 3)
}

#[test]
fn cancellation_while_reading_first_page_drops_results_and_stops_fanout() {
    let alive = Arc::new(AtomicBool::new(true));
    let worker = alive.clone();
    let mut s = Server::new(move |c| match c.route() {
        "/users/settings" => identity(),
        "/users/me/watchlist/movies/rank" => {
            worker.store(false, Ordering::Release);
            ok(json!([]))
        }
        _ => panic!(),
    });
    let p = account(&s, Trakt);
    let job = Job::sync(&p, Trakt).unwrap();
    assert!(job.run(&net::client(3), &alive).is_err());
    assert!(p.tracking.snapshot(Trakt).is_none());
    assert_eq!(s.finish(), 2);
}

#[test]
fn stale_response_profile_replacement_lock_and_account_mismatch_stop_changes() {
    let mut s = Server::new(|c| {
        assert_eq!(c.route(), "/users/settings");
        ok(json!({"user":{"ids":{"trakt":5}}}))
    });
    let mut p = account(&s, Trakt);
    p.tracking
        .enqueue(Trakt, &movie(), None, Action::Watched(true))
        .unwrap();
    let response = s.run(Job::send(&mut p, Trakt).unwrap()).unwrap();
    assert!(matches!(
        response.apply(&mut p).unwrap(),
        Outcome::Failed(_)
    ));
    assert_eq!(p.tracking.pending(Trakt), 1);
    assert!(!p.tracking.connected(Trakt));
    assert!(!p.tracking.uncertain(Trakt));
    let p = account(&s, Trakt);
    let mut replacement = account(&s, Trakt);
    let late = s.run(Job::sync(&p, Trakt).unwrap()).unwrap();
    assert!(late.apply(&mut replacement).is_err());
    replacement.locked = true;
    assert!(Job::sync(&replacement, Trakt).is_err());
    assert_eq!(s.finish(), 2)
}

#[test]
fn public_trakt_collection_search_lookup_pages_use_no_bearer_or_pasted_origin() {
    let mut s = Server::new(|c| {
        assert!(!c.headers.contains_key("authorization"));
        assert!(c.headers["trakt-api-key"] == "unit");
        let list = json!({"ids":{"trakt":22},"name":"Weekend","sort_by":"title","sort_how":"desc","item_count":52});
        match c.route() {
            "/lists/weekend" => ok(list),
            "/search/list" => {
                assert!(c.path.contains("query=tea%20%26%20coffee"));
                ok(json!([{"type":"list","list":list}]))
            }
            "/lists/popular" => ok(json!([{"list":list,"like_count":19}])),
            "/lists/22/items/show" => {
                assert!(c.path.contains("sort_by=title&sort_how=desc"));
                let id = if c.path.contains("page=1&") { 1 } else { 2 };
                (
                    200,
                    json!([{"show":{"ids":{"tmdb":id},"name":"Series"}}]),
                    "X-Pagination-Page-Count: 2\r\n",
                )
            }
            _ => panic!(),
        }
    });
    let p = account(&s, Trakt);
    let c = public_lists::Client::from_profile(&p).unwrap();
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    for u in [
        "https://other.invalid/lists/weekend",
        "https://trakt.tv/lists/a%2Fb",
        "file:///lists/weekend",
    ] {
        assert!(c.lookup(&a, &alive, u).is_err());
    }
    let list = c
        .lookup(
            &a,
            &alive,
            "https://trakt.tv/users/viewer/lists/weekend?private=ignored",
        )
        .unwrap();
    assert_eq!(list.id, 22);
    assert_eq!(c.search(&a, &alive, " tea & coffee ").unwrap()[0].id, 22);
    assert_eq!(
        c.browse(&a, &alive, public_lists::Order::Popular).unwrap()[0].likes,
        Some(19)
    );
    let source = list.source(true);
    let id = public_lists::query_id(&source).unwrap();
    let mut p = p;
    for skip in [0, 50] {
        let page = c.page(&a, &alive, &source, skip).unwrap();
        let base = p.set_pages.get(&id).cloned().unwrap_or_default();
        crate::sets::apply(&mut p, &id, base, skip, true, page).unwrap();
    }
    assert_eq!(p.set_pages[&id].keys.len(), 2);
    assert!(!p.set_pages[&id].more);
    assert!(c.page(&a, &alive, &source, 17).is_err());
    assert_eq!(s.finish(), 5);
}

#[test]
fn addon_manifest_resource_configuration_and_filter_contract() {
    use crate::providers;
    let mut s = Server::new(|c| {
        assert!(c.path.ends_with("?format=one%2Ftwo"));
        assert!(!c.headers.contains_key("authorization"));
        match c.route() {
            "/configured%2Fprefix/manifest.json" => ok(json!({
                "id":"library","version":"1","name":"Cinema","resources":["catalog","stream"],"types":["movie"],
                "behaviorHints":{"configurable":true},
                "catalogs":[
                    {"type":"movie","id":"home","extra":[{"name":"genre","options":["Drama","Drama","Action"]},{"name":"skip"}]},
                    {"type":"movie","id":"requires","extra":[{"name":"genre","isRequired":true,"options":["Action"]},{"name":"search"}]},
                    {"type":"movie","id":"search","extra":[{"name":"search","isRequired":true},{"name":"genre","options":["Drama"]}]},
                    {"type":"movie","id":"other","extra":[{"name":"language","isRequired":true},{"name":"genre","options":["Drama"]},{"name":"search"}]},
                    {"type":"movie","id":"legacy","extraSupported":["search","skip"],"extraRequired":["search"]}
                ]
            })),
            "/configured%2Fprefix/catalog/movie/home/genre=Drama&skip=2.json"
            | "/configured%2Fprefix/catalog/movie/requires/genre=Action.json"
            | "/configured%2Fprefix/catalog/movie/search/search=tea%20%26%20coffee%2F1.json" => ok(
                json!({"metas":[{"type":"movie","id":"tt1234567","name":"Test"},{"type":"movie","id":"tt1234567","name":"Duplicate"},{"type":"movie","id":"srv1:private","name":"Private"}]}),
            ),
            "/configured%2Fprefix/stream/movie/tt1234567.json" => ok(json!({"streams":[
                {"url":"file:///forbidden"},{"url":"https://example.invalid/resource","behaviorHints":{"proxyHeaders":{"request":{"Host":"not-allowed"}}}},
                {"url":"http://127.0.0.1:9292/media","behaviorHints":{"bingeGroup":"same","filename":"video.mkv","videoSize":4000000,"proxyHeaders":{"request":{"X-Provider":"fixture"}}}}
            ]})),
            _ => panic!(),
        }
    });
    let agent = net::client(3);
    let mut a = providers::inspect(
        &agent,
        &format!(
            "{}/configured%2Fprefix/manifest.json?format=one%2Ftwo#ignored",
            s.base
        ),
    )
    .unwrap();
    let cfg = addons::configuration(&a).unwrap();
    assert_eq!(
        cfg.as_str(),
        format!("{}/configured%2Fprefix/configure", s.base)
    );
    let c = &a.catalogs;
    assert!(c[0].home && c[0].paging && c[0].genres.len() == 2);
    assert!(!c[1].home && !c[1].search && addons::folder(&c[1]));
    assert!(c[2].search && !addons::folder(&c[2]));
    assert!(!c[3].home && !c[3].search && !addons::folder(&c[3]));
    assert!(c[4].search && c[4].paging && !c[4].home);
    for (i, q, skip, genre) in [
        (0, "", 2, Some("Drama")),
        (1, "", 0, Some("Action")),
        (2, "tea & coffee/1", 0, None),
    ] {
        let page = providers::catalog(&agent, &a, &c[i], q, skip, genre).unwrap();
        assert_eq!(page.count, 3);
        assert_eq!(page.titles.len(), 1);
    }
    for (i, q, skip, genre) in [
        (0, "search", 0, None),
        (1, "", 0, None),
        (1, "", 1, Some("Action")),
        (2, "", 0, None),
        (3, "", 0, None),
        (0, "", 0, Some("Missing")),
    ] {
        assert!(providers::catalog(&agent, &a, &c[i], q, skip, genre).is_err());
    }
    let streams = providers::links(&agent, &a, "movie", "tt1234567").unwrap();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].group, "same");
    assert_eq!(streams[0].video_size, 4000000);
    assert_eq!(streams[0].headers.len(), 1);
    a.enabled = false;
    assert!(providers::catalog(&agent, &a, &a.catalogs[0], "", 0, None).is_err());
    assert_eq!(s.finish(), 5);
}
#[test]
fn write_receipts_stop_on_wrong_episode_cannot_retry_while_in_flight() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => identity(),
        "/scrobble/stop" => ok(
            json!({"action":"scrobble","progress":94.5,"show":{"ids":{"imdb":"tt2222222"}},"episode":{"season":1,"number":4}}),
        ),
        _ => panic!(),
    });
    let mut p = account(&s, Trakt);
    let t = episode();
    p.tracking
        .enqueue(
            Trakt,
            &t,
            t.episodes.first(),
            Action::Scrobble(Phase::Stop, 94.5),
        )
        .unwrap();
    let job = Job::send(&mut p, Trakt).unwrap();
    assert!(p.tracking.resolve(Trakt, true).is_err());
    assert!(matches!(s.apply(job, &mut p), Outcome::Failed(_)));
    assert!(p.tracking.uncertain(Trakt));
    p.tracking.resolve(Trakt, false).unwrap();
    assert_eq!(s.finish(), 2);
}

#[test]
fn account_verified_once_no_mid_sync_rotation_into_unverified_identity() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => identity(),
        "/users/me/watchlist/movies/rank" => err(401),
        _ => panic!(),
    });
    let mut p = account(&s, Trakt);
    assert!(matches!(
        s.apply(Job::sync(&p, Trakt).unwrap(), &mut p),
        Outcome::Failed(_)
    ));
    assert_eq!(p.tracking.accounts[&Trakt].login.expires_ms, 1);
    assert!(p.tracking.snapshot(Trakt).is_none());
    assert_eq!(s.finish(), 2);
}

#[test]
fn duplicate_scrobbles_and_unsupported_ids_are_suppressed() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => identity(),
        "/scrobble/start" => {
            ok(json!({"action":"start","progress":20.25,"movie":{"ids":{"imdb":"tt1234567"}}}))
        }
        _ => panic!(),
    });
    let mut p = account(&s, Trakt);
    let mut local = movie();
    local.id = "srv1:private".into();
    assert!(
        p.tracking
            .enqueue(Trakt, &local, None, Action::Watchlist(true))
            .is_err()
    );
    let mut conflict = movie();
    conflict.external_ids.push("tt8888888".into());
    assert!(
        p.tracking
            .enqueue(Trakt, &conflict, None, Action::Watched(true))
            .is_err()
    );
    let t = movie();
    for percent in [f64::NAN, -1., f64::INFINITY, 101.] {
        assert!(
            p.tracking
                .enqueue(Trakt, &t, None, Action::Scrobble(Phase::Start, percent))
                .is_err()
        );
    }
    p.tracking
        .enqueue(Trakt, &t, None, Action::Scrobble(Phase::Start, 20.25))
        .unwrap();
    let job = Job::send(&mut p, Trakt).unwrap();
    assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    let mut p: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    p.tracking
        .enqueue(Trakt, &t, None, Action::Scrobble(Phase::Start, 21.0))
        .unwrap();
    assert_eq!(p.tracking.pending(Trakt), 0);
    p.tracking
        .enqueue(Trakt, &t, None, Action::Scrobble(Phase::Stop, 21.0))
        .unwrap();
    assert_eq!(p.tracking.pending(Trakt), 1);
    assert_eq!(s.finish(), 2);
}

#[test]
fn simkl_confirmation_matches_target_and_refuses_wrong_title() {
    let mut sent = 0;
    let mut s = Server::new(move |c| match c.route() {
        "/users/settings" => ok(json!({"account":{"id":4}})),
        "/sync/add-to-list" => {
            sent += 1;
            assert!(c.json()["movies"][0]["to"] == "plantowatch");
            let id = if sent == 1 { "tt1234567" } else { "tt7654321" };
            ok(
                json!({"added":{"movies":[{"ids":{"imdb":id,"simkl":20},"to":"plantowatch"}]},"not_found":{"movies":[]}}),
            )
        }
        _ => panic!(),
    });
    let mut p = account(&s, Simkl);
    p.tracking
        .enqueue(Simkl, &movie(), None, Action::Watchlist(true))
        .unwrap();
    assert!(matches!(
        s.apply(Job::send(&mut p, Simkl).unwrap(), &mut p),
        Outcome::Sent
    ));
    let mut other = movie();
    other.id = "tt2222222".into();
    p.tracking
        .enqueue(Simkl, &other, None, Action::Watchlist(true))
        .unwrap();
    assert!(matches!(
        s.apply(Job::send(&mut p, Simkl).unwrap(), &mut p),
        Outcome::Failed(_)
    ));
    assert!(p.tracking.uncertain(Simkl));
    assert_eq!(s.finish(), 4);
}

#[test]
fn ratings_key_precedes_account_caches_all_then_filters_without_network() {
    let mut s = Server::new(|c| {
        assert!(!c.headers.contains_key("authorization"));
        assert!(c.path.starts_with(
            "/imdb/movie/tt1234567/?apikey=synthetic%2Bkey&append_to_response=keyword"
        ));
        ok(
            json!({"imdb_id":"tt1234567","keywords":["label.certified-fresh",{"name":"certified-hot"}],
            "ratings":[{"source":"popcorn","value":93},{"source":"tomatoesaudience","value":51},{"source":"imdb","value":8.25},
                       {"source":"letterboxd","value":4.0,"score":86},{"source":"tomatoes","value":90},{"source":"myanimelist","value":7.8},
                       {"source":"metacritic","value":102},{"source":"unknown","value":1},{"source":"tmdb","value":-1}]}),
        )
    });
    let mut p = account(&s, MdbList);
    let t = movie();
    ratings::set_key(&mut p, "synthetic+key").unwrap();
    assert!(ratings::Request::new(&p, &t, false).unwrap().is_none());
    p.settings.insert("mdblist_enabled".into(), "true".into());
    assert!(ratings::Request::new(&p, &t, true).unwrap().is_none());
    let req = ratings::Request::new(&p, &t, false)
        .unwrap()
        .unwrap()
        .fixture(&s.base)
        .unwrap();
    assert!(ratings::Request::new(&p, &t, false).unwrap().is_none());
    req.run(&net::client(2), &AtomicBool::new(true))
        .unwrap()
        .apply(&p)
        .unwrap();
    let values = ratings::get(&p, &t, false);
    assert_eq!(
        values.iter().map(|r| r.source.as_str()).collect::<Vec<_>>(),
        ["imdb", "tomatoes", "letterboxd", "audience", "mal"]
    );
    assert!(values[1].certified && values[3].certified && !values[0].certified);
    assert_eq!(values[0].formatted(), "8.3");
    assert_eq!(values[2].formatted(), "4.3");
    assert_eq!(values[3].formatted(), "93%");
    assert!(ratings::get(&p, &t, true).is_empty());
    p.settings
        .insert("mdblist_show_on_hero".into(), "true".into());
    p.settings.insert("mdblist_use_imdb".into(), "false".into());
    assert_eq!(ratings::get(&p, &t, true).len(), 4);
    assert!(ratings::Request::new(&p, &t, true).unwrap().is_none());
    let copy: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(ratings::get(&copy, &t, false).is_empty());
    ratings::set_key(&mut p, "").unwrap();
    assert!(ratings::get(&p, &t, false).is_empty());
    assert_eq!(s.finish(), 1);
}

#[test]
fn ratings_batch_keeps_types_separate_and_never_reuses_late_credentials() {
    let mut s = Server::new(|c| {
        assert!(c.headers["authorization"] == "Bearer unit-access" && !c.path.contains("apikey"));
        match c.route() {
            "/imdb/movie/" => {
                assert_eq!(c.method, "POST");
                assert_eq!(c.json()["ids"].as_array().unwrap().len(), 2);
                ok(
                    json!([{"imdbid":"tt7654321","ratings":[{"source":"imdb","value":4.7}]},
                    {"ids":{"imdb":"tt1234567"},"ratings":[{"source":"imdb","value":8.8}]}]),
                )
            }
            "/imdb/show/tt2222222/" => ok(json!({"ratings":[{"source":"imdb","value":6.3}]})),
            _ => panic!(),
        }
    });
    let mut p = account(&s, MdbList);
    p.settings.insert("mdblist_enabled".into(), "true".into());
    let mut other = movie();
    other.id = "tmdb:222".into();
    other.external_ids.push("tt7654321".into());
    let mut private = movie();
    private.id = "srv1:internal".into();
    private.external_ids.push("tt1111111".into());
    let items = [movie(), other, episode(), private, movie()];
    let run = |p: &Profile| {
        ratings::Request::batch(p, &items, false)
            .unwrap()
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(true))
            .unwrap()
    };
    let late = run(&p);
    let different = Profile::new(1, "unrelated");
    assert!(late.apply(&different).is_err());
    let late = run(&p);
    ratings::set_key(&mut p, "new-key").unwrap();
    assert!(late.apply(&p).is_err());
    ratings::set_key(&mut p, "").unwrap();
    run(&p).apply(&p).unwrap();
    for (i, v) in [8.8, 4.7, 6.3].into_iter().enumerate() {
        assert_eq!(ratings::get(&p, &items[i], false)[0].value, v);
    }
    assert!(ratings::get(&p, &items[3], false).is_empty());
    assert_eq!(s.finish(), 6);
}

#[test]
fn ratings_denied_malformed_cancelled_or_mismatched_never_publish() {
    let mut attempt = 0;
    let mut s = Server::new(move |_| {
        attempt += 1;
        match attempt {
            1 => err(403),
            2 => ok(json!({"ratings":"invalid"})),
            _ => ok(json!({"imdb_id":"tt7654321","ratings":[]})),
        }
    });
    let mut p = account(&s, MdbList);
    p.settings.insert("mdblist_enabled".into(), "true".into());
    let t = movie();
    for i in 1..=3 {
        ratings::set_key(&mut p, &format!("fake-value-{i}")).unwrap();
        let get = || {
            ratings::Request::new(&p, &t, false)
                .unwrap()
                .unwrap()
                .fixture(&s.base)
                .unwrap()
        };
        assert!(get().run(&net::client(2), &AtomicBool::new(false)).is_err());
        let Err(message) = get().run(&net::client(2), &AtomicBool::new(true)) else {
            panic!()
        };
        assert!(!message.contains("fake-value") && !message.contains("private-diagnostic"));
        assert!(ratings::get(&p, &t, false).is_empty());
        assert!(ratings::Request::new(&p, &t, false).unwrap().is_none());
    }
    assert_eq!(s.finish(), 3);
}

#[test]
fn posters_keep_screen_scope_legacy_templates_and_original_artwork() {
    use crate::storage::Legacy;
    let mut legacy = Legacy::new();
    let store = legacy.entry("nuvio_custom_poster_url".into()).or_default();
    store.insert(
        "custom_poster_url_pattern_1".into(),
        "https://poster.invalid/%7Btype%7D/{shape}/{imdb_id%7Ctmdb_id}?v={anidb_id?}".into(),
    );
    store.insert(
        "custom_poster_enabled_screens_1".into(),
        json!(["home", "library", "future"]).to_string(),
    );
    let mut p = Profile::new(1, "A");
    let mut q = Profile::new(2, "B");
    migrate(&mut p, &legacy).unwrap();
    migrate(&mut q, &legacy).unwrap();
    let mut t = movie();
    t.poster = "https://base.invalid/original".into();
    let url = |p: &Profile, t: &Title| posters::resolve(p, t, "home", "poster");
    assert!(url(&q, &t).is_none());
    assert_eq!(
        url(&p, &t).unwrap(),
        "https://poster.invalid/movie/poster/tt1234567?v="
    );
    assert!(posters::resolve(&p, &t, "search", "square").is_none());
    posters::set_enabled(&mut p, "home", false).unwrap();
    assert!(url(&p, &t).is_none());
    assert!(p.settings[posters::ENABLED].contains("future"));
    posters::set_enabled(&mut p, "home", true).unwrap();
    t.id = "tmdb:445".into();
    t.kind = "series".into();
    assert_eq!(
        url(&p, &t).unwrap(),
        "https://poster.invalid/series/poster/445?v="
    );
    posters::set_pattern(
        &mut p,
        "https://api.ratingposterdb.com/imdb/{shape}/{imdb_id}.jpg",
    )
    .unwrap();
    assert_eq!(
        url(&p, &t).unwrap(),
        "https://api.ratingposterdb.com/tmdb/poster/series-445.jpg"
    );
    posters::set_pattern(&mut p, "https://poster.invalid/{id_type}/{id}/{typed_id}").unwrap();
    assert_eq!(
        url(&p, &t).unwrap(),
        "https://poster.invalid/tmdb/tmdb:445/series-445"
    );
    assert_eq!(t.poster, "https://base.invalid/original");
    posters::set_pattern(&mut p, "").unwrap();
    assert!(url(&p, &t).is_none());
}

#[test]
fn posters_reject_private_ids_authority_substitution_and_bad_schemes() {
    let mut p = Profile::new(1, "A");
    for raw in [
        "file:///private",
        "http://public.invalid/{id}",
        "https://user@poster.invalid/{id}",
        "https://{id}.invalid/image",
        "https://poster.invalid/{missing}",
        "https://poster.invalid/{id",
        "https://poster.invalid/\\{id}",
    ] {
        assert!(posters::set_pattern(&mut p, raw).is_err());
    }
    posters::set_pattern(&mut p, "https://poster.invalid/{imdb_id}").unwrap();
    let mut t = movie();
    t.external_ids.push("tt1234567".into());
    for id in [
        "srv1:private",
        "tmdb:../private",
        "local-filename",
        "tt1234567?key=private",
        "tt0000000",
    ] {
        t.id = id.into();
        assert!(posters::resolve(&p, &t, "details", "poster").is_none());
    }
    t.id = "tvdb:7".into();
    t.external_ids.clear();
    assert!(posters::resolve(&p, &t, "home", "poster").is_none());
    assert!(posters::resolve(&p, &t, "home", "invalid").is_none());
}

#[test]
fn public_metadb_measured_position_removal_and_watched_endpoint() {
    let mut s = Server::new(move |c| match c.route() {
        "/api/external/lists" => {
            ok(json!({"lists":[{"type":"watchlist","name":"Watchlist","id":"abc"}],"totalPages":1}))
        }
        "/api/external/lists/abc/items" => {
            ok(json!({"items":[{"id":"item-7","tmdb_id":1,"media_type":"movie","title":"Test"}]}))
        }
        "/api/external/lists/abc/items/item-7" => {
            assert_eq!(c.method, "DELETE");
            ok(json!({"success":true}))
        }
        "/api/external/resume" if c.method == "POST" => {
            let body = c.json();
            assert!(body["position_ms"] == 98765 && body["runtime_ms"] == 512341);
            ok(json!({"id":7}))
        }
        "/api/external/watched" if c.method == "DELETE" => {
            assert!(c.path.contains("tmdb_id=1&media_type=movie"));
            ok(json!({"success":true}))
        }
        "/api/external/watched" | "/api/external/resume" => ok(json!({"items":[]})),
        _ => panic!(),
    });
    let mut p = Profile::new(1, "A");
    assert!(matches!(
        s.apply(Job::connect(&p, PublicMetaDb, "unit", "").unwrap(), &mut p),
        Outcome::Connected
    ));
    assert!(matches!(
        s.apply(Job::sync(&p, PublicMetaDb).unwrap(), &mut p),
        Outcome::Synced { .. }
    ));
    let mut t = movie();
    t.id = "tmdb:1".into();
    p.tracking
        .enqueue_playback(
            PublicMetaDb,
            &t,
            None,
            Phase::Pause,
            &Progress {
                duration_ms: 512341,
                position_ms: 98765,
                ..Default::default()
            },
        )
        .unwrap();
    p.tracking
        .enqueue(PublicMetaDb, &t, None, Action::Watchlist(false))
        .unwrap();
    p.tracking
        .enqueue(PublicMetaDb, &t, None, Action::Watched(false))
        .unwrap();
    for _ in 0..3 {
        assert!(matches!(
            s.apply(Job::send(&mut p, PublicMetaDb).unwrap(), &mut p),
            Outcome::Sent
        ));
    }
    assert_eq!(s.finish(), 13);
}

#[test]
fn anilist_completion_does_not_rewind_a_later_watched_episode() {
    let mut s = Server::new(|c| {
        let v = c.json();
        let q = v["query"].as_str().unwrap();
        if q.contains("Viewer") {
            return ok(json!({"data":{"Viewer":{"id":4,"name":"Viewer"}}}));
        }
        assert!(q.contains("mediaListEntry") && !q.contains("mutation"));
        ok(
            json!({"data":{"Media":{"id":14,"episodes":12,"mediaListEntry":{"status":"CURRENT","progress":7}}}}),
        )
    });
    let mut p = account(&s, AniList);
    let mut t = episode();
    t.id = "anilist:14".into();
    for (phase, n) in [(Phase::Start, 10.), (Phase::Pause, 65.), (Phase::Stop, 90.)] {
        p.tracking
            .enqueue(AniList, &t, t.episodes.first(), Action::Scrobble(phase, n))
            .unwrap();
    }
    assert_eq!(p.tracking.pending(AniList), 1);
    assert!(matches!(
        s.apply(Job::send(&mut p, AniList).unwrap(), &mut p),
        Outcome::Sent
    ));
    assert_eq!(s.finish(), 2);
}

#[test]
fn profile_switch_signout_or_alias_collision_keeps_progress_private() {
    let s = Server::new(|_| err(404));
    let mut p = account(&s, Trakt);
    let mut remote = movie();
    remote.external_ids.push("tmdb:8".into());
    remote.episodes.push(Episode {
        id: remote.id.clone(),
        ..Default::default()
    });
    let snapshot = Snapshot {
        titles: vec![remote.clone()],
        progress: BTreeMap::from([(
            remote.episode_key(&remote.episodes[0]),
            Progress {
                completed: true,
                updated_ms: 42,
                ..Default::default()
            },
        )]),
        lists: vec![List {
            id: "watchlist".into(),
            name: "Watchlist".into(),
            titles: vec![remote.key()],
        }],
        ..Default::default()
    };
    p.tracking.accounts.get_mut(&Trakt).unwrap().snapshot = Some(ArcSnapshot(Arc::new(snapshot)));
    p.tracking.library = Some(Trakt);
    p.tracking.progress = Some(Trakt);
    let mut local = Title {
        id: "tmdb:8".into(),
        kind: "movie".into(),
        name: "Already saved".into(),
        ..Default::default()
    };
    local.external_ids.push("tt7654321".into());
    p.titles.push(local);
    assert!(project(&mut p, Trakt).is_err());
    assert!(p.progress.is_empty() && p.saved.is_empty());
    p.titles[0].external_ids.clear();
    project(&mut p, Trakt).unwrap();
    assert_eq!(p.titles.len(), 1);
    assert_eq!(p.titles[0].name, "Already saved");
    assert!(p.progress["movie:tmdb:8|tmdb:8"].completed && p.saved.contains("movie:tmdb:8"));
    let reply = s.run(Job::sync(&p, Trakt).unwrap()).unwrap();
    p.account = Some(crate::service::Account::default());
    assert!(reply.apply(&mut p).is_err());
}

#[test]
fn mdblist_accepts_separate_arrays_skips_seasons_and_preserves_tmdb_ids() {
    let mut s = Server::new(|c| match c.route() {
        "/user" => ok(json!({"user_id":4})),
        "/external/lists/user" | "/lists/user" => ok(json!([])),
        "/lists/liked" => ok(json!({"lists":[]})),
        "/watchlist/items" => ok(
            json!({"movies":[{"id":23,"title":"Film"}],"shows":[{"id":23,"title":"Series"}],"seasons":[{"id":23}]}),
        ),
        "/sync/watched" => ok(json!({"movies":[],"shows":[]})),
        "/sync/playback" => ok(json!([])),
        _ => panic!(),
    });
    let mut p = account(&s, MdbList);
    assert!(matches!(
        s.apply(Job::sync(&p, MdbList).unwrap(), &mut p),
        Outcome::Synced {
            titles: 2,
            progress: 0
        }
    ));
    let list = &p.tracking.snapshot(MdbList).unwrap().lists[0];
    assert_eq!(list.titles, ["movie:tmdb:23", "series:tmdb:23"]);
    assert_eq!(s.finish(), 7);
}

#[test]
fn api_key_settings_and_screen_choices_survive_profile_scoped_java_import() {
    use crate::storage::Legacy;
    let mut legacy = Legacy::new();
    let profiles = json!({"activeProfileIndex":1,"profiles":[{"name":"One","profile_index":1},{"name":"Two","profile_index":2,"uses_primary_addons":true}]});
    legacy
        .entry("nuvio_profiles".into())
        .or_default()
        .insert("profiles".into(), profiles.to_string());
    let store = legacy.entry("nuvio_mdblist_settings".into()).or_default();
    store.insert("mdblist_api_key_1".into(), "synthetic-test-value".into());
    store.insert("mdblist_enabled_1".into(), "true".into());
    let art = legacy.entry("nuvio_custom_poster_url".into()).or_default();
    art.insert(
        "custom_poster_url_pattern_1".into(),
        "https://poster.invalid/{id}".into(),
    );
    art.insert(
        "custom_poster_enabled_screens_1".into(),
        json!(["library"]).to_string(),
    );
    let data = crate::model::Data::from_legacy(legacy).unwrap();
    assert!(ratings::configured(&data.profiles[0]));
    assert!(
        ratings::Request::new(&data.profiles[0], &movie(), false)
            .unwrap()
            .is_some()
    );
    assert!(!ratings::configured(&data.profiles[1]));
    assert!(posters::resolve(&data.profiles[0], &movie(), "library", "poster").is_some());
    assert!(posters::resolve(&data.profiles[0], &movie(), "home", "poster").is_none());
    assert!(posters::resolve(&data.profiles[1], &movie(), "library", "poster").is_none());
}
