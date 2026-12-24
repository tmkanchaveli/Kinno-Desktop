//! Windows-only rehearsal. All inputs, corrupted copies and backups live under tempdir().
#![cfg(windows)]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kinno_windows::{
    downloads::State, integrations::Provider, model::Data, prefs::Key, storage::Store,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr,
    sync::atomic::AtomicBool,
};
use tempfile::tempdir;
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB as Blob, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    },
};

fn sealed(data: &[u8]) -> Vec<u8> {
    let input = Blob {
        cbData: data.len().try_into().unwrap(),
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = Blob::default();
    // SAFETY: only synthetic bytes, valid input until return. Copy and free DPAPI output.
    unsafe {
        assert_ne!(
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            0
        );
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = format!("dpapi:v1:{}", STANDARD.encode(bytes)).into_bytes();
        LocalFree(output.pbData.cast());
        result
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = PathBuf::from(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            for (key, bytes) in snapshot(&path) {
                files.insert(name.join(key), bytes);
            }
        } else {
            files.insert(name, fs::read(path).unwrap());
        }
    }
    files
}

fn fixture(root: &Path) -> PathBuf {
    let dir = root.join("Copied preferences Δ");
    fs::create_dir_all(dir.join("downloads")).unwrap();
    let put = |name: &str, text: &str| {
        fs::write(dir.join(format!("{name}.properties")), text).unwrap();
    };
    put(
        "nuvio_profiles",
        r#"profiles={"activeProfileIndex":1,"rememberLastProfileEnabled":true,"profiles":[{"profile_index":1,"name":"Test A"},{"profile_index":2,"name":"Test B","uses_primary_addons":true},{"profile_index":3,"name":"Locked","pin_enabled":true}]}"#,
    );
    fs::write(
        dir.join("nuvio_player_settings.properties"),
        sealed(b"preferred_subtitle_language_1=es\npreferred_subtitle_language_2=fr\nfuture_1=\\u03bb\nsubtitle_font_size_sp_2=999999\n"),
    ).unwrap();
    put("nuvio_player_runtime", "volume_level=0.65");
    put("nuvio_live_tv", "navigation_enabled_1=false");
    put(
        "nuvio_home_catalog_settings",
        r#"home_catalog_settings_1={"heroEnabled":false,"future":42}"#,
    );
    put(
        "nuvio_player_track_preferences",
        "subtitle_type|clip_1=INTERNAL\nsubtitle_delay_ms|clip_1=-160\n",
    );
    put(
        "nuvio_search_history",
        r#"search_history_1=["Test","Test","Next"]"#,
    );
    put(
        "nuvio_library",
        r#"library_1={"items":[{"id":"show","type":"series","name":"Synthetic title"}]}"#,
    );
    put(
        "nuvio_addons",
        "installed_addon_urls_1=[\"http://127.0.0.1:1/manifest.json\"]\naddon_enabled_states_1={\"http://127.0.0.1:1/manifest.json\":false}",
    );
    put("future_store", "value=unrecognized");
    put("local", "excluded=true");
    put("gradle", "excluded=true");
    let progress = |pos, ts| {
        json!({
            "parentMetaId":"show","parentMetaType":"series","title":"Synthetic title",
            "videoId":"clip","seasonNumber":1,"episodeNumber":1,
            "lastPositionMs":pos,"durationMs":240000,"lastUpdatedEpochMs":ts
        })
    };
    let history = json!({"entries":[progress(42000,20),progress(8000,10)]});
    put(
        "nuvio_watch_progress",
        &format!("watch_progress_1={history}"),
    );
    let item = |id, file, status| {
        json!({
            "id":id,"parentMetaId":"show","parentMetaType":"series","title":"Synthetic title",
            "videoId":id,"fileName":file,"totalBytes":8,"status":status,
            "sourceUrl":"http://127.0.0.1:1/fixture","localFileUri":"file:///unused"
        })
    };
    let jobs = json!({"items":[
        item("clip","one.mp4","Completed"),item("next","two.mp4","Downloading"),
        item("lost","missing.mp4","Completed")
    ]});
    put("nuvio_downloads", &format!("downloads_1={jobs}"));
    fs::write(dir.join("downloads/one.mp4"), b"complete").unwrap();
    fs::write(dir.join("downloads/two.mp4.part"), b"part").unwrap();
    fs::write(dir.join("downloads/two.mp4.part.etag"), b"\"strong\"").unwrap();
    dir
}

fn check_import(d: &Data, position: u64) {
    assert_eq!(d.profiles.len(), 3);
    assert_eq!(d.active_slot, 1);
    assert_eq!(d.active().saved.len(), 1);
    assert_eq!(d.active().history, ["Test", "Next"]);
    assert_eq!(d.active().progress.len(), 1);
    assert_eq!(
        d.active().progress.values().next().unwrap().position_ms,
        position
    );
    assert_eq!(Key::Volume.number(d), 65);
    assert!(Key::Remember.on(d));
    assert!(!Key::Hero.on(d));
    assert!(!Key::Live.on(d));
    assert_eq!(Key::Subtitles.value(d), "es");
    assert_eq!(d.addons().len(), 1);
    assert!(!d.addons()[0].enabled);
    assert_eq!(d.legacy["future_store"]["value"], "unrecognized");
    assert_eq!(d.legacy["nuvio_player_settings"]["future_1"], "λ");
    assert_eq!(
        d.legacy["nuvio_player_track_preferences"]["subtitle_delay_ms|clip_1"],
        "-160"
    );
    assert!(!d.legacy.contains_key("local") && !d.legacy.contains_key("gradle"));
    let jobs = &d.active().downloads;
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0].state, State::Ready);
    assert_eq!(
        fs::read(jobs[0].path.as_ref().unwrap()).unwrap(),
        b"complete"
    );
    assert_eq!((jobs[1].state, jobs[1].bytes), (State::Paused, 4));
    assert_eq!(jobs[2].state, State::Failed);
}

