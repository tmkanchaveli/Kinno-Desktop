//! Synthetic HTTP contract tests. These never load a media engine or user data.
use kinno_windows::{
    model::{Episode, Profile, Title},
    net,
    servers::{self, Connection, Item, Lookup, PlayMethod, Reporter, Request},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
type Headers = BTreeMap<String, String>;
const TEST_TOKEN: &str = "synthetic-media-credential";
struct Call {
    verb: String,
    path: String,
    query: Headers,
    headers: Headers,
    body: Value,
}
struct Reply {
    code: u16,
    mime: &'static str,
    data: Vec<u8>,
    extra: &'static str,
}
fn bytes(mime: &'static str, data: &[u8]) -> Reply {
    Reply {
        code: 200,
        mime,
        data: data.to_vec(),
        extra: "",
    }
}
fn ok(data: Value) -> Reply {
    bytes("application/json", data.to_string().as_bytes())
}
fn fail(code: u16) -> Reply {
    Reply {
        code,
        ..ok(json!({}))
    }
}
struct Fixture {
    profile: Profile,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    calls: Arc<Mutex<Vec<Call>>>,
}
impl Fixture {
    fn new(provider: &'static str, handler: impl Fn(&Call) -> Reply + Send + 'static) -> Self {
        net::isolate();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/base", listener.local_addr().unwrap());
        let mut profile = Profile::new(1, "Study");
        profile.servers.push(serde_json::from_value(json!({
            "id":"conn","providerId":provider,"name":"Server","remoteUserId":"alex","remoteServerId":"home",
            "userName":"Study","credentialRef":"private-1","token":TEST_TOKEN,"device":"kinno-fixture","address":base,
            "libraries":[{"id":"film","name":"Film","kind":"MOVIE"},{"id":"tv","name":"Series","kind":"SERIES"},
                {"id":"other","name":"Disabled","kind":"MIXED","selected":false}]
        })).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let closed = stop.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let worker = thread::spawn(move || {
            while !closed.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut input = BufReader::new(&socket);
                let mut request = String::new();
                input.read_line(&mut request).unwrap();
                let mut words = request.split_ascii_whitespace();
                let verb = words.next().unwrap().to_string();
                assert!(
                    !request.contains(TEST_TOKEN)
                        && !request.to_ascii_lowercase().contains("api_key")
                );
                let url =
                    url::Url::parse(&format!("http://127.0.0.1{}", words.next().unwrap())).unwrap();
                let prefix = if provider == "emby" {
                    "/base/emby"
                } else {
                    "/base"
                };
                let path = url.path().strip_prefix(prefix).unwrap().replace("%3A", ":");
                let query = url
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect::<Headers>();
                assert!(
                    query
                        .iter()
                        .all(|(k, v)| !k.contains(TEST_TOKEN) && !v.contains(TEST_TOKEN))
                );
                let mut headers = Headers::new();
                loop {
                    let mut line = String::new();
                    input.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    let (k, v) = line.split_once(':').unwrap();
                    headers.insert(k.to_ascii_lowercase(), v.trim().to_owned());
                }
                let auth = if provider == "emby" {
                    "x-emby-authorization"
                } else {
                    "authorization"
                };
                let authorization = headers.remove(auth).unwrap();
                if matches!(
                    path.as_str(),
                    "/System/Info/Public" | "/Users/AuthenticateByName"
                ) {
                    assert!(!authorization.contains("Token="));
                } else {
                    assert!(authorization.contains(TEST_TOKEN));
                }
                assert!(
                    !headers.contains_key("authorization")
                        && !headers.contains_key("x-emby-authorization")
                        && !headers.contains_key("cookie")
                );
                let n = headers
                    .get("content-length")
                    .map(|s| s.parse::<usize>().unwrap())
                    .unwrap_or(0);
                assert!(n < 65536);
                let mut body = vec![0; n];
                input.read_exact(&mut body).unwrap();
                assert!(!String::from_utf8_lossy(&body).contains(TEST_TOKEN));
                let body = if n > 0 {
                    serde_json::from_slice(&body).unwrap()
                } else {
                    Value::Null
                };
                let call = Call {
                    verb,
                    path,
                    query,
                    headers,
                    body,
                };
                let reply = handler(&call);
                let head = call.verb == "HEAD";
                recorded.lock().unwrap().push(call);
                let _ = write!(
                    socket,
                    "HTTP/1.1 {} Fixture\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                    reply.code,
                    reply.mime,
                    reply.data.len(),
                    reply.extra
                );
                if !head {
                    let _ = socket.write_all(&reply.data);
                }
            }
        });
        Self {
            profile,
            stop,
            thread: Some(worker),
            calls,
        }
    }
    fn server(&self) -> &Connection {
        &self.profile.servers[0]
    }
    fn request(&self) -> Request {
        Request::for_profile(&self.profile).unwrap()
    }
    fn candidate(&self) -> servers::Candidate {
        let item = Item {
            connection: "conn".into(),
            id: "e:2".into(),
            library: "tv".into(),
            ..Default::default()
        };
        let mut sources = self.server().versions(&net::client(2), &item).unwrap();
        assert_eq!(sources.len(), 2);
        for s in &sources {
            let serialized = serde_json::to_string(s).unwrap();
            assert!(
                !serialized.contains(TEST_TOKEN)
                    && !serialized.contains("private-folder")
                    && !serialized.contains("://")
            );
        }
        sources.remove(1).server.unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap()
        }
    }
}
fn editions(id: &str) -> Reply {
    ok(json!({"Id":id,"MediaSources":[
        {"Id":"a","Name":"First","Container":"mp4"},
        {"Id":"b","Name":"Festival","Container":"mkv","Path":"D:\\private-folder\\Synthetic.mkv","MediaStreams":[{"Type":"Audio","DisplayTitle":"English"}]}
    ]}))
}
fn prepare(call: &Call, mode: &str) -> Reply {
    assert_eq!(call.verb, "POST");
    let b = &call.body;
    assert_eq!(b["UserId"], "alex");
    assert_eq!(b["MediaSourceId"], "b");
    assert_eq!(call.query["mediaSourceId"], "b");
    assert_eq!(
        call.query["enableDirectPlay"],
        b["EnableDirectPlay"].to_string()
    );
    assert_eq!(b["EnableTranscoding"], true);
    assert_eq!(b["MaxStreamingBitrate"], 1_000_000_000);
    assert_eq!(
        b["DeviceProfile"]["MaxStreamingBitrate"],
        b["MaxStreamingBitrate"]
    );
    assert_eq!(call.query["maxStreamingBitrate"], "1000000000");
    assert_eq!(
        b["DeviceProfile"]["TranscodingProfiles"][0]["Protocol"],
        "hls"
    );
    let mut link = format!(
        "/Videos/e:2/master.m3u8?api_key={TEST_TOKEN}&PlaySessionId=session&MediaSourceId=b&TranscodeReasons=VideoCodecNotSupported%2CAudioChannelsNotSupported"
    );
    for (field, key) in [
        ("AudioStreamIndex", "audioStreamIndex"),
        ("SubtitleStreamIndex", "subtitleStreamIndex"),
    ] {
        if let Some(n) = b[field].as_u64() {
            assert_eq!(call.query[key], n.to_string());
            link.push_str(&format!("&{field}={n}"))
        } else {
            assert!(!call.query.contains_key(key))
        }
    }
    if mode == "forced-caption" {
        link.push_str("&SubtitleStreamIndex=4");
    }
    if mode == "outside" {
        link = "http://127.0.0.1:1/Videos/e:2/master.m3u8".into()
    }
    if mode == "other" {
        link = "/Videos/other/master.m3u8".into()
    }
    if mode == "denied" {
        return ok(json!({"ErrorCode":"NotAllowed"}));
    }
    ok(json!({"PlaySessionId":"session","MediaSources":[{
        "Id":if mode=="wrong"{"a"}else{"b"},"SupportsDirectPlay":mode=="direct","SupportsDirectStream":mode=="stream",
        "TranscodingUrl":link,"DefaultAudioStreamIndex":1,"MediaStreams":[
            {"Type":"Audio","Index":1,"DisplayTitle":"English","Language":"eng"},
            {"Type":"Audio","Index":2,"DisplayTitle":"Georgian","Language":"kat"},
            {"Type":"Subtitle","DeliveryMethod":"External","Index":3,"DeliveryUrl":"/Videos/e:2/b/Subtitles/3/Stream.srt?api_key=removed"},
            {"Type":"Subtitle","DeliveryMethod":"Encode","Index":4,"DisplayTitle":"English image"},
            {"Type":"Subtitle","DeliveryMethod":"External","Index":9,"DeliveryUrl":"http://127.0.0.1:1/secret"},
            {"Type":"Subtitle","DeliveryMethod":"External","Index":8,"DeliveryUrl":"/Videos/e:2/b/Subtitles/7/Stream.srt"}
        ]
    }]}))
}

