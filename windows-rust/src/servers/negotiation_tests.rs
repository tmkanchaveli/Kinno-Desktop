//! A private loopback listener. No GUI, player, credential store or real server.
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};

fn fixture(provider: &str, replies: Vec<V>, run: impl FnOnce(&Profile) + Send) -> Vec<Url> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut p = Profile::new(2, "Fixture");
    p.servers.push(Connection {
        id: "local".into(),
        provider_id: provider.into(),
        address: format!("http://{}", listener.local_addr().unwrap()),
        device: "test-device".into(),
        token: "synthetic-only".into(),
        remote_server_id: "test-server".into(),
        remote_user_id: "reader".into(),
        enabled: true,
        libraries: vec![Library {
            id: "selected".into(),
            name: "Movies".into(),
            kind: "MOVIE".into(),
            selected: true,
        }],
        ..Default::default()
    });
    let mut replies = replies.into_iter();
    let mut seen = Vec::new();
    std::thread::scope(|pool| {
        let task = pool.spawn(|| run(&p));
        let end = Instant::now() + Duration::from_secs(10);
        while !task.is_finished() {
            assert!(Instant::now() < end);
            let mut stream = match listener.accept() {
                Ok((socket, _)) => socket,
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
            let mut input = BufReader::new(&stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert!(!line.contains("synthetic-only"));
            let path = line.split_whitespace().nth(1).unwrap();
            let url = Url::parse(&format!("{}{}", p.servers[0].address, path)).unwrap();
            let playback = url.path().ends_with("/PlaybackInfo");
            assert_eq!(line.starts_with("POST "), playback);
            let mut size = 0;
            let mut authorized = false;
            loop {
                line.clear();
                input.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => size = value.trim().parse::<usize>().unwrap(),
                    "authorization" | "x-emby-authorization" => {
                        assert!(!authorized);
                        assert_eq!(
                            name.eq_ignore_ascii_case("x-emby-authorization"),
                            provider == "emby"
                        );
                        authorized = value.contains("synthetic-only");
                    }
                    "cookie" | "proxy-authorization" => panic!("unexpected credentials"),
                    _ => {}
                }
            }
            assert!(authorized && size < 65536);
            let mut body = vec![0; size];
            input.read_exact(&mut body).unwrap();
            if playback {
                let info: V = serde_json::from_slice(&body).unwrap();
                assert_eq!(info["MediaSourceId"], "second");
                assert_eq!(info["StartTimeTicks"], 235000000);
            }
            seen.push(url);
            let body = replies.next().expect("unexpected request").to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        task.join().unwrap();
    });
    assert!(replies.next().is_none());
    seen
}

#[test]
fn logical_denial_retires_the_whole_attempt_but_allows_a_new_selection() {
    let direct = json!({"PlaySessionId":"firstsession","MediaSources":[{"Id":"first","SupportsDirectPlay":true},{"Id":"second","SupportsDirectPlay":true}]});
    let retry = json!({"PlaySessionId":"nextsession","MediaSources":[{"Id":"second","TranscodingUrl":"/Videos/movie/master.m3u8?UserId=reader&MediaSourceId=second&PlaySessionId=nextsession"}]});
    for provider in ["jellyfin", "emby"] {
        let requests = fixture(
            provider,
            vec![
                json!({"ErrorCode":"NotAllowed"}),
                direct.clone(),
                json!({"ErrorCode":"NotAllowed"}),
                retry.clone(),
            ],
            |p| {
                let c = &p.servers[0];
                let item = Item {
                    connection: c.id.clone(),
                    id: "movie".into(),
                    library: "selected".into(),
                    ..Default::default()
                };
                let chosen = Candidate {
                    binding: c.candidate_binding(&item, "second"),
                    item,
                    edition: "second".into(),
                };
                let a = net::client(2);
                let live = AtomicBool::new(true);
                let prepare = |req: &Request| c.prepare_with(&a, &chosen, 23.5, req, &live);
                let blocked = Request::for_profile(p).unwrap();
                assert_eq!(prepare(&blocked.clone()).err().as_deref(), Some(DENIED));
                assert!(blocked.revoked() && prepare(&blocked).is_err());
                let initial = blocked.explicit_retry(p).unwrap();
                let first = prepare(&initial).unwrap();
                assert_eq!(first.info.method, PlayMethod::DirectPlay);
                let fallback = first.info.fallback().unwrap();
                assert!(!first.info.revoked() && !fallback.revoked() && !initial.revoked());
                assert_eq!(prepare(&fallback).err().as_deref(), Some(DENIED));
                assert!(initial.revoked() && first.info.revoked() && fallback.revoked());
                assert!(first.check_profile(p).is_err());
                assert!(first.info.fallback().is_none());
                assert!(prepare(&fallback).is_err());
                let mut replaced = p.clone();
                replaced.viewer_lifetime = std::sync::Arc::new(());
                assert!(fallback.explicit_retry(&replaced).is_err());
                let stale = Request::for_profile(p).unwrap();
                assert!(!stale.revoked());
                assert!(stale.check_viewer(&replaced).is_err() && stale.revoked());
                let mut changed = p.clone();
                changed.servers[0].libraries[0].selected = false;
                assert!(fallback.explicit_retry(&changed).is_err());
                let mut locked = p.clone();
                locked.locked = true;
                locked.admitted = false;
                assert!(fallback.explicit_retry(&locked).is_err());
                let retry = fallback.explicit_retry(p).unwrap();
                let next = prepare(&retry).unwrap();
                assert!(fallback.revoked() && !retry.revoked() && !next.info.revoked());
                assert_eq!(next.info.method, PlayMethod::Transcode);
                next.check_profile(p).unwrap();
            },
        );
        let direct_flags: Vec<_> = requests
            .iter()
            .map(|url| {
                url.query_pairs()
                    .find(|(key, _)| key == "enableDirectPlay")
                    .unwrap()
                    .1
                    .into_owned()
            })
            .collect();
        assert_eq!(direct_flags, ["true", "true", "false", "true"]);
    }
}

fn titles(p: &mut Profile) -> (Title, Episode) {
    let current = Title {
        id: "tmdb:75".into(),
        kind: "movie".into(),
        name: "Localized".into(),
        provider: "tmdb".into(),
        external_ids: vec!["tt0012345".into()],
        ..Default::default()
    };
    let mut prior = current.clone();
    prior.name = "An Original".into();
    let extra = p.discovery.extras.entry(current.key()).or_default();
    extra.at = now();
    extra.original = Some(Box::new(prior));
    (current, Episode::default())
}

#[test]
fn only_jellyfin_retries_verified_prior_name_after_a_filtered_miss() {
    let miss = json!({"Items":[{"Name":"Localized","Id":"homonym","Type":"Movie","ProviderIds":{"Tmdb":"75","Imdb":"tt5555555"}}]});
    let hit = json!({"Items":[{"Name":"An Original","Id":"movie","Type":"Movie","ProviderIds":{"Tmdb":"75","Imdb":"tt0012345"}}]});
    let versions = json!({"Id":"movie","MediaSources":[{"Id":"first"},{"Id":"second"}]});
    for (provider, retry) in [("jellyfin", true), ("jellyfin", false), ("emby", false)] {
        let mut replies = vec![];
        if retry {
            replies.push(miss.clone())
        }
        replies.extend([hit.clone(), versions.clone()]);
        let results = fixture(provider, replies, |p| {
            let mut p = p.clone();
            let (t, ep) = titles(&mut p);
            let q = Lookup::for_profile(&p, &t, &ep).unwrap();
            let rows = p.servers[0]
                .matching(&net::client(2), &q, &AtomicBool::new(true))
                .unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].server.as_ref().unwrap().edition, "second");
        });
        let filters = results
            .iter()
            .filter(|u| u.path().ends_with("/Items"))
            .map(|u| {
                u.query_pairs()
                    .into_owned()
                    .collect::<std::collections::BTreeMap<_, _>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(filters.len(), 1 + usize::from(retry));
        assert!(filters.iter().all(|q| q["parentId"] == "selected"));
        if provider == "jellyfin" {
            assert_eq!(filters[0]["searchTerm"], "Localized");
            if retry {
                assert_eq!(filters[1]["searchTerm"], "An Original")
            }
        } else {
            assert_eq!(filters[0]["anyProviderIdEquals"], "imdb.tt0012345,tmdb.75")
        }
    }
}

#[test]
fn scoped_lookup_stops_at_viewer_and_connection_replacement_before_any_request() {
    fixture("jellyfin", vec![], |p| {
        let mut p = p.clone();
        p.viewer_lifetime = std::sync::Arc::new(());
        let (t, ep) = titles(&mut p);
        let q = Lookup::for_profile(&p, &t, &ep).unwrap();
        let agent = net::client(1);
        let live = AtomicBool::new(true);
        let mut changed = p.servers[0].clone();
        changed.device.push('x');
        assert!(changed.matching(&agent, &q, &live).is_err());
        p.viewer_lifetime = std::sync::Arc::new(());
        assert!(p.servers[0].matching_full(&agent, &q, &live).is_err());
        p.locked = true;
        p.admitted = false;
        assert!(Lookup::for_profile(&p, &t, &ep).is_none());
    });
}
