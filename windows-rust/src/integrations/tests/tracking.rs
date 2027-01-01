//! Synthetic desktop tracker contracts. No live account access.
use super::*;
use crate::integrations::{
    actions as control,
    choices::{self, Anime, More},
};

fn measured() -> Progress {
    Progress {
        position_ms: 1000,
        duration_ms: 10000,
        ..Default::default()
    }
}
fn opted(s: &Server) -> Profile {
    let mut p = account(s, Trakt);
    assert!(control::set_automatic(&mut p, Trakt, true).is_err());
    p.tracking.select_progress(Some(Trakt)).unwrap();
    assert!(control::set_automatic(&mut p, Trakt, true).is_err());
    control::set_reporting(&mut p, Trakt, true).unwrap();
    assert!(!control::automatic(&p, Trakt));
    control::set_automatic(&mut p, Trakt, true).unwrap();
    p
}
fn stage(p: &mut Profile, phase: Phase) {
    assert!(
        control::playback(p)
            .unwrap()
            .queue(p, &movie(), None, phase, &measured())
            .unwrap()
    )
}
fn scrobble(c: Call) -> Answer {
    assert!(c.headers["authorization"] == "Bearer unit-access");
    match c.route() {
        "/users/settings" => identity(),
        "/scrobble/start" | "/scrobble/stop" | "/scrobble/pause" => {
            assert_eq!(c.method, "POST");
            assert_eq!(c.json()["movie"]["ids"]["imdb"], "tt1234567");
            assert_eq!(c.json()["progress"], 10.0);
            ok(json!({"action":c.route().rsplit('/').next(),"progress":10}))
        }
        _ => panic!(),
    }
}
#[test]
fn only_new_automatic_events_advance_in_order_behind_durable_reservations() {
    let mut s = Server::new(scrobble);
    let mut p = opted(&s);
    let session = control::playback(&p).unwrap();
    stage(&mut p, Phase::Start);
    assert!(
        !session
            .queue(&mut p, &movie(), None, Phase::Start, &measured())
            .unwrap()
    );
    assert_eq!(control::automatic_ready(&p), Some(Trakt));
    let job = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert!(p.tracking.uncertain(Trakt));
    assert!(control::reserve_automatic(&mut p, Trakt).is_err());
    stage(&mut p, Phase::Pause);
    assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    assert_eq!(p.tracking.pending(Trakt), 1);
    let next = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert!(matches!(s.apply(next, &mut p), Outcome::Sent));
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(s.finish(), 4);
}
fn reload(p: &mut Profile) {
    p.tracking = serde_json::from_slice(&serde_json::to_vec(&p.tracking).unwrap()).unwrap()
}
#[test]
fn live_trakt_reports_pass_held_playback_without_replaying_it() {
    let mut s = Server::new(scrobble);
    let mut p = opted(&s);
    stage(&mut p, Phase::Pause);
    reload(&mut p);
    assert_eq!(control::automatic_ready(&p), None);
    stage(&mut p, Phase::Start);
    let job = control::reserve_automatic(&mut p, Trakt).unwrap();
    stage(&mut p, Phase::Stop);
    assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    let job = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    assert_eq!(p.tracking.pending(Trakt), 1);
    assert!(matches!(p.tracking.accounts[&Trakt].changes[0].action, Action::Scrobble(Phase::Pause, _)));
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(s.finish(), 4);
}

#[test]
fn manual_restored_replaced_or_interrupted_events_cannot_be_promoted() {
    let mut s = Server::new(|_| panic!());
    let mut p = opted(&s);
    control::set_automatic(&mut p, Trakt, false).unwrap();
    stage(&mut p, Phase::Start);
    control::set_automatic(&mut p, Trakt, true).unwrap();
    stage(&mut p, Phase::Pause);
    assert_eq!(control::automatic_ready(&p), None);
    p.tracking.resolve(Trakt, false).unwrap();
    assert_eq!(control::automatic_ready(&p), None);
    p.tracking.resolve(Trakt, false).unwrap();
    let old = control::playback(&p).unwrap();
    stage(&mut p, Phase::Start);
    reload(&mut p);
    assert!(control::automatic(&p, Trakt));
    assert!(
        old.queue(&mut p, &movie(), None, Phase::Pause, &measured())
            .is_err()
    );
    assert_eq!(control::automatic_ready(&p), None);
    p.tracking.resolve(Trakt, false).unwrap();
    stage(&mut p, Phase::Start);
    drop(control::reserve_automatic(&mut p, Trakt).unwrap());
    reload(&mut p);
    assert!(p.tracking.uncertain(Trakt));
    assert!(control::reserve_automatic(&mut p, Trakt).is_err());
    p.tracking.resolve(Trakt, false).unwrap();
    let old = control::playback(&p).unwrap();
    p.tracking.select_progress(None).unwrap();
    p.tracking.select_progress(Some(Trakt)).unwrap();
    assert!(!control::reporting(&p, Trakt));
    p.tracking.disconnect(Trakt).unwrap();
    for who in ["4", "99"] {
        let mut login = account(&s, Trakt).tracking.accounts.remove(&Trakt).unwrap();
        login.login.subject = who.into();
        p.tracking.accounts.insert(Trakt, login);
        p.tracking.select_progress(Some(Trakt)).unwrap();
        assert!(!control::automatic(&p, Trakt));
        control::set_reporting(&mut p, Trakt, true).unwrap();
        control::set_automatic(&mut p, Trakt, true).unwrap();
        assert!(
            old.queue(&mut p, &movie(), None, Phase::Stop, &measured())
                .is_err()
        );
        p.tracking.disconnect(Trakt).unwrap();
    }
    assert_eq!(s.finish(), 0)
}
#[test]
fn suspension_revocation_cancellation_and_late_receipts_cannot_transfer() {
    let mut s = Server::new(scrobble);
    for mode in 0..5 {
        let mut p = opted(&s);
        let session = control::playback(&p).unwrap();
        stage(&mut p, Phase::Start);
        let job = control::reserve_automatic(&mut p, Trakt).unwrap();
        if mode == 4 {
            let receipt = s.run(job).unwrap();
            control::suspend_automatic(&p);
            assert!(receipt.apply(&mut p).is_err());
        } else {
            match mode {
                0 => control::suspend_automatic(&p),
                1 => control::set_automatic(&mut p, Trakt, false).unwrap(),
                2 => control::set_reporting(&mut p, Trakt, false).unwrap(),
                _ => {}
            }
            assert!(
                job.run(&net::client(2), &AtomicBool::new(mode != 3))
                    .is_err()
            );
        }
        if mode != 3 {
            assert!(
                session
                    .queue(&mut p, &movie(), None, Phase::Pause, &measured())
                    .is_err()
            );
        }
        assert!(p.tracking.uncertain(Trakt));
        assert_eq!(control::automatic_ready(&p), None);
    }
    assert_eq!(s.finish(), 2);
}
#[test]
fn suspension_while_checking_identity_blocks_the_post() {
    let (tx, rx) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let mut s = Server::new(move |c| {
        assert_eq!(c.route(), "/users/settings");
        tx.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        identity()
    });
    let mut p = opted(&s);
    stage(&mut p, Phase::Pause);
    let job = control::reserve_automatic(&mut p, Trakt).unwrap();
    let handle = thread::spawn(move || job.run(&net::client(4), &AtomicBool::new(true)));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    control::suspend_automatic(&p);
    release.send(()).unwrap();
    assert!(handle.join().unwrap().is_err());
    assert_eq!(s.finish(), 1);
    assert!(p.tracking.uncertain(Trakt));
}
#[test]
fn trakt_stop_conflict_only_advances_a_recognized_duplicate() {
    let receipt = json!({
        "watched_at":"2026-05-14T23:46:29Z",
        "expires_at":"2026-05-15T00:46:29Z"
    });
    let mut with_id = receipt.clone();
    with_id["id"] = json!(17);
    let mut rejected = receipt.clone();
    rejected["error"] = json!("conflict");
    for (phase, body, duplicate) in [
        (Phase::Stop, receipt.clone(), true),
        (Phase::Stop, with_id, true),
        (Phase::Pause, receipt.clone(), false),
        (Phase::Stop, rejected, false),
        (Phase::Stop, json!({"error":"conflict"}), false),
        (
            Phase::Stop,
            json!({"watched_at":"bad","expires_at":"bad"}),
            false,
        ),
        (
            Phase::Stop,
            json!({
                "watched_at":receipt["expires_at"], "expires_at":receipt["watched_at"]
            }),
            false,
        ),
        (
            Phase::Stop,
            json!({
                "watched_at":receipt["watched_at"], "expires_at":receipt["expires_at"],
                "movie":{"ids":{"imdb":"tt7654321"}}
            }),
            false,
        ),
    ] {
        let mut s = Server::new(move |c| match c.route() {
            "/scrobble/stop" | "/scrobble/pause" => {
                assert_eq!(c.method, "POST");
                assert_eq!(c.json()["movie"]["ids"]["imdb"], "tt1234567");
                assert_eq!(c.json()["progress"], 95.0);
                (409, body.clone(), "")
            }
            _ => scrobble(c),
        });
        let mut p = opted(&s);
        let progress = Progress {
            position_ms: 9500,
            ..measured()
        };
        assert!(
            control::playback(&p)
                .unwrap()
                .queue(&mut p, &movie(), None, phase, &progress)
                .unwrap()
        );
        stage(&mut p, Phase::Start);
        let job = control::reserve_automatic(&mut p, Trakt).unwrap();
        let outcome = s.apply(job, &mut p);
        if duplicate {
            assert!(matches!(outcome, Outcome::Sent));
            assert!(!p.tracking.uncertain(Trakt));
            assert_eq!(p.tracking.pending(Trakt), 1);
            assert_eq!(control::automatic_ready(&p), Some(Trakt));
            let next = control::reserve_automatic(&mut p, Trakt).unwrap();
            assert!(matches!(s.apply(next, &mut p), Outcome::Sent));
            assert_eq!(p.tracking.pending(Trakt), 0);
            assert_eq!(s.finish(), 4);
        } else {
            assert!(matches!(outcome, Outcome::Failed(_)));
            assert!(p.tracking.uncertain(Trakt));
            assert_eq!(p.tracking.pending(Trakt), 2);
            assert_eq!(control::automatic_ready(&p), None);
            assert_eq!(s.finish(), 2);
        }
    }
}
#[test]
fn failed_or_unverified_writes_require_explicit_review_before_retry() {
    for code in [200, 403, 429, 503, 0] {
        let mut fail = true;
        let mut s = Server::new(move |c| {
            if fail {
                if c.route() == "/users/settings" {
                    if code == 0 {
                        return ok(json!({"user":{"ids":{"trakt":6}}}));
                    }
                    return identity();
                }
                fail = false;
                return err(code);
            }
            scrobble(c)
        });
        let mut p = opted(&s);
        stage(&mut p, Phase::Start);
        stage(&mut p, Phase::Stop);
        let job = control::reserve_automatic(&mut p, Trakt).unwrap();
        assert!(
            matches!(s.apply(job,&mut p),Outcome::Failed(ref e) if !e.contains("private-diagnostic"))
        );
        assert_eq!(p.tracking.uncertain(Trakt), matches!(code, 200 | 503));
        assert_eq!(control::automatic_ready(&p), None);
        if code == 503 {
            let job = control::pending(&p, Trakt)[0].send(&mut p, true).unwrap();
            assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
            assert_eq!(control::automatic_ready(&p), None);
        }
        assert_eq!(
            s.finish(),
            match code {
                0 => 1,
                503 => 4,
                _ => 2,
            }
        )
    }
}

