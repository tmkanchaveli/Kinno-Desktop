//! Synthetic provider manifests. This test binary permits loopback only.
use kinno_windows::{
    integrations::addons,
    model::{Addon, Data, Profile},
    net, providers, sets,
    storage::Result,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    time::Duration,
};

fn manifest(provider: &str, count: usize) -> Value {
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        rows.push(json!({
            "type":if i%2==0{"movie"}else{"series"},
            "id":format!("lane/{i}"),"name":format!("Row {i}"),
            "extra":[{"name":"search"},{"name":"skip"},{"name":"genre","options":["Drama","Action"]}]
        }));
    }
    json!({"id":provider,"name":"Synthetic catalog","types":["series","movie"],
        "resources":["catalog",{"name":"stream","idPrefixes":["tt"]}],"catalogs":rows})
}

// The listener only answers manifest requests and an optional explicit
// final-row catalog read. A second request cannot stand in for inspection.
fn inspect(root: Value, tail: bool) -> Result<Addon> {
    net::isolate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let agent = net::client(4);
    let url = format!("{origin}/configured/manifest.json?fixture=standin");
    let response = root.to_string();
    let worker = std::thread::spawn(move || {
        let mut result = providers::inspect(&agent, &url)?;
        if tail {
            let last = result.catalogs.last().unwrap();
            let batch = providers::catalog(&agent, &result, last, "", 10, Some("Tail  & /"))?;
            assert_eq!(batch.count, 1);
            assert_eq!(batch.titles[0].name, "Reached the last row");
        }
        // No real URL is stored or serialized. Reconciliation uses two
        // stable synthetic origins for identity and replacement checks.
        result.manifest = format!(
            "http://127.0.0.1:1/{}/manifest.json?fixture=standin",
            result.id
        );
        Ok(result)
    });
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut n = 0;
    while !worker.is_finished() {
        assert!(std::time::Instant::now() < deadline);
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = BufReader::new(&stream).lines();
        let line = request.next().unwrap().unwrap();
        for header in request {
            let header = header.unwrap();
            if header.is_empty() {
                break;
            }
            assert!(!header.to_ascii_lowercase().starts_with("authorization:"));
        }
        let (expected, body) = match n {
            0 => (
                "/configured/manifest.json?fixture=standin",
                response.as_str(),
            ),
            1 if tail => (
                "/configured/catalog/movie/lane%2F594/genre=Tail%20%20%26%20%2F&skip=10.json?fixture=standin",
                r#"{"metas":[{"id":"tt1234567","name":"Reached the last row"}]}"#,
            ),
            _ => panic!("unexpected provider request"),
        };
        assert!(line.starts_with(&format!("GET {expected} ")));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        n += 1;
    }
    let answer = worker.join().unwrap();
    assert_eq!(n, if tail { 2 } else { 1 });
    answer
}

