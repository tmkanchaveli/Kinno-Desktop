//! Trakt snapshot and episode identity contracts over isolated loopback.
use super::*;
use std::sync::atomic::AtomicUsize;

fn reader(p: &Profile) -> Result<history::Reply> {
    let job = history::Job::new(p)?;
    let phase = job.progress().unwrap();
    assert!(phase.label().contains("account"));
    let reply = job.run(&net::client(3), &AtomicBool::new(true))?;
    assert!(!phase.label().contains("account"));
    Ok(reply)
}
fn refresh(p: &mut Profile) -> Result<usize> {
    reader(p)?.apply(p)
}
fn connected(s: &Server) -> Profile {
    let mut p = account(s, Trakt);
    p.tracking.select_progress(Some(Trakt)).unwrap();
    p
}

#[test]
fn same_trakt_completion_with_different_runtimes_is_not_a_new_position() {
    let show = episode();
    let key = show.episode_key(&show.episodes[0]);
    let end = |minutes| Progress {
        duration_ms: minutes * 60_000u64,
        position_ms: minutes * 60_000u64,
        updated_ms: 1_700_000_000_000,
        completed: true,
        ..Default::default()
    };
    let mut feed = Snapshot {
        trakt: Some(Default::default()),
        titles: vec![show.clone()],
        ..Default::default()
    };
    feed.progress.insert(key.clone(), end(45));
    let mut p = Profile::new(1, "Local");
    p.titles.push(show);
    p.progress.insert(key.clone(), end(48));
    p.replica.external.insert(key.clone());
    let merge = |p: &mut Profile, feed: &Snapshot| {
        assert_eq!(project_feed(p, feed, false, true, true).unwrap(), (0, 0));
        assert!(p.progress[&key] == end(48));
    };
    merge(&mut p, &feed);
    assert!(p.conflicts.is_empty());
    // Repair the old comparison on a repeat read, preserving unrelated edits.
    p.conflicts.insert(key.clone(), end(45));
    p.conflicts.insert("unrelated".into(), end(40));
    merge(&mut p, &feed);
    assert_eq!(p.conflicts.len(), 1);
    assert!(p.conflicts.contains_key("unrelated"));
    p.conflicts.insert(key.clone(), end(41));
    merge(&mut p, &feed);
    assert!(p.conflicts[&key] == end(41));
    p.conflicts.insert(key.clone(), end(45));
    p.pending.insert(key.clone());
    merge(&mut p, &feed);
    assert!(p.conflicts.contains_key(&key) && p.pending.contains(&key));
    p.pending.clear();
    p.conflicts.clear();
    p.replica.external.clear();
    merge(&mut p, &feed);
    assert!(p.conflicts.contains_key(&key));
    p.conflicts.clear();
    p.replica.external.insert(key.clone());
    let incoming = feed.progress.get_mut(&key).unwrap();
    incoming.completed = false;
    incoming.position_ms = 15_000;
    merge(&mut p, &feed);
    assert!(!p.conflicts[&key].completed);
}