#[test]
fn tracker_settings_are_per_slot_preserve_raw_unknowns_and_do_not_authorize_writes() {
    let mut p = Profile::new(2, "Test");
    let mut other = Profile::new(1, "Other");
    let source = json!({"moreLikeThisSource":"SIMKL","continueWatchingDaysCap":2,
        "simklAnimeIdPreference":"KITSU","ratingSource":" sIMKL ","watchProgressSource":"trakt",
        "automatic":true,"reporting":true,"other":"secret-do-not-copy"});
    let legacy = crate::storage::Legacy::from([(
        "nuvio_trakt_settings".into(),
        BTreeMap::from([
            ("trakt_settings_2".into(), source.to_string()),
            (
                "trakt_settings_1".into(),
                json!({"ratingSource":"future","simklAnimeIdPreference":"XYZ"}).to_string(),
            ),
        ]),
    )]);
    for profile in [&mut p, &mut other] {
        migrate(profile, &legacy).unwrap();
        reload(profile);
        assert!(
            control::playback(profile).is_none() && control::automatic_ready(profile).is_none()
        );
        assert_eq!(choices::effective_recommendations(profile), More::Tmdb);
        assert_eq!(choices::effective_rating(profile), None);
        assert!(
            !serde_json::to_string(&profile.tracking)
                .unwrap()
                .contains("secret-do-not-copy")
        );
    }
    assert_eq!(choices::recommendations(&p), More::Simkl);
    assert_eq!(choices::days(&p), 7);
    assert_eq!(choices::rating(&p), Some(Simkl));
    assert_eq!(choices::anime(&p), Anime::Kitsu);
    assert_eq!(choices::anime(&other), Anime::Imdb);
    assert_eq!(choices::days(&other), 60);
    assert_eq!(choices::rating(&other), None);
    assert_eq!(other.tracking.preferences["ratingSource"], "future");
    assert_eq!(other.tracking.preferences["simklAnimeIdPreference"], "XYZ");
    assert!(choices::set_recommendations(&mut p, More::Simkl).is_err());
    assert!(choices::set_rating(&mut p, Some(Trakt)).is_err());
}
#[test]
fn inclusive_continue_watching_cutoff_only_for_legacy_providers() {
    let mut s = Server::new(|_| panic!());
    let now = 800 * 86_400_000;
    for provider in Provider::ALL {
        let mut p = account(&s, provider);
        p.tracking.select_progress(Some(provider)).unwrap();
        for d in choices::DAYS.into_iter().chain([3, 500]) {
            choices::set_days(&mut p, d).unwrap();
            let cap = if d == 0 { 0 } else { d.clamp(7, 365) };
            assert_eq!(choices::days(&p), cap);
            let threshold = now - u64::from(cap) * 86_400_000;
            assert!(choices::visible(&p, threshold, now));
            assert_eq!(
                choices::visible(&p, threshold - 1, now),
                cap == 0 || !matches!(provider, Trakt | PublicMetaDb)
            );
        }
        p.tracking.disconnect(provider).unwrap();
        assert!(choices::visible(&p, 1, now));
    }
    assert_eq!(s.finish(), 0)
}
#[test]
fn anime_source_switch_rekeys_real_sync_episodes_and_lists_but_keeps_provider_ids() {
    for provider in [Simkl, AniList] {
        let mut s = Server::new(|c| match c.route() {
            "/users/settings" => ok(json!({"account":{"id":4}})),
            "/sync/all-items" => ok(
                json!({"anime":[{"status":"watching","show":{"title":"Forest",
                "ids":{"mal":"15","tvdb":3,"kitsu":16,"simkl":77,"imdb":"tt2222222"}},
                "seasons":[{"number":1,"episodes":[{"number":3,"watched_at":"2025-04-11T11:15:00Z"}]}]}]}),
            ),
            "/sync/playback" => ok(json!([])),
            "/" if c.json()["query"].as_str().unwrap().contains("Viewer") => {
                ok(json!({"data":{"Viewer":{"id":4}}}))
            }
            "/" => {
                assert!(c.json()["query"].as_str().unwrap().contains("idMal"));
                ok(
                    json!({"data":{"Page":{"pageInfo":{"hasNextPage":false},"mediaList":[{"status":"CURRENT",
                    "media":{"id":110,"idMal":15,"format":"TV","title":{"romaji":"Forest"}},
                    "updatedAt":1700000000,"progress":3}]}}}),
                )
            }
            _ => panic!(),
        });
        let mut p = account(&s, provider);
        let mut local = episode();
        local.external_ids = vec!["mal:15".into(), "kitsu:16".into()];
        p.titles.push(local);
        assert!(matches!(
            s.apply(Job::sync(&p, provider).unwrap(), &mut p),
            Outcome::Synced { .. }
        ));
        for (choice, id) in [
            (Anime::Mal, "mal:15"),
            (Anime::Kitsu, "kitsu:16"),
            (
                Anime::Tvdb,
                if provider == Simkl {
                    "tvdb:3"
                } else {
                    "tt2222222"
                },
            ),
            (Anime::Imdb, "tt2222222"),
        ] {
            choices::set_anime(&mut p, choice).unwrap();
            reload(&mut p);
            let snap = p.tracking.snapshot(provider).unwrap();
            let t = &snap.titles[0];
            assert_eq!(t.id, id);
            assert_eq!(snap.lists[0].titles, [t.key()]);
            assert!(snap.progress[&t.episode_key(&t.episodes[0])].completed);
            assert_eq!(t.episodes[0].id, format!("{id}:1:3"));
            let ids = writes::target(provider, t).unwrap();
            if provider == AniList {
                assert_eq!(ids["anilist"], 110)
            } else {
                assert_eq!(ids["simkl"], 77)
            }
            assert_eq!(local_key(&p, t).unwrap(), Some(episode().key()));
        }
        assert_eq!(s.finish(), if provider == Simkl { 3 } else { 2 })
    }
}
fn related_read(p: &Profile, t: &Title) -> Result<related::Reply> {
    related::Request::new(p, t)?
        .ok_or(MISSING)?
        .run(&net::client(2), &AtomicBool::new(true))
}
#[test]
fn recommendations_use_public_paths_without_identity_and_preserve_existing_metadata() {
    let mut s = Server::new(|c| {
        assert_eq!(c.method, "GET");
        assert!(!c.headers.contains_key("authorization") && !c.path.contains("unit-access"));
        match c.route() {
            "/search/tmdb/4" => ok(json!([{"type":"movie","movie":{"ids":{"tmdb":4,"trakt":99}}}])),
            "/movies/99/related" | "/movies/tt1234567/related" => {
                assert_eq!(c.headers["trakt-api-key"], "unit");
                assert!(c.path.contains("limit=20"));
                ok(
                    json!([{"title":"Existing","ids":{"imdb":"tt1234568"},
                    "images":{"poster":["media.trakt.tv.invalid/no.jpg","media.trakt.tv/movies/10/medium/cover.webp"],
                    "fanart":["media.trakt.tv/movies/10/medium/back.webp"]}},
                    {"title":"Existing","ids":{"imdb":"tt1234568"}},
                    {"title":"Other","ids":{"imdb":"tt1234569"},
                    "images":{"poster":["https://media.trakt.tv/a.webp?key=private","//images.trakt.tv/public.jpg"]}},
                    {"title":"Itself","ids":{"imdb":"tt1234567"}}]),
                )
            }
            "/search/id" => {
                assert!(c.path.contains("client_id=unit") && c.path.contains("imdb=tt2222222"));
                assert!(!c.headers.contains_key("trakt-api-key"));
                ok(json!([{"type":"show","ids":{"simkl":45}}]))
            }
            "/tv/45" => ok(
                json!({"users_recommendations":[{"title":"Title","en_title":"Translated","type":"anime","year":2020,
                "ids":{"simkl":17,"mal":4,"imdb":"tt1234560"}}],"similar":[{"title":"Repeat","year":2020,"type":"anime","ids":{"simkl":17}}]}),
            ),
            _ => panic!(),
        }
    });
    let mut p = account(&s, Trakt);
    p.tracking
        .accounts
        .extend(account(&s, Simkl).tracking.accounts);
    p.titles.push(Title {
        id: "tt1234568".into(),
        kind: "movie".into(),
        name: "Original".into(),
        art: "fixture:studio".into(),
        ..Default::default()
    });
    let keys = related_read(&p, &movie()).unwrap().apply(&mut p).unwrap();
    assert_eq!(keys, ["movie:tt1234568", "movie:tt1234569"]);
    assert_eq!(p.titles[0].name, "Original");
    assert_eq!(p.titles[0].poster, "https://media.trakt.tv/movies/10/medium/cover.webp");
    assert_eq!(p.titles[0].art, "fixture:studio");
    assert_eq!(p.titles[1].poster, "https://images.trakt.tv/public.jpg");
    let delayed = related_read(
        &p,
        &Title {
            id: "tmdb:4".into(),
            ..movie()
        },
    )
    .unwrap();
    choices::set_recommendations(&mut p, More::Simkl).unwrap();
    assert!(delayed.apply(&mut p).is_err());
    choices::set_anime(&mut p, Anime::Mal).unwrap();
    let keys = related_read(&p, &episode()).unwrap().apply(&mut p).unwrap();
    assert_eq!(keys, ["series:mal:4"]);
    assert_eq!(p.titles.last().unwrap().name, "Translated");
    choices::set_recommendations(&mut p, More::Tmdb).unwrap();
    assert!(related::Request::new(&p, &movie()).unwrap().is_none());
    assert_eq!(s.finish(), 5)
}

