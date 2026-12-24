//! Synthetic filter effects, without a resolver, media session or provider request.
use kinno_windows::{
    integrations::{
        self,
        debrid::{
            self as svc, Provider,
            filters::{
                self,
                Direction::*,
                Edit,
                Key::{self, *},
                Mode::{self, *},
            },
        },
    },
    model::{Profile, Source},
    storage::{Legacy, Store},
};
use serde_json::{Value, json};

fn account(pr: Provider) -> Profile {
    let mut p = Profile::new(1, "Filters");
    p.settings
        .insert(pr.key().into(), "isolated-synthetic".into());
    p.settings.insert(svc::ENABLED.into(), "true".into());
    p.settings
        .insert(svc::NAME.into(), "{stream.releaseGroup}".into());
    p
}
fn candidate(i: usize, provider: Provider, file: &str, bytes: u64, parsed: Value) -> Source {
    let wire = json!({"clientResolve":{"type":"debrid","isCached":true,"service":provider.id(),
            "infoHash":format!("{:040x}",i+1),"fileIdx":0,"filename":file,
            "stream":{"raw":{"size":bytes,"filename":file,"parsed":parsed}}}});
    Source {
        debrid: Some(svc::Candidate::parse(&wire).unwrap()),
        provider: "addon-synthetic".into(),
        name: "original".into(),
        ..Default::default()
    }
}
// Same six rows supplied to the Windows app by integrations/debrid_filters.py.
fn sample(pr: Provider) -> Vec<Source> {
    [
        (
            "Amber",
            1080,
            "WEB-DL",
            3,
            vec!["SDR"],
            "AAC",
            "2.0",
            "AVC",
            vec!["en", "fr"],
        ),
        (
            "Birch",
            2160,
            "BluRay REMUX",
            15,
            vec!["DV", "HDR10+"],
            "Atmos",
            "7.1",
            "HEVC",
            vec!["de"],
        ),
        (
            "Cedar",
            720,
            "WEBRip",
            1,
            vec!["SDR"],
            "OPUS",
            "2.0",
            "AV1",
            vec!["ja"],
        ),
        (
            "Dawn",
            2160,
            "WEB-DL",
            6,
            vec!["HDR10"],
            "DD+",
            "5.1",
            "HEVC",
            vec!["en"],
        ),
        (
            "Elm",
            1080,
            "BluRay",
            5,
            vec!["DV"],
            "TrueHD",
            "5.1",
            "AVC",
            vec!["fr"],
        ),
        (
            "Flint",
            720,
            "BluRay",
            2,
            vec!["SDR"],
            "FLAC",
            "2.0",
            "AV1",
            vec!["en"],
        ),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(i, (group, res, quality, gb, hdr, audio, ch, codec, langs))| {
            let name = format!("Generated.{res}p.{quality}.{codec}-{group}.mkv");
            candidate(
                i,
                pr,
                &name,
                gb * 1_000_000_000,
                json!({"parsed_title":"Generated","group":group,
        "resolution":format!("{res}p"),"quality":quality,"hdr":hdr,"audio":[audio],"channels":[ch],
        "codec":codec,"languages":langs}),
            )
        },
    )
    .collect()
}
fn returned(p: &Profile) -> String {
    let mut rows = sample(svc::Settings::from_profile(p).provider.unwrap());
    svc::prepare(p, &mut rows);
    rows.iter()
        .map(|s| s.name.chars().next().unwrap())
        .collect()
}
fn edit(p: &mut Profile, e: Edit) -> filters::Undo {
    filters::apply(p, e).unwrap()
}
fn values(k: Key, mode: Mode, tags: &[&str]) -> Edit {
    Edit::Values(k, mode, tags.iter().map(|s| (*s).into()).collect())
}
#[test]
fn both_providers_apply_limits_after_sort_and_count_only_retained_rows() {
    for provider in Provider::ALL {
        let mut p = account(provider);
        assert_eq!(returned(&p), "ABCDEF");
        for (change, expected) in [
            (Edit::PerResolution(1), "ABC"),
            (Edit::PerQuality(1), "ABCE"),
            (Edit::Size { min: 2, max: 5 }, "AEF"),
            (Edit::Order(vec![(Resolution, Desc), (Size, Asc)]), "DBAECF"),
            (values(Encode, Require, &["HEVC"]), "BD"),
            (values(Language, Exclude, &["FR"]), "ABCDF"),
            (values(Group, Require, &[" elm ", "ELM"]), "E"),
            (values(Group, Exclude, &["elm", "Amber"]), "BCDF"),
        ] {
            let undo = edit(&mut p, change);
            assert_eq!(returned(&p), expected);
            undo.restore(&mut p).unwrap();
            assert_eq!(returned(&p), "ABCDEF");
        }
        edit(&mut p, Edit::Order(vec![(Size, Asc)]));
        edit(&mut p, Edit::PerResolution(1));
        edit(&mut p, Edit::PerQuality(1));
        // Cedar blocks Flint by resolution, Amber blocks Dawn by quality.
        // Neither discarded row uses another bucket.
        assert_eq!(returned(&p), "CAB");
        svc::set_filter(&mut p, svc::MAX_RESULTS, "2").unwrap();
        assert_eq!(returned(&p), "CA");
        let mut rows = sample(provider);
        let playable = Source {
            uri: "file:///synthetic".into(),
            ..Default::default()
        };
        rows.push(playable.clone());
        svc::prepare(&p, &mut rows);
        assert_eq!(rows.len(), 3);
        assert!(rows.last() == Some(&playable));
    }
}

