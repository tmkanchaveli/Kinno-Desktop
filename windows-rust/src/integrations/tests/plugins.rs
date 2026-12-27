//! Generated contract data only. QuickJS cases use local programs defined below.
use super::{Answer, Call, Server, err, movie, ok};
use crate::{
    integrations::{self, plugins::*},
    model::{Data, Episode, Profile},
    net,
    storage::{Legacy, Result},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const SAMPLE: &str = "/* synthetic plain text A */";
const NEXT: &str = "/* synthetic plain text B */";
fn hash(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}
fn profile() -> Profile {
    Profile::new(1, "First")
}
fn entry() -> Value {
    json!({"name":"Example","version":"1.0","description":"Camera choices","id":"camera",
        "filename":"scrapers/sample.js","supportedTypes":["movie","show"],"contentLanguage":["en","ka"],"enabled":true,
        "supportedPlatforms":["Desktop","jvm"],"disabledPlatforms":["android"],"supportedFormats":["HLS","MP4"],
        "supportsExternalPlayer":false,"limited":true,"hasSettings":true})
}
fn manifest(scrapers: Value) -> Value {
    json!({"name":"Example library","version":"1.0","author":"Generated","scrapers":scrapers})
}

fn server() -> Server {
    Server::new(|c| serve(&c, SAMPLE))
}
fn serve(c: &Call, script: &str) -> Answer {
    assert_eq!(c.method, "GET");
    assert!(!c.headers.contains_key("authorization") && !c.headers.contains_key("cookie"));
    if c.route() == "/sample/manifest.json" {
        assert_eq!(c.path, "/sample/manifest.json?config=local");
        let mut active = entry();
        // The generic JSON server writes the synthetic code as a JSON
        // string literal. Pin exactly the bytes sent over this test socket.
        active["sha256"] = hash(&json!(script).to_string()).into();
        ok(manifest(
            json!([active,{"id":"disabled","name":"Off","version":"1","filename":"off.js","enabled":false},
            {"id":"other","name":"Other","version":"1","filename":"other.js","disabledPlatforms":[crate::SYSTEM_NAME.to_ascii_uppercase()]}]),
        ))
    } else {
        assert_eq!(c.path, "/sample/scrapers/sample.js");
        ok(json!(script))
    }
}
fn run(job: Job) -> Result<Reply> {
    job.run(&net::client(4), &AtomicBool::new(true))
}
fn inspect(s: &Server, p: &mut Profile) -> Review {
    let url = format!("{}/sample?config=local#ignored", s.base);
    let Outcome::Review(v) = run(Job::inspect(p, &url).unwrap())
        .unwrap()
        .apply(p)
        .unwrap()
    else {
        panic!()
    };
    v
}
fn refresh(p: &mut Profile, id: &str) -> Review {
    let Outcome::Review(v) = run(Job::refresh(p, id).unwrap()).unwrap().apply(p).unwrap() else {
        panic!()
    };
    v
}
fn install(p: &mut Profile, v: &Review) -> String {
    let Outcome::Installed(id) = run(Job::install(p, v).unwrap()).unwrap().apply(p).unwrap() else {
        panic!()
    };
    id
}
fn authorize(s: &Server, p: &mut Profile) -> (String, String) {
    let review = inspect(s, p);
    let id = review.repository().scrapers[0].id.clone();
    let repo = install(p, &review);
    configure(p, &repo, None, true, true).unwrap();
    configure(p, &repo, Some(&id), true, true).unwrap();
    (repo, id)
}
fn fields() -> String {
    json!([
        {"type":"header","label":"General"},
        {"type":"info","description":"Local only"},
        {"type":"text","label":"Key","key":"secret","isPassword":true,"defaultValue":"never-store"},
        {"type":"toggle","label":"HD","key":"hd","defaultValue":true},
        {"type":"select","key":"angle","label":"Camera","defaultValue":"a","options":[{"value":"a","label":"Main"},{"value":"b","label":"Other"}]}
    ]).to_string()
}
fn values() -> Value {
    json!({"secret":"synthetic-only","angle":"b","hd":true})
}
fn rows(s: &Server) -> String {
    json!([{"title":"Camera","url":format!("{}/sample.mp4",s.base),"quality":"1080p","size":"3 GB","language":"English",
        "headers":{"X-Test":"synthetic","Range":"bytes=0-"},"subtitles":[{"url":format!("{}/one.vtt",s.base),"language":"EN","name":"Primary"},
        {"url":format!("{}/private.vtt",s.base),"headers":{"Authorization":"private"}}]}]).to_string()
}

#[test]
fn staged_manifest_download_approval_and_platform_flags_are_separate() {
    let mut s = server();
    let mut p = profile();
    let review = inspect(&s, &mut p);
    assert!(p.plugins.repositories.is_empty() && !review.is_update());
    let r = review.repository();
    assert_eq!(
        (r.name.as_str(), r.version.as_str(), r.scrapers.len()),
        ("Example library", "1.0", 3)
    );
    let active = &r.scrapers[0];
    assert!(active.supports("series") && active.has_settings && active.compatible);
    assert_eq!(active.languages, ["en", "ka"]);
    assert_eq!(active.formats, ["HLS", "MP4"]);
    assert_eq!(active.limited, Some(true));
    assert_eq!(active.external_player, Some(false));
    assert!(!r.scrapers[1].manifest_enabled && !r.scrapers[2].compatible);
    let id = install(&mut p, &review);
    assert_eq!(p.plugins.selected("movie").count(), 0);
    assert!(Job::install(&p, &review).is_err());
    for unsupported in &r.scrapers[1..] {
        assert!(configure(&mut p, &id, Some(&unsupported.id), true, true).is_err())
    }
    configure(&mut p, &id, Some(&active.id), true, false).unwrap();
    let first = prepare(&p, &active.id, &movie(), &Episode::default(), "en").unwrap();
    assert!(!first.network);
    assert!(first.sources(&p, &rows(&s)).is_err());
    assert!(first.sources(&p, "[]").unwrap().is_empty());
    configure(&mut p, &id, None, true, true).unwrap();
    assert!(first.check(&p).is_err());
    configure(&mut p, &id, Some(&active.id), true, true).unwrap();
    let clip = prepare(&p, &active.id, &movie(), &Episode::default(), "en").unwrap();
    assert!(clip.network);
    let stored = p.clone();
    let cloned = prepare(&stored, &active.id, &movie(), &Episode::default(), "en").unwrap();
    assert!(Arc::ptr_eq(&clip.code, &cloned.code));
    let restored: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(clip.check(&restored).is_err());
    assert!(prepare(&restored, &active.id, &movie(), &Episode::default(), "en").is_ok());
    assert!(Job::inspect(&p, &format!("{}/sample?config=local", s.base)).is_err());
    assert_eq!(s.finish(), 2)
}

#[test]
fn disabled_malformed_duplicate_and_unsafe_entries_cannot_install_or_redirect() {
    for invalid in [
        json!({"version":"1","scrapers":[entry()]}),
        json!({"version":" ","name":"Bad","scrapers":[entry()]}),
        manifest(json!([])),
        manifest(json!([{"id":"a","name":"Bad","version":"1","filename":"x.js","enabled":null}])),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"x.js","supportedTypes":null}]),
        ),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"x.js","hasSettings":null}]),
        ),
        manifest(
            json!([{"id":"a","name":"https://example.invalid/?credential=test","version":"1","filename":"x.js"}]),
        ),
        manifest(json!([entry(), entry()])),
        manifest(json!([{"id":"a","name":"Bad","version":"1","filename":"../unsafe.js"}])),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"//example.invalid/unsafe.js"}]),
        ),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"http://127.0.0.1:1/other"}]),
        ),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"x.js","sha256":"invalid"}]),
        ),
        manifest(
            json!([{"id":"a","name":"Bad","version":"1","filename":"x.js","enabled":"false"}]),
        ),
    ] {
        let mut s = Server::new(move |_| ok(invalid.clone()));
        let p = profile();
        assert!(run(Job::inspect(&p, &s.base).unwrap()).is_err());
        assert_eq!(s.finish(), 1)
    }
    let mut s = Server::new(|_| (302, json!({}), "Location: http://127.0.0.1:1/forbidden\r\n"));
    let p = profile();
    assert!(run(Job::inspect(&p, &s.base).unwrap()).is_err());
    assert!(
        Job::inspect(
            &p,
            &format!(
                "http://user@{}/manifest.json",
                s.base.trim_start_matches("http://")
            )
        )
        .is_err()
    );
    assert!(Job::inspect(&p, "file:///C:/example").is_err());
    assert_eq!(s.finish(), 1)
}

