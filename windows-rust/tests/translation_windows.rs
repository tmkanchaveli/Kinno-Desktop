//! Pure offline native lookup checks. No settings, browser, app or network.
use kinno_windows::{
    customization::LANGUAGES,
    translation::{format, key, plural, resource, text},
};

#[test]
fn language_identity_and_known_core_actions() {
    assert_eq!(LANGUAGES.len(), 28);
    for &(lang, _) in LANGUAGES {
        for source in [
            "Home",
            "Library",
            "Search",
            "Settings",
            "Live TV",
            "Profiles",
            "Sports",
            "Play",
            "Pause",
            "Back",
            "Resume",
            "Save",
            "Cancel",
            "Close",
            "Continue Watching",
            "Subtitles",
            "Quick settings",
            "Audio & captions",
            "Playback",
            "Home & library",
            "Sources",
            "Title information",
            "Services",
            "This PC",
            "Help",
            "Keyboard shortcuts",
            "Mute",
            "Unmute",
            "Fullscreen",
            "Exit fullscreen",
            "Previous episode",
            "Next episode",
            "Hover preview",
            "Preview delay",
            "Animated artwork",
            "High contrast",
            "Reduce motion",
            "App language",
            "Chapters",
        ] {
            let id = key(source).unwrap_or_else(|| panic!("Missing key for {source}"));
            assert!(!text(lang, source).is_empty());
            let raw = resource(lang, id).unwrap();
            assert!(!raw.is_empty());
            if matches!(lang, "device" | "en") {
                assert_eq!(text(lang, source), source)
            }
        }
    }
    for (lang, expected) in [
        ("es", "Inicio"),
        ("fr-CA", "Accueil"),
        ("de", "Start"),
        ("ja", "ホーム"),
        ("ar", "الرئيسية"),
        ("he", "בית"),
    ] {
        assert_eq!(text(lang, "Home"), expected);
    }
    assert_eq!(text("pt_br", "This PC"), "Este PC");
    assert_eq!(text("pt", "Fullscreen"), "Ecrã inteiro");
    assert_eq!(text("pt-Br", "Fullscreen"), "Tela cheia");
    assert_eq!(text("ta", "Settings"), "அமைப்புகள்");
    assert_eq!(text("he", "Play"), "הפעל");
    assert_eq!(text("de", "High contrast"), "Hoher Kontrast");
    assert_eq!(text("invalid", "Settings"), "Settings");
}
#[test]
fn exact_static_labels_and_context_specific_resources() {
    let unknown = String::from("Film title • Home, Settings, Search");
    assert!(std::ptr::eq(text("ja", &unknown), unknown.as_str()));
    for source in [
        "home",
        " Home",
        "HOME",
        "Home  ",
        "C:\\App\\Home",
        "Home {:2}",
        "viewer@example.invalid",
    ] {
        assert_eq!(text("fr", source), source);
        assert_eq!(key(source), None);
    }
    assert_eq!(key("About"), Some("compose_settings_category_about"));
    assert_eq!(text("ja", "About"), "アプリについて");
    assert_eq!(resource("ja", "entity_browse_about"), Some("概要"));
    assert_eq!(resource("fr", "unknown_key"), None);
    assert_eq!(
        resource("en", "compose_settings_page_licenses_attributions"),
        Some("Licenses & Attribution")
    );
    assert!(
        resource("en", "player_error_source_invalid_content")
            .unwrap()
            .contains("\n\n")
    );
    // The default Kotlin label is intentionally different from native wording.
    assert_eq!(text("en", "Preview delay"), "Preview delay");
    assert_eq!(
        resource("en", "settings_hover_preview_delay"),
        Some("Open Delay")
    );
}
#[test]
fn format_preserves_reordered_text_unicode_and_literal_percent() {
    assert_eq!(
        format("fr", "community_date_format", &["mars", "12", "2026"]).as_deref(),
        Some("12 mars 2026")
    );
    assert_eq!(
        format(
            "en",
            "compose_player_episode_title_format",
            &["2", "5", "%1$d · ლამაზი ♥"]
        )
        .as_deref(),
        Some("S2 E5 • %1$d · ლამაზი ♥")
    );
    assert_eq!(
        format("en", "player_torrent_stats", &["4", "3", "78"]).as_deref(),
        Some("4 peers · 3 seeds · 78%")
    );
    assert_eq!(
        format("en", "compose_player_episode_code_full", &["2"]),
        None
    );
    assert_eq!(
        format("en", "compose_player_episode_code_full", &["2", "NaN"]),
        None
    );
    assert_eq!(
        format(
            "en",
            "compose_player_episode_code_full",
            &["2", "1", "extra"]
        ),
        None
    );
    assert_eq!(
        format(
            "en",
            "compose_player_episode_title_format",
            &["1", "3", &"a".repeat(65536)]
        ),
        None
    );
    assert_eq!(format("en", "not_known", &[]), None);
    // A stale legacy translation dropped its format arguments.
    assert_eq!(
        resource("he", "collections_editor_source_count"),
        resource("en", "collections_editor_source_count")
    );
    assert_eq!(
        format("bg", "server_error_http", &["401"]).as_deref(),
        Some("The discovery endpoint returned HTTP 401.")
    );
}
#[test]
fn plural_templates_use_local_categories_and_english_fallback_rules() {
    assert_eq!(
        plural("en", "entity_browse_title_count", 1).as_deref(),
        Some("1 title")
    );
    assert_eq!(
        plural("en", "entity_browse_title_count", 2).as_deref(),
        Some("2 titles")
    );
    assert_eq!(
        plural("ar", "details_season_count", 0).as_deref(),
        Some("لا توجد مواسم")
    );
    assert_eq!(
        plural("ar", "details_season_count", 2).as_deref(),
        Some("موسمان")
    );
    assert_eq!(
        plural("ar", "details_season_count", 8).as_deref(),
        Some("8 مواسم")
    );
    assert_eq!(
        plural("ru", "details_season_count", 21).as_deref(),
        Some("21 Seasons")
    );
    assert_eq!(
        plural("nb", "cw_airs_in_days", 1).as_deref(),
        Some("Sendes om 1 dag")
    );
    assert_eq!(
        plural("ro", "cw_airs_in_days_short", 1).as_deref(),
        Some("Într-o zi")
    );
    assert_eq!(plural("fr", "unknown", 0), None);
    for &(code, _) in LANGUAGES {
        for family in [
            "details_season_count",
            "cw_airs_in_days",
            "cw_airs_in_days_short",
            "entity_browse_title_count",
        ] {
            for count in [0, 1, 2, 3, 7, 11, 12, 21, 22, 101, 1000, u32::MAX] {
                let value = plural(code, family, count)
                    .unwrap_or_else(|| panic!("Missing {code} {family} {count}"));
                assert!(!value.is_empty() && !value.contains("%d") && !value.contains("%1$d"));
            }
        }
    }
}