#[test]
fn watched_snapshot_reset_persists_and_a_failed_commit_leaves_previous_history() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    let generation = Arc::new(AtomicUsize::new(0));
    let stage = generation.clone();
    let mut server = Server::new(move |c| {
        assert_eq!(c.method, "GET");
        let n = stage.load(Ordering::Acquire);
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000+n})),
            "/sync/watched/movies" | "/sync/playback/movies" => ok(json!([])),
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222","trakt":900}},
                "reset_at":if n>0{Some(1700000001)}else{None},
                "seasons":[{"number":1,"episodes":[{"number":3,"last_watched_at":1700000000}]}]
            }])),
            "/sync/playback/episodes" if n == 1 => err(503),
            "/sync/playback/episodes" => ok(
                json!([{"show":{"ids":{"imdb":"tt2222222"}},"episode":{"season":1,"number":4,"runtime":45},"paused_at":1700000000,"progress":40}]),
            ),
            _ => panic!("unexpected route"),
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("kinno.state");
    let mut store = Store::open(temp.path()).unwrap();
    store
        .edit(|d| {
            *d.active_mut() = connected(&server);
            d.profiles.push(Profile::new(2, "Other"));
            Ok(())
        })
        .unwrap();
    assert_eq!(store.edit(|d| refresh(d.active_mut())).unwrap(), 2);
    drop(store);
    let mut store = Store::open(temp.path()).unwrap();
    assert_eq!(store.edit(|d| refresh(d.active_mut())).unwrap(), 0);
    let before = store.data().active().clone();
    assert_eq!(before.progress.len(), 2);
    assert!(before.tracking.snapshot(Trakt).is_none());
    generation.store(1, Ordering::Release);
    assert!(
        store
            .edit(|d| Ok(refresh(d.active_mut())))
            .unwrap()
            .is_err()
    );
    assert!(&before == store.data().active());
    generation.store(2, Ordering::Release);
    let blocked = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .unwrap();
    assert!(store.edit(|d| refresh(d.active_mut())).is_err());
    assert!(&before == store.data().active());
    drop(blocked);
    assert_eq!(store.edit(|d| refresh(d.active_mut())).unwrap(), 2);
    assert!(store.data().active().progress.is_empty());
    drop(store);
    let store = Store::open(temp.path()).unwrap();
    assert!(store.data().active().progress.is_empty());
    assert!(store.data().profiles[1].progress.is_empty());
    assert_eq!(server.finish(), 6 + 2 + 6 + 6 + 6);
}

fn split_show() -> Title {
    let mut t = episode();
    t.genres = vec!["Anime".into()];
    t.metadata = true;
    t.episodes.push(Episode {
        id: "tt2222222:2:1".into(),
        season: 2,
        number: 1,
        title: "Flight of the birds".into(),
        released: "2024-08-05".into(),
        ..Default::default()
    });
    t
}
fn seasons() -> Value {
    json!([{"number":0,"episodes":[{"number":1,"title":"Flight of the birds"}]},
        {"number":1,"episodes":[{"number":3,"title":"First light","first_aired":"2024-07-28"},
        {"number":4,"title":"Flight of the birds!","first_aired":"2024-08-04T23:00:00Z"}]}])
}

#[test]
fn split_season_round_trip_and_no_write_when_catalog_missing_or_ambiguous() {
    let mode = Arc::new(AtomicUsize::new(0));
    let stage = mode.clone();
    let mut server = Server::new(move |c| match c.route() {
        "/users/settings" => identity(),
        "/sync/last_activities" => ok(json!({"all":1700000000+stage.load(Ordering::Acquire)})),
        "/sync/watched/movies" | "/sync/playback/movies" => ok(json!([])),
        "/sync/watched/shows" => ok(json!([{
            "show":{"ids":{"imdb":"tt2222222"}},"seasons":[{"number":1,"episodes":[{"number":4,"last_watched_at":1700000000}]}]
        }])),
        "/sync/playback/episodes" => ok(json!([{
            "show":{"ids":{"imdb":"tt2222222"}},"episode":{"season":1,"number":4,"runtime":42},
            "progress":50,"paused_at":1700000001
        }])),
        "/shows/tt2222222/seasons" => {
            assert_eq!(c.method, "GET");
            match stage.load(Ordering::Acquire) {
                1 => err(503),
                2 => ok(json!([])),
                3 => {
                    let mut rows = seasons();
                    rows[1]["episodes"][0] = json!({"number":3,"title":"Flight of the birds","first_aired":"2024-08-04"});
                    ok(rows)
                }
                _ => ok(seasons()),
            }
        }
        "/sync/history" => {
            assert_eq!(stage.load(Ordering::Acquire), 4);
            let body = c.json();
            let season = &body["shows"][0]["seasons"][0];
            assert!(season["number"] == 1 && season["episodes"][0]["number"] == 4);
            ok(json!({"added":{"episodes":1}}))
        }
        "/scrobble/pause" => {
            let mut body = c.json();
            assert!(body["episode"]["season"] == 1 && body["episode"]["number"] == 4);
            body["action"] = json!("pause");
            ok(body)
        }
        _ => panic!("unexpected request"),
    });
    let mut p = connected(&server);
    let t = split_show();
    p.titles.push(t.clone());
    assert_eq!(refresh(&mut p).unwrap(), 1);
    let ep = &t.episodes[1];
    assert_eq!(p.progress[&t.episode_key(ep)].position_ms, 1_260_000);
    assert_eq!(p.progress.len(), 1);
    assert_eq!(t.watching_index(&p), 1);
    p.tracking
        .enqueue(Trakt, &t, Some(ep), Action::Watched(true))
        .unwrap();
    for n in 1..=3 {
        mode.store(n, Ordering::Release);
        let before = p.clone();
        assert!(refresh(&mut p).is_err(), "mapping scenario {n}");
        assert!(p == before);
        let outcome = server.apply(Job::send(&mut p, Trakt).unwrap(), &mut p);
        assert!(matches!(outcome, Outcome::Failed(_)));
        assert!(!p.tracking.uncertain(Trakt));
        assert_eq!(p.tracking.pending(Trakt), 1);
    }
    mode.store(4, Ordering::Release);
    let mut p: Profile = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
    assert!(matches!(
        server.apply(Job::send(&mut p, Trakt).unwrap(), &mut p),
        Outcome::Sent
    ));
    assert_eq!(p.tracking.pending(Trakt), 0);
    p.tracking
        .enqueue(Trakt, &t, Some(ep), Action::Scrobble(Phase::Pause, 50.))
        .unwrap();
    assert!(matches!(
        server.apply(Job::send(&mut p, Trakt).unwrap(), &mut p),
        Outcome::Sent
    ));
    assert_eq!(server.finish(), 7 + 3 * (7 + 2) + 3 + 3);
}

