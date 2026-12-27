use super::*;

#[test]
fn versions_are_exact_unsigned_stable_triplets() {
    assert!(triplet("1.10.0").unwrap() > triplet("1.9.99").unwrap());
    for invalid in [
        "1",
        "1.2",
        "1.02.0",
        "-1.0.0",
        "+1.0.0",
        "1.2.3.4",
        "1.2.0-alpha",
        "1.2.0+debug",
        "1.2.0 ",
        "1.2.3/abc",
        "1.2.4294967296",
    ] {
        assert!(triplet(invalid).is_err());
    }
}
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    os::windows::process::CommandExt,
    thread,
};
const NEXT: &str = "99.8.7";
const BYTES: &[u8] = b"Synthetic update. Never execute.";
fn latest() -> Value {
    json!({"tag_name":format!("v{NEXT}"),"draft":false,"prerelease":false,
        "assets":[{"name":filename(NEXT),"browser_download_url":canonical(NEXT),"state":"uploaded",
        "size":BYTES.len(),"digest":format!("sha256:{:x}",Sha256::digest(BYTES))}]})
}
fn parsed(data: &Value) -> Result<Option<Release>> {
    parse(data.to_string().as_bytes(), "1.2.0", None)
}
fn release() -> Release {
    parsed(&latest()).unwrap().unwrap()
}
#[test]
fn reject_untrusted_metadata_without_touching_a_file() {
    let good = latest();
    let mut data = good.clone();
    for version in ["v1.2.0", "v1.1.99"] {
        data["tag_name"] = json!(version);
        assert!(parsed(&data).unwrap().is_none());
    }
    for (key, value) in [
        ("tag_name", json!("99.8.7")),
        ("draft", json!(true)),
        ("prerelease", json!(true)),
        ("assets", json!([])),
        ("assets", json!([good["assets"][0], good["assets"][0]])),
    ] {
        let mut invalid = good.clone();
        invalid[key] = value;
        assert!(parsed(&invalid).is_err());
    }
    for (key, value) in [
        ("name", json!("Setup.exe")),
        (
            "browser_download_url",
            json!(canonical(NEXT) + "?token=sensitive"),
        ),
        ("state", json!("open")),
        ("size", json!(0)),
        ("size", json!(MAX_BYTES + 1)),
        ("digest", Value::Null),
        ("digest", json!("sha256:abc")),
        ("digest", json!(format!("sha256:{}", "x".repeat(64)))),
    ] {
        let mut invalid = good.clone();
        invalid["assets"][0][key] = value;
        assert!(parsed(&invalid).is_err());
    }
    assert_eq!(release().version(), NEXT);
    assert_eq!(release().size(), BYTES.len() as u64);
}
#[test]
fn redirects_are_restricted_and_errors_do_not_include_query_parameters() {
    let r = release();
    assert!(r.redirect("https://release-assets.githubusercontent.com/github-production-release-asset/123?token=sensitive").is_ok());
    for path in [
        "http://release-assets.githubusercontent.com/file",
        "https://release-assets.githubusercontent.com:444/file",
        "https://release-assets.githubusercontent.com@invalid.invalid/file",
        "https://release-assets.githubusercontent.com.invalid.invalid/file",
        "https://github.com/another/project/file",
        "https://user@github.com/file",
        "/relative",
        "file:///C:/bad",
        "https://release-assets.githubusercontent.com/file#bad",
    ] {
        let result = r.redirect(&(path.to_owned() + "?token=sensitive"));
        assert!(!result.err().unwrap().contains("sensitive"));
    }
}
fn serve(responses: Vec<(String, Vec<u8>)>) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let runner = thread::spawn(move || {
        for (expected, body) in responses {
            let start = std::time::Instant::now();
            let mut stream = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut input = BufReader::new(&stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), format!("GET {expected} HTTP/1.1"));
            loop {
                line.clear();
                input.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                let name = line.split_once(':').unwrap().0.to_ascii_lowercase();
                assert!(!matches!(
                    name.as_str(),
                    "cookie" | "authorization" | "proxy-authorization"
                ));
            }
            write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nSet-Cookie: ignored=yes\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    (port, runner)
}
fn route() -> String {
    canonical(NEXT)
        .strip_prefix("https://github.com")
        .unwrap()
        .to_string()
}

#[test]
fn loopback_stages_verified_bytes_repairs_cache_and_cannot_be_launched() {
    let alive = AtomicBool::new(true);
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let (port, worker) = serve(vec![
        (LATEST.into(), latest().to_string().into_bytes()),
        (route(), BYTES.to_vec()),
        (route(), BYTES.to_vec()),
    ]);
    let r = probe(Some(port), &alive).unwrap().unwrap();
    let ready = files::stage(&r, root, &alive).unwrap();
    assert!(ready.review_only());
    assert!(ready.verify(&alive).is_err());
    let verified = files::verify(&ready, &alive).unwrap();
    let path = verified.path().to_owned();
    assert_eq!(path.extension().unwrap(), "fixture");
    assert_eq!(fs::read(&path).unwrap(), BYTES);
    drop(verified);
    let mut bad = BYTES.to_vec();
    bad[0] ^= 1;
    fs::write(&path, bad).unwrap();
    assert!(files::verify(&ready, &alive).is_err());
    files::stage(&r, root, &alive).unwrap();
    worker.join().unwrap();
    files::stage(&r, root, &alive).unwrap();
    assert_eq!(fs::read(path).unwrap(), BYTES);
}

#[test]
fn guard_holds_file_and_directories_and_refuses_tamper_or_hard_links() {
    let scratch = tempfile::tempdir().unwrap();
    let alive = AtomicBool::new(true);
    let mut ready = Ready {
        root: scratch.path().into(),
        release: release(),
    };
    let dir = ready.root.join("updates");
    fs::create_dir(&dir).unwrap();
    let path = dir.join(filename(NEXT));
    fs::write(&path, BYTES).unwrap();
    // Even a matching digest cannot turn text into an installer.
    assert!(ready.verify(&alive).is_err());
    let part = path.with_extension("part");
    ready.release.size = fs::copy(std::env::current_exe().unwrap(), &part).unwrap();
    ready.release.digest = format!("{:x}", Sha256::digest(fs::read(&part).unwrap()));
    files::executable(&part, false).unwrap();
    fs::rename(&part, &path).unwrap();
    let guard = ready.verify(&alive).unwrap();
    assert_eq!(guard.path(), path);
    assert!(fs::write(&path, b"different").is_err());
    assert!(fs::rename(&dir, scratch.path().join("moved")).is_err());
    assert!(fs::remove_file(&path).is_err());
    drop(guard);
    let alias = dir.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(ready.verify(&alive).is_err());
    fs::remove_file(alias).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all(b"XX")
        .unwrap();
    assert!(ready.verify(&alive).is_err());
    fs::write(&path, b"small").unwrap();
    assert!(ready.verify(&alive).is_err());
}

#[test]
fn junction_is_rejected_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let result=std::process::Command::new("powershell.exe").creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:KINNO_TEST_LINK -Target $env:KINNO_TEST_TARGET | Out-Null"])
        .env("KINNO_TEST_LINK",root.path().join("updates")).env("KINNO_TEST_TARGET",foreign.path()).status().unwrap();
    assert!(result.success());
    let mut r = release();
    r.fixture = Some(1);
    let failure = files::stage(&r, root.path(), &AtomicBool::new(true))
        .err()
        .unwrap();
    assert!(failure.contains("folder"));
    assert_eq!(foreign.path().read_dir().unwrap().count(), 0);
}

#[test]
fn short_long_and_wrong_downloads_leave_no_partial_file_and_cancellation_stops_work() {
    let scratch = tempfile::tempdir().unwrap();
    let alive = AtomicBool::new(true);
    let mut r = release();
    assert!(files::stage(&r, scratch.path(), &AtomicBool::new(false)).is_err());
    assert_eq!(scratch.path().read_dir().unwrap().count(), 0);
    for data in [
        vec![0u8; BYTES.len() + 1],
        vec![0u8; BYTES.len() - 1],
        vec![0u8; BYTES.len()],
    ] {
        let (port, worker) = serve(vec![(route(), data)]);
        r.fixture = Some(port);
        assert!(files::stage(&r, scratch.path(), &alive).is_err());
        worker.join().unwrap();
        assert_eq!(
            scratch
                .path()
                .join("updates/review")
                .read_dir()
                .unwrap()
                .count(),
            0
        );
    }
}
