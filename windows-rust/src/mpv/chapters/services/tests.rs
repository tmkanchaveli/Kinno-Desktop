use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

type Request = (String, Vec<String>, V);
fn fixture(responses: Vec<(u16, V)>) -> (Services, thread::JoinHandle<Vec<Request>>) {
    fixture_with_hook(responses, |_| {})
}

fn fixture_with_hook(
    responses: Vec<(u16, V)>,
    mut before_reply: impl FnMut(usize) + Send + 'static,
) -> (Services, thread::JoinHandle<Vec<Request>>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let root = format!("http://{}", server.local_addr().unwrap());
    let services = Services {
        intro: root.clone(),
        aniskip: format!("{root}/v2"),
        graphql: root.clone(),
        simkl: root.clone(),
        tmdb: format!("{root}/3"),
        simkl_client: String::new(),
        anime_client: String::new(),
        tmdb_key: String::new(),
        submit_key: String::new(),
        enabled: true,
        intro_enabled: true,
        anime_enabled: true,
        submit_enabled: true,
        anime_key: false,
        has_submit_key: false,
        owner: None,
    };
    let job = thread::spawn(move || {
        let mut seen = vec![];
        let start = Instant::now();
        for (code, value) in responses {
            let mut conn = loop {
                if let Ok((s, _)) = server.accept() {
                    break s;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(6),
                    "missing request after {} replies",
                    seen.len()
                );
                thread::sleep(Duration::from_millis(3))
            };
            // On Windows an accepted socket can inherit non-blocking mode.
            // Only accept() should poll. Header and body reads wait for data.
            conn.set_nonblocking(false).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut head = String::new();
            reader.read_line(&mut head).unwrap();
            let mut headers = vec![];
            let mut len = 0usize;
            loop {
                let mut row = String::new();
                assert!(reader.read_line(&mut row).unwrap() > 0);
                if row.trim().is_empty() {
                    break;
                }
                let row = row.trim().to_ascii_lowercase();
                if let Some(length) = row.strip_prefix("content-length:") {
                    len = length.trim().parse().unwrap()
                }
                headers.push(row);
            }
            assert!(len < 4096);
            let mut payload = vec![0u8; len];
            reader.read_exact(&mut payload).unwrap();
            let body = if len == 0 {
                V::Null
            } else {
                serde_json::from_slice(&payload).unwrap()
            };
            seen.push((
                head.trim().trim_end_matches(" HTTP/1.1").to_owned(),
                headers,
                body,
            ));
            before_reply(seen.len());
            if code == 0 {
                // The service received the whole request, then disconnected.
                continue;
            }
            let data = value.to_string();
            let redirect = if code == 302 {
                "Location: /other\r\n"
            } else {
                ""
            };
            let _ = write!(
                conn,
                "HTTP/1.1 {code} Response\r\n{redirect}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                data.len()
            );
        }
        seen
    });
    (services, job)
}
fn get(s: &Services, q: &Lookup) -> Vec<Interval> {
    s.fetch(&net::client(3), &AtomicBool::new(true), q)
}
fn show() -> Lookup {
    Lookup::new("tt12345", "tt12345:2:6", None, None, false).unwrap()
}

#[test]
fn explicit_submission_uses_direct_ids_and_never_invents_an_episode() {
    for (parent, video, expected) in [
        ("tt200", "tt100:4:2", "tt100"),
        ("tt200", "release-17", "tt200"),
        ("TT200", "mal:25:6", "tt200"),
    ] {
        let q = Lookup::submission(parent, video, 0, 6).unwrap();
        assert_eq!(q.imdb_episode(), Some((expected, 0, 6)));
    }
    assert!(Lookup::submission("kitsu:4", "release-17", 3, 6).is_none());
    assert!(Lookup::submission("tt200", "tt100:4:2", 4, 0).is_none());
    assert!(Lookup::submission("tt12?x=1", "https://invalid.invalid", 1, 4).is_none());
    assert!(Lookup::new("tt200", "release-17", Some(2), Some(6), false).is_none());
}

