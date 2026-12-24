//! Synthetic add-on rows and read-only cache queries on loopback only.
//! This test binary never loads a peer library, requests a playable URL,
//! opens a peer session or submits a cloud change.
use kinno_windows::{
    integrations::debrid::{self, Job, Outcome, Provider},
    model::{Addon, Data, Episode, Profile, Progress, Source, Title, now},
    net,
    prefs::Key,
    providers, selection,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

const A: &str = "aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11";
const B: &str = "bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22";
const KEY: &str = "local-candidate-test";
fn origin(response: Value) -> (String, thread::JoinHandle<(String, Vec<u8>)>) {
    net::isolate();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let task = thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            if let Ok((stream, _)) = server.accept() {
                break stream;
            }
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(2));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        let mut block = [0u8; 1024];
        let (head, body) = loop {
            let n = socket.read(&mut block).unwrap();
            assert!(n > 0 && request.len() < 32768);
            request.extend_from_slice(&block[..n]);
            if let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8(request[..i].to_vec())
                    .unwrap()
                    .to_ascii_lowercase();
                let count = head
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length:")?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    })
                    .unwrap_or(0);
                if request.len() >= i + 4 + count {
                    break (head, request[i + 4..].to_owned());
                }
            }
        };
        let text = response.to_string();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",text.len(),text).unwrap();
        (head, body)
    });
    (url, task)
}
fn sample(rows: Value) -> (Data, Vec<Source>) {
    let (base, handle) = origin(json!({"streams":rows}));
    let addon = Addon {
        name: "Catalog".into(),
        enabled: true,
        manifest: format!("{base}/manifest.json"),
        ..Default::default()
    };
    let rows = providers::links(&net::client(3), &addon, "movie", "tt1100000").unwrap();
    let (head, body) = handle.join().unwrap();
    assert!(head.starts_with("get /stream/movie/tt1100000.json ") && body.is_empty());
    assert!(!head.contains("authorization") && !head.contains(KEY));
    let mut d = Data::default();
    d.active_mut().addons.push(addon);
    (d, rows)
}
fn enable(p: &mut Profile, cloud: bool, peers: bool) {
    p.settings.insert(Provider::Torbox.key().into(), KEY.into());
    p.settings.insert(debrid::ENABLED.into(), cloud.to_string());
    p.settings.insert("p2p_enabled".into(), peers.to_string());
}
fn media() -> Title {
    Title {
        id: "tt1100000".into(),
        kind: "movie".into(),
        episodes: vec![Episode {
            id: "tt1100000".into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn cached(key: &str, index: u32) -> Value {
    json!({"clientResolve":{"type":"debrid","isCached":true,"service":"torbox","infoHash":key,"fileIdx":index}})
}
fn direct() -> Value {
    json!({"url":"http://127.0.0.1:9/direct","infoHash":A,"name":"Direct","behaviorHints":{"proxyHeaders":{"request":{"X-Synthetic":"only-direct"}}}})
}
#[test]
fn explicit_profile_switches_and_direct_headers_are_independent() {
    let (mut d, raw) = sample(json!([
        {"infoHash":A,"name":"1080p","fileIdx":0},direct(),cached(B,1)
    ]));
    assert_eq!(raw.len(), 3);
    assert!(raw[0].peer.is_some() && raw[0].debrid.is_some() && raw[0].uri.is_empty());
    assert!(!providers::eligible(d.active(), &raw[0]));
    let direct = &raw[1];
    assert!(
        !selection::unresolved(direct)
            && direct.headers.len() == 1
            && direct.uri.ends_with("/direct")
    );
    for (cloud, peer, count) in [
        (false, false, 1),
        (false, true, 2),
        (true, false, 3),
        (true, true, 4),
    ] {
        enable(d.active_mut(), cloud, peer);
        let rows = providers::project(d.active(), raw.clone());
        assert_eq!(rows.len(), count);
        assert!(rows[0] == *direct);
        assert!(rows.iter().all(|s| providers::eligible(d.active(), s)));
        assert!(rows[1..].iter().all(|s| s.uri.is_empty()
            && !s.available()
            && s.headers.is_empty()
            && s.remote.is_empty()
            && (s.peer.is_some() ^ s.debrid.is_some())));
        if peer {
            assert!(rows.last().unwrap().peer.is_some())
        }
    }
    let rows = providers::project(d.active(), raw.clone());
    assert!(rows[1].detail.contains("unchecked"));
    assert!(rows[2].detail.contains("Cached"));
    assert!(rows[3].name.contains("Peer"));
    let mut another = Profile::new(2, "Other");
    enable(&mut another, true, true);
    assert!(rows[1..].iter().all(|s| !providers::eligible(&another, s)));
    d.active_mut().locked = true;
    assert_eq!(providers::project(d.active(), raw).len(), 1);
}
#[test]
fn invalid_mixed_or_authenticated_rows_are_never_downgraded() {
    let (mut d, raw) = sample(json!([
        {"url":"http://remote.invalid/blocked","infoHash":A},
        {"url":"file:///private","infoHash":A},
        {"ytId":"not-a-stream","infoHash":A},
        {"infoHash":A,"behaviorHints":{"proxyHeaders":{"request":{"Authorization":"Bearer PRIVATE"}}}},
        {"infoHash":A,"headers":{"Cookie":"PRIVATE"}},
        {"infoHash":A,"magnetUri":format!("magnet:?xt=urn:btih:{B}")},
        {"infoHash":A,"fileIdx":9,"url":format!("torrent://{A}/4")},
        {"infoHash":A,"clientResolve":{"type":"unsupported","isCached":true}},
        {"infoHash":A,"clientResolve":{"type":"debrid","service":"torbox","isCached":false}},
        {"infoHash":A,"behaviorHints":{"filename":"C:\\PRIVATE\\foo.mkv"}},
        {"url":format!("magnet:?xt=urn:btih:{A}&tr=https%3A%2F%2FPRIVATE"),"name":"https://PRIVATE","description":"Bearer PRIVATE","subtitles":[{"url":"http://127.0.0.1/PRIVATE"}],"behaviorHints":{"bingeGroup":"PRIVATE"}},
        {"infoHash":A,"clientResolve":{"type":"debrid","service":"premiumize","isCached":true}}
    ]));
    enable(d.active_mut(), true, true);
    assert_eq!(raw.len(), 2);
    assert!(raw[1].peer.is_none());
    let rows = providers::project(d.active(), raw);
    assert_eq!(rows.len(), 2);
    let saved = serde_json::to_string(&rows).unwrap();
    for value in ["PRIVATE", A, "magnet:", "http:", KEY] {
        assert!(!saved.contains(value))
    }
    assert!(rows.iter().all(|s| s.group.is_empty()
        && s.subtitles.is_empty()
        && s.remote.is_empty()
        && s.headers.is_empty()));
    let restored: Vec<Source> = serde_json::from_str(&saved).unwrap();
    assert!(
        restored
            .iter()
            .all(|s| !selection::unresolved(s) && !s.available())
    );
}
#[test]
fn duplicates_keep_file_and_method_identity_and_cache_evidence_without_using_slots() {
    let (mut d, raw) = sample(json!([
        {"infoHash":A.to_uppercase(),"fileIdx":0},
        {"url":format!("torrent://{A}/0")},
        {"url":format!("magnet:?xt=urn:btih:{A}&tr=ignored"),"fileIdx":"0"},
        cached(A,0),
        {"infoHash":A,"fileIdx":1},
        {"infoHash":B,"fileIdx":1}
    ]));
    enable(d.active_mut(), true, true);
    debrid::set_filter(d.active_mut(), debrid::MAX_RESULTS, "2").unwrap();
    let rows = providers::project(d.active(), raw.clone());
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].debrid.as_ref().unwrap().cached, Some(true));
    assert_eq!(rows.iter().filter(|s| s.peer.is_some()).count(), 3);
    let ids = rows
        .iter()
        .map(selection::identity)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 5);
    assert!(rows == providers::project(d.active(), raw));
    assert!(rows == providers::project(d.active(), rows.clone()));
}

#[test]
fn disabled_profiles_and_memory_or_fallback_never_auto_open_candidates() {
    let (mut d, raw) = sample(json!([{"infoHash":A},direct()]));
    enable(d.active_mut(), true, true);
    let mut t = media();
    t.episodes[0].sources = raw.clone();
    let p = d.active_mut();
    let key = t.episode_key(&t.episodes[0]);
    let rows = providers::project(p, raw);
    p.fetched.insert(key.clone(), rows.clone());
    assert_eq!(selection::choices(&d, &t, 0).len(), 3);
    d.active_mut().addons[0].enabled = false;
    assert_eq!(selection::choices(&d, &t, 0).len(), 1);
    d.active_mut().addons[0].enabled = true;
    Key::Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    Key::Fallback.set(&mut d, Some("true")).unwrap();
    Key::Reuse.set(&mut d, Some("true")).unwrap();
    let mut fake = rows[1..].to_vec();
    for row in &mut fake {
        row.group = "remember".into();
        row.uri = "http://127.0.0.1:9/injected".into();
        assert!(!selection::remember(d.active_mut(), &t, row));
        assert!(!providers::eligible(d.active(), row));
    }
    d.active_mut().progress.insert(
        key.clone(),
        Progress {
            updated_ms: now(),
            source_identity: selection::identity(&fake[0]),
            ..Default::default()
        },
    );
    assert!(selection::automatic(&d, &key, &fake, None).is_empty());
    assert!(selection::automatic_for(&d, &t, &t.episodes[0], &fake, Some("remember")).is_empty());
    assert!(!selection::preferred(&d, &t, &t.episodes[0], &fake, None));
    assert!(!selection::preferred(
        &d,
        &t,
        &t.episodes[0],
        &fake,
        Some("remember")
    ));
    assert_eq!(
        selection::automatic_for(&d, &t, &t.episodes[0], &rows, None),
        [0]
    );
    enable(d.active_mut(), false, false);
    assert_eq!(selection::choices(&d, &t, 0).len(), 1);
    assert!(Job::resolve(d.active(), &rows[1], &t.episodes[0]).is_err());
}

#[test]
fn cache_miss_removes_only_the_cloud_choice_and_never_opens_the_file() {
    let (mut d, raw) = sample(json!([{"infoHash":A},{"infoHash":B},direct()]));
    let p = d.active_mut();
    enable(p, true, true);
    let (base, thread) = origin(json!({"success":true,"data":{(A):{"size":1234567}}}));
    p.settings.insert("debrid_torbox_fixture".into(), base);
    assert!(Job::availability(p, &raw).is_err());
    let mut rows = providers::project(p, raw);
    let cloud = rows
        .iter()
        .filter(|s| s.debrid.is_some())
        .cloned()
        .collect::<Vec<_>>();
    assert!(Job::preflight(p, &cloud).unwrap().is_none());
    let job = Job::availability(p, &cloud).unwrap().unwrap();
    job.check_profile(p).unwrap();
    let result = job.run(&net::client(3), &AtomicBool::new(true)).unwrap();
    let (head, body) = thread.join().unwrap();
    assert!(head.starts_with("post /v1/api/torrents/checkcached?format=object "));
    assert!(head.contains("authorization: bearer local-candidate-test"));
    assert!(!head.contains("x-synthetic"));
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["hashes"],
        json!([A, B])
    );
    let Outcome::Availability(checked) = result.apply(p).unwrap() else {
        panic!()
    };
    assert_eq!(checked.len(), 1);
    let same = selection::identity(&rows[1]);
    providers::merge_availability(p, &mut rows, checked);
    assert_eq!(rows.len(), 4);
    assert_eq!(selection::identity(&rows[1]), same);
    assert!(rows[1].detail.contains("Cached") && !rows[1].detail.contains("unchecked"));
    assert!(rows[1].debrid.as_ref().unwrap().cached == Some(true) && rows[1].video_size == 1234567);
    assert_eq!(rows.iter().filter(|s| s.peer.is_some()).count(), 2);
    assert_eq!(rows[0].headers.len(), 1);
    assert!(Job::availability(p, &rows).unwrap().is_none());
}
#[test]
fn late_cache_response_cannot_cross_credentials_or_resume_after_disconnect() {
    let (mut d, raw) = sample(json!([{"infoHash":A}]));
    let p = d.active_mut();
    enable(p, true, false);
    let (base, thread) = origin(json!({"success":true,"data":{(A):{}}}));
    p.settings
        .insert("debrid_torbox_fixture".into(), base.clone());
    let rows = providers::project(p, raw.clone());
    let staged = Job::availability(p, &rows).unwrap().unwrap();
    let result = Job::availability(p, &rows)
        .unwrap()
        .unwrap()
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap();
    let _ = thread.join().unwrap();
    p.settings
        .insert(Provider::Torbox.key().into(), "replacement".into());
    assert!(staged.check_profile(p).is_err());
    assert!(!providers::eligible(p, &rows[0]));
    assert!(Job::resolve(p, &rows[0], &Episode::default()).is_err());
    debrid::disconnect(p, Provider::Torbox).unwrap();
    enable(p, true, false);
    p.settings.insert("debrid_torbox_fixture".into(), base);
    assert!(staged.check_profile(p).is_err());
    assert!(result.apply(p).is_err());
    assert!(
        staged
            .run(&net::client(3), &AtomicBool::new(true))
            .is_err_and(|e| e.contains("changed"))
    );
    assert!(providers::project(p, rows).is_empty());
    let new = providers::project(p, raw);
    assert_eq!(new.len(), 1);
    assert!(providers::eligible(p, &new[0]));
}
#[test]
fn cloud_resume_identity_is_private_stable_and_account_scoped() {
    let (base, thread) = origin(json!({"status":"success","files":[
        {"path":"/Shows/One.mkv","link":"https://example.invalid/file?key=one"},
        {"path":"/Shows/One.mkv","link":"https://example.invalid/file?key=two#chapter"},
        {"path":"/Shows/Two.mkv","link":"https://example.invalid/file?key=three"},
        {"id":"file-3","path":"/Shows/Three.mkv"},
        {"id":"file-3","path":"/Updated/Three.mkv"},
        {"id":"file-4","path":"/Shows/Three.mkv"},
        {"id":"bad1","path":"/Shows/Bearer PRIVATE.mp4"},
        {"id":"bad2","path":format!("/Shows/{KEY}.mp4")},
        {"id":"bad3","path":"https://example.invalid/secret/Video.mp4"}
    ]}));
    let mut p = Profile::new(1, "Viewer");
    p.settings
        .insert(Provider::Premiumize.key().into(), KEY.into());
    p.settings.insert("debrid_premiumize_fixture".into(), base);
    let job = Job::cloud(&p, Provider::Premiumize).unwrap();
    let Outcome::Cloud(rows) = job
        .run(&net::client(3), &AtomicBool::new(true))
        .unwrap()
        .apply(&mut p)
        .unwrap()
    else {
        panic!()
    };
    let (head, _) = thread.join().unwrap();
    assert!(head.starts_with("get /api/item/listall "));
    let ids = rows.iter().map(|r| r.identity()).collect::<Vec<_>>();
    assert_eq!(ids.len(), 6);
    assert!(
        ids.iter()
            .all(|v| v.len() == 64 && v.chars().all(|c| c.is_ascii_hexdigit()))
    );
    assert_eq!(ids[0], ids[1]);
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        4
    );
    let restored: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    assert!(Job::open(&restored, &rows[0]).is_err());
    p.settings
        .insert(Provider::Premiumize.key().into(), "other-account".into());
    assert!(Job::open(&p, &rows[0]).is_err());
}