#[test]
fn stale_profile_changed_consent_and_cancellation_stop_publication() {
    let mut s = server();
    let mut p = profile();
    let review = inspect(&s, &mut p);
    let mut other = profile();
    assert!(Job::install(&other, &review).is_err());
    let mut switched = p.clone();
    switched.identity.owner = "other".into();
    assert!(Job::install(&switched, &review).is_err());
    let prepared = run(Job::install(&p, &review).unwrap()).unwrap();
    assert!(prepared.apply(&mut other).is_err());
    let prepared = run(Job::install(&p, &review).unwrap()).unwrap();
    set_enabled(&mut p, false).unwrap();
    assert!(prepared.apply(&mut p).is_err());
    set_enabled(&mut p, true).unwrap();
    let j = Job::inspect(&p, &s.base).unwrap();
    assert!(j.run(&net::client(2), &AtomicBool::new(false)).is_err());
    assert!(p.plugins.repositories.is_empty() && other.plugins.repositories.is_empty());
    assert_eq!(s.finish(), 3)
}

#[test]
fn settings_validate_secrets_and_result_headers_are_source_scoped() {
    let mut s = server();
    let mut p = profile();
    let (_, id) = authorize(&s, &mut p);
    let form = layout(&p, &id).unwrap();
    for bad in [
        "{}",
        r#"[{"type":"script","label":"Bad"}]"#,
        r#"[{"type":"text","label":"Test","key":"__proto__"}]"#,
        r#"[{"type":"select","key":"language","label":"Language","options":[]}]"#,
    ] {
        assert!(form.apply_layout(&mut p, bad).is_err());
    }
    form.apply_layout(&mut p, &fields()).unwrap();
    let f = &p.plugins.scraper(&id).unwrap().schema;
    assert_eq!(f.len(), 5);
    assert!(f[2].password && f[2].default.is_null());
    assert!(set_values(&mut p, &id, &json!({"hd":"true"})).is_err());
    assert!(set_values(&mut p, &id, &json!({"angle":"unknown"})).is_err());
    assert!(set_values(&mut p, &id, &json!({"unexpected":true})).is_err());
    set_values(&mut p, &id, &values()).unwrap();
    assert!(layout(&p, &id).unwrap().settings == json!({}));
    let mut title = super::episode();
    title.external_ids.push("tmdb:123".into());
    let invocation = prepare(&p, &id, &title, &title.episodes[0], "ka-GE").unwrap();
    assert_eq!(invocation.settings, values());
    assert_eq!(
        invocation.args,
        json!({"tmdbId":"123","imdbId":"tt2222222","mediaType":"tv","season":1,"episode":3,"language":"ka-GE"})
    );
    let output = invocation.sources(&p, &rows(&s)).unwrap();
    assert_eq!(output.len(), 1);
    let src = &output[0];
    assert_eq!(src.provider, id);
    assert_eq!(src.detail, "1080p • 3 GB • English");
    assert_eq!(src.headers, vec![("X-Test".into(), "synthetic".into())]);
    assert_eq!(src.remote.len(), 1);
    assert_eq!(src.remote[0].lang, "EN");
    for bad in [
        json!({}),
        json!([{"url":"file:///C:/test.mp4"}]),
        json!([{"url":"https://example.invalid/source","headers":{"Host":"other"}}]),
        json!([{"url":"https://example.invalid/source","headers":{"Cookie":"private"}}]),
    ] {
        assert!(invocation.sources(&p, &bad.to_string()).is_err())
    }
    set_grouped(&mut p, true).unwrap();
    assert!(invocation.sources(&p, &rows(&s)).is_err());
    let grouped = prepare(&p, &id, &title, &title.episodes[0], "ka")
        .unwrap()
        .sources(&p, &rows(&s))
        .unwrap();
    assert!(
        grouped[0].provider.starts_with("plugin-repo-")
            && grouped[0].detail.starts_with("Example •")
    );
    assert_eq!(s.finish(), 2)
}

