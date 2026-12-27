//! Only generated capabilities, ephemeral loopback ports and disposable test roots.
use super::*;
use crate::{
    integrations::{Provider, callback},
    model::Profile,
};
use std::net::Shutdown;

fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let sender = TcpStream::connect_timeout(&listener.local_addr().unwrap(), WINDOW).unwrap();
    let (receiver, _) = listener.accept().unwrap();
    (sender, receiver)
}

fn packet(secret: &str, urls: &[&str]) -> Vec<u8> {
    let mut bytes = 1u32.to_be_bytes().to_vec();
    write_utf(&mut bytes, secret).unwrap();
    bytes.extend((urls.len() as u32).to_be_bytes());
    for url in urls {
        write_utf(&mut bytes, url).unwrap();
    }
    bytes
}

fn deliver(raw: &[u8], key: &str, tx: &SyncSender<Activation>, live: bool) -> bool {
    let (mut sender, reader) = pair();
    sender.write_all(raw).unwrap();
    sender.shutdown(Shutdown::Write).unwrap();
    let mut frame = Frame::new(&reader, Instant::now() + WINDOW);
    receive(&mut frame, key, tx, &AtomicBool::new(live)).unwrap_or(false)
}

#[test]
fn reject_incomplete_wrong_owner_overflow_and_shutdown_as_one_batch() {
    let key = nonce().unwrap();
    let valid = "nuvio://downloads";
    let (tx, rx) = mpsc::sync_channel(1);
    let good = packet(&key, &[valid]);
    let mut version = good.clone();
    version[3] = 3;
    for raw in [
        version,
        packet(&nonce().unwrap(), &[valid]),
        packet(&key, &[valid, "https://invalid.invalid/"]),
        packet(&key, &[valid; 9]),
        good[..good.len() - 1].to_vec(),
        packet(&key, &[&format!("nuvio://movie/{}", "a".repeat(8192))]),
    ] {
        assert!(!deliver(&raw, &key, &tx, true));
        assert!(rx.try_recv().is_err());
    }
    assert!(!deliver(&good, &key, &tx, false));
    assert!(rx.try_recv().is_err());
    assert!(deliver(&good, &key, &tx, true));
    assert!(!deliver(&packet(&key, &[]), &key, &tx, true));
    assert!(matches!(rx.try_recv(), Ok(Activation::Links(v)) if v == [valid]));
    assert!(deliver(&packet(&key, &[]), &key, &tx, true));
    assert!(matches!(rx.try_recv(), Ok(Activation::Links(v)) if v.is_empty()));
}