#[test]
fn every_sort_key_honors_direction_and_preserves_ties() {
    let mut p = account(Provider::Torbox);
    edit(&mut p, values(Language, Prefer, &["FR"]));
    for (key, desc, asc) in [
        (Resolution, "BDAECF", "CFAEBD"),
        (Quality, "BEFADC", "CADEFB"),
        (Visual, "BEDACF", "ACFDEB"),
        (Audio, "BDECFA", "AFCEDB"),
        (Channel, "BDEACF", "ACFDEB"),
        (Encode, "CFBDAE", "AEBDCF"),
        (Language, "AEBCDF", "BCDFAE"),
        (Size, "BDEAFC", "CFAEDB"),
        (Group, "FEDCBA", "ABCDEF"),
    ] {
        for (direction, expected) in [(Desc, desc), (Asc, asc)] {
            edit(&mut p, Edit::Order(vec![(key, direction)]));
            assert_eq!(returned(&p), expected, "{key:?} {direction:?}");
        }
    }
    edit(&mut p, Edit::Order(filters::best_order()));
    assert_eq!(returned(&p), "BDEAFC");
    edit(&mut p, Edit::Order(vec![]));
    assert_eq!(returned(&p), "ABCDEF");
}

#[test]
fn category_require_exclude_prefer_and_independent_clear() {
    for (key, tag, matched) in [
        (Resolution, "P720", "CF"),
        (Quality, "BLURAY", "EF"),
        (Visual, "DV", "BE"),
        (Audio, "OPUS", "C"),
        (Channel, "CH_5_1", "DE"),
        (Encode, "HEVC", "BD"),
        (Language, "JA", "C"),
    ] {
        let mut p = account(Provider::Torbox);
        let others = "ABCDEF"
            .chars()
            .filter(|&c| !matched.contains(c))
            .collect::<String>();
        for (mode, expected) in [(Require, matched), (Exclude, &others)] {
            edit(&mut p, values(key, mode, &[tag]));
            assert_eq!(returned(&p), expected, "{key:?} {mode:?}");
            edit(&mut p, values(key, mode, &[]));
            assert_eq!(returned(&p), "ABCDEF")
        }
        let defaults = filters::read(&p).values(key, Prefer).to_owned();
        edit(&mut p, values(key, Prefer, &[tag]));
        assert_eq!(returned(&p), "ABCDEF");
        edit(&mut p, Edit::Order(vec![(key, Desc)]));
        assert_eq!(returned(&p), format!("{matched}{others}"));
        edit(&mut p, values(key, Prefer, &[]));
        assert_eq!(filters::read(&p).values(key, Prefer), defaults);
    }
    let mut p = account(Provider::Torbox);
    edit(&mut p, values(Encode, Require, &["HEVC", "AVC"]));
    edit(&mut p, values(Visual, Require, &["HDR10", "DV_ONLY"]));
    assert_eq!(returned(&p), "BDE");
    edit(&mut p, values(Language, Exclude, &["EN", "FR"]));
    assert_eq!(returned(&p), "B");
    edit(&mut p, values(Visual, Exclude, &["HDR_DV"]));
    assert_eq!(returned(&p), "");
}