#[test]
fn failed_updates_roll_back_and_even_same_version_edits_need_new_grants() {
    let mode = Arc::new(AtomicUsize::new(0));
    let remote = mode.clone();
    let mut s = Server::new(move |c| {
        let m = remote.load(Ordering::Acquire);
        if c.route().ends_with(".js") {
            match m {
                1 => return err(503),
                2 => return ok(json!(NEXT)),
                3 => return ok(json!("x".repeat(512 * 1024))),
                _ => (),
            }
        }
        serve(&c, if m == 4 { NEXT } else { SAMPLE })
    });
    let mut p = profile();
    let (repo, id) = authorize(&s, &mut p);
    layout(&p, &id)
        .unwrap()
        .apply_layout(&mut p, &fields())
        .unwrap();
    set_values(&mut p, &id, &values()).unwrap();
    let first = prepare(&p, &id, &movie(), &Episode::default(), "en").unwrap();
    for n in 1..=3 {
        mode.store(n, Ordering::Release);
        let before = p.plugins.clone();
        let draft = refresh(&mut p, &repo);
        assert!(draft.is_update());
        let error = run(Job::install(&p, &draft).unwrap()).err().unwrap();
        assert!(!error.contains(&s.base) && !error.contains("private-diagnostic"));
        assert!(before == p.plugins);
        assert!(first.check(&p).is_ok())
    }
    mode.store(0, Ordering::Release);
    let draft = refresh(&mut p, &repo);
    install(&mut p, &draft);
    assert_eq!(p.plugins.scraper(&id).unwrap().values(), &values());
    let still = prepare(&p, &id, &movie(), &Episode::default(), "en").unwrap();
    assert!(still.network && still.code == first.code);
    mode.store(4, Ordering::Release);
    let draft = refresh(&mut p, &repo);
    install(&mut p, &draft);
    let scraper = p.plugins.scraper(&id).unwrap();
    assert!(
        scraper.installed() && !scraper.enabled && !scraper.network && scraper.schema.is_empty()
    );
    assert_eq!(scraper.values(), &json!({}));
    assert!(!p.plugins.repository(&repo).unwrap().network);
    assert!(still.check(&p).is_err());
    assert!(prepare(&p, &id, &movie(), &Episode::default(), "en").is_err());
    remove(&mut p, &repo).unwrap();
    assert!(p.plugins.repositories.is_empty());
    assert_eq!(s.finish(), 12)
}