#[test]
fn empty_verification_is_explicit_and_distinguishes_denial_from_unavailable() {
    use KeyCheck::*;
    let responses = [
        (200, Accepted),
        (201, Accepted),
        (400, Accepted),
        (401, Rejected),
        (403, Rejected),
        (302, Unavailable),
        (429, Unavailable),
        (503, Unavailable),
        (0, Unavailable),
        (400, Accepted),
    ];
    let (mut s, job) = fixture(responses.iter().map(|(code, _)| (*code, V::Null)).collect());
    let agent = net::client(2);
    let active = AtomicBool::new(true);
    assert_eq!(s.check_intro(&agent, &active, "bad key"), Invalid);
    assert_eq!(
        s.check_intro(&agent, &AtomicBool::new(false), "trial"),
        Cancelled
    );
    s.submit_enabled = false;
    assert_eq!(s.check_intro(&agent, &active, "trial"), Unavailable);
    s.submit_enabled = true;
    for (code, expected) in responses {
        assert_eq!(
            s.check_intro(&agent, &active, " trial "),
            expected,
            "status {code}"
        );
    }
    let wire = job.join().unwrap();
    assert_eq!(wire.len(), responses.len());
    for (path, headers, body) in wire {
        assert_eq!(path, "POST /submit");
        assert_eq!(body, json!({}));
        assert!(headers.iter().any(|h| h == "authorization: bearer trial"));
        assert!(!headers.iter().any(|h| h.starts_with("x-client-id:")));
    }
}

#[test]
fn consent_is_episode_specific_and_each_denial_needs_another_preview() {
    use SubmitError::*;
    let outcomes = [
        (401, Err(RejectedKey)),
        (403, Err(RejectedKey)),
        (400, Err(RejectedTimes)),
        (409, Err(RejectedTimes)),
        (422, Err(RejectedTimes)),
        (429, Err(RateLimited)),
        (0, Err(Unknown)),
        (503, Err(Unknown)),
        (201, Ok(())),
        (200, Ok(())),
    ];
    let (mut s, job) = fixture(outcomes.iter().map(|(code, _)| (*code, V::Null)).collect());
    let viewer = std::sync::Arc::new(());
    s.owner = Some((2, std::sync::Arc::downgrade(&viewer)));
    s.submit_key = "test".into();
    let agent = net::client(2);
    let active = AtomicBool::new(true);
    let draft = || {
        s.prepare(2, &show(), Kind::Outro, 980, 1_750, 2_000)
            .unwrap()
    };
    let send = |request| s.confirm(&agent, &active, 2, &show(), 2_000, request);
    for (current, duration) in [
        (Lookup::submission("tt12345", "", 2, 7).unwrap(), 2_000),
        (Lookup::submission("tt555", "", 2, 6).unwrap(), 2_000),
        (Lookup::submission("tt12345", "", 1, 6).unwrap(), 2_000),
        (show(), 1_999),
        (show(), 2_001),
    ] {
        let item = draft();
        assert_eq!(
            s.confirm(&agent, &active, 2, &current, duration, item.clone()),
            Err(Changed)
        );
        assert_eq!(send(item), Err(AlreadyUsed));
    }
    let item = draft();
    assert_eq!(
        s.confirm(
            &agent,
            &AtomicBool::new(false),
            2,
            &show(),
            2_000,
            item.clone()
        ),
        Err(Cancelled)
    );
    assert_eq!(send(item), Err(AlreadyUsed));
    for (code, expected) in outcomes {
        let item = draft();
        assert_eq!(send(item.clone()), expected, "status {code}");
        assert_eq!(send(item), Err(AlreadyUsed));
    }
    let wire = job.join().unwrap();
    assert_eq!(wire.len(), outcomes.len());
    for (path, _, body) in wire {
        assert_eq!(path, "POST /submit");
        assert_eq!(
            body,
            json!({"imdb_id":"tt12345","season":2,"episode":6,"segment_type":"outro",
                               "start_ms":980,"end_ms":1750,"start_sec":0.98,"end_sec":1.75})
        );
    }
}

#[test]
fn locked_and_deleted_viewers_do_not_expose_credentials_or_keep_checks_alive() {
    use crate::model::Profile;
    let mut p = Profile::new(1, "Test");
    set(&mut p.settings, "animeskip_enabled", Some("true")).unwrap();
    set(&mut p.settings, "intro_submit_enabled", Some("true")).unwrap();
    set(&mut p.settings, "animeskip_client_id", Some("test-client")).unwrap();
    set(&mut p.settings, "introdb_api_key", Some("test-key")).unwrap();
    let (local, job) = fixture(vec![]);
    let mut old = Services::for_profile(&p);
    old.graphql.clone_from(&local.graphql);
    old.intro.clone_from(&local.intro);
    assert!(old.capabilities().submit_ready && old.capabilities().anime_ready);
    p.locked = true;
    let hidden = Services::for_profile(&p).capabilities();
    assert!(!hidden.anime_key && !hidden.submit_key && !hidden.lookup_ready);
    drop(p);
    assert_eq!(old.capabilities(), Capabilities::default());
    let agent = net::client(2);
    let active = AtomicBool::new(true);
    assert_eq!(
        old.check_intro(&agent, &active, "test-key"),
        KeyCheck::Cancelled
    );
    assert_eq!(
        old.check_anime(&agent, &active, "test-client"),
        KeyCheck::Cancelled
    );
    assert!(old.fetch(&agent, &active, &show()).is_empty());
    assert!(job.join().unwrap().is_empty());
}

