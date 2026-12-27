use super::*;
use crate::integrations::actions as ui;
use std::sync::atomic::AtomicUsize;

fn list(id: &str, name: &str, title: Option<&Title>) -> List {
    List {
        id: id.into(),
        name: name.into(),
        titles: title.into_iter().map(Title::key).collect(),
    }
}
fn series() -> Title {
    let mut t = episode();
    t.external_ids.push("tmdb:42".into());
    t.episodes.push(Episode {
        id: "tt2222222:1:4".into(),
        season: 1,
        number: 4,
        ..Default::default()
    });
    t
}
fn viewer(s: &Server, provider: Provider) -> Profile {
    let mut p = account(s, provider);
    let t = series();
    let mut snapshot = Snapshot {
        titles: vec![t.clone(), movie()],
        synced_ms: 10,
        ..Default::default()
    };
    snapshot.progress.insert(
        t.episode_key(&t.episodes[0]),
        Progress {
            completed: true,
            updated_ms: 10,
            ..Default::default()
        },
    );
    snapshot.lists = vec![
        list("watchlist", "Watchlist", Some(&movie())),
        list("55", "Weekend", Some(&t)),
    ];
    p.tracking.accounts.get_mut(&provider).unwrap().snapshot =
        Some(ArcSnapshot(Arc::new(snapshot)));
    p.tracking.select_library(Some(provider)).unwrap();
    p.tracking.select_progress(Some(provider)).unwrap();
    p
}
fn snapshot(p: &mut Profile, provider: Provider) -> &mut Snapshot {
    Arc::make_mut(
        &mut p
            .tracking
            .accounts
            .get_mut(&provider)
            .unwrap()
            .snapshot
            .as_mut()
            .unwrap()
            .0,
    )
}
#[test]
fn watchlist_custom_and_episode_projection_are_distinct_and_never_autosent() {
    let mut s = Server::new(|_| panic!("staging or discarding an action made a network request"));
    let mut p = viewer(&s, Trakt);
    let t = series();
    let ep = Some(&t.episodes[0]);
    let choices = ui::options(&p, &t, ep);
    assert_eq!(choices.len(), 3);
    assert_eq!(
        choices.iter().map(|r| r.present).collect::<Vec<_>>(),
        vec![Some(false), Some(true), Some(true)]
    );
    assert!(choices.iter().all(|r| r.enabled && !r.pending));
    assert!(!choices[0].watched && choices[2].watched);
    assert!(choices[2].label.contains("S1 E3"));
    assert!(choices[0].enqueue(&mut p, &t, ep).unwrap());
    assert!(choices[2].enqueue(&mut p, &t, ep).unwrap());
    assert!(choices[1].enqueue(&mut p, &t, ep).unwrap());
    assert!(!choices[0].enqueue(&mut p, &t, ep).unwrap());
    assert!(
        choices[2]
            .enqueue(&mut p, &t, Some(&t.episodes[1]))
            .is_err()
    );
    let updated = ui::options(&p, &t, ep);
    assert!(
        updated
            .iter()
            .all(|r| !r.enabled && r.pending && !r.reason.is_empty())
    );
    assert_eq!(
        updated.iter().map(|r| r.present).collect::<Vec<_>>(),
        vec![Some(true), Some(false), Some(false)]
    );
    let other = ui::options(&p, &t, Some(&t.episodes[1]));
    assert!(other[2].enabled && !other[2].pending && other[2].present == Some(false));
    let pending = ui::pending(&p, Trakt);
    assert_eq!(pending.len(), 3);
    assert!(pending[0].can_send && !pending[0].uncertain);
    assert!(pending[0].queued_ms > 0 && !pending[0].playback);
    assert_eq!(pending[0].title, "Series");
    assert!(
        pending[1].label.contains("unwatched")
            && pending[1].label.contains("S1 E3")
            && !pending[1].can_send
    );
    assert!(pending[2].label.contains("Remove") && pending[2].label.contains("Weekend"));
    assert!(pending[2].send(&mut p, false).is_err());
    pending[1].discard(&mut p).unwrap();
    assert!(pending[2].discard(&mut p).is_err());
    let remaining = ui::pending(&p, Trakt);
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[1].label, pending[2].label);
    let fresh = ui::options(&p, &t, ep);
    assert!(!fresh[2].pending && fresh[2].enabled && fresh[2].present == Some(true));
    assert_eq!(s.finish(), 0);
}
#[test]
fn missing_ambiguous_private_unreleased_or_unsupported_actions_stay_unavailable() {
    let s = Server::new(|_| panic!());
    let mut p = viewer(&s, Trakt);
    let t = series();
    assert!(!ui::options(&p, &t, None)[2].enabled);
    let mut wrong = t.episodes[0].clone();
    wrong.unavailable = true;
    assert!(!ui::options(&p, &t, Some(&wrong))[2].enabled);
    wrong.unavailable = false;
    wrong.number = 4;
    assert!(!ui::options(&p, &t, Some(&wrong))[2].enabled);
    let mut duplicate = t.clone();
    duplicate.episodes.push(t.episodes[0].clone());
    assert!(!ui::options(&p, &duplicate, Some(&duplicate.episodes[0]))[2].enabled);
    let mut other = t.clone();
    other.external_ids = vec!["tmdb:5".into()];
    assert!(
        ui::options(&p, &other, Some(&other.episodes[0]))
            .iter()
            .all(|r| !r.enabled)
    );
    let mut local = movie();
    local.provider = "local".into();
    local.external_ids.push("tmdb:44".into());
    assert!(ui::options(&p, &local, None).iter().all(|r| !r.enabled));
    snapshot(&mut p, Trakt).titles.push(t.clone());
    assert!(
        ui::options(&p, &t, Some(&t.episodes[0]))
            .iter()
            .all(|r| !r.enabled)
    );
    p.tracking.accounts.get_mut(&Trakt).unwrap().snapshot = None;
    assert!(
        ui::options(&p, &movie(), None)
            .iter()
            .all(|r| r.present.is_none() && !r.enabled && !r.reason.is_empty())
    );
    p.locked = true;
    assert!(ui::options(&p, &movie(), None).is_empty() && ui::pending(&p, Trakt).is_empty());
}
#[test]
fn provider_statuses_and_writable_list_contracts_are_respected() {
    let server = Server::new(|_| panic!());
    for (provider, id) in [
        (Simkl, "plantowatch"),
        (AniList, "PLANNING"),
        (WeTrakr, "planning"),
    ] {
        let mut p = viewer(&server, provider);
        let mut t = series();
        if provider == AniList {
            t.external_ids.push("anilist:14".into());
        }
        let feed = snapshot(&mut p, provider);
        feed.titles = vec![t.clone()];
        feed.lists = vec![list(id, "Plan", Some(&t))];
        let choices = ui::options(&p, &t, Some(&t.episodes[0]));
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].present, Some(true));
        assert_eq!(choices[0].enabled, provider == WeTrakr);
        if provider == AniList {
            assert!(choices[1].present == Some(true) && !choices[1].enabled);
            let mut earlier = t.clone();
            earlier.episodes[0].number = 2;
            assert_eq!(
                ui::options(&p, &earlier, Some(&earlier.episodes[0]))[1].present,
                Some(true)
            );
            let next = ui::options(&p, &t, Some(&t.episodes[1]));
            assert!(next[1].enabled && next[1].present == Some(false));
            let mut second = t.clone();
            second.episodes[1].season = 2;
            assert!(!ui::options(&p, &second, Some(&second.episodes[1]))[1].enabled);
        }
    }
    let mut p = viewer(&server, PublicMetaDb);
    let t = series();
    let feed = snapshot(&mut p, PublicMetaDb);
    feed.watchlist = Some("primary".into());
    feed.lists = vec![
        list("primary", "Watchlist", Some(&t)),
        list("other", "Other", None),
    ];
    let choices = ui::options(&p, &t, Some(&t.episodes[1]));
    assert_eq!(choices.len(), 3);
    assert_eq!(choices[0].present, Some(true));
    assert!(choices[0].enqueue(&mut p, &t, None).unwrap());
    assert_eq!(ui::options(&p, &t, None)[0].present, Some(false));
    assert!(ui::options(&p, &movie(), None).iter().all(|r| !r.enabled));
}
#[test]
fn hidden_removed_and_read_only_destinations_are_checked_again_before_dispatch() {
    let server = Server::new(|_| panic!());
    let mut p = viewer(&server, MdbList);
    for id in ["external-51", "dynamic-52", "liked-55"] {
        snapshot(&mut p, MdbList)
            .lists
            .push(list(id, "Other", None))
    }
    let choices = ui::options(&p, &movie(), None);
    assert_eq!(choices.len(), 3);
    choices[1].enqueue(&mut p, &movie(), None).unwrap();
    let original = ui::pending(&p, MdbList).remove(0);
    lists::hide(&mut p, "mdblist:list:55").unwrap();
    assert!(original.send(&mut p, false).is_err());
    assert!(choices[1].enqueue(&mut p, &movie(), None).is_err());
    let blocked = ui::pending(&p, MdbList).remove(0);
    assert!(!blocked.can_send && blocked.reason.contains("hidden"));
    assert!(Job::send(&mut p, MdbList).is_err());
    assert_eq!(ui::options(&p, &movie(), None).len(), 2);
    blocked.discard(&mut p).unwrap();
    assert_eq!(p.tracking.pending(MdbList), 0);
}