#[test]
fn preview_uses_actual_label_language_and_preserves_unedited_choices() {
    let mut p = Profile::new(1, "Preview");
    enable(&mut p, true, false);
    p.settings.insert(
        debrid::PREFERENCES.into(),
        json!({"excludedResolutions":["P1080"]}).to_string(),
    );
    let before = p.clone();
    let name =
        r#"{stream.resolution} {service.shortName} {service.cached::istrue["Ready"||"Wait"]}"#;
    let desc = "{stream.quality} {stream.encode}\n{stream.size::bytes} {stream.seasonEpisode} {stream.duration::time}\n{stream.title::title} {stream.languages::join(' | ')}";
    assert_eq!(
        debrid::preview(&p, debrid::NAME, name).unwrap(),
        "1080p TB Ready"
    );
    assert_eq!(
        debrid::preview(&p, debrid::DESCRIPTION, desc).unwrap(),
        "WEB-DL HEVC\n2 GB S01E03 1h 2m\nSample EN | IT"
    );
    assert!(p == before);
    for raw in [
        "",
        "··",
        "   ",
        "{stream.unknown}",
        "Release {stream.unknown}",
        "{stream.size",
        "token=private",
        "Bearer PRIVATE",
        "https://example.invalid/",
        "magnet:?xt=secret",
        "Authorization: Basic abc",
        "{debrid_torbox_api_key}",
        KEY,
        &"x".repeat(513),
        &"{stream.filename}".repeat(300),
        &"Label\n".repeat(13),
    ] {
        let err = debrid::preview(&p, debrid::DESCRIPTION, raw).unwrap_err();
        assert!(!err.contains(KEY) && !err.contains("PRIVATE"));
    }
    assert!(debrid::preview(&p, debrid::SORT, "Title").is_err());
    p.settings
        .insert(Provider::Premiumize.key().into(), "other-synthetic".into());
    p.settings
        .insert(debrid::PREFERRED.into(), "premiumize".into());
    assert_eq!(
        debrid::preview(&p, debrid::NAME, name).unwrap(),
        "1080p PM Ready"
    );
    p.locked = true;
    assert!(debrid::preview(&p, debrid::NAME, name).is_err());
}

