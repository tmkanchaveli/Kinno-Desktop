use super::{Call, Server, err, movie, ok};
use crate::{
    integrations::{self, debrid::*},
    model::{Episode, Profile, Source},
    net,
    storage::Legacy,
};
use Provider::*;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

const ONE: &str = "1111111111111111111111111111111111111111";
const TWO: &str = "2222222222222222222222222222222222222222";
const SYNTHETIC: &str = "synthetic-local-test";
fn source(v: Value) -> Source {
    Source {
        name: "Synthetic".into(),
        provider: "addon:local".into(),
        debrid: Some(Candidate::parse(&v).unwrap()),
        ..Default::default()
    }
}
fn direct(p: Provider) -> Source {
    source(
        json!({"clientResolve":{"type":"debrid","isCached":true,"service":p.id(),"infoHash":ONE,"fileIdx":1}}),
    )
}
fn account(p: Provider) -> Profile {
    let mut v = Profile::new(1, "Local");
    v.settings.insert(p.key().into(), SYNTHETIC.into());
    v.settings.insert(ENABLED.into(), "true".into());
    v
}
fn paired(s: &Server, p: Provider) -> Profile {
    let mut v = account(p);
    v.settings
        .insert(format!("debrid_{}_fixture", p.id()), s.base.clone());
    v
}
fn run(s: &Server, j: Job) -> crate::storage::Result<Reply> {
    j.fixture(&s.base)?
        .run(&net::client(4), &AtomicBool::new(true))
}
fn list(s: &Server, p: &mut Profile, j: Job) -> Outcome {
    run(s, j).unwrap().apply(p).unwrap()
}
fn url(c: &Call) -> String {
    format!("http://{}/asset.mp4", c.headers["host"])
}
fn episode() -> Episode {
    Episode {
        season: 1,
        number: 3,
        ..Default::default()
    }
}
fn auth(c: &Call) {
    assert_eq!(c.headers["authorization"], "Bearer synthetic-local-test");
    assert!(!c.headers.contains_key("cookie"))
}

#[test]
fn tracker_key_uses_alias_and_refuses_ambiguous_foreign_or_conflicting_ids() {
    let mut p = Profile::new(1, "Viewer");
    let mut t = movie();
    t.id = "tmdb:12".into();
    p.titles.push(t.clone());
    let remote = movie();
    assert_eq!(integrations::local_key(&p, &remote).unwrap(), None);
    t.external_ids.push(remote.id.clone());
    p.titles[0] = t.clone();
    assert_eq!(integrations::local_key(&p, &remote).unwrap(), Some(t.key()));
    let mut conflict = remote.clone();
    conflict.external_ids.push("tmdb:13".into());
    assert!(integrations::local_key(&p, &conflict).is_err());
    p.titles.push(t);
    assert!(integrations::local_key(&p, &remote).is_err());
    p.titles[0].provider = "local".into();
    p.titles[1].id = "srv1:broken".into();
    assert_eq!(integrations::local_key(&p, &remote).unwrap(), None);
    p.locked = true;
    assert!(integrations::local_key(&p, &remote).is_err())
}

#[test]
fn only_scoped_keys_migrate_and_hidden_accounts_never_resolve() {
    let mut legacy = Legacy::new();
    let props = legacy.entry("nuvio_debrid_settings".into()).or_default();
    for (key, v) in [
        ("debrid_enabled_2", "true"),
        ("debrid_cloud_library_enabled_2", "false"),
        ("debrid_premiumize_api_key_2", SYNTHETIC),
        ("debrid_real_debrid_api_key_2", "inert"),
        ("debrid_preferred_resolver_provider_id_2", "realdebrid"),
        ("debrid_torbox_api_key_1", "other-viewer"),
        ("debrid_torbox_api_key", "no-slot"),
        ("debrid_pending_device_authorization_torbox_2", "pending"),
        ("debrid_instant_playback_preparation_limit_2", "27"),
        ("debrid_stream_max_results_2", "999"),
    ] {
        props.insert(key.into(), v.into());
    }
    let mut p = Profile::new(2, "Viewer");
    assert!(
        !Settings::from_profile(&p).enabled && Settings::from_profile(&p).cloud_library_enabled
    );
    integrations::migrate(&mut p, &legacy).unwrap();
    let prefs = Settings::from_profile(&p);
    assert!(prefs.enabled && !prefs.cloud_library_enabled);
    assert_eq!(
        (prefs.provider, prefs.max_results, prefs.preparation_limit),
        (Some(Premiumize), 100, 5)
    );
    assert!(
        !p.settings
            .values()
            .any(|v| matches!(v.as_str(), "other-viewer" | "no-slot" | "pending"))
    );
    assert!(Job::cloud(&p, Premiumize).is_err());
    disconnect(&mut p, Premiumize).unwrap();
    assert!(!Settings::from_profile(&p).enabled);
    assert_eq!(Settings::from_profile(&p).provider, None);
}

