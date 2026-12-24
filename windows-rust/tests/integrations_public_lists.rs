//! Public collection contracts on synthetic, loopback-only Trakt endpoints.
use kinno_windows::{
    integrations::{
        Provider::Trakt,
        public_lists::{Client, Order, PAGE, query_id},
    },
    model::Profile,
    net, sets,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn profile(endpoint: &str) -> Profile {
    let mut p = Profile::new(1, "Viewer");
    p.tracking = serde_json::from_value(json!({"accounts":{"trakt":{"login":{
        "client":"unit-app","subject":"17","access":"fixture-private","refresh":"fixture-renew",
        "secret":"fixture-secret","fixture":endpoint
    }}}}))
    .unwrap();
    p
}

struct Reply {
    status: u16,
    payload: Value,
    headers: &'static str,
    cancel: Option<Arc<AtomicBool>>,
}
fn response(payload: Value) -> Reply {
    Reply {
        status: 200,
        payload,
        headers: "",
        cancel: None,
    }
}
const PAGE_1: &str = "X-Pagination-Page: 1\r\nX-Pagination-Page-Count: 2\r\n";
const PAGE_2: &str = "X-Pagination-Page: 2\r\nX-Pagination-Page-Count: 2\r\n";
fn page(payload: Value, headers: &'static str) -> Reply {
    Reply {
        headers,
        ..response(payload)
    }
}
fn serve(replies: Vec<Reply>) -> (Profile, Client, thread::JoinHandle<Vec<String>>) {
    net::isolate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let p = profile(&format!("http://{}", listener.local_addr().unwrap()));
    let client = Client::from_profile(&p).unwrap();
    let worker = thread::spawn(move || {
        let mut paths = Vec::new();
        for reply in replies {
            let until = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(Instant::now() < until, "Expected a loopback request");
                thread::sleep(Duration::from_millis(3));
            };
            // Windows can pass the listener's nonblocking mode to the new socket.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut buf = Vec::new();
            while !buf.ends_with(b"\r\n\r\n") {
                let mut chunk = [0; 2048];
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0 && buf.len() < 8192);
                buf.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8(buf).unwrap();
            let lower = request.to_ascii_lowercase();
            for unexpected in [
                "authorization:",
                "cookie:",
                "fixture-private",
                "fixture-renew",
                "fixture-secret",
                "pasted-query",
                "fragment",
                "forwarded-name",
                "viewer/",
            ] {
                assert!(
                    !lower.contains(unexpected),
                    "Unexpected private field in public request"
                )
            }
            assert!(lower.contains("\r\ntrakt-api-key: unit-app\r\n"));
            assert!(lower.contains("\r\ntrakt-api-version: 2\r\n"));
            assert!(request.starts_with("GET /"));
            let path = request.split_ascii_whitespace().nth(1).unwrap();
            assert!(!path.contains("unit-app"));
            paths.push(path.to_owned());
            if let Some(flag) = reply.cancel {
                flag.store(false, Ordering::Release)
            }
            let body = reply.payload.to_string();
            write!(stream,"HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n{}Content-Type: application/json\r\n\r\n{}",reply.status,body.len(),reply.headers,body).unwrap();
        }
        paths
    });
    (p, client, worker)
}

fn source(series: bool) -> Value {
    json!({"provider":"Trakt","traktListId":55,"mediaType":if series{"TV"}else{"MOVIE"},"sortBy":"TITLE","sortHow":"DESC"})
}

#[test]
fn imported_sources_normalize_windows_types_sort_and_signed_ids() {
    for key in [
        "rank",
        "added",
        "title",
        "released",
        "runtime",
        "popularity",
        "percentage",
        "votes",
    ] {
        let row = json!({"provider":"TRAKT","traktListId":"55","mediaType":" Series ","sortBy":key.to_uppercase(),"sortHow":" desc "});
        assert_eq!(query_id(&row), Some(format!("trakt:55:show:{key}:desc")));
    }
    let row = json!({"provider":"trakt","traktListId":55,"sortBy":"not-a-sort","sortHow":"custom"});
    assert_eq!(query_id(&row).as_deref(), Some("trakt:55:movie:rank:asc"));
    for id in [
        json!(-1),
        json!("0"),
        json!(0),
        Value::Null,
        json!(i64::MAX as u64 + 1),
        json!("x"),
        json!("1/?key=2"),
    ] {
        assert!(query_id(&json!({"provider":"trakt","traktListId":id})).is_none());
    }
    for bad in [
        json!({"provider":"addon","traktListId":55}),
        json!({"provider":"trakt","traktListId":55,"mediaType":"podcast"}),
        json!({"provider":"trakt","traktListId":55,"mediaType":[]}),
    ] {
        assert!(query_id(&bad).is_none());
    }
    assert_ne!(query_id(&source(true)), query_id(&source(false)));
}

