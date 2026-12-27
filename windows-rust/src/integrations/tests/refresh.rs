use super::*;
use crate::sync::Replica;
use std::sync::atomic::AtomicUsize;

fn read_comments(p: &mut Profile, t: &Title, page: usize, force: bool) -> Result<comments::Page> {
    comments::Job::new(p, t, page, force)?
        .run(&net::client(3), &AtomicBool::new(true))?
        .apply(p, t)
}
#[test]
fn comments_paginate_mask_inline_spoilers_and_expire_with_the_viewer() {
    let mut server = Server::new(|call| {
        assert_eq!(call.method, "GET");
        assert_eq!(call.headers["authorization"], "Bearer unit-access");
        assert_eq!(call.headers["trakt-api-key"], "unit");
        match call.route() {
            "/users/settings" => identity(),
            "/movies/tt1234567/comments/likes" if call.path.ends_with("?page=1&limit=100") => (
                200,
                json!([
                    {"id":12,"user":{"username":"A","name":"River"},"comment":" First  \n  review! ","review":true,"likes":33,"created_at":"2025-07-16","user_stats":{"rating":9}},
                    {"id":14,"user":{"username":"Casey"},"comment":"Hidden [SpOiLeR]blue\nlantern[/spoiler]","spoiler":false},
                    {"id":15,"comment":"   "},{"comment":null}
                ]),
                "X-Pagination-Page-Count: 2\r\nX-Pagination-Page: 1\r\nX-Pagination-Item-Count: 5\r\n",
            ),
            "/movies/tt1234567/comments/likes" if call.path.ends_with("?page=2&limit=100") => (
                200,
                json!([
                    {"id":99,"comment":"Hidden ending","spoiler":true,"user_stats":{"rating":54}}
                ]),
                "X-Pagination-Page: 2\r\nX-Pagination-Page-Count: 2\r\nX-Pagination-Item-Count: 5\r\n",
            ),
            _ => panic!(),
        }
    });
    let mut p = account(&server, Trakt);
    assert!(comments::enabled(&p));
    let t = movie();
    let page = read_comments(&mut p, &t, 1, false).unwrap();
    assert_eq!(
        (page.page, page.pages, page.total, page.items.len()),
        (1, 2, 5, 2)
    );
    let first = &page.items[0];
    assert!(first.review && !first.spoiler);
    assert_eq!(
        (
            first.author.as_str(),
            first.text.as_str(),
            first.likes,
            first.rating
        ),
        ("River", "First review!", 33, Some(9))
    );
    assert!(page.items[1].spoiler && page.items[1].author == "Casey");
    assert_eq!(page.items[1].text, "Hidden blue lantern");
    assert!(read_comments(&mut p, &t, 1, false).unwrap() == page);
    let second = read_comments(&mut p, &t, 2, false).unwrap();
    assert!(second.items[0].spoiler && second.items[0].rating.is_none());
    assert_eq!(second.items[0].author, "Trakt user");
    assert!(!serde_json::to_string(&p).unwrap().contains("blue lantern"));
    let replacement = serde_json::from_value::<Profile>(serde_json::to_value(&p).unwrap()).unwrap();
    assert!(read_comments(&mut p, &t, 1, true).unwrap() == page);
    let mut replacement = replacement;
    assert!(read_comments(&mut replacement, &t, 1, false).unwrap() == page);
    let stale = comments::Job::new(&p, &t, 1, false)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    assert!(stale.apply(&mut replacement, &t).is_err());
    comments::set_enabled(&mut p, false).unwrap();
    assert!(!comments::enabled(&p) && read_comments(&mut p, &t, 1, false).is_err());
    comments::set_enabled(&mut p, true).unwrap();
    assert!(read_comments(&mut p, &t, 1, false).unwrap() == page);
    assert_eq!(server.finish(), 10);
}
#[test]
fn comments_fail_closed_on_conflicting_ids_page_identity_and_revoked_access() {
    let mut server = Server::new(|call| match call.route() {
        "/users/settings" => identity(),
        "/search/tmdb/42" => ok(json!([
            {"type":"show","show":{"ids":{"tmdb":42,"trakt":2}}},
            {"type":"show","show":{"ids":{"tmdb":42,"trakt":3}}}
        ])),
        "/search/tmdb/91" => {
            ok(json!([{"type":"movie","movie":{"ids":{"tmdb":91,"imdb":"tt1234567"}}}]))
        }
        "/movies/tt1234567/comments/likes" => (200, json!([]), "X-Pagination-Page: 3\r\n"),
        _ => panic!(),
    });
    let mut p = account(&server, Trakt);
    let mut t = episode();
    t.id = "tmdb:42".into();
    assert!(read_comments(&mut p, &t, 1, false).is_err());
    t.id = "tmdb:91".into();
    t.kind = "movie".into();
    assert!(read_comments(&mut p, &t, 1, false).is_err());
    t.external_ids.push("tmdb:88".into());
    assert!(!comments::eligible(&p, &t));
    let mut other = movie();
    other.external_ids.push("tt1234568".into());
    assert!(!comments::eligible(&p, &other));
    other = movie();
    other.provider = "local".into();
    assert!(!comments::eligible(&p, &other));
    p.locked = true;
    assert!(!comments::eligible(&p, &movie()));
    p.locked = false;
    let delayed = comments::Job::new(&p, &movie(), 1, false).unwrap();
    p.tracking.disconnect(Trakt).unwrap();
    assert!(
        delayed
            .run(&net::client(3), &AtomicBool::new(true))
            .unwrap()
            .apply(&mut p, &movie())
            .is_err()
    );
    assert!(comments::set_enabled(&mut p, true).is_err());
    assert_eq!(server.finish(), 7);
}
#[test]
fn comments_transient_error_and_private_echo_never_poison_retry_cache() {
    let mut n = 0;
    let mut server = Server::new(move |call| match call.route() {
        "/users/settings" => identity(),
        "/shows/tt2222222/comments/likes" => {
            n += 1;
            match n {
                1 => err(503),
                2 => ok(json!([{"id":2,"comment":"unit-access"}])),
                3 => ok(json!([{"id":2,"comment":"A"},{"id":2,"comment":"B"}])),
                4 => err(404),
                _ => ok(json!([{"id":9,"comment":"Recovered"}])),
            }
        }
        _ => panic!(),
    });
    let mut p = account(&server, Trakt);
    let t = episode();
    assert!(
        comments::Job::new(&p, &t, 1, false)
            .unwrap()
            .run(&net::client(3), &AtomicBool::new(false))
            .is_err()
    );
    for _ in 0..3 {
        let error = read_comments(&mut p, &t, 1, false).err().unwrap();
        assert!(!error.contains("unit-access") && !error.contains("private-diagnostic"));
    }
    assert_eq!(read_comments(&mut p, &t, 1, false).unwrap().items.len(), 0);
    assert_eq!(
        read_comments(&mut p, &t, 1, true).unwrap().items[0].text,
        "Recovered"
    );
    let stale = comments::Job::new(&p, &t, 1, false)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    assert!(stale.apply(&mut p, &movie()).is_err());
    assert_eq!(server.finish(), 10);
}

