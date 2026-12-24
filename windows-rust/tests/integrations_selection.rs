//! Synthetic provider records and local stores only. No plugin or media
//! requests, script execution, user files or system clock changes.
use kinno_windows::{
    integrations::plugins,
    model::{Addon, Data, Episode, Profile, Progress, Source, Title, now},
    prefs::Key::*,
    selection::{self, REUSE_GROUP, SELECTED_PLUGINS},
    storage::{Legacy, Store},
};
use serde_json::json;
use sha2::{Digest, Sha256};

const REPO: &str = "plugin-repo-test";
const A: &str = "plugin-a";
const B: &str = "plugin-b";
fn episode() -> Episode {
    Episode {
        id: "tt101:2:3".into(),
        season: 2,
        number: 3,
        ..Default::default()
    }
}
fn title() -> Title {
    Title {
        id: "tt101".into(),
        kind: "series".into(),
        episodes: vec![episode()],
        ..Default::default()
    }
}
fn addon() -> Addon {
    Addon {
        name: "Add-on".into(),
        manifest: "https://example.invalid/manifest.json".into(),
        enabled: true,
        ..Default::default()
    }
}
fn source(id: &str, file: &str, group: &str) -> Source {
    Source {
        provider: id.into(),
        name: file.into(),
        filename: file.into(),
        group: group.into(),
        uri: format!("https://example.invalid/{file}"),
        ..Default::default()
    }
}
fn set(d: &mut Data, key: &str, value: &str) {
    d.active_mut().settings.insert(key.into(), value.into());
}
fn sample() -> Data {
    let mut d = Data::default();
    let script = "// Synthetic local fixture";
    let scraper = |id: &str, name: &str| {
        json!({"id":id,"name":name,"enabled":true,"network":true,"compatible":true,
        "manifest_enabled":true,"types":["tv","movie"],"code":script,"digest":format!("{:x}",Sha256::digest(script.as_bytes())),
        "origin":"http://127.0.0.1:8814","settings":{}})
    };
    d.active_mut().plugins = serde_json::from_value(json!({"enabled":true,
        "repositories":[{"id":REPO,"name":"Library","enabled":true,"network":true,
        "scrapers":[scraper(A,"Camera one"),scraper(B,"Camera two")]}]}))
    .unwrap();
    d.active_mut().addons.push(addon());
    d
}
fn order(d: &Data, rows: &[Source], next: Option<&str>) -> Vec<usize> {
    selection::automatic_for(d, &title(), &episode(), rows, next)
}