#[test]
fn mismatched_episode_and_wrong_batch_results_are_not_reused() {
    let mut offered = cached(A, 2);
    offered["clientResolve"]["season"] = json!(2);
    offered["clientResolve"]["episode"] = json!(3);
    let (mut d, raw) = sample(json!([offered,{"infoHash":B}]));
    enable(d.active_mut(), true, false);
    let rows = providers::project(d.active(), raw);
    let exact = rows
        .iter()
        .find(|r| r.debrid.as_ref().unwrap().cached == Some(true))
        .unwrap();
    let mut t = media();
    t.kind = "series".into();
    t.episodes[0].season = 2;
    t.episodes[0].number = 3;
    let key = t.episode_key(&t.episodes[0]);
    d.active_mut().fetched.insert(key, rows.clone());
    assert_eq!(selection::choices(&d, &t, 0).len(), 2);
    assert!(Job::resolve(d.active(), exact, &t.episodes[0]).is_ok());
    t.episodes[0].number = 4;
    assert_eq!(selection::choices(&d, &t, 0).len(), 1);
    assert!(Job::resolve(d.active(), exact, &t.episodes[0]).is_err());
    let mut batch = vec![exact.clone()];
    providers::merge_availability(d.active(), &mut batch, rows.clone());
    assert!(batch == vec![exact.clone()]);
    providers::merge_availability(d.active(), &mut batch, vec![exact.clone(), exact.clone()]);
    assert!(batch == vec![exact.clone()]);
}