fn measured(position: u64) -> Progress {
    Progress {
        duration_ms: 100_000,
        position_ms: position,
        ..Default::default()
    }
}
#[test]
fn playback_is_opt_in_idempotent_and_survives_only_the_specific_viewer_and_grant() {
    let mut server = Server::new(|_| panic!("reporting tried to send"));
    let mut p = viewer(&server, Trakt);
    assert!(!ui::reporting(&p, Trakt) && ui::playback(&p).is_none());
    assert!(ui::set_reporting(&mut p, Simkl, true).is_err());
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    let capture = ui::playback(&p).unwrap();
    assert!(ui::reporting(&p, Trakt));
    let t = series();
    let ep = t.episodes.first();
    assert!(
        capture
            .queue(&mut p, &t, ep, Phase::Start, &Progress::default())
            .is_err()
    );
    assert!(
        capture
            .queue(&mut p, &t, ep, Phase::Start, &measured(19000))
            .unwrap()
    );
    assert!(
        !capture
            .queue(&mut p, &t, ep, Phase::Start, &measured(19500))
            .unwrap()
    );
    assert!(
        capture
            .queue(&mut p, &t, ep, Phase::Pause, &measured(20000))
            .unwrap()
    );
    assert!(
        capture
            .queue(&mut p, &t, ep, Phase::Stop, &measured(22000))
            .unwrap()
    );
    assert_eq!(p.tracking.pending(Trakt), 3);
    let rows = ui::pending(&p, Trakt);
    assert!(rows.iter().all(|r| r.playback));
    assert!(rows[0].label.contains("19.0%") && rows[0].label.contains("S1 E3"));
    let mut replacement: Profile =
        serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    assert!(ui::reporting(&replacement, Trakt));
    assert!(
        capture
            .queue(&mut replacement, &t, ep, Phase::Stop, &measured(94000))
            .is_err()
    );
    assert!(rows[0].discard(&mut replacement).is_err());
    replacement.slot = 2;
    assert!(!ui::reporting(&replacement, Trakt));
    assert!(
        ui::pending(&replacement, Trakt)[0]
            .send(&mut replacement, false)
            .is_err()
    );
    let reloaded = ui::playback(&p).unwrap();
    ui::set_reporting(&mut p, Trakt, false).unwrap();
    assert!(!ui::reporting(&p, Trakt));
    assert!(Job::send(&mut p, Trakt).is_err());
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    assert!(
        reloaded
            .queue(&mut p, &t, ep, Phase::Stop, &measured(94000))
            .is_err()
    );
    assert!(!ui::pending(&p, Trakt)[0].can_send);
    assert!(Job::send(&mut p, Trakt).is_err());
    while p.tracking.pending(Trakt) > 0 {
        ui::pending(&p, Trakt)[0].discard(&mut p).unwrap()
    }
    let current = ui::playback(&p).unwrap();
    p.tracking.select_progress(None).unwrap();
    p.tracking.select_progress(Some(Trakt)).unwrap();
    assert!(!ui::reporting(&p, Trakt));
    assert!(
        current
            .queue(&mut p, &t, ep, Phase::Start, &measured(500))
            .is_err()
    );
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    p.tracking.disconnect(Trakt).unwrap();
    assert!(!ui::reporting(&p, Trakt));
    assert_eq!(server.finish(), 0);
}
#[test]
fn reporting_never_migrates_or_moves_to_another_tracker_or_login() {
    let mut s = Server::new(|call| match call.route() {
        "/users/settings" => identity(),
        _ => panic!(),
    });
    let mut p = viewer(&s, Trakt);
    let mut old = crate::storage::Legacy::new();
    old.entry("nuvio_trakt_settings".into())
        .or_default()
        .insert(
            "trakt_settings_1".into(),
            json!({"watchProgressSource":"TRAKT","playbackReporting":true,"scrobble":true})
                .to_string(),
        );
    let mut imported = Profile::new(1, "Legacy");
    migrate(&mut imported, &old).unwrap();
    assert!(ui::playback(&imported).is_none());
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    let capture = ui::playback(&p).unwrap();
    let scope = Scope::new(&p, Trakt).unwrap();
    let lease = scope.acquire().unwrap();
    let login = p.tracking.accounts[&Trakt].login.clone();
    assert!(matches!(
        s.apply(
            Job {
                scope,
                lease,
                login,
                request: Request::Restore
            },
            &mut p
        ),
        Outcome::Connected
    ));
    assert!(!ui::reporting(&p, Trakt));
    assert!(
        capture
            .queue(&mut p, &movie(), None, Phase::Stop, &measured(90000))
            .is_err()
    );
    let mut other = viewer(&s, Simkl);
    p.tracking
        .accounts
        .insert(Simkl, other.tracking.accounts.remove(&Simkl).unwrap());
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    p.tracking.select_progress(Some(Simkl)).unwrap();
    assert!(!ui::reporting(&p, Simkl) && !ui::reporting(&p, Trakt));
    assert_eq!(s.finish(), 1);
}
#[test]
fn automatic_anilist_and_public_metadata_events_respect_thresholds() {
    let server = Server::new(|_| panic!());
    for provider in [AniList, PublicMetaDb] {
        let mut p = viewer(&server, provider);
        ui::set_reporting(&mut p, provider, true).unwrap();
        let capture = ui::playback(&p).unwrap();
        let mut t = series();
        t.external_ids.push("anilist:14".into());
        let ep = t.episodes.get(1);
        assert!(
            !capture
                .queue(&mut p, &t, ep, Phase::Start, &measured(0))
                .unwrap()
        );
        let expected = provider == PublicMetaDb;
        assert_eq!(
            capture
                .queue(&mut p, &t, ep, Phase::Pause, &measured(34000))
                .unwrap(),
            expected
        );
        assert_eq!(
            capture
                .queue(&mut p, &t, ep, Phase::Stop, &measured(79000))
                .unwrap(),
            expected
        );
        assert!(
            capture
                .queue(&mut p, &t, ep, Phase::Stop, &measured(81000))
                .unwrap()
        );
        let rows = ui::pending(&p, provider);
        assert!(rows.last().unwrap().label.contains("Mark watched"));
        assert!(rows.iter().all(|row| row.playback));
        assert_eq!(rows.len(), if expected { 3 } else { 1 });
    }
}
#[test]
fn ambiguous_send_receipt_requires_explicit_retry_and_new_review_after_replacement() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let mut server = Server::new(move |call| match call.route() {
        "/users/settings" => identity(),
        "/users/me/lists/55/items" => {
            assert_eq!(call.method, "POST");
            assert_eq!(call.json()["movies"][0]["ids"]["imdb"], "tt1234567");
            assert_eq!(call.headers["authorization"], "Bearer unit-access");
            match calls.fetch_add(1, Ordering::AcqRel) {
                0 => err(403),
                1 => err(503),
                _ => ok(json!({"added":{"movies":1}})),
            }
        }
        _ => panic!(),
    });
    let mut p = viewer(&server, Trakt);
    let row = ui::options(&p, &movie(), None).remove(1);
    assert!(row.enqueue(&mut p, &movie(), None).unwrap());
    let first = ui::pending(&p, Trakt).remove(0);
    assert!(first.can_send && first.label.contains("Weekend"));
    let ticket = first.send(&mut p, false).unwrap();
    assert!(first.send(&mut p, false).is_err());
    assert!(first.discard(&mut p).is_err());
    assert!(matches!(server.apply(ticket, &mut p), Outcome::Failed(_)));
    assert!(!p.tracking.uncertain(Trakt));
    assert!(first.send(&mut p, false).is_err());
    let next = ui::pending(&p, Trakt).remove(0);
    let ticket = next.send(&mut p, false).unwrap();
    assert!(matches!(server.apply(ticket, &mut p), Outcome::Failed(_)));
    assert!(p.tracking.uncertain(Trakt));
    let retry = ui::pending(&p, Trakt).remove(0);
    assert!(retry.uncertain);
    assert!(retry.send(&mut p, false).is_err());
    let mut restored: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(retry.send(&mut restored, true).is_err());
    let replacement = ui::pending(&restored, Trakt).remove(0);
    assert!(replacement.uncertain);
    restored.tracking.accounts.get_mut(&Trakt).unwrap().retry_ms = now() + 60000;
    assert!(replacement.send(&mut restored, true).is_err());
    assert!(restored.tracking.uncertain(Trakt));
    restored.tracking.accounts.get_mut(&Trakt).unwrap().retry_ms = 0;
    let aborted = replacement.send(&mut restored, true).unwrap();
    assert!(
        aborted
            .run(&net::client(2), &AtomicBool::new(false))
            .is_err()
    );
    assert!(replacement.send(&mut restored, true).is_err());
    let reviewed = ui::pending(&restored, Trakt).remove(0);
    assert!(reviewed.uncertain);
    let ticket = reviewed.send(&mut restored, true).unwrap();
    assert!(matches!(server.apply(ticket, &mut restored), Outcome::Sent));
    assert_eq!(restored.tracking.pending(Trakt), 0);
    let latest = ui::options(&restored, &movie(), None);
    assert!(latest[1].present == Some(true) && latest[1].enabled && !latest[1].pending);
    assert_eq!(attempts.load(Ordering::Acquire), 3);
    assert_eq!(server.finish(), 6);
}

