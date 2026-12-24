//! Desktop activation without registry, shell execution, browser launch or user storage.
#![cfg(windows)]
use kinno_windows::{
    instance::{Activation, Claim, Owner, Route, route},
    integrations::{
        Outcome,
        Provider::{self, *},
        callback,
    },
    model::Profile,
    net,
    storage::Store,
};
use std::{
    env, fs,
    io::Read,
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;
use url::Url;

fn parameter(raw: &str, key: &str) -> String {
    Url::parse(raw)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .unwrap()
        .1
        .into_owned()
}
fn callback(raw: &str) -> callback::Return {
    match route(raw).unwrap() {
        Route::Callback(r) => r,
        _ => panic!("not a callback"),
    }
}
fn approval(p: &mut Profile, provider: Provider) -> String {
    callback::begin(p, provider, "812345", "local-review-secret").unwrap()
}
fn accepted(state: &str) -> String {
    format!(
        "nuviofork://auth/anilist#access_token=fictional&expires_in=3600&token_type=Bearer&state={state}"
    )
}

#[test]
fn route_contracts_and_non_automatic_offers() {
    for (link, expected, id) in [
        ("nuvio://meta?id=tt1234&mediaType=movies", "movie", "tt1234"),
        ("nuvio://meta?tmdb_id=415&type=tv", "series", "tmdb:415"),
        ("nuvio://detail/series/tt555", "series", "tt555"),
        ("nuvio://open/show/imdb%3Att555", "series", "tt555"),
        ("nuvio://watch/tvshows/tt0001", "series", "tt0001"),
        ("nuvio://movies/tt111", "movie", "tt111"),
        ("nuvio://imdb/tt234?media_type=series", "series", "tt234"),
        ("nuvio://tmdb/films/456", "movie", "tmdb:456"),
        ("nuvio://series/ქართული", "series", "ქართული"),
    ] {
        assert!(matches!(route(link),Ok(Route::Meta{kind,id:target}) if kind==expected&&target==id))
    }
    for link in ["nuvio://party/abc-def", "nuvio://party?code=ABC%20DEF"] {
        assert!(matches!(route(link),Ok(Route::Party(code)) if code=="ABCDEF"))
    }
    assert!(matches!(route("nuvio://downloads"), Ok(Route::Downloads)));
    for link in [
        "stremio://fixture.invalid/a/manifest.json",
        "nuvio://fixture.invalid/a/manifest.json",
    ] {
        assert!(
            matches!(route(link),Ok(Route::Addon(a)) if a=="https://fixture.invalid/a/manifest.json")
        )
    }
    for bad in [
        "nuvio://downloads/other",
        "nuvio://auth.evil/?code=redacted",
        "nuvio://detail/movie/%2E%2E",
        "nuvio://meta?type=tv&id=a&id=b",
        "nuvio://show/%2Foutside",
        "nuvio://meta?type=x&id=x",
        "nuvio://movie/%00",
        "nuvio://party/ABCDE0",
        "stremio://auth/anilist",
        "nuvio://downloads\n",
        "file:///C:/video.mp4",
        "https://nuvio.tv/party/ABCDEF",
        "nuvio://user@example.invalid",
    ] {
        assert!(route(bad).is_err())
    }
}

#[test]
fn strict_callback_shape_does_not_echo_input() {
    let state = "a".repeat(43);
    let suffix = format!("state={state}&access_token=redacted");
    for bad in [
        format!("nuviofork://auth/anilist/../anilist#{suffix}"),
        format!("nuviofork://auth:90/anilist#{suffix}"),
        format!("nuviofork://auth/anilist#{suffix}&state={state}"),
        format!("nuviofork://auth/anilist#{suffix}&st%61te={state}"),
        format!("nuviofork://auth/anilist#{suffix}&code=redacted"),
        format!("nuviofork://auth/anilist#{suffix}&error=access_denied"),
        format!("nuviofork://auth/anilist#{suffix}&token_type=MAC"),
        format!("nuviofork://auth/anilist#{suffix}&expires_in=0"),
        format!("nuviofork://auth/anilist#{suffix}&expires_in=999999999999999999999"),
        format!("nuviofork://auth/anilist#{suffix}%00"),
        format!("nuviofork://auth/anilist#{suffix}%FF"),
        format!("nuviofork://auth/anilist?state={state}#access_token=redacted"),
        format!("nuvio://auth/trakt#{suffix}"),
        format!("nuvio://auth/simkl?{suffix}"),
        format!("nuvio://auth/trakt?state={state}&code=redacted&code=x"),
        "nuviofork://auth/anilist#access_token=redacted".into(),
        "nuvio://auth/simkl?code=redacted".into(),
    ] {
        let Err(error) = route(&bad) else {
            panic!("malformed callback accepted")
        };
        assert!(!error.contains("redacted") && !error.contains(&state));
    }
    let redacted = format!("{:?}", Activation::Links(vec![accepted(&state)]));
    assert!(!redacted.contains("fictional") && !redacted.contains(&state));
}

#[test]
fn exact_approval_origins_and_provider_specific_material() {
    let mut p = Profile::default();
    for (provider, origin, redirect, mode) in [
        (
            AniList,
            "https://anilist.co/api/v2/oauth/authorize",
            "nuviofork://auth/anilist",
            "token",
        ),
        (
            Trakt,
            "https://auth.trakt.tv/oauth/authorize",
            "nuvio://auth/trakt",
            "code",
        ),
        (
            Simkl,
            "https://simkl.com/oauth/authorize",
            "nuvio://auth/simkl",
            "code",
        ),
    ] {
        let raw = approval(&mut p, provider);
        assert!(raw.split('?').next() == Some(origin));
        assert!(
            parameter(&raw, "redirect_uri") == redirect && parameter(&raw, "response_type") == mode
        );
        assert!(!raw.contains("secret") && !raw.contains("code_verifier"));
        assert_eq!(
            raw.contains("code_challenge_method=S256"),
            provider == Simkl
        );
        assert!(callback::pending(&p, provider));
    }
    assert!(callback::begin(&mut p, Trakt, "id", "").is_err());
    assert!(callback::begin(&mut p, AniList, "?bad#", "").is_err());
    assert!(callback::begin(&mut p, MdbList, "id", "").is_err());
    assert!(
        callback::pending(&p, AniList)
            && callback::pending(&p, Trakt)
            && callback::pending(&p, Simkl)
    );
}

#[test]
fn wrong_slot_restart_replacement_revocation_and_denial() {
    let mut p = Profile::default();
    let state = parameter(&approval(&mut p, AniList), "state");
    let original = accepted(&state);
    let mut other = p.clone();
    other.slot += 1;
    assert!(callback::take(&mut other, callback(&original)).is_err());
    other = p.clone();
    other.identity.owner = "changed".into();
    assert!(callback::take(&mut other, callback(&original)).is_err());
    p.locked = true;
    assert!(callback::take(&mut p, callback(&original)).is_err());
    p.locked = false;
    assert!(
        callback::take(
            &mut p,
            callback(&format!("nuvio://auth/trakt?code=x&state={state}"))
        )
        .is_err()
    );
    assert!(callback::pending(&p, AniList));
    let mut state = parameter(&approval(&mut p, AniList), "state");
    assert!(callback::take(&mut p, callback(&original)).is_err());
    let denied = format!("nuviofork://auth/anilist?error=access_denied&state={state}");
    assert!(callback::take(&mut p, callback(&denied)).unwrap().is_none());
    assert!(callback::take(&mut p, callback(&accepted(&state))).is_err());
    state = parameter(&approval(&mut p, AniList), "state");
    callback::cancel(&mut p, AniList).unwrap();
    assert!(callback::take(&mut p, callback(&accepted(&state))).is_err());
    state = parameter(&approval(&mut p, AniList), "state");
    p.tracking.disconnect(AniList).unwrap();
    assert!(callback::take(&mut p, callback(&accepted(&state))).is_err());
}

#[test]
fn dpapi_cold_pending_locked_consume_retries_without_replay() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("review-data");
    let mut store = Store::open(&root).unwrap();
    let address = store
        .edit(|d| callback::begin(d.active_mut(), AniList, "812345", ""))
        .unwrap();
    let state = parameter(&address, "state");
    assert!(
        !serde_json::to_string(&store.data().active().tracking)
            .unwrap()
            .contains(&state)
    );
    drop(store);
    let file = root.join("kinno.state");
    let bytes = fs::read(&file).unwrap();
    assert!(bytes.starts_with(b"dpapi:v1:"));
    assert!(!bytes.windows(state.len()).any(|w| w == state.as_bytes()));
    let mut store = Store::open(&root).unwrap();
    let grant = accepted(&state);
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    assert!(
        store
            .edit(|d| callback::take(d.active_mut(), callback(&grant)))
            .is_err()
    );
    assert!(callback::pending(store.data().active(), AniList));
    assert!(fs::read(&file).unwrap() == bytes);
    drop(lock);
    let request = store
        .edit(|d| callback::take(d.active_mut(), callback(&grant)))
        .unwrap()
        .unwrap();
    assert_eq!(request.provider(), AniList);
    drop(request);
    drop(store);
    let mut store = Store::open(&root).unwrap();
    assert!(
        store
            .edit(|d| callback::take(d.active_mut(), callback(&grant)))
            .is_err()
    );
    assert!(!store.data().active().tracking.connected(AniList));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}