#[test]
fn parser_rejects_mixed_owners_invalid_hash_and_conflicting_indices() {
    assert!(Candidate::parse(&json!({"infoHash":"no"})).is_none());
    assert!(
        Candidate::parse(&json!({"infoHash":ONE,"url":format!("magnet:?xt=urn:btih:{TWO}")}))
            .is_none()
    );
    assert!(Candidate::parse(&json!({"url":format!("torrent://{ONE}/1"),"fileIdx":0})).is_none());
    assert!(Candidate::parse(&json!({"url":format!("torrent://{ONE}/1")})).is_some());
    assert!(
        Candidate::parse(&json!({"url":format!("magnet:?xt=urn:btih:{ONE}&tr=ignored")})).is_some()
    );
    assert!(
        Candidate::parse(&json!({"infoHash":ONE,"url":"https://example.invalid/video"})).is_none()
    );
    for (service, cached) in [("premiumize", false), ("realdebrid", true), ("other", true)] {
        assert!(Candidate::parse(&json!({"clientResolve":{"infoHash":ONE,"type":"debrid","service":service,"isCached":cached}})).is_none())
    }
    let s = direct(Torbox);
    assert!(!serde_json::to_string(&s).unwrap().contains(ONE));
    let p = account(Premiumize);
    assert!(Job::resolve(&p, &s, &episode()).is_err());
    let mut restored: Source = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert!(restored.debrid.take().is_none());
}

#[test]
fn priority_filters_preserve_ordinary_rows_and_unrelated_advanced_preferences() {
    let mut p = account(Torbox);
    let mut rows = vec![];
    for (i, (name, size)) in [
        ("Fixture.1080p.Web-DL.HEVC.HDR10.mkv", 8),
        ("Fixture.2160p.HEVC.DV.mkv", 7),
        ("Fixture.2160p.HEVC.HDR10.mkv", 12),
        ("Fixture.1080p.HEVC.HDR10.mkv", 14),
        ("Fixture.2160p.AVC.HDR10.mkv", 22),
    ]
    .into_iter()
    .enumerate()
    {
        let mut row = source(
            json!({"infoHash":ONE,"fileIdx":i,"behaviorHints":{"filename":name,"videoSize":size*1_000_000_000u64}}),
        );
        row.detail = i.to_string();
        rows.push(row)
    }
    rows.push(direct(Premiumize));
    rows.push(Source {
        name: "Ordinary".into(),
        uri: "https://example.invalid/asset".into(),
        ..Default::default()
    });
    let mut pass = rows.clone();
    prepare(&Profile::default(), &mut pass);
    assert_eq!(pass.len(), 1);
    assert!(pass[0] == rows[6]);
    p.settings.insert(PREFERENCES.into(),json!({"maxPerResolution":1,"sizeMaxGb":20,"requiredEncodes":["HEVC"],"excludedVisualTags":["DV"]}).to_string());
    set_filter(&mut p, SORT, "SIZE_DESC").unwrap();
    set_filter(&mut p, MAX_RESULTS, "2").unwrap();
    prepare(&p, &mut rows);
    assert_eq!(
        rows.iter().map(|s| s.detail.as_str()).collect::<Vec<_>>(),
        ["3", "2", ""]
    );
    assert!(set_filter(&mut p, SORT, "DANGEROUS").is_err());
    assert_eq!(rows.last().unwrap().name, "Ordinary");
}