#[test]
fn recommendations_keep_order_and_resolve_confirmed_pairs_without_importing_progress() {
    let mut s = Server::new(|c| {
        assert_eq!(c.route(), "/shows/tt2222222/related");
        assert!(!c.headers.contains_key("authorization"));
        ok(json!([
            {"title":"First","ids":{"imdb":"tt3333333"}},
            {"title":"Linked","ids":{"imdb":"tt4444444","tmdb":91,"trakt":50}},
            {"title":"Wrong film","ids":{"imdb":"tt5555555","tmdb":92,"trakt":51}},
            {"title":"Last","ids":{"imdb":"tt6666666"}},
            {"title":"Repeat","ids":{"tmdb":91}},
            {"title":"Itself","ids":{"imdb":"tt2222222"}}
        ]))
    });
    let mut p = account(&s, Trakt);
    let paired = Title {
        kind: "series".into(),
        id: "tmdb:91".into(),
        name: "Local title".into(),
        external_ids: vec!["tt4444444".into()],
        poster: "fixture:studio".into(),
        episodes: vec![Episode {
            id: "tt4444444:1:1".into(),
            season: 1,
            number: 1,
            ..Default::default()
        }],
        ..Default::default()
    };
    let key = paired.episode_key(&paired.episodes[0]);
    p.record(&key, measured());
    p.saved.insert(paired.key());
    let conflicting = Title {
        kind: "series".into(),
        id: "tt5555555".into(),
        external_ids: vec!["tmdb:999".into()],
        ..Default::default()
    };
    p.titles = vec![
        Title {
            kind: "series".into(),
            id: "tt4444444".into(),
            ..Default::default()
        },
        paired.clone(),
        conflicting.clone(),
    ];
    let remote = Title {
        kind: "series".into(),
        id: "tt4444444".into(),
        external_ids: vec!["tmdb:91".into(), "trakt:50".into()],
        ..Default::default()
    };
    assert_eq!(preview_key(&p, &remote, Trakt).unwrap(), Some(paired.key()));
    assert!(preview_key(&p, &remote, Simkl).is_err());
    assert!(local_key(&p, &remote).is_err());
    p.hidden.insert(remote.id.clone());
    assert!(preview_key(&p, &remote, Trakt).is_err());
    p.hidden.clear();
    let before = p.clone();
    for _ in 0..2 {
        let keys = related_read(&p, &episode()).unwrap().apply(&mut p).unwrap();
        assert_eq!(
            keys,
            ["series:tt3333333", "series:tmdb:91", "series:tt6666666"]
        );
        assert_eq!(p.titles.len(), 5);
        assert!(p.titles.iter().any(|t| t == &conflicting));
        assert!(p.titles.iter().any(|t| t.key() == paired.key()
            && t.poster == paired.poster
            && t.name == paired.name));
        assert!(
            p.saved == before.saved && p.progress == before.progress && p.pending == before.pending
        );
        assert!(p.tracking == before.tracking && p.conflicts == before.conflicts);
        assert!(local_key(&p, &paired).is_err());
        p.titles.reverse();
    }
    assert_eq!(s.finish(), 2);
}

#[test]
fn recommendations_skip_contradictory_claims_even_when_every_row_conflicts() {
    let mut s = Server::new(|_| {
        ok(json!([
            {"title":"Other","ids":{"imdb":"tt4444444","tmdb":91,"trakt":50}}
        ]))
    });
    let mut p = account(&s, Trakt);
    p.titles = vec![
        Title {
            id: "tt4444444".into(),
            external_ids: vec!["tmdb:92".into()],
            ..movie()
        },
        Title {
            id: "tmdb:91".into(),
            ..movie()
        },
    ];
    let before = p.clone();
    assert!(
        related_read(&p, &movie())
            .unwrap()
            .apply(&mut p)
            .unwrap()
            .is_empty()
    );
    assert!(p == before);
    assert_eq!(s.finish(), 1);
}

#[test]
fn private_related_ids_malformed_canceled_and_stale_results_fail_closed() {
    let mut calls = 0;
    let mut s = Server::new(move |_| {
        calls += 1;
        match calls {
            1 => err(503),
            2 => ok(json!([{"ids":{}}])),
            3 => err(404),
            _ => ok(json!([{"title":"Found","ids":{"imdb":"tt3333333"}}])),
        }
    });
    let mut p = account(&s, Trakt);
    assert!(
        related::Request::new(
            &p,
            &Title {
                provider: "local".into(),
                ..movie()
            }
        )
        .unwrap()
        .is_none()
    );
    assert!(
        related::Request::new(&p, &movie())
            .unwrap()
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(false))
            .is_err()
    );
    assert!(related_read(&p, &movie()).is_err());
    assert!(related_read(&p, &movie()).is_err());
    assert!(
        related_read(&p, &movie())
            .unwrap()
            .apply(&mut p)
            .unwrap()
            .is_empty()
    );
    let delayed = related_read(&p, &movie()).unwrap();
    reload(&mut p);
    assert!(delayed.apply(&mut p).is_err());
    assert!(p.titles.is_empty());
    assert_eq!(s.finish(), 4)
}