#[test]
fn full_refresh_preserves_both_completion_and_partial_rewatch() {
    let mut s = Server::new(|call| match call.route() {
        "/sync/last_activities" => err(405),
        "/users/settings" => identity(),
        "/users/me/watchlist/movies/rank" => {
            ok(json!([{"movie":{"ids":{"imdb":"tt1234567"},"title":"Test"}}]))
        }
        "/sync/history/movies" => ok(
            json!([{"movie":{"ids":{"imdb":"tt1234567"},"title":"Test","runtime":100},"watched_at":"2025-01-01T00:00:00Z"}]),
        ),
        "/sync/playback/movies" => ok(
            json!([{"movie":{"ids":{"imdb":"tt1234567"},"title":"Test","runtime":100},"paused_at":"2025-01-02T00:00:00Z","progress":20.0}]),
        ),
        "/users/me/watchlist/shows/rank"
        | "/users/me/lists"
        | "/sync/history/episodes"
        | "/sync/playback/episodes" => ok(json!([])),
        _ => panic!(),
    });
    let mut p = viewer(&s, Trakt);
    assert!(matches!(
        s.apply(Job::sync(&p, Trakt).unwrap(), &mut p),
        Outcome::Synced { .. }
    ));
    let mut p: Profile = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
    let feed = p.tracking.snapshot(Trakt).unwrap();
    let last = feed.progress.values().next().unwrap();
    assert!(!last.completed && last.position_ms == 1200000);
    let mut t = movie();
    t.id = "imdb:tt1234567".into();
    let choices = ui::options(&p, &t, None);
    assert_eq!(choices.len(), 2);
    assert!(choices.iter().all(|c| c.present == Some(true) && c.enabled));
    choices[1].enqueue(&mut p, &t, None).unwrap();
    assert!(ui::pending(&p, Trakt)[0].label.contains("Mark unwatched"));
    assert_eq!(s.finish(), 9);
}

