use kinno_windows::{
    home_preferences::{self as home, Artwork},
    model::{Addon, Data, Profile, Title},
    prefs::Key,
    providers::{self, Catalog},
    sets,
    storage::{Legacy, Store},
    tmdb::Row,
};
use serde_json::{Value as V, json};
use std::{fs, os::windows::fs::OpenOptionsExt};

fn provider() -> Addon {
    Addon {
        manifest: "http://127.0.0.1:1/fake/manifest.json".into(),
        id: "study:alpha".into(),
        enabled: true,
        catalogs: [
            ("1", "Trending Movies"),
            ("2", "Trending (Movies)"),
            ("3", "Night films"),
        ]
        .into_iter()
        .map(|(id, name)| Catalog {
            kind: "movie".into(),
            id: id.into(),
            name: name.into(),
            home: true,
            ..Default::default()
        })
        .collect(),
        ..Default::default()
    }
}

fn setup() -> Data {
    let mut d = Data::default();
    d.add("Second").unwrap();
    d.profiles[1].inherited_addons = true;
    let p = d.active_mut();
    p.addons.push(provider());
    p.replica.collections.push(
        json!({"id":"pinned","title":"Field","pinToTop":true,"future":true,
        "folders":[{"id":"coast","title":"Coast","sources":[
            {"addonId":"study:alpha","type":"movie","catalogId":"3","genre":"Drama"},
            {"addonId":"study:alpha","type":"movie","catalogId":"1"}]}]}),
    );
    p.servers.push(serde_json::from_value(json!({
        "id":"nearby","providerId":"jellyfin","name":"Source","address":"http://127.0.0.1:1",
        "remoteServerId":"service","remoteUserId":"viewer","userName":"viewer","credentialRef":"mock",
        "device":"mock","token":"synthetic","libraries":[{"id":"l","name":"Shows","kind":"series","selected":true}]
    })).unwrap());
    p.settings.insert("unrelated".into(), "unchanged".into());
    home::migrate(p,&json!({"heroEnabled":false,"showCatalogType":false,"hideUnreleasedContent":true,
        "items":[
            {"key":"study:alpha:movie:3","order":0,"customTitle":"Dusk","heroSourceEnabled":false},
            {"key":"study:alpha:movie:1","order":2,"customTitle":"Earlier","future":{"color":"green"}},
            {"key":"study:alpha:movie:2","order":1,"enabled":false,"heroSourceEnabled":true},
            {"key":"collection_pinned","order":3,"enabled":false,"customTitle":"Another"},
            {"key":"server:nearby:l","order":4,"enabled":false,"customTitle":"Other"},
            {"key":"stale:movie:old","order":7,"customTitle":"Remove","enabled":false},
            {"key":"dormant:movie:item","order":9,"enabled":false,"future":[2]},
            {"key":"unknown","future":{"a":"value"}}
        ]})).unwrap();
    providers::order(&mut d);
    let p = d.active_mut();
    let first = p.shelves.iter_mut().find(|s| s.catalog == "1").unwrap();
    first.titles = vec!["movie:one".into(), "movie:two".into()];
    first.more = true;
    first.skip = 8;
    p.discovery.rows.insert(
        "shelf-0".into(),
        Row {
            keys: vec!["movie:one".into()],
            next: Some(2),
            ..Default::default()
        },
    );
    let a = &p.addons[0];
    let key = sets::query_id(a, &a.catalogs[2], Some("Drama"));
    p.set_pages.insert(
        key,
        sets::Page {
            keys: vec![
                "movie:three".into(),
                "movie:one".into(),
                "movie:four".into(),
            ],
            next: 5,
            more: true,
            updated: 21,
        },
    );
    p.set_pages.insert(
        "future-page".into(),
        sets::Page {
            keys: vec!["movie:six".into()],
            ..Default::default()
        },
    );
    p.hits.push(Title {
        id: "one".into(),
        ..Default::default()
    });
    d
}

