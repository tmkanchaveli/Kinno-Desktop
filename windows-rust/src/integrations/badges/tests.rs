use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

fn profile() -> Profile {
    Profile::new(1, "Synthetic")
}

fn legacy(url: &str, name: &str) -> Value {
    json!({"sourceUrl":url,"filters":[{"name":name,"pattern":"test"}],"groups":[]})
}
fn saved(imports: Value) -> Profile {
    let mut p = profile();
    p.settings.insert(
        RULES.into(),
        json!({"imports":imports,"future":"keep"}).to_string(),
    );
    p
}
fn stream(name: &str) -> Source {
    Source {
        name: name.into(),
        ..Default::default()
    }
}

#[test]
fn migration_is_slot_local_inert_and_preserves_future_modes() {
    let mut p = profile();
    let original = legacy("https://private.invalid/a?sig=SECRET", "ONE");
    let mut copy = Legacy::new();
    let current = copy
        .entry("nuvio_stream_badge_settings".into())
        .or_default();
    for (key, val) in [
        (SIZE, "false"),
        (PLAYER, "true"),
        (LOGO, "true"),
        (PLACEMENT, "sideways"),
        (BACKGROUND, "CINEMATIC"),
        (PLAYER_SOURCE, "https://private.invalid/unknown"),
        (RULES, "{bad"),
    ] {
        current.insert(format!("{key}_1"), val.into());
    }
    current.insert(
        format!("{RULES}_2"),
        legacy("https://private.invalid/b", "TWO").to_string(),
    );
    copy.entry("nuvio_debrid_settings".into())
        .or_default()
        .insert("debrid_stream_badge_rules_1".into(), original.to_string());
    let before = copy.clone();
    crate::integrations::migrate(&mut p, &copy).unwrap();
    let s = Settings::read(&p);
    assert!(!s.size && s.player && s.logo && !s.top && s.cinematic);
    assert_eq!(s.player_source, None);
    assert!(!format!("{s:?}").contains("private"));
    assert_eq!(p.settings[RULES], original.to_string());
    assert_eq!(p.settings[PLACEMENT], "sideways");
    assert_eq!(p.settings[PLAYER_SOURCE], "https://private.invalid/unknown");
    assert_eq!(Engine::new(&p).list(&stream("test")).labels, ["ONE"]);
    let mut other = Profile::new(2, "Other");
    migrate(&mut other, &copy);
    assert_eq!(Engine::new(&other).list(&stream("test")).labels, ["TWO"]);
    assert!(!Settings::read(&other).player);
    other.settings.insert(SIZE.into(), "false".into());
    migrate(&mut other, &copy);
    assert_eq!(other.settings[SIZE], "false");
    assert_eq!(copy, before);
}

#[test]
fn list_and_player_choices_are_independent_normalized_and_persistent() {
    let mut p = saved(json!([
        legacy(" https://example.invalid/A ", "old"),
        legacy("https://example.invalid/B", "B"),
        legacy("https://example.invalid/C", "C"),
        legacy("https://example.invalid/D", "D"),
        legacy("https://EXAMPLE.invalid/a", "A")
    ]));
    let before = Settings::read(&p);
    assert_eq!(before.imports.len(), 3);
    assert!(before.imports[0].active && before.imports.iter().filter(|s| s.active).count() == 1);
    assert!(before.size && !before.player && !before.cinematic && !before.logo && !before.top);
    assert!(Job::import(&p, "http://127.0.0.1:9/new").is_err());
    let source = stream("test");
    let a = Engine::new(&p);
    assert_eq!(a.list(&source).labels, ["A"]);
    assert_eq!(a.player(&source, "test"), Projection::default());
    activate(&mut p, 1).unwrap();
    p.settings.insert(PLAYER.into(), "true".into());
    set_player_source(&mut p, Some(2)).unwrap();
    let restored: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    let b = Engine::new(&restored);
    assert_eq!(b.list(&source).labels, ["B"]);
    assert_eq!(b.player(&source, "").labels, ["C"]);
    assert!(!a.current(&p) && !b.current(&p));
    remove(&mut p, 2).unwrap();
    assert!(!p.settings.contains_key(PLAYER_SOURCE));
    assert_eq!(Engine::new(&p).player(&source, "").labels, ["B"]);
    remove(&mut p, 1).unwrap();
    assert_eq!(Engine::new(&p).list(&source).labels, ["A"]);
    let current = p.settings.clone();
    assert!(
        remove(&mut p, 3).is_err()
            && activate(&mut p, 3).is_err()
            && set_player_source(&mut p, Some(4)).is_err()
    );
    assert_eq!(p.settings, current);
    remove(&mut p, 0).unwrap();
    assert!(Settings::read(&p).imports.is_empty());
    assert_eq!(
        serde_json::from_str::<Value>(&p.settings[RULES]).unwrap()["future"],
        "keep"
    );
}