#[test]
fn rewatch_only_retracts_owned_unchanged_entries_and_keeps_the_boundary() {
    let epoch = Arc::new(AtomicUsize::new(0));
    let generation = epoch.clone();
    let server = Server::new(move |c| {
        let n = generation.load(Ordering::Acquire);
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000+n})),
            "/sync/watched/movies" | "/sync/playback/movies" | "/sync/playback/episodes" => {
                ok(json!([]))
            }
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222","trakt":900}},
                "reset_at":if n>0{Some(1700000010)}else{None},
                "seasons":[{"number":1,"episodes":(1..=10).map(|i|json!({"number":i,"last_watched_at":1700000000+i})).collect::<Vec<_>>()}]
            }])),
            _ => panic!("unexpected route"),
        }
    });
    let mut p = connected(&server);
    assert_eq!(refresh(&mut p).unwrap(), 10);
    let key = |i| format!("series:tt2222222|tt2222222:1:{i}");
    p.pending.insert(key(1));
    p.conflicts.insert(key(2), Progress::default());
    p.replica.external.remove(&key(3));
    p.progress.get_mut(&key(4)).unwrap().position_ms += 1;
    p.tracking
        .accounts
        .get_mut(&Trakt)
        .unwrap()
        .trakt_imports
        .remove(&key(5));
    p.progress.get_mut(&key(6)).unwrap().updated_ms = now();
    p.interrupted = Some(key(7));
    let before = p.progress.clone();
    epoch.store(1, Ordering::Release);
    let reply = reader(&p).unwrap();
    let mut other = connected(&server);
    assert!(reply.apply(&mut other).is_err() && other.progress.is_empty());
    assert_eq!(refresh(&mut p).unwrap(), 3);
    assert!(
        p.interrupted.is_none() && p.conflicts.contains_key(&key(2)) && p.pending.contains(&key(1))
    );
    for i in 1..=10 {
        if (7..=9).contains(&i) {
            assert!(!p.progress.contains_key(&key(i)));
        } else {
            assert!(p.progress[&key(i)] == before[&key(i)]);
        }
    }
    assert_eq!(refresh(&mut p).unwrap(), 0);
}

