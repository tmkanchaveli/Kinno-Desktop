//! A synthetic legacy property corpus independent of the current preference declarations.
//! Keep profile and device ownership explicit. No networking, installation or personal files.
#![cfg(windows)]
use kinno_windows::{model::Data, prefs::Key, storage::Store};
use std::{fs, path::Path};
use tempfile::tempdir;

fn corpus(dir: &Path) {
    fs::create_dir(dir).unwrap();
    let put = |file: &str, text: &str| {
        fs::write(dir.join(format!("{file}.properties")), text).unwrap();
    };
    put(
        "nuvio_profiles",
        r#"profiles={"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}],"rememberLastProfileEnabled":true}"#,
    );
    put("nuvio_player_runtime", "volume_level=0.65");
    put(
        "nuvio_autosync_settings",
        "preferred_subtitle_auto_sync_on_start_1=false\nauto_sync_aggressive_mode_1=false\nauto_sync_tolerance_ms_1=300",
    );
    put(
        "nuvio_live_tv",
        "navigation_enabled_1=false\nchannel_view_mode_1=grid\nkinno_sports_enabled_1=false\nepg_auto_detect_enabled_1=false",
    );
    put(
        "nuvio_home_catalog_settings",
        r#"home_catalog_settings_1={"heroEnabled":false,"hideUnreleasedContent":true,"showCatalogType":false}"#,
    );
    put(
        "nuvio_continue_watching_preferences",
        r#"continue_watching_preferences_1={"isVisible":false,"style":"Wide","sort_mode":"SPLIT_UPCOMING","upNextFromFurthestEpisode":false,"blur_continue_watching_next_up":true,"showResumePromptOnLaunch":false,"click_action":"DETAILS","use_episode_thumbnails_in_cw":false,"show_unaired_next_up":false}"#,
    );
    put("episode_shuffle", r#"episode_shuffle_1={"available":true}"#);
    put("nuvio_search_history", "recent_searches_enabled_1=false");
    put(
        "nuvio_tmdb_settings",
        r#"tmdb_language_1=ka
tmdb_enabled_1=true
tmdb_use_trailers_1=false
tmdb_use_artwork_1=false
tmdb_use_basic_info_1=false
tmdb_use_details_1=false
tmdb_use_credits_1=false
tmdb_use_productions_1=false
tmdb_use_networks_1=false
tmdb_use_episodes_1=false
tmdb_use_season_posters_1=false
tmdb_use_more_like_this_1=false
tmdb_use_collections_1=false"#,
    );
    put(
        "nuvio_player_settings",
        r#"preferred_subtitle_language_1=es
preferred_audio_language_1=fr
stream_auto_play_next_episode_enabled_1=true
stream_auto_play_mode_1=REGEX_MATCH
secondary_preferred_subtitle_language_1=de
secondary_preferred_audio_language_1=it
remember_audio_delay_per_device_1=false
subtitle_use_forced_subtitles_1=false
subtitle_font_size_sp_1=24
subtitle_bottom_offset_1=50
subtitle_text_color_1=#AF3300FF
subtitle_background_color_1=#77000000
subtitle_appearance_1={"fontId":"mono","shadowEnabled":true,"shadowSize":4,"shadowOpacity":55,"future":"preserve"}
subtitle_bold_1=true
subtitle_outline_enabled_1=false
subtitle_outline_width_1=4
subtitle_outline_color_1=#FF883311
subtitle_strip_sdh_1=true
subtitle_show_only_preferred_languages_1=true
show_loading_overlay_1=false
show_player_loading_status_1=false
pause_overlay_enabled_1=false
resize_mode_1=Zoom
decoder_priority_1=2
stream_auto_play_next_episode_fallback_enabled_1=false
stream_auto_play_prefer_binge_group_1=false
next_episode_threshold_mode_1=MINUTES_BEFORE_END
next_episode_threshold_percent_v2_1=98.0
next_episode_threshold_minutes_before_end_v2_1=1.5
stream_auto_play_timeout_seconds_1=5
stream_auto_play_source_1=INSTALLED_ADDONS_ONLY
stream_auto_play_selected_addons_1=["Synthetic"]
preload_next_episode_sources_1=true
stream_auto_play_regex_1=1080p
stream_auto_play_fallback_on_failure_1=true
stream_auto_play_fallback_max_sources_1=4
stream_auto_play_fallback_startup_timeout_seconds_1=20
stream_reuse_last_link_enabled_1=true
stream_reuse_last_link_cache_hours_1=48
future_setting_1=preserve"#,
    );
}

#[test]
fn supported_legacy_values_survive_import_switch_reopen_and_reset() {
    use Key::*;
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("legacy");
    corpus(&src);
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    store.import(&src).unwrap();
    let expected = [
        (Subtitles, "es"),
        (Audio, "fr"),
        (Next, "true"),
        (Selection, "REGEX_MATCH"),
        (Live, "false"),
        (Grid, "grid"),
        (Epg, "false"),
        (Sports, "false"),
        (SubFallback, "de"),
        (AutoSync, "false"),
        (FlexibleSync, "false"),
        (SyncTolerance, "300"),
        (AudioFallback, "it"),
        (RememberDelay, "false"),
        (Forced, "false"),
        (Size, "24"),
        (Offset, "50"),
        (CaptionColor, "#AF3300FF"),
        (CaptionBack, "#77000000"),
        (Face, "mono"),
        (Bold, "true"),
        (Outline, "false"),
        (Border, "4"),
        (EdgeColor, "#FF883311"),
        (Shadow, "true"),
        (ShadowSize, "4"),
        (ShadowOpacity, "55"),
        (Sdh, "true"),
        (OnlyPreferred, "true"),
        (Loading, "false"),
        (LoadingDetail, "false"),
        (PauseCard, "false"),
        (Resize, "Zoom"),
        (Decode, "2"),
        (Shuffle, "true"),
        (NextFallback, "false"),
        (SameGroup, "false"),
        (NextThreshold, "MINUTES_BEFORE_END"),
        (NextPercent, "98"),
        (NextMinutes, "1.5"),
        (Hero, "false"),
        (Upcoming, "true"),
        (CatalogType, "false"),
        (Watching, "false"),
        (WatchingStyle, "Wide"),
        (WatchingSort, "SPLIT_UPCOMING"),
        (Furthest, "false"),
        (Blur, "true"),
        (ResumeAfter, "false"),
        (WatchingAction, "DETAILS"),
        (EpisodeArt, "false"),
        (ShowUnaired, "false"),
        (History, "false"),
        (Deadline, "5"),
        (Scope, "INSTALLED_ADDONS_ONLY"),
        (ProvidersList, r#"["Synthetic"]"#),
        (Preload, "true"),
        (Rule, "1080p"),
        (Fallback, "true"),
        (Attempts, "4"),
        (Timeout, "20"),
        (Reuse, "true"),
        (ReuseFor, "48"),
        (Tmdb, "true"),
        (TmdbLanguage, "ka"),
        (TmdbArt, "false"),
        (TmdbBasic, "false"),
        (TmdbDetails, "false"),
        (TmdbCast, "false"),
        (TmdbStudios, "false"),
        (TmdbNetworks, "false"),
        (TmdbEpisodes, "false"),
        (TmdbSeasons, "false"),
        (TmdbRelated, "false"),
        (TmdbCollection, "false"),
        (TmdbTrailers, "false"),
        (Volume, "65"),
        (Remember, "true"),
    ];
    let archive = store.data().legacy.clone();
    let defaults = Data::default();
    let verify = |data: &Data| {
        for (k, value) in expected {
            assert_ne!(value, k.value(&defaults), "fixture must override {k:?}");
            assert_eq!(k.value(data), value, "{k:?}");
            assert_eq!(
                k.device(),
                matches!(k, Volume | Remember),
                "incorrect scope for {k:?}"
            );
        }
    };
    verify(store.data());
    store.edit(|d| d.switch(2)).unwrap();
    for (k, value) in expected {
        let other = if matches!(k, Volume | Remember) {
            value
        } else {
            k.value(&defaults)
        };
        assert_eq!(k.value(store.data()), other, "other profile {k:?}");
    }
    store.edit(|d| d.switch(1)).unwrap();
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    verify(reopened.data());
    reopened
        .edit(|d| {
            for (key, _) in expected {
                key.set(d, None)?;
            }
            Ok(())
        })
        .unwrap();
    drop(reopened);
    let reset = Store::open(&root).unwrap();
    for (key, _) in expected {
        assert_eq!(key.value(reset.data()), key.value(&defaults), "{key:?}");
    }
    assert_eq!(reset.data().legacy, archive);
    assert_eq!(reset.data().active().settings["future_setting"], "preserve");
    assert!(reset.data().active().settings["subtitle_appearance"].contains("preserve"));
}
