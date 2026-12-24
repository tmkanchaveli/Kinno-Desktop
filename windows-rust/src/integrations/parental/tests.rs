use super::*;
use crate::{model::Data, storage::Legacy};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

const PATH: &str = "/titles/tt101/parentsGuide";
const GUIDE: &str = r#"{"parentsGuide":[
    {"category":"ALCOHOL_DRUGS","severityBreakdowns":[{"severityLevel":"none","voteCount":7},{"severityLevel":"severe","voteCount":7}]},
    {"category":"FRIGHTENING_INTENSE_SCENES","severityBreakdowns":[{"severityLevel":"mild","voteCount":6}]},
    {"category":"SEXUAL_CONTENT","severityBreakdowns":[{"severityLevel":"none","voteCount":1},{"severityLevel":"mild","voteCount":2}]},
    {"category":"PROFANITY","severityBreakdowns":[{"severityLevel":"severe","voteCount":1},{"severityLevel":"moderate","voteCount":8}]},
    {"category":"violence","severityBreakdowns":[{"severityLevel":"none","voteCount":2},{"severityLevel":"mild","voteCount":5},{"severityLevel":"SEVERE","voteCount":9}]},
    {"category":"ignored-private","severityBreakdowns":[{"severityLevel":"severe","voteCount":50}]}
],"private":"untrusted prose"}"#;
fn profile() -> Profile {
    Profile::new(1, "Synthetic")
}
fn show() -> Title {
    Title {
        id: "tt101".into(),
        kind: "series".into(),
        provider: "alpha".into(),
        ..Default::default()
    }
}
fn episode() -> Episode {
    Episode {
        id: "tt101:1:2".into(),
        season: 1,
        number: 2,
        ..Default::default()
    }
}

#[test]
fn desktop_vote_dominance_and_sort_are_stable_and_only_known_labels_escape() {
    let warnings = parse(GUIDE.as_bytes()).unwrap();
    let labels = warnings
        .iter()
        .map(|w| (w.category.label(), w.severity.label()))
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        [
            ("Violence", "Severe"),
            ("Profanity", "Moderate"),
            ("Nudity", "Mild"),
            ("Frightening", "Mild")
        ]
    );
    let response = json!({"parentsGuide":[
        {"category":"VIOLENCE","severityBreakdowns":[{"severityLevel":"none","voteCount":12},
            {"severityLevel":"mild","voteCount":7},{"severityLevel":"moderate","voteCount":3}]},
        {"category":"ALCOHOL_DRUGS","severityBreakdowns":[{"severityLevel":"moderate","voteCount":5},{"severityLevel":"severe","voteCount":5}]},
        {"category":"FRIGHTENING_INTENSE_SCENES","severityBreakdowns":[{"severityLevel":"private-diagnostic","voteCount":200}]},
        {"category":"PROFANITY","severityBreakdowns":null}
    ]});
    assert_eq!(
        parse(response.to_string().as_bytes()).unwrap(),
        [Warning {
            category: Category::Alcohol,
            severity: Severity::Moderate
        }]
    );
    for invalid in [
        r#"{"parentsGuide":null}"#,
        r#"{"parentsGuide":[{"category":"VIOLENCE","severityBreakdowns":[{"severityLevel":"severe","voteCount":-2}]}]}"#,
        "{}",
        "private",
    ] {
        assert_eq!(parse(invalid.as_bytes()).err().as_deref(), Some(INVALID));
    }
}

#[test]
fn identity_resolution_obeys_parent_video_alias_and_mapping_priority() {
    for raw in [
        "tt15398776:1:2",
        "series:tt15398776:1:2",
        "imdb:tt15398776",
        "movie:imdb:tt15398776",
    ] {
        assert!(identifier(raw, false) == Some(Lookup::Imdb("tt15398776".into())));
    }
    for raw in [
        "12345",
        "tmdb:12345",
        "series:tmdb:12345",
        "tv/tmdb/12345",
        "TmDb|12345|1|2",
    ] {
        assert!(
            identifier(raw, false)
                == Some(Lookup::Tmdb {
                    movie: false,
                    id: 12345
                })
        );
    }
    for raw in [
        "tmdb:0",
        "tmdb:-3",
        "tmdb:2147483648",
        "tt123XYZ",
        "tmdb:1#frag",
        "C:\\secret\\tt101",
        "archive-tt101",
        "movie.mkv",
        "https://host.invalid/tt101",
        "tt101?token=PRIVATE",
        "tmdb:123://x",
        "mal:123",
    ] {
        assert!(identifier(raw, true).is_none());
    }
    let mut t = show();
    let mut ep = episode();
    t.external_ids = vec!["tt999".into()];
    ep.id = "tt202:1:2".into();
    assert!(lookup(&t, &ep) == Some(Lookup::Imdb("tt101".into())));
    t.id = "tmdb:42".into();
    assert!(lookup(&t, &ep) == Some(Lookup::Imdb("tt202".into())));
    ep.id = "opaque".into();
    assert!(lookup(&t, &ep) == Some(Lookup::Imdb("tt999".into())));
    t.external_ids.clear();
    assert!(
        lookup(&t, &ep)
            == Some(Lookup::Tmdb {
                movie: false,
                id: 42
            })
    );
}