#[test]
fn import_preserves_only_viewers_comments_and_account_scoped_list_choices() {
    let mut legacy = crate::storage::Legacy::new();
    legacy
        .entry("nuvio_trakt_comments".into())
        .or_default()
        .insert("trakt_comments_enabled_2".into(), "false".into());
    legacy.entry("nuvio_mdblist_sync".into()).or_default().insert("mdblist_sync_snapshot_2".into(),json!({
        "accountId":4,"library":{"hiddenListKeys":["mdblist:watchlist","mdblist:list:23","mdblist:dynamic:28","mdblist:liked:29","mdblist:external:30","unknown","mdblist:external:-1"],
        "itemsByList":{"mdblist:list:23":[{"title":"Private"}]}}}).to_string());
    legacy
        .entry("nuvio_trakt_settings".into())
        .or_default()
        .insert(
            "pending_watch_progress_source_2".into(),
            json!({
        "profileId":2,"accountId":"legacy-account","source":"SIMKL"})
            .to_string(),
        );
    let server = Server::new(|_| panic!());
    let mut a = account(&server, MdbList);
    a.slot = 2;
    migrate(&mut a, &legacy).unwrap();
    assert_eq!(a.settings[comments::ENABLED], "false");
    assert_eq!(a.tracking.progress, None);
    assert!(!serde_json::to_string(&a).unwrap().contains("Private"));
    let plan =
        |p: &Profile| lists::Plan::new(&p.tracking, MdbList, &p.tracking.accounts[&MdbList]).hidden;
    assert!(plan(&a).is_empty()); // fixtures never inherit real provider state
    let login = &mut a.tracking.accounts.get_mut(&MdbList).unwrap().login;
    login.fixture = None;
    let keys = plan(&a);
    assert_eq!(keys.len(), 4);
    assert!(keys.contains("mdblist:list:23") && !keys.contains("mdblist:watchlist"));
    a.tracking.accounts.get_mut(&MdbList).unwrap().login.subject = "5".into();
    assert!(plan(&a).is_empty());
    let mut b = account(&server, MdbList);
    migrate(&mut b, &legacy).unwrap();
    assert!(b.tracking.hidden.is_empty() && !b.settings.contains_key(comments::ENABLED));
}