#[test]
fn fragments_and_reply_cannot_extend_the_original_deadline() {
    let (mut sender, reader) = pair();
    sender.write_all(b"12").unwrap();
    let deadline = Instant::now() + WINDOW;
    let mut f = Frame::new(&reader, deadline);
    assert_eq!(read::<1>(&mut f).unwrap(), *b"1");
    // The second byte is already buffered. An expired frame must not read it,
    // acknowledge it or extend the deadline even when data is available.
    let mut expired = Frame::new(&reader, Instant::now());
    assert_eq!(
        read::<1>(&mut expired).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(
        expired.write_all(&[1]).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(read::<1>(&mut f).unwrap(), *b"2");
}

#[test]
fn slow_partial_frame_releases_the_next_private_return() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("test");
    let Claim::Primary(owner) = Owner::acquire(&root, vec![]).unwrap() else {
        panic!()
    };
    let mut slow = TcpStream::connect_timeout(&owner.addr, WINDOW).unwrap();
    slow.write_all(&[0, 0, 0, 1, 0, 43]).unwrap();
    slow.set_read_timeout(Some(WINDOW * 3)).unwrap();
    // Progress on the socket must not buy another full timeout at each byte.
    let start = Instant::now();
    for _ in 0..5 {
        thread::sleep(WINDOW / 4);
        if slow.write_all(b"a").is_err() {
            break;
        }
    }
    let mut answer = [0];
    let ended = slow.read(&mut answer);
    assert!(
        matches!(ended, Ok(0))
            || ended.is_err_and(|e| matches!(
                e.kind(),
                io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
            ))
    );
    assert!(start.elapsed() < WINDOW * 2);
    assert!(matches!(
        Owner::acquire(&root, vec!["nuvio://downloads".into()]),
        Ok(Claim::Forwarded)
    ));
    assert_eq!(owner.messages().count(), 1);
}

fn approval(p: &mut Profile, provider: Provider) -> String {
    let raw = callback::begin(p, provider, "fixture-id", "fixture-secret").unwrap();
    let parsed = url::Url::parse(&raw).unwrap();
    let state = parsed.query_pairs().find(|(k, _)| k == "state").unwrap().1;
    match provider {
        Provider::AniList => format!("nuviofork://auth/anilist#access_token=fixture&state={state}"),
        Provider::Trakt => format!("nuvio://auth/trakt?code=fixture&state={state}"),
        Provider::Simkl => format!("nuvio://auth/simkl?code=fixture&state={state}"),
        _ => panic!(),
    }
}

fn returned(raw: &str) -> callback::Return {
    let Ok(Route::Callback(value)) = route(raw) else {
        panic!("invalid test return")
    };
    value
}

#[test]
fn cold_and_warm_duplicate_grants_are_consumed_once_after_protected_save() {
    use crate::storage::Store;
    for provider in [Provider::AniList, Provider::Trakt, Provider::Simkl] {
        for cold in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("review-data");
            let mut store = Store::open(&root).unwrap();
            let raw = store
                .edit(|d| Ok(approval(d.active_mut(), provider)))
                .unwrap();
            let batch = vec![raw.clone(), raw.clone()];
            let owner = if cold {
                drop(store);
                let Claim::Primary(owner) = Owner::acquire(&root, batch).unwrap() else {
                    panic!()
                };
                store = Store::open(&root).unwrap();
                owner
            } else {
                let Claim::Primary(owner) = Owner::acquire(&root, vec![]).unwrap() else {
                    panic!()
                };
                assert!(matches!(Owner::acquire(&root, batch), Ok(Claim::Forwarded)));
                owner
            };
            let Some(Activation::Links(items)) = owner.messages().next() else {
                panic!()
            };
            assert!(items.len() == 2 && items.iter().all(|link| link == &raw));
            let first = store
                .edit(|d| callback::take(d.active_mut(), returned(&items[0])))
                .unwrap()
                .unwrap();
            assert_eq!(first.provider(), provider);
            drop(first); // No token exchange or external service is involved.
            assert!(
                store
                    .edit(|d| callback::take(d.active_mut(), returned(&items[1])))
                    .is_err()
            );
            let endpoint = owner.endpoint.clone();
            drop(owner);
            drop(store);
            assert!(!endpoint.exists());
            assert!(
                fs::read(root.join("kinno.state"))
                    .unwrap()
                    .starts_with(crate::storage::PREFIX)
            );
            let mut reopened = Store::open(&root).unwrap();
            assert!(
                reopened
                    .edit(|d| callback::take(d.active_mut(), returned(&raw)))
                    .is_err()
            );
        }
    }
}

#[test]
fn all_three_pending_approvals_reject_expiry_wrong_owner_duplicates_and_replay() {
    for provider in [Provider::Trakt, Provider::Simkl, Provider::AniList] {
        let mut p = Profile::default();
        let raw = approval(&mut p, provider);
        let mut wrong = p.clone();
        wrong.identity.owner.push('x');
        assert!(callback::take(&mut wrong, returned(&raw)).is_err());
        wrong = p.clone();
        wrong.slot += 1;
        assert!(callback::take(&mut wrong, returned(&raw)).is_err());
        let mut data = serde_json::to_value(&p.tracking).unwrap();
        let pending = data["callbacks"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        pending["started"] = 0.into();
        let mut expired = p.clone();
        expired.tracking = serde_json::from_value(data).unwrap();
        assert!(!callback::pending(&expired, provider));
        assert!(callback::take(&mut expired, returned(&raw)).is_err());
        assert!(route(&format!("{raw}&st%61te=invalid")).is_err());
        assert!(callback::pending(&p, provider));
        let exchange = callback::take(&mut p, returned(&raw)).unwrap().unwrap();
        assert!(!callback::pending(&p, provider));
        assert!(callback::take(&mut p, returned(&raw)).is_err());
        drop(exchange);
        assert!(callback::take(&mut p, returned(&raw)).is_err());
    }
}
