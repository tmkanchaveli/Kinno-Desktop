#![cfg(windows)]
//! Windows notices and community contracts. No installed application is used.
//! See verification/kinno-2.0/windows/tools/release/notices_package.py for the
//! two ignored process fixtures with a real archive and isolated loopback.
use kinno_windows::{
    net,
    notices::{CREDITS, Catalog, Directory, PRIVACY_URL},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn save(root: &Path, bytes: &[u8]) -> (String, PathBuf) {
    fs::create_dir_all(root.join("licenses/texts")).unwrap();
    let key = digest(bytes);
    let path = root.join(format!("licenses/texts/{key}.txt"));
    fs::write(&path, bytes).unwrap();
    (key, path)
}
fn index(root: &Path, rows: Value) {
    fs::write(
        root.join("licenses/crates.json"),
        serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap()
}
fn simple(root: &Path, bytes: &[u8]) -> PathBuf {
    let (id, path) = save(root, bytes);
    index(
        root,
        json!([{"name":"test","version":"2.1.0","license":"MIT","texts":{"test-2.1.0/LICENSE":id}}]),
    );
    path
}
#[test]
fn selection_is_lazy_unicode_bounded_and_retryable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Проба ლიცენზია");
    let sample = "\u{feff}© ლიცენზია 📝\r\nàé";
    let path = simple(&root, sample.as_bytes());
    let list = Catalog::open(&root).unwrap();
    assert!(list.partial()); // all six fixed documents missing
    let other = list.clone();
    assert_eq!(list.entries().len(), 1);
    let row = &list.entries()[0];
    assert!(row.matches("  TEST 2.1  ") && row.matches("mit") && row.matches("licEnse"));
    assert!(!row.matches("unlisted") && !row.matches(&"🤝".repeat(1000)));
    fs::write(&path, b"not the expected text").unwrap();
    assert!(list.text(0).is_err() && list.text(usize::MAX).is_err());
    fs::write(&path, sample).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(other.text(0).is_err());
    drop(lock);
    assert_eq!(other.text(0).unwrap(), "© ლიცენზია 📝\r\nàé");
}
#[test]
fn malformed_indexes_and_roots_recover_without_path_leaks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("PRIVATE-SENTINEL");
    let path = root.join("licenses/crates.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for r in [
        Path::new("relative"),
        Path::new(r"\\invalid.invalid\no-share"),
        Path::new(r"\\.\NUL"),
        root.as_path(),
    ] {
        assert!(!Catalog::open(r).err().unwrap().contains("PRIVATE"));
    }
    for raw in [
        vec![],
        b"[".to_vec(),
        b"{}".to_vec(),
        b"[{}]".to_vec(),
        vec![32; 2 * 1024 * 1024 + 1],
    ] {
        fs::write(&path, raw).unwrap();
        assert!(Catalog::open(&root).is_err());
    }
    let (id, _) = save(&root, b"readable");
    let (second, _) = save(&root, b"other");
    let row = json!({"name":"test","version":"2","license":"MIT","texts":{"../../PRIVATE-SENTINEL":id,"test-2/LICENSE":second}});
    index(
        &root,
        json!([null, {"name":"../PRIVATE-SENTINEL","version":"0","license":"MIT","texts":{"k":id}},
            {"name":"host","version":"1","license":"/users/PRIVATE-SENTINEL","texts":{"k":id}},row,row]),
    );
    let list = Catalog::open(&root).unwrap();
    assert_eq!(list.entries().len(), 1);
    assert!(!list.entries()[0].matches("PRIVATE"));
    let body = list.text(0).unwrap();
    assert!(!body.contains("PRIVATE") && body.contains("other") && body.contains("readable"));
    index(
        &root,
        json!([{"name":"test","version":"2","license":"MIT","texts":{"k":"../../PRIVATE-SENTINEL"}}]),
    );
    assert!(Catalog::open(&root).is_err());
}
#[test]
fn valid_siblings_survive_absent_corrupt_oversize_and_duplicate_parts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (id, _) = save(root, b"valid");
    let (src, _) = save(root, b"source");
    let (upstream, _) = save(root, b"upstream");
    let (bad, _) = save(root, b"\xff");
    let (control, _) = save(root, b"a\0b");
    let (oversize, _) = save(root, &vec![b'X'; 256 * 1024 + 1]);
    let (empty, _) = save(root, b"  ");
    index(
        root,
        json!([{"name":"x","version":"1","license":"MIT OR Apache-2.0",
          "texts":{"x-1/LICENSE":id,"invalid":bad,"missing": "a".repeat(64),"large":oversize,"binary":control,"blank":empty},
          "upstream_texts":{"first":id,"next":upstream},
          "source_notices":{"x-1/third/c.c":src}
        }]),
    );
    let list = Catalog::open(root).unwrap();
    let body = list.text(0).unwrap();
    assert_eq!(body.matches("valid").count(), 1);
    assert!(
        body.contains("upstream") && body.contains("source") && body.contains("could not be read")
    );
    assert!(!body.contains('X') && !body.contains('\0') && !body.contains('\u{fffd}'));
}
#[test]
fn one_large_entry_cannot_exhaust_the_reader() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (a, _) = save(root, &vec![b'a'; 256 * 1024]);
    let (b, _) = save(root, &vec![b'b'; 256 * 1024]);
    index(
        root,
        json!([{"name":"big","version":"1","license":"MIT/Apache-2.0","texts":{"big-1/A":a,"big-1/B":b}}]),
    );
    let list = Catalog::open(root).unwrap();
    let body = list.text(0).unwrap();
    assert!(
        body.len() < 512 * 1024 && body.len() > 256 * 1024 && body.contains("could not be read")
    );
    index(root, json!(vec![json!({}); 1025]));
    assert!(Catalog::open(root).is_err());
}
#[test]
fn hardlinks_and_replaced_directories_are_never_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("preview");
    let file = simple(&root, b"unchanged");
    let list = Catalog::open(&root).unwrap();
    fs::hard_link(&file, tmp.path().join("second")).unwrap();
    assert!(list.text(0).is_err());
    let path = simple(&root, b"private");
    let list = Catalog::open(&root).unwrap();
    let destination = tmp.path().join("isolated");
    let alias = path.parent().unwrap();
    fs::rename(alias, &destination).unwrap();
    let status=Command::new("powershell.exe").creation_flags(0x08000000)
      .args(["-NoProfile","-NonInteractive","-Command","New-Item -ItemType Junction -Path $env:NOTICE_ALIAS -Target $env:NOTICE_FIXTURE -ErrorAction Stop | Out-Null"])
      .env("NOTICE_ALIAS",alias).env("NOTICE_FIXTURE",&destination).status().unwrap();
    assert!(status.success());
    assert!(list.text(0).is_err());
    assert!(Catalog::open(alias).is_err());
    assert_eq!(
        fs::read(destination.join(path.file_name().unwrap())).unwrap(),
        b"private"
    );
}