#[test]
fn stalled_intro_verification_uses_the_four_second_service_budget() {
    // Hold a valid response past the service deadline. The shared worker's
    // own timeout is longer, so it cannot account for the expected result.
    let (release, wait) = std::sync::mpsc::channel();
    let (service, job) = fixture_with_hook(vec![(400, V::Null)], move |_| {
        let _ = wait.recv_timeout(Duration::from_secs(7));
    });
    let agent = net::client(14);
    let start = Instant::now();
    let result = service.check_intro(&agent, &AtomicBool::new(true), "trial");
    let elapsed = start.elapsed();
    let _ = release.send(());
    let wire = job.join().unwrap();
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0].0, "POST /submit");
    assert_eq!(wire[0].2, json!({}));
    assert_eq!(result, KeyCheck::Unavailable);
    assert!(
        (Duration::from_millis(3500)..Duration::from_millis(5500)).contains(&elapsed),
        "unexpected service timeout: {elapsed:?}"
    );
}

#[test]
fn simultaneous_confirmations_share_one_delivery() {
    use std::sync::{Arc, Barrier};
    let (mut service, job) = fixture(vec![(201, V::Null)]);
    let viewer = Arc::new(());
    service.owner = Some((1, Arc::downgrade(&viewer)));
    service.submit_key = "trial".into();
    let agent = net::client(2);
    let active = AtomicBool::new(true);
    let episode = show();
    let request = service
        .prepare(1, &episode, Kind::Intro, 10, 1000, 10000)
        .unwrap();
    let start = Barrier::new(2);
    let confirm = || {
        let copy = request.clone();
        start.wait();
        service.confirm(&agent, &active, 1, &episode, 10000, copy)
    };
    let results = thread::scope(|scope| {
        let other = scope.spawn(confirm);
        [confirm(), other.join().unwrap()]
    });
    let wire = job.join().unwrap();
    assert!(results.contains(&Ok(())));
    assert!(results.contains(&Err(SubmitError::AlreadyUsed)));
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0].0, "POST /submit");
    assert_eq!(wire[0].2["segment_type"], "intro");
}

#[test]
fn late_reply_is_dropped_and_sent_contribution_is_never_replayed() {
    use std::sync::Arc;
    let active = Arc::new(AtomicBool::new(true));
    let signal = active.clone();
    let (mut s, job) = fixture_with_hook(
        vec![
            (200, json!({"intro":{"start_ms":1000,"end_ms":20000}})),
            (400, V::Null),
            (201, V::Null),
        ],
        move |_| signal.store(false, Ordering::Release),
    );
    let viewer = Arc::new(());
    s.owner = Some((1, Arc::downgrade(&viewer)));
    s.submit_key = "trial".into();
    let agent = net::client(2);
    assert!(s.fetch(&agent, &active, &show()).is_empty());
    active.store(true, Ordering::Release);
    assert_eq!(s.check_intro(&agent, &active, "trial"), KeyCheck::Cancelled);
    active.store(true, Ordering::Release);
    let request = s.prepare(1, &show(), Kind::Intro, 10, 1000, 10000).unwrap();
    assert_eq!(
        s.confirm(&agent, &active, 1, &show(), 10000, request.clone()),
        Err(SubmitError::Unknown)
    );
    active.store(true, Ordering::Release);
    assert_eq!(
        s.confirm(&agent, &active, 1, &show(), 10000, request),
        Err(SubmitError::AlreadyUsed)
    );
    let wire = job.join().unwrap();
    assert_eq!(wire.len(), 3);
    assert!(wire[0].0.starts_with("GET /segments?"));
    assert_eq!(wire[1].2, json!({}));
    assert_eq!(wire[2].2["segment_type"], "intro");
}