#[test]
fn locked_save_never_dispatches_or_reserves_and_restart_keeps_only_local_intent() {
    use crate::storage::Store;
    use std::fs;
    let mut s = Server::new(|_| panic!("uncommitted change dispatched"));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    let mut store = Store::open(&root).unwrap();
    let profile = viewer(&s, Trakt);
    store
        .edit(move |d| {
            let p = d.active_mut();
            p.tracking = profile.tracking;
            ui::set_reporting(p, Trakt, true)?;
            ui::playback(p)
                .unwrap()
                .queue(p, &movie(), None, Phase::Pause, &measured(23000))?;
            Ok(())
        })
        .unwrap();
    let path = root.join("kinno.state");
    let data = fs::read(&path).unwrap();
    assert!(data.starts_with(crate::storage::PREFIX) && !data.windows(11).any(|w| w == b"unit-access"));
    let row = ui::pending(store.data().active(), Trakt).remove(0);
    let lock = crate::test_store::deny_save(&path);
    assert!(store.edit(|d| row.send(d.active_mut(), false)).is_err());
    assert!(store.edit(|d| row.discard(d.active_mut())).is_err());
    assert!(
        store
            .edit(|d| ui::set_reporting(d.active_mut(), Trakt, false))
            .is_err()
    );
    assert!(!store.data().active().tracking.uncertain(Trakt));
    assert!(ui::reporting(store.data().active(), Trakt));
    assert!(ui::pending(store.data().active(), Trakt)[0].can_send);
    assert_eq!(fs::read(&path).unwrap(), data);
    drop(lock);
    drop(store);
    let mut store = Store::open(&root).unwrap();
    assert!(ui::reporting(store.data().active(), Trakt));
    assert!(store.edit(|d| row.send(d.active_mut(), false)).is_err());
    let fresh = ui::pending(store.data().active(), Trakt).remove(0);
    assert!(fresh.can_send && fresh.playback && !fresh.uncertain);
    drop(store.edit(|d| fresh.send(d.active_mut(), false)).unwrap());
    drop(store);
    let mut store = Store::open(&root).unwrap();
    let interrupted = ui::pending(store.data().active(), Trakt).remove(0);
    assert!(interrupted.uncertain);
    assert!(
        store
            .edit(|d| interrupted.send(d.active_mut(), false))
            .is_err()
    );
    store.edit(|d| interrupted.discard(d.active_mut())).unwrap();
    assert!(ui::pending(store.data().active(), Trakt).is_empty());
    assert_eq!(s.finish(), 0);
}

