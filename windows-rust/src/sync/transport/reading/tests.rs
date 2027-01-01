use super::*;

fn checked(progress: Vec<Value>) -> (Remote, Profile) {
    let mut account = Account::default();
    account.base = "http://127.0.0.1:1".into();
    account.user = "synthetic-owner".into();
    let mut p = Profile::new(1, "Test");
    p.account = Some(account.clone());
    p.identity.managed = true;
    p.identity.owner = account.user.clone();
    p.identity.server = account.base.clone();
    p.identity.remote_index = Some(3);
    p.admitted = true;
    (
        Remote {
            incomplete: Incomplete::default(),
            session: Session {
                slot: 3,
                account,
                write_identity: None,
            },
            progress,
            watched: vec![],
            library: vec![],
            sets: None,
        },
        p,
    )
}

fn row(id: &str) -> Value {
    json!({"content_id":id,"content_type":"movie","video_id":id,"position":30000,"duration":240000,"last_watched":1700000000u64})
}

#[test]
fn same_snapshot_key_and_time_prefers_highest_position_then_duration() {
    let mut first = row("timing");
    let mut second = first.clone();
    second["position"] = json!(54000);
    let mut third = second.clone();
    third["duration"] = json!(280000);
    first["name"] = json!("Retained");
    let mut older = third.clone();
    older["last_watched"] = json!(1699999999);
    older["position"] = json!(145000);
    let mut rows = vec![first, second, third, older];
    for _ in 0..4 {
        let (snap, mut p) = checked(rows.clone());
        snap.apply_snapshot(&mut p).unwrap();
        let value = &p.progress["movie:timing|timing"];
        assert_eq!((value.position_ms, value.duration_ms), (54000, 280000));
        assert_eq!(p.titles[0].name, "Retained");
        assert!(p.replica.incomplete.clear());
        rows.rotate_left(1);
    }
}

#[test]
fn rejection_reasons_are_disjoint_and_ephemeral_for_a_mixed_snapshot() {
    let mut rows = vec![json!({}), row("accepted")];
    for (field, value) in [
        ("content_type", Value::Null),
        ("content_type", json!("foreign-private-type")),
        ("content_type", json!("cloud")),
        ("content_id", json!("srv1:reserved")),
        ("video_id", json!("not|valid")),
        ("season", json!(-3)),
        ("progress_key", json!("key\nvalue")),
        ("last_watched", json!("private-date")),
        ("position", json!(-44)),
        ("duration", json!(-48)),
    ] {
        let mut item = row("omitted");
        item[field] = value;
        rows.push(item)
    }
    // A short placeholder cannot establish completion.
    let mut short = row("omitted");
    short["duration"] = json!(29000);
    rows.push(short);
    for number in [1, 2] {
        let mut item = row("coordinate");
        item["content_type"] = json!("series");
        item["season"] = json!(3);
        item["episode"] = json!(number);
        rows.push(item)
    }
    for id in ["object-a", "object-b"] {
        let mut item = row(id);
        item["progress_key"] = json!("duplicate");
        rows.push(item)
    }
    for id in ["one", "two"] {
        let mut item = row("alias");
        item["video_id"] = json!(id);
        rows.push(item)
    }
    let (mut snap, mut p) = checked(rows);
    snap.watched
        .push(json!({"content_type":"movie","content_id":"broken|key"}));
    snap.library.push(json!({}));
    snap.incomplete.collections = 2;
    snap.apply_snapshot(&mut p).unwrap();
    assert_eq!(p.progress.len(), 2);
    let faults = p.replica.incomplete;
    assert_eq!(faults.progress, 17);
    assert_eq!(
        faults.progress_reasons(),
        json!({
            "empty_row":1,"missing_type":1,"unsupported_type":1,"cloud_type":1,"content_id":1,
            "coordinates":1,"progress_key":1,"video_id":1,"timestamp":1,"position":1,"duration":1,
            "past_duration":1,"video_conflict":2,"key_conflict":2,"alias":1,"unclassified":0
        })
    );
    assert_eq!(
        json!(faults),
        json!({"progress":17,"watched":1,"saved":1,"collections":2})
    );
    let restored: Replica = serde_json::from_value(json!(p.replica)).unwrap();
    assert!(restored == p.replica);
    assert_eq!(restored.incomplete.progress_reasons()["unclassified"], 17);
    assert!(!restored.incomplete.clear());
    assert!(Replica::enable(&mut p).is_err());
}

#[test]
fn diagnostics_are_scoped_and_reset_on_a_verified_retry() {
    let (r, mut p) = checked(vec![json!({}), row("valid")]);
    p.identity.remote_index = Some(2);
    assert!(r.apply_snapshot(&mut p).is_err());
    assert!(p.replica.incomplete.clear() && p.progress.is_empty());
    p.identity.remote_index = Some(3);
    checked(vec![json!({}), row("valid")])
        .0
        .apply_snapshot(&mut p)
        .unwrap();
    assert_eq!(p.replica.incomplete.progress_reasons()["empty_row"], 1);
    checked(vec![row("valid")])
        .0
        .apply_snapshot(&mut p)
        .unwrap();
    assert!(p.replica.incomplete.clear());
    assert!(
        p.replica
            .incomplete
            .progress_reasons()
            .as_object()
            .unwrap()
            .values()
            .all(|n| n == 0)
    );
}