#[test]
fn background_budget_limits_distinct_hashes_and_never_requests_links() {
    let mut s = Server::new(|c| {
        auth(&c);
        assert_eq!(c.path, "/v1/api/torrents/checkcached?format=object");
        assert_eq!(c.json()["hashes"], json!([ONE]));
        ok(json!({"success":true,"data":{(ONE):{"size":31}}}))
    });
    let mut p = paired(&s, Torbox);
    let rows = vec![
        source(json!({"infoHash":ONE})),
        source(json!({"infoHash":ONE})),
        source(json!({"infoHash":TWO})),
    ];
    assert!(Job::preflight(&p, &rows).unwrap().is_none());
    p.settings.insert(LIMIT.into(), "1".into());
    let job = Job::preflight(&p, &rows).unwrap().unwrap();
    let Outcome::Availability(out) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(
        out.iter()
            .map(|s| s.debrid.as_ref().unwrap().cached)
            .collect::<Vec<_>>(),
        [Some(true), Some(true), None]
    );
    assert_eq!(out[0].video_size, 31);
    assert_eq!(s.finish(), 1)
}

#[test]
fn torbox_refuses_uncached_and_auto_selects_unique_episode_over_larger_file() {
    let mut s = Server::new(|c| {
        auth(&c);
        match c.route() {
            "/v1/api/torrents/checkcached" => ok(json!({"success":true,"data":{}})),
            "/v1/api/torrents/createtorrent" => {
                let text = String::from_utf8(c.body).unwrap();
                assert!(
                    text.contains("name=\"add_only_if_cached\"\r\n\r\ntrue")
                        && text.contains("name=\"allow_zip\"\r\n\r\nfalse")
                );
                assert!(text.contains(ONE) && !text.contains("tracker"));
                ok(json!({"success":true,"data":{"torrent_id":21,"hash":ONE}}))
            }
            "/v1/api/torrents/mylist" => {
                ok(json!({"success":true,"data":{"id":21,"hash":ONE,"files":[
                {"id":5,"name":"Show.S01E03.srt"},{"id":7,"name":"Show.S01E030.mkv","size":1024},
                {"id":3,"name":"Show.01x003.mkv","size":12}]}}))
            }
            "/v1/api/torrents/requestdl" => {
                assert!(
                    c.path.contains("torrent_id=21&file_id=3") && c.path.contains("redirect=false")
                );
                ok(json!({"success":true,"data":url(&c)}))
            }
            _ => panic!(),
        }
    });
    let mut p = paired(&s, Torbox);
    let miss = Job::resolve(&p, &source(json!({"infoHash":TWO})), &episode()).unwrap();
    assert!(run(&s, miss).err().unwrap().contains("not cached"));
    let mut row = direct(Torbox);
    row.headers.push(("Cookie".into(), "private".into()));
    let job = Job::resolve(&p, &row, &episode()).unwrap();
    let Outcome::Playable(out) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(out.filename, "Show.01x003.mkv");
    assert_eq!(out.video_size, 12);
    assert_eq!(out.uri, format!("{}/asset.mp4", s.base));
    assert!(out.headers.is_empty() && out.debrid.is_none());
    assert_eq!(s.finish(), 4)
}

