//! History can reconcile verified listings without granting Library or write access.
use super::*;

fn viewer(server: &Server) -> Profile {
    let mut p = account(server, Trakt);
    p.tracking.select_progress(Some(Trakt)).unwrap();
    p
}

fn read(p: &Profile) -> history::Reply {
    history::Job::new(p)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap()
}

fn pair() -> (Title, Title) {
    let mut show = episode();
    show.metadata = true;
    show.episodes[0].season = 2;
    show.episodes[0].id = "tt2222222:2:3".into();
    show.external_ids = vec!["tmdb:47".into(), "trakt:900".into()];
    let mut sibling = show.clone();
    sibling.id = "tmdb:47".into();
    sibling.external_ids = vec![show.id.clone(), "trakt:900".into()];
    sibling.episodes[0].id = "tmdb:47:2:3".into();
    (show, sibling)
}

fn server() -> Server {
    Server::new(|c| {
        assert_eq!(c.method, "GET");
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000})),
            "/sync/watched/movies" => ok(json!([{
                "movie":{"ids":{"imdb":"tt1234567"}}, "last_watched_at":1700000000
            }])),
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222","tmdb":47,"trakt":900}}, "reset_at":1699999999,
                "seasons":[{"number":2,"episodes":[{"number":3,"last_watched_at":1700000000}]}]
            }])),
            "/sync/playback/movies" | "/sync/playback/episodes" => ok(json!([])),
            _ => panic!("unexpected route"),
        }
    })
}

#[test]
fn identical_multiseason_listings_require_a_verified_pair_and_one_video_owner() {
    let mut s = server();
    let (show, sibling) = pair();
    let key = sibling.episode_key(&sibling.episodes[0]);
    let mut p = viewer(&s);
    p.titles = vec![sibling, show];
    p.progress.insert(
        key.clone(),
        Progress {
            updated_ms: 1,
            ..Default::default()
        },
    );
    let reply = read(&p);
    let mut other = viewer(&s);
    assert!(reply.apply_summary(&mut other).is_err() && other.progress.is_empty());
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (2, 0));
    assert!(p.progress[&key].completed && p.progress.len() == 2);
    assert!(p.saved.is_empty() && p.pending.is_empty() && p.tracking.pending(Trakt) == 0);
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (0, 0));
    let original = p.progress.clone();
    p.titles[0].episodes[0].title = "An incompatible episode".into();
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (0, 1));
    p.titles[0].episodes[0].title.clear();
    p.titles[0].external_ids.push("tt9999999".into());
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (0, 1));
    assert!(p.progress == original);
    assert_eq!(s.finish(), 6 + 6 + 2 + 6 + 6);
}

#[test]
fn skipped_projection_retries_corrected_ids_without_new_activity() {
    let repaired = Arc::new(AtomicBool::new(false));
    let fixed = repaired.clone();
    let mut s = Server::new(move |c| {
        assert_eq!(c.method, "GET");
        match c.route() {
            "/users/settings" => identity(),
            "/sync/last_activities" => ok(json!({"all":1700000000})),
            "/sync/watched/movies" => ok(json!([{
                "movie":{"ids":{"imdb":"tt1234567","tmdb":8,"trakt":fixed.load(Ordering::Acquire).then_some(11)}},
                "last_watched_at":1700000000
            }])),
            "/sync/watched/shows" => ok(json!([{
                "show":{"ids":{"imdb":"tt2222222"}},
                "seasons":[{"number":1,"episodes":[{"number":3,"last_watched_at":1700000000}]}]
            }])),
            "/sync/playback/movies" | "/sync/playback/episodes" => ok(json!([])),
            _ => panic!("unexpected route"),
        }
    });
    let mut p = viewer(&s);
    p.titles = vec![
        movie(),
        Title {
            id: "tmdb:8".into(),
            ..movie()
        },
    ];
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (1, 1));
    assert_eq!(p.progress.len(), 1);
    // Also exercise a formerly complete cache when a second listing arrives.
    let mut cached = viewer(&s);
    cached.titles.push(movie());
    assert_eq!(read(&cached).apply_summary(&mut cached).unwrap(), (2, 0));
    cached.titles.push(p.titles[1].clone());
    assert_eq!(read(&cached).apply_summary(&mut cached).unwrap(), (0, 1));
    let mut cached: Profile =
        serde_json::from_value(serde_json::to_value(cached).unwrap()).unwrap();
    let mut p: Profile = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
    repaired.store(true, Ordering::Release);
    assert_eq!(read(&cached).apply_summary(&mut cached).unwrap(), (0, 0));
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (1, 0));
    assert!(p.progress["movie:tt1234567|tt1234567"].completed);
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (0, 0));
    assert_eq!(s.finish(), 6 + 6 + 2 + 6 + 6 + 2);
}