fn read(agent: &ureq::Agent, uri: &str) -> String {
    let mut response = agent.get(uri).call().unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let text = response.body_mut().read_to_string().unwrap();
    assert!(!text.contains(TEST_TOKEN) && !text.contains("api_key") && !text.contains("/base/"));
    text
}
fn standard(call: &Call, mode: &str) -> Reply {
    match call.path.as_str(){
        "/Items/e:2"|"/Users/alex/Items/e:2"=>editions("e:2"),
        "/Items/e:2/PlaybackInfo"=>prepare(call,mode),
        "/Videos/e:2/stream"=>{
            assert_eq!(call.query["mediaSourceId"],"b");assert_eq!(call.query["playSessionId"],"session");
            assert_eq!(call.headers["range"],"bytes=1-3");
            Reply{code:206,extra:"Content-Range: bytes 1-3/8\r\nSet-Cookie: never=copy\r\n",..bytes("video/mp4",b"abc")}
        }
        "/Videos/e:2/b/Subtitles/3/Stream.srt"=>bytes("application/x-subrip",b"Caption"),
        "/Videos/e:2/master.m3u8"=>bytes("application/vnd.apple.mpegurl",b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1200000\nmain.m3u8?api_key=discard\n"),
        "/Videos/e:2/main.m3u8"=>bytes("application/vnd.apple.mpegurl",b"#EXTM3U\n#EXT-X-MAP:URI=\"hls1/main/initial.mp4\"\n#EXTINF:3,\nhls1/main/1.ts\n#EXT-X-ENDLIST\n"),
        "/Videos/e:2/hls1/main/1.ts"=>bytes("video/mp2t",b"Synthetic data"),
        "/Videos/e:2/hls1/main/initial.mp4"=>bytes("video/mp4",b"Synthetic initialization"),
        p if p.starts_with("/Sessions/Playing")=>fail(204),
        _=>panic!("Unexpected request")
    }
}
#[test]
fn negotiation_direct_then_fallback_with_same_item_and_private_routes() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |c| standard(c, "direct"));
        let target = f.candidate();
        assert_eq!(f.calls.lock().unwrap().len(), 1);
        let a = net::client(2);
        let alive = AtomicBool::new(true);
        let direct = f
            .server()
            .prepare_with(&a, &target, 0., &f.request(), &alive)
            .unwrap();
        direct.check_profile(&f.profile).unwrap();
        assert_eq!(direct.info.method, PlayMethod::DirectPlay);
        assert!(direct.info.audio.is_empty() && direct.info.burn_in.is_empty());
        assert!(direct.info.switch_audio(2).is_err());
        assert!(direct.uri.starts_with("http://127.0.0.1:") && !direct.uri.contains(TEST_TOKEN));
        let mut response = a
            .get(&direct.uri)
            .header("Range", "bytes=1-3")
            .call()
            .unwrap();
        assert_eq!(response.status().as_u16(), 206);
        assert!(response.headers().get("set-cookie").is_none());
        assert_eq!(response.body_mut().read_to_string().unwrap(), "abc");
        assert_eq!(direct.subtitles.len(), 1);
        assert_eq!(read(&a, &direct.subtitles[0]), "Caption");
        let request = direct.info.fallback().unwrap();
        let stale = direct.uri.clone();
        drop(direct);
        thread::sleep(Duration::from_millis(35));
        assert!(a.get(&stale).call().is_err());
        let transcode = f
            .server()
            .prepare_with(&a, &target, 23.25, &request, &alive)
            .unwrap();
        assert!(transcode.info.fallback().is_none());
        assert_eq!(transcode.info.method, PlayMethod::Transcode);
        assert_eq!(
            transcode.info.reasons,
            ["VideoCodecNotSupported", "AudioChannelsNotSupported"]
        );
        assert_eq!(
            f.calls.lock().unwrap().last().unwrap().body["StartTimeTicks"],
            232500000
        );
        let master = read(&a, &transcode.uri);
        let playlist = read(&a, master.lines().last().unwrap());
        let init = playlist.lines().nth(1).unwrap().split('"').nth(1).unwrap();
        assert_eq!(read(&a, init), "Synthetic initialization");
        assert_eq!(read(&a, playlist.lines().nth(3).unwrap()), "Synthetic data");
    }
}