#[test]
fn signed_out_then_profile_switch_and_idempotent_reopen() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let originals = snapshot(&src);
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    assert_eq!(store.data().profiles.len(), 1);
    assert_eq!(store.data().active().name, "Guest");
    assert!(store.data().active().account.is_none());
    assert!(store.data().active().titles.is_empty());
    assert_eq!(Key::Subtitles.value(store.data()), "none");
    assert_eq!(Key::Audio.value(store.data()), "device");
    assert_eq!(store.import(&src).unwrap(), 3);
    check_import(store.data(), 42000);
    assert!(store.edit(|d| d.switch(3)).is_err());
    store.edit(|d| d.switch(2)).unwrap();
    let d = store.data();
    assert_eq!(Key::Subtitles.value(d), "fr");
    assert_eq!(Key::Volume.number(d), 65);
    assert_eq!(Key::Size.value(d), Key::Size.value(&Data::default()));
    assert_eq!(
        d.legacy["nuvio_player_settings"]["subtitle_font_size_sp_2"],
        "999999"
    );
    assert!(Key::Live.on(d) && Key::Hero.on(d));
    assert!(d.active().downloads.is_empty() && d.active().progress.is_empty());
    assert!(d.active().saved.is_empty() && d.active().history.is_empty());
    assert_eq!(d.addons().len(), 1);
    store.edit(|d| d.switch(1)).unwrap();
    drop(store);
    let before = snapshot(&root);
    let mut store = Store::open(&root).unwrap();
    assert_eq!(store.import(&src).unwrap(), 3);
    check_import(store.data(), 42000);
    assert_eq!(snapshot(&root), before);
    assert_eq!(snapshot(&src), originals);
    let ciphertext = &before[&PathBuf::from("kinno.state")];
    assert!(ciphertext.starts_with(b"dpapi:v1:"));
    assert!(!ciphertext.windows(15).any(|b| b == b"Synthetic title"));
}