#[test]
fn reset_reprojects_catalogs_preserving_pin_subscriptions_pages_and_discovery() {
    let mut d = setup();
    let before = d.clone();
    assert_eq!(d.active().shelves[1].title, "Dusk");
    home::reset(&mut d).unwrap();
    assert!(Key::Hero.on(&d) && Key::CatalogType.on(&d) && !Key::Upcoming.on(&d));
    assert!(d.profiles[1] == before.profiles[1]);
    let p = d.active();
    let prior = before.active();
    assert!(p.addons == prior.addons && p.servers == prior.servers && p.replica == prior.replica);
    assert!(
        p.set_pages == prior.set_pages && p.discovery == prior.discovery && p.hits == prior.hits
    );
    assert_eq!(p.settings["unrelated"], "unchanged");
    assert_eq!(
        p.shelves
            .iter()
            .map(|s| s.catalog.as_str())
            .collect::<Vec<_>>(),
        ["pinned", "1", "2", "3", "resume", "l"]
    );
    assert!(
        p.shelves
            .iter()
            .all(|s| !s.hidden && s.title == s.default_title)
    );
    assert_eq!(
        p.shelves
            .iter()
            .filter(|s| !s.exclude_hero)
            .map(|s| s.catalog.as_str())
            .collect::<Vec<_>>(),
        ["1", "2"]
    );
    let first = &p.shelves[1];
    assert!(first.skip == 8 && first.more && first.titles.len() == 2);
    assert_eq!(first.discovery, Some(0));
    assert!(!first.duplicate && p.shelves[2].duplicate);
    let rows: Vec<V> = serde_json::from_str(&p.settings["items"]).unwrap();
    assert_eq!(rows[1]["future"]["color"], "green");
    assert!(
        rows.iter()
            .any(|r| r["key"] == "unknown" && r["future"]["a"] == "value")
    );
    assert!(rows.iter().all(|r| r["key"] != "stale:movie:old"));
    let dormant = rows
        .iter()
        .find(|r| r["key"] == "dormant:movie:item")
        .unwrap();
    assert_eq!(dormant["future"], json!([2]));
    assert!(dormant.get("enabled").is_none());
    let once = d.clone();
    home::reset(&mut d).unwrap();
    assert!(d == once)
}

#[test]
fn shared_candidate_has_exact_canonical_ids_and_no_server_or_local_media() {
    let mut d = setup();
    home::reset(&mut d).unwrap();
    let shared = home::sync_payload(&d).unwrap();
    assert_eq!(shared["items"].as_array().unwrap().len(), 4);
    assert_eq!(shared["show_catalog_type"], true);
    assert_eq!(shared["hide_unreleased_content"], false);
    assert_eq!(
        shared["items"][0],
        json!({"addon_id":"","type":"","catalog_id":"","enabled":true,
        "order":0,"custom_title":"","is_collection":true,"collection_id":"pinned","key":"collection_pinned"})
    );
    let item = &shared["items"][1];
    assert_eq!(item["addon_id"], "study:alpha");
    assert_eq!(item["catalog_id"], "1");
    for private in [
        "server:",
        "nearby",
        "127.0.0.1",
        "hero",
        "future",
        "synthetic",
    ] {
        assert!(!shared.to_string().contains(private))
    }
    d.active_mut().settings.insert(
        "items".into(),
        json!([{"key":"https://example.invalid/:movie:one"}]).to_string(),
    );
    assert!(home::sync_payload(&d).is_err());
}

#[test]
fn visible_collections_use_current_page_genre_and_order_without_network() {
    let mut d = setup();
    assert!(home::collection_keys(&d).is_empty());
    home::reset(&mut d).unwrap();
    let first = home::collection_keys(&d);
    assert_eq!(
        first,
        ["movie:three", "movie:one", "movie:two", "movie:four"]
    );
    assert_eq!(home::collection_keys(&d), first);
    d.active_mut().shelves[0].hidden = true;
    assert!(home::collection_keys(&d).is_empty());
    d.active_mut().shelves[0].hidden = false;
    d.active_mut().addons[0].enabled = false;
    assert!(home::collection_keys(&d).is_empty())
}

