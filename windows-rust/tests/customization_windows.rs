//! Offline Windows settings semantics. All files belong to synthetic fixtures.
use kinno_windows::{
    customization::*,
    model::{Data, Profile},
    prefs::Key,
    storage::{Legacy, Properties, Store},
};
use serde_json::{Value, json};
use std::{fs, os::windows::fs::OpenOptionsExt};

fn get(d: &Data, key: &str) -> Value {
    serde_json::from_str(&d.active().settings[key]).unwrap()
}
fn set(d: &mut Data, change: Change) {
    apply(d, change).unwrap()
}
fn rejects(d: &mut Data, change: Change) {
    let before = d.clone();
    assert!(apply(d, change).is_err());
    assert!(*d == before);
}
fn examples() -> Legacy {
    Legacy::from([
        ("nuvio_profiles".into(),Properties::from([("profiles".into(),json!({"profiles":[{"profile_index":1,"name":"One","id":"owner-1"},{"profile_index":3,"name":"Three","id":"owner-3"}],"activeProfileIndex":3}).to_string())])),
        ("nuvio_theme_settings".into(),Properties::from([("selected_app_language".into(),"pt-br".into()),("selected_app_language_3".into(),"de".into())])),
        ("nuvio_poster_card_style".into(),Properties::from([
            ("poster_card_style_1".into(),r#"{"widthDp":104,"heightDp":156,"hoverPreviewEnabled":false}"#.into()),
            ("poster_card_style_2".into(),r#"{"widthDp":140}"#.into()),
            ("poster_card_style_03".into(),r#"{"widthDp":112}"#.into()),
            ("poster_card_style_3".into(),r#"{ "widthDp": 134,"heightDp":201,"cornerRadiusDp":8,"hoverPreviewOpenDelayMillis":2750,"animatedArtworkMode":"OnHover","hoverPreviewTrailerEnabled":true,"alwaysShowLandscapeClearlogo":true,"future":{"width":100} }"#.into())
        ])),
        ("nuvio_card_depth_style".into(),Properties::from([("card_depth_style_payload_3".into(),r#"{"enabled":true,"sheenStrength":-3,"edgeStrength":188,"edgeCoverage":42,"castEnabled":false,"future":8}"#.into())])),
        ("nuvio_meta_screen_settings".into(),Properties::from([("meta_screen_settings_3".into(),r#"{"tvStyleLayout":true,"cinematicBackground":true,"episodeCardStyle":"list","show_overall_ratings":false,"episode_ratings_visibility":"HIDE_UNWATCHED_EPISODES","blur_unwatched_episodes":true,"hero_trailer_playback":true,"future":{"version":2},"items":[{"key":"CAST","order":20,"tabGroup":2,"future":"retained"},{"key":"FUTURE","order":5,"new":true},{"key":"EPISODES","order":0,"tabGroup":2},{"key":"COMMENTS","enabled":false,"order":10}]}"#.into())])),
    ])
}
#[test]
fn fresh_desktop_and_imported_payload_have_distinct_defaults() {
    let mut d = Data::default();
    let details = Details::read(d.active());
    assert_eq!(details, Details::default());
    assert!(!details.tabs && details.overall && !details.blur);
    assert_eq!(
        details.rows.iter().map(|r| r.section).collect::<Vec<_>>(),
        [Section::Actions, Section::Overview, Section::Episodes, Section::Cast,
         Section::Trailers, Section::Comments, Section::Collection,
         Section::MoreLikeThis, Section::Details, Section::Production]
    );
    set(&mut d, Change::Tabs(true));
    let tabbed = Details::read(d.active());
    for id in [Section::Episodes, Section::Cast, Section::Trailers] {
        assert_eq!(details.group(id), None);
        assert_eq!(tabbed.group(id), Some(1))
    }
    assert_eq!(Style::read(d.active()), Style::default());
    assert_eq!(Depth::read(d.active()), Depth::default());
    set(&mut d, Change::Blur(true));
    let changed = Details::read(d.active());
    assert!(changed.tabs && changed.blur && changed.group(Section::Cast) == Some(1));
    d.active_mut()
        .settings
        .insert("meta_screen_settings".into(), "{}".into());
    let old = Details::read(d.active());
    assert!(!old.tabs && old.rows.iter().all(|r| r.group.is_none()));
    assert!(old.overall && old.ratings == Ratings::All);
}
#[test]
fn app_language_is_device_scoped_and_independent_from_content_and_tracks() {
    let mut d = Data::from_legacy(examples()).unwrap();
    assert_eq!(language(&d), "pt-BR");
    assert_eq!(effective_language(&d), "pt-BR");
    assert_eq!(resolve_language("device", "pt_Latn_BR"), "pt-BR");
    assert_eq!(resolve_language("device", "pt-PT"), "pt");
    assert_eq!(resolve_language("device", "in-ID"), "id");
    assert_eq!(resolve_language("device", "iw-IL"), "he");
    assert_eq!(resolve_language("device", "no-NO"), "nb");
    assert_eq!(resolve_language("device", "xx-YY"), "en");
    assert_eq!(LANGUAGES.len(), 28);
    let profile = d.active().clone();
    for &(code, label) in LANGUAGES {
        assert!(!label.is_empty());
        set(&mut d, Change::Language(code.to_uppercase()));
        assert_eq!(language(&d), code);
    }
    assert!(d.active() == &profile);
    for invalid in ["en-GB", "../", "x", ""] {
        rejects(&mut d, Change::Language(invalid.into()));
    }
    set(&mut d, Change::Language("ja".into()));
    d.switch(1).unwrap();
    assert_eq!(language(&d), "ja");
    d.device
        .insert("selected_app_language".into(), "unknown".into());
    assert_eq!(language(&d), "device");
    project(&mut d);
    assert_eq!(d.device["selected_app_language"], "unknown");
}
#[test]
fn style_and_depth_edits_preserve_dormant_and_unknown_values() {
    let mut d = Data::from_legacy(examples()).unwrap();
    let style = Style::read(d.active());
    assert_eq!(
        (style.width, style.height, style.corners, style.delay_ms),
        (134, 201, 8, 3000)
    );
    assert!(style.hover && style.clearlogo && style.artwork == Artwork::OnHover);
    let depth = Depth::read(d.active());
    assert!(depth.enabled && !depth.selected(Surface::Cast));
    assert_eq!((depth.edge, depth.coverage, depth.sheen), (100, 42, 0));
    set(&mut d, Change::Hover(false));
    rejects(&mut d, Change::Delay(1500));
    set(&mut d, Change::Hover(true));
    for ms in (500..=5000).step_by(500) {
        set(&mut d, Change::Delay(ms));
        assert_eq!(Style::read(d.active()).delay_ms, ms)
    }
    for bad in [
        Change::Delay(5500),
        Change::Delay(1249),
        Change::Width(115),
        Change::Corners(13),
        Change::Coverage(-1),
        Change::Sheen(101),
        Change::Edge(101),
    ] {
        rejects(&mut d, bad)
    }
    for &w in WIDTHS {
        set(&mut d, Change::Width(w));
        let s = Style::read(d.active());
        assert_eq!((s.width, s.height), (w, w * 3 / 2))
    }
    for &c in CORNERS {
        set(&mut d, Change::Corners(c));
        assert_eq!(Style::read(d.active()).corners, c)
    }
    for v in [
        Change::Artwork(Artwork::Off),
        Change::HideLabels(true),
        Change::Landscape(true),
        Change::Clearlogo(false),
        Change::Edge(63),
        Change::Coverage(55),
        Change::Sheen(28),
    ] {
        set(&mut d, v)
    }
    let s = Style::read(d.active());
    assert!(s.hide_labels && s.landscape && !s.clearlogo);
    for surface in Surface::ALL {
        set(&mut d, Change::Surface(surface, false));
        assert!(!Depth::read(d.active()).applies(surface));
        set(&mut d, Change::Surface(surface, true));
        assert!(Depth::read(d.active()).applies(surface));
    }
    set(&mut d, Change::Depth(false));
    rejects(&mut d, Change::Surface(Surface::Cast, false));
    rejects(&mut d, Change::Edge(38));
    let depth = Depth::read(d.active());
    assert!(depth.selected(Surface::Cast) && !depth.applies(Surface::Cast));
    set(&mut d, Change::ResetStyle);
    let style = Style::read(d.active());
    assert_eq!(
        style,
        Style {
            artwork: Artwork::Off,
            delay_ms: 5000,
            ..Style::default()
        }
    );
    assert_eq!(Depth::read(d.active()), depth);
    let obj = get(&d, "poster_card_style");
    assert_eq!(obj["future"]["width"], 100);
    assert_eq!(obj["hoverPreviewTrailerEnabled"], true);
    set(&mut d, Change::ResetDepth);
    assert_eq!(Depth::read(d.active()), Depth::default());
    assert_eq!(get(&d, "card_depth_style_payload")["future"], 8);
    assert_eq!(Style::read(d.active()), style);
}

#[test]
fn ratings_are_independent_and_layout_roundtrips_hidden_groups() {
    let mut d = Data::from_legacy(examples()).unwrap();
    let first = Details::read(d.active());
    assert_eq!(first.background, Background::Cinematic);
    assert!(!first.overall && first.blur && !first.enabled(Section::Comments));
    assert!(first.ratings.show(true) && !first.ratings.show(false));
    assert_eq!(first.rows[0].section, Section::Episodes);
    assert_eq!(first.rows[0].group, Some(2));
    assert_eq!(first.group(Section::Episodes), None);
    set(&mut d, Change::Episodes(EpisodeStyle::Horizontal));
    assert_eq!(Details::read(d.active()).group(Section::Episodes), Some(2));
    set(&mut d, Change::Group(Section::Trailers, Some(2)));
    for invalid in [
        Change::Move(Section::Actions, Section::Cast),
        Change::Visible(Section::Overview, false),
        Change::Group(Section::Comments, None),
        Change::Group(Section::Production, Some(2)),
        Change::Group(Section::Cast, Some(4)),
        Change::Group(Section::Production, Some(0)),
    ] {
        rejects(&mut d, invalid)
    }
    set(&mut d, Change::Tabs(false));
    rejects(&mut d, Change::Group(Section::Cast, None));
    assert!(Details::read(d.active()).group(Section::Cast).is_none());
    set(&mut d, Change::Tabs(true));
    assert_eq!(Details::read(d.active()).group(Section::Cast), Some(2));
    set(&mut d, Change::Move(Section::Cast, Section::Episodes));
    assert_eq!(Details::read(d.active()).rows[0].section, Section::Cast);
    set(&mut d, Change::Visible(Section::Cast, false));
    assert_eq!(Details::read(d.active()).group(Section::Cast), None);
    set(&mut d, Change::Visible(Section::Comments, true));
    assert!(Details::read(d.active()).enabled(Section::Comments));
    for background in [
        Background::DominantColor,
        Background::Cinematic,
        Background::Normal,
    ] {
        set(&mut d, Change::Background(background));
        assert_eq!(Details::read(d.active()).background, background);
        assert_eq!(
            get(&d, "meta_screen_settings")["cinematicBackground"],
            background != Background::Normal
        );
    }
    for ratings in [Ratings::All, Ratings::None, Ratings::Watched] {
        for overall in [true, false] {
            set(&mut d, Change::Ratings(ratings));
            set(&mut d, Change::Overall(overall));
            let details = Details::read(d.active());
            assert_eq!(details.overall, overall);
            assert_eq!(details.ratings.show(true), ratings != Ratings::None);
            assert_eq!(details.ratings.show(false), ratings == Ratings::All);
        }
    }
    assert_eq!(
        get(&d, "meta_screen_settings")["hero_trailer_playback"],
        true
    );
    set(&mut d, Change::ResetDetails);
    let reset = get(&d, "meta_screen_settings");
    assert_eq!(Details::read(d.active()), Details::default());
    assert_eq!(reset["items"][0]["future"], "retained");
    assert_eq!(reset["future"]["version"], 2);
    assert_eq!(
        reset["items"][1],
        json!({"key":"FUTURE","order":5,"new":true})
    );
    project(&mut d);
    assert_eq!(Details::read(d.active()), Details::default());
}
#[test]
fn corrupt_and_future_data_cannot_repopulate_stale_legacy_settings() {
    let mut d = Data::from_legacy(examples()).unwrap();
    for bad in ["{", "null", "[]", &" ".repeat(256 * 1024 + 1)] {
        d.active_mut()
            .settings
            .insert("poster_card_style".into(), bad.into());
        project(&mut d);
        assert_eq!(Style::read(d.active()), Style::default());
        rejects(&mut d, Change::Width(126));
        set(&mut d, Change::ResetStyle);
        project(&mut d);
        assert_eq!(Style::read(d.active()), Style::default());
    }
    d.active_mut().settings.insert(
        "meta_screen_settings".into(),
        r#"{"items":"newer","background_mode":"future","extension":42}"#.into(),
    );
    rejects(&mut d, Change::Visible(Section::Comments, true));
    set(&mut d, Change::Overall(true));
    assert_eq!(get(&d, "meta_screen_settings")["items"], "newer");
    assert_eq!(get(&d, "meta_screen_settings")["background_mode"], "future");
    set(&mut d, Change::ResetDetails);
    assert_eq!(get(&d, "meta_screen_settings")["extension"], 42);
    d.active_mut().settings.remove("meta_screen_settings");
    d.device.remove("selected_app_language");
    project(&mut d);
    assert_eq!(Details::read(d.active()), Details::default());
    assert_eq!(language(&d), "device");
    d.active_mut().locked = true;
    rejects(&mut d, Change::Language("hr".into()));
    rejects(&mut d, Change::ResetDepth);
}
#[test]
fn early_native_profiles_are_projected_once_and_never_by_position() {
    let mut d = Data::default();
    d.legacy = examples();
    d.profiles = vec![Profile::new(3, "Three"), Profile::new(1, "Renamed")];
    d.profiles[0].identity.remote_id = "owner-3".into();
    d.profiles[1].identity.remote_id = "other".into();
    d.profiles[0]
        .settings
        .insert("poster_card_style".into(), r#"{"widthDp":120}"#.into());
    d.device.insert("selected_app_language".into(), "hu".into());
    project(&mut d);
    assert_eq!(Style::read(d.active()), Style::default());
    d.switch(3).unwrap();
    assert_eq!(Style::read(d.active()).width, 120);
    assert_eq!(language(&d), "hu");
    assert!(Depth::read(d.active()).enabled);
    let snapshot = d.clone();
    project(&mut d);
    assert!(d == snapshot);
    d.profiles[0] = Profile::new(3, "New");
    d.add("New second").unwrap();
    project(&mut d);
    assert_eq!(Style::read(d.active()), Style::default());
    assert_eq!(Depth::read(d.active()), Depth::default());
    d.switch(2).unwrap();
    assert_eq!(Style::read(d.active()), Style::default());
}
#[test]
fn unrelated_hero_motion_and_playback_choices_keep_their_native_owners() {
    let mut legacy = examples();
    legacy.insert(
        "nuvio_home_catalog_settings".into(),
        Properties::from([(
            "home_catalog_settings_3".into(),
            r#"{"heroEnabled":false,"items":[]}"#.into(),
        )]),
    );
    let mut d = Data::from_legacy(legacy).unwrap();
    assert!(!Key::Hero.on(&d));
    Key::Motion.set(&mut d, Some("true")).unwrap();
    Key::Blur.set(&mut d, Some("true")).unwrap();
    Key::TmdbLanguage.set(&mut d, Some("fr-CA")).unwrap();
    for change in [
        Change::Blur(false),
        Change::ResetDetails,
        Change::ResetDepth,
        Change::ResetStyle,
        Change::Language("de".into()),
    ] {
        set(&mut d, change)
    }
    assert!(Key::Motion.on(&d) && Key::Blur.on(&d) && !Key::Hero.on(&d));
    assert_eq!(Key::TmdbLanguage.value(&d), "fr-CA");
    assert!(!Details::read(d.active()).blur);
}
#[test]
fn approved_copy_protected_commit_locked_failure_reopen_and_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let legacy = tmp.path().join("synthetic");
    let root = tmp.path().join("preview");
    fs::create_dir(&legacy).unwrap();
    let mut original = Vec::new();
    for (name, entries) in examples() {
        let path = legacy.join(format!("{name}.properties"));
        let contents = entries
            .iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect::<String>();
        assert!(contents.is_ascii());
        fs::write(&path, &contents).unwrap();
        original.push((path, contents));
    }
    let mut store = Store::open(&root).unwrap();
    let state = root.join("kinno.state");
    assert!(!state.exists());
    assert_eq!(store.import(&legacy).unwrap(), 2);
    assert_eq!(store.data().active_slot, 3);
    assert_eq!(
        store.data().active().settings["poster_card_style"],
        examples()["nuvio_poster_card_style"]["poster_card_style_3"]
    );
    assert_eq!(Style::read(store.data().active()).width, 134);
    let before = fs::read(&state).unwrap();
    assert!(before.starts_with(b"dpapi:v1:"));
    assert!(!String::from_utf8_lossy(&before).contains("poster_card_style"));
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&state)
        .unwrap();
    let old = store.data().clone();
    assert!(
        store
            .edit(|d| {
                apply(d, Change::Width(140))?;
                apply(d, Change::Language("it".into()))
            })
            .is_err()
    );
    assert!(&old == store.data());
    drop(lock);
    assert_eq!(fs::read(&state).unwrap(), before);
    assert!(fs::read_dir(&root).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".stage-")
    }));
    store
        .edit(|d| {
            apply(d, Change::Width(140))?;
            apply(d, Change::Language("it".into()))?;
            apply(d, Change::ResetDetails)?;
            apply(d, Change::Tabs(true))?;
            apply(d, Change::Group(Section::Cast, Some(3)))
        })
        .unwrap();
    drop(store);
    let mut restored = Store::open(&root).unwrap();
    assert_eq!(restored.import(&legacy).unwrap(), 2);
    assert_eq!(Style::read(restored.data().active()).width, 140);
    assert_eq!(
        Details::read(restored.data().active()).group(Section::Cast),
        Some(3)
    );
    assert_eq!(language(restored.data()), "it");
    restored.edit(|d| d.switch(1)).unwrap();
    assert_eq!(Style::read(restored.data().active()).width, 104);
    assert!(!Style::read(restored.data().active()).hover);
    assert_eq!(language(restored.data()), "it");
    assert_eq!(restored.data().legacy, examples());
    for (path, contents) in original {
        assert_eq!(fs::read(path).unwrap(), contents.as_bytes())
    }
}
