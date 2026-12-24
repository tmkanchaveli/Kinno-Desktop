//! Separate test binary because net::isolate is intentionally process-wide.
use kinno_windows::{home_preferences as home, net, providers, storage::Store};
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

#[test]
fn imported_catalog_refresh_resolves_real_metadata_without_opening_art_or_video() {
    net::isolate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let manifest = format!("{base}/manifest.json");
    let folder = json!({"id":"coast","title":"Coast","heroVideoUrl":format!("{base}/video"),"heroBackdropUrl":format!("{base}/backdrop")});
    let item = json!({"id":"tt10","type":"movie","name":"Title","poster":format!("{base}/poster"),
        "background":format!("{base}/background"),"banner":format!("{base}/banner"),
        "landscapePoster":format!("{base}/wide"),"logo":format!("{base}/logo")});
    let tmp = tempfile::tempdir().unwrap();
    let legacy = tmp.path().join("preferences");
    fs::create_dir(&legacy).unwrap();
    for (name, key, v) in [
        ("addons", "installed_addon_urls", json!([manifest])),
        (
            "home_catalog_settings",
            "home_catalog_settings",
            json!([{"key":"test.home:movie:one","customTitle":"Edited","order":0,"heroSourceEnabled":true}]),
        ),
        (
            "collections",
            "collections",
            json!([{"id":"set","title":"Set","folders":[folder]}]),
        ),
        ("library", "library", json!({"items":[item]})),
    ] {
        fs::write(
            legacy.join(format!("nuvio_{name}.properties")),
            format!("{key}_1={v}\n"),
        )
        .unwrap();
    }
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    assert_eq!(store.import(&legacy).unwrap(), 1);
    assert!(listener.accept().is_err());
    let p = store.data().active();
    assert_eq!(p.addons[0].manifest, manifest);
    assert_eq!(p.titles[0].home_art.logo, format!("{base}/logo"));
    assert!(
        home::folder_media(&p.replica.collections[0]["folders"][0])
            .video
            .is_some()
    );
    let worker = thread::spawn(move || {
        for (route, value) in [
            (
                "/manifest.json",
                json!({"id":"test.home","name":"Study","types":["movie"],"resources":["catalog","meta"],"catalogs":[{"id":"one","type":"movie","name":"First look"}]}),
            ),
            ("/catalog/movie/one.json", json!({"metas":[item]})),
            (
                "/meta/movie/tt10.json",
                json!({"meta":{"id":"tt10","type":"movie","name":"Title","description":"Details"}}),
            ),
        ] {
            let deadline = Instant::now() + Duration::from_secs(6);
            let mut peer = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5))
            };
            peer.set_nonblocking(false).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut lines = BufReader::new(&peer).lines();
            assert_eq!(
                lines.next().unwrap().unwrap().split_whitespace().nth(1),
                Some(route)
            );
            for line in lines {
                let line = line.unwrap().to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                assert!(!line.starts_with("authorization:") && !line.starts_with("cookie:"));
            }
            let response = value.to_string();
            write!(peer,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",response.len(),response).unwrap();
        }
        assert!(listener.accept().is_err());
    });
    let agent = net::client(3);
    let a = providers::inspect(&agent, &p.addons[0].manifest).unwrap();
    let c = &a.catalogs[0];
    let batch = providers::catalog(&agent, &a, c, "", 0, None).unwrap();
    let details = providers::metadata(&agent, &a, "movie", "tt10").unwrap();
    worker.join().unwrap();
    store
        .edit(|d| {
            d.active_mut().update_addons(vec![a.clone()])?;
            providers::order(d);
            assert_eq!(d.active().shelves[0].title, "Edited");
            providers::apply_batch(d.active_mut(), &a.key(c), 0, false, batch);
            providers::update_title(d.active_mut(), details);
            Ok(())
        })
        .unwrap();
    store.edit(home::reset).unwrap();
    drop(store);
    let reopened = Store::open(&root).unwrap();
    let p = reopened.data().active();
    assert_eq!(p.shelves[0].title, "First look");
    assert_eq!(p.shelves[0].titles, ["movie:tt10"]);
    let t = &p.titles[0];
    assert_eq!(t.art, format!("{base}/banner"));
    assert_eq!(
        home::card(t, true, false).image.unwrap(),
        format!("{base}/wide")
    );
    assert_eq!(
        home::card(t, true, true).logo.unwrap(),
        format!("{base}/logo")
    );
    assert_eq!(t.description, "Details");
    assert_eq!(home::hero_images(t).len(), 3);
}
