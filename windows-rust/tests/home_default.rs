use kinno_windows::{
    model::{Data, Profile},
    net,
    prefs::Key,
    tmdb,
};
use serde_json::json;

const RECEIPT: &str = "kinno.discovery.received.v1";

#[test]
fn discovery_is_scoped_and_manual_replacement_is_private() {
    net::isolate();
    let mut data = Data::default();
    for slot in 2..=3 {
        let mut p = Profile::new(slot, "Viewer");
        p.admitted = slot == 3;
        p.identity.managed = true;
        p.identity.owner = "owner".into();
        p.identity.server = "http://127.0.0.1:5555".into();
        p.identity.remote_index = Some(slot);
        p.identity.remote_id = format!("unique-{slot}");
        p.account = Some(
            serde_json::from_value(json!({
                "base":p.identity.server,"user":"owner","device":"device","client":"fixture"
            }))
            .unwrap(),
        );
        data.profiles.push(p);
    }
    data.profiles[1]
        .settings
        .insert(tmdb::CREDENTIAL.into(), "a".repeat(32));
    data.profiles[1]
        .settings
        .insert(RECEIPT.into(), "true".into());
    assert!(!tmdb::configured(&data)); // Guest
    data.active_slot = 3;
    assert!(tmdb::using_default(&data));
    assert!(!data.active().settings.contains_key(tmdb::CREDENTIAL));
    for change in 0..10 {
        let mut d = data.clone();
        let donor = &mut d.profiles[1];
        match change {
            0 => donor.locked = true,
            1 => donor.account.as_mut().unwrap().device = "other".into(),
            2 => donor.identity.owner = "other".into(),
            3 => donor.identity.server = "http://127.0.0.1:9090".into(),
            4 => donor.account.as_mut().unwrap().client = "other".into(),
            5 => donor.identity.remote_id = "unique-3".into(),
            6 => {
                donor
                    .settings
                    .insert(tmdb::CREDENTIAL.into(), "Bearer private".into());
            }
            7 => {
                donor.settings.remove(RECEIPT);
            }
            8 => d.active_mut().admitted = false,
            _ => d.active_mut().account = None,
        }
        assert!(!tmdb::configured(&d), "case {change}");
    }
    assert!(!Key::Live.on(&data) && !Key::Sports.on(&data));
    Key::Live.set(&mut data, Some("true")).unwrap();
    assert!(Key::Live.on(&data));
    tmdb::disconnect(&mut data);
    assert!(!tmdb::configured(&data) && tmdb::can_restore_default(&data));
    tmdb::use_home_default(&mut data).unwrap();
    assert!(tmdb::using_default(&data));
    tmdb::set_private_key(&mut data, "private");
    assert!(tmdb::configured(&data) && !tmdb::using_default(&data));
    tmdb::disconnect(&mut data);
    tmdb::use_home_default(&mut data).unwrap();
    data.active_slot = 2;
    tmdb::set_private_key(&mut data, &"b".repeat(32));
    data.active_slot = 3;
    assert!(!tmdb::configured(&data));
}