#[test]
fn profile_migration_is_scoped_strict_lossless_and_resettable() {
    use crate::storage::Legacy;
    let mut raw = Properties::new();
    for (key, value) in [
        ("animeskip_enabled_1", "true"),
        ("animeskip_client_id_1", " fake-id "),
        ("intro_submit_enabled_1", "true"),
        ("introdb_api_key_1", "fake-key"),
        ("animeskip_enabled_2", "yes"),
        ("animeskip_client_id_2", "bad\rid"),
        ("intro_submit_enabled_2", "true "),
        ("introdb_api_key_2", "fake-key\n"),
        ("introdb_api_key", "unscoped"),
        ("introdb_api_key_7", "bad-slot"),
    ] {
        raw.insert(key.into(), value.into());
    }
    let original = raw.clone();
    let legacy = Legacy::from([("nuvio_player_settings".into(), raw)]);
    let mut first = Properties::new();
    let mut second = Properties::from([("animeskip_client_id".into(), "bad\rid".into())]);
    import(&legacy, 1, &mut first);
    import(&legacy, 2, &mut second);
    import(&legacy, 7, &mut second);
    assert_eq!(first["animeskip_client_id"], "fake-id");
    assert!(second.is_empty());
    assert_eq!(legacy["nuvio_player_settings"], original);
    let a = Services::from(&first).capabilities();
    assert!(a.anime_enabled && a.anime_key && a.anime_ready && a.lookup_ready);
    assert!(a.submit_enabled && a.submit_key);
    let b = Services::from(&second).capabilities();
    assert!(!b.anime_enabled && !b.anime_key && !b.submit_enabled && !b.submit_key);
    for key in KEYS {
        let prior = first.clone();
        assert!(set(&mut first, key, Some("invalid value")).is_err());
        assert_eq!(first, prior);
        set(&mut first, key, None).unwrap();
    }
    assert!(first.is_empty());
    assert!(set(&mut first, "unrelated", None).is_err());
    assert!(set(&mut first, "animeskip_client_id", Some(&"a".repeat(4097))).is_err());
    for malformed in ["", " ", "x\ty", "abc\r\n", "x\0", "αβ"] {
        assert!(!valid_key(malformed));
    }
}

#[test]
fn anime_verification_distinguishes_denied_malformed_and_unavailable_and_never_submits() {
    let (mut s, job) = fixture(vec![
        (401, V::Null),
        (403, V::Null),
        (200, json!({"data":{"findShowsByExternalId":[]}})),
        (
            200,
            json!({"data":{"findShowsByExternalId":[{"id":"a-1"}]}}),
        ),
        (200, json!({"data":{"findShowsByExternalId":[{}]}})),
        (
            200,
            json!({"data":{"findShowsByExternalId":[]},"errors":[{"extensions":{"code":"FORBIDDEN"}}]}),
        ),
        (
            200,
            json!({"data":{"findShowsByExternalId":[]},"errors":[{"message":"other"}]}),
        ),
        (200, json!({"data":{"findShowsByExternalId":null}})),
        (302, V::Null),
        (503, V::Null),
    ]);
    let agent = net::client(2);
    let yes = AtomicBool::new(true);
    let no = AtomicBool::new(false);
    let key = "test-only-id";
    use KeyCheck::*;
    assert_eq!(s.check_anime(&agent, &yes, "bad\r\nid"), Invalid);
    assert_eq!(s.check_anime(&agent, &no, key), Cancelled);
    s.anime_enabled = false;
    assert_eq!(s.check_anime(&agent, &yes, key), Unavailable);
    s.anime_enabled = true;
    for state in [
        Rejected,
        Rejected,
        Accepted,
        Accepted,
        Unavailable,
        Rejected,
        Unavailable,
        Unavailable,
        Unavailable,
        Unavailable,
    ] {
        assert_eq!(s.check_anime(&agent, &yes, key), state);
    }
    for (path, headers, body) in job.join().unwrap() {
        assert_eq!(path, "POST /graphql");
        assert!(headers.iter().any(|h| h == "x-client-id: test-only-id"));
        assert!(!headers.iter().any(|h| h.starts_with("authorization:")));
        assert_eq!(body, json!({"query":anime::show_query(1)}));
    }
}

#[test]
fn introdb_anonymous_reads_do_not_need_an_opted_in_submission_key() {
    let (mut service, job) = fixture(vec![(
        200,
        json!({
            "episode":6, "season":2, "intro":{"start_sec":3.375,"end_ms":33000}
        }),
    )]);
    service.submit_enabled = false;
    service.anime_enabled = false;
    let c = service.capabilities();
    assert!(c.intro_configured && c.lookup_ready && !c.submit_ready && !c.anime_ready);
    let agent = net::client(2);
    assert!(
        service
            .verify_key(&agent, &AtomicBool::new(true), "synthetic")
            .is_err()
    );
    let intervals = get(&service, &show());
    assert_eq!(intervals.len(), 1);
    assert_eq!((intervals[0].start_ms, intervals[0].end_ms), (3375, 33000));
    let seen = job.join().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].0.starts_with("GET /segments?"));
    assert!(
        !seen[0]
            .1
            .iter()
            .any(|h| h.starts_with("authorization:") || h.starts_with("x-client-id:"))
    );
    service.intro.clear();
    service.submit_enabled = true;
    service.submit_key = "synthetic".into();
    assert!(!service.capabilities().submit_ready);
    assert!(
        service
            .verify_key(&agent, &AtomicBool::new(true), "synthetic")
            .is_err()
    );
}

