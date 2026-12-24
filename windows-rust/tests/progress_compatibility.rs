//! Public persistence contract for the read-only progress diagnostics.
use kinno_windows::{
    model::{Data, Profile},
    sync::Incomplete,
};
use serde_json::{Value, json};

#[test]
fn old_profiles_preserve_totals_without_inventing_reasons_or_trusting_imported_counters() {
    let totals = json!({"progress":4,"saved":1,"watched":0,"collections":2});
    let mut supplied = totals.clone();
    supplied["reasons"] = json!([4]);
    supplied["progress_reasons"] = json!({"video_conflict":4});
    let counts: Incomplete = serde_json::from_value(supplied).unwrap();
    assert_eq!(json!(counts), totals);
    assert!(!counts.clear());
    assert_eq!(counts.progress_reasons()["unclassified"], 4);
    assert_eq!(counts.progress_reasons()["video_conflict"], 0);
    let mut d = Data::default();
    d.profiles.push(Profile::new(2, "Separate"));
    d.active_mut().replica.incomplete = counts;
    let serialized = serde_json::to_vec(&d).unwrap();
    let loaded: Data = serde_json::from_slice(&serialized).unwrap();
    loaded.validate().unwrap();
    assert!(d == loaded);
    assert_eq!(loaded.active().replica.incomplete, counts);
    assert!(loaded.profiles[1].replica.incomplete.clear());
    let value: Value = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(value["profiles"][0]["replica"]["incomplete"], totals);
    assert!(value["profiles"][1]["replica"].get("incomplete").is_none());
}