#[test]
fn metadata_aliases_title_ambiguity_and_group_spelling() {
    let mut p = account(Provider::Torbox);
    p.settings.insert(svc::DESCRIPTION.into(),"{stream.resolution} {stream.quality} {stream.audioTags} {stream.audioChannels} {stream.languages}".into());
    let file = "The.French.Dispatch.2160p.WEB-Rip.DDP5.1.English.mkv";
    let mut rows = vec![
        candidate(
            1,
            Provider::Torbox,
            file,
            0,
            json!({"parsed_title":"The French Dispatch","group":"Foo_bar","resolution":"2K"}),
        ),
        candidate(
            2,
            Provider::Torbox,
            file,
            0,
            json!({"parsedTitle":"The French Dispatch","group":"ABC","resolution":"SD","languages":["KO"]}),
        ),
        candidate(
            3,
            Provider::Torbox,
            "The.French.Dispatch.HC-HD-Rip.6ch.ITA.mkv",
            0,
            json!({"parsed_title":"The French Dispatch","group":"CH_2_0","resolution":"720p"}),
        ),
    ];
    edit(&mut p, values(Language, Exclude, &["FR"]));
    edit(&mut p, Edit::Size { min: 20, max: 30 });
    svc::prepare(&p, &mut rows);
    assert_eq!(rows.len(), 3, "unknown file sizes pass");
    assert_eq!(rows[0].name, "Foo_bar");
    assert_eq!(rows[0].detail, "1440p WEBRip DD+ 5.1 EN");
    assert_eq!(rows[1].detail, "480p WEBRip DD+ 5.1 KO");
    assert_eq!(rows[2].name, "CH_2_0");
    assert!(rows[2].detail.contains("HC HD-Rip") && rows[2].detail.ends_with("5.1 IT"));
    let mut rows = vec![
        candidate(
            1,
            Provider::Torbox,
            "The.French.Dispatch.1080p.mkv",
            0,
            json!({"parsed_title":"The French Dispatch"}),
        ),
        candidate(
            2,
            Provider::Torbox,
            "The.French.Dispatch.French.mkv",
            0,
            json!({"parsed_title":"The French Dispatch"}),
        ),
        candidate(
            3,
            Provider::Torbox,
            "The.French.Dispatch.French.mkv",
            0,
            json!({"parsed_title":"The French Dispatch","languages":["en"]}),
        ),
    ];
    edit(&mut p, values(Language, Require, &["FR"]));
    edit(&mut p, values(Language, Exclude, &[]));
    svc::prepare(&p, &mut rows);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].detail, "FR")
}
#[test]
fn preview_matches_rendered_labels_and_reset_can_be_reversed() {
    for pr in Provider::ALL {
        let mut p = account(pr);
        let name = "{stream.resolution} {service.shortName} {stream.releaseGroup}";
        let detail = "{stream.quality} {stream.encode} {stream.audioTags} {stream.audioChannels}\n{stream.languages::join(' | ')}";
        let want_name = svc::preview(&p, svc::NAME, name).unwrap();
        let want_detail = svc::preview(&p, svc::DESCRIPTION, detail).unwrap();
        assert_eq!(want_detail, "WEB-DL HEVC DD+ 5.1\nEN | IT");
        p.settings.insert(svc::NAME.into(), name.into());
        p.settings.insert(svc::DESCRIPTION.into(), detail.into());
        edit(&mut p, Edit::PerResolution(1));
        let before = p.settings.clone();
        let row = candidate(
            1,
            pr,
            "Sample.S01E03.1080p.WEB-DL.HDR.DDP5.1.HEVC-Demo.mkv",
            2147483648,
            json!({"group":"Demo","languages":["eng","ita"]}),
        );
        let mut list = vec![row.clone()];
        svc::prepare(&p, &mut list);
        assert_eq!((&list[0].name, &list[0].detail), (&want_name, &want_detail));
        let undo = edit(&mut p, Edit::ResetTemplates);
        assert!(!p.settings.contains_key(svc::NAME) && !p.settings.contains_key(svc::DESCRIPTION));
        assert_eq!(filters::read(&p).max_per_resolution, 1);
        let mut list = vec![row];
        svc::prepare(&p, &mut list);
        assert_ne!(list[0].name, want_name);
        assert!(list[0].detail.is_empty());
        assert!(!edit(&mut p, Edit::ResetTemplates).changed());
        undo.restore(&mut p).unwrap();
        assert_eq!(p.settings, before);
    }
}