#[test]
fn two_large_manifests_keep_all_961_keys_options_and_shelf_preferences() {
    let mut d = Data::default();
    let first = inspect(manifest("first", 366), false).unwrap();
    let mut second = manifest("second", 595);
    let mut genres = (0..100)
        .map(|i| json!(format!("Genre {i}")))
        .collect::<Vec<_>>();
    genres.push(json!("Tail  & /"));
    second["catalogs"][594]["extra"][2]["options"] = genres.clone().into();
    let second = inspect(second, true).unwrap();
    assert_eq!(first.catalogs.len(), 366);
    assert_eq!(second.catalogs.len(), 595);
    for a in [&first, &second] {
        assert!(a.allows("stream", "series", "tt1234567:1:1"));
        assert!(!a.allows("stream", "series", "tmdb:1:1:1"));
        for (i, c) in a.catalogs.iter().enumerate() {
            assert_eq!(c.id, format!("lane/{i}"));
            assert_eq!(c.name, format!("Row {i}"));
            assert!(c.home && c.paging && c.search);
            if i != 594 {
                assert_eq!(c.genres, ["Drama", "Action"])
            }
        }
    }
    let final_row = &second.catalogs[594];
    assert_eq!(json!(final_row.genres), Value::Array(genres));
    let selection = sets::source(&second, final_row, Some("Tail  & /"));
    let expected = first
        .catalogs
        .iter()
        .map(|c| first.key(c))
        .chain(second.catalogs.iter().map(|c| second.key(c)))
        .collect::<Vec<_>>();
    d.active_mut().update_addons(vec![first, second]).unwrap();
    providers::reconcile(&mut d);
    let shelves = &d.active().shelves;
    assert_eq!(
        shelves.iter().map(|s| &s.id).collect::<Vec<_>>(),
        expected.iter().collect::<Vec<_>>()
    );
    assert_eq!(shelves.iter().filter(|s| !s.exclude_hero).count(), 2);
    assert!(shelves.iter().all(|s| s.titles.is_empty() && !s.duplicate));
    let (owner, c) = sets::resolve(&d, &selection).unwrap();
    assert_eq!(owner.id, "second");
    assert_eq!(c.id, "lane/594");
    let p = d.active_mut();
    p.shelves[365].hidden = true;
    p.shelves[960].title = "Chosen row".into();
    p.shelves[960].titles.push("movie:tt1234567".into());
    p.shelves.swap(0, 960);
    providers::save_shelves(p).unwrap();
    let bytes = serde_json::to_vec(&d).unwrap();
    let mut reopened: Data = serde_json::from_slice(&bytes).unwrap();
    reopened.validate().unwrap();
    providers::reconcile(&mut reopened);
    let shelves = &reopened.active().shelves;
    assert_eq!(shelves.len(), 961);
    assert!(shelves[365].hidden);
    assert_eq!(shelves[0].title, "Chosen row");
    assert_eq!(shelves[0].titles, ["movie:tt1234567"]);
    assert_eq!(shelves[0].id, expected[960]);
    assert_eq!(reopened.addons()[1].catalogs[594].genres[100], "Tail  & /");
    assert!(!reopened.active().settings["items"].contains("standin"));
    reopened.active_mut().addons[1]
        .manifest
        .push_str("-changed");
    providers::reconcile(&mut reopened);
    assert_eq!(reopened.active().shelves[0].title, "Chosen row");
    assert!(reopened.active().shelves[0].titles.is_empty());
    reopened.profiles.push(Profile::new(2, "Second viewer"));
    reopened.switch(2).unwrap();
    reopened.active_mut().inherited_addons = true;
    providers::reconcile(&mut reopened);
    assert_eq!(reopened.active().shelves.len(), 961);
    assert_eq!(reopened.active().shelves[0].title, "Row 0");
    assert!(!reopened.active().shelves[365].hidden);
    assert!(reopened.active_mut().update_addons(vec![]).is_err());
}

#[test]
fn full_limit_and_over_limit_are_distinct_and_no_partial_manifest_is_installed() {
    let addon = inspect(manifest("maximum", 1024), false).unwrap();
    assert_eq!(addon.catalogs.len(), 1024);
    let error = inspect(manifest("overflow", 1025), false).err().unwrap();
    assert!(error.contains("1024") && !error.contains("standin") && !error.contains("overflow"));
    let mut m = manifest("options", 1);
    m["catalogs"][0]["extra"][2]["options"] = json!(vec!["genre"; 2049]);
    let error = inspect(m, false).err().unwrap();
    assert!(error.contains("option limits") && !error.contains("standin"));
}

#[test]
fn setup_required_filters_and_disabled_state_still_block_requests() {
    let mut m = manifest("filters", 595);
    m["behaviorHints"] = json!({"configurationRequired":true});
    m["catalogs"][591]["extra"][2]["isRequired"] = json!(true);
    m["catalogs"][592]["extra"][0]["isRequired"] = json!(true);
    m["catalogs"][593]["extra"] = json!([{"name":"access","isRequired":true}]);
    m["catalogs"][594]["extraSupported"] = json!(["search", "skip"]);
    m["catalogs"][594]["extraRequired"] = json!(["search"]);
    let a = inspect(m, false).unwrap();
    assert!(addons::validate(&a, &a.catalogs[0], "", 0, None).is_err());
    let mut d = Data::default();
    d.active_mut().addons.push(a);
    providers::reconcile(&mut d);
    assert!(d.active().shelves.is_empty());
    d.active_mut().addons[0].needs_setup = false;
    providers::reconcile(&mut d);
    assert_eq!(d.active().shelves.len(), 591);
    let a = &d.addons()[0];
    assert!(addons::validate(a, &a.catalogs[591], "", 0, None).is_err());
    assert!(addons::validate(a, &a.catalogs[591], "", 0, Some("Action")).is_ok());
    for i in [592, 594] {
        assert!(addons::validate(a, &a.catalogs[i], "", 0, None).is_err());
        assert!(addons::validate(a, &a.catalogs[i], "title", 0, None).is_ok());
    }
    assert!(!addons::folder(&a.catalogs[593]));
    assert!(addons::validate(a, &a.catalogs[593], "title", 0, None).is_err());
    d.active_mut().addons[0].enabled = false;
    providers::reconcile(&mut d);
    assert!(d.active().shelves.is_empty());
}