fn rating_profile(s: &Server, provider: Provider) -> Profile {
    use sha2::{Digest, Sha256};
    let mut p = account(s, provider);
    if provider == PublicMetaDb {
        p.tracking
            .accounts
            .get_mut(&provider)
            .unwrap()
            .login
            .subject = format!("{:x}", Sha256::digest(b"unit-access"));
    }
    choices::set_rating(&mut p, Some(provider)).unwrap();
    p
}
fn rating_identity(c: &Call) -> Option<Answer> {
    assert!(c.headers["authorization"] == "Bearer unit-access");
    match c.route() {
        "/users/settings" => Some(ok(json!({"account":{"id":4}}))),
        "/account/settings" => Some(ok(json!({"id":4}))),
        "/user" => Some(ok(json!({"user_id":4}))),
        "/api/external/lists" => Some(ok(json!({"lists":[]}))),
        "/" if c.json()["query"].as_str().unwrap().contains("Viewer") => {
            Some(ok(json!({"data":{"Viewer":{"id":4}}})))
        }
        _ => None,
    }
}
fn read_rating(p: &mut Profile, t: &Title, ep: Option<&Episode>) -> Result<Option<f64>> {
    let read = if let Some(ep) = ep {
        personal::Read::episode(p, t, ep)?
    } else {
        personal::Read::new(p, t)?
    };
    read.ok_or(MISSING)?
        .run(&net::client(4), &AtomicBool::new(true))?
        .apply(p)
}
fn confirm_rating(s: &Server, p: &mut Profile, v: Provider) -> Outcome {
    let review = control::pending(p, v);
    assert_eq!(review.len(), 1);
    assert!(review[0].can_send && !review[0].playback);
    let pending = review[0].send(p, false).unwrap();
    s.apply(pending, p)
}
#[test]
fn manual_rating_for_each_sync_provider_sets_removes_and_reads_the_correct_title() {
    for v in [Simkl, MdbList, WeTrakr] {
        let mut value = Some(7);
        let mut s = Server::new(move |c| {
            if let Some(identity) = rating_identity(&c) {
                return identity;
            }
            if c.method == "GET" {
                let record = json!({"ids":{"imdb":"tt1234567"},"title":"Test"});
                let rows = if let Some(n) = value {
                    vec![match v {
                        Simkl => json!({"movie":record,"user_rating":n}),
                        MdbList => {
                            json!({"movie":record,"rating_precise":n.to_string(),"rating":2})
                        }
                        WeTrakr => {
                            json!({"ids":record["ids"],"interactions":{"user":{"rating":{"rating":n}}}})
                        }
                        _ => unreachable!(),
                    }]
                } else {
                    vec![]
                };
                return match v {
                    Simkl => {
                        assert_eq!(c.route(), "/sync/all-items");
                        ok(json!({"movies":rows}))
                    }
                    MdbList => {
                        assert_eq!(c.path, "/sync/ratings?limit=1000");
                        ok(json!({"movies":rows}))
                    }
                    WeTrakr => {
                        assert_eq!(c.path, "/sync/ratings/movies?compact=true&limit=1000");
                        ok(json!(rows))
                    }
                    _ => unreachable!(),
                };
            }
            let movie = &c.json()["movies"][0];
            assert_eq!(movie["ids"]["imdb"], "tt1234567");
            if c.route() == "/sync/ratings/remove" {
                assert!(movie.get("rating").is_none());
                value = None;
                return ok(json!({"removed":{"movies":1}}));
            }
            assert_eq!(c.route(), "/sync/ratings");
            assert_eq!(movie["rating"], 8);
            value = Some(8);
            ok(json!({"added":{"movies":1},"not_found":{"movies":[]}}))
        });
        let mut p = rating_profile(&s, v);
        let t = movie();
        assert_eq!(read_rating(&mut p, &t, None).unwrap(), Some(7.));
        assert!(personal::writable(&p, &t));
        assert!(personal::queue(&mut p, &t, Some(8)).unwrap());
        assert!(!personal::queue(&mut p, &t, Some(8)).unwrap());
        assert!(personal::queue(&mut p, &t, None).is_err());
        reload(&mut p);
        assert_eq!(personal::pending(&p, &t), Some(Some(8)));
        assert_eq!(control::automatic_ready(&p), None);
        assert!(control::pending(&p, v)[0].label.contains("8/10"));
        assert!(matches!(confirm_rating(&s, &mut p, v), Outcome::Sent));
        assert_eq!(read_rating(&mut p, &t, None).unwrap(), Some(8.));
        personal::queue(&mut p, &t, None).unwrap();
        assert_eq!(personal::pending(&p, &t), Some(None));
        assert!(matches!(confirm_rating(&s, &mut p, v), Outcome::Sent));
        assert_eq!(read_rating(&mut p, &t, None).unwrap(), None);
        assert_eq!(s.finish(), 10)
    }
}
#[test]
fn exact_episode_ratings_use_season_and_number_for_reads_and_nested_writes() {
    for v in [MdbList, WeTrakr] {
        let mut s = Server::new(move |c| {
            if let Some(identity) = rating_identity(&c) {
                return identity;
            }
            if c.method == "GET" {
                let ids = json!({"imdb":"tt2222222"});
                return if v == MdbList {
                    ok(
                        json!({"episodes":[{"show":{"ids":ids},"episode":{"season":1,"number":4},"rating":9},{"show":{"ids":ids},"episode":{"season":1,"number":3},"rating_precise":"7.5"}]}),
                    )
                } else {
                    assert_eq!(c.route(), "/sync/ratings/episodes");
                    ok(
                        json!([{"show_ids":ids,"season_number":1,"episode_number":3,"user_rating":7.5}]),
                    )
                };
            }
            assert_eq!(
                c.json(),
                json!({"shows":[{"ids":{"imdb":"tt2222222"},"seasons":[{"number":1,"episodes":[{"number":3,"rating":9}]}]}]})
            );
            ok(json!({"updated":{"episodes":1}}))
        });
        let mut p = rating_profile(&s, v);
        let t = episode();
        let ep = &t.episodes[0];
        assert_eq!(
            read_rating(&mut p, &t, Some(ep)).unwrap(),
            Some(if v == MdbList { 7.5 } else { 8. })
        );
        personal::queue_episode(&mut p, &t, ep, Some(9)).unwrap();
        assert_eq!(personal::pending_episode(&p, &t, ep), Some(Some(9)));
        assert_eq!(personal::pending(&p, &t), None);
        assert!(control::pending(&p, v)[0].label.contains("S1 E3"));
        assert!(matches!(confirm_rating(&s, &mut p, v), Outcome::Sent));
        assert_eq!(s.finish(), 4)
    }
}
#[test]
fn anilist_only_completes_a_new_entry_with_additional_permission() {
    let mut value = None;
    let mut s = Server::new(move |c| {
        if let Some(identity) = rating_identity(&c) {
            return identity;
        }
        let body = c.json();
        let query = body["query"].as_str().unwrap();
        if !query.contains("SaveMediaListEntry") {
            assert!(query.contains("idMal:$id"));
            assert_eq!(body["variables"]["id"], 91);
            return ok(
                json!({"data":{"Media":{"id":44,"idMal":91,"format":"TV","episodes":12,
                "mediaListEntry":value.map(|n:i32|json!({"score":n}))}}}),
            );
        }
        assert_eq!(body["variables"]["mediaId"], 44);
        if value.is_none() {
            assert!(query.contains("status:COMPLETED"));
            assert_eq!(body["variables"]["progress"], 12);
            assert_eq!(body["variables"]["scoreRaw"], 60);
        } else {
            assert!(!query.contains("status") && !query.contains("progress"));
            assert_eq!(body["variables"]["scoreRaw"], 0);
        }
        value = Some(body["variables"]["scoreRaw"].as_i64().unwrap() as i32);
        ok(
            json!({"data":{"SaveMediaListEntry":{"mediaId":44,"status":"COMPLETED","progress":12,"score":value}}}),
        )
    });
    let mut p = rating_profile(&s, AniList);
    let t = Title {
        id: "mal:91".into(),
        ..episode()
    };
    assert!(personal::queue(&mut p, &t, Some(6)).unwrap());
    assert!(
        matches!(confirm_rating(&s,&mut p,AniList),Outcome::Failed(ref e) if e.contains("confirm"))
    );
    assert!(!p.tracking.uncertain(AniList));
    p.tracking.resolve(AniList, false).unwrap();
    personal::queue_completed(&mut p, &t, 6).unwrap();
    assert!(control::pending(&p, AniList)[0].label.contains("completed"));
    assert!(matches!(confirm_rating(&s, &mut p, AniList), Outcome::Sent));
    assert_eq!(read_rating(&mut p, &t, None).unwrap(), Some(6.));
    personal::queue(&mut p, &t, None).unwrap();
    assert!(matches!(confirm_rating(&s, &mut p, AniList), Outcome::Sent));
    assert_eq!(s.finish(), 10)
}