#[test]
fn network_timeout_never_produces_an_installable_review() {
    let mut s = Server::new(|_| {
        std::thread::sleep(Duration::from_millis(160));
        ok(manifest(json!([entry()])))
    });
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_millis(65)))
            .build(),
    );
    let p = profile();
    let result = Job::inspect(&p, &s.base)
        .unwrap()
        .run(&agent, &AtomicBool::new(true));
    assert!(result.is_err() && p.plugins.repositories.is_empty());
    assert_eq!(s.finish(), 1)
}

#[test]
fn inheritance_has_separate_permission_values_and_no_manifest_or_primary_secrets() {
    let mut s = server();
    let mut d = Data::default();
    let (repo, id) = authorize(&s, d.active_mut());
    layout_data(&d, &id)
        .unwrap()
        .apply_layout_data(&mut d, &fields())
        .unwrap();
    set_shared_values(&mut d, &id, &values()).unwrap();
    let original = d.active().plugins.clone();
    let primary = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    let mut child = Profile::new(2, "Second");
    child.inherited_plugins = true;
    d.profiles.push(child);
    d.switch(2).unwrap();
    assert!(primary.sources_data(&d, &rows(&s)).is_err());
    assert!(Job::refresh(d.active(), &repo).is_err());
    assert!(remove(d.active_mut(), &repo).is_err());
    let view = effective(&d);
    let public = serde_json::to_string(&view).unwrap();
    assert!(
        !public.contains("synthetic-only")
            && !public.contains("?config=local")
            && !public.contains(&s.base)
    );
    let child = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    assert_eq!(child.settings, json!({}));
    assert!(Arc::ptr_eq(&primary.code, &child.code) && !child.network);
    configure_shared(&mut d, &repo, None, true, true).unwrap();
    assert!(
        !prepare_data(&d, &id, &movie(), &Episode::default(), "en")
            .unwrap()
            .network
    );
    configure_shared(&mut d, &repo, Some(&id), true, true).unwrap();
    layout_data(&d, &id)
        .unwrap()
        .apply_layout_data(&mut d, &fields())
        .unwrap();
    set_shared_values(&mut d, &id, &json!({"hd":false,"angle":"a"})).unwrap();
    let second = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    assert!(second.network);
    assert_eq!(second.settings, json!({"hd":false,"angle":"a"}));
    assert!(second.sources_data(&d, &rows(&s)).is_ok());
    assert!(d.profiles[0].plugins == original);
    d.switch(1).unwrap();
    assert!(second.check_data(&d).is_err());
    configure_shared(&mut d, &repo, Some(&id), true, false).unwrap();
    d.switch(2).unwrap();
    assert!(second.check_data(&d).is_err());
    let view = effective(&d);
    let scraper = view.scraper(&id).unwrap();
    assert!(!scraper.enabled && !scraper.network && scraper.values() == &json!({}));
    assert_eq!(s.finish(), 2)
}