fn mdb_server(mode: Arc<AtomicUsize>, counts: Arc<AtomicUsize>) -> Server {
    Server::new(move |call| {
        assert_eq!(call.method, "GET");
        assert_eq!(call.headers["authorization"], "Bearer unit-access");
        assert!(!call.headers.contains_key("trakt-api-key"));
        let mode = mode.load(Ordering::Acquire);
        match call.route() {
            "/user" => ok(json!({"user_id":4})),
            "/lists/user" if mode == 4 => ok(
                json!([{"type":"static","id":23,"name":"A"},{"type":"dynamic","id":23,"name":"B"}]),
            ),
            "/lists/user" => ok(json!([
                {"type":"static","id":23,"user_id":4,"name":"Personal"},
                {"dynamic":true,"ids":[28],"name":"Dynamic"},
                {"type":"static","id":81,"user_id":99,"name":"Other viewer"}
            ])),
            "/watchlist/items" if mode == 2 => {
                panic!("Revealing an unrelated list must not refetch Watchlist")
            }
            "/watchlist/items" => {
                ok(json!([{"mediatype":"movie","imdb":"tt0000091","title":"Shared"}]))
            }
            "/lists/23/items" => {
                counts.fetch_add(1, Ordering::AcqRel);
                if mode == 1 {
                    return err(503);
                }
                let name = if mode == 2 { "Fresh" } else { "Before" };
                ok(
                    json!([{"mediatype":"movie","imdb":"tt0000092","title":name},
                    {"mediatype":"movie","imdb":"tt0000091","title":"Shared"},
                    {"mediatype":"movie","imdb":"tt0000093","title":"History"}]),
                )
            }
            "/lists/28/items" => {
                ok(json!({"items":[{"mediatype":"movie","id":928,"title":"Dynamic"}]}))
            }
            "/external/lists/user" if mode == 3 => err(503),
            "/external/lists/user" => ok(json!([{"id":9,"name":"External"}])),
            "/external/lists/9/items" => ok(json!({"movies":[{"id":99,"title":"Festival"}]})),
            "/lists/liked" if call.path.ends_with("offset=0") => ok(
                json!({"lists":[{"id":5,"name":"Liked","user_id":7}],"pagination":{"offset":0,"limit":1,"total":2}}),
            ),
            "/lists/liked" if call.path.ends_with("offset=1") => {
                ok(json!({"lists":[{"id":6,"name":"Own","user_id":4}]}))
            }
            "/lists/5/items" => ok(json!([])),
            "/sync/watched" => ok(
                json!({"movies":[{"movie":{"ids":{"imdb":"tt0000093"},"title":"History"},"watched_at":1700000000}]}),
            ),
            "/sync/playback" => ok(json!([])),
            _ => panic!("{}", call.route()),
        }
    })
}
#[test]
fn mdb_visibility_removes_private_rows_skips_fetch_preserves_history_and_refetches_atomically() {
    let mode = Arc::new(AtomicUsize::new(0));
    let hits = Arc::new(AtomicUsize::new(0));
    let server = mdb_server(mode.clone(), hits.clone());
    let mut p = account(&server, MdbList);
    let sync = |p: &mut Profile| server.apply(Job::sync(p, MdbList).unwrap(), p);
    assert!(matches!(sync(&mut p), Outcome::Synced { .. }));
    assert_eq!(hits.load(Ordering::Acquire), 1);
    assert_eq!(lists::options(&p).len(), 4);
    assert!(lists::options(&p).iter().all(|v| v.visible));
    for key in ["dynamic-28", "external-9", "liked-5"] {
        assert!(!lists::writable(key));
        assert!(
            p.tracking
                .enqueue(MdbList, &movie(), None, Action::List(key.into(), true))
                .is_err()
        );
    }
    assert_eq!(p.tracking.pending(MdbList), 0);
    let key = "mdblist:list:23";
    assert!(lists::hide(&mut p, "mdblist:watchlist").is_err());
    assert!(lists::hide(&mut p, "mdblist:list:81").is_err());
    let busy = Job::sync(&p, MdbList).unwrap();
    assert!(lists::hide(&mut p, key).is_err());
    drop(busy);
    lists::hide(&mut p, key).unwrap();
    let before = p.clone();
    lists::hide(&mut p, key).unwrap();
    assert!(p == before);
    let snap = p.tracking.snapshot(MdbList).unwrap();
    assert!(!snap.lists.iter().any(|l| l.id == "23"));
    assert!(!snap.titles.iter().any(|t| t.name == "Before"));
    assert!(snap.titles.iter().any(|t| t.name == "Shared"));
    assert!(snap.titles.iter().any(|t| t.name == "History"));
    assert_eq!(snap.progress.len(), 1);
    p.tracking.library = Some(MdbList);
    project(&mut p, MdbList).unwrap();
    assert!(!p.saved.contains("movie:tt0000092"));
    assert!(p.saved.contains("movie:tt0000091"));
    p = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(matches!(sync(&mut p), Outcome::Synced { .. }));
    assert_eq!(hits.load(Ordering::Acquire), 1);
    assert!(
        lists::options(&p)
            .iter()
            .any(|v| !v.visible && v.key == key)
    );
    mode.store(1, Ordering::Release);
    let prior = p.tracking.snapshot(MdbList).unwrap().clone();
    assert!(matches!(
        server.apply(Job::show_list(&p, key).unwrap(), &mut p),
        Outcome::Failed(_)
    ));
    assert!(p.tracking.snapshot(MdbList).unwrap() == &prior);
    mode.store(2, Ordering::Release);
    assert!(matches!(
        server.apply(Job::show_list(&p, key).unwrap(), &mut p),
        Outcome::Synced { .. }
    ));
    assert!(
        p.tracking
            .snapshot(MdbList)
            .unwrap()
            .titles
            .iter()
            .any(|t| t.name == "Fresh")
    );
    assert!(lists::options(&p).iter().all(|v| v.visible));
    assert_eq!(hits.load(Ordering::Acquire), 3);
    assert_eq!(
        p.tracking.snapshot(MdbList).unwrap().synced_ms,
        prior.synced_ms
    );
    assert!(Job::show_list(&p, key).is_err());
    mode.store(3, Ordering::Release);
    assert!(matches!(sync(&mut p), Outcome::Synced { .. }));
    let feed = p.tracking.snapshot(MdbList).unwrap();
    assert!(feed.lists_incomplete && feed.titles.iter().any(|t| t.name == "Festival"));
    mode.store(4, Ordering::Release);
    let prior = feed.clone();
    assert!(matches!(sync(&mut p), Outcome::Failed(_)));
    assert!(p.tracking.snapshot(MdbList).unwrap() == &prior);
    p.tracking.disconnect(MdbList).unwrap();
    assert!(lists::options(&p).is_empty());
    assert!(lists::hide(&mut p, key).is_err() && Job::show_list(&p, key).is_err());
}
#[test]
fn mdb_delayed_reveal_cannot_cross_viewers_or_switch_accounts() {
    let mode = Arc::new(AtomicUsize::new(0));
    let server = mdb_server(mode.clone(), Arc::new(AtomicUsize::new(0)));
    let mut p = account(&server, MdbList);
    assert!(matches!(
        server.apply(Job::sync(&p, MdbList).unwrap(), &mut p),
        Outcome::Synced { .. }
    ));
    let key = "mdblist:external:9";
    lists::hide(&mut p, key).unwrap();
    mode.store(3, Ordering::Release);
    assert!(matches!(
        server.apply(Job::show_list(&p, key).unwrap(), &mut p),
        Outcome::Failed(_)
    ));
    mode.store(0, Ordering::Release);
    let reply = server.run(Job::show_list(&p, key).unwrap()).unwrap();
    let mut other = account(&server, MdbList);
    assert!(reply.apply(&mut other).is_err());
    assert!(other.tracking.snapshot(MdbList).is_none());
    assert!(
        lists::options(&p)
            .iter()
            .any(|r| r.key == key && !r.visible)
    );
    let reply = server.run(Job::show_list(&p, key).unwrap()).unwrap();
    p.tracking.disconnect(MdbList).unwrap();
    assert!(reply.apply(&mut p).is_err());
}