#[test]
fn publicmeta_explicit_removal_before_replacement_and_exact_episode_resolution() {
    for is_episode in [false, true] {
        let mut value = Some(30);
        let mut s = Server::new(move |c| {
            if let Some(identity) = rating_identity(&c) {
                return identity;
            }
            let route = if is_episode {
                "/api/external/episode-ratings"
            } else {
                "/api/external/ratings"
            };
            let mut row = json!({"label":"Overall","media_type":if is_episode{"tv"}else{"movie"},"tmdb_id":9});
            if is_episode {
                row["season"] = json!(1);
                row["episode"] = json!(3)
            }
            if c.method == "GET" {
                assert!(c.path.contains("label=Overall") && c.path.contains("tmdb_id=9"));
                assert_eq!(c.path.contains("season=1&episode=3"), is_episode);
                assert_eq!(c.route(), route);
                row["id"] = json!("known-id");
                row["score"] = json!(value);
                return ok(json!({"items":if value.is_none(){vec![]}else{vec![row]}}));
            }
            if c.method == "DELETE" {
                assert_eq!(c.route(), format!("{route}/known-id"));
                assert!(value.is_some());
                value = None;
                return ok(json!({"success":true}));
            }
            assert_eq!(c.route(), route);
            assert!(value.is_none());
            row["score"] = json!(80);
            assert_eq!(c.json(), row);
            row["id"] = json!("replacement");
            value = Some(80);
            ok(row)
        });
        let mut p = rating_profile(&s, PublicMetaDb);
        let mut t = if is_episode { episode() } else { movie() };
        t.external_ids.push("tmdb:9".into());
        let ep = t.episodes.first();
        assert_eq!(read_rating(&mut p, &t, ep).unwrap(), Some(3.));
        let queue = |p: &mut Profile, n| {
            if let Some(e) = ep {
                personal::queue_episode(p, &t, e, n)
            } else {
                personal::queue(p, &t, n)
            }
        };
        queue(&mut p, Some(8)).unwrap();
        assert!(
            matches!(confirm_rating(&s,&mut p,PublicMetaDb),Outcome::Failed(ref e)if e.contains("Remove"))
        );
        assert!(!p.tracking.uncertain(PublicMetaDb));
        p.tracking.resolve(PublicMetaDb, false).unwrap();
        queue(&mut p, None).unwrap();
        assert!(matches!(
            confirm_rating(&s, &mut p, PublicMetaDb),
            Outcome::Sent
        ));
        queue(&mut p, Some(8)).unwrap();
        assert!(matches!(
            confirm_rating(&s, &mut p, PublicMetaDb),
            Outcome::Sent
        ));
        assert_eq!(read_rating(&mut p, &t, ep).unwrap(), Some(8.));
        assert_eq!(s.finish(), 12)
    }
}
#[test]
fn stale_ineligible_or_disconnected_rating_destination_never_becomes_writable() {
    let mut s = Server::new(|_| panic!());
    for provider in [Simkl, AniList] {
        let mut p = rating_profile(&s, provider);
        let t = episode();
        let ep = &t.episodes[0];
        assert!(!personal::writable_episode(&p, &t, ep));
        assert!(!personal::writable(
            &p,
            &Title {
                provider: "local".into(),
                ..movie()
            }
        ));
        assert!(personal::queue_episode(&mut p, &t, ep, Some(3)).is_err());
        assert!(personal::queue(&mut p, &t, Some(11)).is_err());
        assert!(personal::queue(&mut p, &t, Some(0)).is_err());
    }
    let mut p = rating_profile(&s, Simkl);
    p.tracking
        .accounts
        .extend(account(&s, WeTrakr).tracking.accounts);
    assert!(personal::queue_completed(&mut p, &movie(), 4).is_err());
    personal::queue(&mut p, &movie(), Some(8)).unwrap();
    let review = control::pending(&p, Simkl).remove(0);
    assert!(p.tracking.disconnect(Simkl).is_err());
    choices::set_rating(&mut p, Some(WeTrakr)).unwrap();
    assert!(review.send(&mut p, false).is_err());
    assert!(control::pending(&p, Simkl)[0].reason.contains("again"));
    p.tracking.resolve(Simkl, false).unwrap();
    p.tracking.disconnect(WeTrakr).unwrap();
    assert_eq!(choices::rating(&p), Some(WeTrakr));
    assert!(!personal::writable(&p, &movie()));
    let mut different = account(&s, WeTrakr);
    different
        .tracking
        .accounts
        .get_mut(&WeTrakr)
        .unwrap()
        .login
        .subject = "another".into();
    p.tracking.accounts.extend(different.tracking.accounts);
    assert!(personal::Read::new(&p, &movie()).unwrap().is_none());
    choices::set_rating(&mut p, Some(WeTrakr)).unwrap();
    assert!(personal::writable(&p, &movie()));
    assert_eq!(s.finish(), 0)
}
#[test]
fn ambiguous_ratings_and_interrupted_acknowledgements_never_auto_retry() {
    let mut s = Server::new(|c| {
        if let Some(identity) = rating_identity(&c) {
            return identity;
        }
        if c.method == "GET" {
            let item = json!({"movie":{"ids":{"imdb":"tt1234567"}},"rating":4});
            return ok(json!({"movies":[item,item]}));
        }
        ok(json!({"not_found":{"movies":[{"private":"ignore"}]},"added":{"movies":1}}))
    });
    let mut p = rating_profile(&s, MdbList);
    assert!(read_rating(&mut p, &movie(), None).is_err());
    p.tracking.select_progress(Some(MdbList)).unwrap();
    control::set_reporting(&mut p, MdbList, true).unwrap();
    control::set_automatic(&mut p, MdbList, true).unwrap();
    personal::queue(&mut p, &movie(), Some(8)).unwrap();
    assert_eq!(control::automatic_ready(&p), None);
    assert!(matches!(
        confirm_rating(&s, &mut p, MdbList),
        Outcome::Failed(_)
    ));
    reload(&mut p);
    assert!(control::pending(&p, MdbList)[0].uncertain);
    assert!(Job::send(&mut p, MdbList).is_err());
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(s.finish(), 4)
}

#[test]
fn each_opted_in_progress_provider_uses_its_native_event_contract() {
    for v in Provider::ALL {
        let mut s = Server::new(move |c| {
            if v == Trakt {
                return scrobble(c);
            }
            if let Some(identity) = rating_identity(&c) {
                return identity;
            }
            match v {
                Simkl | MdbList | WeTrakr => {
                    assert_eq!(c.route(), "/scrobble/start");
                    scrobble(c)
                }
                PublicMetaDb => {
                    assert_eq!(c.route(), "/api/external/resume");
                    assert_eq!(c.json()["position_ms"], 1000);
                    assert_eq!(c.json()["tmdb_id"], 33);
                    ok(json!({"success":true}))
                }
                AniList => {
                    let doc = c.json();
                    if doc["query"]
                        .as_str()
                        .unwrap()
                        .contains("SaveMediaListEntry")
                    {
                        assert_eq!(doc["variables"]["status"], "COMPLETED");
                        assert_eq!(doc["variables"]["mediaId"], 7);
                        ok(json!({"data":{"SaveMediaListEntry":doc["variables"]}}))
                    } else {
                        ok(json!({"data":{"Media":{"id":7,"episodes":1,"mediaListEntry":null}}}))
                    }
                }
                _ => panic!(),
            }
        });
        let mut p = rating_profile_or_trakt(&s, v);
        p.tracking.select_progress(Some(v)).unwrap();
        control::set_reporting(&mut p, v, true).unwrap();
        control::set_automatic(&mut p, v, true).unwrap();
        let session = control::playback(&p).unwrap();
        let t = Title {
            external_ids: vec!["tmdb:33".into(), "anilist:7".into()],
            ..movie()
        };
        let start = session
            .queue(&mut p, &t, None, Phase::Start, &measured())
            .unwrap();
        if v == AniList {
            assert!(!start);
            assert_eq!(control::automatic_ready(&p), None);
            assert!(
                session
                    .queue(
                        &mut p,
                        &t,
                        None,
                        Phase::Stop,
                        &Progress {
                            position_ms: 8000,
                            ..measured()
                        }
                    )
                    .unwrap()
            );
        } else {
            assert!(start)
        }
        let job = control::reserve_automatic(&mut p, v).unwrap();
        assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
        assert_eq!(s.finish(), if v == AniList { 3 } else { 2 })
    }
}
fn rating_profile_or_trakt(s: &Server, v: Provider) -> Profile {
    if v == PublicMetaDb {
        let mut p = rating_profile(s, v);
        choices::set_rating(&mut p, None).unwrap();
        p
    } else {
        account(s, v)
    }
}
#[test]
fn rating_pages_selection_switch_and_malformed_episodes_keep_prior_review_stale() {
    let mut s = Server::new(|c| {
        if let Some(identity) = rating_identity(&c) {
            return identity;
        }
        if c.path.contains("after=next") {
            return ok(json!([{"ids":{"imdb":"tt1234567"},"rating":9}]));
        }
        (
            200,
            json!([{"ids":{"imdb":"tt5555555"},"rating":1}]),
            "X-Pagination-Next: next\r\n",
        )
    });
    let mut p = rating_profile(&s, WeTrakr);
    let req = personal::Read::new(&p, &movie()).unwrap().unwrap();
    assert!(choices::set_rating(&mut p, None).is_err());
    let reply = req.run(&net::client(2), &AtomicBool::new(true)).unwrap();
    assert_eq!(reply.apply(&mut p).unwrap(), Some(9.));
    let t = episode();
    let mut invalid = t.episodes[0].clone();
    invalid.unavailable = true;
    assert!(!personal::writable_episode(&p, &t, &invalid));
    personal::queue(&mut p, &movie(), Some(6)).unwrap();
    let pending = control::pending(&p, WeTrakr).remove(0);
    choices::set_rating(&mut p, None).unwrap();
    choices::set_rating(&mut p, Some(WeTrakr)).unwrap();
    assert!(pending.send(&mut p, false).is_err());
    assert_eq!(s.finish(), 3);
}