#[test]
fn disconnected_locked_migrated_or_replaced_profiles_cannot_apply() {
    net::isolate();
    let endpoint = "http://127.0.0.1:1";
    let mut disconnected = Profile::new(1, "Viewer");
    disconnected.tracking = serde_json::from_value(json!({"copied":["trakt"]})).unwrap();
    assert!(Client::from_profile(&disconnected).is_err());
    let mut p = profile(endpoint);
    let c = Client::from_profile(&p).unwrap();
    c.check_profile(&p.clone()).unwrap();
    assert!(c.check_profile(&profile(endpoint)).is_err());
    let mut switched = p.clone();
    switched.slot = 2;
    assert!(c.check_profile(&switched).is_err());
    p.locked = true;
    assert!(Client::from_profile(&p).is_err() && c.check_profile(&p).is_err());
    p.locked = false;
    p.tracking.disconnect(Trakt).unwrap();
    assert!(Client::from_profile(&p).is_err() && c.check_profile(&p).is_err());
    let mut missing = profile(endpoint);
    missing.tracking = serde_json::from_value(json!({"accounts":{"trakt":{"login":{
        "subject":"17","access":"fixture-private","fixture":endpoint
    }}}}))
    .unwrap();
    assert!(Client::from_profile(&missing).is_err());
    assert!(
        Client::new("managed")
            .unwrap()
            .check_profile(&missing)
            .is_err()
    );
}

#[test]
fn direct_links_and_numeric_ids_use_only_the_fixed_endpoint() {
    let list = json!({"ids":{"trakt":55},"name":"Weekend","sort_by":"votes","sort_how":"desc",
        "user":{"username":"viewer"},"images":{"posters":["https://outside.invalid/ignore", "walter-r2.trakt.tv/images/123.jpg"]}});
    let mut replies: Vec<_> = (0..4).map(|_| response(list.clone())).collect();
    replies.extend([
        response(json!({"name":"No id"})),
        response(json!({"ids":{"trakt":57}})),
        response(json!({"privacy":"private","ids":{"trakt":55}})),
        response(json!({})),
    ]);
    let (_, c, worker) = serve(replies);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    for bad in [
        "0",
        "-15",
        "000000",
        "9223372036854775808",
        "file:///lists/55",
        "http://trakt.tv/lists/55",
        "https://user@trakt.tv/lists/55",
        "https://trakt.tv:88/lists/55",
        "https://other.invalid/lists/55",
        "https://trakt.tv.evil.invalid/lists/55",
        "https://trakt.tv/lists/../lists/55",
        "https://trakt.tv/lists/a%2Fb",
        "https://trakt.tv/lists?id=55&id=56",
        "https://trakt.tv/lists/55?id=56",
        "https://trakt.tv/lists/55/items/movie",
        "Bearer fixture-private",
        "name?token=fixture-private",
    ] {
        assert!(c.find(&a, &alive, bad).is_err());
    }
    assert!(
        c.search(&a, &alive, "https://trakt.tv/lists/55?pasted-query")
            .is_err()
    );
    for input in [
        "0055",
        "trakt.tv/lists/55",
        "https://www.trakt.tv/lists?id=55&ignore=pasted-query",
        "https://trakt.tv/users/forwarded-name/lists/weekend?pasted-query#fragment",
    ] {
        let result = c.find(&a, &alive, input).unwrap();
        assert_eq!(result.len(), 1);
        let s = &result[0];
        assert_eq!(
            (s.id, s.owner.as_str(), s.title.as_str()),
            (55, "viewer", "Weekend")
        );
        assert_eq!(s.cover, "https://walter-r2.trakt.tv/images/123.jpg");
        assert_eq!(
            s.source(true),
            json!({"provider":"trakt","traktListId":55,"title":"Weekend","mediaType":"tv","sortBy":"votes","sortHow":"desc"})
        );
        assert_eq!(s.source(false)["mediaType"], "movie");
    }
    assert_eq!(c.lookup(&a, &alive, "55").unwrap().id, 55);
    for _ in 0..3 {
        assert!(c.lookup(&a, &alive, "55").is_err())
    }
    let paths = worker.join().unwrap();
    assert_eq!(paths[3], "/lists/weekend?extended=full,images");
    assert_eq!(
        paths
            .iter()
            .filter(|s| s.as_str() == "/lists/55?extended=full,images")
            .count(),
        7
    );
}