#[test]
fn preserve_newer_progress_in_a_separate_same_user_repair_copy() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let originals = snapshot(&src);
    let root = tmp.path().join("first");
    let mut store = Store::open(&root).unwrap();
    store.import(&src).unwrap();
    let old = snapshot(&root);
    store
        .edit(|d| {
            let progress = d.active_mut().progress.values_mut().next().unwrap();
            progress.position_ms = 91000;
            progress.updated_ms = 30;
            d.extra.insert("future".into(), json!({"retain":true}));
            Ok(())
        })
        .unwrap();
    drop(store);
    let newest = snapshot(&root);
    assert_ne!(
        old[Path::new("kinno.state")],
        newest[Path::new("kinno.state")]
    );
    let repair = tmp.path().join("repaired");
    for (path, bytes) in &newest {
        let destination = repair.join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(destination, bytes).unwrap();
    }
    fs::write(root.join("kinno.state"), b"dpapi:v1:interrupted").unwrap();
    assert!(Store::open(&root).is_err());
    assert_eq!(
        fs::read(root.join("kinno.state")).unwrap(),
        b"dpapi:v1:interrupted"
    );
    let mut restored = Store::open(&repair).unwrap();
    restored.import(&src).unwrap();
    check_import(restored.data(), 91000);
    assert!(
        restored.data().active().downloads[0]
            .path
            .as_ref()
            .unwrap()
            .starts_with(repair.canonicalize().unwrap())
    );
    assert_eq!(restored.data().extra["future"], json!({"retain":true}));
    assert_eq!(snapshot(&repair), newest);
    assert_eq!(snapshot(&src), originals);
}

#[test]
fn cancelled_import_and_late_result_cannot_replace_a_newer_edit() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let originals = snapshot(&src);
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    let reader = store.importer();
    assert!(reader.prepare(&src, &AtomicBool::new(false)).is_err());
    assert!(snapshot(&root).is_empty());
    let prepared = reader.prepare(&src, &AtomicBool::new(true)).unwrap();
    store.edit(|d| Key::Subtitles.set(d, Some("fr"))).unwrap();
    let after_edit = fs::read(root.join("kinno.state")).unwrap();
    assert!(store.commit(prepared).is_err());
    assert!(store.import(&src).is_err());
    assert_eq!(Key::Subtitles.value(store.data()), "fr");
    assert_eq!(snapshot(&root).len(), 1, "late copy must be removed");
    assert_eq!(fs::read(root.join("kinno.state")).unwrap(), after_edit);
    assert_eq!(snapshot(&src), originals);
}