#[test]
fn failed_replace_leaves_memory_and_bytes_then_retry_and_reopen_are_stable() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(tmp.path()).unwrap();
    store
        .edit(|d| {
            *d = setup();
            Ok(())
        })
        .unwrap();
    let state = tmp.path().join("kinno.state");
    let initial = store.data().clone();
    let bytes = fs::read(&state).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&state)
        .unwrap();
    assert!(store.edit(home::reset).is_err());
    assert!(store.data() == &initial);
    assert_eq!(fs::read(&state).unwrap(), bytes);
    drop(lock);
    store.edit(home::reset).unwrap();
    let written = fs::read(&state).unwrap();
    let prefs = store.data().active().settings.clone();
    drop(store);
    let mut reopened = Store::open(tmp.path()).unwrap();
    assert!(reopened.data().active().settings == prefs);
    assert!(reopened.data().active().set_pages == initial.active().set_pages);
    let _hold = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&state)
        .unwrap();
    reopened.edit(home::reset).unwrap();
    assert_eq!(fs::read(&state).unwrap(), written);
}

#[test]
fn imported_object_and_legacy_array_are_scoped_and_opaque_fields_stay_in_backup() {
    let mut legacy = Legacy::new();
    legacy.entry("nuvio_profiles".into()).or_default().insert("profiles".into(),json!({
        "activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"Amber"},{"profile_index":2,"name":"Blue","uses_primary_addons":true}]
    }).to_string());
    let rows = legacy
        .entry("nuvio_home_catalog_settings".into())
        .or_default();
    rows.insert("home_catalog_settings_1".into(),json!({"heroEnabled":false,"showCatalogType":false,
        "hideUnreleasedContent":true,"tmdb_api_key":"blocked","items":[
         {"key":"study:alpha:movie:1","order":0,"enabled":false,"heroSourceEnabled":true,"nextVersion":[1,2]},
         {"key":"study:alpha:movie:2","order":2,"heroSourceEnabled":false},
         {"key":"study:alpha:movie:3","order":1,"customTitle":"My choices","heroSourceEnabled":true}
    ]}).to_string());
    rows.insert(
        "home_catalog_settings_2".into(),
        json!([
            {"key":"study:alpha:movie:1","order":0,"customTitle":"Before"},
            {"key":"study:alpha:movie:1","order":0,"customTitle":"Blue hour"}
        ])
        .to_string(),
    );
    legacy.entry("nuvio_collection_mobile_settings".into()).or_default().insert("collection_mobile_settings_1".into(),
        json!({"folder_gif_overrides":[{"collection_id":"field","folder_id":"coast","enabled":false}],"future":3}).to_string());
    legacy.entry("nuvio_library".into()).or_default().insert("library_1".into(),json!({"items":[
        {"id":"tt1","type":"movie","name":"Film","logo":"https://example.invalid/logo","poster":"file:///do-not-open.jpg",
            "banner":"https://example.invalid/banner","landscapePoster":"https://example.invalid/landscape"}
    ]}).to_string());
    let mut d = Data::from_legacy(legacy.clone()).unwrap();
    d.active_mut().addons.push(provider());
    providers::order(&mut d);
    assert_eq!(d.legacy, legacy);
    assert!(!Key::Hero.on(&d) && Key::Upcoming.on(&d));
    let one = d.active();
    assert!(!one.settings.contains_key("tmdb_api_key"));
    assert!(one.shelves[0].hidden && one.shelves[0].exclude_hero);
    assert!(one.shelves[2].exclude_hero && !one.shelves[1].exclude_hero);
    assert!(!home::focus_enabled(one, "field", "coast"));
    assert!(home::focus_enabled(one, "other", "coast"));
    assert_eq!(one.titles[0].home_art.logo, "https://example.invalid/logo");
    assert!(one.titles[0].poster.is_empty());
    assert_eq!(
        home::hero_images(&one.titles[0]),
        [
            "https://example.invalid/banner",
            "https://example.invalid/landscape"
        ]
    );
    providers::save_shelves(d.active_mut()).unwrap();
    let saved: Vec<V> = serde_json::from_str(&d.active().settings["items"]).unwrap();
    assert_eq!(saved[0]["nextVersion"], json!([1, 2]));
    assert_eq!(saved[0]["heroSourceEnabled"], true);
    let original = d.active().clone();
    d.switch(2).unwrap();
    providers::order(&mut d);
    assert_eq!(d.active().shelves[0].title, "Blue hour");
    assert!(Key::Hero.on(&d) && !Key::Upcoming.on(&d));
    assert!(home::focus_enabled(d.active(), "field", "coast"));
    home::reset(&mut d).unwrap();
    assert_eq!(d.active().shelves[0].title, "Trending Movies");
    d.switch(1).unwrap();
    assert!(d.active() == &original);
    assert!(d.legacy == legacy)
}

