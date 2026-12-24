//! Alternate stream identifiers are request-local. Keep the stored episode
//! key intact for progress, embedded sources, captions and add-on metadata.
use kinno_windows::{
    integrations::choices,
    model::{Addon, Data, Episode, Title},
    tmdb,
};

/// Native TMDB details can emit an IMDb video ID, while a previously saved
/// episode can still have the stable TMDB ID. Only bridge an exact pair.
fn canonical_pair(t: &Title, ep: &Episode) -> Option<(String, String)> {
    if t.server.is_some() || format!("tmdb:{}", tmdb::tmdb_id(&t.id)?) != t.id {
        return None;
    }
    let mut imdb = None;
    for value in &t.external_ids {
        if value.starts_with("tmdb:") && value != &t.id {
            return None;
        }
        let id = value.strip_prefix("imdb:").unwrap_or(value);
        if !id.starts_with("tt") && !value.starts_with("imdb:") {
            continue;
        }
        let digits = id.strip_prefix("tt")?;
        if !(5..=12).contains(&digits.len())
            || !digits.bytes().all(|n| n.is_ascii_digit())
            || digits.bytes().all(|n| n == b'0')
            || imdb.is_some_and(|previous| previous != id)
        {
            return None;
        }
        imdb = Some(id);
    }
    let imdb = imdb?;
    let suffix = match t.kind.as_str() {
        "movie" if ep.season == 0 && ep.number == 0 => String::new(),
        "series" if ep.number > 0 => format!(":{}:{}", ep.season, ep.number),
        _ => return None,
    };
    let canonical = format!("{}{suffix}", t.id);
    let external = format!("{imdb}{suffix}");
    (ep.id == canonical || ep.id == external).then_some((canonical, external))
}