#[test]
fn server_track_changes_preserve_the_other_track_and_reject_wrong_target() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |c| standard(c, "stream"));
        let target = f.candidate();
        let a = net::client(2);
        let active = AtomicBool::new(true);
        let prepare = |req: &Request| {
            f.server()
                .prepare_with(&a, &target, 1., req, &active)
                .unwrap()
        };
        let first = prepare(&f.request());
        assert_eq!(first.info.method, PlayMethod::DirectStream);
        assert!(first.info.audio[0].selected && first.info.fallback().is_none());
        assert_eq!(first.info.audio[1].language, "kat");
        assert!(first.info.switch_subtitle(Some(3)).is_err());
        assert!(first.info.switch_audio(9).is_err());
        let second = prepare(&first.info.switch_subtitle(Some(4)).unwrap());
        assert!(second.info.audio[0].selected && second.info.burn_in[0].selected);
        let third = prepare(&second.info.switch_audio(2).unwrap());
        assert!(third.info.audio[1].selected && third.info.burn_in[0].selected);
        let fourth = prepare(&third.info.switch_subtitle(None).unwrap());
        assert!(fourth.info.audio[1].selected && !fourth.info.burn_in[0].selected);
        let mut other = target.clone();
        other.edition = "a".into();
        let req = fourth.info.switch_audio(1).unwrap();
        assert!(
            f.server()
                .prepare_with(&a, &other, 0., &req, &active)
                .is_err()
        );
        assert_eq!(f.calls.lock().unwrap().len(), 5);
    }
}

#[test]
fn denial_changed_edition_and_outside_links_cannot_leak_credentials_or_switch_items() {
    for mode in ["outside", "other", "denied", "wrong"] {
        let f = Fixture::new("jellyfin", move |c| standard(c, mode));
        let target = f.candidate();
        let error = f
            .server()
            .prepare(&net::client(2), &target, 0.)
            .err()
            .unwrap();
        assert!(!error.contains(TEST_TOKEN) && !error.contains("http"));
        assert_eq!(f.calls.lock().unwrap().len(), 2)
    }
}

#[test]
fn stale_viewers_changed_credentials_disabled_libraries_and_cancelled_work_do_not_prepare() {
    let f = Fixture::new("emby", |c| standard(c, "direct"));
    let target = f.candidate();
    let a = net::client(2);
    assert!(
        f.server()
            .prepare_with(&a, &target, 0., &f.request(), &AtomicBool::new(false))
            .is_err()
    );
    assert!(f.server().prepare(&a, &target, f64::NAN).is_err());
    let prepared = f
        .server()
        .prepare_with(&a, &target, 0., &f.request(), &AtomicBool::new(true))
        .unwrap();
    prepared.check_profile(&f.profile.clone()).unwrap();
    let reopened: Profile =
        serde_json::from_value(serde_json::to_value(&f.profile).unwrap()).unwrap();
    assert!(prepared.check_profile(&reopened).is_err());
    let mut replacement = f.profile.clone();
    replacement.viewer_lifetime = Arc::new(());
    assert!(prepared.info.check_profile(&replacement).is_err());
    let mut other = f.profile.clone();
    other.slot += 1;
    assert!(prepared.check_profile(&other).is_err());
    let mut other = f.profile.clone();
    other.locked = true;
    assert!(Request::for_profile(&other).is_err() && prepared.check_profile(&other).is_err());
    for key in [
        "token",
        "remoteServerId",
        "remoteUserId",
        "credentialRef",
        "address",
        "id",
    ] {
        let mut wire = serde_json::to_value(f.server()).unwrap();
        wire[key] = json!("changed");
        let mut p = f.profile.clone();
        p.servers[0] = serde_json::from_value(wire).unwrap();
        assert!(prepared.check_profile(&p).is_err());
        assert!(p.servers[0].prepare(&a, &target, 0.).is_err());
    }
    let mut other = f.profile.clone();
    other.servers[0].libraries[1].selected = false;
    assert!(prepared.check_profile(&other).is_err());
    assert!(other.servers[0].versions(&a, &target.item).is_err());
    assert!(other.servers[0].prepare(&a, &target, 0.).is_err());
    let mut other = f.profile.clone();
    other.servers[0].enabled = false;
    assert!(prepared.check_profile(&other).is_err());
    assert!(other.servers[0].versions(&a, &target.item).is_err());
    assert_eq!(f.calls.lock().unwrap().len(), 2);
}