#[test]
fn grants_are_bound_to_viewer_incarnation_key_episode_and_explicit_confirmation() {
    use crate::model::Profile;
    let (source, job) = fixture(vec![(201, V::Null)]);
    let make = || {
        let mut p = Profile::new(3, "Local");
        set(&mut p.settings, "intro_submit_enabled", Some("true")).unwrap();
        set(&mut p.settings, "introdb_api_key", Some("synthetic")).unwrap();
        p.settings
            .insert("skip_intro_enabled".into(), "false".into());
        p
    };
    let view = |p: &Profile| {
        let mut s = Services::for_profile(p);
        s.intro.clone_from(&source.intro);
        s
    };
    let mut p = make();
    let s = view(&p);
    assert!(s.capabilities().submit_ready && !s.capabilities().lookup_ready);
    let prepare = || {
        s.prepare(3, &show(), Kind::Recap, 512, 8900, 15_000)
            .unwrap()
    };
    let agent = net::client(2);
    let yes = AtomicBool::new(true);
    let f = prepare();
    assert_eq!(
        (
            f.imdb(),
            f.season(),
            f.episode(),
            f.kind(),
            f.start_ms(),
            f.end_ms()
        ),
        ("tt12345", 2, 6, Kind::Recap, 512, 8900)
    );
    let movie = Lookup::new("tt12345", "", None, None, true).unwrap();
    assert!(s.prepare(3, &movie, Kind::Intro, 0, 20, 100).is_err());
    for (a, b, d) in [
        (0, 10, 0),
        (0, 11, 10),
        (5, 5, 15),
        (4, 3, 15),
        (1, u64::MAX, u64::MAX),
    ] {
        assert!(s.prepare(3, &show(), Kind::Intro, a, b, d).is_err());
    }
    assert!(s.prepare(2, &show(), Kind::Intro, 0, 10, 18).is_err());
    assert!(s.contribute(&agent, &yes, 4, prepare()).is_err());
    p.locked = true;
    assert!(view(&p).contribute(&agent, &yes, 3, prepare()).is_err());
    p.locked = false;
    set(&mut p.settings, "introdb_api_key", Some("replacement")).unwrap();
    assert!(view(&p).contribute(&agent, &yes, 3, prepare()).is_err());
    set(&mut p.settings, "introdb_api_key", Some("synthetic")).unwrap();
    set(&mut p.settings, "intro_submit_enabled", None).unwrap();
    assert!(view(&p).contribute(&agent, &yes, 3, prepare()).is_err());
    let replacement = make();
    assert!(
        view(&replacement)
            .contribute(&agent, &yes, 3, prepare())
            .is_err()
    );
    drop(p);
    assert!(s.contribute(&agent, &yes, 3, f).is_err());
    let draft = || {
        view(&replacement)
            .prepare(3, &show(), Kind::Intro, 0, 500, 1000)
            .unwrap()
    };
    let cancelled = draft();
    assert!(
        view(&replacement)
            .contribute(&agent, &AtomicBool::new(false), 3, cancelled.clone())
            .is_err()
    );
    assert!(
        view(&replacement)
            .contribute(&agent, &yes, 3, cancelled)
            .is_err()
    );
    let snapshot = replacement.clone();
    view(&snapshot)
        .contribute(&agent, &yes, 3, draft())
        .unwrap();
    let requests = job.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].2["end_ms"], 500);
}

#[test]
fn partial_graphql_data_with_errors_cannot_create_a_skip() {
    let (mut s, job) = fixture(vec![(
        200,
        json!({"data":{"findShowsByExternalId":[{"id":"a"}]},
        "errors":[{"message":"partial"}]}),
    )]);
    s.intro.clear();
    s.anime_client = "synthetic".into();
    let result = get(&s, &show().with_external(&["anilist:26".into()]));
    assert!(result.is_empty());
    assert_eq!(job.join().unwrap().len(), 1);
}