#[test]
fn actual_store_refuses_uncommitted_dispatch_and_reopens_failed_acknowledgement_for_review() {
    use std::fs;
    let mut s = Server::new(scrobble);
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("viewer");
    let file = root.join("kinno.state");
    let mut store = Store::open(&root).unwrap();
    let profile = account(&s, Trakt);
    store
        .edit(move |d| {
            let p = d.active_mut();
            p.tracking = profile.tracking;
            p.tracking.select_progress(Some(Trakt))?;
            control::set_reporting(p, Trakt, true)?;
            control::set_automatic(p, Trakt, true)?;
            stage(p, Phase::Start);
            Ok(())
        })
        .unwrap();
    let saved = fs::read(&file).unwrap();
    assert!(saved.starts_with(crate::storage::PREFIX) && !saved.windows(11).any(|b| b == b"unit-access"));
    let locked = || {
        crate::test_store::deny_save(&file)
    };
    let lock = locked();
    assert!(
        store
            .edit(|d| control::reserve_automatic(d.active_mut(), Trakt))
            .is_err()
    );
    assert_eq!(control::automatic_ready(store.data().active()), Some(Trakt));
    assert_eq!(fs::read(&file).unwrap(), saved);
    drop(lock);
    let job = store
        .edit(|d| control::reserve_automatic(d.active_mut(), Trakt))
        .unwrap();
    let receipt = s.run(job).unwrap();
    let lock = locked();
    assert!(store.edit(|d| receipt.apply(d.active_mut())).is_err());
    assert!(store.data().active().tracking.uncertain(Trakt));
    drop(lock);
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    let p = reopened.data().active();
    assert!(control::automatic(p, Trakt));
    assert_eq!(control::automatic_ready(p), None);
    let pending = control::pending(p, Trakt).remove(0);
    assert!(pending.uncertain);
    assert!(
        reopened
            .edit(|d| control::reserve_automatic(d.active_mut(), Trakt))
            .is_err()
    );
    reopened.edit(|d| pending.discard(d.active_mut())).unwrap();
    assert_eq!(s.finish(), 2)
}
fn incoming_server() -> Server {
    use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
    let watched = (OffsetDateTime::now_utc() - Duration::minutes(1))
        .format(&Rfc3339)
        .unwrap();
    Server::new(move |c| {
        assert_eq!(c.method, "GET");
        match c.route() {
            "/users/settings" => identity(),
            "/sync/history/episodes" => ok(json!([{
                "type":"episode","action":"watch","watched_at":watched,
                "show":{"title":"Series","ids":{"imdb":"tt2222222","tmdb":47,"trakt":900}},
                "episode":{"season":1,"number":4,"title":"Fourth","runtime":45}
            }])),
            "/sync/last_activities" => err(404),
            "/sync/history/movies" | "/sync/playback/movies" | "/sync/playback/episodes" => {
                ok(json!([]))
            }
            _ => panic!(),
        }
    })
}

fn incoming_refresh(p: &mut Profile) -> Result<usize> {
    history::Job::new(p)?
        .run(&net::client(3), &AtomicBool::new(true))?
        .apply(p)
}

#[test]
fn incoming_trakt_completion_extends_stale_numbered_series_on_disk() {
    let mut s = incoming_server();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("viewer");
    let mut store = Store::open(&root).unwrap();
    let mut p = account(&s, Trakt);
    p.tracking.select_progress(Some(Trakt)).unwrap();
    let mut t = episode();
    t.metadata = true;
    t.episodes.push(Episode {
        id: "tt2222222:1:5".into(),
        season: 1,
        number: 5,
        ..Default::default()
    });
    p.titles.push(t.clone());
    store
        .edit(|d| {
            *d.active_mut() = p;
            d.profiles.push(Profile::new(2, "Other"));
            Ok(())
        })
        .unwrap();
    assert_eq!(store.edit(|d| incoming_refresh(d.active_mut())).unwrap(), 1);
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    let d = reopened.data();
    let p = d.active();
    let key = "series:tt2222222|tt2222222:1:4";
    assert!(p.progress[key].completed && p.replica.external.contains(key));
    assert!(choices::visible(p, p.progress[key].updated_ms, now()));
    assert!(p.pending.is_empty() && d.profiles[1].progress.is_empty());
    let saved = &p.titles[0];
    assert!(saved.episodes[..2] == t.episodes);
    assert_eq!(saved.episodes[saved.watching_index(p)].number, 5);
    assert_eq!(
        reopened.edit(|d| incoming_refresh(d.active_mut())).unwrap(),
        0
    );
    assert_eq!(reopened.data().active().titles[0].episodes.len(), 3);
    assert_eq!(s.finish(), 12);
}

#[test]
fn incoming_trakt_completion_reaches_explicitly_linked_series() {
    let mut s = incoming_server();
    let mut p = account(&s, Trakt);
    p.tracking.select_progress(Some(Trakt)).unwrap();
    let mut t = episode();
    t.episodes = (3..=5)
        .map(|number| Episode {
            id: format!("tt2222222:1:{number}"),
            season: 1,
            number,
            ..Default::default()
        })
        .collect();
    p.titles.push(Title {
        id: "tmdb:47".into(),
        external_ids: vec![t.id.clone()],
        ..t.clone()
    });
    p.titles.push(t);
    let linked_key = p.titles[0].episode_key(&p.titles[0].episodes[1]);
    p.record(&linked_key, measured());
    assert_eq!(incoming_refresh(&mut p).unwrap(), 0);
    assert!(p.pending.contains(&linked_key) && p.progress[&linked_key] == measured());
    p.pending.clear();
    p.progress.get_mut(&linked_key).unwrap().updated_ms = now();
    assert_eq!(incoming_refresh(&mut p).unwrap(), 0);
    assert_eq!(p.progress.len(), 1);
    p.progress.clear();
    assert_eq!(incoming_refresh(&mut p).unwrap(), 1);
    assert_eq!(p.progress.len(), 1);
    for t in &p.titles {
        assert!(t.episode_progress(&p, &t.episodes[1]).unwrap().completed);
        assert_eq!(t.episodes[t.watching_index(&p)].number, 5);
    }
    p.titles.reverse();
    assert_eq!(incoming_refresh(&mut p).unwrap(), 0);
    p.progress.clear();
    p.titles[1].episodes[1].id = "another-video".into();
    assert!(incoming_refresh(&mut p).is_err());
    p.titles[1].episodes[1].id = "tt2222222:1:4".into();
    p.titles.push(p.titles[0].clone());
    assert!(incoming_refresh(&mut p).is_err());
    p.titles.pop();
    p.titles[0].external_ids.push("tmdb:999".into());
    assert!(incoming_refresh(&mut p).is_err());
    assert!(p.progress.is_empty());
    assert_eq!(s.finish(), 42);
}

#[test]
fn incoming_trakt_skips_an_ambiguous_movie_without_blocking_an_episode() {
    let mut p = Profile::new(1, "Viewer");
    let mut movie = movie();
    movie.episodes.push(Episode {
        id: movie.id.clone(),
        ..Default::default()
    });
    movie.external_ids.push("tmdb:8".into());
    let mut other = movie.clone();
    other.id = "tmdb:8".into();
    other.external_ids = vec![movie.id.clone()];
    p.titles = vec![movie.clone(), other];
    let series = episode();
    let key = series.episode_key(&series.episodes[0]);
    let value = Progress {
        completed: true,
        updated_ms: 42,
        ..Default::default()
    };
    let feed = Snapshot {
        progress: BTreeMap::from([
            (key.clone(), value.clone()),
            (movie.episode_key(&movie.episodes[0]), value),
        ]),
        titles: vec![movie, series],
        ..Default::default()
    };
    assert!(project_feed(&mut p, &feed, true, true, false).is_err());
    assert!(project_feed(&mut p, &feed, false, true, false).is_err());
    assert!(p.progress.is_empty());
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (1, 1)
    );
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 1)
    );
    assert!(p.progress[&key].completed);
    assert_eq!(p.progress.len(), 1);
    assert_eq!(p.titles.len(), 3);
}