#[test]
fn tracker_import_retains_choices_without_connecting_or_inheriting_access() {
    let tmp = tempdir().unwrap();
    let source = fixture(tmp.path());
    let root = tmp.path().join("preview");
    let marker = "synthetic-no-provider-will-accept-this";
    let choices = json!({
        "librarySourceMode": "MDBLIST", "watchProgressSource": "SIMKL",
        "continueWatchingDaysCap": 42, "simklAnimeIdPreference": "future-choice",
        "moreLikeThisSource": "future-provider", "ratingSource": "TRAKT"
    });
    let local = json!({"librarySourceMode": "LOCAL", "watchProgressSource": "NUVIO_SYNC"});
    fs::write(
        source.join("nuvio_trakt_settings.properties"),
        format!("trakt_settings_1={choices}\ntrakt_settings_2={local}"),
    )
    .unwrap();
    // Intentionally inert, invented values. Exercise DPAPI input and output without starting a job.
    for provider in Provider::ALL {
        let key = provider.label().to_ascii_lowercase();
        let payload = match provider {
            Provider::Trakt => json!({
                "accessToken":marker, "refreshToken":marker, "userSlug":"fixture",
                "createdAt": 1, "expiresIn": 1
            }),
            Provider::Simkl => json!({"accountId":1}),
            Provider::MdbList => json!({
                "tokens":{"accessToken":marker,"refreshToken":marker},"user":{"user_id":2}
            }),
            Provider::AniList => json!({"accessToken":marker, "viewer":{"id":3}}),
            Provider::WeTrakr => json!({
                "accessToken":marker,"refreshToken":marker,"user":{"id":4}
            }),
            Provider::PublicMetaDb => json!({"apiKey":marker}),
        };
        let properties = match provider {
            Provider::Trakt => format!("trakt_auth={payload}"),
            Provider::Simkl => format!(
                "simkl_auth_metadata_1={payload}\nsimkl_access_token_1={marker}\nsimkl_code_verifier_2={marker}"
            ),
            _ => format!("{key}_auth_payload_1={payload}\n{key}_auth_payload_2={{}}"),
        };
        fs::write(
            source.join(format!("nuvio_{key}_auth.properties")),
            sealed(properties.as_bytes()),
        )
        .unwrap();
    }
    let originals = snapshot(&source);
    let mut store = Store::open(&root).unwrap();
    assert_eq!(store.import(&source).unwrap(), 3);
    let check = |data: &Data| {
        let first = data.active_slot == 1;
        let t = &data.active().tracking;
        assert_eq!(t.library, first.then_some(Provider::MdbList));
        assert_eq!(t.progress, first.then_some(Provider::Simkl));
        for provider in Provider::ALL {
            assert_eq!(t.imported(provider), first, "{provider:?}");
            assert!(!t.connected(provider));
            assert!(t.snapshot(provider).is_none());
            assert_eq!(t.pending(provider), 0);
        }
        assert_eq!(
            data.legacy["nuvio_trakt_settings"]["trakt_settings_1"],
            choices.to_string()
        );
    };
    check(store.data());
    store.edit(|data| data.switch(2)).unwrap();
    check(store.data());
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    assert_eq!(reopened.data().active_slot, 2);
    check(reopened.data());
    reopened.edit(|data| data.switch(1)).unwrap();
    check(reopened.data());
    assert_eq!(snapshot(&source), originals);
    let state = fs::read(root.join("kinno.state")).unwrap();
    assert!(state.starts_with(b"dpapi:v1:"));
    assert!(!state.windows(marker.len()).any(|s| s == marker.as_bytes()));
}

#[test]
fn prepared_import_is_bound_to_one_destination() {
    let tmp = tempdir().unwrap();
    let source = fixture(tmp.path());
    let original = snapshot(&source);
    let first = Store::open(&tmp.path().join("one")).unwrap();
    let mut second = Store::open(&tmp.path().join("two")).unwrap();
    let pending = first
        .importer()
        .prepare(&source, &AtomicBool::new(true))
        .unwrap();
    assert!(pending.is_some());
    assert!(second.commit(pending).is_err());
    assert!(snapshot(first.root()).is_empty());
    assert!(snapshot(second.root()).is_empty());
    assert_eq!(second.data().profiles.len(), 1);
    assert_eq!(snapshot(&source), original);
}

#[test]
fn collision_during_publish_rolls_back_new_media_only() {
    let tmp = tempdir().unwrap();
    let source = fixture(tmp.path());
    let original = snapshot(&source);
    let mut reference = Store::open(&tmp.path().join("reference")).unwrap();
    reference.import(&source).unwrap();
    let published = snapshot(reference.root());
    let tag = published
        .keys()
        .find(|key| key.extension().is_some_and(|ext| ext == "etag"))
        .unwrap();
    let mut store = Store::open(&tmp.path().join("preview")).unwrap();
    let pending = store
        .importer()
        .prepare(&source, &AtomicBool::new(true))
        .unwrap();
    // The final destination appears while the batch is waiting on the UI.
    let conflict = store.root().join(tag);
    fs::create_dir_all(conflict.parent().unwrap()).unwrap();
    fs::write(&conflict, b"existing").unwrap();
    assert!(store.commit(pending).is_err());
    assert_eq!(
        snapshot(store.root()),
        BTreeMap::from([(tag.clone(), b"existing".to_vec())])
    );
    assert_eq!(store.data().profiles.len(), 1);
    assert!(store.import(&source).is_err());
    assert_eq!(fs::read(&conflict).unwrap(), b"existing");
    assert_eq!(snapshot(&source), original);
}