#[test]
fn alternate_anime_catalogues_require_a_successful_prior_reply_and_distinct_id() {
    let shows = json!({"data":{"findShowsByExternalId":[{"id":"one"},{"id":"one"},{"id":"two"}]}});
    let episode = json!({"data":{"findEpisodesByShowId":[
        {"number":"6","timestamps":[{"at":6,"type":{"name":"Intro"}},{"at":27,"type":{"name":"Story"}}]}
    ]}});
    for failure in [
        (401, V::Null),
        (403, V::Null),
        (429, V::Null),
        (200, json!({"errors":[{"extensions":{"code":"FORBIDDEN"}}]})),
    ] {
        let (mut service, job) = fixture(vec![
            (200, shows.clone()),
            failure,
            (200, shows.clone()),
            (200, json!({"data":{"findEpisodesByShowId":[]}})),
            (200, episode.clone()),
        ]);
        service.intro.clear();
        service.anime_client = "fixture-client".into();
        let query = show().with_external(&["anilist:11".into()]);
        assert!(get(&service, &query).is_empty());
        let items = get(&service, &query);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].start_ms, items[0].end_ms), (6000, 27000));
        let wire = job.join().unwrap();
        assert_eq!(wire.len(), 5);
        assert_eq!(wire[0].2, wire[2].2);
        assert_eq!(wire[1].2, wire[3].2);
        assert!(
            wire[4].2["query"]
                .as_str()
                .unwrap()
                .contains("showId: \"two\"")
        );
        assert!(wire.iter().all(|(path, _, _)| path == "POST /graphql"));
    }
}

#[test]
fn lookup_rejects_unsupported_or_incomplete_ids() {
    for raw in [
        "tmdb:23",
        "mal:51",
        "",
        "tt12:3",
        "tt12:0:0",
        "mal:0:1",
        "kitsu:123/foo:1",
        "tt123&other:1:1",
    ] {
        assert!(Lookup::new("", raw, None, None, false).is_none(), "{raw}");
    }
    let mal = Lookup::new("tt12345", "mal:62322:4", Some(1), None, false).unwrap();
    assert_eq!(mal.imdb_episode(), Some(("tt12345", 1, 4)));
    let kitsu = Lookup::new("", "KITSU:12345:1:8", None, Some(9), false).unwrap();
    assert_eq!(
        (kitsu.anime, kitsu.episode),
        (Some(("kitsu", 12345)), Some(9))
    );
    let episode = Lookup::new("", " tt888:2:4 ", Some(0), Some(6), false).unwrap();
    assert_eq!(episode.imdb_episode(), Some(("tt888", 0, 6)));
    let movie = Lookup::new("tmdb:111", "tt99", None, None, true).unwrap();
    assert_eq!(movie.ids.imdb.as_deref(), Some("tt99"));
    assert!(movie.imdb_episode().is_none());
}

#[test]
fn introdb_movie_and_episode_routes_precedence_and_overlap() {
    let (s, job) = fixture(vec![
        (
            200,
            json!({"imdb_id":"tt12345","season":2,"episode":6,
            "intro":{"start_ms":150,"start_sec":1.25,"end_ms":39000},"recap":{"start_sec":-2,"end_sec":5},
            "outro":{"start_sec":2,"end_sec":2}}),
        ),
        (
            200,
            json!({"outro":{"start_ms":145500,"end_ms":230000},"post_credits":{"start_sec":201,"end_sec":217}}),
        ),
    ]);
    let ep = get(&s, &show());
    assert_eq!(ep.len(), 1);
    assert_eq!((ep[0].start_ms, ep[0].end_ms), (1250, 39000));
    let movie = Lookup::new("tt341", "tt342", None, None, true).unwrap();
    let res = get(&s, &movie);
    assert_eq!(
        (res[0].kind, res[0].end_ms, res[1].kind),
        (Kind::MovieCredits, 201000, Kind::PostCredits)
    );
    let log = job.join().unwrap();
    assert_eq!(log[0].0, "GET /segments?imdb_id=tt12345&season=2&episode=6");
    assert_eq!(log[1].0, "GET /segments?imdb_id=tt341&is_movie=true");
    assert!(
        log.iter()
            .all(|(_, h, _)| !h.iter().any(|k| k.starts_with("authorization:")))
    );
}