#[test]
fn migration_keeps_opaque_values_nested_sort_metadata_and_precise_undo() {
    let raw = r#" {
        "sortCriteria":[{"key":"FUTURE","version":4},{ "key":"QUALITY","direction":"FUTURE" },{"extra":"retained"}],
        "customObject":{"more":["unchanged",2]}, "preferredResolutions":["P720","NEXT","P2160"],
        "requiredReleaseGroups":["   Amber  ","Birch","Cedar","Dawn","Elm","Flint"],
        "maxResults":51,"sizeMinGb":1
    } "#;
    let mut legacy = Legacy::new();
    let props = legacy.entry("nuvio_debrid_settings".into()).or_default();
    props.insert(format!("{}_1", svc::PREFERENCES), raw.into());
    props.insert(
        format!("{}_2", svc::PREFERENCES),
        r#"{"maxPerResolution":2}"#.into(),
    );
    props.insert(format!("{}_1", svc::DESCRIPTION), "{stream.quality}".into());
    let mut p = account(Provider::Torbox);
    integrations::migrate(&mut p, &legacy).unwrap();
    let mut other = Profile::new(2, "Other");
    integrations::migrate(&mut other, &legacy).unwrap();
    assert_eq!(filters::read(&other).max_per_resolution, 2);
    assert!(!other.settings.contains_key(svc::DESCRIPTION));
    let s = filters::read(&p);
    assert!(s.has_unknown && !s.invalid);
    assert_eq!(s.order, vec![(Resolution, Desc)]);
    assert_eq!(s.values(Resolution, Prefer), ["P720", "P2160"]);
    assert_eq!(returned(&p), "CFBDAE");
    assert!(!edit(&mut p, Edit::Order(s.order)).changed());
    assert_eq!(p.settings[svc::PREFERENCES], raw);
    let undo = edit(&mut p, Edit::Order(vec![(Resolution, Asc)]));
    assert_eq!(returned(&p), "AEBDCF");
    let undo_values = edit(&mut p, values(Resolution, Prefer, &["P1080", "P2160"]));
    let doc: Value = serde_json::from_str(&p.settings[svc::PREFERENCES]).unwrap();
    assert_eq!(doc["customObject"], json!({"more":["unchanged",2]}));
    assert_eq!(
        doc["sortCriteria"],
        json!([
        {"key":"RESOLUTION","direction":"ASC","extra":"retained"},
        {"key":"FUTURE","version":4},{"key":"QUALITY","direction":"FUTURE"}])
    );
    assert_eq!(
        doc["preferredResolutions"],
        json!(["P1080", "P2160", "NEXT"])
    );
    assert!(undo.restore(&mut p).is_err());
    undo_values.restore(&mut p).unwrap();
    undo.restore(&mut p).unwrap();
    assert_eq!(p.settings[svc::PREFERENCES], raw);
    assert_eq!(returned(&p), "CFBDAE");
}

