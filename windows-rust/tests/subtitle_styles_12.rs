//! Synthetic Windows profiles only. Exercise the saved style passed to the player.
#![cfg(windows)]
use kinno_windows::{appearance::*, model::Data, prefs::Key::*, storage::Store};
use std::{fs, os::windows::fs::OpenOptionsExt};

#[test]
fn opacity_preserves_unpremultiplied_rgb_and_rounds_to_the_nearest_byte() {
    assert_eq!(opacity("a1b2c3"), Some(100));
    assert_eq!(with_opacity("a1b2c3", 50).as_deref(), Some("#80A1B2C3"));
    assert!(with_opacity("#000000", 101).is_none());
    assert!(with_opacity("garbage", 50).is_none());
    for n in 0..=100 {
        let color = with_opacity("#00A1B2C3", n).unwrap();
        assert_eq!(opacity(&color), Some(n));
        assert_eq!(&color[3..], "A1B2C3");
    }
}

#[test]
fn alpha_changes_are_independent_and_a_clear_box_restores_the_saved_shadow() {
    let mut d = Data::default();
    Shadow.set(&mut d, Some("true")).unwrap();
    for (key, percent) in [(CaptionColor, 50), (CaptionBack, 25), (EdgeColor, 75)] {
        let value = with_opacity("#A1B2C3", percent).unwrap();
        key.set(&mut d, Some(&value)).unwrap();
    }
    let style = new_video(&d);
    assert_eq!(style.text, "#80A1B2C3");
    assert_eq!(style.background, "#40A1B2C3");
    assert_eq!(style.outline, "#BFA1B2C3");
    assert_eq!(style.shadow, None);
    let clear = with_opacity(&style.background, 0).unwrap();
    CaptionBack.set(&mut d, Some(&clear)).unwrap();
    assert_eq!(new_video(&d).shadow, Some((75, 2)));
    d.active_mut().locked = true;
    let prior = d.clone();
    assert!(reset_style(&mut d).is_err());
    assert!(d == prior);
}

#[test]
fn reset_is_atomic_and_scoped_across_import_failure_retry_reopen_and_profile_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("legacy");
    let root = tmp.path().join("preview");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("nuvio_profiles.properties"),
        r#"profiles={"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#).unwrap();
    fs::write(source.join("nuvio_player_settings.properties"), r#"subtitle_font_size_sp_1=24
subtitle_bottom_offset_1=50
subtitle_bold_1=true
subtitle_outline_enabled_1=false
subtitle_outline_width_1=0
subtitle_text_color_1=#54112233
subtitle_outline_color_1=#77445566
subtitle_background_color_1=#92778899
subtitle_appearance_1={"fontId":"mono","shadowEnabled":true,"shadowOpacity":40,"shadowSize":5,"future":{"v":3}}
preferred_subtitle_language_1=de
subtitle_strip_sdh_1=true
subtitle_use_forced_subtitles_1=false
subtitle_show_only_preferred_languages_1=true
subtitle_text_color_2=#13987654
subtitle_appearance_2={"fontId":"serif"}"#).unwrap();
    let mut store = Store::open(&root).unwrap();
    store.import(&source).unwrap();
    assert_eq!(STYLE_KEYS.len(), 12);
    assert!(STYLE_KEYS.iter().all(|k| k.saved(store.data()).is_some()));
    let half = with_opacity(CaptionColor.value(store.data()), 50).unwrap();
    store.edit(|d| CaptionColor.set(d, Some(&half))).unwrap();
    let prior = store.data().clone();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("kinno.state"))
        .unwrap();
    assert!(store.edit(reset_style).is_err());
    assert!(store.data() == &prior);
    drop(lock);
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    assert_eq!(new_video(reopened.data()).text, "#80112233");
    assert_eq!(reopened.data().active().settings, prior.active().settings);
    reopened.edit(reset_style).unwrap();
    drop(reopened);
    let mut reset = Store::open(&root).unwrap();
    reset.edit(|d| d.switch(2)).unwrap();
    assert_eq!(new_video(reset.data()).text, "#13987654");
    assert_eq!(new_video(reset.data()).font, "Georgia");
    reset.edit(|d| d.switch(1)).unwrap();
    let d = reset.data();
    assert!(STYLE_KEYS.iter().all(|k| k.saved(d).is_none()));
    let style = new_video(d);
    assert_eq!(style.text, "#FFFFFFFF");
    assert_eq!(style.background, "#00000000");
    assert_eq!(style.outline, "#FF000000");
    assert!(style.font.is_empty() && style.shadow.is_none());
    assert!(Sdh.on(d) && OnlyPreferred.on(d) && !Forced.on(d));
    assert_eq!(Subtitles.value(d), "de");
    assert_eq!(
        d.active().settings["subtitle_appearance"],
        r#"{"future":{"v":3}}"#
    );
    assert_eq!(d.legacy, prior.legacy);
}