#[test]
fn unregistered_paths_forwarded_headers_redirects_and_external_hls_are_rejected() {
    for mode in ["redirect", "external", "nested", "unknown", "key"] {
        let f = Fixture::new("jellyfin", move |c| {
            if c.path != "/Videos/e:2/master.m3u8" {
                return standard(c, "stream");
            }
            let content: &[u8] = match mode {
                "redirect" => {
                    return Reply {
                        extra: "Location: /base/not-authorized\r\n",
                        ..fail(302)
                    };
                }
                "external" => b"#EXTM3U\nhttp://127.0.0.1:1/Videos/e:2/direct.ts\n",
                "nested" => {
                    b"#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,URI=\"https://outside.invalid/file\"\n"
                }
                "unknown" => b"#EXTM3U\n../../Users/AuthenticateByName\n",
                "key" => b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n",
                _ => unreachable!(),
            };
            bytes("application/vnd.apple.mpegurl", content)
        });
        let a = net::client(2);
        let prepared = f.server().prepare(&a, &f.candidate(), 0.).unwrap();
        let uri = &prepared.uri;
        let other = url::Url::parse(uri).unwrap().join("/arbitrary").unwrap();
        assert_eq!(a.get(other.as_str()).call().unwrap().status().as_u16(), 502);
        for (name, value) in [
            ("Authorization", "unauthorized"),
            ("Cookie", "hello"),
            ("Origin", "http://other.invalid"),
            ("Range", "bytes=1-2,8-9"),
        ] {
            assert_eq!(
                a.get(uri)
                    .header(name, value)
                    .call()
                    .unwrap()
                    .status()
                    .as_u16(),
                502
            )
        }
        assert_eq!(a.get(uri).call().unwrap().status().as_u16(), 502);
        assert_eq!(f.calls.lock().unwrap().len(), 3);
    }
}

#[test]
fn reporting_keeps_start_pause_resume_seek_and_final_position_in_order() {
    for (provider, mode, method) in [
        ("jellyfin", "transcode", "Transcode"),
        ("emby", "stream", "DirectStream"),
        ("jellyfin", "direct", "DirectPlay"),
    ] {
        let f = Fixture::new(provider, move |c| standard(c, mode));
        let prepared = f
            .server()
            .prepare(&net::client(2), &f.candidate(), 0.)
            .unwrap();
        let mut reporter = Reporter::new(prepared.report).unwrap();
        assert!(reporter.position(0., true));
        assert!(reporter.position(1.05, false));
        assert!(reporter.position(1.07, true));
        assert!(reporter.position(1.08, false));
        assert!(reporter.position(9.25, false));
        assert!(reporter.position(9.50, false));
        drop(reporter);
        servers::finish_reports(true);
        let calls = f.calls.lock().unwrap();
        let reports = &calls[2..];
        assert_eq!(reports.len(), 5);
        for call in reports {
            assert_eq!(call.verb, "POST");
            assert_eq!(call.body["PlayMethod"], method);
            assert_eq!(call.body["ItemId"], "e:2");
            assert_eq!(call.body["MediaSourceId"], "b");
            assert_eq!(call.body["PlaySessionId"], "session");
        }
        assert_eq!(reports[0].path, "/Sessions/Playing");
        assert_eq!(reports[0].body["PositionTicks"], 10500000);
        assert_eq!(reports[1].body["EventName"], "Pause");
        assert_eq!(reports[2].body["EventName"], "Unpause");
        assert_eq!(reports[3].body["EventName"], "TimeUpdate");
        assert_eq!(reports[4].path, "/Sessions/Playing/Stopped");
        assert_eq!(reports[4].body["PositionTicks"], 95000000);
        assert_eq!(reports[4].body["IsPaused"], true)
    }
}

#[test]
fn denied_or_unstarted_reports_cannot_emit_followup_events() {
    for start in [false, true] {
        let f = Fixture::new("emby", |c| {
            if c.path == "/Sessions/Playing" {
                fail(401)
            } else {
                standard(c, "stream")
            }
        });
        let prepared = f
            .server()
            .prepare(&net::client(2), &f.candidate(), 0.)
            .unwrap();
        let mut reporter = Reporter::new(prepared.report).unwrap();
        reporter.position(1., true);
        if start {
            reporter.position(1., false);
            reporter.position(1.2, true);
            reporter.position(1.8, false);
        }
        drop(reporter);
        servers::finish_reports(true);
        assert_eq!(f.calls.lock().unwrap().len(), if start { 3 } else { 2 })
    }
}