#[test]
fn defaults_scoped_migration_and_review_without_a_port_fail_closed() {
    let default = profile();
    assert!(enabled(&default));
    let d = Data::from_legacy(Legacy::from([(
        "nuvio_player_settings".into(),
        [
            (format!("{KEY}_1"), "false".into()),
            (format!("{KEY}_2"), "true".into()),
        ]
        .into(),
    )]))
    .unwrap();
    assert!(!enabled(d.active()));
    for port in [
        None,
        Some("65536"),
        Some("-1"),
        Some("0"),
        Some("+45"),
        Some("http://127.0.0.1:5"),
        Some("123?"),
    ] {
        assert!(Endpoints::review(port, false, None).is_none());
    }
    assert!(Endpoints::review(Some("9999"), true, None).is_none());
    assert!(
        Cache::default()
            .job(&default, &show(), &episode())
            .is_none()
    );
    let cache = local("9999", None);
    assert!(cache.job(d.active(), &show(), &episode()).is_none());
    let mut p = default;
    p.locked = true;
    assert!(cache.job(&p, &show(), &episode()).is_none());
    p.admitted = true;
    assert!(cache.job(&p, &show(), &episode()).is_some());
    for t in [
        Title {
            kind: "live".into(),
            ..show()
        },
        Title {
            provider: "local".into(),
            ..show()
        },
        Title {
            provider: "offline".into(),
            ..show()
        },
        Title {
            id: "srv1:tt101".into(),
            ..show()
        },
        Title {
            id: "local-tt101".into(),
            ..show()
        },
        Title {
            year: "2100".into(),
            ..show()
        },
    ] {
        assert!(cache.job(&p, &t, &episode()).is_none());
    }
    assert!(
        cache
            .job(
                &p,
                &show(),
                &Episode {
                    unavailable: true,
                    ..episode()
                }
            )
            .is_none()
    );
    assert!(
        cache
            .job(
                &p,
                &show(),
                &Episode {
                    released: "2100-01-01".into(),
                    ..episode()
                }
            )
            .is_none()
    );
    assert!(
        cache
            .job(
                &p,
                &Title {
                    id: "tmdb:1".into(),
                    ..show()
                },
                &Episode::default()
            )
            .is_none()
    );
}

fn local(port: &str, map: Option<&str>) -> Cache {
    Cache {
        fixture: Endpoints::review(Some(port), map.is_some(), map),
        ..Default::default()
    }
}

struct Answer {
    path: &'static str,
    response: &'static str,
    status: u16,
    bearer: bool,
    wait: Duration,
    cancel: Option<Arc<AtomicBool>>,
    declared: Option<usize>,
}
fn ok() -> Answer {
    Answer {
        path: PATH,
        response: GUIDE,
        status: 200,
        bearer: false,
        wait: Duration::ZERO,
        cancel: None,
        declared: None,
    }
}

fn server(answers: Vec<Answer>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let handle = thread::spawn(move || {
        for step in answers {
            let stop = Instant::now() + Duration::from_secs(3);
            let mut socket = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(Instant::now() < stop);
                thread::sleep(Duration::from_millis(1));
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut request).unwrap() > 0 && request.len() < 8192);
            }
            assert!(request.starts_with(&format!("GET {} HTTP/1.1", step.path)));
            let lower = request.to_ascii_lowercase();
            assert!(lower.contains("accept: application/json"));
            assert_eq!(lower.contains("authorization:"), step.bearer);
            assert_eq!(
                lower.contains("authorization: bearer synthetic.bearer"),
                step.bearer
            );
            for disallowed in [
                "cookie:",
                "referer:",
                "private-credential",
                "synthetic viewer",
                "x-kinno-test",
            ] {
                assert!(!lower.contains(disallowed));
            }
            if let Some(token) = step.cancel {
                token.store(false, std::sync::atomic::Ordering::Release);
            }
            thread::sleep(step.wait);
            let extra = if step.status == 302 {
                "Location: http://127.0.0.1:9/rejected\r\n"
            } else {
                ""
            };
            let _ = write!(
                socket,
                "HTTP/1.1 {} test\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{}",
                step.status,
                step.declared.unwrap_or(step.response.len()),
                step.response
            );
        }
    });
    (port, handle)
}

