//! The network tests start a private HTTP listener and rerun only the named
//! case in an isolated process. Neither the parent process nor a developer's
//! environment is modified. Every response is generated locally.
use kinno_windows::{
    model::{Data, Profile},
    net,
    prefs::Key,
    tmdb::{
        self,
        lists::{
            self, Client,
            Kind::{self, *},
            Summary,
        },
    },
};
use serde_json::{Value as V, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const SAMPLE: &str = "offline-fixture-value";
const TOKEN: &str = "offline.fixture.value";
const CHILD: &str = "KINNO_COLLECTION_TEST_CHILD";
const PORT: &str = "KINNO_TMDB_FIXTURE";
type Query = BTreeMap<String, String>;
fn profile() -> Data {
    let mut d = Data::default();
    let p = d.active_mut();
    p.settings.insert(tmdb::CREDENTIAL.into(), SAMPLE.into());
    p.settings.insert("tmdb_language".into(), "fr_CA".into());
    d
}
fn source(kind: Kind, id: u32, series: bool) -> V {
    Summary {
        kind,
        id,
        title: "Generated".into(),
        cover: String::new(),
    }
    .source(series)
}
fn row(id: u32, tv: bool) -> V {
    let mut r = json!({"id":id,"poster_path":"/ok.png","vote_count":100-id,"vote_average":6+(id%4),
        "overview":"A synthetic title","media_type":if tv{"tv"}else{"movie"}});
    r[if tv { "name" } else { "title" }] = format!("Fixture {id}").into();
    r[if tv { "first_air_date" } else { "release_date" }] = format!("202{}-04-01", id % 10).into();
    r
}

fn fixture(
    name: &'static str,
    count: usize,
    mut serve: impl FnMut(usize, &str, &Query, bool) -> (u16, V) + Send + 'static,
    run: impl FnOnce(&ureq::Agent, &AtomicBool),
) {
    if std::env::var(CHILD).as_deref() == Ok(name) {
        net::isolate();
        run(&net::client(3), &AtomicBool::new(true));
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let worker = thread::spawn(move || {
        let mut calls = 0;
        while !flag.load(Ordering::Acquire) {
            let Ok((mut socket, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines().map_while(|v| v.ok());
            let line = lines.next().unwrap();
            assert!(line.starts_with("GET /3/"));
            let raw = line.split_whitespace().nth(1).unwrap();
            let url = url::Url::parse(&format!("http://127.0.0.1:{port}{raw}")).unwrap();
            let mut auth = false;
            for line in lines.take_while(|line| !line.is_empty()) {
                let (k, v) = line.split_once(':').unwrap();
                assert!(!matches!(
                    k.to_ascii_lowercase().as_str(),
                    "cookie" | "proxy-authorization"
                ));
                if k.eq_ignore_ascii_case("authorization") {
                    assert!(v.trim() == format!("Bearer {TOKEN}"));
                    auth = true;
                }
            }
            let mut q = Query::new();
            for (k, v) in url.query_pairs() {
                assert!(q.insert(k.into_owned(), v.into_owned()).is_none());
            }
            let key = q.remove("api_key");
            assert!(if auth {
                key.is_none()
            } else {
                key.as_deref() == Some(SAMPLE)
            });
            assert!(!raw.contains(TOKEN));
            let (status, body) = serve(calls, url.path(), &q, auth);
            calls += 1;
            let raw = body.to_string();
            let extra = if status == 302 {
                format!("Location: http://127.0.0.1:{port}/3/denied\r\n")
            } else {
                String::new()
            };
            let _ = write!(
                socket,
                "HTTP/1.1 {status} test\r\nContent-Type: application/json\r\n{extra}Connection: close\r\nContent-Length: {}\r\n\r\n{raw}",
                raw.len()
            );
        }
        calls
    });
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .env(PORT, port.to_string())
        .output()
        .unwrap();
    stop.store(true, Ordering::Release);
    let hits = worker.join().unwrap();
    assert!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(hits, count);
}

const VALID: [(&str, &str); 18] = [
    ("withGenres", "28|35"),
    ("withoutGenres", "18,16"),
    ("releaseDateGte", "2020-02-29"),
    ("releaseDateLte", "2025-03-04"),
    ("voteAverageGte", "5.5"),
    ("voteAverageLte", "8.5"),
    ("voteCountGte", "100"),
    ("withOriginalLanguage", "ko"),
    ("withOriginCountry", "kr"),
    ("withKeywords", "9715"),
    ("withoutKeywords", "818"),
    ("withCompanies", "420"),
    ("withoutCompanies", "1,2"),
    ("withNetworks", "49"),
    ("year", "2024"),
    ("watchRegion", "gb"),
    ("withWatchProviders", "8|119"),
    ("withoutWatchProviders", "15"),
];

#[test]
fn presets_kotlin_wire_enum_choices_and_id_only_links() {
    let all = lists::presets();
    assert_eq!(all.len(), 11);
    assert_eq!(
        all.iter().map(|s| s.id).collect::<Vec<_>>(),
        [420, 2, 3, 1, 174, 213, 49, 2739, 1024, 453, 2552]
    );
    for s in &all {
        let saved = s.source(false);
        assert_eq!(saved["provider"], "tmdb");
        assert_eq!(
            saved["mediaType"],
            if s.kind == Network { "TV" } else { "MOVIE" }
        );
        assert_eq!(saved["sortBy"], "popularity.desc");
        assert!(lists::query_id(&saved).is_some())
    }
    for kind in Kind::ALL {
        assert_eq!(Kind::parse(&kind.wire().to_lowercase()), Some(kind));
        assert_eq!(
            kind.supports_both(),
            matches!(kind, Company | Person | Director | Discover)
        );
        assert_eq!(
            source(kind, 42, true)["mediaType"],
            if kind.supports_both() || kind == Network {
                "TV"
            } else {
                "MOVIE"
            }
        );
    }
    for raw in [
        "123",
        " 123 ",
        "https://www.themoviedb.org/person/123-sample?language=de",
        "themoviedb.org/person/123",
        "person/123",
        "https://themoviedb.org/person?id=123",
        "?id=123",
    ] {
        assert_eq!(lists::parse_id(Director, raw).unwrap(), 123)
    }
    for raw in [
        "0",
        "2147483648",
        "-1",
        "x",
        "person/nope",
        "https://foreign.invalid/person/123",
        "https://api.themoviedb.org/person/123",
        "https://www.themoviedb.org/network/123",
        "https://user@themoviedb.org/person/123",
        "person/123?id=456",
        "?id=12&id=13",
        "person/123/credits",
    ] {
        assert!(lists::parse_id(Director, raw).is_err())
    }
    assert_eq!(lists::choices("withGenres", false)[0].0, "28");
    assert_eq!(lists::choices("withGenres", true)[0].0, "18");
    assert_eq!(
        lists::choices("sortBy", true).last().unwrap().0,
        "first_air_date.desc"
    );
}

#[test]
fn every_filter_has_a_distinct_effective_key_and_safe_edit_round_trip() {
    let base = lists::discover("Folder", false);
    let key = lists::query_id(&base).unwrap();
    let mut seen = BTreeSet::new();
    assert_eq!(lists::FILTERS.len(), 18);
    for (name, value) in VALID {
        assert!(lists::FILTERS.iter().any(|(k, _)| *k == name));
        let mut saved = base.clone();
        saved["future"] = json!({"nested":"kept"});
        saved["filters"] = json!({"futureFilter":{"other":true}});
        lists::set_filter(&mut saved, name, value).unwrap();
        let next = lists::query_id(&saved).unwrap();
        assert_ne!(key, next);
        assert!(seen.insert(next));
        lists::set_filter(&mut saved, name, "").unwrap();
        assert_eq!(lists::query_id(&saved).unwrap(), key);
        assert_eq!(saved["future"]["nested"], "kept");
        assert_eq!(saved["filters"]["futureFilter"]["other"], true)
    }
    let mut movie = base.clone();
    movie["title"] = "Renamed".into();
    movie["sortBy"] = "original".into();
    assert_eq!(lists::query_id(&movie).unwrap(), key);
    movie["mediaType"] = "series".into();
    assert_ne!(lists::query_id(&movie).unwrap(), key);
    movie["sortBy"] = "primary_release_date.desc".into();
    let newest = lists::query_id(&movie).unwrap();
    movie["sortBy"] = "first_air_date.desc".into();
    assert_eq!(lists::query_id(&movie).unwrap(), newest);
    assert_ne!(
        lists::query_id(&source(Person, 123, true)),
        lists::query_id(&source(Director, 123, true))
    );
    let mut network = source(Network, 49, true);
    network["mediaType"] = "MOVIE".into();
    assert_eq!(
        lists::query_id(&network),
        lists::query_id(&source(Network, 49, true))
    );
    assert_eq!(
        lists::query_id(&source(List, 1, false)),
        lists::query_id(&source(List, 1, true))
    );
}

#[test]
fn invalid_filters_are_rejected_atomically() {
    let mut source = lists::discover("Example", false);
    lists::set_filter(&mut source, "releaseDateGte", "2025-01-01").unwrap();
    lists::set_filter(&mut source, "voteAverageLte", "7.5").unwrap();
    let original = source.clone();
    for (key, v) in [
        ("releaseDateGte", "2025-02-29"),
        ("releaseDateLte", "2024-12-31"),
        ("year", "999"),
        ("voteAverageGte", "8.0"),
        ("voteAverageGte", "NaN"),
        ("voteAverageLte", "10.5"),
        ("voteCountGte", "1.1"),
        ("voteCountGte", "-1"),
        ("withGenres", "4&x=s"),
        ("withCompanies", "2,|3"),
        ("withoutCompanies", "1|"),
        ("withoutGenres", "0"),
        ("withOriginCountry", "DEKR"),
        ("watchRegion", "1A"),
        ("withOriginalLanguage", "x"),
        ("arbitrary", "value"),
        ("api_key", "secret"),
    ] {
        assert!(lists::set_filter(&mut source, key, v).is_err(), "{key}");
        assert_eq!(source, original)
    }
}

#[test]
fn page_scope_follows_locale_credentials_and_viewer_lifetime() {
    fixture(
        "page_scope_follows_locale_credentials_and_viewer_lifetime",
        0,
        |_, _, _, _| panic!(),
        |_, _| {
            let mut d = profile();
            assert!(!Key::Tmdb.on(&d));
            let c = Client::from_data(&d).unwrap();
            let source = source(Network, 213, true);
            let saved = c.query_id(&source).unwrap();
            assert!(!saved.contains(SAMPLE));
            c.check_data(&d.clone()).unwrap();
            d.active_mut()
                .settings
                .insert("tmdb_enabled".into(), "true".into());
            c.check_data(&d).unwrap();
            let reopened: Data = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
            assert!(c.check_data(&reopened).is_err());
            assert_eq!(
                Client::from_data(&reopened)
                    .unwrap()
                    .query_id(&source)
                    .unwrap(),
                saved
            );
            for change in 0..6 {
                let mut changed = d.clone();
                let p = changed.active_mut();
                match change {
                    0 => p.locked = true,
                    1 => {
                        p.settings.remove(tmdb::CREDENTIAL);
                    }
                    2 => {
                        p.settings.insert(tmdb::CREDENTIAL.into(), TOKEN.into());
                    }
                    3 => {
                        p.settings.insert("tmdb_language".into(), "ko".into());
                    }
                    4 => p.identity.remote_id = "another".into(),
                    _ => {
                        let mut next = Profile::new(2, "Other");
                        next.settings = p.settings.clone();
                        changed.profiles.push(next);
                        changed.active_slot = 2
                    }
                }
                assert!(c.check_data(&changed).is_err());
                if change < 2 {
                    assert!(Client::from_data(&changed).is_err())
                } else {
                    assert_ne!(
                        Client::from_data(&changed)
                            .unwrap()
                            .query_id(&source)
                            .unwrap(),
                        saved
                    )
                }
            }
        },
    )
}

#[test]
fn actual_discovery_queries_include_every_filter_and_canonical_media() {
    fixture(
        "actual_discovery_queries_include_every_filter_and_canonical_media",
        4,
        |call, path, q, auth| {
            assert_eq!(auth, call == 1);
            let tv = call == 1 || call == 3;
            assert_eq!(
                path,
                if tv {
                    "/3/discover/tv"
                } else {
                    "/3/discover/movie"
                }
            );
            assert_eq!(q["language"], "fr-CA");
            assert_eq!(q["page"], "1");
            if call < 2 {
                let mut expected = Query::new();
                for (k, v) in [
                    ("language", "fr-CA"),
                    ("page", "1"),
                    ("with_genres", "28|35"),
                    ("without_genres", "18,16"),
                    ("vote_average.gte", "5.5"),
                    ("vote_average.lte", "8.5"),
                    ("vote_count.gte", "100"),
                    ("with_original_language", "ko"),
                    ("with_origin_country", "KR"),
                    ("with_keywords", "9715"),
                    ("without_keywords", "818"),
                    ("with_companies", "420"),
                    ("without_companies", "1,2"),
                    ("with_networks", "49"),
                    ("watch_region", "GB"),
                    ("with_watch_providers", "8|119"),
                    ("without_watch_providers", "15"),
                    (
                        "with_watch_monetization_types",
                        "flatrate|free|ads|rent|buy",
                    ),
                    (if tv { "first_air_date_year" } else { "year" }, "2024"),
                    (
                        if tv {
                            "first_air_date.gte"
                        } else {
                            "primary_release_date.gte"
                        },
                        "2020-02-29",
                    ),
                    (
                        if tv {
                            "first_air_date.lte"
                        } else {
                            "primary_release_date.lte"
                        },
                        "2025-03-04",
                    ),
                    (
                        "sort_by",
                        if tv {
                            "first_air_date.desc"
                        } else {
                            "primary_release_date.desc"
                        },
                    ),
                ] {
                    expected.insert(k.to_owned(), v.to_owned());
                }
                assert_eq!(q, &expected)
            } else {
                assert_eq!(
                    q[if tv {
                        "with_networks"
                    } else {
                        "with_companies"
                    }],
                    if tv { "213" } else { "420" }
                );
                assert_eq!(q["watch_region"], "US");
                assert_eq!(q["sort_by"], "popularity.desc");
                assert!(!q.contains_key("with_watch_monetization_types"));
            }
            (
                200,
                json!({"page":1,"total_pages":2,"results":[row(4,tv),row(1,tv),row(4,tv)]}),
            )
        },
        |a, alive| {
            for (i, mut src) in [
                lists::discover("Movie", false),
                lists::discover("TV", true),
                source(Company, 420, false),
                source(Network, 213, true),
            ]
            .into_iter()
            .enumerate()
            {
                let mut d = profile();
                if i == 1 {
                    d.active_mut()
                        .settings
                        .insert(tmdb::CREDENTIAL.into(), format!("Bearer {TOKEN}"));
                }
                if i < 2 {
                    src["sortBy"] = if i == 0 {
                        "first_air_date.desc"
                    } else {
                        "primary_release_date.desc"
                    }
                    .into();
                    for (k, v) in VALID {
                        lists::set_filter(&mut src, k, v).unwrap()
                    }
                    src["filters"]["arbitrary"] = "private".into();
                } else {
                    lists::set_filter(&mut src, "withoutWatchProviders", "8").unwrap();
                    lists::set_filter(
                        &mut src,
                        if i == 2 {
                            "withCompanies"
                        } else {
                            "withNetworks"
                        },
                        "999",
                    )
                    .unwrap();
                }
                let page = Client::from_data(&d)
                    .unwrap()
                    .page(a, alive, &src, 0)
                    .unwrap();
                assert_eq!(page.count, 1);
                assert_eq!(page.titles.len(), 2);
                assert_eq!(page.titles[0].id, "tmdb:4");
                assert_eq!(
                    page.titles[0].kind,
                    if i == 1 || i == 3 { "series" } else { "movie" }
                );
            }
        },
    )
}

#[test]
fn page_cursor_mixed_list_credits_collection_and_sorting() {
    fixture(
        "page_cursor_mixed_list_credits_collection_and_sorting",
        9,
        |i, path, q, _| {
            let value = match i {
                0 | 1 => {
                    assert_eq!(path, "/3/list/901");
                    assert_eq!(q["page"], (i + 1).to_string());
                    if i == 0 {
                        json!({"page":1,"total_pages":2,"items":[row(1,false),row(1,false),row(1,true),
                    {"id":3,"adult":true,"title":"blocked"},{"id":8,"title":"No poster","poster_path":"https://denied.invalid/x"}]})
                    } else {
                        json!({"page":2,"total_pages":2,"items":[row(5,true)]})
                    }
                }
                2..=5 => {
                    assert_eq!(path, "/3/collection/902");
                    assert!(!q.contains_key("page"));
                    json!({"parts":[row(1,false),row(3,false),row(7,false),row(2,true)]})
                }
                6 | 7 => {
                    assert_eq!(path, "/3/person/905/combined_credits");
                    let mut director = row(3, true);
                    director["job"] = "Director".into();
                    let mut writer = row(4, true);
                    writer["job"] = "Writer".into();
                    json!({"cast":[row(1,false),row(2,true),row(1,false)],"crew":[director,writer]})
                }
                _ => json!({"page":1,"total_pages":8,"results":[]}),
            };
            (200, value)
        },
        |a, alive| {
            let active = profile();
            let c = Client::from_data(&active).unwrap();
            let list = source(List, 901, false);
            let first = c.page(a, alive, &list, 0).unwrap();
            assert_eq!(first.count, 1);
            assert_eq!(
                first.titles.iter().map(|t| t.key()).collect::<Vec<_>>(),
                ["movie:tmdb:1", "series:tmdb:1", "movie:tmdb:8"]
            );
            assert!(first.titles[2].poster.is_empty());
            let last = c.page(a, alive, &list, first.count).unwrap();
            assert_eq!(last.count, 0);
            assert_eq!(last.titles[0].id, "tmdb:5");
            for (sort, id) in [
                ("original", "tmdb:1"),
                ("vote_average.desc", "tmdb:7"),
                ("vote_count.desc", "tmdb:1"),
                ("primary_release_date.desc", "tmdb:7"),
            ] {
                let mut v = source(Collection, 902, true);
                v["sortBy"] = sort.into();
                let one = c.page(a, alive, &v, 0).unwrap();
                assert_eq!(one.titles.len(), 3);
                assert_eq!(one.titles[0].id, id);
                assert_eq!(one.count, 0);
                assert!(c.page(a, alive, &v, 1).is_err());
            }
            for (kind, tv, id) in [(Person, false, "tmdb:1"), (Director, true, "tmdb:3")] {
                let p = c.page(a, alive, &source(kind, 905, tv), 0).unwrap();
                assert_eq!(p.count, 0);
                assert_eq!(p.titles.len(), 1);
                assert_eq!(p.titles[0].id, id);
            }
            let empty = c.page(a, alive, &lists::discover("", true), 0).unwrap();
            assert_eq!(empty.count, 0);
            assert!(empty.titles.is_empty())
        },
    )
}

#[test]
fn search_metadata_genres_keywords_and_covers() {
    fixture(
        "search_metadata_genres_keywords_and_covers",
        11,
        |i, path, q, _| {
            assert_eq!(q["language"], "fr-CA");
            let expected = [
                "list/901",
                "collection/902",
                "company/903",
                "network/904",
                "person/905",
                "person/905",
                "search/company",
                "search/collection",
                "genre/movie/list",
                "genre/tv/list",
                "search/keyword",
            ];
            assert_eq!(path, format!("/3/{}", expected[i]));
            let v = if i < 6 {
                let id = (901 + i).min(905);
                json!({"id":id,"name":"Sample","logo_path":"/logo.png","profile_path":"/profile.png","backdrop_path":"/wide.png"})
            } else {
                let item = json!({"id":10,"name":"One"});
                if i == 8 || i == 9 {
                    json!({"genres":[item]})
                } else {
                    assert_eq!(q["query"], "Red & Blue");
                    json!({"results":[item,item]})
                }
            };
            (200, v)
        },
        |a, alive| {
            let active = profile();
            let c = Client::from_data(&active).unwrap();
            for (kind, id, cover) in [
                (List, 901, ""),
                (Collection, 902, "/img/w1280/wide.png"),
                (Company, 903, "/img/w500/logo.png"),
                (Network, 904, "/img/w500/logo.png"),
                (Person, 905, "/img/w500/profile.png"),
                (Director, 905, "/img/w500/profile.png"),
            ] {
                let s = c
                    .find(a, alive, kind, &id.to_string())
                    .unwrap()
                    .pop()
                    .unwrap();
                assert_eq!(s.kind, kind);
                assert_eq!(s.id, id);
                assert_eq!(s.title, "Sample");
                assert!(s.cover.ends_with(cover) && !s.cover.contains(SAMPLE));
                if kind == List {
                    assert!(s.cover.is_empty())
                }
            }
            for k in [Company, Collection] {
                let results = c.find(a, alive, k, "Red & Blue").unwrap();
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].kind, k);
            }
            for tv in [false, true] {
                assert_eq!(c.genres(a, alive, tv).unwrap(), [(10, "One".into())]);
            }
            assert_eq!(
                c.keywords(a, alive, "Red & Blue").unwrap(),
                [(10, "One".into())]
            );
            for v in [
                "https://example.invalid/collection/902",
                "www.other.invalid",
                "https://themoviedb.org/person/12",
                "?id=0",
            ] {
                assert!(c.find(a, alive, Collection, v).is_err())
            }
        },
    )
}

#[test]
fn malformed_http_errors_redirect_retry_and_no_requests_before_validation() {
    fixture(
        "malformed_http_errors_redirect_retry_and_no_requests_before_validation",
        11,
        |i, path, _, _| {
            assert_eq!(path, "/3/list/901");
            match i {
                0..=4 => (
                    [401, 403, 404, 429, 503][i],
                    json!({"error":"private-response"}),
                ),
                5 => (302, json!({})),
                6 => (200, json!({"id":902,"items":[]})),
                7 => (200, json!({"items":"bad"})),
                8 => (200, json!({"page":2,"items":[]})),
                9 => (200, json!({"items":[{"id":0,"name":"Bad"}]})),
                _ => (200, json!({"items":[row(3,false)]})),
            }
        },
        |a, alive| {
            let active = profile();
            let c = Client::from_data(&active).unwrap();
            let list = source(List, 901, false);
            for (k, v) in [
                ("provider", "addon"),
                ("tmdbSourceType", "future"),
                ("mediaType", "music"),
                ("sortBy", "year&api_key=x"),
                ("tmdbId", "123/changes"),
                ("filters", "text"),
            ] {
                let mut bad = list.clone();
                bad[k] = v.into();
                assert!(c.page(a, alive, &bad, 0).is_err());
                assert!(lists::query_id(&bad).is_none());
            }
            assert!(c.page(a, alive, &list, 500).is_err());
            assert!(c.page(a, &AtomicBool::new(false), &list, 0).is_err());
            for i in 0..10 {
                let alternate = ureq::Agent::new_with_defaults();
                let agent = if i == 5 { &alternate } else { a };
                let msg = c.page(agent, alive, &list, 0).err().unwrap();
                assert!(
                    !msg.contains(SAMPLE)
                        && !msg.contains("private-response")
                        && !msg.contains("127.0.0.1")
                );
            }
            let result = c.page(a, alive, &list, 0).unwrap();
            assert_eq!(result.titles.len(), 1);
            assert_eq!(result.count, 0)
        },
    )
}

#[test]
fn late_cancelled_page_never_replaces_the_next_viewer() {
    fixture(
        "late_cancelled_page_never_replaces_the_next_viewer",
        1,
        |_, _, _, _| {
            thread::sleep(Duration::from_millis(250));
            (200, json!({"page":1,"items":[row(2,true)]}))
        },
        |a, alive| {
            let mut d = profile();
            let c = Client::from_data(&d).unwrap();
            let list = source(List, 901, false);
            thread::scope(|s| {
                let worker = s.spawn(|| c.page(a, alive, &list, 0));
                thread::sleep(Duration::from_millis(80));
                alive.store(false, Ordering::Release);
                d.profiles.push(Profile::new(2, "Next"));
                d.active_slot = 2;
                assert_eq!(worker.join().unwrap().err().unwrap(), "Cancelled.");
                assert!(c.check_data(&d).is_err());
            })
        },
    )
}

#[test]
fn imported_exclusion_only_wire_matches_the_desktop_serialization_case() {
    fixture(
        "imported_exclusion_only_wire_matches_the_desktop_serialization_case",
        1,
        |_, path, q, _| {
            assert_eq!(path, "/3/discover/movie");
            for (key, expected) in [
                ("without_genres", "16"),
                ("without_keywords", "9715|818"),
                ("without_companies", "420"),
                ("without_watch_providers", "8|337"),
                ("watch_region", "US"),
            ] {
                assert_eq!(q[key], expected)
            }
            assert!(!q.contains_key("with_watch_monetization_types"));
            (200, json!({"results":[row(1,false)]}))
        },
        |a, alive| {
            let active = profile();
            let c = Client::from_data(&active).unwrap();
            let raw = json!({"provider":"tmdb","tmdbSourceType":"DISCOVER","title":"Live Action",
            "mediaType":"MOVIE","filters":{"withoutGenres":"16","withoutKeywords":"9715|818",
            "withoutCompanies":"420","withoutWatchProviders":"8|337"}});
            assert_eq!(c.page(a, alive, &raw, 0).unwrap().titles.len(), 1);
            let mut damaged = raw;
            damaged.as_object_mut().unwrap().remove("tmdbSourceType");
            assert!(lists::validate(&damaged).is_err());
            assert!(c.page(a, alive, &damaged, 0).is_err());
        },
    )
}

#[test]
fn sort_before_dedup_on_list_pages_and_redact_sensitive_provider_output() {
    fixture(
        "sort_before_dedup_on_list_pages_and_redact_sensitive_provider_output",
        2,
        |i, _, _, _| {
            if i == 1 {
                return (200, json!({"id":901,"name":SAMPLE}));
            }
            let mut other = row(1, false);
            other["vote_average"] = 9.8.into();
            other["title"] = "Higher score".into();
            other["overview"] = format!("api_key={SAMPLE}").into();
            other["poster_path"] = format!("/{SAMPLE}.png").into();
            (
                200,
                json!({"id":901,"items":[row(1,false),row(2,false),other]}),
            )
        },
        |a, alive| {
            let active = profile();
            let c = Client::from_data(&active).unwrap();
            let mut list = source(List, 901, false);
            list["sortBy"] = "vote_average.desc".into();
            let page = c.page(a, alive, &list, 0).unwrap();
            assert_eq!(page.titles.len(), 2);
            assert_eq!(page.titles[0].name, "Higher score");
            assert_eq!(page.titles[0].rating, "9.8");
            assert!(page.titles[0].poster.is_empty());
            assert!(page.titles[0].description.is_empty());
            assert!(
                !c.lookup(a, alive, List, "901")
                    .unwrap_err()
                    .contains(SAMPLE)
            );
        },
    )
}

#[test]
fn a_disposed_profile_cannot_issue_a_deferred_request() {
    fixture(
        "a_disposed_profile_cannot_issue_a_deferred_request",
        0,
        |_, _, _, _| panic!(),
        |a, alive| {
            let d = profile();
            let prior = Client::from_data(&d).unwrap();
            drop(d);
            assert!(prior.page(a, alive, &source(List, 901, false), 0).is_err());
            assert!(prior.find(a, alive, Collection, "Title").is_err());
        },
    )
}