#[test]
fn incoming_trakt_completion_preserves_nonstandard_video_ids() {
    let mut s = incoming_server();
    let mut p = account(&s, Trakt);
    p.tracking.select_progress(Some(Trakt)).unwrap();
    let mut t = episode();
    t.episodes[0].id = "custom-video".into();
    t.metadata = true;
    p.titles.push(t.clone());
    assert_eq!(incoming_refresh(&mut p).unwrap(), 0);
    assert!(p.progress.is_empty() && p.titles == [t]);
    assert_eq!(s.finish(), 6);
}

#[test]
fn forced_history_projection_uses_the_selected_anime_source_without_changing_local_aliases() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => ok(json!({"account":{"id":4}})),
        "/sync/all-items" => ok(json!({"anime":[{"status":"watching",
            "show":{"title":"Garden","ids":{"imdb":"tt2222222","kitsu":21,"mal":23,"simkl":5}},
            "seasons":[{"number":1,"episodes":[{"number":3,"watched_at":"2025-04-11T11:15:00Z"}]}]}]})),
        "/sync/playback" => ok(json!([])),
        _ => panic!(),
    });
    let mut p = account(&s, Simkl);
    p.tracking.select_progress(Some(Simkl)).unwrap();
    for source in [Anime::Kitsu, Anime::Mal] {
        choices::set_anime(&mut p, source).unwrap();
        let n = history::Job::new(&p)
            .unwrap()
            .run(&net::client(3), &AtomicBool::new(true))
            .unwrap()
            .apply(&mut p)
            .unwrap();
        assert_eq!(n, usize::from(source == Anime::Kitsu));
        assert_eq!(p.titles.len(), 1);
        assert_eq!(p.titles[0].id, "kitsu:21");
        assert!(p.titles[0].external_ids.contains(&"mal:23".to_owned()));
        assert_eq!(p.titles[0].episodes[0].id, "kitsu:21:1:3");
    }
    assert_eq!(s.finish(), 6)
}

fn multi_viewer(s: &Server) -> Profile {
    let mut p = opted(s);
    for v in [Simkl, MdbList, WeTrakr] {
        let mut a = account(s, v).tracking.accounts.remove(&v).unwrap();
        a.login.access = format!("synthetic-{}", v.label());
        p.tracking.accounts.insert(v, a);
    }
    p
}
fn multi_event(p: &mut Profile, phase: Phase) {
    let mut t = episode();
    t.id = "tt0007000".into();
    t.episodes[0].id = "tt0007000:1:2".into();
    t.episodes[0].number = 2;
    for playback in control::playbacks(p) {
        assert!(
            playback
                .queue(p, &t, t.episodes.first(), phase, &measured())
                .unwrap()
        )
    }
}
fn multi_response(c: Call) -> Answer {
    let trakt = c.headers.contains_key("trakt-api-key");
    let simkl = c.path.contains("client_id=unit");
    let mdb = !trakt && !simkl;
    let bearer = if trakt {
        "Bearer unit-access"
    } else if simkl {
        "Bearer synthetic-Simkl"
    } else {
        "Bearer synthetic-MDBList"
    };
    assert!(c.headers["authorization"] == bearer);
    if c.route() == "/users/settings" {
        return if simkl {
            ok(json!({"account":{"id":4}}))
        } else {
            identity()
        };
    }
    if c.route() == "/user" {
        assert!(mdb);
        return ok(json!({"user_id":4}));
    }
    let doc = c.json();
    assert_eq!(doc["show"]["ids"]["imdb"], "tt0007000");
    if mdb {
        assert_eq!(doc["show"]["season"], 1);
        assert_eq!(doc["show"]["episode"], 2);
        assert!(doc["episode"].is_null());
    } else {
        assert_eq!(doc["episode"]["season"], 1);
        assert_eq!(doc["episode"]["number"], 2)
    }
    assert!(matches!(
        c.route(),
        "/scrobble/start" | "/scrobble/pause" | "/scrobble/stop"
    ));
    ok(json!({"action":c.route().rsplit('/').next(),"progress":doc["progress"],"show":doc["show"]}))
}
#[test]
fn secondary_reporting_is_independent_of_library_and_requires_two_fresh_grants() {
    let mut s = Server::new(multi_response);
    let mut p = multi_viewer(&s);
    p.tracking.select_library(Some(MdbList)).unwrap();
    assert!(control::set_additional(&mut p, Trakt, true).is_err());
    assert!(control::set_automatic(&mut p, Simkl, true).is_err());
    control::set_additional(&mut p, Simkl, true).unwrap();
    control::set_additional(&mut p, MdbList, true).unwrap();
    assert!(!control::reporting(&p, Simkl));
    assert!(control::additional(&p, Simkl));
    assert_eq!(control::playback(&p).unwrap().provider(), Trakt);
    assert_eq!(
        control::playbacks(&p)
            .iter()
            .map(|r| (r.provider, r.restart_on_seek()))
            .collect::<Vec<_>>(),
        [(Trakt, true), (Simkl, false), (MdbList, true)]
    );
    assert!(!control::automatic(&p, Simkl));
    assert!(!control::automatic(&p, MdbList));
    multi_event(&mut p, Phase::Start);
    assert_eq!(p.tracking.pending(WeTrakr), 0);
    control::set_automatic(&mut p, Simkl, true).unwrap();
    control::set_automatic(&mut p, MdbList, true).unwrap();
    assert!(control::reserve_automatic(&mut p, Simkl).is_err());
    assert!(control::reserve_automatic(&mut p, MdbList).is_err());
    for v in [Simkl, MdbList] {
        let job = control::pending(&p, v)[0].send(&mut p, false).unwrap();
        assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    }
    let primary = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert!(matches!(s.apply(primary, &mut p), Outcome::Sent));
    assert_eq!(p.tracking.effective_progress(), Some(Trakt));
    assert_eq!(p.tracking.effective_library(), Some(MdbList));
    reload(&mut p);
    assert_eq!(control::playbacks(&p).len(), 3);
    multi_event(&mut p, Phase::Pause);
    let mdb = control::reserve_automatic(&mut p, MdbList).unwrap();
    let simkl = control::reserve_automatic(&mut p, Simkl).unwrap();
    assert_eq!(control::automatic_ready(&p), Some(Trakt));
    let trakt = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert_eq!(control::automatic_ready(&p), None);
    for job in [simkl, trakt, mdb] {
        assert!(matches!(s.apply(job, &mut p), Outcome::Sent))
    }
    assert_eq!(s.finish(), 12);
}
#[test]
fn one_account_on_hold_busy_or_uncertain_never_blocks_another_and_is_not_retried() {
    let mut s = Server::new(|c| {
        let fail = c.headers.contains_key("trakt-api-key") && c.route() == "/scrobble/start";
        let response = multi_response(c);
        if fail { err(503) } else { response }
    });
    let mut p = multi_viewer(&s);
    control::set_additional(&mut p, Simkl, true).unwrap();
    control::set_automatic(&mut p, Simkl, true).unwrap();
    multi_event(&mut p, Phase::Start);
    assert_eq!(control::automatic_ready(&p), Some(Trakt));
    let first = control::reserve_automatic(&mut p, Trakt).unwrap();
    assert_eq!(control::automatic_ready(&p), Some(Simkl));
    assert!(matches!(s.apply(first, &mut p), Outcome::Failed(_)));
    assert!(p.tracking.uncertain(Trakt));
    assert_eq!(control::automatic_ready(&p), Some(Simkl));
    let second = control::reserve_automatic(&mut p, Simkl).unwrap();
    assert!(matches!(s.apply(second, &mut p), Outcome::Sent));
    multi_event(&mut p, Phase::Stop);
    assert_eq!(control::automatic_ready(&p), Some(Simkl));
    let job = control::reserve_automatic(&mut p, Simkl).unwrap();
    assert!(matches!(s.apply(job, &mut p), Outcome::Sent));
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(p.tracking.pending(Trakt), 2);
    assert_eq!(p.tracking.pending(Simkl), 0);
    assert_eq!(s.finish(), 6);
}
#[test]
fn a_role_change_revokes_both_affected_grants_and_preserves_unrelated_secondary() {
    let mut s = Server::new(|_| panic!());
    let mut p = multi_viewer(&s);
    for v in [Simkl, MdbList] {
        control::set_additional(&mut p, v, true).unwrap();
        control::set_automatic(&mut p, v, true).unwrap();
    }
    let sessions = control::playbacks(&p);
    multi_event(&mut p, Phase::Start);
    p.tracking.select_progress(Some(Simkl)).unwrap();
    assert!(control::playback(&p).is_none());
    for session in sessions.iter().take(2) {
        let v = session.provider;
        assert!(
            !control::reporting(&p, v) && !control::additional(&p, v) && !control::automatic(&p, v)
        );
        assert!(
            session
                .queue(&mut p, &movie(), None, Phase::Stop, &measured())
                .is_err()
        );
        assert!(!control::pending(&p, v)[0].can_send);
    }
    assert_eq!(control::automatic_ready(&p), Some(MdbList));
    control::set_reporting(&mut p, Simkl, true).unwrap();
    control::set_additional(&mut p, Trakt, true).unwrap();
    for v in [Simkl, Trakt] {
        assert!(!control::automatic(&p, v));
        assert!(!control::pending(&p, v)[0].can_send)
    }
    p.tracking.select_progress(None).unwrap();
    assert!(control::playback(&p).is_none());
    assert_eq!(
        control::playbacks(&p)
            .iter()
            .map(control::Playback::provider)
            .collect::<Vec<_>>(),
        [Trakt, MdbList]
    );
    let saved = control::playbacks(&p);
    control::suspend_automatic(&p);
    for session in saved {
        assert!(
            session
                .queue(&mut p, &movie(), None, Phase::Pause, &measured())
                .is_err()
        );
    }
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(s.finish(), 0);
}
#[test]
fn secondary_revocation_cancels_only_its_job_and_different_account_needs_new_permission() {
    let mut s = Server::new(multi_response);
    let mut p = multi_viewer(&s);
    control::set_additional(&mut p, Simkl, true).unwrap();
    control::set_automatic(&mut p, Simkl, true).unwrap();
    multi_event(&mut p, Phase::Start);
    let secondary = control::reserve_automatic(&mut p, Simkl).unwrap();
    let primary = control::reserve_automatic(&mut p, Trakt).unwrap();
    control::set_additional(&mut p, Simkl, false).unwrap();
    assert!(s.run(secondary).is_err());
    assert!(matches!(s.apply(primary, &mut p), Outcome::Sent));
    assert!(p.tracking.uncertain(Simkl));
    p.tracking.resolve(Simkl, false).unwrap();
    p.tracking.disconnect(Simkl).unwrap();
    let mut other = account(&s, Simkl);
    other
        .tracking
        .accounts
        .get_mut(&Simkl)
        .unwrap()
        .login
        .subject = "other".into();
    p.tracking.accounts.extend(other.tracking.accounts);
    assert!(!control::additional(&p, Simkl) && !control::automatic(&p, Simkl));
    assert!(p.tracking.effective_progress() == Some(Trakt));
    control::set_additional(&mut p, Simkl, true).unwrap();
    assert!(!control::automatic(&p, Simkl));
    assert!(
        p.tracking
            .enqueue(Simkl, &movie(), None, Action::Watched(true))
            .is_err()
    );
    multi_event(&mut p, Phase::Pause);
    assert_eq!(p.tracking.pending(Simkl), 1);
    assert_eq!(control::automatic_ready(&p), Some(Trakt));
    p.slot = 2;
    assert!(control::playbacks(&p).is_empty());
    assert_eq!(control::automatic_ready(&p), None);
    assert_eq!(s.finish(), 2);
}