#[test]
fn original_candidates_merge_without_persisting_playback_secrets() {
    let p = saved(json!([{"sourceUrl":"https://example.invalid/u","filters":[
        {"name":"WEB","pattern":"(?i)web-dl"},
        {"name":"REMUX","pattern":r"(?i)\bremux\b"},
        {"name":"PLUGIN","pattern":"plugin-source"},
        {"name":"TrueHD","pattern":"(?i)truehd"},
        {"name":"NOT SAFE","pattern":"(?i)secret"},
        {"name":"AUDIO","pattern":"DTS FLAC 7.1"}
    ]}]));
    let engine = Engine::new(&p);
    for (data, label) in [
        (json!({"name":"Movie.2026.1080p.WEB-DL-GRP"}), "WEB"),
        (
            json!({"behaviorHints":{"filename":"Movie.2026.2160p.REMUX-GRP.mkv"}}),
            "REMUX",
        ),
        (json!({"sourceName":"plugin-source"}), "PLUGIN"),
        (
            json!({"debridCacheStatus":{"cachedName":"Movie.2026.TrueHD.7.1-GRP.mkv"}}),
            "TrueHD",
        ),
        (
            json!({"clientResolve":{"stream":{"raw":{"parsed":{"audio":["DTS","FLAC"],"channels":["7.1"]}}}}}),
            "AUDIO",
        ),
    ] {
        let source = Source {
            badge_inputs: inputs("Test", &data),
            ..Default::default()
        };
        assert_eq!(engine.list(&source).labels, [label]);
        assert!(
            serde_json::to_value(&source)
                .unwrap()
                .get("badge_inputs")
                .is_none()
        );
    }
    let bad = json!({"name":"https://host.invalid/secret","title":"x?token=SECRET","description":"Bearer SECRET",
        "url":"https://host.invalid/secret","infoHash":"secret","sourceName":"C:\\Private\\SECRET",
        "behaviorHints":{"bingeGroup":"secret","filename":"file:///SECRET","proxyHeaders":{"request":{"Cookie":"SECRET"}}}});
    assert!(inputs("/secret", &bad).is_empty());
    let unknown = Source {
        uri: "https://host.invalid/secret.mkv?key=secret".into(),
        name: "secret.mkv".into(),
        headers: vec![("Authorization".into(), "SECRET".into())],
        provider: "secret".into(),
        group: "secret".into(),
        filename: "secret.mkv".into(),
        detail: "file:///secret".into(),
        ..Default::default()
    };
    assert!(engine.list(&unknown).labels.is_empty());
}

#[test]
fn player_uses_decoder_group_first_while_list_joins_fields_in_file_order() {
    let mut p = saved(json!([{"sourceUrl":"https://example.invalid/1","filters":[
        {"name":"1080p","pattern":"1080p","groupId":"video"},
        {"name":"Dolby Vision","pattern":"(?i)dv","imageURL":"https://example.invalid/logo.png"},
        {"name":"duplicate","pattern":"DV","imageURL":"https://EXAMPLE.invalid/LOGO.png"},
        {"name":"4K","pattern":"2160p","groupId":"video"},
        {"name":"HEVC","pattern":"H265"},
        {"name":"hevc","pattern":"H265"},
        {"name":"mixed","pattern":"DV H265"},
        {"name":"off","pattern":"DV","isEnabled":false},
        {"name":"broken","pattern":"("}
    ]}]));
    p.settings.insert(PLAYER.into(), "true".into());
    let engine = Engine::new(&p);
    let mut source = Source {
        badge_inputs: vec!["1080p  \n DV".into(), "H265".into()],
        video_size: 1024 * 1024 * 1536,
        ..Default::default()
    };
    let result = engine.list(&source);
    assert_eq!(result.labels, ["1080p", "Dolby Vision", "HEVC", "mixed"]);
    assert_eq!(result.facts, ["1080p", "Dolby Vision", "HEVC"]);
    assert_eq!(result.size, "1.5 GB");
    assert_eq!(
        engine.player(&source, "2160p").labels,
        ["Dolby Vision", "4K", "HEVC"]
    );
    assert_eq!(engine.settings().imports[0].skipped, 1);
    source.video_size = 1024 * 1024 * 350;
    assert_eq!(engine.list(&source).size, "350 MB");
    p.settings.insert(SIZE.into(), "false".into());
    p.settings.insert(PLACEMENT.into(), "top".into());
    let small = Engine::new(&p);
    assert!(small.settings().top && small.list(&source).size.is_empty());
    assert!(!engine.current(&p) && small.current(&p));
    assert!(Plan::new(&p).compile(&AtomicBool::new(false)).is_err());
}