#[test]
fn device_code_pending_then_accepted_no_authorization_sent_to_pairing_endpoints() {
    for provider in Provider::ALL {
        let mut pending = true;
        let mut s = Server::new(move |c| {
            let path = c.route();
            if path.ends_with("/me") || path.ends_with("/info") {
                auth(&c);
                return ok(json!({"success":true,"status":"success"}));
            }
            assert!(!c.headers.contains_key("authorization"));
            let body = String::from_utf8_lossy(&c.body);
            if path.ends_with("/start") || body.contains("response_type=device_code") {
                let url = format!("http://{}/pair", c.headers["host"]);
                return match provider {
                    Torbox => ok(
                        json!({"success":true,"data":{"code":"DISPLAY","device_code":"pair-1","verification_url":url,"interval":3}}),
                    ),
                    Premiumize => ok(
                        json!({"user_code":"DISPLAY","device_code":"pair-2","verification_uri":url,"interval":3,"expires_in":300}),
                    ),
                };
            }
            match provider {
                Torbox => assert_eq!(c.json()["device_code"], "pair-1"),
                Premiumize => {
                    assert!(body.contains("grant_type=device_code") && body.contains("code=pair-2"))
                }
            }
            if pending {
                pending = false;
                return (400, json!({"error":"authorization_pending"}), "");
            }
            match provider {
                Torbox => ok(json!({"success":true,"data":{"access_token":SYNTHETIC}})),
                Premiumize => ok(json!({"access_token":SYNTHETIC})),
            }
        });
        let mut p = Profile::new(1, "Pair");
        let job = Job::connect(&p, provider, "local-id").unwrap();
        let Outcome::Device(mut d) = list(&s, &mut p, job) else {
            panic!()
        };
        assert_eq!(d.code, "DISPLAY");
        assert!(Job::poll(&p, &d).is_err());
        d.next_ms = 0;
        let mut expired = d.clone();
        expired.expires_ms = 0;
        assert!(Job::poll(&p, &expired).is_err());
        let job = Job::poll(&p, &d).unwrap();
        let Outcome::Device(mut d) = list(&s, &mut p, job) else {
            panic!()
        };
        assert!(!Settings::from_profile(&p).connected(provider));
        d.next_ms = 0;
        let job = Job::poll(&p, &d).unwrap();
        assert!(matches!(list(&s,&mut p,job),Outcome::Connected(pr) if pr==provider));
        assert!(
            Settings::from_profile(&p).connected(provider) && !Settings::from_profile(&p).enabled
        );
        assert!(Job::poll(&p, &d).is_err());
        assert_eq!(s.finish(), 4)
    }
}
#[test]
fn premiumize_batch_uncached_ambiguous_requires_explicit_choice_and_keeps_user_headers_out() {
    let mut s = Server::new(|c| {
        auth(&c);
        let fields: Vec<_> = url::form_urlencoded::parse(&c.body).collect();
        match c.route() {
            "/api/cache/check" => {
                assert_eq!(fields.len(), 2);
                assert_eq!(fields[0].0, "items[]");
                assert!(fields[0].1.ends_with(ONE) && fields[1].1.ends_with(TWO));
                ok(json!({"status":"success","response":[true,false],"filesize":["540","1"]}))
            }
            "/api/transfer/directdl" => {
                assert_eq!(fields[0].0, "src");
                assert_eq!(fields[0].1, format!("magnet:?xt=urn:btih:{ONE}"));
                ok(json!({"status":"success","content":[
                    {"path":"A/Show.S01E03.mp4","link":url(&c),"size":3},
                    {"path":"B/Show.S01E03.mp4","link":url(&c),"size":8},
                    {"path":"A/other.txt","link":url(&c),"size":800}]}))
            }
            _ => panic!(),
        }
    });
    let mut p = paired(&s, Premiumize);
    let sources = [
        source(json!({"infoHash":ONE,"fileIdx":0,"sources":["tracker:private"]})),
        source(json!({"infoHash":TWO})),
    ];
    let job = Job::availability(&p, &sources).unwrap().unwrap();
    let Outcome::Availability(rows) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].video_size, 540);
    let job = Job::resolve(&p, &rows[0], &episode()).unwrap();
    let Outcome::Choose(choices) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[1].folder, "B");
    assert!(Job::choose(&paired(&s, Premiumize), &choices[1]).is_err());
    let job = Job::choose(&p, &choices[1]).unwrap();
    let Outcome::Playable(out) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(out.video_size, 8);
    assert!(out.headers.is_empty());
    disconnect(&mut p, Premiumize).unwrap();
    assert!(Job::choose(&p, &choices[0]).is_err());
    assert_eq!(s.finish(), 2)
}