#[test]
fn browse_text_and_empty_search_filter_non_public_rows() {
    let list = json!({"ids":{"trakt":55},"name":"Weekend", "item_count":106,"likes":13,"user":{"username":"viewer"}});
    let rows = json!([{"type":"LIST","list":list,"like_count":29},{"list":list},{"type":"movie","list":{"ids":{"trakt":3}}},
        {"list":{"ids":{"trakt":0}}},{"list":{"ids":{"trakt":56},"privacy":"private"}},
        {"list":{"ids":{"trakt":57},"name":"https://outside.invalid","user":{"username":"Bearer hidden"},
            "images":{"posters":["image.tmdb.org/ignore.jpg?token=hidden","http://127.0.0.1/art"]}}}]);
    let (_, c, worker) = serve(vec![
        response(rows.clone()),
        response(rows.clone()),
        response(rows),
        response(json!([])),
    ]);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    assert!(c.find(&a, &alive, "  ").unwrap().is_empty());
    for results in [
        c.browse(&a, &alive, Order::Popular),
        c.browse(&a, &alive, Order::Trending),
        c.find(&a, &alive, " Tea & Coffee "),
    ] {
        let rows = results.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].id, rows[0].count, rows[0].likes),
            (55, Some(106), Some(29))
        );
        assert_eq!(rows[1].title, "Trakt list 57");
        assert!(rows[1].owner.is_empty() && rows[1].cover.is_empty());
    }
    assert!(c.find(&a, &alive, "weekend").unwrap().is_empty());
    let paths = worker.join().unwrap();
    assert!(paths[0].starts_with("/lists/popular?"));
    assert!(paths[1].starts_with("/lists/trending?"));
    assert!(paths[2].starts_with("/search/list?query=Tea%20%26%20Coffee&"));
    assert!(paths[3].starts_with("/search/list?query=weekend&"));
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with("extended=full,images&page=1&limit=20"))
    );
}

fn rows(kind: &str, start: usize, end: usize) -> Value {
    Value::Array(
        (start..=end)
            .map(|n| {
                json!({(kind):{
                    "ids":{"tmdb":n,"imdb":format!("tt{:07}",7600000+n)},
                    "title":format!("Preview {n}"),"year":2026
                }})
            })
            .collect(),
    )
}

#[test]
fn both_media_load_fifty_then_three_and_preserve_terminal_results() {
    let mut replies = Vec::new();
    for kind in ["movie", "show"] {
        replies.push(page(rows(kind, 1, 50), PAGE_1));
        replies.push(page(rows(kind, 51, 53), PAGE_2));
    }
    let (mut p, c, worker) = serve(replies);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    for series in [false, true] {
        let row = source(series);
        let id = query_id(&row).unwrap();
        for offset in [0, PAGE] {
            let batch = c.page(&a, &alive, &row, offset).unwrap();
            c.check_profile(&p).unwrap();
            assert_eq!(batch.titles.len(), if offset == 0 { 50 } else { 3 });
            assert_eq!(batch.count, if offset == 0 { 50 } else { 0 });
            let base = p.set_pages.get(&id).cloned().unwrap_or_default();
            sets::apply(&mut p, &id, base, offset, true, batch).unwrap();
            let saved = &p.set_pages[&id];
            assert_eq!(saved.more, offset == 0);
            assert_eq!(saved.next, 50);
        }
        let saved = &p.set_pages[&id];
        assert_eq!(saved.keys.len(), 53);
        let ty = if series { "series" } else { "movie" };
        assert_eq!(saved.keys[52], format!("{ty}:tt7600053"));
    }
    assert_eq!(p.set_pages.len(), 2);
    let paths = worker.join().unwrap();
    for (i, path) in paths.iter().enumerate() {
        let kind = if i < 2 { "movie" } else { "show" };
        assert_eq!(
            path,
            &format!(
                "/lists/55/items/{kind}?extended=full,images&page={}&limit=50&sort_by=title&sort_how=desc",
                1 + i % 2
            )
        );
    }
}