#[test]
fn imported_plugin_preserves_metadata_but_never_executes_or_inherits_ambiguous_values() {
    let mut s = server();
    let url = format!("{}/sample/manifest.json?config=local", s.base);
    let old_id = format!("{}:camera", url.to_lowercase());
    let snapshot=json!({"pluginsEnabled":true,"groupStreamsByRepository":true,
        "repositories":[{"manifestUrl":url,"name":"Legacy","version":"0.4","scraperCount":1,"lastUpdated":456}],
        "scrapers":[{"id":old_id,"repositoryUrl":url,"name":"First","version":"0.3","filename":"scrapers/sample.js",
            "supportedTypes":["movie","tv"],"enabled":true,"manifestEnabled":true,"hasSettings":true,
            "contentLanguage":["en"],"formats":["mp4"],"code":"outdated-inline-cache"}]}).to_string();
    let mut legacy = Legacy::new();
    let storage = legacy.entry("nuvio_plugins".into()).or_default();
    storage.insert("plugins_state_1".into(), snapshot.clone());
    storage.insert(
        format!("scraper_code_1_{}", hash(&old_id)),
        json!(SAMPLE).to_string(),
    );
    storage.insert(format!("settings_{old_id}"), values().to_string());
    let mut p = profile();
    integrations::migrate(&mut p, &legacy).unwrap();
    let r = &p.plugins.repositories[0];
    let repo = r.id.clone();
    let id = r.scrapers[0].id.clone();
    assert!(p.plugins.group_by_repository && !r.enabled && r.updated_ms == 456);
    assert!(!r.scrapers[0].installed() && r.scrapers[0].has_saved_settings());
    assert!(configure(&mut p, &repo, None, true, true).is_err());
    assert!(prepare(&p, &id, &movie(), &Episode::default(), "en").is_err());
    assert!(configure(&mut p, &repo, Some(&id), true, true).is_err());
    legacy
        .get_mut("nuvio_plugins")
        .unwrap()
        .insert("plugins_state_2".into(), snapshot);
    for slot in [1, 2] {
        let mut other = Profile::new(slot, "Viewer");
        integrations::migrate(&mut other, &legacy).unwrap();
        assert!(!other.plugins.scraper(&id).unwrap().has_saved_settings())
    }
    let review = refresh(&mut p, &repo);
    install(&mut p, &review);
    configure(&mut p, &repo, None, true, true).unwrap();
    configure(&mut p, &repo, Some(&id), true, true).unwrap();
    assert!(restore_values(&mut p, &id).is_err());
    layout(&p, &id)
        .unwrap()
        .apply_layout(&mut p, &fields())
        .unwrap();
    restore_values(&mut p, &id).unwrap();
    assert_eq!(p.plugins.scraper(&id).unwrap().values(), &values());
    assert_eq!(s.finish(), 2)
}

#[test]
fn partial_repository_failure_and_cancellation_do_not_publish_any_code() {
    let alive = Arc::new(AtomicBool::new(true));
    let cancel = Arc::new(AtomicBool::new(false));
    let switch = alive.clone();
    let stop = cancel.clone();
    let mut s = Server::new(move |c| match c.route() {
        "/sample/manifest.json" => ok(manifest(json!([entry(), {"id":"second","name":"Second",
          "version":"1","filename":"second.js","supportedPlatforms":null}]))),
        "/sample/scrapers/sample.js" => {
            if stop.load(Ordering::Acquire) {
                switch.store(false, Ordering::Release);
            }
            ok(json!(SAMPLE))
        }
        "/sample/second.js" => {
            assert!(!stop.load(Ordering::Acquire));
            err(503)
        }
        _ => panic!(),
    });
    let mut p = profile();
    let review = inspect(&s, &mut p);
    let second = &review.repository().scrapers[1];
    assert!(
        second.compatible
            && second.manifest_enabled
            && second.supports("series")
            && second.supports("movie")
    );
    assert!(run(Job::install(&p, &review).unwrap()).is_err());
    cancel.store(true, Ordering::Release);
    assert!(
        Job::install(&p, &review)
            .unwrap()
            .run(&net::client(2), &alive)
            .is_err()
    );
    assert!(p.plugins.repositories.is_empty());
    assert_eq!(s.finish(), 4)
}

