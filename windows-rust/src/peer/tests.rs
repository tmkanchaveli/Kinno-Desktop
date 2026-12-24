use super::*;
use serde_json::json;
use std::fs;

fn candidate() -> Candidate {
    Candidate::parse(&json!({"infoHash":"ab".repeat(20), "fileIdx":2})).unwrap()
}

#[test]
fn import_is_scoped_and_preserves_raw_choices() {
    let old = Legacy::from([(
        "torrent_settings".into(),
        Properties::from([
            ("enable_upload_1".into(), "true".into()),
            ("p2p_enabled_1".into(), "true".into()),
            ("p2p_enabled_2".into(), "TRUE".into()),
            ("cache_size_1".into(), "GB_10".into()),
            ("cache_size_2".into(), "FUTURE".into()),
            ("torrent_profile_1".into(), "SOFT".into()),
            ("hide_torrent_stats".into(), "true".into()),
            ("other_1".into(), "unused".into()),
        ]),
    )]);
    let mut first = Properties::new();
    import(&old, 1, &mut first);
    assert_eq!(first.len(), 4);
    assert_eq!(
        Settings::from(&first),
        Settings {
            enabled: true,
            upload: true,
            hide_stats: false,
            cache: Cache::Gb10,
            profile: Profile::Soft
        }
    );
    set(&mut first, "enable_upload", Some("false")).unwrap();
    import(&old, 1, &mut first);
    assert!(!Settings::from(&first).upload);
    let mut second = Properties::new();
    import(&old, 2, &mut second);
    assert_eq!(second["cache_size"], "FUTURE");
    assert_eq!(Settings::from(&second), Settings::default());
    assert_eq!(second.len(), 2);
}

#[test]
fn validate_and_reset_only_the_requested_control() {
    let mut v = Properties::from([("other".into(), "preserve".into())]);
    let original = v.clone();
    for key in KEYS {
        assert!(set(&mut v, key, Some("invalid")).is_err());
        assert_eq!(v, original);
    }
    assert!(set(&mut v, "other", None).is_err());
    for key in &KEYS[..3] {
        set(&mut v, key, Some("true")).unwrap()
    }
    for mode in Profile::ALL {
        set(&mut v, "torrent_profile", Some(mode.key())).unwrap();
        assert_eq!(Settings::from(&v).profile, mode);
    }
    for (cache, gb) in Cache::ALL.into_iter().zip([0u64, 2, 5, 10]) {
        set(&mut v, "cache_size", Some(cache.key())).unwrap();
        assert_eq!(Settings::from(&v).cache.bytes(), gb << 30);
    }
    for key in KEYS {
        set(&mut v, key, None).unwrap()
    }
    assert_eq!(v, original);
    let settings = Settings::from(&v);
    assert!(!settings.enabled && !settings.upload && !settings.hide_stats);
    assert_eq!(
        (settings.profile, settings.cache),
        (Profile::Balanced, Cache::Gb2)
    );
}

#[test]
fn consent_binds_viewer_settings_and_explicit_upload() {
    let mut settings = Settings::default();
    assert!(Review::new(1, &settings, candidate()).is_err());
    settings.enabled = true;
    for bad in [0, 7, 255] {
        assert!(Review::new(bad, &settings, candidate()).is_err())
    }
    assert!(
        Review::new(1, &settings, candidate())
            .unwrap()
            .confirm(true)
            .is_err()
    );
    settings.upload = true;
    let review = || Review::new(1, &settings, candidate()).unwrap();
    assert!(review().confirm(false).is_err());
    assert!(review().confirm(true).unwrap().take(2, &settings).is_err());
    let changed = Settings {
        upload: false,
        ..settings
    };
    assert!(review().confirm(true).unwrap().take(1, &changed).is_err());
    assert!(review().confirm(true).unwrap().take(1, &settings).unwrap() == candidate());
}

#[test]
fn retain_only_unambiguous_torrent_identity() {
    let hash = "ab".repeat(20);
    let uri = format!(
        "magnet:?xt=urn%3Abtih%3A{}&tr=ignored&ws=ignored&dn=ignored",
        hash.to_uppercase()
    );
    let c =
        Candidate::parse(&json!({"infoHash":hash,"url":uri,"fileIdx":"2","sources":["ignored"]}))
            .unwrap();
    assert!(c == candidate());
    assert_eq!(c.magnet(), format!("magnet:?xt=urn:btih:{hash}"));
    let v2 = "ef".repeat(32);
    let b = Candidate::parse(&json!({"url":format!("torrent://{v2}/2")})).unwrap();
    assert_eq!(b.magnet(), format!("magnet:?xt=urn:btmh:1220{v2}"));
    assert_eq!(b.index, Some(2));
    for bad in [
        json!({"infoHash":"a".repeat(41)}),
        json!({"infoHash":"g".repeat(40)}),
        json!({"url":"magnet:?tr=ignored"}),
        json!({"infoHash":hash,"fileIdx":-1}),
        json!({"infoHash":hash,"fileIdx":2147483648u64}),
        json!({"infoHash":hash,"fileIdx":1,"url":format!("torrent://{hash}/2")}),
        json!({"infoHash":hash,"url":format!("torrent://{v2}/0")}),
        json!({"infoHash":hash,"clientResolve":{}}),
        json!({"infoHash":hash,"externalUrl":"https://invalid.example"}),
        json!({"infoHash":hash,"behaviorHints":{"filename":"..\\file"}}),
        json!({"infoHash":hash,"behaviorHints":{"proxyHeaders":{}}}),
        json!({"infoHash":hash,"url":format!("magnet:?xt=urn:btih:{v2}")}),
    ] {
        assert!(Candidate::parse(&bad).is_none())
    }
}