#[test]
fn saved_manual_action_is_bound_to_viewer_destination_and_list_identity() {
    let mut s = Server::new(|_| panic!("queued change sent"));
    let mut p = viewer(&s, Trakt);
    let mut t = movie();
    t.name = "https://invalid.local/key?access_token=unit-access".into();
    ui::options(&p, &t, None)[1]
        .enqueue(&mut p, &t, None)
        .unwrap();
    let pending = ui::pending(&p, Trakt).remove(0);
    assert_eq!(pending.title, "Movie · IMDB tt1234567");
    let mut next: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    assert!(ui::pending(&next, Trakt)[0].can_send);
    next.identity.remote_id = "other".into();
    assert!(!ui::pending(&next, Trakt)[0].can_send);
    assert!(Job::send(&mut next, Trakt).is_err());
    next.identity.remote_id = p.identity.remote_id.clone();
    next.tracking.select_library(None).unwrap();
    assert!(!ui::pending(&next, Trakt)[0].can_send);
    next.tracking.select_library(Some(Trakt)).unwrap();
    assert!(ui::pending(&next, Trakt)[0].can_send);
    snapshot(&mut next, Trakt).lists[1].name = "Replacement".into();
    assert!(!ui::pending(&next, Trakt)[0].can_send);
    assert!(Job::send(&mut next, Trakt).is_err());
    assert!(pending.send(&mut next, false).is_err());
    snapshot(&mut next, Trakt).lists[1].name = "Echo unit-access".into();
    assert_eq!(ui::options(&next, &t, None).len(), 2);
    assert_eq!(s.finish(), 0);
}