#[test]
fn existing_verified_files_survive_an_aborted_retry_without_a_state_file() {
    let tmp = tempdir().unwrap();
    let source = fixture(tmp.path());
    let original = snapshot(&source);
    let mut reference = Store::open(&tmp.path().join("reference")).unwrap();
    reference.import(&source).unwrap();
    let mut store = Store::open(&tmp.path().join("preview")).unwrap();
    let files = snapshot(reference.root());
    for (path, bytes) in &files {
        if path.starts_with("downloads") {
            let destination = store.root().join(path);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::write(destination, bytes).unwrap();
        }
    }
    let before = snapshot(store.root());
    assert_eq!(before.len(), 3);
    let pending = store
        .importer()
        .prepare(&source, &AtomicBool::new(true))
        .unwrap();
    assert!(pending.is_some());
    drop(pending);
    assert_eq!(snapshot(store.root()), before);
    store.import(&source).unwrap();
    check_import(store.data(), 42000);
    let mut after = snapshot(store.root());
    assert!(after.remove(Path::new("kinno.state")).is_some());
    assert_eq!(after, before);
    assert_eq!(snapshot(&source), original);
}

#[test]
fn failed_save_retains_last_commit_then_retry_succeeds() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    store.import(&fixture(tmp.path())).unwrap();
    let initial = snapshot(&root);
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("kinno.state"))
        .unwrap();
    assert!(store.edit(|d| Key::Subtitles.set(d, Some("fr"))).is_err());
    assert_eq!(Key::Subtitles.value(store.data()), "es");
    drop(lock);
    assert_eq!(snapshot(&root), initial);
    store.edit(|d| Key::Subtitles.set(d, Some("fr"))).unwrap();
    drop(store);
    assert_eq!(
        Key::Subtitles.value(Store::open(&root).unwrap().data()),
        "fr"
    );
}

#[test]
fn unreadable_overlapping_or_malformed_imports_never_commit() {
    for input in [
        "dpapi:v1:not-base64!",
        "dpapi:v2:newer",
        "x=\\uGGGG",
        "profiles={",
        "profiles={\"profiles\":[]}",
        "profiles={\"profiles\":[{\"name\":\"A\"},{\"name\":\"B\"}]}",
        "profiles={\"profiles\":[{\"name\":\"A\"}],\"activeProfileIndex\":4}",
    ] {
        let tmp = tempdir().unwrap();
        let src = fixture(tmp.path());
        fs::write(src.join("nuvio_profiles.properties"), input).unwrap();
        let originals = snapshot(&src);
        let root = tmp.path().join("preview");
        let mut store = Store::open(&root).unwrap();
        assert!(store.import(&src).is_err());
        assert!(store.import(&root).is_err());
        assert!(store.import(tmp.path()).is_err());
        assert!(snapshot(&root).is_empty());
        assert_eq!(snapshot(&src), originals);
    }
}

#[test]
fn reject_oversized_file_and_newer_schema_without_overwriting() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    File::create(src.join("nuvio_large.properties"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    assert!(store.import(&src).is_err());
    assert!(snapshot(&root).is_empty());
    drop(store);
    let unknown = sealed(br#"{"schema":999,"profiles":[]}"#);
    fs::write(root.join("kinno.state"), &unknown).unwrap();
    assert!(Store::open(&root).is_err());
    assert_eq!(fs::read(root.join("kinno.state")).unwrap(), unknown);
}

#[test]
fn failed_import_cleans_all_new_media_before_retry() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    let partial = src.join("downloads/two.mp4.part");
    fs::write(&partial, b"oversized").unwrap();
    assert!(store.import(&src).is_err());
    assert!(!root.join("kinno.state").exists());
    assert!(snapshot(&root).is_empty());
    fs::write(&partial, b"part").unwrap();
    store.import(&src).unwrap();
    check_import(store.data(), 42000);
}

#[test]
fn discarded_import_keeps_existing_unrelated_files() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let root = tmp.path().join("preview");
    let store = Store::open(&root).unwrap();
    fs::create_dir_all(root.join("downloads/1")).unwrap();
    fs::write(root.join("downloads/1/unrelated.video"), b"keep").unwrap();
    let before = snapshot(&root);
    let copy = store
        .importer()
        .prepare(&src, &AtomicBool::new(true))
        .unwrap();
    assert!(copy.is_some());
    drop(copy);
    assert!(snapshot(&root) == before);
}