#[test]
fn explicit_cloud_browse_and_open_only_playable_files_and_correct_provider_routes() {
    for provider in Provider::ALL {
        let mut s = Server::new(move |c| {
            auth(&c);
            let path = c.route();
            if path.ends_with("/mylist") {
                assert!(c.path.ends_with("?offset=0&limit=100"));
                let parent = path.split('/').nth(3).unwrap();
                return ok(
                    json!({"success":true,"data":[{"id":"8","name":parent,"files":[
                    {"id":0,"name":"Asset","short_name":"Generated.mkv","size":12},{"id":1,"name":"notes.txt"}]}]}),
                );
            }
            if path.ends_with("/requestdl") {
                let field = match path.split('/').nth(3).unwrap() {
                    "torrents" => "torrent_id",
                    "usenet" => "usenet_id",
                    "webdl" => "web_id",
                    _ => panic!(),
                };
                assert!(c.path.contains(&format!("{field}=8&file_id=0")));
                return ok(json!({"success":true,"data":url(&c)}));
            }
            if path == "/api/item/listall" {
                return ok(
                    json!({"status":"success","files":[{"id":"first","path":"Series/Local.mp4","size":10},{"id":"second","path":"Series/Test.srt"}]}),
                );
            }
            assert_eq!(c.path, "/api/item/details?id=first");
            ok(json!({"status":"success","id":"first","link":url(&c),"name":"Final.mp4","size":20}))
        });
        let mut p = paired(&s, provider);
        p.settings.insert(ENABLED.into(), "false".into());
        let job = Job::cloud(&p, provider).unwrap();
        let Outcome::Cloud(items) = list(&s, &mut p, job) else {
            panic!()
        };
        assert_eq!(items.len(), if provider == Torbox { 3 } else { 1 });
        for item in items {
            let job = Job::open(&p, &item).unwrap();
            let Outcome::Playable(row) = list(&s, &mut p, job) else {
                panic!()
            };
            assert_eq!(
                row.filename,
                if provider == Torbox {
                    "Generated.mkv"
                } else {
                    "Final.mp4"
                }
            );
            assert!(row.uri.starts_with(&s.base) && row.headers.is_empty());
        }
        assert_eq!(s.finish(), if provider == Torbox { 6 } else { 2 })
    }
}

#[test]
fn refused_pairing_redirect_malformed_replies_and_cancelled_jobs_are_redacted() {
    let mut s = Server::new(
        |c| match c.headers.get("authorization").map(String::as_str) {
            Some("Bearer deny") => err(403),
            Some("Bearer redirect") => {
                (302, json!({}), "Location: http://127.0.0.1:1/rejected\r\n")
            }
            Some("Bearer busy") => err(429),
            Some("Bearer malformed") => ok(json!({"success":false,"error":"private-diagnostic"})),
            _ => panic!(),
        },
    );
    let p = Profile::new(1, "Viewer");
    for key in ["deny", "redirect", "busy", "malformed"] {
        let error = run(&s, Job::validate(&p, Torbox, key).unwrap())
            .err()
            .unwrap();
        assert!(!error.contains("private-diagnostic") && !error.contains(&s.base));
    }
    let never = Job::validate(&p, Torbox, "never")
        .unwrap()
        .fixture(&s.base)
        .unwrap();
    assert!(never.run(&net::client(4), &AtomicBool::new(false)).is_err());
    let production = account(Torbox);
    assert!(
        Job::cloud(&production, Torbox)
            .unwrap()
            .fixture(&s.base)
            .is_err()
    );
    assert!(Job::validate(&p, Torbox, "x\r\ny").is_err());
    assert_eq!(s.finish(), 4);
}

#[test]
fn external_playable_url_rejected_in_isolation_and_stale_validation_cannot_mutate_profile() {
    let mut s = Server::new(|c| {
        auth(&c);
        if c.route() == "/api/account/info" {
            return ok(json!({"status":"success"}));
        }
        ok(
            json!({"status":"success","content":[{"path":"Show.S01E03.mkv","link":"https://example.invalid/fake"}]}),
        )
    });
    let mut p = paired(&s, Premiumize);
    let reply = run(&s, Job::validate(&p, Premiumize, SYNTHETIC).unwrap()).unwrap();
    p.identity.remote_id = "another-viewer".into();
    assert!(reply.apply(&mut p).is_err());
    let job = Job::resolve(&p, &direct(Premiumize), &episode()).unwrap();
    assert!(run(&s, job).is_err());
    assert_eq!(s.finish(), 2);
}