#[test]
fn opt_in_submission_and_verification_have_distinct_status_rules() {
    let (mut s, job) = fixture(vec![
        (400, V::Null),
        (401, V::Null),
        (201, V::Null),
        (400, V::Null),
    ]);
    let agent = net::client(2);
    let owner = std::sync::Arc::new(());
    s.owner = Some((1, std::sync::Arc::downgrade(&owner)));
    let alive = AtomicBool::new(true);
    assert!(s.prepare(1, &show(), Kind::Intro, 200, 500, 600).is_err());
    assert!(s.verify_key(&agent, &alive, "\r\n").is_err());
    assert!(s.verify_key(&agent, &alive, "example-key").is_ok());
    assert!(s.verify_key(&agent, &alive, "example-key").is_err());
    s.submit_key = "example-key".into();
    assert!(
        s.prepare(1, &show(), Kind::MovieCredits, 0, 500, 600)
            .is_err()
    );
    assert!(s.prepare(1, &show(), Kind::Intro, 501, 500, 800).is_err());
    let make = || {
        s.prepare(1, &show(), Kind::Recap, 1250, 9000, 9000)
            .unwrap()
    };
    let pending = make();
    assert!(s.contribute(&agent, &alive, 1, pending.clone()).is_ok());
    assert!(s.contribute(&agent, &alive, 1, pending).is_err());
    assert!(s.contribute(&agent, &alive, 1, make()).is_err());
    let seen = job.join().unwrap();
    for (path, h, _) in &seen {
        assert_eq!(path, "POST /submit");
        assert!(h.iter().any(|v| v == "authorization: bearer example-key"));
        assert!(h.iter().any(|v| v == "content-type: application/json"));
    }
    assert_eq!(seen[0].2, json!({}));
    assert_eq!(
        seen[2].2,
        json!({"imdb_id":"tt12345","season":2,"episode":6,
        "start_ms":1250,"end_ms":9000,"start_sec":1.25,"end_sec":9.0,"segment_type":"recap"})
    );
}

#[test]
fn redirects_mismatches_oversize_and_disabled_services_do_not_produce_actions() {
    let (mut s, job) = fixture(vec![
        (302, V::Null),
        (
            200,
            json!({"imdb_id":"tt999","intro":{"start_sec":2,"end_sec":3}}),
        ),
        (200, json!({"season":9,"intro":{"start_sec":2,"end_sec":3}})),
        (
            200,
            json!({"episode":7,"intro":{"start_sec":2,"end_sec":3}}),
        ),
        (
            200,
            json!({"intro":{"start_sec":1,"end_sec":2},"padding":"x".repeat(1024*1024)}),
        ),
    ]);
    s.enabled = false;
    assert!(get(&s, &show()).is_empty());
    s.enabled = true;
    assert!(
        s.fetch(&net::client(2), &AtomicBool::new(false), &show())
            .is_empty()
    );
    for _ in 0..5 {
        assert!(get(&s, &show()).is_empty())
    }
    let seen = job.join().unwrap();
    assert!(seen.iter().all(|(r, _, _)| r.starts_with("GET /segments?")));
}

#[test]
fn api_priority_then_anime_graphql_uses_best_complete_timestamps() {
    let (mut s, job) = fixture(vec![
        (200, json!({"intro":{"start_sec":30,"end_sec":50}})),
        (
            200,
            json!({"found":true,"results":[
            {"skipType":"op","interval":{"startTime":29,"endTime":51}},
            {"skipType":"recap","interval":{"startTime":1,"endTime":28}},
            {"skipType":"ed","interval":{"startTime":2,"endTime":1}}]}),
        ),
        (
            200,
            json!({"data":{"findShowsByExternalId":[{"id":"bad\"id"},{"id":"show-2"}]}}),
        ),
        (
            200,
            json!({"data":{"findEpisodesByShowId":[
            {"number":"6","baseDuration":240,"timestamps":[{"at":220,"type":{"name":"Credits"}}]},
            {"number":"6","baseDuration":240,"timestamps":[{"at":30,"type":{"name":"Intro"}},
                {"at":210,"type":{"name":"Mixed Credits"}},{"at":60,"type":{"name":"Story"}}]},
            {"number":"7","timestamps":[{"at":200,"type":{"name":"Credits"}}]}]}}),
        ),
    ]);
    s.anime_client = "example-client".into();
    let rows = get(
        &s,
        &show().with_external(&["mal:90".into(), "anilist:91".into()]),
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[0].provider, rows[1].provider, rows[2].provider),
        ("introdb", "aniskip", "animeskip")
    );
    assert_eq!((rows[2].start_ms, rows[2].end_ms), (210000, u64::MAX));
    let seen = job.join().unwrap();
    assert_eq!(
        seen[1].0,
        "GET /v2/skip-times/90/6?types=op&types=ed&types=recap&types=mixed-op&types=mixed-ed&episodeLength=0"
    );
    for (i, (path, headers, _)) in seen.iter().enumerate() {
        assert_eq!(
            headers.iter().any(|x| x == "x-client-id: example-client"),
            i >= 2
        );
        if i >= 2 {
            assert_eq!(path, "POST /graphql")
        }
    }
    assert!(
        seen[2].2["query"]
            .as_str()
            .unwrap()
            .contains("serviceId: \"91\"")
    );
    assert!(
        seen[3].2["query"]
            .as_str()
            .unwrap()
            .contains("showId: \"show-2\"")
    );
}