fn lookup(kind: &str, id: &str, name: &str) -> Lookup {
    let t = Title {
        kind: kind.into(),
        id: id.into(),
        name: name.into(),
        ..Default::default()
    };
    let e = Episode {
        season: 1,
        number: 2,
        released: "2026-01-02".into(),
        ..Default::default()
    };
    Lookup::new(&t, &e).unwrap()
}
fn library(call: &Call, kind: &str) -> Reply {
    let movie = kind == "Movie";
    let parent = if movie { "film" } else { "tv" };
    let id = if movie { "movie1" } else { "series1" };
    let item = if movie { "movie1" } else { "e:2" };
    match call.path.as_str() {
        "/Items" | "/Users/alex/Items" => {
            assert_eq!(call.query["includeItemTypes"], kind);
            assert_eq!(call.query["parentId"], parent);
            assert_eq!(call.query["enableImages"], "false");
            assert_eq!(call.query["enableUserData"], "false");
            assert_eq!(call.query["fields"], "ProviderIds");
            assert_eq!(call.query["limit"], "500");
            assert!(
                !call.query.contains_key("searchTerm")
                    && !call.query.contains_key("anyProviderIdEquals")
            );
            if call.query["startIndex"] == "0" {
                let rows:Vec<_>=(0..500).map(|n|json!({"Id":format!("skip-{n}"),"Type":kind,"Name":"Same title","ProviderIds":{"Imdb":format!("tt{}",810000+n)}})).collect();
                return ok(json!({"Items":rows,"TotalRecordCount":501,"StartIndex":0}));
            }
            assert_eq!(call.query["startIndex"], "500");
            ok(
                json!({"Items":[{"Id":id,"Type":kind,"ProviderIds":{"Imdb":"tt101","Kitsu":101}}],"TotalRecordCount":501,"StartIndex":500}),
            )
        }
        "/Shows/series1/Episodes" => {
            assert_eq!(call.query["season"], "1");
            ok(
                json!({"Items":[{"Id":"e:2","IndexNumber":2,"ParentIndexNumber":1,"SeriesId":"series1","PremiereDate":"2026-01-02"}]}),
            )
        }
        p if p.ends_with(&format!("/Items/{item}")) => editions(item),
        _ => panic!("Unexpected library query"),
    }
}

#[test]
fn fallback_scans_selected_libraries_for_unfilterable_ids_and_resolves_exact_episode() {
    for (provider, id, name) in [
        ("jellyfin", "tt101", ""),
        ("emby", "kitsu:101", "Different language"),
    ] {
        for (kind, key) in [("Series", "series"), ("Movie", "movie")] {
            let f = Fixture::new(provider, move |c| library(c, kind));
            let query = lookup(key, id, name);
            let active = AtomicBool::new(true);
            let links = f
                .server()
                .matching(&net::client(2), &query, &active)
                .unwrap();
            assert_eq!(links.len(), 2);
            let item = &links[0].server.as_ref().unwrap().item;
            assert_eq!(item.id, if kind == "Series" { "e:2" } else { "movie1" });
            assert_eq!(item.library, if kind == "Series" { "tv" } else { "film" });
            assert_eq!(
                f.calls.lock().unwrap().len(),
                if kind == "Series" { 4 } else { 3 }
            );
        }
    }
}

#[test]
fn filtered_empty_does_not_broaden_unless_explicitly_requested() {
    for provider in ["emby", "jellyfin"] {
        let f = Fixture::new(provider, move |c| {
            if c.query
                .get("fields")
                .is_some_and(|v| v == "ProviderIds,ProductionYear")
            {
                if provider == "emby" {
                    assert_eq!(c.query["anyProviderIdEquals"], "imdb.tt101")
                } else {
                    assert_eq!(c.query["searchTerm"], "Different language")
                }
                return ok(json!({"Items":[]}));
            }
            library(c, "Series")
        });
        let q = lookup("series", "tt101", "Different language");
        let alive = AtomicBool::new(true);
        let a = net::client(2);
        assert!(f.server().matching(&a, &q, &alive).unwrap().is_empty());
        assert_eq!(f.calls.lock().unwrap().len(), 1);
        assert_eq!(f.server().matching_full(&a, &q, &alive).unwrap().len(), 2);
        assert_eq!(f.calls.lock().unwrap().len(), 5);
    }
}

#[test]
fn index_rejects_repeated_incomplete_and_cancelled_pages() {
    for mode in [
        "repeated",
        "cancel",
        "expired",
        "missing",
        "malformed",
        "short-count",
        "changed-count",
    ] {
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let f = Fixture::new("jellyfin", move |call| {
            if mode == "malformed" {
                return ok(json!({"TotalRecordCount":"bad","Items":[]}));
            }
            if mode == "short-count" {
                return ok(json!({"TotalRecordCount":0,"Items":[{"Id":"unexpected"}]}));
            }
            if mode == "changed-count" && call.query["startIndex"] == "1" {
                return ok(json!({"TotalRecordCount":2,"Items":[{"Id":"changed"}]}));
            }
            if mode == "expired" {
                return fail(401);
            }
            if mode == "cancel" {
                flag.store(false, Ordering::Release)
            }
            if mode == "missing" {
                return ok(json!({"TotalRecordCount":10,"Items":[]}));
            }
            ok(
                json!({"TotalRecordCount":10,"Items":[{"Id":"same","Type":"Series","ProviderIds":{"Imdb":"tt101"}}]}),
            )
        });
        let q = lookup("series", "tt101", "");
        assert!(f.server().matching(&net::client(2), &q, &alive).is_err());
        assert_eq!(
            f.calls.lock().unwrap().len(),
            if matches!(mode, "repeated" | "changed-count") {
                2
            } else {
                1
            }
        );
    }
}