#[test]
fn release_templates_support_legacy_conditional_labels_and_bound_expansion() {
    let mut p = account(Torbox);
    let original = source(
        json!({"clientResolve":{"type":"debrid","isCached":true,"service":"torbox","infoHash":ONE,"filename":"Generated.2160p.WEB-DL.HEVC.mkv","season":1,"episode":3,
        "stream":{"raw":{"size":1073741824u64,"parsed":{"parsed_title":"generated sample","duration":3721,"languages":["eng","ita"]}}}}}),
    );
    let mut rows = vec![original.clone()];
    prepare(&p, &mut rows);
    assert_eq!(rows[0].name, "2160p TB Instant");
    p.settings.insert(
        NAME.into(),
        r#"{stream.resolution} {service.shortName} {service.cached::istrue["Ready"||"Not Ready"]}"#
            .into(),
    );
    p.settings.insert(DESCRIPTION.into(),"{stream.quality} {stream.encode}\n{stream.size::bytes} {stream.seasonEpisode} {stream.duration::time}\n{stream.title::title} {stream.languages::join(' | ')} {debrid_torbox_api_key}".into());
    prepare(&p, &mut rows);
    assert_eq!(rows[0].name, "2160p TB Ready");
    assert_eq!(
        rows[0].detail,
        "WEB-DL HEVC\n1 GB S01E03 1h 2m\nGenerated Sample EN | IT"
    );
    p.settings
        .insert(NAME.into(), "{stream.filename}".repeat(600));
    p.settings.insert(DESCRIPTION.into(), String::new());
    let mut rows = vec![original];
    prepare(&p, &mut rows);
    assert_eq!(rows[0].name, "Synthetic");
    assert!(rows[0].detail.is_empty())
}

#[test]
fn cache_evidence_is_bound_to_the_exact_provider_and_budget_is_live_per_profile() {
    let mut s = Server::new(|c| {
        assert_eq!(c.route(), "/v1/api/torrents/checkcached");
        ok(json!({"success":true,"data":{(ONE):{"size":10},(TWO):{"size":20}}}))
    });
    let mut p = paired(&s, Torbox);
    p.settings.insert(LIMIT.into(), "2".into());
    let sources = [
        source(json!({"infoHash":ONE})),
        source(json!({"infoHash":TWO})),
    ];
    let mut checked = Vec::new();
    for i in 0..4 {
        let job = Job::preflight(&p.clone(), &sources).unwrap().unwrap();
        let Outcome::Availability(rows) = list(&s, &mut p, job) else {
            panic!()
        };
        assert_eq!(
            rows[0].debrid.as_ref().unwrap().cached,
            if i == 3 { None } else { Some(true) }
        );
        if i == 0 {
            checked = rows
        }
    }
    let job = Job::availability(&p, &sources).unwrap().unwrap();
    let Outcome::Availability(rows) = list(&s, &mut p, job) else {
        panic!()
    };
    assert_eq!(rows[0].debrid.as_ref().unwrap().cached, Some(true));
    assert!(Job::resolve(&p, &checked[0], &episode()).is_ok());
    p.settings
        .insert(Premiumize.key().into(), "other-synthetic".into());
    p.settings.insert(PREFERRED.into(), "premiumize".into());
    assert!(Job::resolve(&p, &checked[0], &episode()).is_err());
    p.settings.insert(PREFERRED.into(), "torbox".into());
    p.settings
        .insert(Torbox.key().into(), "another-synthetic".into());
    assert!(Job::resolve(&p, &checked[0], &episode()).is_err());
    prepare(&p, &mut checked);
    assert!(checked.is_empty());
    assert_eq!(s.finish(), 4)
}