// A single accepted loopback request. No external badge service, user state
// or global review-mode flag is used by these tests.
fn fixture(
    status: &'static str,
    extra: &'static str,
    body: String,
    wait: Duration,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!(
        "http://{}/badges?key=synthetic",
        listener.local_addr().unwrap()
    );
    let handle = thread::spawn(move || {
        let stop = Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(Instant::now() < stop);
            thread::sleep(Duration::from_millis(1));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut request).unwrap() > 0 && request.len() < 8192);
        }
        assert!(request.starts_with("GET /badges?key=synthetic HTTP/1.1"));
        let lower = request.to_ascii_lowercase();
        for disallowed in [
            "authorization:",
            "cookie:",
            "referer:",
            "private-credential",
        ] {
            assert!(!lower.contains(disallowed));
        }
        thread::sleep(wait);
        let _ = write!(
            socket,
            "HTTP/1.1 {status}\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
    });
    (address, handle)
}

fn payload() -> String {
    json!({"sourceUrl":"https://not-the-source.invalid/private","isActive":false,
        "filters":[{"borderColor":"#27C04F","groupId":"media","id":"remux",
          "imageURL":"https://example.invalid/remux.png","isEnabled":true,
          "name":" REMUX ","pattern":r"(?i)\bremux\b","tagColor":"#27C04F","tagStyle":"filled",
          "textColor":"#FFFFFF","type":"filter","future":12},
          {"name":"disabled","pattern":"REMUX","isEnabled":false},
          {"name":"invalid","pattern":"("},{"name":null,"pattern":null},
          {"name":"private=https://secret.invalid","pattern":"REMUX"}],
        "groups":[{"color":"#96CEB4","id":"media","isExpanded":true,"name":"Media Source"}]
    })
    .to_string()
}

#[test]
fn reviewed_loopback_import_replaces_only_the_requested_source() {
    let (address, worker) = fixture("200 OK", "", payload(), Duration::ZERO);
    let mut p = saved(json!([
        legacy("a", "A"),
        legacy(&address, "B"),
        legacy("c", "C")
    ]));
    p.settings
        .insert("other_secret".into(), "private-credential".into());
    let original = p.settings.clone();
    let review = Job::refresh(&p, 1)
        .unwrap()
        .run(&net::client(2), &AtomicBool::new(true))
        .unwrap();
    worker.join().unwrap();
    assert_eq!(p.settings, original);
    assert_eq!(
        review.summary,
        Summary {
            label: "Badge set 2".into(),
            examples: vec!["REMUX".into()],
            enabled: 1,
            skipped: 3,
            active: false
        }
    );
    review.apply(&mut p).unwrap();
    let saved = Rules::read(&p.settings).unwrap();
    assert_eq!(saved.entries.len(), 3);
    assert_eq!(source(&saved.entries[1]), address);
    assert_eq!(saved.entries[1]["filters"][0]["future"], 12);
    assert_eq!(saved.entries[1]["groups"][0]["name"], "Media Source");
    assert_eq!(source(&saved.entries[0]), "a");
    assert_eq!(source(&saved.entries[2]), "c");
    assert_eq!(saved.entries[0]["isActive"],true);
    assert_eq!(saved.entries[1]["isActive"],false);
    activate(&mut p,1).unwrap();
    assert_eq!(
        Engine::new(&p).list(&stream("2026.Remux")).labels,
        ["REMUX"]
    );
    assert!(!format!("{:?}", Settings::read(&p)).contains("synthetic"));
}