#[test]
fn explicit_resync_bypasses_activity_cache_without_replacing_lists_on_history_refresh() {
    let phase = Arc::new(AtomicUsize::new(0));
    let state = phase.clone();
    let mut s = Server::new(move |c| {
        let n = state.load(Ordering::Acquire);
        assert_eq!(c.method, "GET");
        match c.route() {
            "/users/settings" => identity(),
            "/users/me/watchlist/movies/rank" => {
                ok(json!([{"movie":{"ids":{"imdb":"tt1234567"},"title":"Film"}}]))
            }
            "/users/me/lists"
            | "/users/me/watchlist/shows/rank"
            | "/sync/playback/movies"
            | "/sync/playback/episodes" => ok(json!([])),
            "/sync/last_activities" => ok(
                json!({"all":1700000000,"episodes":{"watched_at":if n>1 {1700000002}else{1700000000}}}),
            ),
            "/sync/watched/movies" if n == 3 => (
                200,
                json!([]),
                "X-Pagination-Item-Count: 2\r\nX-Pagination-Page-Count: 1\r\n",
            ),
            "/sync/watched/movies" if n == 4 => err(404),
            "/sync/watched/movies" if n == 5 => (
                200,
                json!([{"movie":{"ids":{"imdb":"tt1234567"}},"last_watched_at":1700000001}]),
                "X-Pagination-Page-Count: 2\r\n",
            ),
            "/sync/watched/movies" => ok(json!([])),
            "/sync/watched/shows" if n == 0 => ok(json!([])),
            "/sync/watched/shows" => ok(
                json!([{"show":{"ids":{"imdb":"tt2222222"}},"seasons":[{"number":1,"episodes":[{"number":n,"last_watched_at":1700000001}]}]}]),
            ),
            _ => panic!("unexpected route"),
        }
    });
    let mut p = connected(&s);
    let force = |p: &mut Profile| s.apply(Job::sync(p, Trakt).unwrap(), p);
    assert!(matches!(force(&mut p), Outcome::Synced { progress: 0, .. }));
    let initial = p.tracking.snapshot(Trakt).unwrap().lists.clone();
    phase.store(1, Ordering::Release);
    assert_eq!(refresh(&mut p).unwrap(), 0);
    assert!(matches!(force(&mut p), Outcome::Synced { progress: 1, .. }));
    assert!(p.progress.is_empty() && p.saved.is_empty());
    assert_eq!(refresh(&mut p).unwrap(), 1);
    phase.store(2, Ordering::Release);
    assert_eq!(refresh(&mut p).unwrap(), 1);
    assert!(p.tracking.snapshot(Trakt).unwrap().lists == initial && p.saved.is_empty());
    let before = p.clone();
    for stage in [3, 4, 5] {
        phase.store(stage, Ordering::Release);
        assert!(matches!(force(&mut p), Outcome::Failed(_)), "phase {stage}");
        assert!(p.tracking.snapshot(Trakt) == before.tracking.snapshot(Trakt));
        assert!(p.progress == before.progress && p.pending.is_empty());
    }
    assert_eq!(s.finish(), 9 + 2 + 9 + 2 + 6 + 6 + 6 + 7);
}

#[test]
fn partial_support_falls_back_before_the_first_watched_page_only() {
    let mut s = Server::new(|c| match c.route() {
        "/users/settings" => identity(),
        "/sync/last_activities" => ok(json!({"all":1700000001})),
        "/sync/watched/movies" => err(405),
        "/sync/history/episodes" => ok(
            json!([{"show":{"ids":{"imdb":"tt2222222"}},"episode":{"season":1,"number":3},"watched_at":1700000000}]),
        ),
        "/sync/history/movies" | "/sync/playback/movies" | "/sync/playback/episodes" => {
            ok(json!([]))
        }
        _ => panic!(),
    });
    let mut p = connected(&s);
    assert_eq!(refresh(&mut p).unwrap(), 1);
    assert_eq!(s.finish(), 7);
}