/// This test is invoked explicitly by tools/release/callback_driver.py. The parent
/// owns both loopback servers, the approval URL and the temporary data path.
/// No callback value is ever placed on the process command line.
#[test]
#[ignore = "Run with the private loopback service and anonymous pipe from callback_driver.py"]
fn loopback_child() {
    net::isolate();
    let root = PathBuf::from(env::var_os("KINNO_CALLBACK_CASE").unwrap());
    assert!(root.is_absolute() && root.file_name().is_some_and(|v| v == "review-data"));
    let dir = root.parent().unwrap();
    let run = dir.parent().unwrap();
    assert!(
        run.parent().unwrap().file_name().unwrap() == "runs"
            && run
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("release-callback-")
    );
    assert!(dir.join("tracker.port").is_file());
    let port = env::var("KINNO_TRACKER_FIXTURE")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    assert!(port >= 1024);
    let mode = env::var("KINNO_CALLBACK_MODE").unwrap();
    let provider = match env::var("KINNO_CALLBACK_PROVIDER").unwrap().as_str() {
        "anilist" => AniList,
        "trakt" => Trakt,
        "simkl" => Simkl,
        _ => panic!("unknown test provider"),
    };
    let mut links = vec![];
    if !matches!(mode.as_str(), "begin" | "warm") {
        let mut raw = String::new();
        std::io::stdin()
            .take(8193)
            .read_to_string(&mut raw)
            .unwrap();
        assert!(!raw.is_empty() && raw.len() <= 8192);
        links.push(raw);
    }
    let Claim::Primary(owner) = Owner::acquire(&root, links).unwrap() else {
        panic!("unexpected forwarding")
    };
    let mut store = Store::open(&root).unwrap();
    let agent = net::client(4);
    let alive = AtomicBool::new(true);
    if matches!(mode.as_str(), "begin" | "warm") {
        let address = store
            .edit(|d| callback::begin(d.active_mut(), provider, "812345", "local-review-secret"))
            .unwrap();
        assert!(address.starts_with(&format!("http://127.0.0.1:{port}/authorize/")));
        let status = agent.get(&address).call().map(|r| r.status().as_u16()).ok();
        assert!(status == Some(200));
        if mode == "begin" {
            return;
        }
    }
    let start = Instant::now();
    let event = loop {
        if let Some(item) = owner.messages().next() {
            break item;
        }
        assert!(start.elapsed() < Duration::from_secs(9));
        thread::sleep(Duration::from_millis(10))
    };
    let Activation::Links(batch) = event else {
        panic!("unexpected activation")
    };
    assert_eq!(batch.len(), 1);
    if mode == "malformed" {
        assert!(route(&batch[0]).is_err());
        assert!(callback::pending(store.data().active(), provider));
        return;
    }
    let grant = callback(&batch[0]);
    assert_eq!(grant.provider(), provider);
    let request = store.edit(|d| callback::take(d.active_mut(), grant));
    if matches!(mode.as_str(), "replay" | "wrong" | "origin") {
        assert!(request.is_err());
        assert_eq!(
            callback::pending(store.data().active(), provider),
            mode == "wrong"
        );
        return;
    }
    let job = request.unwrap();
    assert!(!callback::pending(store.data().active(), provider));
    if mode == "deny" {
        assert!(job.is_none());
        return;
    }
    let outcome = job.unwrap().run(&agent, &alive);
    if mode == "network" {
        assert!(outcome.is_err() && !store.data().active().tracking.connected(provider));
        assert_eq!(
            outcome.err().unwrap(),
            "The tracker could not confirm sign-in. Start again."
        );
        return;
    }
    let reply = outcome.unwrap();
    if mode == "cancel" {
        store
            .edit(|d| callback::cancel(d.active_mut(), provider))
            .unwrap();
        assert!(store.edit(|d| reply.apply(d.active_mut())).is_err());
        assert!(!store.data().active().tracking.connected(provider));
        return;
    }
    assert!(matches!(
        store.edit(|d| reply.apply(d.active_mut())).unwrap(),
        Outcome::Connected
    ));
    drop(store);
    let mut store = Store::open(&root).unwrap();
    assert!(store.data().active().tracking.connected(provider));
    assert!(
        store
            .edit(|d| callback::take(d.active_mut(), callback(&batch[0])))
            .is_err()
    );
    assert!(store.data().active().tracking.connected(provider));
    assert_eq!(
        store.data().active().tracking.name(provider),
        Some(if provider == AniList {
            "Review viewer"
        } else {
            "Review member"
        })
    );
}