#[test]
fn simkl_sibling_and_episode_mapping_use_anime_local_episode() {
    let (mut s, job) = fixture(vec![
        (404, V::Null),
        (200, json!([{"type":"anime","ids":{"simkl":77}}])),
        (200, json!({"season":1,"ids":{"mal":"20"}})),
        (
            200,
            json!({"mapped_tvdb_seasons":[{"tvdb_season":2,"simkl_id":88}]}),
        ),
        (200, json!({"season":2,"ids":{"mal":21}})),
        (200, json!([{"episode":3,"tvdb":{"season":2,"episode":6}}])),
        (
            200,
            json!({"found":true,"results":[{"skipType":"mixed-op","interval":{"startTime":10,"endTime":55}}]}),
        ),
    ]);
    s.simkl_client = "test-application".into();
    let rows = get(&s, &show());
    assert_eq!((rows[0].provider, rows[0].kind), ("aniskip", Kind::Intro));
    let seen = job.join().unwrap();
    assert!(
        seen[1]
            .0
            .starts_with("GET /search/id?imdb=tt12345&client_id=test-application&app-name=")
    );
    assert!(
        seen[3]
            .0
            .starts_with("GET /anime/77?extended=full_anime_seasons&")
    );
    assert!(seen[5].0.starts_with("GET /anime/episodes/88?"));
    assert!(seen[6].0.starts_with("GET /v2/skip-times/21/3?"));
}

#[test]
fn kitsu_reverse_mapping_and_tmdb_movie_keep_auth_scoped() {
    let (mut s, job) = fixture(vec![
        (200, json!([{"type":"anime","ids":{"simkl":77}}])),
        (200, json!({"ids":{"imdb":"tt111","mal":"20"}})),
        (200, json!([{"episode":5,"tvdb":{"season":3,"episode":12}}])),
        (200, json!({"intro":{"start_sec":10,"end_sec":32}})),
        (404, V::Null),
        (200, json!({"id":42,"imdb_id":"tt222"})),
        (200, json!({"outro":{"start_sec":123,"end_sec":232}})),
    ]);
    s.simkl_client = "test-application".into();
    s.tmdb_key = "synthetic.tmdb.key".into();
    let anime = Lookup::new("", "kitsu:141:5", None, None, false).unwrap();
    assert_eq!(get(&s, &anime)[0].kind, Kind::Intro);
    let movie = Lookup::new("tmdb:42", "", None, None, true).unwrap();
    assert_eq!(get(&s, &movie)[0].kind, Kind::MovieCredits);
    let seen = job.join().unwrap();
    assert_eq!(seen[3].0, "GET /segments?imdb_id=tt111&season=3&episode=12");
    assert!(seen[4].0.starts_with("GET /v2/skip-times/20/5?"));
    assert_eq!(seen[5].0, "GET /3/movie/42/external_ids");
    assert_eq!(seen[6].0, "GET /segments?imdb_id=tt222&is_movie=true");
    for (i, (_, h, _)) in seen.iter().enumerate() {
        assert_eq!(
            h.iter()
                .any(|k| k == "authorization: bearer synthetic.tmdb.key"),
            i == 5
        )
    }
}

#[test]
fn intro_lookup_and_contribution_are_independent() {
    let mut settings = Properties::new();
    if option_env!("INTRODB_API_URL").is_none() && !net::isolated() {
        let fresh = Services::from(&settings);
        assert_eq!(fresh.intro, "https://api.introdb.app");
        assert!(!fresh.capabilities().lookup_ready);
    }
    set(&mut settings, "introdb_lookup_enabled", Some("true")).unwrap();
    let on = Services::from(&settings);
    assert!(on.capabilities().lookup_ready && !on.capabilities().submit_enabled);
    set(&mut settings, "introdb_lookup_enabled", Some("false")).unwrap();
    set(&mut settings, "intro_submit_enabled", Some("true")).unwrap();
    let off = Services::from(&settings);
    assert!(!off.capabilities().lookup_ready && off.capabilities().submit_enabled);
    assert!(get(&off, &show()).is_empty());
}