#[test]
fn peer_hint_only_distinguishes_unindexed_files() {
    let same = |index: Option<u32>, name: &str| json!({"infoHash":A,"fileIdx":index,"behaviorHints":{"filename":name}});
    let (mut d, raw) = sample(json!([
        same(None, "Feature.mkv"),
        same(None, "feature.MKV"),
        same(None, "Second.mkv"),
        same(Some(3), "Feature.mkv"),
        same(Some(3), "Alternate.mkv"),
        same(Some(4), "Second.mkv")
    ]));
    enable(d.active_mut(), true, true);
    let rows = providers::project(d.active(), raw);
    let ids = rows
        .iter()
        .map(selection::identity)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(rows.iter().filter(|s| s.peer.is_some()).count(), 4);
    assert_eq!(rows.iter().filter(|s| s.debrid.is_some()).count(), 4);
    assert_eq!(ids.len(), 8);
}

#[test]
fn projected_template_keeps_preview_separators_and_rejects_private_legacy_text() {
    let (mut d, raw) = sample(json!([cached(A, 0)]));
    let p = d.active_mut();
    enable(p, true, false);
    let name = "Ready / {service.shortName}";
    let detail = "Video / {service.name}";
    p.settings.insert(debrid::NAME.into(), name.into());
    p.settings.insert(debrid::DESCRIPTION.into(), detail.into());
    let row = providers::project(p, raw.clone()).remove(0);
    assert!(
        row.name
            .ends_with(&debrid::preview(p, debrid::NAME, name).unwrap())
    );
    assert!(
        row.detail
            .ends_with(&debrid::preview(p, debrid::DESCRIPTION, detail).unwrap())
    );
    p.settings
        .insert(debrid::NAME.into(), format!("Echo {KEY}"));
    p.settings.insert(
        debrid::DESCRIPTION.into(),
        "https://example.invalid/private".into(),
    );
    let row = providers::project(p, raw).remove(0);
    assert!(!row.name.contains(KEY) && !row.detail.contains("private"));
}