#[test]
fn disabled_network_stays_revoked_and_changed_cached_code_cannot_run() {
    let mut s = server();
    let mut d = Data::default();
    let (repo, id) = authorize(&s, d.active_mut());
    let issued = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    set_enabled(d.active_mut(), false).unwrap();
    assert!(prepare_data(&d, &id, &movie(), &Episode::default(), "en").is_err());
    set_enabled(d.active_mut(), true).unwrap();
    assert!(issued.check_data(&d).is_err());
    let later = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    assert!(!later.network);
    configure_shared(&mut d, &repo, None, true, true).unwrap();
    let later = prepare_data(&d, &id, &movie(), &Episode::default(), "en").unwrap();
    assert!(!later.network);
    let mut corrupt = serde_json::to_value(&d.active().plugins).unwrap();
    corrupt["repositories"][0]["scrapers"][0]["code"] = NEXT.into();
    let mut damaged = d.active().clone();
    damaged.plugins = serde_json::from_value(corrupt).unwrap();
    assert!(prepare(&damaged, &id, &movie(), &Episode::default(), "en").is_err());
    assert!(configure(&mut damaged, &repo, Some(&id), true, true).is_err());
    let mut child = Profile::new(2, "Child");
    child.inherited_plugins = true;
    d.profiles.push(child);
    d.active_mut().locked = true;
    d.switch(2).unwrap();
    assert!(effective(&d).repositories.is_empty());
    assert!(configure_shared(&mut d, &repo, None, true, true).is_err());
    assert!(prepare_data(&d, &id, &movie(), &Episode::default(), "en").is_err());
    assert_eq!(s.finish(), 2)
}

// The only executable programs in this section are constants generated
// below. No browser, player or external HTTP client handles a returned URL.
const PROBE_ID: &str = "generated-scraper";
const PROBE_REPO: &str = "generated-repository";
const LOCAL: &str = "http://127.0.0.1:18444";

fn probe_data(origin: &str, code: &str, types: &[&str]) -> Data {
    let mut d = Data::default();
    d.active_mut().history.push("unrelated".into());
    d.active_mut().titles.push(movie());
    let script: Scraper = serde_json::from_value(json!({
        "id":PROBE_ID, "name":"Generated", "version":"1.0","origin":origin,
        "code":code,"digest":hash(code),"network":true,"enabled":true,"has_settings":true,
        "compatible":true,"manifest_enabled":true,"types":types,"settings":{}
    }))
    .unwrap();
    let mut repo = Repository::default();
    repo.id = PROBE_REPO.into();
    repo.version = "1.0".into();
    repo.enabled = true;
    repo.network = true;
    repo.origin = origin.into();
    repo.scrapers.push(script);
    d.active_mut().plugins.repositories.push(repo);
    d
}
fn probe(d: &Data) -> TestReply {
    let job = test_data(d, PROBE_ID).unwrap();
    job.check_data(d).unwrap();
    job.run(&net::client(2), &AtomicBool::new(true))
}

#[test]
fn test_action_uses_the_fixed_movie_or_episode_ignores_personal_titles_and_opens_nothing() {
    let code = r#"
        module.exports.getStreams = async (id,type,season,episode)=>{
            const args=JSON.parse(__get_call_args());
            if(id!=="603"||args.imdbId||args.language!=="en"||TMDB_API_KEY) throw Error();
            const tv=type==="tv"&&season===1&&episode===1;
            if(!tv && !(type==="movie" && season==null && episode==null)) throw Error();
            const rows=[];
            for(let i=0;i<12;i++) {
                rows.push({name:"private-value",title:"private-value",language:"private-value",
                    quality:i===0?(tv?"4k":"1080p"):(i===1?"720P":"private-value"),
                    url:"http://127.0.0.1:18444/private-placeholder/"+i+"?secret=private-value"});
            }
            rows.push(rows[0],{url:"file:///denied"},{url:"http://127.0.0.1:18444/denied",headers:{"Authorization":"private-value"}});
            return rows;
        };
    "#;
    for (types, episode, quality) in [
        (vec!["tv", "movie"], false, "1080p"),
        (vec!["show"], true, "2160p"),
    ] {
        let d = probe_data(LOCAL, code, &types);
        let before = serde_json::to_vec(&d).unwrap();
        let reply = probe(&d);
        let result = reply.finish(&d).unwrap();
        assert_eq!(result.count, 12);
        assert_eq!(result.episode, episode);
        assert_eq!(result.qualities.len(), 8);
        assert_eq!(&result.qualities[0..2], [quality, "720p"]);
        assert!(result.qualities[2..].iter().all(|&v| v == "Unspecified"));
        let label = format!("{result:?}");
        assert!(!label.contains("private") && !label.contains("http"));
        assert_eq!(serde_json::to_vec(&d).unwrap(), before);
        assert_eq!(reply.finish(&d).unwrap(), result);
    }
}