#[test]
fn contradictory_acknowledgements_hold_only_the_affected_playback_queue() {
    for (v, response) in [
        (
            Trakt,
            json!({"action":"start","progress":10,"movie":{"ids":{"imdb":"tt0007000"}}}),
        ),
        (
            Simkl,
            json!({"action":"start","progress":10,"anime":{"ids":{"imdb":"tt9999999"}}}),
        ),
        (
            MdbList,
            json!({"action":"start","progress":10,"show":{"ids":{"imdb":"tt0007000"},"season":1,"episode":1}}),
        ),
        (
            Trakt,
            json!({"action":"start","progress":10,"show":{"ids":{"unknown":1}}}),
        ),
    ] {
        let mut s = Server::new(move |c| {
            let wrong = c.route().starts_with("/scrobble/");
            let ok_response = multi_response(c);
            if wrong {
                ok(response.clone())
            } else {
                ok_response
            }
        });
        let mut p = multi_viewer(&s);
        if v != Trakt {
            control::set_additional(&mut p, v, true).unwrap();
            control::set_automatic(&mut p, v, true).unwrap();
        }
        multi_event(&mut p, Phase::Start);
        let job = control::reserve_automatic(&mut p, v).unwrap();
        assert!(matches!(s.apply(job, &mut p), Outcome::Failed(_)));
        assert!(p.tracking.uncertain(v));
        assert_eq!(control::automatic_ready(&p), (v != Trakt).then_some(Trakt));
        assert_eq!(s.finish(), 2);
    }
}

#[test]
fn trakt_history_pair_uses_both_ids_and_never_guesses_by_name() {
    let mut p = Profile::new(1, "Viewer");
    let mut m = movie();
    m.episodes.push(Episode {
        id: m.id.clone(),
        ..Default::default()
    });
    let mut series = episode();
    let secondary = |kind: &str, id: &str| Title {
        id: id.into(),
        kind: kind.into(),
        name: "Other language".into(),
        ..Default::default()
    };
    let mut local = series.clone();
    local.episodes = vec![Episode {
        id: local.id.clone(),
        ..Default::default()
    }];
    let mut stub = secondary("movie", "tmdb:8");
    stub.external_ids.push(m.id.clone());
    p.titles = vec![stub, m.clone(), local, secondary("series", "tmdb:47")];
    m.external_ids = vec!["tmdb:8".into(), "trakt:61".into()];
    series.external_ids = vec!["tmdb:47".into(), "tvdb:72".into(), "trakt:73".into()];
    let mk = m.episode_key(&m.episodes[0]);
    let sk = series.episode_key(&series.episodes[0]);
    let value = Progress {
        completed: true,
        updated_ms: 42,
        ..Default::default()
    };
    let feed = Snapshot {
        progress: BTreeMap::from([(mk.clone(), value.clone()), (sk.clone(), value)]),
        titles: vec![m, series],
        ..Default::default()
    };
    assert!(project_feed(&mut p, &feed, true, true, false).is_err());
    assert!(project_feed(&mut p, &feed, false, true, false).is_err());
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (2, 0)
    );
    assert!(p.progress[&mk].completed && p.progress[&sk].completed);
    assert_eq!(p.titles[2].episodes.len(), 2);
    assert_eq!(p.titles[2].episodes[0].number, 0);
    p.titles.reverse();
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 0)
    );
    assert_eq!(
        (p.progress.len(), p.titles.len(), p.pending.len()),
        (2, 4, 0)
    );
    p.titles[0].external_ids.push("tt9999999".into());
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 1)
    );
    p.titles.push(p.titles[3].clone());
    assert!(project_feed(&mut p, &feed, false, true, true).is_err());
}

#[test]
fn trakt_history_pair_preserves_the_existing_video_owner() {
    let mut p = Profile::new(1, "Viewer");
    let mut show = episode();
    let mut alt = show.clone();
    alt.id = "tmdb:47".into();
    alt.episodes[0].id = "tmdb:47:1:3".into();
    let key = alt.episode_key(&alt.episodes[0]);
    p.titles = vec![show.clone(), alt];
    show.external_ids = vec!["tmdb:47".into(), "trakt:73".into()];
    let fresh = Progress {
        updated_ms: 42,
        completed: true,
        ..Default::default()
    };
    let feed = Snapshot {
        progress: BTreeMap::from([(show.episode_key(&show.episodes[0]), fresh.clone())]),
        titles: vec![show],
        ..Default::default()
    };
    p.record(&key, measured());
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 0)
    );
    assert!(p.pending.contains(&key) && p.progress[&key] == measured());
    let videos = std::mem::take(&mut p.titles[1].episodes);
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 0)
    );
    assert_eq!(p.progress.len(), 1);
    p.pending.clear();
    p.conflicts
        .insert("series:tmdb:47|tt2222222:1:3".into(), measured());
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 0)
    );
    assert!(p.progress[&key] == measured());
    p.conflicts.clear();
    p.titles[1].episodes = videos;
    p.progress.get_mut(&key).unwrap().updated_ms = 50;
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (0, 0)
    );
    assert_eq!(p.progress[&key].updated_ms, 50);
    p.progress.get_mut(&key).unwrap().updated_ms = 12;
    assert_eq!(
        project_feed(&mut p, &feed, false, true, true).unwrap(),
        (1, 0)
    );
    assert_eq!(p.progress.len(), 1);
    assert!(p.progress[&key] == fresh && p.replica.external.contains(&key));
    p.titles[1].episodes[0].id = "private-video".into();
    assert!(project_feed(&mut p, &feed, false, true, true).is_err());
}