#[test]
fn scoped_legacy_basic_keys_coexist_with_detailed_filters() {
    let mut p = account(Provider::Torbox);
    p.settings.insert(svc::MINIMUM.into(), "P1080".into());
    p.settings.insert(svc::SORT.into(), "SIZE_ASC".into());
    assert_eq!(returned(&p), "AEDB");
    edit(&mut p, Edit::PerQuality(1));
    assert_eq!(returned(&p), "AEB");
    edit(&mut p, values(Audio, Exclude, &["AAC"]));
    svc::set_filter(&mut p, svc::MINIMUM, "ANY").unwrap();
    assert_eq!(returned(&p), "CFDB");
    svc::set_filter(&mut p, svc::CODEC, "HEVC").unwrap();
    assert_eq!(returned(&p), "DB");
    let state = filters::read(&p);
    assert_eq!(state.basic(svc::CODEC), Some("HEVC"));
    assert_eq!(state.basic(svc::MINIMUM), Some("ANY"));
    assert_eq!(state.basic(svc::SORT), Some("SIZE_ASC"));
    assert_eq!(state.values(Audio, Exclude), ["AAC"]);
    edit(&mut p, values(Encode, Require, &["HEVC", "AVC"]));
    assert_eq!(filters::read(&p).basic(svc::CODEC), None);
    svc::set_filter(&mut p, svc::DV, "EXCLUDE").unwrap();
    svc::set_filter(&mut p, svc::HDR, "EXCLUDE").unwrap();
    svc::set_filter(&mut p, svc::DV, "ANY").unwrap();
    let state = filters::read(&p);
    assert_eq!(state.basic(svc::DV), Some("ANY"));
    assert_eq!(state.basic(svc::HDR), Some("EXCLUDE"));
    assert_eq!(returned(&p), "E");
    assert_eq!(state.max_per_quality, 1);
}

#[test]
fn reject_invalid_edits_before_mutation_and_skip_noop_defaults() {
    let mut p = account(Provider::Torbox);
    p.fetched
        .insert("temporary".into(), sample(Provider::Torbox));
    let before = p.clone();
    for change in [
        Edit::Order(vec![]),
        Edit::PerResolution(0),
        Edit::PerQuality(0),
        Edit::Size { min: 0, max: 0 },
        values(Language, Prefer, &[]),
        values(Visual, Prefer, &[]),
        Edit::Recover,
    ] {
        assert!(!edit(&mut p, change).changed());
    }
    for change in [
        Edit::Order(vec![(Audio, Asc), (Audio, Desc)]),
        Edit::PerResolution(filters::MAX_LIMIT + 1),
        Edit::PerQuality(u32::MAX),
        Edit::Size { min: 5, max: 4 },
        Edit::Size {
            min: 0,
            max: filters::MAX_GB + 1,
        },
        values(Channel, Require, &["NEXT"]),
        values(Group, Prefer, &["Amber"]),
        values(Size, Exclude, &["2"]),
        values(Group, Require, &["valid", ""]),
        values(Group, Require, &["https://invalid.example"]),
        values(Group, Require, &["isolated-synthetic"]),
        values(Group, Exclude, &["bad\nrow"]),
        values(Group, Require, &[&"a".repeat(65)]),
        values(Group, Require, &vec!["row"; 257]),
    ] {
        assert!(filters::apply(&mut p, change).is_err());
    }
    assert!(svc::set_filter(&mut p, svc::MAX_RESULTS, "101").is_err());
    assert!(p == before);
    assert!(p.fetched.contains_key("temporary"));
    edit(&mut p, Edit::PerQuality(filters::MAX_LIMIT));
    edit(
        &mut p,
        Edit::Size {
            min: filters::MAX_GB,
            max: 0,
        },
    );
    assert!(p.fetched.is_empty());
    assert_eq!(returned(&p), "");
    edit(
        &mut p,
        Edit::Size {
            min: 0,
            max: filters::MAX_GB,
        },
    );
    assert_eq!(returned(&p), "ABCDEF");
}
#[test]
fn explicit_recovery_preserves_other_valid_entries_and_is_reversible() {
    for broken in [
        "{",
        "null",
        "[]",
        r#"{"maxPerQuality":"bad","opaque":17,
        "requiredEncodes":["HEVC",false],"sizeMinGb":8,"sizeMaxGb":2,
        "sortCriteria":[null,{"key":"SIZE","direction":"ASC"}]}"#,
    ] {
        let mut p = account(Provider::Torbox);
        p.settings.insert(svc::PREFERENCES.into(), broken.into());
        let before = p.settings.clone();
        assert!(filters::read(&p).invalid);
        assert!(svc::set_filter(&mut p, svc::SORT, "DEFAULT").is_err());
        assert!(filters::apply(&mut p, Edit::PerResolution(3)).is_err());
        assert_eq!(p.settings, before);
        let undo = edit(&mut p, Edit::Recover);
        assert!(undo.changed() && !filters::read(&p).invalid);
        if broken.contains("opaque") {
            assert_eq!(returned(&p), "DB");
            let doc: Value = serde_json::from_str(&p.settings[svc::PREFERENCES]).unwrap();
            assert_eq!(doc["opaque"], 17);
        } else {
            assert_eq!(returned(&p), "ABCDEF");
        }
        undo.restore(&mut p).unwrap();
        assert_eq!(p.settings, before);
    }
}