#[test]
fn legacy_previews_keep_primary_order_slug_fallback_and_safe_artwork() {
    let data = json!([
        {"show":{"title":"Other type","ids":{"tmdb":11}}},
        {"movie":{"title":"First","ids":{"slug":"one"}}},
        {"movie":{"title":"Duplicate slug","ids":{"slug":"one"}}},
        {"movie":{"title":"Second","ids":{"imdb":"tt0000034","tmdb":18,"trakt":31},"overview":"Details","genres":["test","drama"],"released":"2022-01-02","rating":7.25,"runtime":90,
            "images":{"poster":["https://outside.invalid/ignore.jpg","image.tmdb.org/t/p/w500/ok.jpg"],
            "fanart":["https://walter.trakt.tv/images/wide.jpg"]}}},
        {"movie":{"title":"Duplicate","ids":{"tmdb":18}}},
        {"movie":{"title":"Third","ids":{"trakt":19,"tvdb":22}}},
        {"movie":{"title":"Unaddressed"}},
        {"movie":{"title":" ","ids":{"tmdb":17}}},
        {"movie":{"title":"Fourth","ids":{"slug":"four"}}},
        {"movie":{"title":"Fifth","ids":{"tmdb":42},"images":{"poster":["image.tmdb.org/ignore?token=secret"],"fanart":["http://127.0.0.1/a"]}}}
    ]);
    let (_, c, worker) = serve(vec![
        response(data),
        response(
            json!([{"show":{"title":"Show","ids":{"trakt":90},"first_aired":"2025-07-03T01:02:03Z",
        "images":{"fanart":["image.tmdb.org/fallback.jpg"]}}}]),
        ),
    ]);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    let batch = c.page(&a, &alive, &source(false), 0).unwrap();
    let titles = &batch.titles;
    assert_eq!(
        titles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![
            "movie:one",
            "tt0000034",
            "trakt:19",
            "movie:four",
            "tmdb:42"
        ]
    );
    assert!(
        titles
            .iter()
            .all(|t| t.kind == "movie" && t.episodes.len() == 1 && t.episodes[0].id == t.id)
    );
    let t = &titles[1];
    assert_eq!(t.external_ids, ["tmdb:18", "trakt:31"]);
    assert_eq!(t.poster, "https://image.tmdb.org/t/p/w500/ok.jpg");
    assert_eq!(t.art, "https://walter.trakt.tv/images/wide.jpg");
    assert_eq!(t.description, "Details");
    assert_eq!(t.genres, ["test", "drama"]);
    assert_eq!(
        (&*t.released, &*t.year, &*t.rating, &*t.runtime),
        ("2022-01-02", "2022", "7.3", "90")
    );
    assert!(titles[4].poster.is_empty() && titles[4].art.is_empty());
    let shows = c.page(&a, &alive, &source(true), 0).unwrap();
    let t = &shows.titles[0];
    assert_eq!(t.kind, "series");
    assert_eq!(t.year, "2025");
    assert!(t.episodes.is_empty());
    assert_eq!(t.poster, "https://image.tmdb.org/fallback.jpg");
    worker.join().unwrap();
}