#[test]
fn malformed_and_locked_payloads_are_rejected_before_mutation() {
    let mut d = setup();
    for bad in [
        json!(false),
        json!({"heroEnabled":"false"}),
        json!({"items":[{"key":""}]}),
        json!({"items":[{"key":"value","order":2147483648_i64}]}),
        json!([{"key":"study:movie:1","enabled":false},{"key":"x","heroSourceEnabled":1}]),
    ] {
        let before = d.active().settings.clone();
        assert!(home::migrate(d.active_mut(), &bad).is_err());
        assert_eq!(d.active().settings, before);
    }
    d.active_mut().locked = true;
    let locked = d.clone();
    assert!(home::reset(&mut d).is_err());
    assert!(home::sync_payload(&d).is_err());
    assert!(!home::focus_enabled(d.active(), "field", "coast"));
    assert!(d == locked);
    d.active_mut().locked = false;
    d.active_mut().settings.insert("items".into(), "[{".into());
    let broken = d.clone();
    assert!(home::reset(&mut d).is_err());
    assert!(d == broken);
}

#[test]
fn separate_motion_settings_honor_per_folder_override_and_platform_reduction() {
    let mut d = Data::default();
    let mut legacy = Legacy::new();
    let value = json!({"folder_gif_overrides":[
        {"collection_id":"set","folder_id":"a","enabled":true},
        {"collection_id":"set","folder_id":"a","enabled":false},
        {"collection_id":"next","folder_id":"b"}
    ],"future":2});
    legacy
        .entry("nuvio_collection_mobile_settings".into())
        .or_default()
        .insert("collection_mobile_settings_1".into(), value.to_string());
    home::migrate_motion(d.active_mut(), &legacy).unwrap();
    assert!(home::focus_enabled(d.active(), "set", "b"));
    assert!(!home::focus_enabled(d.active(), " set ", "a"));
    assert!(home::focus_enabled(d.active(), "next", "a"));
    assert_eq!(home::motion_ms(&d, false), 200);
    assert_eq!(home::motion_ms(&d, true), 0);
    Key::Motion.set(&mut d, Some("true")).unwrap();
    assert_eq!(home::motion_ms(&d, false), 0);
    home::reset(&mut d).unwrap();
    assert_eq!(home::motion_ms(&d, false), 0);
    assert_eq!(
        d.active().settings["collection_mobile_settings"],
        value.to_string()
    );
    legacy
        .get_mut("nuvio_collection_mobile_settings")
        .unwrap()
        .insert("collection_mobile_settings_1".into(), "{".into());
    assert!(home::migrate_motion(d.active_mut(), &legacy).is_err());
    assert!(!home::focus_enabled(d.active(), "set", "a"));
}

