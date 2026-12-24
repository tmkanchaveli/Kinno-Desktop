use std::{fs,os::windows::fs::OpenOptionsExt};
use kinno_windows::{prefs::{Key,Kind},storage::Store};
#[test]
fn every_editor_roundtrips_and_resets_without_mutating_other_profiles(){
    let tmp=tempfile::tempdir().unwrap();
    let mut store=Store::open(tmp.path()).unwrap();
    store.edit(|d|{
        d.add("Other")?;
        d.active_mut().settings.insert("unknown".into(),"future".into());
        Ok(())
    }).unwrap();
    let file=tmp.path().join("kinno.state");
    for &key in Key::ALL{
        if key==Key::PersonalRating{
            // A selection is bound to the authenticated identity. Use a
            // synthetic isolated account so no live provider is required.
            assert!(store.edit(|d|key.set(d,Some("simkl"))).is_err());
            store.edit(|d|{
                d.active_mut().tracking=serde_json::from_value(serde_json::json!({
                    "accounts":{"simkl":{"login":{
                      "subject":"synthetic-setting-contract","access":"unused-local-fixture",
                      "fixture":"http://127.0.0.1:1"
                    }}}
                })).unwrap();
                Ok(())
            }).unwrap()
        }
        let spec=key.spec();
        let value=match spec.kind{
            Kind::Switch=>(spec.default!="true").to_string(),
            Kind::Swatches(_)=>"#AF3A521A".into(),
            Kind::Pick(choices)=>choices.iter().find(|v|v.0!=spec.default).unwrap().0.to_string(),
            Kind::Language(_)=>"ka".into(),
            Kind::Number(lo,hi,_,_)=>if spec.default==lo.to_string(){hi}else{lo}.to_string(),
            Kind::Checks(values)=>serde_json::to_string(&[values[0].0]).unwrap(),
            Kind::Providers=>r#"["One","Two"]"#.into(),
            Kind::Pattern=>"(?i)1080p".into(),
        };
        // Real Windows sharing violation. A failed change must never be
        // published in memory, to a new reader, or to the other viewer.
        let before=fs::read(&file).unwrap();
        let lock=fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert!(store.edit(|d|key.set(d,Some(&value))).is_err(), "{key:?}");
        assert_eq!(fs::read(&file).unwrap(),before);
        assert_eq!(key.value(store.data()),spec.default);
        assert_eq!(key.value(Store::open(tmp.path()).unwrap().data()),spec.default);
        drop(lock);
        store.edit(|d|key.set(d,Some(&value))).unwrap();
        let mut next=Store::open(tmp.path()).unwrap();
        assert_eq!(key.value(next.data()),value,"{}",spec.title);
        next.edit(|d|d.switch(2)).unwrap();
        assert_eq!(key.value(next.data()),if key.device(){&value}else{spec.default},"{}",spec.title);
        next.edit(|d|d.switch(1)).unwrap();
        assert_eq!(key.value(next.data()),value);
        let before=fs::read(&file).unwrap();
        let lock=fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert!(next.edit(|d|key.set(d,None)).is_err(), "{key:?}");
        assert_eq!(key.value(next.data()),value);
        assert_eq!(fs::read(&file).unwrap(),before);
        drop(lock);
        next.edit(|d|key.set(d,None)).unwrap();
        store=Store::open(tmp.path()).unwrap();
        assert_eq!(key.value(store.data()),spec.default);
        assert!(key.saved(store.data()).is_none());
        println!("{key:?} passed locked edit, retry, reopen, scope, locked reset, retry and reopen");
        assert_eq!(store.data().active().settings.get("unknown").unwrap(),"future");
    }
}

