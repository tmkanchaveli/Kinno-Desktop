//! Metadata locale preference must agree with the value used for provider requests.
#![cfg(windows)]
use kinno_windows::{prefs::Key, storage::Store, tmdb};
use std::fs;
use tempfile::tempdir;

fn effective(store: &Store, expected: &str) {
    let data = store.data();
    assert_eq!(Key::TmdbLanguage.value(data), expected);
    assert_eq!(tmdb::language(data), expected);
    assert_ne!(Key::TmdbLanguage.display(expected), "Unavailable");
}

#[test]
fn imported_language_matches_reader() {
    let tmp = tempdir().unwrap();
    let source = tmp.path().join("copied");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("nuvio_profiles.properties"),
        r#"profiles={"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#,
    )
    .unwrap();
    fs::write(
        source.join("nuvio_tmdb_settings.properties"),
        b"tmdb_language_1=en-GB\ntmdb_language_2=fr_CA",
    )
    .unwrap();
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    store.import(&source).unwrap();
    effective(&store, "en-GB");
    store.edit(|d| d.switch(2)).unwrap();
    effective(&store, "fr-CA");
    for (input, expected) in [
        ("es-419", "es-419"),
        ("zh_hant_tw", "zh-Hant-TW"),
        ("KA_ge", "ka-GE"),
    ] {
        store
            .edit(|d| Key::TmdbLanguage.set(d, Some(input)))
            .unwrap();
        effective(&store, expected);
        drop(store);
        store = Store::open(&root).unwrap();
        effective(&store, expected);
    }
    for invalid in [
        "", "-", "en-", "en_US@", "de/DE", "en-GB-US", "123", "ja-10",
    ] {
        assert!(
            store
                .edit(|d| Key::TmdbLanguage.set(d, Some(invalid)))
                .is_err()
        );
        effective(&store, "ka-GE");
    }
    assert_eq!(
        store.data().legacy["nuvio_tmdb_settings"]["tmdb_language_2"],
        "fr_CA"
    );
    store.edit(|d| Key::TmdbLanguage.set(d, None)).unwrap();
    effective(&store, "en");
    store.edit(|d| d.switch(1)).unwrap();
    effective(&store, "en-GB");
}

#[test]
fn unsupported_import_falls_back_consistently_without_erasing_original() {
    let tmp = tempdir().unwrap();
    let source = tmp.path().join("copied");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("nuvio_tmdb_settings.properties"),
        b"tmdb_language_1=unknown-code",
    )
    .unwrap();
    let root = tmp.path().join("preview");
    let mut store = Store::open(&root).unwrap();
    store.import(&source).unwrap();
    drop(store);
    let reopened = Store::open(&root).unwrap();
    effective(&reopened, "en");
    assert_eq!(
        reopened.data().legacy["nuvio_tmdb_settings"]["tmdb_language_1"],
        "unknown-code"
    );
}