#[test]
fn ending_the_reader_closes_incomplete_local_requests_without_waiting() {
    let f = Fixture::new("jellyfin", |c| standard(c, "direct"));
    let prepared = f
        .server()
        .prepare(&net::client(2), &f.candidate(), 0.)
        .unwrap();
    let url = url::Url::parse(&prepared.uri).unwrap();
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    write!(socket, "GET {} HTTP/1.1\r\n", url.path()).unwrap();
    thread::sleep(Duration::from_millis(60));
    let start = std::time::Instant::now();
    drop(prepared);
    assert!(start.elapsed() < Duration::from_millis(300));
    match socket.read(&mut [0; 1]) {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
            ) => {}
        _ => panic!("Local connection remained readable"),
    }
    assert_eq!(f.calls.lock().unwrap().len(), 2);
}

#[test]
fn credentials_and_edition_are_rechecked_before_negotiation() {
    let f = Fixture::new("emby", |c| standard(c, "direct"));
    let a = net::client(2);
    let mut target = f.candidate();
    let mut prior = f.profile.clone();
    prior.servers.clear();
    let request = Request::for_profile(&prior).unwrap();
    assert!(
        f.server()
            .prepare_with(&a, &target, 0., &request, &AtomicBool::new(true))
            .is_err()
    );
    target.edition = "a".into();
    assert!(f.server().prepare(&a, &target, 0.).is_err());
    assert_eq!(f.calls.lock().unwrap().len(), 1)
}

#[test]
fn private_targets_and_disabled_accounts_have_no_library_or_report_side_effects() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |_| panic!("Private request escaped its viewer"));
        let a = net::client(2);
        let alive = AtomicBool::new(true);
        let item = Item {
            connection: "other".into(),
            id: "e:2".into(),
            library: "tv".into(),
            ..Default::default()
        };
        assert!(f.server().detail(&a, &item, &[], &alive).is_err());
        assert!(f.server().collection(&a, &item, 0).is_err());
        assert!(f.server().search(&a, TEST_TOKEN, &alive).is_err());
        assert!(f.server().played(&a, "a/../other", true).is_err());
        let mut disabled = f.server().clone();
        disabled.enabled = false;
        assert!(disabled.played(&a, "e:2", false).is_err());
        assert!(disabled.search(&a, "Weekend", &alive).is_err());
        assert!(
            disabled
                .matching(&a, &lookup("series", "tt101", ""), &alive)
                .is_err()
        );
        assert!(f.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn profile_replacement_revokes_delayed_restart_and_retained_report() {
    for provider in ["jellyfin", "emby"] {
        let mut f = Fixture::new(provider, |c| standard(c, "direct"));
        let a = net::client(2);
        let target = f.candidate();
        let alive = AtomicBool::new(true);
        let prepared = f
            .server()
            .prepare_with(&a, &target, 1., &f.request(), &alive)
            .unwrap();
        let restart = prepared.info.fallback().unwrap();
        f.profile.viewer_lifetime = Arc::new(());
        assert!(prepared.check_profile(&f.profile).is_err());
        assert!(prepared.info.fallback().is_none());
        assert!(
            f.server()
                .prepare_with(&a, &target, 3., &restart, &alive)
                .is_err()
        );
        let response = a.get(&prepared.subtitles[0]).call().unwrap();
        assert_eq!(response.status().as_u16(), 502);
        let mut reporter = Reporter::new(prepared.report).unwrap();
        reporter.position(3., false);
        drop(reporter);
        servers::finish_reports(true);
        assert_eq!(f.calls.lock().unwrap().len(), 2);
    }
}

#[test]
fn revoked_direct_stream_closes_restarts_reader_and_reporting_but_allows_fresh_selection() {
    for (provider, status) in [("jellyfin", 401), ("emby", 403)] {
        let f = Fixture::new(provider, move |c| {
            if c.path.ends_with("/stream") {
                return fail(status);
            }
            standard(c, "direct")
        });
        let target = f.candidate();
        let a = net::client(2);
        let alive = AtomicBool::new(true);
        let prepared = f
            .server()
            .prepare_with(&a, &target, 20., &f.request(), &alive)
            .unwrap();
        let restart = prepared.info.fallback().unwrap();
        for uri in [&prepared.uri, &prepared.subtitles[0]] {
            assert_eq!(a.get(uri).call().unwrap().status().as_u16(), 502);
        }
        assert!(prepared.info.fallback().is_none());
        assert!(prepared.check_profile(&f.profile).is_err());
        assert!(
            f.server()
                .prepare_with(&a, &target, 20., &restart, &alive)
                .is_err()
        );
        let mut reporter = Reporter::new(prepared.report).unwrap();
        reporter.position(20., false);
        drop(reporter);
        servers::finish_reports(true);
        assert_eq!(f.calls.lock().unwrap().len(), 3);
        let fresh = f
            .server()
            .prepare_with(&a, &target, 20., &f.request(), &alive)
            .unwrap();
        fresh.check_profile(&f.profile).unwrap();
        assert_eq!(read(&a, &fresh.subtitles[0]), "Caption");
    }
}

#[test]
fn blocked_start_coalesces_seek_bursts_without_losing_pause_resume_or_stop() {
    for provider in ["jellyfin", "emby"] {
        let (arrive, ready) = std::sync::mpsc::channel();
        let (unlock, wait) = std::sync::mpsc::channel();
        let f = Fixture::new(provider, move |c| {
            if c.path == "/Sessions/Playing" {
                arrive.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            standard(c, "stream")
        });
        let prep = f
            .server()
            .prepare(&net::client(2), &f.candidate(), 0.)
            .unwrap();
        let mut reporter = Reporter::new(prep.report).unwrap();
        assert!(reporter.position(1., false));
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        for second in 1..=80 {
            assert!(reporter.position((second * 10) as f64, false));
        }
        assert!(reporter.position(800.2, true));
        assert!(reporter.position(500., true));
        assert!(reporter.position(450., true));
        assert!(reporter.position(450.1, false));
        assert!(reporter.position(450.2, false));
        drop(reporter);
        unlock.send(()).unwrap();
        servers::finish_reports(true);
        let calls = f.calls.lock().unwrap();
        let observed = calls
            .iter()
            .skip(2)
            .map(|c| {
                (
                    c.body["EventName"].as_str(),
                    c.body["PositionTicks"].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            observed,
            [
                (None, 10_000_000),
                (Some("TimeUpdate"), 8_000_000_000),
                (Some("Pause"), 8_002_000_000),
                (Some("TimeUpdate"), 4_500_000_000),
                (Some("Unpause"), 4_501_000_000),
                (None, 4_502_000_000)
            ]
        );
        assert_eq!(calls.last().unwrap().path, "/Sessions/Playing/Stopped");
    }
}

#[test]
fn expired_report_after_start_stops_progress_and_closes_media_access() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |c| {
            if c.path.ends_with("/Progress") {
                return fail(401);
            }
            standard(c, "stream")
        });
        let prep = f
            .server()
            .prepare(&net::client(2), &f.candidate(), 0.)
            .unwrap();
        let mut reporter = Reporter::new(prep.report).unwrap();
        reporter.position(1., false);
        reporter.position(2., true);
        reporter.position(3., false);
        drop(reporter);
        servers::finish_reports(true);
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[3].body["EventName"], "Pause");
        assert!(prep.info.switch_audio(2).is_err());
    }
}