#[test]
fn title_cache_is_bounded_per_runtime_profile_and_replies_bind_the_exact_episode() {
    let (port, worker) = server(vec![ok(), ok(), ok()]);
    let cache = local(&port, None);
    let agent = net::client(2);
    let p = profile();
    let t = show();
    let ep = episode();
    let alive = AtomicBool::new(true);
    let run =
        |p: &Profile, ep: &Episode| cache.job(p, &t, ep).unwrap().run(&agent, &alive).unwrap();
    let first = run(&p, &ep);
    let later = Episode {
        number: 3,
        id: "tt101:1:3".into(),
        ..episode()
    };
    assert_eq!(first.warnings(&p, &t, &ep).unwrap().len(), 4);
    assert!(first.warnings(&p, &t, &later).is_none());
    let next = run(&p, &later); // Same title, new presentation session, no HTTP request.
    assert_eq!(next.warnings(&p, &t, &later), first.warnings(&p, &t, &ep));
    assert_eq!(cache.entries.lock().unwrap().len(), 1);
    let mut changed = p.clone();
    changed.settings.insert(KEY.into(), "false".into());
    assert!(first.warnings(&changed, &t, &ep).is_none());
    changed = p.clone();
    changed.locked = true;
    assert!(first.warnings(&changed, &t, &ep).is_none());
    changed = p.clone();
    changed.identity.owner = "different".into();
    assert!(first.warnings(&changed, &t, &ep).is_none());
    let reloaded: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(first.warnings(&reloaded, &t, &ep).is_none());
    run(&reloaded, &ep);
    assert_eq!(cache.entries.lock().unwrap().len(), 2);
    cache.entries.lock().unwrap().front_mut().unwrap().expires = Instant::now();
    run(&p, &ep);
    worker.join().unwrap();
    assert_eq!(cache.entries.lock().unwrap().len(), 2);
    let cancelled = cache
        .job(&p, &t, &ep)
        .unwrap()
        .run(&agent, &AtomicBool::new(false));
    assert!(cancelled.is_err());
}

#[test]
fn tmdb_mapping_credentials_are_exclusive_to_the_matching_movie_or_tv_endpoint() {
    for (kind, path, key, bearer) in [
        (
            "movie",
            "/3/movie/42/external_ids?api_key=synthetic",
            "synthetic",
            false,
        ),
        (
            "series",
            "/3/tv/42/external_ids",
            "Bearer synthetic.bearer",
            true,
        ),
    ] {
        let (mapping, mapped) = server(vec![Answer {
            path,
            bearer,
            response: r#"{"id":42,"imdb_id":"tt101"}"#,
            ..ok()
        }]);
        let (guide, worker) = server(vec![ok()]);
        let cache = local(&guide, Some(&mapping));
        let mut p = profile();
        p.settings.insert(tmdb::CREDENTIAL.into(), key.into());
        p.settings
            .insert("other".into(), "private-credential".into());
        let t = Title {
            id: "tmdb:42".into(),
            kind: kind.into(),
            ..show()
        };
        let ep = Episode::default();
        let reply = cache
            .job(&p, &t, &ep)
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(true))
            .unwrap();
        mapped.join().unwrap();
        worker.join().unwrap();
        assert_eq!(reply.warnings(&p, &t, &ep).unwrap().len(), 4);
        p.settings.remove(tmdb::CREDENTIAL);
        assert!(reply.warnings(&p, &t, &ep).is_none());
    }
}