#[test]
fn test_action_needs_exact_installed_review_and_both_grants() {
    let d = probe_data(LOCAL, "exports.getStreams=()=>[]", &["movie"]);
    assert!(test_data(&d, "other").is_err());
    for change in 0..13 {
        let mut changed = d.clone();
        let p = changed.active_mut();
        let r = &mut p.plugins.repositories[0];
        let s = &mut r.scrapers[0];
        match change {
            0 => p.locked = true,
            1 => p.plugins.enabled = false,
            2 => r.enabled = false,
            3 => r.network = false,
            4 => s.enabled = false,
            5 => s.network = false,
            6 => s.compatible = false,
            7 => s.manifest_enabled = false,
            8 => s.digest.clear(),
            9 => s.digest = hash("changed"),
            10 => s.types = vec!["sports".into()],
            11 => {
                let duplicate = s.clone();
                r.scrapers.push(duplicate)
            }
            _ => {
                let duplicate = r.clone();
                p.plugins.repositories.push(duplicate)
            }
        }
        assert!(test_data(&changed, PROBE_ID).is_err(), "case {change}")
    }
}

#[test]
fn test_action_rejects_late_replies_after_config_grant_scope_or_version_changes() {
    let d = probe_data(LOCAL, "exports.getStreams=()=>[]", &["movie"]);
    let ready = test_data(&d, PROBE_ID).unwrap();
    let reply = probe(&d);
    assert_eq!(reply.finish(&d).unwrap().count, 0);
    for change in 0..13 {
        let mut stale = d.clone();
        let p = stale.active_mut();
        let r = &mut p.plugins.repositories[0];
        let s = &mut r.scrapers[0];
        match change {
            0 => p.locked = true,
            1 => p.identity.remote_id = "different".into(),
            2 => r.id = "replacement".into(),
            3 => r.version = "2".into(),
            4 => s.version = "3".into(),
            5 => s.origin = "http://127.0.0.1:18445".into(),
            6 => s.network = false,
            7 => s.types = vec!["tv".into()],
            8 => *s = serde_json::from_value(serde_json::to_value(&*s).unwrap()).unwrap(),
            9 => {
                configure(p, PROBE_REPO, None, true, false).unwrap();
                configure(p, PROBE_REPO, None, true, true).unwrap()
            }
            10 => remove(p, PROBE_REPO).unwrap(),
            11 => stale = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap(),
            _ => {
                stale.profiles.push(Profile::new(2, "Another"));
                stale.active_slot = 2
            }
        }
        assert!(ready.check_data(&stale).is_err(), "case {change}");
        assert!(reply.finish(&stale).is_err(), "case {change}");
    }
}

#[test]
fn test_action_has_no_background_activity_or_retry_and_opens_no_returned_urls() {
    let mut seen = 0;
    let mut server = Server::new(move |c| {
        assert_eq!(c.path, "/diagnostic/movie");
        assert_eq!(c.method, "GET");
        assert!(c.body.is_empty());
        assert!(!c.headers.contains_key("authorization") && !c.headers.contains_key("cookie"));
        seen += 1;
        match seen {
            1 => err(503),
            2 => ok(json!({"mode":"empty"})),
            3 => ok(json!({"mode":"success"})),
            _ => panic!("unexpected automatic request"),
        }
    });
    let code = r#"
        const base="ORIGIN";
        exports.getStreams=async(id,type,season,episode)=>{
            const r=await fetch(base+"/diagnostic/"+type);
            if(!r.ok) throw Error((await r.text())+base);
            const cfg=await r.json();
            if(cfg.mode==="empty")return [];
            return [{url:base+"/never-open",quality:"HD"},
                    {url:{url:base+"/other"},quality:"2160p"}]
        };
    "#
    .replace("ORIGIN", &server.base);
    let d = probe_data(&server.base, &code, &["movie"]);
    let before = serde_json::to_vec(&d).unwrap();
    drop(test_data(&d, PROBE_ID).unwrap());
    let failed = probe(&d);
    let text = failed.finish(&d).unwrap_err();
    assert!(!text.contains("private") && !text.contains("127.0.0.1"));
    let mut next = d.clone();
    configure(next.active_mut(), PROBE_REPO, Some(PROBE_ID), true, false).unwrap();
    assert_ne!(failed.finish(&next).unwrap_err(), text);
    let empty = probe(&d).finish(&d).unwrap();
    assert_eq!(empty.count, 0);
    assert!(empty.qualities.is_empty());
    let result = probe(&d).finish(&d).unwrap();
    assert_eq!(result.count, 2);
    assert_eq!(result.qualities, ["Unspecified", "2160p"]);
    assert_eq!(server.finish(), 3);
    assert_eq!(serde_json::to_vec(&d).unwrap(), before);
}