#[test]
fn attribution_and_directories_keep_data_separate_from_actions() {
    assert_eq!(PRIVACY_URL, "https://nuvio.tv/privacy-policy");
    assert!(
        CREDITS
            .iter()
            .all(|c| c.url.starts_with("https://") && !c.detail.is_empty())
    );
    assert!(
        CREDITS
            .iter()
            .any(|c| c.detail.contains("Information courtesy of IMDb"))
    );
    assert!(CREDITS.iter().any(|c| c.detail.contains("Chris Banes")));
    let response = json!({"contributors":[
        {"name":"invalid","total":0},
        {"name":"საბა","total":3},
        {"name":"Skoruppa","total":4,"profile":"https://github.com/skoruppa/"},
        {"name":"Bob","total":1,"profile":"https://github.com.evil.invalid/Bob"},
        {"name":"Amy","total":1,"profile":"https://github.com/Amy?q=x"},
        {"name":"q\u{202e}","total":1},
        {"name":"EdoedaC0","total":2,"profile":"https://github.com/someone_else"}
    ]});
    let list = Directory::Contributors
        .decode(&serde_json::to_vec(&response).unwrap())
        .unwrap();
    assert_eq!(
        list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Skoruppa", "საბა", "EdoedaC0", "Amy", "Bob"]
    );
    assert_eq!(
        list[0].profile.as_deref(),
        Some("https://github.com/Skoruppa")
    );
    assert_eq!(list[2].support, Some("https://ko-fi.com/edoedac"));
    assert!(list[1..].iter().all(|p| p.profile.is_none()));
    assert_eq!(list[3].detail, "1 contribution");
    let response = json!({"top":{"members":[
        {"displayName":"Zoë","membershipLevel":"GOLD_TIER","supporterSince":"2024-02-29T11:44:33Z"},
        {"displayName":"Alex","supporterSince":"2025-02-29"},
        {"displayName":"  "},
        {"displayName":"https://invalid.invalid/"}]}});
    let list = Directory::Supporters
        .decode(&serde_json::to_vec(&response).unwrap())
        .unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "Zoë");
    assert_eq!(list[0].detail, "Gold Tier · Since February 29, 2024");
    assert_eq!(list[1].detail, "Supporter");
    assert!(
        list.iter()
            .all(|p| p.support.is_none() && p.profile.is_none())
    );
}
#[test]
fn directory_failures_are_bounded_and_redacted() {
    for d in [Directory::Contributors, Directory::Supporters] {
        for raw in [
            b"PRIVATE-SENTINEL".to_vec(),
            b"{}".to_vec(),
            vec![b' '; 1024 * 1024 + 1],
            serde_json::to_vec(
                &json!({"contributors":vec![0;2049],"top":{"members":vec![0;2049]}}),
            )
            .unwrap(),
        ] {
            assert!(!d.decode(&raw).err().unwrap().contains("PRIVATE"));
        }
        assert!(
            d.decode(br#"{"contributors":[],"top":{"members":[]}}"#)
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        Directory::Supporters
            .load(&net::client(2), &AtomicBool::new(false))
            .is_err()
    );
}
#[test]
#[ignore = "Run the test binary alongside approved notices using notices_package.py"]
fn packaged_fixture() {
    let root = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let list = Catalog::packaged().unwrap();
    let index: Vec<Value> =
        serde_json::from_slice(&fs::read(root.join("licenses/crates.json")).unwrap()).unwrap();
    let mut unique = BTreeSet::new();
    let mut parts = 0;
    let mut text_bytes = 0;
    assert!(!list.partial());
    assert_eq!(list.entries().len(), index.len() + 6);
    for i in 0..6 {
        let text = list.text(i).unwrap();
        assert!(!text.contains("PRIVATE-SENTINEL"));
        text_bytes += text.len();
    }
    for (i, row) in index.iter().enumerate() {
        let entry = &list.entries()[i + 6];
        assert_eq!(
            entry.title,
            format!(
                "{} {}",
                row["name"].as_str().unwrap(),
                row["version"].as_str().unwrap()
            )
        );
        assert_eq!(entry.subtitle, row["license"].as_str().unwrap());
        let text = list.text(i + 6).unwrap();
        text_bytes += text.len();
        let start = parts;
        for field in ["texts", "upstream_texts", "source_notices"] {
            for id in row[field].as_object().into_iter().flat_map(|o| o.values()) {
                let id = id.as_str().unwrap();
                assert!(id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()));
                let target = fs::read(root.join(format!("licenses/texts/{id}.txt"))).unwrap();
                assert_eq!(digest(&target), id);
                assert!(
                    text.contains(
                        std::str::from_utf8(&target)
                            .unwrap()
                            .trim_start_matches('\u{feff}')
                    )
                );
                unique.insert(id);
                parts += 1;
            }
        }
        assert!(parts > start);
    }
    assert!(!list.partial());
    // A mid-session sharing violation reports partial until a successful refresh.
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("NOTICE.md"))
        .unwrap();
    assert!(list.text(1).is_err() && list.partial());
    drop(lock);
    assert!(list.text(1).is_ok());
    assert!(!Catalog::packaged().unwrap().partial());
    println!(
        "NOTICE_METRICS {}",
        json!({"entries":list.entries().len(),"crates":index.len(),"unique":unique.len(),"references":parts,"text_bytes":text_bytes})
    );
}
#[test]
#[ignore = "Only run with the synthetic loopback server operated by notices_package.py"]
fn directory_fixture() {
    net::isolate();
    let alive = AtomicBool::new(true);
    let client = net::client(4);
    assert!(
        Directory::Contributors
            .load(&client, &AtomicBool::new(false))
            .is_err()
    );
    let people = Directory::Contributors.load(&client, &alive).unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].name, "Fixture");
    for _ in 0..3 {
        let error = Directory::Supporters.load(&client, &alive).err().unwrap();
        assert!(!error.contains("PRIVATE") && !error.contains("127.0.0.1"));
    }
    let people = Directory::Supporters.load(&client, &alive).unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].name, "ნინო");
}