#[test]
fn planning_never_replaces_new_watching_status() {
    let mut s = Server::new(|_| panic!("queued status sent"));
    for (provider, watching) in [
        (AniList, "CURRENT"),
        (Simkl, "watching"),
        (WeTrakr, "watching"),
    ] {
        let mut p = viewer(&s, provider);
        let mut t = movie();
        t.external_ids.push("anilist:14".into());
        let feed = snapshot(&mut p, provider);
        feed.lists.clear();
        feed.titles = vec![t.clone()];
        let rows = ui::options(&p, &t, None);
        assert!(rows[0].enabled && rows[1].enabled);
        rows[1].enqueue(&mut p, &t, None).unwrap();
        let staged = ui::options(&p, &t, None);
        assert!(staged[0].pending && !staged[0].enabled);
        ui::pending(&p, provider)[0].discard(&mut p).unwrap();
        ui::options(&p, &t, None)[0]
            .enqueue(&mut p, &t, None)
            .unwrap();
        assert!(ui::pending(&p, provider)[0].can_send);
        snapshot(&mut p, provider)
            .lists
            .push(list(watching, "Watching", Some(&t)));
        assert!(!ui::pending(&p, provider)[0].can_send);
        assert!(Job::send(&mut p, provider).is_err());
        ui::pending(&p, provider)[0].discard(&mut p).unwrap();
        assert!(!ui::options(&p, &t, None)[0].enabled);
    }
    assert_eq!(s.finish(), 0);
}