#[test]
fn test_action_rejects_foreign_reads_without_touching_even_another_local_fixture() {
    let mut foreign = Server::new(|_| panic!("foreign request"));
    let mut owner = Server::new(|_| panic!("unexpected request"));
    for body in [
        format!("await fetch('{}/blocked');return []", foreign.base),
        "throw Error('private-token http://127.0.0.1:1/')".into(),
        "return [{url:'file:///private-token'}]".into(),
        "return Array(301).fill({url:'ignored'})".into(),
        "return [{url:'ignored',quality:'x'.repeat(1048576)}]".into(),
    ] {
        let code = format!("exports.getStreams=async()=>{{{body}}}");
        let d = probe_data(&owner.base, &code, &["movie"]);
        let err = probe(&d).finish(&d).unwrap_err();
        assert!(
            !err.contains("private-token") && !err.contains("127.0.0.1") && !err.contains("://")
        )
    }
    assert_eq!(owner.finish(), 0);
    assert_eq!(foreign.finish(), 0);
}

#[test]
fn test_action_uses_only_viewer_settings_and_rechecks_inherited_grants() {
    let code = r#"
        exports.onSettings=()=>[{type:'text',key:'field',label:'Field',isPassword:true}];
        exports.getStreams=()=>{
            const cfg=JSON.parse(__get_scraper_settings());
            if(cfg.field==='primary-only')throw Error('must not inherit');
            return cfg.field==='local-only' ? [
                {url:'http://127.0.0.1:18444/local',name:cfg.field,quality:cfg.field}
            ]:[];
        };
    "#;
    let mut d = probe_data(LOCAL, code, &["movie"]);
    let setup = |d: &mut Data, value: &str| {
        let form = layout_data(d, PROBE_ID).unwrap();
        let fields = form
            .execute(&net::client(2), &AtomicBool::new(true))
            .unwrap();
        form.apply_layout_data(d, &fields).unwrap();
        set_shared_values(d, PROBE_ID, &json!({"field":value})).unwrap();
    };
    setup(&mut d, "primary-only");
    let before = serde_json::to_vec(d.active()).unwrap();
    let mut viewer = Profile::new(2, "Viewer");
    viewer.inherited_plugins = true;
    d.profiles.push(viewer);
    d.active_slot = 2;
    assert!(test_data(&d, PROBE_ID).is_err());
    configure_shared(&mut d, PROBE_REPO, None, true, true).unwrap();
    assert!(test_data(&d, PROBE_ID).is_err());
    configure_shared(&mut d, PROBE_REPO, Some(PROBE_ID), true, true).unwrap();
    let empty = probe(&d);
    assert_eq!(empty.finish(&d).unwrap().count, 0);
    setup(&mut d, "local-only");
    assert!(empty.finish(&d).is_err());
    let reply = probe(&d);
    let summary = reply.finish(&d).unwrap();
    assert_eq!(summary.count, 1);
    assert_eq!(summary.qualities, ["Unspecified"]);
    assert_eq!(serde_json::to_vec(&d.profiles[0]).unwrap(), before);
    let mut owner_locked = d.clone();
    owner_locked.profiles[0].locked = true;
    assert!(reply.finish(&owner_locked).is_err());
    assert!(test_data(&owner_locked, PROBE_ID).is_err());
    configure(&mut d.profiles[0], PROBE_REPO, Some(PROBE_ID), true, false).unwrap();
    assert!(reply.finish(&d).is_err());
    assert!(test_data(&d, PROBE_ID).is_err());
}

#[test]
fn test_action_cancel_before_or_during_execution_then_recover() {
    let mut server = Server::new(|_| panic!("cancelled test reached its endpoint"));
    let code = format!(
        "exports.getStreams=async()=>{{await fetch('{}/probe');return []}}",
        server.base
    );
    let d = probe_data(&server.base, &code, &["movie"]);
    let job = test_data(&d, PROBE_ID).unwrap();
    let stop = AtomicBool::new(false);
    let agent = net::client(2);
    assert_eq!(job.run(&agent, &stop).finish(&d).unwrap_err(), "Cancelled.");
    assert_eq!(server.finish(), 0);
    let d = probe_data(LOCAL, "exports.getStreams=()=>{while(true){}}", &["movie"]);
    let alive = AtomicBool::new(true);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(30));
            alive.store(false, Ordering::Release);
        });
        let start = std::time::Instant::now();
        let job = test_data(&d, PROBE_ID).unwrap();
        assert_eq!(
            job.run(&agent, &alive).finish(&d).unwrap_err(),
            "Cancelled."
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    });
    let clean = probe_data(LOCAL, "exports.getStreams=()=>[]", &["movie"]);
    assert_eq!(probe(&clean).finish(&clean).unwrap().count, 0);
}