#[test]
fn incorrect_caption_response_cannot_look_like_a_successful_clear() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |c| standard(c, "forced-caption"));
        let a = net::client(2);
        let target = f.candidate();
        let p = f.server().prepare(&a, &target, 20.).unwrap();
        assert_eq!(p.subtitles.len(), 1);
        assert!(p.info.burn_in[0].selected);
        let request = p.info.switch_subtitle(None).unwrap();
        assert!(
            f.server()
                .prepare_with(&a, &target, 20., &request, &AtomicBool::new(true))
                .is_err()
        );
    }
}

#[test]
fn edition_label_uses_cropped_dimensions_only_when_no_named_choice_is_needed() {
    for (width, height, expected) in [
        (3840, 1600, "4K"),
        (1920, 816, "1080p"),
        (1280, 536, "720p"),
        (640, 480, "480p"),
    ] {
        let f = Fixture::new("emby", move |_| {
            ok(json!({"Id":"movie","MediaSources":[
                {"Id":"skip","IsPlaceholder":true},
                {"Id":"chosen","Name":"Remote file","MediaStreams":[{"Type":"Video","Width":width,"Height":height}]}
            ]}))
        });
        let item = Item {
            connection: "conn".into(),
            library: "film".into(),
            id: "movie".into(),
            ..Default::default()
        };
        let links = f.server().versions(&net::client(2), &item).unwrap();
        assert_eq!(links.len(), 1);
        assert!(links[0].name.ends_with(expected));
        assert_eq!(links[0].server.as_ref().unwrap().edition, "chosen");
    }
}

#[test]
fn late_expiry_aborts_related_title_episode_and_search_requests() {
    for provider in ["jellyfin", "emby"] {
        for stage in ["search", "episode", "edition"] {
            let f = Fixture::new(provider, move |c| {
                if stage == "search" {
                    return fail(401);
                }
                if c.path.ends_with("/Items") {
                    return ok(
                        json!({"Items":[{"Id":"one","Type":"Series","ProviderIds":{"Imdb":"tt101"}},
                        {"Id":"two","Type":"Series","ProviderIds":{"Imdb":"tt101"}}]}),
                    );
                }
                if c.path.ends_with("/Episodes") && stage == "edition" {
                    return ok(
                        json!({"Items":[{"Id":"e:2","ParentIndexNumber":1,"IndexNumber":2}]}),
                    );
                }
                fail(401)
            });
            let agent = net::client(2);
            let alive = AtomicBool::new(true);
            if stage == "search" {
                assert!(f.server().search(&agent, "Series", &alive).is_err());
            } else {
                assert!(
                    f.server()
                        .matching_full(&agent, &lookup("series", "tt101", "Title"), &alive)
                        .is_err()
                );
            }
            assert_eq!(
                f.calls.lock().unwrap().len(),
                match stage {
                    "search" => 1,
                    "episode" => 2,
                    _ => 3,
                }
            );
        }
    }
}