fn kinno(server: &Server) -> Profile {
    let mut p = Profile::new(2, "Kinno");
    p.account=Some(serde_json::from_value(json!({
        "base":server.base,"user":"subject","client":"review","device":"local","access":"unit-access","expires":now()+600_000
    })).unwrap());
    assert!(Replica::enable(&mut p).is_err());
    p.identity.managed = true;
    p.identity.owner = "subject".into();
    p.identity.server = server.base.clone();
    p.identity.remote_index = Some(2);
    p.identity.remote_id = "server-viewer".into();
    p.admitted = true;
    Replica::enable(&mut p).unwrap();
    p
}
fn identity_read(call: &Call) -> Option<Answer> {
    assert_eq!(call.headers["authorization"], "Bearer unit-access");
    assert_eq!(call.headers["apikey"], "review");
    match call.route() {
        "/auth/v1/user" => {
            assert_eq!(call.method, "GET");
            Some(ok(json!({"id":"subject","email":"synthetic@example.test"})))
        }
        "/rest/v1/rpc/sync_pull_profiles" => {
            assert_eq!(call.method, "POST");
            assert_eq!(call.json(), json!({}));
            Some(ok(
                json!([{"id":"server-viewer","user_id":"subject","profile_index":2,"name":"Kinno","pin_enabled":false}]),
            ))
        }
        _ => None,
    }
}
fn refresh(p: &mut Profile) -> Result<usize> {
    history::Job::new(p)?
        .run(&net::client(3), &AtomicBool::new(true))?
        .apply(p)
}
fn rpc(id: &str, position: u64, when: u64) -> Value {
    json!({"profile_id":2,"user_id":"subject","content_id":id,"content_type":"movie","title":"Movie",
           "progress_key":id,"duration":600000,"position":position,"last_watched":when})
}
#[test]
fn kinno_history_reads_only_two_history_methods_and_protects_local_pending_and_newer_positions() {
    let mut server = Server::new(move |call| {
        if let Some(answer) = identity_read(&call) {
            return answer;
        }
        assert_eq!(call.method, "POST");
        assert_eq!(call.headers["authorization"], "Bearer unit-access");
        assert_eq!(call.headers["apikey"], "review");
        assert_eq!(call.json()["p_profile_id"], 2);
        assert!(!call.headers.contains_key("trakt-api-key"));
        match call.route() {
            "/rest/v1/rpc/sync_pull_watch_progress" => ok(json!([
                rpc("tt0011111", 120000, 101),
                rpc("tt0011112", 120000, 101),
                rpc("tt0011113", 330000, 101),
                rpc("tt0011114", 330000, 101),
                rpc("tt0011115", 120000, 101)
            ])),
            "/rest/v1/rpc/sync_pull_watched_items" => ok(json!([
                {"profile_id":2,"user_id":"subject","content_id":"tt0011114","content_type":"movie","title":"Marked","watched_at":102},
                {"profile_id":2,"user_id":"subject","content_id":"tt0011115","content_type":"movie","title":"Unmarked","watched_at":100}
            ])),
            _ => panic!("Unexpected RPC"),
        }
    });
    let mut p = kinno(&server);
    let key = |i: u32| format!("movie:tt001111{i}|tt001111{i}");
    for i in [1, 2, 3, 6] {
        p.progress.insert(
            key(i),
            Progress {
                updated_ms: if i == 1 { 200 } else { 50 },
                position_ms: 10,
                ..Default::default()
            },
        );
    }
    p.pending.insert(key(2));
    p.replica.external.insert(key(3));
    p.saved.insert("movie:untouched".into());
    let saved = p.saved.clone();
    p.replica.collections = vec![json!({"name":"unchanged"})];
    let pending = p.pending.clone();
    assert_eq!(refresh(&mut p).unwrap(), 2);
    assert_eq!(p.progress.len(), 6);
    for i in [1, 2, 3, 6] {
        assert_eq!(p.progress[&key(i)].position_ms, 10)
    }
    assert_eq!(p.conflicts[&key(2)].position_ms, 120000);
    assert!(p.progress[&key(4)].completed);
    assert_eq!(p.progress[&key(4)].position_ms, 600000);
    assert!(!p.progress[&key(5)].completed);
    assert_eq!(p.progress[&key(5)].position_ms, 120000);
    assert_eq!(p.saved, saved);
    assert_eq!(p.pending, pending);
    assert_eq!(p.replica.collections[0]["name"], "unchanged");
    assert_eq!(refresh(&mut p).unwrap(), 0);
    assert_eq!(server.finish(), 12); // Account and viewer confirmed before and after each read.
}
#[test]
fn kinno_history_rejects_faulty_rows_before_merge_and_stale_account_replies() {
    let mut n = 0;
    let mut server = Server::new(move |call| {
        if let Some(answer) = identity_read(&call) {
            return answer;
        }
        match call.route() {
            "/rest/v1/rpc/sync_pull_watch_progress" => {
                n += 1;
                let mut second = rpc("tt1234000", 23000, 153);
                match n {
                    1 => second["profile_id"] = json!(3),
                    2 => second["progress_key"] = json!("tt1234567"),
                    3 => second["position"] = json!(900000),
                    _ => {}
                }
                ok(json!([rpc("tt1234567", 2500, 111), second]))
            }
            "/rest/v1/rpc/sync_pull_watched_items" if n == 4 => err(503),
            "/rest/v1/rpc/sync_pull_watched_items" => ok(json!([])),
            _ => panic!(),
        }
    });
    let mut p = kinno(&server);
    let initial = p.clone();
    for _ in 0..4 {
        assert!(refresh(&mut p).is_err());
        assert!(p == initial);
    }
    let reply = history::Job::new(&p)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    p.account.as_mut().unwrap().user = "other".into();
    assert!(reply.apply(&mut p).is_err());
    p = initial;
    let reply = history::Job::new(&p)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    p.tracking.progress = Some(Trakt);
    assert!(reply.apply(&mut p).is_err());
    assert_eq!(refresh(&mut p).unwrap(), 2); // independent, explicitly enabled Kinno session
    assert_eq!(p.tracking.progress, Some(Trakt));
    assert!(p.tracking.effective_progress().is_none());
    p.replica.enabled = false;
    assert!(history::Job::new(&p).is_err());
    p.account = None;
    assert!(history::Job::new(&p).is_err());
    assert_eq!(server.finish(), 33); // 13 history reads and 10 paired identity checks.
}

