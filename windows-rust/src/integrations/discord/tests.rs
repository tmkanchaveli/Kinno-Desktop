//! Synthetic data and one unique local pipe per test. Real IPC paths are
//! unreachable in cfg(test), even if a test forgets to supply a suffix.
use super::*;
use crate::model::Episode;
use serde_json::{Value, json};

pub(super) const ID: &str = "10000000000000001";
pub(super) fn sample() -> Title {
    Title {
        name: "Camera test".into(),
        kind: "series".into(),
        provider: "fixture".into(),
        id: "synthetic".into(),
        episodes: vec![Episode {
            id: "private-id".into(),
            season: 1,
            number: 4,
            title: "Night game".into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn activity(value: Snapshot) -> Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn opt_in_and_fixture_boundaries() {
    for id in [
        "",
        "1",
        "00000000000000000",
        "-10000000000000001",
        "18446744073709551616",
        "not-an-id",
    ] {
        assert!(!valid_id(id))
    }
    assert!(valid_id(ID));
    assert!(ipc::Destination::Desktop.path(0).is_none());
    for suffix in [
        None,
        Some(""),
        Some("discord-ipc-1"),
        Some("../unrelated"),
        Some("ABCDEF0123456789ABCDEF0123456789"),
    ] {
        let mut presence = Presence::new(suffix);
        assert_eq!(presence.status(), Status::Off);
        assert!(presence.publish(ID, 1, Snapshot::idle()).is_err());
        assert_eq!(presence.status(), Status::Unavailable);
        presence.clear();
        assert_eq!(presence.status(), Status::Off)
    }
}

#[test]
fn snapshots_use_watching_type_seconds_and_safe_display_fields() {
    let mut title = sample();
    assert_eq!(
        activity(Snapshot::idle()),
        json!({"type":3,"details":"Browsing Kinno"})
    );
    assert_eq!(
        activity(Snapshot::browsing("live")),
        json!({"type":3,"details":"Browsing Live TV"})
    );
    assert_eq!(
        activity(Snapshot::details(&title)),
        json!({"type":3,"details":"Viewing Camera test"})
    );
    title.poster = "https://image.tmdb.org/t/p/w500/GeneratedArtwork0123456.jpg".into();
    let before = now() / 1000;
    let run = Snapshot::player(&title, 0, true, 12500, 74000);
    assert!(run.same(&Snapshot::player(&title, 0, true, 12400, 74000)));
    assert!(!run.same(&Snapshot::player(&title, 0, true, 22400, 74000)));
    let payload = activity(run);
    assert_eq!(payload["name"], "Camera test");
    assert_eq!(payload["details"], "Camera test");
    assert_eq!(payload["state"], "S1, E4: Night game");
    assert_eq!(payload["assets"]["large_image"], title.poster);
    let start = payload["timestamps"]["start"].as_u64().unwrap();
    assert!((before - 13..=now() / 1000 - 12).contains(&start));
    assert_eq!(payload["timestamps"]["end"], start + 74);
    let pause = activity(Snapshot::player(&title, 0, false, 12500, 74000));
    assert!(pause.get("timestamps").is_none());
    assert_eq!(pause["state"], "S1, E4: Night game • Paused");
    title.episodes[0].number = 0;
    assert_eq!(
        activity(Snapshot::player(&title, 0, false, 0, 0))["state"],
        "Paused"
    );
    let live = activity(Snapshot::player(&title, 0, true, 0, 0));
    assert!(live.get("state").is_none() && live["timestamps"].get("end").is_none());
    assert!(!live.to_string().contains("private-id"));
}

#[test]
fn paths_future_titles_and_untrusted_images_never_cross_ipc() {
    let idle = activity(Snapshot::idle());
    assert_eq!(activity(Snapshot::browsing("Private search")), idle);
    for name in [
        r"C:\private\title.mp4",
        r"\\server\share",
        "http://secret.invalid/foo",
        "Authorization: hidden",
        "name?apikey=hidden",
        "user@example.test",
        "Secret.mp4",
        "magnet:private",
    ] {
        let mut title = sample();
        title.name = name.into();
        assert_eq!(activity(Snapshot::details(&title)), idle);
        assert_eq!(activity(Snapshot::player(&title, 0, true, 0, 0)), idle);
    }
    for art in [
        "http://image.tmdb.org/t/p/w500/notpublic123.jpg",
        "https://image.tmdb.org.evil.test/t/p/w500/whatever.jpg",
        "https://image.tmdb.org/t/p/w500/poster0123456.jpg?token=hidden",
        "https://image.tmdb.org/t/p/w500/../secret.jpg",
        "file:///C:/image.jpg",
    ] {
        let mut title = sample();
        title.poster = art.into();
        assert!(
            activity(Snapshot::player(&title, 0, true, 0, 0))
                .get("assets")
                .is_none()
        )
    }
    for mut title in [
        Title {
            provider: "local".into(),
            ..sample()
        },
        Title {
            year: "2100".into(),
            ..sample()
        },
        Title {
            released: "2100-05-04".into(),
            ..sample()
        },
    ] {
        assert_eq!(activity(Snapshot::details(&title)), idle);
        title.episodes[0].unavailable = true;
        assert_eq!(activity(Snapshot::player(&title, 0, true, 0, 0)), idle)
    }
    let mut title = sample();
    title.episodes[0].released = "2100-06-01".into();
    assert_eq!(activity(Snapshot::player(&title, 0, true, 0, 0)), idle)
}