#[test]
fn personalized_episode_positions_are_opt_in_per_library_and_ignore_foreign_rows() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, move |c| {
            assert_eq!(c.verb, "GET");
            assert_eq!(c.query["enableUserData"], "true");
            if c.path.ends_with("/Items/series1") {
                return ok(json!({"Id":"series1","Name":"Series","Type":"Series"}));
            }
            assert_eq!(c.path, "/Shows/series1/Episodes");
            assert_eq!(c.query["userId"], "alex");
            ok(json!({"Items":[
                {"Id":"e:2","Type":"Episode","SeriesId":"series1","ParentIndexNumber":1,"IndexNumber":2,
                 "RunTimeTicks":600000000,"UserData":{"LastPlayedDate":"2026-01-01T00:00:00Z","PlaybackPositionTicks":200000000}},
                {"Id":"e:3","Type":"Episode","SeriesId":"other","ParentIndexNumber":1,"IndexNumber":3,"UserData":{"Played":true}},
                {"Id":"bad|id","Type":"Episode","SeriesId":"series1","ParentIndexNumber":1,"IndexNumber":4,"UserData":{"Played":true}},
                {"Id":"film","Type":"Movie","SeriesId":"series1","UserData":{"Played":true}}
            ]}))
        });
        let item = Item {
            connection: "conn".into(),
            id: "series1".into(),
            library: "tv".into(),
            ..Default::default()
        };
        let agent = net::client(2);
        let alive = AtomicBool::new(true);
        let mut p = f.profile.clone();
        let (title, states) = p.servers[0].detail(&agent, &item, &[], &alive).unwrap();
        assert!(states.is_empty());
        assert_eq!(title.episodes.len(), 1);
        p.servers[0].import_watch_state = true;
        let (title, states) = p.servers[0].detail(&agent, &item, &[], &alive).unwrap();
        let key = title.episode_key(&title.episodes[0]);
        assert_eq!(states.len(), 1);
        servers::apply_detail(&mut p, title, states);
        assert_eq!(p.progress[&key].position_ms, 20_000);
        assert_eq!(p.progress[&key].duration_ms, 60_000);
        assert_eq!(p.progress[&key].updated_ms, 1767225600000);
        assert!(f.profile.progress.is_empty());
        let local = p.progress.get_mut(&key).unwrap();
        local.position_ms = 30_000;
        local.updated_ms += 1;
        let (title, states) = p.servers[0].detail(&agent, &item, &[], &alive).unwrap();
        servers::apply_detail(&mut p, title, states);
        assert_eq!(p.progress[&key].position_ms, 30_000);
        p.servers[0].libraries[1].selected = false;
        assert!(p.servers[0].detail(&agent, &item, &[], &alive).is_err());
        assert_eq!(f.calls.lock().unwrap().len(), 6);
    }
}

#[test]
fn sign_in_and_refresh_keep_verified_user_library_and_server_identity() {
    for provider in ["jellyfin", "emby"] {
        let expired = Arc::new(AtomicBool::new(false));
        let denied = expired.clone();
        let f = Fixture::new(provider, move |c| match c.path.as_str() {
            "/System/Info/Public" => ok(json!({"Id":"home","ServerName":"Library",
                   "ProductName":provider,"Version":if provider=="emby"{"4.8.8"}else{"10.10.5"}})),
            "/Users/AuthenticateByName" => {
                assert_eq!(c.verb, "POST");
                if c.body["Pw"] != "synthetic" {
                    return fail(401);
                }
                ok(
                    json!({"User":{"Id":if c.body["Username"]=="Other"{"other"}else{"alex"},"Name":"Alex"},"ServerId":"home","AccessToken":TEST_TOKEN}),
                )
            }
            "/Users/alex/Views" | "/UserViews" => {
                if denied.load(Ordering::Acquire) {
                    return fail(401);
                }
                ok(
                    json!({"Items":[{"Id":"film","Name":"Feature films","CollectionType":"movies"},
                       {"Id":"tv","Name":"TV","CollectionType":"tvshows"},{"Id":"music","Name":"Songs","CollectionType":"music"}]}),
                )
            }
            "/Sessions/Logout" => fail(204),
            _ => panic!("Unexpected account call"),
        });
        let agent = net::client(2);
        let active = AtomicBool::new(true);
        let login = |user: &str, pass: &str, old: Option<&Connection>| {
            Connection::sign_in(
                &agent,
                &active,
                provider,
                &f.server().address,
                user,
                pass,
                old,
            )
        };
        assert!(login("Alex", "wrong", None).is_err());
        let mut c = login("Alex", "synthetic", None).unwrap();
        assert_eq!(c.libraries.len(), 2);
        c.libraries[0].selected = false;
        c.import_watch_state = true;
        let prior = c.clone();
        expired.store(true, Ordering::Release);
        let error = c.refresh(&agent).unwrap_err();
        assert!(
            error.contains("expired") && !error.contains(TEST_TOKEN) && !error.contains("http")
        );
        assert!(c == prior);
        expired.store(false, Ordering::Release);
        assert!(login("Other", "synthetic", Some(&c)).is_err());
        let mut wrong = c.clone();
        wrong.remote_server_id = "replaced".into();
        let before = f.calls.lock().unwrap().len();
        assert!(login("Alex", "synthetic", Some(&wrong)).is_err());
        assert_eq!(f.calls.lock().unwrap().len(), before + 1);
        let fresh = login("Alex", "synthetic", Some(&c)).unwrap();
        assert!(fresh.usable() && fresh.import_watch_state);
        assert_eq!(fresh.id, c.id);
        assert_eq!(fresh.selected(), 1);
        assert!(!fresh.libraries[0].selected && fresh.libraries[1].selected);
        fresh.logout(&agent).unwrap();
        let before = f.calls.lock().unwrap().len();
        active.store(false, Ordering::Release);
        assert!(login("Alex", "synthetic", Some(&c)).is_err());
        assert_eq!(f.calls.lock().unwrap().len(), before);
    }
}

#[test]
fn malformed_partial_seek_response_is_rejected_before_forwarding_bytes() {
    for provider in ["jellyfin", "emby"] {
        let f = Fixture::new(provider, |c| {
            if c.path.ends_with("/stream") {
                assert_eq!(c.headers["range"], "bytes=3-5");
                return Reply {
                    code: 206,
                    extra: "Content-Range: bytes 0-2/8\r\n",
                    ..bytes("video/mp4", b"abc")
                };
            }
            standard(c, "direct")
        });
        let a = net::client(2);
        let prep = f.server().prepare(&a, &f.candidate(), 0.).unwrap();
        let response = a
            .get(&prep.uri)
            .header("Range", "bytes=3-5")
            .call()
            .unwrap();
        assert_eq!(response.status().as_u16(), 502);
        assert!(prep.info.fallback().is_some());
    }
}