#[test]
fn repeated_series_id_in_its_own_aliases_is_one_destination() {
    let mut s = Server::new(|c| {
        assert_eq!(c.method, "GET");
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000})),
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222","trakt":900}},
                "seasons":[{"number":2,"episodes":[{"number":1,"last_watched_at":1700000000}]}]
            }])),
            "/sync/watched/movies" | "/sync/playback/movies" | "/sync/playback/episodes" => {
                ok(json!([]))
            }
            _ => panic!("ordinary season numbers need no extra lookup"),
        }
    });
    let mut p = connected(&s);
    let mut show = split_show();
    show.genres.clear();
    show.external_ids = vec![show.id.clone(), "trakt:900".into(), "trakt:900".into()];
    let key = show.episode_key(&show.episodes[1]);
    p.titles.push(show);
    assert_eq!(reader(&p).unwrap().apply_summary(&mut p).unwrap(), (1, 0));
    assert!(p.progress[&key].completed);
    assert_eq!(p.progress.len(), 1);
    assert_eq!(refresh(&mut p).unwrap(), 0);
    // Same episode layout, but a distinct listing now claims the same ID.
    let mut other = split_show();
    other.genres.clear();
    other.id = "tt3333333".into();
    other.external_ids = vec!["trakt:900".into()];
    p.titles.push(other);
    let before = p.clone();
    assert!(reader(&p).unwrap().apply_summary(&mut p).is_err());
    assert!(p == before);
    assert_eq!(s.finish(), 6 + 2 + 6);
}

#[test]
fn mixed_history_defers_ambiguous_anime_and_its_reset_until_a_safe_retry() {
    let stage = Arc::new(AtomicUsize::new(0));
    let phase = stage.clone();
    let server = Server::new(move |c| {
        assert_eq!(c.method, "GET");
        let n = phase.load(Ordering::Acquire);
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000 + n.min(1)})),
            "/sync/watched/movies" if n > 0 => ok(json!([{
                "movie":{"ids":{"imdb":"tt1234567"}},"last_watched_at":1700000001
            }])),
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222"}}, "reset_at":(n > 0).then_some(1700000001),
                "seasons":[{"number":1,"episodes":[{"number":4,"last_watched_at":1700000000}]}]
            }])),
            "/sync/playback/episodes" if n > 0 => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222"}},"episode":{"season":1,"number":4,"runtime":42},
                "progress":50,"paused_at":1700000002
            }])),
            "/sync/watched/movies" | "/sync/playback/movies" | "/sync/playback/episodes" => {
                ok(json!([]))
            }
            "/shows/tt2222222/seasons" => {
                let mut rows = seasons();
                if n == 1 {
                    // Both remote episodes now reverse-match the same local S2 E1.
                    rows[1]["episodes"][0] = json!({
                        "number":3,"title":"Flight of the birds","first_aired":"2024-08-04"
                    });
                }
                ok(rows)
            }
            _ => panic!("unexpected route"),
        }
    });
    let mut p = connected(&server);
    let show = split_show();
    let key = show.episode_key(&show.episodes[1]);
    p.titles.push(show);
    assert_eq!(refresh(&mut p).unwrap(), 1);
    let original = p.progress[&key].clone();
    assert!(original.completed);
    stage.store(1, Ordering::Release);
    for expected in [(1, 1), (0, 1)] {
        assert_eq!(reader(&p).unwrap().apply_summary(&mut p).unwrap(), expected);
        assert!(p.progress["movie:tt1234567|tt1234567"].completed);
        assert!(p.progress[&key] == original && p.replica.external.contains(&key));
        assert_eq!(p.progress.len(), 2);
    }
    // Catalog repair need not change the viewer's last activity.
    stage.store(2, Ordering::Release);
    let (_, skipped) = reader(&p).unwrap().apply_summary(&mut p).unwrap();
    assert_eq!(skipped, 0);
    assert!(!p.progress[&key].completed);
    assert_eq!(p.progress[&key].position_ms, 1_260_000);
    assert_eq!(p.progress.len(), 2);
    assert_eq!(p.tracking.pending(Trakt), 0);
}