#[test]
fn viewer_identity_round_trip_and_invalid_scopes() {
    let owner = CacheOwner::new().unwrap();
    let saved = serde_json::to_vec(&owner).unwrap();
    let again: CacheOwner = serde_json::from_slice(&saved).unwrap();
    assert!(owner == again);
    assert!(scope(1, &owner).unwrap() == scope(1, &again).unwrap());
    assert!(scope(0, &owner).is_err());
    assert!(scope(7, &owner).is_err());
    assert!(serde_json::from_str::<CacheOwner>("[1,2]").is_err());
    let zero: CacheOwner = serde_json::from_value(json!(([0u8; 16]))).unwrap();
    assert!(scope(1, &zero).is_err());
    let fixture: CacheOwner = serde_json::from_value(json!(([1u8; 16]))).unwrap();
    assert_eq!(
        scope(6, &fixture).unwrap().folder(),
        format!("peer-v2-6-{}", "01".repeat(16))
    );
}

#[test]
fn slot_reuse_cannot_inherit_approval_or_adopt_prior_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let root = &crate::storage::checked_root(tmp.path()).unwrap();
    let previous = scope(3, &CacheOwner::new().unwrap()).unwrap();
    let replacement = scope(3, &CacheOwner::new().unwrap()).unwrap();
    assert_ne!(previous.folder(), replacement.folder());
    let settings = Settings {
        enabled: true,
        ..Default::default()
    };
    let grant = Review::new_for(previous, &settings, candidate())
        .unwrap()
        .confirm(false)
        .unwrap();
    assert!(grant.take_for(replacement, &settings).is_err());

    let legacy = root.join("peer-v1-3");
    fs::create_dir_all(legacy.join("cache")).unwrap();
    fs::create_dir(legacy.join("state")).unwrap();
    fs::write(legacy.join("owner"), b"Kinno Windows peer cache v1\n").unwrap();
    let unverified = legacy.join("cache").join("movie");
    fs::write(&unverified, b"legacy").unwrap();
    let lease = cache::Lease::open_for(root, previous, &|| Ok(())).unwrap();
    let old = lease.cache.join("movie");
    fs::write(&old, b"previous").unwrap();
    drop(lease);
    assert_eq!(
        cache_state_for(root, replacement).unwrap(),
        CacheState::default()
    );
    assert_eq!(clear_cache_for(root, replacement).unwrap(), 0);
    assert!(!root.join(replacement.folder()).exists());
    let new = cache::Lease::open_for(root, replacement, &|| Ok(())).unwrap();
    fs::write(new.cache.join("movie"), b"new").unwrap();
    assert!(cache_state_for(root, replacement).unwrap().busy);
    assert!(clear_cache_for(root, replacement).is_err());
    drop(new);
    assert_eq!(clear_cache_for(root, replacement).unwrap(), 3);
    assert_eq!(cache_state_for(root, previous).unwrap().bytes, 8);
    assert_eq!(fs::read(old).unwrap(), b"previous");
    assert_eq!(fs::read(unverified).unwrap(), b"legacy");
}

#[test]
fn swapped_viewer_markers_refuse_use_or_deletion() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let viewer = scope(1, &CacheOwner::new().unwrap()).unwrap();
    let other = scope(1, &CacheOwner::new().unwrap()).unwrap();
    let lease = cache::Lease::open_for(root, viewer, &|| Ok(())).unwrap();
    let payload = lease.cache.join("movie");
    fs::write(&payload, b"existing").unwrap();
    drop(lease);
    drop(cache::Lease::open_for(root, other, &|| Ok(())).unwrap());
    fs::copy(
        root.join(other.folder()).join("owner"),
        root.join(viewer.folder()).join("owner"),
    )
    .unwrap();
    assert!(cache_state_for(root, viewer).is_err());
    assert!(clear_cache_for(root, viewer).is_err());
    assert!(cache::Lease::open_for(root, viewer, &|| Ok(())).is_err());
    assert_eq!(fs::read(payload).unwrap(), b"existing");
}