#[test]
fn all_active_providers_refresh_history_without_populating_or_committing_library_data() {
    use sha2::{Digest, Sha256};
    for provider in Provider::ALL {
        let server = Server::new(move |call| {
            assert_eq!(call.headers["authorization"], "Bearer unit-access");
            assert_eq!(
                call.headers.contains_key("trakt-api-key"),
                provider == Trakt
            );
            assert_eq!(
                call.headers.contains_key("wetrakr-api-key"),
                provider == WeTrakr
            );
            if provider != AniList && !(provider == Simkl && call.route() == "/users/settings") {
                assert_eq!(call.method, "GET");
            }
            match (provider, call.route()) {
                (Trakt, "/users/settings") => identity(),
                (Trakt, "/sync/last_activities") => err(404),
                (Trakt, "/sync/history/movies") => ok(
                    json!([{"movie":{"ids":{"imdb":"tt1234567"},"title":"Title"},"watched_at":1700000000}]),
                ),
                (
                    Trakt,
                    "/sync/history/episodes" | "/sync/playback/episodes" | "/sync/playback/movies",
                ) => ok(json!([])),
                (MdbList, "/user") => ok(json!({"user_id":4})),
                (MdbList, "/sync/watched") => ok(
                    json!({"movies":[{"movie":{"ids":{"imdb":"tt1234567"}},"watched_at":1700000000}]}),
                ),
                (MdbList | Simkl, "/sync/playback") => ok(json!([])),
                (Simkl, "/users/settings") => {
                    assert_eq!(call.json(), json!({}));
                    ok(json!({"account":{"id":4},"user":{"name":"Viewer"}}))
                }
                (Simkl, "/sync/all-items") => ok(json!({"movies":[
                    {"movie":{"title":"Title","ids":{"imdb":"tt1234567"}},"status":"completed","last_watched_at":"2024-01-01T00:00:00Z"},
                    {"movie":{"title":"No history","ids":{"imdb":"tt9999999"}},"status":"plantowatch"}
                ]})),
                (WeTrakr, "/account/settings") => ok(json!({"info":{"id":4}})),
                (WeTrakr, "/sync/tracking/watched/movies") => {
                    ok(json!([{"ids":{"imdb":"tt1234567"},"tracked_at":"2023-01-01T00:00:00Z"}]))
                }
                (
                    WeTrakr,
                    "/sync/tracking/watched/episodes"
                    | "/sync/tracking/playing/movies"
                    | "/sync/tracking/playing/episodes",
                ) => ok(json!([])),
                (AniList, "/") => {
                    let body = call.json();
                    let query = body["query"].as_str().unwrap();
                    assert!(query.starts_with("query"));
                    if query.contains("Viewer") {
                        return ok(json!({"data":{"Viewer":{"id":4}}}));
                    }
                    ok(
                        json!({"data":{"Page":{"pageInfo":{"hasNextPage":false},"mediaList":[
                            {"status":"CURRENT","progress":4,"updatedAt":1700000000,"media":{"id":29,"title":{"romaji":"Title"},"format":"TV","duration":45}}
                        ]}}}),
                    )
                }
                (PublicMetaDb, "/api/external/lists") => ok(json!([])),
                (PublicMetaDb, "/api/external/watched") => ok(
                    json!({"watched_history":[{"imdb":"tt1234567","media_type":"movie","updated_at":1700000000}]}),
                ),
                (PublicMetaDb, "/api/external/resume") => ok(json!([])),
                _ => panic!("Unexpected {:?} read", provider),
            }
        });
        let mut p = account(&server, provider);
        if provider == PublicMetaDb {
            p.tracking
                .accounts
                .get_mut(&provider)
                .unwrap()
                .login
                .subject = format!("{:x}", Sha256::digest("unit-access"))
        }
        p.tracking.progress = Some(provider);
        p.tracking.library = Some(provider);
        let saved = p.saved.clone();
        assert_eq!(refresh(&mut p).unwrap(), 1, "{provider:?}");
        assert_eq!(p.progress.len(), 1);
        assert!(p.progress.values().next().unwrap().completed);
        assert_eq!(p.replica.external.len(), 1);
        assert_eq!(p.titles.len(), 1);
        assert_eq!(p.saved, saved);
        assert_eq!(p.tracking.pending(provider), 0);
        assert!(p.tracking.snapshot(provider).is_none());
    }
}
#[test]
fn provider_history_fails_atomically_and_retries_without_overwriting_newer_progress() {
    let mut round = 0;
    let mut server = Server::new(move |call| match call.route() {
        "/users/settings" => {
            round += 1;
            identity()
        }
        "/sync/history/movies" => {
            ok(json!([{"movie":{"ids":{"imdb":"tt1234567"}},"watched_at":1700000000}]))
        }
        "/sync/history/episodes" if round == 1 => err(503),
        "/sync/last_activities" => err(405),
        "/sync/history/episodes" | "/sync/playback/episodes" | "/sync/playback/movies" => {
            ok(json!([]))
        }
        _ => panic!(),
    });
    let mut p = account(&server, Trakt);
    p.tracking.progress = Some(Trakt);
    assert!(refresh(&mut p).is_err());
    assert!(p.progress.is_empty() && p.titles.is_empty());
    assert_eq!(refresh(&mut p).unwrap(), 1);
    let key = "movie:tt1234567|tt1234567";
    p.progress.insert(
        key.into(),
        Progress {
            updated_ms: 1_800_000_000_000,
            position_ms: 2345,
            ..Default::default()
        },
    );
    assert_eq!(refresh(&mut p).unwrap(), 0);
    assert_eq!(p.progress[key].position_ms, 2345);
    p.progress.get_mut(key).unwrap().updated_ms = 120;
    p.pending.insert(key.into());
    assert_eq!(refresh(&mut p).unwrap(), 0);
    assert!(p.pending.contains(key) && p.conflicts[key].completed);
    assert_eq!(p.progress[key].position_ms, 2345);
    let stale = history::Job::new(&p)
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    p.tracking.progress = Some(MdbList);
    assert!(stale.apply(&mut p).is_err());
    assert_eq!(server.finish(), 28);
}
#[test]
fn conflicting_local_aliases_stop_provider_history_without_any_partial_insert() {
    let server = Server::new(move |call| match call.route() {
        "/sync/last_activities" => err(404),
        "/users/settings" => identity(),
        "/sync/history/movies" => ok(json!([
            {"movie":{"ids":{"tmdb":1}},"watched_at":1700000000},
            {"movie":{"ids":{"imdb":"tt1234567","tmdb":77}},"watched_at":1700000000}
        ])),
        "/sync/history/episodes" | "/sync/playback/episodes" | "/sync/playback/movies" => {
            ok(json!([]))
        }
        _ => panic!(),
    });
    let mut p = account(&server, Trakt);
    p.tracking.progress = Some(Trakt);
    p.titles.push(movie());
    let mut duplicate = movie();
    duplicate.id = "tmdb:77".into();
    p.titles.push(duplicate);
    let initial = p.titles.clone();
    assert!(refresh(&mut p).is_err());
    assert!(p.progress.is_empty() && p.titles == initial);
}
#[test]
fn delayed_cancel_stops_each_read_pipeline_and_releases_the_provider_lease() {
    for kind in ["comments", "tracker", "kinno", "list"] {
        let alive = Arc::new(AtomicBool::new(true));
        let cancelled = alive.clone();
        let mut server = Server::new(move |call| {
            cancelled.store(false, Ordering::Release);
            thread::sleep(Duration::from_millis(10));
            match call.route() {
                "/users/settings" => identity(),
                "/user" => ok(json!({"user_id":4})),
                "/auth/v1/user" => identity_read(&call).unwrap(),
                _ => panic!("unexpected secondary request"),
            }
        });
        let mut p = match kind {
            "kinno" => kinno(&server),
            "list" => account(&server, MdbList),
            _ => account(&server, Trakt),
        };
        let agent = net::client(2);
        match kind {
            "comments" => assert!(
                comments::Job::new(&p, &movie(), 1, false)
                    .unwrap()
                    .run(&agent, &alive)
                    .is_err()
            ),
            "list" => assert!(Job::sync(&p, MdbList).unwrap().run(&agent, &alive).is_err()),
            _ => {
                if kind == "tracker" {
                    p.tracking.progress = Some(Trakt)
                }
                assert!(history::Job::new(&p).unwrap().run(&agent, &alive).is_err())
            }
        }
        assert!(p.progress.is_empty() && p.tracking.lifetime.0.lock().unwrap().is_empty());
        assert_eq!(server.finish(), 1);
    }
}