fn overrun(id: &str) -> Value {
    let mut r = row(id);
    r["position"] = json!(240180);
    r
}

#[test]
fn legacy_end_is_read_only_and_a_correction_at_the_same_time_wins() {
    let (snap, mut p) = checked(vec![overrun("end")]);
    let key = "movie:end|end";
    snap.apply_snapshot(&mut p).unwrap();
    let end = &p.progress[key];
    assert_eq!(
        (end.position_ms, end.duration_ms, end.resume()),
        (240000, 240000, 0.)
    );
    assert!(end.completed && provisional(&p, key, end));
    assert_eq!(p.replica.observed[key].position_ms, 240180);
    assert_eq!(p.replica.incomplete.progress_reasons()["past_duration"], 1);
    assert!(p.pending.is_empty() && p.conflicts.is_empty() && Replica::enable(&mut p).is_err());
    p.replica = serde_json::from_value(json!(p.replica)).unwrap();
    assert!(Replica::enable(&mut p).is_err());
    assert!(p.replica.incomplete.only_recovered());
    checked(vec![overrun("end")]).0.apply_snapshot(&mut p).unwrap();
    assert!(p.replica.incomplete.only_recovered());
    checked(vec![row("end")]).0.apply_snapshot(&mut p).unwrap();
    assert_eq!(p.progress[key].resume(), 30.);
    assert!(p.replica.incomplete.clear() && !p.replica.enabled && p.pending.is_empty());
    assert!(!past_end(&p.replica.observed[key]));
}

#[test]
fn end_sample_rounding_does_not_block_profile_sync() {
    for excess in [3, 4, 8, 9, 10] {
        let mut sample = row("rounded");
        sample["position"] = json!(240000 + excess);
        let (snap, mut p) = checked(vec![sample]);
        snap.apply_snapshot(&mut p).unwrap();
        assert!(p.replica.incomplete.clear());
        let v = &p.progress["movie:rounded|rounded"];
        assert!(v.completed && v.position_ms == v.duration_ms);
        assert!(p.pending.is_empty() && !p.replica.enabled);
        let mut remote = checked(vec![row("rounded")]).0;
        remote.progress[0]["position"] = json!(240000 + excess);
        remote.integrate(&mut p, false).unwrap();
        assert!(p.pending.is_empty() && p.conflicts.is_empty());
    }
    let mut larger = row("larger");
    larger["position"] = json!(240011);
    let (snap, mut p) = checked(vec![larger]);
    snap.apply_snapshot(&mut p).unwrap();
    assert!(!p.replica.incomplete.clear());
}

#[test]
fn existing_watched_records_cover_overruns_without_rewriting_or_enabling_sync() {
    let (snap, mut p) = checked(vec![overrun("seen")]);
    let key = "movie:seen|seen";
    let watched = Progress { completed: true, updated_ms: 42, ..Default::default() };
    p.progress.insert(key.into(), watched.clone());
    snap.apply_snapshot(&mut p).unwrap();
    assert!(p.replica.incomplete.only_recovered());
    assert!(p.progress[key] == watched);
    assert!(p.pending.is_empty() && Replica::enable(&mut p).is_err());
    let (mixed, _) = checked(vec![overrun("seen"), Value::Null]);
    mixed.apply_snapshot(&mut p).unwrap();
    assert!(!p.replica.incomplete.only_recovered());
    assert_eq!(p.replica.incomplete.progress, 2);
}

#[test]
fn legacy_end_never_replaces_a_real_position_or_disambiguates_an_alias() {
    let key = "movie:kept|kept";
    for rows in [
        vec![overrun("kept"), row("kept")],
        vec![row("kept"), overrun("kept")],
    ] {
        let (snap, mut p) = checked(rows);
        snap.apply_snapshot(&mut p).unwrap();
        assert_eq!(p.progress[key].resume(), 30.);
        let mut later = overrun("kept");
        later["last_watched"] = json!(1700000010);
        checked(vec![later]).0.apply_snapshot(&mut p).unwrap();
        assert_eq!(p.progress[key].resume(), 30.);
        assert!(p.pending.is_empty() && !p.replica.incomplete.clear());
        assert!(!p.replica.incomplete.only_recovered());
    }
    let mut duplicate = overrun("conflict");
    duplicate["video_id"] = json!("different");
    let (snap, mut p) = checked(vec![duplicate, overrun("conflict")]);
    snap.apply_snapshot(&mut p).unwrap();
    assert!(p.progress.is_empty() && p.replica.incomplete.progress == 2);
}

#[test]
fn unchecked_sync_still_rejects_past_duration_and_never_creates_a_plan() {
    let (snap, mut p) = checked(vec![overrun("end")]);
    assert!(snap.integrate(&mut p, false).is_err());
    assert!(p.progress.is_empty() && p.pending.is_empty());
}