#[test]
fn delayed_replies_cannot_repopulate_a_removed_or_relocked_profile() {
    for test in 0..4 {
        let (address, worker) = fixture("200 OK", "", payload(), Duration::ZERO);
        let mut p = saved(json!([legacy("test", "A")]));
        let review = Job::import(&p, &address)
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(true))
            .unwrap();
        worker.join().unwrap();
        match test {
            0 => remove(&mut p, 0).unwrap(),
            1 => p = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap(),
            2 => p.slot = 2,
            _ => {
                p.locked = true;
                assert!(Settings::read(&p).imports.is_empty());
                assert!(Job::refresh(&p, 0).is_err() && activate(&mut p, 0).is_err());
            }
        }
        let before = p.settings.clone();
        assert!(review.apply(&mut p).is_err());
        assert_eq!(p.settings, before);
    }
}

#[test]
fn invalid_payloads_and_redirects_leave_existing_rules_intact() {
    let p = saved(json!([legacy("https://example.invalid/a", "OLD")]));
    let before = p.settings.clone();
    for (code, headers, body) in [
        ("200 OK", "", "synthetic-private-diagnostic".into()),
        (
            "200 OK",
            "",
            json!({"filters":[{"pattern":"(", "name":"SECRET"}]}).to_string(),
        ),
        (
            "200 OK",
            "",
            json!({"filters":[{"pattern":2,"name":"SECRET"}]}).to_string(),
        ),
        (
            "200 OK",
            "",
            json!({"filters":[{"pattern":"x","name":"SECRET","isEnabled":"false"}]}).to_string(),
        ),
        (
            "200 OK",
            "",
            json!({"filters":[{"pattern":"x","name":"SECRET"}],"groups":{}}).to_string(),
        ),
        (
            "200 OK",
            "",
            json!({"filters":vec![json!({"name":"SECRET","pattern":"x"});MAX_FILTERS+1]})
                .to_string(),
        ),
        ("200 OK", "", "x".repeat(MAX_BYTES + 1)),
        (
            "302 Found",
            "Location: http://127.0.0.1:9/other?SECRET\r\n",
            payload(),
        ),
        ("401 Unauthorized", "", "SECRET".into()),
        ("206 Partial Content", "", payload()),
    ] {
        let (address, worker) = fixture(code, headers, body, Duration::ZERO);
        let result = Job::import(&p, &address)
            .unwrap()
            .run(&net::client(2), &AtomicBool::new(true));
        worker.join().unwrap();
        let message = result.err().unwrap();
        assert!(
            !message.contains("synthetic")
                && !message.contains("SECRET")
                && !message.contains("127.0.0.1")
        );
        assert_eq!(p.settings, before);
    }
}

#[test]
fn cancellation_and_explicit_timeouts_never_produce_a_review() {
    let p = profile();
    for bad in [
        "file:///badges",
        "http://external.invalid",
        "http://a@127.0.0.1:9/t",
        "http://127.0.0.1:9/#secret",
        "https://a.invalid/ has space",
    ] {
        assert!(Job::import(&p, bad).is_err());
    }
    let alive = AtomicBool::new(false);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!("http://{}/badges", listener.local_addr().unwrap());
    assert!(
        Job::import(&p, &address)
            .unwrap()
            .run(&net::client(1), &alive)
            .is_err()
    );
    alive.store(true, Ordering::Release);
    assert!(
        Job::import(&p, &address)
            .unwrap()
            .run(&ureq::Agent::new_with_defaults(), &alive)
            .is_err()
    );
    assert!(listener.accept().is_err());
    let (address, worker) = fixture("200 OK", "", payload(), Duration::from_millis(450));
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_millis(120)))
            .max_redirects(0)
            .build(),
    );
    let start = Instant::now();
    let err = Job::import(&p, &address)
        .unwrap()
        .run(&agent, &alive)
        .err()
        .unwrap();
    let elapsed = start.elapsed();
    worker.join().unwrap();
    assert!(elapsed < Duration::from_millis(430) && err.contains("too long"));
    assert!(p.settings.is_empty());
}
