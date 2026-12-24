use kinno_windows::{
    home_preferences as home,
    model::{Addon, Data, Shelf},
    providers::{self, Catalog},
};
use serde_json::json;

#[test]
fn reset_preserves_unsupported_shelf_even_with_a_catalog_shaped_key() {
    let mut d = Data::default();
    let key = "local:custom:favorites";
    let custom = json!({"key":key,"enabled":false,"customTitle":"Private",
        "order":5,"heroSourceEnabled":false,"future":{"style":"compact"}});
    let p = d.active_mut();
    p.shelves.push(Shelf {
        source: "local".into(),
        id: key.into(),
        title: "Private".into(),
        hidden: true,
        exclude_hero: true,
        ..Default::default()
    });
    home::migrate(p, &json!([custom])).unwrap();
    let before = p.clone();
    home::reset(&mut d).unwrap();
    assert!(d.active() == &before);
}

#[test]
fn returning_provider_projects_default_order_without_reactivating_stale_edits() {
    let mut d = Data::default();
    d.active_mut().addons.push(Addon {
        id: "fixture".into(),
        manifest: "https://fixture.invalid/manifest.json".into(),
        enabled: false,
        catalogs: ["Trending Movies", "Trending (Movies)", "Drama"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| Catalog {
                name: name.into(),
                id: i.to_string(),
                kind: "movie".into(),
                home: true,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    let slot = d.add("Other").unwrap();
    d.switch(slot).unwrap();
    let p = d.active_mut();
    p.inherited_addons = true;
    p.identity.remote_index = Some(slot);
    home::migrate(
        p,
        &json!([
            {"key":"fixture:movie:1","enabled":false,"customTitle":"Alias","order":0,"future":[9]},
            {"key":"fixture:movie:2","heroSourceEnabled":true,"order":1}
        ]),
    )
    .unwrap();
    let original = d.clone();
    assert!(home::reset(&mut d).is_err());
    assert!(d == original);
    d.active_mut().admitted = true;
    home::reset(&mut d).unwrap();
    assert!(d.profiles[0] == original.profiles[0]);
    assert!(d.active().shelves.is_empty());
    assert!(
        home::sync_payload(&d).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    d.profiles[0].addons[0].enabled = true;
    providers::order(&mut d);
    let shelves = &d.active().shelves;
    assert_eq!(
        shelves
            .iter()
            .map(|s| s.catalog.as_str())
            .collect::<Vec<_>>(),
        ["0", "1", "2"]
    );
    assert!(
        shelves
            .iter()
            .all(|s| !s.hidden && s.title == s.default_title)
    );
    assert!(!shelves[0].duplicate && shelves[1].duplicate);
    assert!(!shelves[0].exclude_hero && !shelves[1].exclude_hero && shelves[2].exclude_hero);
    providers::save_shelves(d.active_mut()).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&d.active().settings["items"]).unwrap();
    assert_eq!(saved[1]["future"], json!([9]));
}