#[test]
fn disconnected_preferences_never_authorize_a_replacement_account() {
    let id = Arc::new(AtomicUsize::new(4));
    let current = id.clone();
    let mut server = Server::new(move |call| match call.route() {
        "/sync/last_activities" => err(404),
        "/users/settings" => ok(
            json!({"user":{"ids":{"trakt":current.load(Ordering::Acquire)},"username":"Same display"}}),
        ),
        "/sync/history/movies"
        | "/sync/history/episodes"
        | "/sync/playback/episodes"
        | "/sync/playback/movies" => ok(json!([])),
        _ => panic!("Unexpected remote change"),
    });
    let mut p = account(&server, Trakt);
    p.tracking.select_library(Some(Trakt)).unwrap();
    p.tracking.select_progress(Some(Trakt)).unwrap();
    let original = p.tracking.accounts[&Trakt].login.clone();
    p.tracking.accounts.get_mut(&Trakt).unwrap().snapshot =
        Some(ArcSnapshot(Arc::new(Snapshot::default())));
    p.tracking.disconnect(Trakt).unwrap();
    p = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    assert_eq!(p.tracking.library, Some(Trakt));
    assert_eq!(p.tracking.progress, Some(Trakt));
    assert_eq!(p.tracking.effective_progress(), None);
    assert_eq!(p.tracking.effective_library(), None);
    assert!(!serde_json::to_string(&p).unwrap().contains("unit-access"));
    assert!(p.tracking.snapshot(Trakt).is_none() && p.tracking.name(Trakt).is_none());
    assert!(history::Job::new(&p).is_err() && p.tracking.select_progress(Some(Trakt)).is_err());
    // Simulate the worker phase after a new token was obtained. The real
    // identity endpoint must still verify the account before publishing it.
    let reconnect = |p: &mut Profile| {
        let scope = Scope::new(p, Trakt).unwrap();
        let lease = scope.acquire().unwrap();
        let login = Login {
            subject: String::new(),
            ..original.clone()
        };
        assert!(matches!(
            server.apply(
                Job {
                    scope,
                    lease,
                    request: Request::Restore,
                    login
                },
                p
            ),
            Outcome::Connected
        ));
    };
    reconnect(&mut p);
    assert_eq!(p.tracking.effective_progress(), Some(Trakt));
    assert_eq!(p.tracking.effective_library(), Some(Trakt));
    assert_eq!(refresh(&mut p).unwrap(), 0);
    p.tracking
        .enqueue(Trakt, &movie(), None, Action::Watchlist(true))
        .unwrap();
    assert!(p.tracking.disconnect(Trakt).is_err());
    p.tracking.resolve(Trakt, false).unwrap();
    p.tracking.disconnect(Trakt).unwrap();
    id.store(5, Ordering::Release);
    reconnect(&mut p);
    assert!(p.tracking.connected(Trakt));
    assert!(p.tracking.snapshot(Trakt).is_none() && p.tracking.pending(Trakt) == 0);
    assert_eq!(p.tracking.library, Some(Trakt));
    assert_eq!(p.tracking.effective_library(), None);
    assert_eq!(p.tracking.effective_progress(), None);
    assert!(history::Job::new(&p).is_err());
    for action in [
        Action::Watchlist(true),
        Action::Watched(true),
        Action::Scrobble(Phase::Start, 20.),
    ] {
        assert!(p.tracking.enqueue(Trakt, &movie(), None, action).is_err());
    }
    p.tracking.select_library(Some(Trakt)).unwrap();
    assert_eq!(p.tracking.effective_library(), Some(Trakt));
    assert_eq!(p.tracking.effective_progress(), None);
    assert!(
        p.tracking
            .enqueue(Trakt, &movie(), None, Action::Watched(true))
            .is_err()
    );
    p.tracking.select_progress(Some(Trakt)).unwrap();
    assert_eq!(p.tracking.effective_progress(), Some(Trakt));
    assert_eq!(refresh(&mut p).unwrap(), 0);
    p.tracking
        .enqueue(Trakt, &movie(), None, Action::Watched(true))
        .unwrap();
    assert_eq!(p.tracking.pending(Trakt), 1);
    assert_eq!(server.finish(), 14);
}
#[test]
fn kinno_fallback_requires_independent_account_and_profile_consent() {
    let server = Server::new(|_| panic!("unexpected RPC"));
    let mut p = kinno(&server);
    p.tracking.progress = Some(MdbList);
    p.replica.enabled = false;
    assert!(history::Job::new(&p).is_err());
    p.replica.enabled = true;
    p.locked = true;
    p.admitted = false;
    assert!(history::Job::new(&p).is_err());
    p.locked = false;
    assert!(history::Job::new(&p).is_err());
    p.admitted = true;
    p.identity.managed = true;
    p.identity.owner = "another".into();
    p.identity.server = server.base.clone();
    assert!(history::Job::new(&p).is_err());
    p.identity.owner = "subject".into();
    assert!(history::Job::new(&p).is_ok());
    assert!(
        p.tracking
            .enqueue(MdbList, &movie(), None, Action::Watched(true))
            .is_err()
    );
    assert!(p.pending.is_empty());
}