#[test]
fn revealing_one_list_retains_receipts_for_other_destinations() {
    let mut s = Server::new(|call| {
        assert_eq!(call.method, "GET");
        match call.route() {
            "/user" => ok(json!({"user_id":4})),
            "/lists/user" => ok(json!([{"type":"static","id":55,"user_id":4,"name":"Weekend"}])),
            "/lists/55/items" => ok(json!([])),
            _ => panic!(),
        }
    });
    let mut p = viewer(&s, MdbList);
    let rows = ui::options(&p, &movie(), None);
    for row in rows.iter().take(2) {
        row.enqueue(&mut p, &movie(), None).unwrap();
        let account = p.tracking.accounts.get_mut(&MdbList).unwrap();
        account.last_sent = account.changes.pop_front();
        ui::record_success(account);
    }
    let old = ui::options(&p, &movie(), None);
    assert_eq!(old[0].present, Some(false));
    assert_eq!(old[1].present, Some(true));
    lists::hide(&mut p, "mdblist:list:55").unwrap();
    let job = Job::show_list(&p, "mdblist:list:55").unwrap();
    assert!(matches!(s.apply(job, &mut p), Outcome::Synced { .. }));
    let after = ui::options(&p, &movie(), None);
    assert_eq!(after[0].present, Some(false));
    assert_eq!(after[1].present, Some(false));
    assert_eq!(s.finish(), 3);
}

#[test]
fn trakt_short_stop_does_not_block_the_next_report() {
    let server = Server::new(|_| panic!("staging must not send"));
    let mut p = viewer(&server, Trakt);
    ui::set_reporting(&mut p, Trakt, true).unwrap();
    ui::set_automatic(&mut p, Trakt, true).unwrap();
    let recorder = ui::playback(&p).unwrap();
    let t = series();
    let ep = t.episodes.first();
    let key = t.episode_key(ep.unwrap());
    let bookmark = Progress::from_playback(21.5, Some(3300.), false, "source".into()).unwrap();
    p.record(&key, bookmark.clone());
    for early in [measured(0), bookmark.clone(), measured(999)] {
        assert!(!recorder.queue(&mut p, &t, ep, Phase::Stop, &early).unwrap());
    }
    assert!(p.progress[&key] == bookmark && p.pending.contains(&key));
    assert_eq!(p.tracking.pending(Trakt), 0);
    assert!(
        recorder
            .queue(&mut p, &t, ep, Phase::Stop, &measured(1000))
            .unwrap()
    );
    assert_eq!(ui::automatic_ready(&p), Some(Trakt));
    assert!(
        recorder
            .queue(&mut p, &t, t.episodes.get(1), Phase::Start, &measured(0))
            .unwrap()
    );
    assert!(
        recorder
            .queue(
                &mut p,
                &t,
                t.episodes.get(1),
                Phase::Stop,
                &measured(100_000)
            )
            .unwrap()
    );
    assert_eq!(p.tracking.pending(Trakt), 3);
}