#[test]
fn stale_undo_fails_for_another_viewer_connection_and_locked_profile() {
    let mut p = account(Provider::Torbox);
    let undo = edit(&mut p, Edit::PerQuality(1));
    let mut foreign = p.clone();
    foreign.slot = 2;
    assert!(undo.restore(&mut foreign).is_err());
    let mut other = account(Provider::Torbox);
    other.settings = p.settings.clone();
    assert!(undo.restore(&mut other).is_err());
    p.locked = true;
    assert_eq!(filters::read(&p).max_per_quality, 0);
    assert!(filters::apply(&mut p, Edit::ResetTemplates).is_err());
    assert!(undo.restore(&mut p).is_err());
    p.locked = false;
    let mut changed = p.clone();
    changed
        .settings
        .insert(Provider::Premiumize.key().into(), "new-synthetic".into());
    assert!(undo.restore(&mut changed).is_err());
    svc::disconnect(&mut p, Provider::Torbox).unwrap();
    assert!(undo.restore(&mut p).is_err());
}
#[test]
fn denied_save_does_not_publish_changes_and_reopened_store_disallows_old_undo() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Store::open(tmp.path()).unwrap();
    let undo = store
        .edit(|d| filters::apply(d.active_mut(), Edit::PerResolution(1)))
        .unwrap();
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(tmp.path().join("kinno.state"))
        .unwrap();
    let original = store.data().active().settings.clone();
    let no_change = store
        .edit(|d| filters::apply(d.active_mut(), Edit::PerResolution(1)))
        .unwrap();
    assert!(!no_change.changed());
    assert!(
        store
            .edit(|d| filters::apply(d.active_mut(), Edit::PerResolution(2)))
            .is_err()
    );
    assert!(store.edit(|d| undo.restore(d.active_mut())).is_err());
    assert_eq!(store.data().active().settings, original);
    drop(lock);
    assert_eq!(
        Store::open(tmp.path()).unwrap().data().active().settings,
        original
    );
    store.edit(|d| undo.restore(d.active_mut())).unwrap();
    assert_eq!(filters::read(store.data().active()).max_per_resolution, 0);
    let undo = store
        .edit(|d| filters::apply(d.active_mut(), Edit::PerResolution(2)))
        .unwrap();
    drop(store);
    let mut store = Store::open(tmp.path()).unwrap();
    assert_eq!(filters::read(store.data().active()).max_per_resolution, 2);
    assert!(store.edit(|d| undo.restore(d.active_mut())).is_err());
}

#[test]
fn filename_groups_and_opaque_extensions_survive_unrelated_changes() {
    let mut p = account(Provider::Torbox);
    p.settings.insert(
        svc::PREFERENCES.into(),
        r#"{"nextVersion":{"data":27}}"#.into(),
    );
    assert!(filters::read(&p).has_unknown);
    edit(&mut p, values(Group, Require, &["atlas_one.v2"]));
    let mut rows = [
        "Title.1080p.WEB-DL.mkv",
        "Title.1080p.WEB-DL-Atlas_One.v2.mkv",
        "Other.mkv",
    ]
    .iter()
    .enumerate()
    .map(|(i, name)| candidate(i, Provider::Torbox, name, 0, json!({})))
    .collect();
    svc::prepare(&p, &mut rows);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "Atlas_One.v2");
    let doc: Value = serde_json::from_str(&p.settings[svc::PREFERENCES]).unwrap();
    assert_eq!(doc["nextVersion"], json!({"data":27}));
}