#[test]
fn imported_settings_and_hidden_rows_survive_restart_and_reject_locked_updates() {
    use std::fs::{self, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("copied");
    let root = temp.path().join("private");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("nuvio_profiles.properties"),br#"profiles={"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"One"},{"profile_index":2,"name":"Two"}],"rememberLastProfileEnabled":true}"#).unwrap();
    fs::write(
        old.join("nuvio_trakt_comments.properties"),
        b"trakt_comments_enabled_1=false\ntrakt_comments_enabled_2=true\n",
    )
    .unwrap();
    fs::write(old.join("nuvio_mdblist_sync.properties"),br#"mdblist_sync_snapshot_2={"accountId":6,"library":{"hiddenListKeys":["mdblist:list:4"]}}"#).unwrap();
    let mut store = Store::open(&root).unwrap();
    store.import(&old).unwrap();
    assert_eq!(store.data().active().settings[comments::ENABLED], "false");
    assert!(store.data().active().tracking.hidden.is_empty());
    let server = mdb_server(Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut local = account(&server, MdbList);
    assert!(matches!(
        server.apply(Job::sync(&local, MdbList).unwrap(), &mut local),
        Outcome::Synced { .. }
    ));
    store
        .edit(move |d| {
            d.active_mut().tracking = local.tracking;
            Ok(())
        })
        .unwrap();
    let path = root.join("kinno.state");
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"dpapi:v1:") && !bytes.windows(11).any(|w| w == b"unit-access"));
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let hide = |d: &mut crate::model::Data| lists::hide(d.active_mut(), "mdblist:list:23");
    assert!(store.edit(hide).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(
        lists::options(store.data().active())
            .iter()
            .all(|v| v.visible)
    );
    drop(lock);
    store.edit(hide).unwrap();
    drop(store);
    let mut store = Store::open(&root).unwrap();
    assert!(
        lists::options(store.data().active())
            .iter()
            .any(|v| v.key == "mdblist:list:23" && !v.visible)
    );
    store.edit(|d| d.switch(2)).unwrap();
    let p = store.data().active();
    assert_eq!(p.settings[comments::ENABLED], "true");
    assert_eq!(p.tracking.hidden.len(), 1);
    assert!(!comments::enabled(p) && lists::options(p).is_empty());
    assert_eq!(
        fs::read(old.join("nuvio_trakt_comments.properties")).unwrap(),
        b"trakt_comments_enabled_1=false\ntrakt_comments_enabled_2=true\n"
    );
}