#[test]
fn enabled_plugins_are_filtered_independently_of_addons_scope_and_manual_choices() {
    let mut d = sample();
    let rows = vec![
        source(A, "A", "g"),
        source(B, "B", "g"),
        source(&addon().identity(), "C", "g"),
        source("plugin-unknown", "D", "g"),
    ];
    assert_eq!(
        selection::options(&d),
        [
            (A.to_string(), "Camera one".into()),
            (B.to_string(), "Camera two".into())
        ]
    );
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    Fallback.set(&mut d, Some("true")).unwrap();
    set(&mut d, SELECTED_PLUGINS, r#"["plugin-b"]"#);
    assert_eq!(order(&d, &rows, None), [1, 2]);
    assert_eq!(order(&d, &rows, Some("g")), [1, 2]);
    Scope.set(&mut d, Some("ENABLED_PLUGINS_ONLY")).unwrap();
    assert_eq!(order(&d, &rows, None), [1]);
    Scope.set(&mut d, Some("INSTALLED_ADDONS_ONLY")).unwrap();
    assert_eq!(order(&d, &rows, None), [2]);
    Scope.set(&mut d, Some("ALL_SOURCES")).unwrap();
    for raw in ["broken", r#"["missing"]"#, r#"["plugin-missing"]"#] {
        set(&mut d, SELECTED_PLUGINS, raw);
        assert_eq!(order(&d, &rows, None), [2]);
    }
    set(&mut d, SELECTED_PLUGINS, "[]");
    assert_eq!(order(&d, &rows, None), [0, 1, 2]);
    set(&mut d, SELECTED_PLUGINS, r#"["plugin-b"]"#);
    d.active_mut()
        .fetched
        .insert(title().episode_key(&episode()), rows[..3].to_vec());
    let available = selection::choices(&d, &title(), 0);
    assert_eq!(available.len(), 3);
    assert_eq!(available[0].provider, A);
    assert_eq!(order(&d, &available, None), [1, 2]);
    plugins::configure(d.active_mut(), REPO, Some(B), true, false).unwrap();
    assert_eq!(order(&d, &rows, None), [2]);
    assert_eq!(selection::options(&d).len(), 1);
    plugins::configure(d.active_mut(), REPO, Some(A), false, false).unwrap();
    assert!(selection::options(&d).is_empty());
    assert_eq!(order(&d, &rows, Some("g")), [2]);
    d.active_mut().addons[0].enabled = false;
    assert!(order(&d, &rows, None).is_empty());
}

#[test]
fn grouped_result_preserves_exact_scraper_identity_without_broadening() {
    // This dedicated test binary performs no network I/O. Only a literal
    // loopback URL is accepted by the isolated plugin result parser.
    kinno_windows::net::isolate();
    let mut d = sample();
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    set(&mut d, SELECTED_PLUGINS, r#"["plugin-b"]"#);
    let output = |d: &Data, id: &str| {
        plugins::prepare_data(d, id, &title(), &episode(), "en")
            .unwrap()
            .sources_data(
                d,
                &json!([{"name":"Main","url":"http://127.0.0.1:8814/clip.mp4",
            "infoHash":"AB".repeat(20),"behaviorHints":{"bingeGroup":"camera"}}])
                .to_string(),
            )
            .unwrap()
            .remove(0)
    };
    let plain = output(&d, B);
    plugins::set_grouped(d.active_mut(), true).unwrap();
    let first = output(&d, A);
    let second = output(&d, B);
    assert_eq!(second.plugin_id, B);
    assert_eq!(second.provider, REPO);
    assert_eq!(second.group, "camera");
    assert_eq!(second.info_hash, "ab".repeat(20));
    assert_eq!(selection::identity(&plain), selection::identity(&second));
    assert_ne!(selection::identity(&first), selection::identity(&second));
    assert_eq!(order(&d, &[first, second.clone()], None), [1]);
    let mut mismatch = second.clone();
    mismatch.provider = "plugin-repo-other".into();
    assert!(order(&d, &[mismatch], None).is_empty());
    let lost: Source = serde_json::from_value(serde_json::to_value(&second).unwrap()).unwrap();
    assert!(lost.plugin_id.is_empty());
    assert!(order(&d, &[lost], None).is_empty());
    plugins::set_enabled(d.active_mut(), false).unwrap();
    assert!(order(&d, &[second], Some("camera")).is_empty());
}

#[test]
fn migrated_names_are_slot_specific_and_ambiguous_or_unavailable_choices_stay_inert() {
    let mut d = sample();
    let legacy = Legacy::from([(
        "nuvio_player_settings".into(),
        [
            (
                format!("{SELECTED_PLUGINS}_1"),
                r#"["Camera two","missing"]"#.into(),
            ),
            (format!("{SELECTED_PLUGINS}_2"), r#"["Camera one"]"#.into()),
            (format!("{REUSE_GROUP}_1"), "true".into()),
        ]
        .into(),
    )]);
    let before = legacy.clone();
    selection::migrate(d.active_mut(), &legacy);
    assert_eq!(
        selection::selected_plugins(&d).unwrap(),
        [B.to_string(), "missing".into()].into()
    );
    assert_eq!(d.active().settings[REUSE_GROUP], "true");
    let mut restored: Data = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    restored.active_mut().plugins.repositories[0].scrapers[1].name = "New name".into();
    Selection.set(&mut restored, Some("FIRST_STREAM")).unwrap();
    let rows = [source(A, "A", "g"), source(B, "B", "g")];
    assert_eq!(order(&restored, &rows, None), [1]);
    restored.active_mut().plugins.repositories[0].scrapers[0].name = "New name".into();
    set(&mut restored, SELECTED_PLUGINS, r#"["New name"]"#);
    assert!(order(&restored, &rows, None).is_empty());
    assert_eq!(selection::options(&restored).len(), 2);
    assert_ne!(
        selection::options(&restored)[0].1,
        selection::options(&restored)[1].1
    );
    assert_eq!(legacy, before);
}

#[test]
fn manual_next_ignores_hidden_lists_and_limits_group_only_fallback_to_manual_mode() {
    let mut d = sample();
    let rows = [source(A, "A", "left"), source(B, "B", "right")];
    set(&mut d, SELECTED_PLUGINS, r#"["plugin-b"]"#);
    Scope.set(&mut d, Some("INSTALLED_ADDONS_ONLY")).unwrap();
    assert!(order(&d, &rows, None).is_empty());
    assert_eq!(order(&d, &rows, Some("left")), [0]); // explicit Next, current group
    assert!(order(&d, &rows, Some("other")).is_empty());
    Next.set(&mut d, Some("true")).unwrap();
    assert_eq!(order(&d, &rows, Some("other")), [0]);
    NextFallback.set(&mut d, Some("false")).unwrap();
    assert!(order(&d, &rows, Some("other")).is_empty());
    assert!(order(&d, &rows, Some("")).is_empty());
    assert_eq!(order(&d, &rows, Some("right")), [1]);
    SameGroup.set(&mut d, Some("false")).unwrap();
    assert_eq!(order(&d, &rows, Some("other")), [0]);
    Next.set(&mut d, Some("false")).unwrap();
    assert!(order(&d, &rows, Some("right")).is_empty());
    SameGroup.set(&mut d, Some("true")).unwrap();
    plugins::configure(d.active_mut(), REPO, Some(A), false, false).unwrap();
    assert!(order(&d, &rows, Some("left")).is_empty());
    Next.set(&mut d, Some("true")).unwrap();
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    assert!(order(&d, &rows, Some("right")).is_empty()); // installed add-ons only
    Scope.set(&mut d, Some("ALL_SOURCES")).unwrap();
    assert_eq!(order(&d, &rows, Some("other")), [1]); // fallback preference is manual only
    Selection.set(&mut d, Some("REGEX_MATCH")).unwrap();
    Rule.set(&mut d, Some("B")).unwrap();
    assert_eq!(order(&d, &rows, Some("other")), [1]);
    assert!(!selection::preferred(
        &d,
        &title(),
        &episode(),
        &rows,
        Some("other")
    ));
    assert!(selection::preferred(
        &d,
        &title(),
        &episode(),
        &rows,
        Some("right")
    ));
}

#[test]
fn release_reuse_is_opt_in_at_play_time_and_survives_locked_round_trip() {
    use std::{
        fs::{self, OpenOptions},
        os::windows::fs::OpenOptionsExt,
    };
    let folder = tempfile::tempdir().unwrap();
    let mut store = Store::open(folder.path()).unwrap();
    let t = title();
    let chosen = source(A, "Feature.S01E09.1080p.mkv", "previous");
    let mut other = source(A, "Feature.S02E03.720p.mkv", "previous");
    other.info_hash = "ab".repeat(20);
    let rows = [
        source(A, "Newest.mkv", "different"),
        other,
        source(B, "Feature.S02E03.1080P.mkv", "previous"),
    ];
    store
        .edit(|d| {
            *d = sample();
            assert!(selection::remember(d.active_mut(), &t, &chosen));
            Ok(())
        })
        .unwrap();
    assert!(!selection::wants_auto(store.data(), &t));
    assert!(order(store.data(), &rows, None).is_empty());
    store
        .edit(|d| {
            set(d, REUSE_GROUP, "true");
            Ok(())
        })
        .unwrap();
    drop(store);
    let mut store = Store::open(folder.path()).unwrap();
    assert!(selection::wants_auto(store.data(), &t));
    assert_eq!(order(store.data(), &rows, None), [2]);
    assert!(selection::preferred(
        store.data(),
        &t,
        &episode(),
        &rows,
        None
    ));
    assert_eq!(order(store.data(), &rows, Some("different")), [0]);
    let state = folder.path().join("kinno.state");
    let original = fs::read(&state).unwrap();
    assert!(!String::from_utf8_lossy(&original).contains("Feature."));
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&state)
        .unwrap();
    store
        .edit(|d| {
            assert!(!selection::remember(d.active_mut(), &t, &chosen));
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .edit(|d| {
                selection::remember(d.active_mut(), &t, &rows[0]);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(order(store.data(), &rows, None), [2]);
    assert_eq!(fs::read(state).unwrap(), original);
    drop(lock);
    store
        .edit(|d| {
            SameGroup.set(d, Some("false"))?;
            Ok(())
        })
        .unwrap();
    assert!(order(store.data(), &rows, None).is_empty());
    store
        .edit(|d| {
            SameGroup.set(d, Some("true"))?;
            set(d, SELECTED_PLUGINS, r#"["plugin-a"]"#);
            Ok(())
        })
        .unwrap();
    assert_eq!(order(store.data(), &rows, None), [1]); // tighter filename is no longer permitted
    assert!(!selection::wants_auto(
        store.data(),
        &Title {
            id: "tt102".into(),
            ..title()
        }
    ));
    assert!(order(store.data(), &rows[0..1], None).is_empty());
}

#[test]
fn scoped_legacy_utf16_keys_map_group_filename_and_info_hash_separately() {
    let mut d = sample();
    let mut t = title();
    t.id = "tt101".into();
    let mut legacy = Legacy::new();
    let entries = legacy.entry("nuvio_binge_group_cache".into()).or_default();
    let key =
        t.id.encode_utf16()
            .fold(0u64, |h, c| h.wrapping_mul(31).wrapping_add(u64::from(c)));
    entries.insert(format!("binge_group_{key}_1"), "camera".into());
    entries.insert(
        format!("binge_group_fn_{key}_1"),
        "Season.1x09.web.mkv".into(),
    );
    entries.insert(format!("binge_group_ih_{key}_1"), "CD".repeat(20));
    entries.insert(format!("binge_group_{key}_2"), "other".into());
    entries.insert("binge_group_345_1".into(), "stale".into());
    let old = legacy.clone();
    selection::migrate(d.active_mut(), &legacy);
    set(&mut d, REUSE_GROUP, "true");
    let mut rows = [
        source(A, "720p", "camera"),
        source(B, "1080p", "camera"),
        source(A, "Season.2x03.web.mkv", "camera"),
        source(B, "4K", "other"),
    ];
    rows[1].info_hash = "cd".repeat(20);
    assert_eq!(order(&d, &rows, None), [2]);
    rows[2].filename.clear();
    assert_eq!(order(&d, &rows, None), [1]);
    rows[1].info_hash.clear();
    rows[1].video_hash = "cd".repeat(20);
    assert_eq!(order(&d, &rows, None), [0]); // subtitle hash is unrelated
    let mut second = Profile::new(2, "Other");
    second.plugins = d.active().plugins.clone();
    selection::migrate(&mut second, &legacy);
    d.profiles.push(second);
    d.switch(2).unwrap();
    set(&mut d, REUSE_GROUP, "true");
    assert_eq!(order(&d, &rows, None), [3]);
    assert_eq!(legacy, old);
}

#[test]
fn exact_link_age_precedes_release_and_fallback_never_reuses_revoked_plugins() {
    let mut d = sample();
    let mut rows = [
        source(A, "chosen", "saved"),
        source(B, "cached", "second"),
        source(B, "cached-copy", "third"),
        source(B, "different", "fourth"),
    ];
    rows[1].info_hash = "ab".repeat(20);
    rows[2].info_hash = "AB".repeat(20);
    let key = title().episode_key(&episode());
    Reuse.set(&mut d, Some("true")).unwrap();
    ReuseFor.set(&mut d, Some("1")).unwrap();
    let last = Progress {
        updated_ms: now(),
        source_identity: selection::identity(&rows[1]),
        ..Default::default()
    };
    d.active_mut().progress.insert(key.clone(), last);
    set(&mut d, REUSE_GROUP, "true");
    selection::remember(d.active_mut(), &title(), &rows[0]);
    assert_eq!(order(&d, &rows, None), [1]);
    d.active_mut().progress.get_mut(&key).unwrap().updated_ms = now() - 3_600_000;
    assert_eq!(order(&d, &rows, None), [0]);
    d.active_mut().progress.get_mut(&key).unwrap().updated_ms = now();
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    Fallback.set(&mut d, Some("true")).unwrap();
    Attempts.set(&mut d, Some("3")).unwrap();
    assert_eq!(order(&d, &rows, None), [1, 0, 3]);
    Attempts.set(&mut d, Some("2")).unwrap();
    assert_eq!(order(&d, &rows, None), [1, 0]);
    plugins::configure(d.active_mut(), REPO, Some(B), false, false).unwrap();
    assert_eq!(order(&d, &rows, None), [0]);
    plugins::configure(d.active_mut(), REPO, Some(A), false, false).unwrap();
    assert!(order(&d, &rows, None).is_empty());
    assert!(!selection::preferred(&d, &title(), &episode(), &rows, None));
}

#[test]
fn all_desktop_presets_match_without_accepting_arbitrary_lookahead() {
    let cases = [
        "2160p",
        "Remux",
        "FULL HD",
        "720p",
        "WEB-DL",
        "BDRip",
        "H.265",
        "H.264",
        "Dolby Vision",
        "DTS-HD",
        "ENG",
        "Camera",
        "HDRip",
    ];
    assert_eq!(selection::RULE_PRESETS.len(), cases.len());
    let mut d = sample();
    Selection.set(&mut d, Some("REGEX_MATCH")).unwrap();
    for ((_, raw), name) in selection::RULE_PRESETS.iter().zip(cases) {
        assert!(selection::valid_rule(raw));
        Rule.set(&mut d, Some(raw)).unwrap();
        assert_eq!(Rule.value(&d), *raw);
        assert_eq!(order(&d, &[source(A, name, "")], None), [0], "{raw}");
    }
    for (index, blocked) in [
        (11, vec!["CAM", "HDCam", "TS", "teleSync"]),
        (
            12,
            vec![
                "HDR", "HDR10+", "DV", "Dolby", "Vision", "HEVC", "REMUX", "2160p",
            ],
        ),
    ] {
        set(&mut d, Rule.spec().id, selection::RULE_PRESETS[index].1);
        for tag in blocked {
            let rows = [
                source(A, &format!("movie.{tag}.English.mkv"), ""),
                source(B, "1080p.SDR.mkv", ""),
            ];
            assert_eq!(order(&d, &rows, None), [1], "{tag}");
        }
    }
    assert!(!selection::valid_rule("(?=secret)"));
    assert!(!selection::valid_rule(&"x".repeat(2049)));
    assert!(selection::valid_rule(""));
    set(&mut d, Rule.spec().id, "(?=1080p)");
    assert!(order(&d, &[source(A, "1080p", "")], None).is_empty());
}

#[test]
fn archived_inherited_choices_resolve_once_without_importing_grants() {
    let manifest = "https://example.invalid/manifest.json";
    let metadata=json!({"repositories":[{"manifestUrl":manifest,"name":"Test library"}],
        "scrapers":[{"id":format!("{manifest}:north"),"repositoryUrl":manifest,"name":"North","manifestEnabled":true},
        {"id":format!("{manifest}:south"),"repositoryUrl":manifest,"name":"South","manifestEnabled":true}]}).to_string();
    let archive=Legacy::from([
        ("nuvio_profiles".into(),[("profiles".into(),json!({"profiles":[{"profile_index":1,"name":"One"},{"profile_index":2,"name":"Two","uses_primary_plugins":true}]}).to_string())].into()),
        ("nuvio_plugins".into(),[("plugins_state_1".into(),metadata)].into()),
        ("nuvio_player_settings".into(),[(format!("{SELECTED_PLUGINS}_1"),r#"["North"]"#.into()),(format!("{SELECTED_PLUGINS}_2"),r#"["South","Missing"]"#.into())].into()),
    ]);
    let mut d = Data::from_legacy(archive.clone()).unwrap();
    let north = d.active().plugins.repositories[0].scrapers[0].id.clone();
    let south = d.active().plugins.repositories[0].scrapers[1].id.clone();
    assert_eq!(
        selection::selected_plugins(&d).unwrap(),
        [north.clone()].into()
    );
    assert!(selection::options(&d).is_empty());
    d.switch(2).unwrap();
    assert_eq!(
        selection::selected_plugins(&d).unwrap(),
        [south, "Missing".into()].into()
    );
    assert!(d.active().plugins.repositories.is_empty());
    assert!(selection::options(&d).is_empty());
    d.profiles[0].plugins = sample().active().plugins.clone();
    d.profiles[0].plugins.repositories[0].scrapers[0].name = "Missing".into();
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    let rows = [source(A, "A", "g"), source(B, "B", "g")];
    assert!(order(&d, &rows, None).is_empty());
    plugins::configure_shared(&mut d, REPO, None, true, true).unwrap();
    plugins::configure_shared(&mut d, REPO, Some(A), true, true).unwrap();
    assert_eq!(selection::options(&d).len(), 1);
    assert!(order(&d, &rows, None).is_empty()); // an old name cannot grant a new identity
    PluginList.set(&mut d, Some(r#"["plugin-a"]"#)).unwrap();
    assert_eq!(order(&d, &rows, None), [0]);
    assert!(!order(&d, &rows, Some("g")).contains(&1));
    d.profiles[0].locked = true;
    assert!(order(&d, &rows, None).is_empty());
    assert!(selection::options(&d).is_empty());
    assert_eq!(d.legacy, archive);
}

#[test]
fn settings_dependencies_and_early_matching_only_apply_to_relevant_modes() {
    let mut d = sample();
    assert!(ReuseGroup.available(&d));
    assert!(!NextFallback.available(&d) && !PluginList.available(&d));
    Next.set(&mut d, Some("true")).unwrap();
    assert!(NextFallback.available(&d));
    SameGroup.set(&mut d, Some("false")).unwrap();
    assert!(!ReuseGroup.available(&d));
    Selection.set(&mut d, Some("FIRST_STREAM")).unwrap();
    assert!(!NextFallback.available(&d) && PluginList.available(&d));
    Scope.set(&mut d, Some("INSTALLED_ADDONS_ONLY")).unwrap();
    assert!(!PluginList.available(&d));
    Scope.set(&mut d, Some("ALL_SOURCES")).unwrap();
    let rows = [source(A, "A", "g"), source(B, "B", "later")];
    assert!(!selection::preferred(
        &d,
        &title(),
        &episode(),
        &rows,
        Some("g")
    ));
    SameGroup.set(&mut d, Some("true")).unwrap();
    assert!(selection::preferred(
        &d,
        &title(),
        &episode(),
        &rows,
        Some("g")
    ));
    PluginList.set(&mut d, Some(r#"["plugin-b"]"#)).unwrap();
    assert!(!selection::preferred(
        &d,
        &title(),
        &episode(),
        &rows,
        Some("g")
    ));
    assert_eq!(order(&d, &rows, Some("g")), [1]);
    PluginList.set(&mut d, None).unwrap();
    assert_eq!(order(&d, &rows, Some("g")), [0]);
}

#[test]
fn draft_and_effective_regex_share_the_same_nonempty_policy() {
    let mut d = sample();
    Selection.set(&mut d, Some("REGEX_MATCH")).unwrap();
    let rows = [source(A, "1080p", "")];
    for raw in [" ", "\n\t", ".*", "^$", "(?=1080p)", "("] {
        assert!(!selection::valid_rule(raw));
        assert!(Rule.set(&mut d, Some(raw)).is_err());
        set(&mut d, Rule.spec().id, raw);
        assert!(!selection::wants_auto(&d, &title()));
        assert!(order(&d, &rows, None).is_empty());
        assert_eq!(Rule.saved(&d), Some(raw));
    }
    Rule.set(&mut d, Some("")).unwrap();
    assert!(!selection::wants_auto(&d, &title()));
    Rule.set(&mut d, Some("1080p")).unwrap();
    assert!(selection::wants_auto(&d, &title()));
    assert_eq!(order(&d, &rows, None), [0]);
}