#[test]
fn chapter_controls_migrate_once_without_reactivating_old_defaults(){
    use kinno_windows::{model::Data,mpv::chapters::{Kind,Policy},storage::{Legacy,Properties}};
    let legacy=Legacy::from([
        ("nuvio_profiles".into(), Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#.into())])),
        ("nuvio_player_settings".into(), Properties::from([
            ("chapter_title_enabled_1".into(),"false".into()),
            ("android_exo_chapters_enabled_1".into(),"false".into()),
            ("skip_intro_enabled_1".into(),"false".into()),
            ("auto_skip_movie_credits_1".into(),"true".into()),
            ("auto_skip_movie_credits_2".into(),"true".into()),
            ("auto_skip_segment_types_2".into(),r#"["recap","intro","unknown"]"#.into())
        ]))]);
    let mut d=Data::from_legacy(legacy.clone()).unwrap();
    assert_eq!(d.legacy,legacy);
    let p=Policy::from(&d.active().settings);
    assert!(!p.enabled&&!p.show_title&&!p.show_chapters);
    assert_eq!(p.auto,[Kind::MovieCredits].into());
    assert!(!Key::AutoSkip.available(&d));
    assert!(!Key::ChapterTitle.available(&d));
    for key in [Key::AutoSkip,Key::Skip,Key::Chapters,Key::ChapterTitle]{key.set(&mut d,None).unwrap()}
    d.switch(2).unwrap();
    assert_eq!(Policy::from(&d.active().settings).auto,[Kind::Intro,Kind::Recap].into());
    assert!(Key::AutoSkip.value(&d).contains("unknown"));
    d.switch(1).unwrap();
    let root=tempfile::tempdir().unwrap();
    let mut store=Store::open(root.path()).unwrap();
    store.edit(|destination|{*destination=d;Ok(())}).unwrap();
    drop(store);
    let store=Store::open(root.path()).unwrap();
    assert_eq!(Policy::from(&store.data().active().settings),Policy::default());
    assert_eq!(store.data().legacy,legacy);
}

#[test]
fn title_ratings_and_custom_poster_scope_survive_migration(){
    use kinno_windows::{model::Data, storage::{Legacy,Properties},integrations::{ratings,posters}};
    let mut prefs=Properties::from([
        ("mdblist_enabled_1".into(),"true".into()),
        ("mdblist_show_on_hero_1".into(),"true".into()),
        ("mdblist_api_key_1".into(),"synthetic-review".into()),
    ]);
    let toggles=[Key::ScoreImdb,Key::ScoreTmdb,Key::ScoreCritics,Key::ScoreMeta,Key::ScoreTrakt,Key::ScoreLetterboxd,Key::ScoreAudience,Key::ScoreAnime];
    for name in ratings::SOURCES{prefs.insert(format!("mdblist_use_{name}_1"),"false".into());}
    let legacy=Legacy::from([
        ("nuvio_profiles".into(),Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#.into())])),
        ("nuvio_mdblist_settings".into(),prefs),
        ("nuvio_custom_poster_url".into(),Properties::from([
            ("custom_poster_url_pattern_1".into(),"https://poster.invalid/{imdb_id}".into()),
            ("custom_poster_enabled_screens_1".into(),r#"["home","details","future"]"#.into()),
            ("custom_poster_enabled_screens_2".into(),"[]".into()),
        ]))
    ]);
    let mut d=Data::from_legacy(legacy.clone()).unwrap();
    assert_eq!(d.legacy,legacy);
    assert!(Key::Ratings.on(&d)&&Key::HeroRatings.on(&d));
    for k in toggles{assert!(k.available(&d)&&!k.on(&d))}
    assert!(Key::PosterScreens.value(&d).contains("future"));
    assert!(posters::enabled(d.active(),"home"));
    assert!(!posters::enabled(d.active(),"library"));
    d.switch(2).unwrap();
    assert!(!Key::Ratings.available(&d)&&!Key::PosterScreens.available(&d));
    assert!(posters::SCREENS.into_iter().all(|s|posters::enabled(d.active(),s)));
    d.switch(1).unwrap();
    for k in toggles{k.set(&mut d,None).unwrap();assert!(k.on(&d));}
    Key::PosterScreens.set(&mut d,Some("[]")).unwrap();
    assert!(posters::SCREENS.into_iter().all(|s|!posters::enabled(d.active(),s)));
    Key::PosterScreens.set(&mut d,None).unwrap();
    assert!(posters::SCREENS.into_iter().all(|s|posters::enabled(d.active(),s)));
    Key::Ratings.set(&mut d,None).unwrap();
    assert!(!Key::HeroRatings.available(&d));
    assert_eq!(d.legacy,legacy);
}

#[test]
fn discord_keeps_old_preference_private_until_local_consent(){
    use kinno_windows::{model::Data, storage::{Legacy,Properties}};
    for old in ["true","false","unrecognized"]{
        let legacy=Legacy::from([("nuvio_discord_rich_presence".into(),Properties::from([("enabled".into(),old.into())]))]);
        let mut d=Data::from_legacy(legacy.clone()).unwrap();
        assert!(!Key::Activity.on(&d));
        assert!(Key::Activity.device());
        Key::Activity.set(&mut d,Some("true")).unwrap();
        assert!(Key::Activity.on(&d));
        d.add("Second").unwrap();
        assert!(Key::Activity.on(&d));
        Key::Activity.set(&mut d,None).unwrap();
        assert!(!Key::Activity.on(&d));
        assert_eq!(d.legacy,legacy);
    }
}

#[test]
fn stream_badge_choices_survive_upgrade_and_reset(){
    use kinno_windows::{model::Data, storage::{Legacy,Properties},integrations::badges};
    let legacy=Legacy::from([
        ("nuvio_profiles".into(),Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#.into())])),
        ("nuvio_stream_badge_settings".into(),Properties::from([
            ("show_file_size_badges_1".into(),"false".into()),
            ("show_addon_logo_1".into(),"true".into()),
            ("show_badges_in_player_1".into(),"true".into()),
            ("stream_badge_placement_1".into(),"TOP".into()),
            ("stream_background_mode_1".into(),"cinematic".into()),
            ("player_badge_source_1".into(),"https://example.invalid/private".into()),
            ("stream_badge_rules_1".into(),r#"{"imports":[{"sourceUrl":"https://example.invalid/private","filters":[{"name":"Film","pattern":"film"}]}],"future":"preserve"}"#.into())
        ])),
    ]);
    let mut d=Data::from_legacy(legacy.clone()).unwrap();
    let prefs=badges::Settings::read(d.active());
    assert!(!prefs.size&&prefs.logo&&prefs.player&&prefs.top&&prefs.cinematic);
    assert_eq!(prefs.player_source,Some(0));
    assert!(Key::BadgePlayer.available(&d)&&Key::BadgePosition.available(&d));
    d.active_slot=2;
    let other=badges::Settings::read(d.active());
    assert!(other.size&&!other.logo&&!other.player&&!other.top&&!other.cinematic);
    assert!(!Key::BadgePlayer.available(&d));
    d.active_slot=1;
    for k in [Key::BadgePlayer,Key::BadgeLogo,Key::BadgePosition,Key::BadgeSize,Key::SourceBackdrop]{
        k.set(&mut d,None).unwrap();
    }
    let after=badges::Settings::read(d.active());
    assert!(after.size&&!after.logo&&!after.player&&!after.top&&!after.cinematic);
    assert_eq!(after.player_source,Some(0));
    badges::remove(d.active_mut(),0).unwrap();
    assert!(!Key::BadgePlayer.available(&d));
    assert_eq!(d.legacy,legacy);
}

#[test]
fn release_filters_and_guide_are_profile_scoped_on_import(){
    use kinno_windows::{model::Data, storage::{Legacy,Properties},selection};
    let legacy=Legacy::from([
        ("nuvio_profiles".into(),Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#.into())])),
        ("nuvio_player_settings".into(),Properties::from([
            ("show_parental_guide_1".into(),"false".into()),
            ("stream_auto_play_selected_plugins_1".into(),r#"["old-id"]"#.into()),
            ("stream_auto_play_reuse_binge_group_1".into(),"true".into()),
            ("stream_auto_play_mode_1".into(),"FIRST_STREAM".into()),
            ("stream_auto_play_next_episode_enabled_1".into(),"true".into())
        ])),
    ]);
    let mut d=Data::from_legacy(legacy.clone()).unwrap();
    assert!(!Key::Guide.on(&d));
    assert!(Key::ReuseGroup.on(&d)&&Key::ReuseGroup.available(&d));
    assert!(Key::PluginList.available(&d)&&!Key::NextFallback.available(&d));
    assert!(selection::selected_plugins(&d).unwrap().contains("old-id"));
    Key::Scope.set(&mut d,Some("INSTALLED_ADDONS_ONLY")).unwrap();
    assert!(!Key::PluginList.available(&d));
    Key::Selection.set(&mut d,None).unwrap();
    assert!(Key::NextFallback.available(&d));
    Key::SameGroup.set(&mut d,Some("false")).unwrap();
    assert!(!Key::ReuseGroup.available(&d)&&!Key::NextFallback.available(&d));
    d.active_slot=2;
    assert!(Key::Guide.on(&d)&&!Key::ReuseGroup.on(&d));
    assert!(selection::selected_plugins(&d).unwrap().is_empty());
    assert!(!Key::NextFallback.available(&d)&&!Key::PluginList.available(&d));
    d.active_slot=1;
    assert!(!Key::Guide.on(&d)&&Key::ReuseGroup.on(&d));
    assert!(selection::selected_plugins(&d).unwrap().contains("old-id"));
    for k in [Key::Guide,Key::ReuseGroup,Key::PluginList,Key::SameGroup,Key::Scope,Key::Next]{
        k.set(&mut d,None).unwrap();
    }
    assert!(Key::Guide.on(&d)&&!Key::ReuseGroup.on(&d));
    assert!(selection::selected_plugins(&d).unwrap().is_empty());
    assert_eq!(d.legacy,legacy);
    for &(_,pattern) in selection::RULE_PRESETS{
        Key::Rule.validate(pattern).unwrap();
        Key::Rule.set(&mut d,Some(pattern)).unwrap();
        assert_eq!(Key::Rule.value(&d),pattern);
    }
    assert!(Key::Rule.set(&mut d,Some("[")).is_err());
}


#[test]
fn comments_migrate_per_viewer_and_stay_inert_without_trakt(){
    use kinno_windows::{model::Data, storage::{Legacy,Properties}, integrations::comments};
    let legacy=Legacy::from([
        ("nuvio_profiles".into(),Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#.into())])),
        ("nuvio_trakt_comments".into(),Properties::from([
            ("trakt_comments_enabled_1".into(),"false".into()),
            ("trakt_comments_enabled_2".into(),"true".into()),
            ("future".into(),"retained".into())
        ])),
    ]);
    let mut d=Data::from_legacy(legacy.clone()).unwrap();
    assert_eq!(Key::Comments.spec().id,comments::ENABLED);
    assert!(!Key::Comments.available(&d)&&!Key::Comments.on(&d));
    assert!(!comments::enabled(d.active()));
    d.switch(2).unwrap();
    assert!(Key::Comments.on(&d)&&!Key::Comments.available(&d)&&!comments::enabled(d.active()));
    d.switch(1).unwrap();
    assert!(!Key::Comments.on(&d));
    Key::Comments.set(&mut d,None).unwrap();
    assert!(Key::Comments.on(&d)&&!comments::enabled(d.active()));
    assert_eq!(d.legacy,legacy);
}

