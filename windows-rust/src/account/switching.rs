//! Exercise the same fresh, verified directory used by the native account page.
use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::atomic::AtomicBool,
};

fn fixture() -> (Data, Directory) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let account: Account = serde_json::from_value(json!({
        "base":format!("http://{}", listener.local_addr().unwrap()),
        "user":"owner", "device":"fixture", "client":"test", "access":"fixture",
        "expires":now()+600_000
    }))
    .unwrap();
    let worker = std::thread::spawn(move || {
        let rows = json!([
            {"id":"other-12345678","profile_index":2,"user_id":"owner","name":"Alex","pin_enabled":false},
            {"id":"target-12345678","profile_index":5,"user_id":"owner","name":"Alex","pin_enabled":false,
             "created_at":"2026-01-01T00:00:00Z"}
        ]);
        for (route, body) in [
            (
                "GET /auth/v1/user ",
                json!({"id":"owner","email":"test@example.test"}),
            ),
            ("POST /rest/v1/rpc/sync_pull_profiles ", rows),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = BufReader::new(&socket);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert!(line.starts_with(route));
            let mut chunked = false;
            loop {
                line.clear();
                request.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                chunked |= line
                    .trim()
                    .eq_ignore_ascii_case("transfer-encoding: chunked");
            }
            if route.starts_with("POST") {
                let expected = if chunked {
                    "2\r\n{}\r\n0\r\n\r\n"
                } else {
                    "{}"
                };
                let mut buf = vec![0; expected.len()];
                request.read_exact(&mut buf).unwrap();
                assert_eq!(buf, expected.as_bytes());
            }
            let body = body.to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let directory = Directory::resume(
        &kinno_windows::net::client(4),
        &AtomicBool::new(true),
        account.clone(),
    )
    .unwrap();
    worker.join().unwrap();
    let mut data = Data::default();
    let mut p = Profile::new(2, "Alex");
    p.identity.managed = true;
    p.identity.owner = account.user.clone();
    p.identity.server = account.base.clone();
    p.identity.remote_index = Some(5);
    p.identity.remote_id = "target-12345678".into();
    p.identity.created_at = "2026-01-01T00:00:00Z".into();
    p.account = Some(account);
    data.profiles.push(p);
    (data, directory)
}

#[test]
fn only_a_clicked_linked_portrait_continues_to_the_remote_index() {
    let (mut data, directory) = fixture();
    let root = tempfile::tempdir().unwrap();
    let mut page = AccountPage::default();
    assert!(page.open_viewer(&data, 1).is_err());
    assert!(page.open_viewer(&data, 6).is_err());
    page.open_viewer(&data, 2).unwrap();
    assert_eq!(
        page.discovered(directory.clone(), &data, root.path())
            .unwrap(),
        Some(5)
    );
    assert_eq!(data.active_slot, 1);
    assert!(data.active().account.is_none());
    // Startup and "Switch Kinno profile" must present the normal chooser.
    page.resume(2);
    assert_eq!(
        page.discovered(directory.clone(), &data, root.path())
            .unwrap(),
        None
    );
    assert!(page.choice.is_none() && page.direct.is_none() && page.directory.is_some());
    data.profiles[1].account = None;
    page.open_viewer(&data, 2).unwrap();
    assert!(page.direct.is_none());
    assert_eq!(
        page.discovered(directory, &data, root.path()).unwrap(),
        None
    );
}

#[test]
fn fresh_pin_and_lockout_override_local_state_and_back_clears_intent() {
    let (data, mut directory) = fixture();
    let root = tempfile::tempdir().unwrap();
    let mut page = AccountPage::default();
    directory.profiles[1].pin_enabled = true;
    page.open_viewer(&data, 2).unwrap();
    assert_eq!(
        page.discovered(directory.clone(), &data, root.path())
            .unwrap(),
        None
    );
    assert_eq!(page.choice, Some(5));
    assert!(focus::waiting_for("viewer-pin"));
    page.pin = "0000".into();
    assert!(!page.back());
    assert!(page.choice.is_none() && page.direct.is_none() && page.pin.is_empty());
    assert!(page.directory.is_none() && page.entry.is_none());

    directory.profiles[1] = serde_json::from_value(json!({
        "id":"target-12345678","profile_index":5,"user_id":"owner","name":"Alex",
        "pin_enabled":true,"created_at":"2026-01-01T00:00:00Z","pin_locked_until":"2099-01-01T00:00:00Z"
    })).unwrap();
    page.open_viewer(&data, 2).unwrap();
    let error = page.discovered(directory, &data, root.path()).unwrap_err();
    assert!(error.contains("locked"));
    page.direct_failure(error);
    assert!(page.directory.is_none() && page.opening.is_none() && page.choice.is_none());
    assert!(!page.back());
    assert!(page.direct.is_none() && page.error.is_none());
}

#[test]
fn stale_or_ambiguous_bindings_cannot_open_or_retarget() {
    let (data, directory) = fixture();
    let root = tempfile::tempdir().unwrap();
    for change in 0..7 {
        let mut stale = data.clone();
        let p = &mut stale.profiles[1];
        match change {
            0 => p.identity.remote_id = "replaced-12345678".into(),
            1 => p.identity.remote_index = Some(2),
            2 => p.identity.created_at.clear(),
            3 => {
                p.identity.owner = "different".into();
                p.account.as_mut().unwrap().user = "different".into();
            }
            4 => {
                p.identity.server = "https://other.invalid".into();
                p.account.as_mut().unwrap().base = "https://other.invalid".into();
            }
            5 => {
                let mut copy = p.clone();
                copy.slot = 3;
                stale.profiles.push(copy);
            }
            _ => p.identity.remote_index = Some(6),
        }
        let mut page = AccountPage::default();
        page.open_viewer(&stale, 2).unwrap();
        assert!(
            page.discovered(directory.clone(), &stale, root.path())
                .is_err()
        );
        assert!(page.directory.is_none() && page.opening.is_none());
    }
    let mut page = AccountPage::default();
    page.open_viewer(&data, 2).unwrap();
    let mut changed = data.clone();
    changed.profiles[1].account.as_mut().unwrap().device = "new-session".into();
    assert!(page.direct.as_ref().unwrap().profile(&changed).is_err());
    changed.profiles[1].account = None;
    assert!(page.direct.as_ref().unwrap().profile(&changed).is_err());
    assert!(!page.back());
    assert!(page.entry.is_none() && page.direct.is_none());
}