#[test]
fn duplicate_local_coordinates_do_not_block_an_independent_movie_or_apply_a_reset() {
    let s = server();
    let mut p = viewer(&s);
    let (mut show, _) = pair();
    let key = show.episode_key(&show.episodes[0]);
    show.episodes.push(show.episodes[0].clone());
    p.titles.push(show);
    let old = Progress {
        updated_ms: 1,
        ..Default::default()
    };
    p.progress.insert(key.clone(), old.clone());
    p.replica.external.insert(key.clone());
    p.tracking
        .accounts
        .get_mut(&Trakt)
        .unwrap()
        .trakt_imports
        .insert(key.clone(), trakt::receipt(&old));
    assert!(read(&p).apply(&mut p).is_err());
    assert_eq!(p.progress.len(), 1);
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (1, 1));
    assert!(p.progress[&key] == old && p.progress["movie:tt1234567|tt1234567"].completed);
    p.titles[0].episodes.pop();
    assert_eq!(read(&p).apply_summary(&mut p).unwrap(), (2, 0));
    assert!(p.progress[&key].completed && p.conflicts.is_empty());
}

#[test]
fn equal_time_disagreement_on_the_only_sibling_video_is_reviewable() {
    let (show, sibling) = pair();
    let key = sibling.episode_key(&sibling.episodes[0]);
    let remote = show.episode_key(&show.episodes[0]);
    let old = Progress {
        updated_ms: 100,
        position_ms: 25,
        duration_ms: 100,
        ..Default::default()
    };
    let incoming = Progress {
        completed: true,
        position_ms: 100,
        ..old.clone()
    };
    let mut p = Profile::new(1, "Viewer");
    p.titles = vec![show.clone(), sibling];
    p.progress.insert(key.clone(), old.clone());
    let feed = Snapshot {
        titles: vec![show],
        progress: BTreeMap::from([(remote, incoming.clone())]),
        trakt: Some(Default::default()),
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(
            project_feed(&mut p, &feed, false, true, true).unwrap(),
            (0, 0)
        );
        assert!(p.progress.len() == 1 && p.progress[&key] == old);
        assert!(p.conflicts.get(&key) == Some(&incoming));
    }
}

#[test]
fn trakt_full_playback_keeps_local_runtime_without_an_echo_conflict() {
    let show = episode();
    let key = show.episode_key(&show.episodes[0]);
    let mut p = Profile::new(1, "Local");
    p.titles.push(show.clone());
    let local = Progress::from_playback(2494.992, Some(2494.993), true, "source".into()).unwrap();
    p.record(&key, local.clone());
    let remote = Progress {
        updated_ms: local.updated_ms + 420_000,
        duration_ms: 3_300_000,
        position_ms: 3_300_000,
        completed: true,
        ..Default::default()
    };
    let mut feed = Snapshot {
        trakt: Some(Default::default()),
        titles: vec![show],
        ..Default::default()
    };
    feed.progress.insert(key.clone(), remote.clone());
    let merge = |p: &mut Profile, feed: &Snapshot| {
        assert_eq!(project_feed(p, feed, false, true, true).unwrap(), (0, 0));
        assert!(p.pending.contains(&key));
    };
    merge(&mut p, &feed);
    assert!(p.conflicts.is_empty() && p.progress[&key] == local);
    p.conflicts.insert(key.clone(), remote.clone());
    merge(&mut p, &feed);
    assert!(p.conflicts.is_empty() && p.progress[&key] == local);
    let partial = Progress {
        completed: false,
        position_ms: 21_000,
        ..remote.clone()
    };
    p.conflicts.insert(key.clone(), partial.clone());
    merge(&mut p, &feed);
    assert!(p.conflicts[&key] == partial);
    // Both sides agree on completion even though the player stopped in
    // the credits and Trakt used a different runtime. Preserve the local edit.
    for (position_ms, duration_ms) in [(2_703_659, 2_778_860), (2_919_086, 2_990_699), (95_000, 100_000)] {
        let credits = Progress { position_ms, duration_ms, ..local.clone() };
        p.progress.insert(key.clone(), credits.clone());
        p.conflicts.insert(key.clone(), remote.clone());
        merge(&mut p, &feed);
        assert!(p.conflicts.is_empty() && p.progress[&key] == credits);
        assert!(!trakt::confirms_played_end(&Progress { completed: false, ..credits.clone() }, &remote));
        assert!(!trakt::confirms_played_end(&credits, &Progress { updated_ms: local.updated_ms - 1, ..remote.clone() }));
    }
    p.progress.insert(key.clone(), local.clone());
    p.conflicts.clear();
    p.progress.get_mut(&key).unwrap().position_ms = 2_300_000;
    merge(&mut p, &feed);
    assert!(p.conflicts[&key] == remote);
    p.progress.insert(key.clone(), local.clone());
    p.conflicts.clear();
    feed.progress.insert(key.clone(), partial.clone());
    merge(&mut p, &feed);
    assert!(p.conflicts[&key] == partial && p.progress[&key] == local);
}