#[test]
fn missing_headers_empty_filtered_pages_and_hard_limit_stop_paging() {
    let (_, c, worker) = serve(vec![
        response(rows("movie", 1, 50)),
        page(json!([]), PAGE_1),
        page(rows("show", 1, 1), PAGE_1),
        page(
            rows("movie", 1951, 2000),
            "X-Pagination-Page: 40\r\nX-Pagination-Page-Count: 41\r\n",
        ),
    ]);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    let source = source(false);
    assert!(c.page(&a, &alive, &source, 17).is_err());
    assert!(c.page(&a, &alive, &source, 2000).is_err());
    assert!(c.page(&a, &alive, &json!({"provider":"addon"}), 0).is_err());
    for (offset, count) in [(0, 50), (0, 0), (0, 0), (1950, 50)] {
        let data = c.page(&a, &alive, &source, offset).unwrap();
        assert_eq!(data.count, 0);
        assert_eq!(data.titles.len(), count)
    }
    assert_eq!(worker.join().unwrap().len(), 4);
}

#[test]
fn rejected_wrong_duplicate_or_oversize_pages_leave_prior_page_for_retry() {
    let mut script = vec![page(rows("movie", 1, 50), PAGE_1)];
    for status in [401, 403, 404, 429, 503] {
        script.push(Reply {
            status,
            ..response(json!({"error":"fixture-secret"}))
        });
    }
    script.extend([
        page(rows("movie", 1, 2), PAGE_1),
        page(json!({"error":"fixture-secret"}), PAGE_2),
        page(rows("movie", 51, 101), PAGE_2),
        page(json!([{"movie":"broken"}]), PAGE_2),
        page(rows("movie", 51, 53), "X-Pagination-Page-Count: 1\r\n"),
        page(
            json!([
                {"movie":{"title":"First","ids":{"imdb":"tt7000001","tmdb":9}}},
                {"movie":{"title":"Conflict","ids":{"imdb":"tt7000002","tmdb":9}}}
            ]),
            PAGE_2,
        ),
        page(rows("movie", 51, 53), PAGE_2),
    ]);
    let (mut p, c, worker) = serve(script);
    let a = net::client(2);
    let alive = AtomicBool::new(true);
    let row = source(false);
    let id = query_id(&row).unwrap();
    let batch = c.page(&a, &alive, &row, 0).unwrap();
    sets::apply(&mut p, &id, Default::default(), 0, true, batch).unwrap();
    let base = p.set_pages[&id].clone();
    for expected in [
        "Reconnect",
        "private",
        "private",
        "busy",
        "503",
        "incomplete",
        "incomplete",
        "incomplete",
        "incomplete",
        "incomplete",
        "incomplete",
    ] {
        let message = c.page(&a, &alive, &row, 50).err().unwrap();
        assert!(message.contains(expected) && !message.contains("fixture"));
        assert!(base == p.set_pages[&id])
    }
    let batch = c.page(&a, &alive, &row, 50).unwrap();
    sets::apply(&mut p, &id, base, 50, true, batch).unwrap();
    assert_eq!(p.set_pages[&id].keys.len(), 53);
    assert!(!p.set_pages[&id].more);
    assert_eq!(worker.join().unwrap().len(), 13);
}

#[test]
fn cancellation_during_reply_and_late_after_disconnection_are_ignored() {
    let alive = Arc::new(AtomicBool::new(false));
    let valid = json!({"ids":{"trakt":55},"name":"Weekend"});
    let (mut p, c, worker) = serve(vec![
        Reply {
            cancel: Some(alive.clone()),
            ..response(valid.clone())
        },
        response(valid),
    ]);
    let a = net::client(2);
    assert!(c.browse(&a, &alive, Order::Popular).is_err());
    assert!(c.find(&a, &alive, "").is_err());
    assert!(c.page(&a, &alive, &source(true), 0).is_err());
    alive.store(true, Ordering::Release);
    assert_eq!(
        c.lookup(&a, &alive, "55").err().as_deref(),
        Some("Cancelled.")
    );
    alive.store(true, Ordering::Release);
    let summary = c.lookup(&a, &alive, "55").unwrap();
    assert_eq!(summary.id, 55);
    p.tracking.disconnect(Trakt).unwrap();
    assert!(c.check_profile(&p).is_err());
    assert_eq!(worker.join().unwrap().len(), 2);
}