#[test]
fn read_only_cache_entry_blocks_clear_before_any_file_is_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lease = cache::Lease::open(root, 1, &|| Ok(())).unwrap();
    let first = lease.cache.join("a.bin");
    let last = lease.cache.join("z.bin");
    fs::write(&first, b"first").unwrap();
    fs::write(&last, b"last").unwrap();
    drop(lease);
    let original = fs::metadata(&last).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&last, locked).unwrap();
    assert_eq!(cache_state(root, 1).unwrap().bytes, 9);
    let result = clear_cache(root, 1);
    fs::set_permissions(&last, original).unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read(&first).unwrap(), b"first");
    assert_eq!(fs::read(&last).unwrap(), b"last");
    assert_eq!(clear_cache(root, 1).unwrap(), 9);
    assert_eq!(cache_state(root, 1).unwrap().bytes, 0);
}

#[test]
fn idle_clear_checks_ownership_exclusion_and_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    assert_eq!(cache_state(root, 1).unwrap(), CacheState::default());
    assert_eq!(clear_cache(root, 1).unwrap(), 0);
    assert_eq!(root.read_dir().unwrap().count(), 0);
    let lease = cache::Lease::open(root, 1, &|| Ok(())).unwrap();
    let old = lease.state.join("state");
    fs::write(&old, b"original").unwrap();
    let payload = lease.cache.join("payload");
    fs::create_dir(&payload).unwrap();
    fs::write(payload.join("movie"), b"fixture").unwrap();
    assert!(cache_state(root, 1).unwrap().busy);
    assert!(clear_cache(root, 1).is_err());
    assert!(cache::Lease::open(root, 1, &|| Ok(())).is_err());
    let second = cache::Lease::open(root, 2, &|| Ok(())).unwrap();
    let other = second.cache.join("other");
    fs::write(&other, b"separate").unwrap();
    drop(lease);
    assert_eq!(cache_state(root, 1).unwrap().bytes, 7);
    assert_eq!(clear_cache(root, 1).unwrap(), 7);
    assert_eq!(cache_state(root, 1).unwrap().bytes, 0);
    assert_eq!(fs::read(old).unwrap(), b"original");
    assert_eq!(fs::read(other).unwrap(), b"separate");
}

#[test]
fn unowned_directory_and_invalid_profile_are_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let unowned = root.join(Scope::fixture(1).folder());
    fs::create_dir(&unowned).unwrap();
    let original = unowned.join("owner");
    fs::write(&original, b"different").unwrap();
    assert!(cache::Lease::open(root, 1, &|| Ok(())).is_err());
    assert!(clear_cache(root, 1).is_err());
    assert_eq!(fs::read(original).unwrap(), b"different");
    assert!(clear_cache(root, 0).is_err());
    assert!(cache::pin_local(&root.join("..")).is_err());
    assert!(cache::pin_local(std::path::Path::new("relative")).is_err());
}

#[test]
fn reject_cross_tree_files_before_writing_or_deleting_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lease = cache::Lease::open(root, 1, &|| Ok(())).unwrap();
    let source = root.join("sibling");
    let owned = lease.cache.join("a");
    let linked = lease.cache.join("z");
    fs::write(&source, b"outside").unwrap();
    fs::write(&owned, b"inside").unwrap();
    fs::hard_link(&source, &linked).unwrap();
    drop(lease);
    assert!(cache::Lease::open(root, 1, &|| Ok(())).is_err());
    assert!(clear_cache(root, 1).is_err());
    assert_eq!(fs::read(&owned).unwrap(), b"inside");
    assert_eq!(fs::read(&linked).unwrap(), b"outside");
    assert_eq!(fs::read(&source).unwrap(), b"outside");
}

#[test]
fn cancelled_cache_scan_releases_exclusive_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lease = cache::Lease::open(root, 1, &|| Ok(())).unwrap();
    for i in 0..32 {
        fs::write(lease.cache.join(i.to_string()), [1]).unwrap()
    }
    drop(lease);
    let calls = std::cell::Cell::new(0);
    let cancel = || {
        calls.set(calls.get() + 1);
        if calls.get() >= 8 {
            Err("cancelled".into())
        } else {
            Ok(())
        }
    };
    assert_eq!(
        cache::Lease::open(root, 1, &cancel).err().as_deref(),
        Some("cancelled")
    );
    assert_eq!(calls.get(), 8);
    assert_eq!(cache_state(root, 1).unwrap().bytes, 32);
}

#[test]
fn cache_uses_the_canonical_store_path_and_excludes_network_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::storage::checked_root(tmp.path()).unwrap();
    let lease = cache::Lease::open(&root, 1, &|| Ok(())).unwrap();
    fs::write(lease.cache.join("local"), b"123").unwrap();
    assert!(cache_state(tmp.path(), 1).unwrap().busy);
    drop(lease);
    assert_eq!(cache_state(&root, 1).unwrap().bytes, 3);
    assert_eq!(clear_cache(&root, 1).unwrap(), 3);
    for path in [
        r"\\?\UNC\host\share\test",
        r"\\host\share\test",
        r"\\.\C:\media",
    ] {
        assert!(cache::pin_local(std::path::Path::new(path)).is_err());
    }
}