pub(super) fn routes<'a>(d: &'a Data, t: &Title, ep: &Episode) -> Vec<(&'a Addon, String)> {
    let pair = canonical_pair(t, ep);
    let tracker = t.tracker_origin.is_some() || t.provider == "tracker";
    // Apply the existing anime preference even if TMDB generated an IMDb
    // episode. Never relabel an opaque video ID to make a preference fit.
    let alias = if tracker && let Some((canonical, _)) = &pair {
        choices::episode_lookup(
            d.active(),
            t,
            &Episode {
                id: canonical.clone(),
                season: ep.season,
                number: ep.number,
                ..Default::default()
            },
        )
    } else {
        choices::episode_lookup(d.active(), t, ep)
    };
    // A tracker preference for IMDb must not pick one of several conflicting
    // aliases either. Other tracker namespaces retain their existing rules.
    let alias =
        alias.filter(|id| !id.starts_with("tt") || !t.id.starts_with("tmdb:") || pair.is_some());
    let (first, other) = match &pair {
        Some((tmdb, imdb)) => (imdb, Some(tmdb)),
        None => (&ep.id, None),
    };
    let ids = [alias.as_ref(), Some(first), other];
    d.addons()
        .iter()
        .filter_map(|a| {
            ids.into_iter()
                .flatten()
                .find(|id| a.allows("stream", &t.kind, id))
                .map(|id| (a, id.clone()))
        })
        .take(24)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinno_windows::{integrations::Provider, providers::Resource};

    fn addon(name: &str, prefixes: &[&str]) -> Addon {
        Addon {
            enabled: true,
            id: name.into(),
            name: name.into(),
            resources: vec![Resource {
                name: "stream".into(),
                prefixes: prefixes.iter().map(|s| (*s).into()).collect(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    fn data() -> Data {
        let mut d = Data::default();
        d.active_mut().addons = vec![
            addon("mixed", &["tmdb:", "tt"]),
            addon("native", &["tmdb:"]),
            addon("imdb", &["tt"]),
            addon("generic", &[]),
        ];
        d
    }
    fn title(movie: bool) -> Title {
        let mut t = Title {
            provider: "tmdb".into(),
            id: "tmdb:42".into(),
            external_ids: vec!["tvdb:72".into(), "tt0012345".into()],
            kind: if movie { "movie" } else { "series" }.into(),
            metadata: true,
            ..Default::default()
        };
        t.episodes.push(if movie {
            Episode {
                id: t.id.clone(),
                ..Default::default()
            }
        } else {
            Episode {
                id: "tmdb:42:1:1".into(),
                season: 1,
                number: 1,
                ..Default::default()
            }
        });
        t
    }
    fn ids(d: &Data, t: &Title) -> Vec<String> {
        routes(d, t, &t.episodes[0])
            .into_iter()
            .map(|(_, id)| id)
            .collect()
    }

    #[test]
    fn movies_and_first_episodes_work_in_either_saved_namespace() {
        let d = data();
        for movie in [true, false] {
            let mut t = title(movie);
            t.external_ids
                .extend(["tmdb:42".into(), "imdb:tt0012345".into()]);
            let (native, imdb) = if movie {
                ("tmdb:42", "tt0012345")
            } else {
                ("tmdb:42:1:1", "tt0012345:1:1")
            };
            for video in [native, imdb] {
                t.episodes[0].id = video.into();
                let before = t.clone();
                assert_eq!(ids(&d, &t), [imdb, native, imdb, imdb]);
                assert!(t == before);
            }
        }
    }

    #[test]
    fn opaque_or_mismatched_identifiers_are_never_rewritten() {
        let d = data();
        for id in [
            "opaque:1:1",
            "tmdb:42:1:2",
            "tmdb:555:1:1",
            "tt9988776:1:1",
            "tmdb:42:1:1:cut",
        ] {
            let mut t = title(false);
            t.episodes[0].id = id.into();
            let jobs = ids(&d, &t);
            assert!(!jobs.is_empty() && jobs.iter().all(|x| x == id));
        }
        let mut t = title(true);
        t.episodes[0].id = "private-video".into();
        assert_eq!(ids(&d, &t), ["private-video"]);
        let mut t = title(false);
        t.episodes[0].season = 0;
        t.episodes[0].id = "tmdb:42:0:1".into();
        assert_eq!(ids(&d, &t)[0], "tt0012345:0:1");
        t.episodes[0].number = 0;
        t.episodes[0].id = "tmdb:42:0:0".into();
        assert_eq!(ids(&d, &t), ["tmdb:42:0:0"; 3]);
    }

    #[test]
    fn no_guessing_through_ambiguous_or_missing_external_ids() {
        let d = data();
        for values in [
            vec![],
            vec!["tvdb:7"],
            vec!["tt0000000"],
            vec!["tt1"],
            vec!["tt1234567:1:1"],
            vec!["tt1234567", "tmdb:44"],
            vec!["tt1234567", "imdb:tt7654321"],
            vec!["tt1234567", "tt7654321"],
            vec!["tt1234567?arg=5"],
        ] {
            let mut t = title(false);
            t.external_ids = values.into_iter().map(String::from).collect();
            assert_eq!(ids(&d, &t), ["tmdb:42:1:1"; 3]);
        }
    }

    #[test]
    fn configured_anime_preference_wins_and_never_overwrites_a_custom_episode() {
        let mut d = data();
        d.active_mut().addons[0].resources[0]
            .prefixes
            .push("kitsu:".into());
        choices::set_anime(d.active_mut(), choices::Anime::Kitsu).unwrap();
        for provider in [Provider::AniList, Provider::Simkl] {
            let mut t = title(false);
            t.tracker_origin = Some(provider);
            t.external_ids.push("kitsu:227".into());
            for id in ["tmdb:42:1:1", "tt0012345:1:1"] {
                t.episodes[0].id = id.into();
                assert_eq!(
                    ids(&d, &t),
                    [
                        "kitsu:227:1:1",
                        "tmdb:42:1:1",
                        "tt0012345:1:1",
                        "kitsu:227:1:1"
                    ]
                );
            }
            t.episodes[0].id = "addon:chapter-a".into();
            assert_eq!(ids(&d, &t), ["addon:chapter-a"]);
        }
    }

    #[test]
    fn mixed_provider_uses_unique_imdb_if_it_does_not_accept_preferred_anime_id() {
        let mut d = data();
        let mut t = title(false);
        t.tracker_origin = Some(Provider::AniList);
        t.external_ids.push("mal:51".into());
        choices::set_anime(d.active_mut(), choices::Anime::Mal).unwrap();
        assert_eq!(
            ids(&d, &t),
            [
                "tt0012345:1:1",
                "tmdb:42:1:1",
                "tt0012345:1:1",
                "mal:51:1:1"
            ]
        );
        choices::set_anime(d.active_mut(), choices::Anime::Imdb).unwrap();
        t.external_ids.push("tt0123456".into());
        assert_eq!(ids(&d, &t), ["tmdb:42:1:1"; 3]);
    }

    #[test]
    fn manifest_scope_and_cap_apply_once_per_matching_addon() {
        let mut d = data();
        let v = &mut d.active_mut().addons;
        v[0].enabled = false;
        v[1].needs_setup = true;
        v[2].resources[0].types.push("movie".into());
        v[3].resources[0].name = "meta".into();
        let t = title(false);
        assert!(ids(&d, &t).is_empty());
        for i in 0..28 {
            let mut a = addon(&i.to_string(), &["tt", "tmdb:"]);
            a.resources.push(a.resources[0].clone());
            d.active_mut().addons.push(a);
        }
        let jobs = routes(&d, &t, &t.episodes[0]);
        assert_eq!(jobs.len(), 24);
        for (n, (a, id)) in jobs.iter().enumerate() {
            assert_eq!(a.id, n.to_string());
            assert_eq!(id, "tt0012345:1:1");
        }
    }

    #[test]
    fn real_lookup_uses_one_encoded_get_per_addon_and_cancels_queued_work() {
        use crate::sourcing::Lookup;
        use eframe::egui::Context;
        use kinno_windows::tasks::Pool;
        use std::{
            io::{BufRead, BufReader, ErrorKind, Write},
            net::TcpListener,
            sync::mpsc,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut d = data();
        for a in &mut d.active_mut().addons {
            a.manifest = format!("{origin}/{}/manifest.json", a.id);
        }
        let ctx = Context::default();
        let pool = Pool::start();
        // Fill the five existing worker slots before dropping a pending
        // visit. No requested URL for the abandoned title may be observed.
        let mut gates = Vec::new();
        let mut work = Vec::new();
        for _ in 0..5 {
            let (tx, rx) = mpsc::channel();
            gates.push(tx);
            work.push(pool.submit(&ctx, move |_, _| {
                rx.recv_timeout(Duration::from_secs(5))
                    .map_err(|_| "test gate timeout".to_owned())
            }));
        }
        let mut abandoned = title(true);
        abandoned.id = "tmdb:8".into();
        abandoned.episodes[0].id = abandoned.id.clone();
        abandoned.external_ids = vec!["tt0011111".into()];
        drop(Lookup::begin(&ctx, &pool, &d, &abandoned, 0));
        for tx in gates {
            tx.send(()).unwrap();
        }

        for movie in [true, false] {
            let mut t = title(movie);
            t.episodes[0].unavailable = true;
            assert!(!Lookup::begin(&ctx, &pool, &d, &t, 0).busy());
            t.episodes[0].unavailable = false;
            let mut visit = Lookup::begin(&ctx, &pool, &d, &t, 0);
            let until = Instant::now() + Duration::from_secs(6);
            let mut paths = Vec::new();
            while visit.busy() {
                assert!(Instant::now() < until, "source lookup did not finish");
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut request = BufReader::new(&socket).lines();
                        let line = request.next().unwrap().unwrap();
                        for header in request {
                            if header.unwrap().is_empty() {
                                break;
                            }
                        }
                        let path = line
                            .strip_prefix("GET ")
                            .unwrap()
                            .split_whitespace()
                            .next()
                            .unwrap();
                        paths.push(path.to_owned());
                        let body = format!(r#"{{"streams":[{{"url":"{origin}/unused.mp4"}}]}}"#);
                        write!(socket,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
                visit.poll(&ctx, &pool, &d);
            }
            assert!(visit.error.is_none());
            let suffix = if movie { "" } else { "%3A1%3A1" };
            let mut expected = d
                .addons()
                .iter()
                .map(|a| {
                    let base = if a.id == "native" {
                        "tmdb%3A42"
                    } else {
                        "tt0012345"
                    };
                    format!("/{}/stream/{}/{base}{suffix}.json", a.id, t.kind)
                })
                .collect::<Vec<_>>();
            paths.sort();
            expected.sort();
            assert_eq!(paths, expected);
            assert_eq!(
                visit.items.iter().map(|s| &s.name).collect::<Vec<_>>(),
                d.addons().iter().map(|a| &a.name).collect::<Vec<_>>()
            );
        }
    }
}