#[test]
fn same_manifest_can_repair_absent_media_without_reverting_progress() {
    let tmp = tempdir().unwrap();
    let src = fixture(tmp.path());
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    store.import(&src).unwrap();
    check_import(store.data(), 42000);
    store
        .edit(|d| {
            let progress = d.active_mut().progress.values_mut().next().unwrap();
            progress.position_ms = 91000;
            progress.updated_ms = 30;
            Key::Subtitles.set(d, Some("fr"))
        })
        .unwrap();
    drop(store);
    let mut store = Store::open(&root).unwrap();
    let initial = snapshot(&root);
    fs::write(src.join("downloads/missing.mp4"), b"new file").unwrap();
    let original = snapshot(&src);
    let prepared = store
        .importer()
        .prepare(&src, &AtomicBool::new(true))
        .unwrap();
    assert!(prepared.is_some(), "missing media is now present");
    drop(prepared);
    assert!(snapshot(&root) == initial);
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("kinno.state"))
        .unwrap();
    assert!(store.import(&src).is_err());
    drop(lock);
    assert!(snapshot(&root) == initial);
    assert_eq!(store.data().active().downloads[2].state, State::Failed);
    store.import(&src).unwrap();
    drop(store);
    let mut store = Store::open(&root).unwrap();
    let d = store.data();
    assert_eq!(d.active().downloads.len(), 3);
    assert_eq!(d.active().downloads[2].state, State::Ready);
    assert_eq!(
        fs::read(d.active().downloads[2].path.as_ref().unwrap()).unwrap(),
        b"new file"
    );
    assert_eq!(
        d.active().progress.values().next().unwrap().position_ms,
        91000
    );
    assert_eq!(Key::Subtitles.value(d), "fr");
    let repaired = snapshot(&root);
    store.import(&src).unwrap();
    assert!(snapshot(&root) == repaired);
    assert!(snapshot(&src) == original);
}

#[test]
fn legacy_roots_are_rejected_before_creating_descendants() {
    // Set APPDATA only in an isolated child. No changes to concurrent test environments.
    const MARKER: &str = "KINNO_MIGRATION_TEST_SYNTHETIC_PARENT";
    if std::env::var_os(MARKER).is_none() {
        let tmp = tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "legacy_roots_are_rejected_before_creating_descendants",
            ])
            .env(MARKER, "1")
            .env("APPDATA", tmp.path().join("roaming"))
            .env("LOCALAPPDATA", tmp.path().join("local"))
            .env("TEMP", tmp.path())
            .env("TMP", tmp.path())
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    let mut store = Store::open(&cwd.join("test-preview")).unwrap();
    for (var, leaf) in [("APPDATA", "roaming"), ("LOCALAPPDATA", "local")] {
        let parent = PathBuf::from(std::env::var_os(var).unwrap());
        assert_eq!(parent, cwd.join(leaf));
        let original = parent.join("NuvioFork");
        fs::create_dir_all(&original).unwrap();
        fs::write(
            original.join("nuvio_player_settings.properties"),
            b"preferred_subtitle_language_1=es",
        )
        .unwrap();
        let before = snapshot(&original);
        assert!(store.import(&original).is_err());
        assert!(Store::open(&original).is_err());
        let requested = original.join("should-not-exist/preview");
        assert!(Store::open(&requested).is_err());
        assert!(!original.join("should-not-exist").exists());
        assert!(snapshot(&original) == before);
    }
}