#[test]
fn landscape_and_hero_have_independent_fallback_and_logo_precedence() {
    let image = |s: &str| format!("https://example.invalid/{s}");
    let mut title = Title {
        art: image("backdrop"),
        poster: image("poster"),
        home_art: Artwork::import(&json!({
            "logo":image("logo"),"landscapePoster":image("wide"),"rawLandscapePosterUrl":image("raw-wide"),"rawPosterUrl":image("original"),
            "heroVideoUrl":image("video")
        })),
        ..Default::default()
    };
    assert_eq!(
        home::hero_images(&title),
        [
            "https://example.invalid/backdrop",
            "https://example.invalid/wide",
            "https://example.invalid/poster",
            "https://example.invalid/original"
        ]
    );
    let regular = home::card(&title, true, false);
    assert!(regular.titled && regular.logo.is_none());
    assert_eq!(regular.image, Some(title.home_art.landscape.as_str()));
    assert_eq!(regular.fallback, Some(title.art.as_str()));
    assert_eq!(regular.fallback_logo, Some(title.home_art.logo.as_str()));
    let forced = home::card(&title, true, true);
    assert_eq!(forced.image, Some(title.art.as_str()));
    assert_eq!(forced.logo, Some(title.home_art.logo.as_str()));
    assert_eq!(forced.fallback, Some(title.home_art.raw_poster.as_str()));
    assert!(home::card(&title, false, true).logo.is_none());
    title.art = image("raw-wide");
    assert!(home::card(&title, true, false).fallback_titled);
    assert!(home::card(&title, true, true).logo.is_none());
    title.art = image("wide");
    assert_eq!(home::hero_images(&title).len(), 3);
    assert_eq!(
        home::card(&title, true, false).fallback,
        Some(title.home_art.raw_poster.as_str())
    );
    title.poster.clear();
    title.art.clear();
    assert_eq!(
        home::card(&title, false, false).image,
        Some(title.home_art.raw_poster.as_str())
    );
    assert!(home::card(&title, false, false).fallback.is_none());
}

#[test]
fn folder_media_is_passive_and_rejects_untrusted_file_or_private_authorities() {
    let folder = json!({"coverImageUrl":" https://example.invalid/cover ","focusGifUrl":"https://example.invalid/focus",
        "heroBackdropUrl":"https://example.invalid/backdrop","titleLogoUrl":"https://example.invalid/logo",
        "heroVideoUrl":"https://example.invalid/movie","hideTitle":true});
    let media = home::folder_media(&folder);
    assert_eq!(media.cover, Some("https://example.invalid/cover"));
    assert_eq!(media.focus, Some("https://example.invalid/focus"));
    assert_eq!(media.backdrop, Some("https://example.invalid/backdrop"));
    assert_eq!(media.logo, Some("https://example.invalid/logo"));
    assert_eq!(media.video, Some("https://example.invalid/movie"));
    assert!(media.hide_title);
    for invalid in [
        "file:///test.jpg",
        "http://127.0.0.1/test.png",
        "https://10.2.3.4/image",
        "https://user@example.invalid/path",
        "https://example.invalid/path#fragment",
        "https://test.local/private",
        "https://private.local./test",
        "https://[fe80::1]/x",
        "https://169.254.12.1/track",
        "https://0.0.0.0/private",
        "https://site.localhost/remote",
        "data:image/png;test",
        "http://example.invalid/x",
        "bad",
    ] {
        let f = json!({"titleLogoUrl":invalid,"heroVideoUrl":invalid,"logo":invalid,"landscapePoster":invalid});
        assert!(home::folder_media(&f) == home::FolderMedia::default());
        assert!(Artwork::import(&f).is_empty())
    }
}

#[test]
fn addon_art_survives_details_with_partial_assets() {
    let mut p = Profile::new(1, "Test");
    let title = Title {
        kind: "movie".into(),
        id: "tt1".into(),
        poster: "https://example.invalid/p".into(),
        home_art: Artwork::from_json(&json!({"logo":"logo","landscapePoster":"wide"}), |s| {
            format!("https://example.invalid/{s}")
        }),
        ..Default::default()
    };
    providers::update_title(&mut p, title);
    providers::update_title(
        &mut p,
        Title {
            kind: "movie".into(),
            id: "tt1".into(),
            metadata: true,
            home_art: Artwork {
                logo: "https://example.invalid/new".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert_eq!(p.titles.len(), 1);
    let t = &p.titles[0];
    assert_eq!(t.home_art.landscape, "https://example.invalid/wide");
    assert_eq!(t.home_art.logo, "https://example.invalid/new");
    assert_eq!(t.poster, "https://example.invalid/p");
    let reopened: Title = serde_json::from_value(serde_json::to_value(t).unwrap()).unwrap();
    assert!(reopened.home_art == t.home_art);
    assert!(
        serde_json::to_value(Title::default())
            .unwrap()
            .get("home_art")
            .is_none()
    );
}