#[test]
fn malformed_mapping_is_never_forwarded_to_the_guide_service() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let guide = listener.local_addr().unwrap().port().to_string();
    let mut p = profile();
    p.settings
        .insert(tmdb::CREDENTIAL.into(), "synthetic".into());
    let t = Title {
        id: "tmdb:42".into(),
        ..show()
    };
    for response in [
        r#"{"id":43,"imdb_id":"tt101"}"#,
        r#"{"id":42,"imdb_id":"tt101?private"}"#,
        r#"{"imdb_id":null}"#,
    ] {
        let (port, worker) = server(vec![Answer {
            path: "/3/tv/42/external_ids?api_key=synthetic",
            response,
            ..ok()
        }]);
        let cache = local(&guide, Some(&port));
        let bad = cache
            .job(&p, &t, &Episode::default())
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(true));
        worker.join().unwrap();
        assert_eq!(bad.err().as_deref(), Some(INVALID));
        assert!(listener.accept().is_err());
        assert!(cache.entries.lock().unwrap().is_empty());
    }
}

#[test]
fn redirects_offline_malformed_and_empty_reports_recover_on_next_playback() {
    let (port, worker) = server(vec![
        Answer {
            status: 302,
            ..ok()
        },
        Answer {
            status: 503,
            response: "private body",
            ..ok()
        },
        Answer {
            response: r#"{"parentsGuide":[{"category":"VIOLENCE","severityBreakdowns":4}]}"#,
            ..ok()
        },
        Answer {
            response: r#"{"parentsGuide":[]}"#,
            ..ok()
        },
        ok(),
    ]);
    let cache = local(&port, None);
    let p = profile();
    let agent = net::client(2);
    let run = || {
        cache
            .job(&p, &show(), &episode())
            .unwrap()
            .run(&agent, &AtomicBool::new(true))
    };
    for _ in 0..3 {
        assert_eq!(run().err().as_deref(), Some(INVALID));
    }
    assert!(run().unwrap().warnings(&p, &show(), &episode()).is_none());
    assert!(cache.entries.lock().unwrap().is_empty());
    assert_eq!(
        run()
            .unwrap()
            .warnings(&p, &show(), &episode())
            .unwrap()
            .len(),
        4
    );
    worker.join().unwrap();
}

#[test]
fn disconnected_and_slow_workers_never_commit_a_warning() {
    let (port, worker) = server(vec![Answer {
        wait: Duration::from_millis(420),
        ..ok()
    }]);
    let cache = local(&port, None);
    let p = profile();
    let make = || cache.job(&p, &show(), &episode()).unwrap();
    assert!(
        make()
            .run(&net::client(2), &AtomicBool::new(false))
            .is_err()
    );
    assert!(
        make()
            .run(&ureq::Agent::new_with_defaults(), &AtomicBool::new(true))
            .is_err()
    );
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(120)))
            .build(),
    );
    let start = Instant::now();
    assert!(make().run(&agent, &AtomicBool::new(true)).is_err());
    let duration = start.elapsed();
    worker.join().unwrap();
    assert!(duration < Duration::from_millis(400));
    assert!(cache.entries.lock().unwrap().is_empty());
}

#[test]
fn in_flight_cancel_limits_and_cache_capacity_do_not_affect_other_sessions() {
    let alive = Arc::new(AtomicBool::new(true));
    let (port, worker) = server(vec![
        Answer {
            cancel: Some(alive.clone()),
            ..ok()
        },
        Answer {
            declared: Some(512 * 1024 + 1),
            ..ok()
        },
        ok(),
    ]);
    let cache = local(&port, None);
    let agent = net::client(2);
    let p = profile();
    let run = || {
        cache
            .job(&p, &show(), &episode())
            .unwrap()
            .run(&agent, &alive)
    };
    assert!(run().is_err());
    alive.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(run().err().as_deref(), Some(INVALID));
    {
        let mut entries = cache.entries.lock().unwrap();
        assert!(entries.is_empty());
        for n in 0..LIMIT {
            let mut scope = Scope::new(&p, &show(), &episode()).unwrap();
            scope.target = Lookup::Imdb(format!("tt{n}"));
            entries.push_back(Entry {
                scope,
                endpoints: cache.fixture.clone().unwrap(),
                expires: Instant::now() + TTL,
                warnings: parse(GUIDE.as_bytes()).unwrap(),
            });
        }
    }
    assert_eq!(
        run()
            .unwrap()
            .warnings(&p, &show(), &episode())
            .unwrap()
            .len(),
        4
    );
    worker.join().unwrap();
    let entries = cache.entries.lock().unwrap();
    assert_eq!(entries.len(), LIMIT);
    assert!(entries.front().unwrap().scope.target == Lookup::Imdb("tt1".into()));
    assert!(entries.back().unwrap().scope.target == Lookup::Imdb("tt101".into()));
}
