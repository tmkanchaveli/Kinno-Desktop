//! Optional, read-only Home preferences for one verified remote viewer.
//! The caller verifies ownership and any PIN before this read, then confirms
//! the directory row again before committing the admission.
use super::{Account, host, viewers::Viewer};
use crate::{
    home_preferences,
    model::Profile,
    storage::{Properties, Result},
    tasks,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

const PLATFORM: &str = "home_catalog_shared";
const INVALID: &str = "The shared Home layout was unavailable. Local settings were kept.";
const CHANGED: &str = "This account or viewer changed. Refresh profiles and try again.";
const ITEMS: &str = "items";
const FLAGS: [(&str, &str); 2] = [
    ("show_catalog_type", "showCatalogType"),
    ("hide_unreleased_content", "hideUnreleasedContent"),
];

#[derive(Clone)]
pub(super) struct Layout {
    viewer: Viewer,
    base: String,
    device: String,
    settings: Properties,
}

impl Layout {
    pub(super) fn apply(&self, p: &mut Profile) -> Result<()> {
        let account = p.account.as_ref().ok_or(CHANGED)?;
        if p.needs_pin()
            || !p.admitted
            || account.expires_soon()
            || account.base != self.base
            || account.device != self.device
            || !self.viewer.matches(&p.identity, account)
            || p.identity.revision != self.viewer.updated_at
            || p.locked != self.viewer.pin_enabled
        {
            return Err(CHANGED.into());
        }
        // A stored list, even an empty one, represents an existing viewer's
        // local choice. Never replace or merge it on a subsequent sign-in.
        if p.settings.contains_key(ITEMS)
            || p.replica.collections_dirty
            || p.replica.collection_conflict.is_some()
        {
            return Ok(());
        }
        for (k, v) in &self.settings {
            p.settings.entry(k.clone()).or_insert_with(|| v.clone());
        }
        Ok(())
    }
}

pub(super) fn pull(
    account: &Account,
    agent: &ureq::Agent,
    active: &AtomicBool,
    row: &Viewer,
) -> Result<Option<Layout>> {
    tasks::check(active)?;
    if !(1..=6).contains(&row.profile_index)
        || row.wait() != 0
        || row.id.is_empty()
        || row.user_id.is_empty()
        || row.user_id != account.user
        || account.expires_soon()
        || account.access.is_empty()
        || account.client.is_empty()
        || account.device.is_empty()
        || agent.config().max_redirects() != 0
    {
        return Err(CHANGED.into());
    }
    // Only the admitted account origin and the fixed, read-only RPC are allowed.
    let origin = host(&account.base).map_err(|_| CHANGED)?;
    if origin.as_str().trim_end_matches('/') != account.base {
        return Err(CHANGED.into());
    }
    let data = account.rpc(
        agent,
        "sync_pull_home_catalog_settings",
        json!({"p_profile_id":row.profile_index, "p_platform":PLATFORM}),
    )?;
    tasks::check(active)?;
    let layout = decode(account, row, &data)?;
    tasks::check(active)?;
    Ok(layout)
}

fn decode(account: &Account, row: &Viewer, data: &Value) -> Result<Option<Layout>> {
    let raw = match data.as_array().map(Vec::as_slice) {
        Some([]) => return Ok(None),
        Some([raw]) => raw,
        _ => return Err(INVALID.into()),
    };
    if raw["profile_id"] != row.profile_index
        || raw
            .get("profile_index")
            .is_some_and(|v| v != row.profile_index)
        || ["user_id", "owner_id"]
            .iter()
            .any(|k| raw.get(*k).is_some_and(|v| v != &account.user))
        || raw.get("platform").is_some_and(|v| v != PLATFORM)
        || raw.get("profile_uuid").is_some_and(|v| v != &row.id)
        || raw
            .get("profile_created_at")
            .is_some_and(|v| v != &row.created_at)
        || raw
            .get("profile_updated_at")
            .is_some_and(|v| v != &row.updated_at)
    {
        return Err(CHANGED.into());
    }
    let settings = raw["settings_json"].as_object().ok_or(INVALID)?;
    let mut local = json!({});
    for (wire, key) in FLAGS {
        if let Some(value) = settings.get(wire) {
            local[key] = Value::Bool(value.as_bool().ok_or(INVALID)?);
        }
    }
    if let Some(items) = settings.get(ITEMS) {
        let items = items
            .as_array()
            .filter(|v| v.len() <= 2048)
            .ok_or(INVALID)?;
        let mut keys = BTreeSet::new();
        let mut rows = Vec::new();
        for item in items {
            let entry = serde_json::from_value::<Entry>(item.clone()).map_err(|_| INVALID)?;
            let Some(key) = entry.preference_key() else {
                continue;
            };
            if !safe(&key, 1024, account) || key.contains(['/', '?', '#', '=', '@']) {
                continue;
            }
            if !keys.insert(key.clone()) {
                return Err(INVALID.into());
            }
            let title = entry.custom_title.trim();
            let title = if safe(title, 160, account) { title } else { "" };
            rows.push(
                json!({"key":key,"order":entry.order,"enabled":entry.enabled,"customTitle":title}),
            );
        }
        if !rows.is_empty() {
            local[ITEMS] = Value::Array(rows);
        }
    }
    if local.as_object().is_none_or(|v| v.is_empty()) {
        return Ok(None);
    }
    // Reuse the local schema validator. Do not import defaults for fields
    // missing on the server, hero flags or unrelated settings.
    let mut scratch = Profile::default();
    home_preferences::migrate(&mut scratch, &local)?;
    scratch.settings.retain(|k, _| local.get(k).is_some());
    Ok(Some(Layout {
        viewer: row.clone(),
        base: account.base.clone(),
        device: account.device.clone(),
        settings: scratch.settings,
    }))
}

fn safe(s: &str, max: usize, account: &Account) -> bool {
    if s.chars().count() > max
        || s.contains("://")
        || s.contains('\\')
        || s.starts_with('/')
        || s.chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || [&account.client, &account.access, &account.refresh]
            .iter()
            .any(|v| !v.is_empty() && s.contains(v.as_str()))
    {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    ![
        "bearer ",
        "api_key",
        "apikey",
        "token=",
        "access_token",
        "sb_secret_",
        "sb_publishable_",
        "authorization:",
        "password=",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    key: String,
    #[serde(default)]
    addon_id: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    catalog_id: String,
    #[serde(default)]
    collection_id: String,
    #[serde(default)]
    is_collection: bool,
    #[serde(default)]
    custom_title: String,
    #[serde(default)]
    order: i32,
    #[serde(default = "enabled")]
    enabled: bool,
}
fn enabled() -> bool {
    true
}
impl Entry {
    fn preference_key(&self) -> Option<String> {
        let key = self.key.trim();
        if self.is_collection || key.starts_with("collection_") {
            let id = if key.is_empty() {
                self.collection_id.trim()
            } else {
                key.strip_prefix("collection_")?
            };
            if id.is_empty() || !self.collection_id.is_empty() && id != self.collection_id {
                return None;
            }
            return Some(format!("collection_{id}"));
        }
        let legacy = if key.is_empty() {
            format!("{}:{}:{}", self.addon_id, self.kind, self.catalog_id)
        } else {
            key.to_owned()
        };
        if legacy.starts_with("server:") || legacy.contains("://") || legacy.contains(['?', '#']) {
            return None;
        }
        let mut parts = legacy.splitn(3, ':');
        if (0..3).any(|_| parts.next().is_none_or(|v| v.trim().is_empty())) {
            return None;
        }
        Some(legacy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Data, now},
        net,
        service::viewers::Directory,
    };
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::{Arc, atomic::Ordering},
        thread,
        time::Duration,
    };

    fn account() -> Account {
        Account {
            user: "owner".into(),
            device: "isolated".into(),
            base: "https://example.invalid".into(),
            access: "local-example-access".into(),
            client: "local-example-project".into(),
            refresh: "local-example-refresh".into(),
            expires: now() + 600_000,
        }
    }

    fn row() -> Value {
        json!({"profile_index":1,"user_id":"owner","name":"One","id":"remote-one","pin_enabled":false,
          "created_at":"2024-04-01T01:02:03Z","updated_at":"2026-04-02T02:03:04Z"})
    }
    fn sample() -> Value {
        json!([{"profile_id":1,"settings_json":{
            "show_catalog_type":false,"future":true,"heroEnabled":false,
            "items":[
                {"key":"collection_networks","order":5,"custom_title":"Networks"},
                {"addon_id":"","type":"","catalog_id":"","is_collection":true,"collection_id":"genres",
                    "order":1,"custom_title":"Film / TV","enabled":true,"future":2},
                {"key":"collection_archive","enabled":false,"order":0},
                {"addon_id":"private","type":"other","catalog_id":"other","key":"org.test:series:abc:today","order":10},
                {"addon_id":"catalog","type":"movie","catalog_id":"popular","order":11}
            ]
        }}])
    }
    fn admitted() -> Profile {
        let mut p = Profile::new(4, "Guest slot");
        let r: Viewer = serde_json::from_value(row()).unwrap();
        let a = account();
        p.identity.managed = true;
        p.identity.owner = a.user.clone();
        p.identity.server = a.base.clone();
        p.identity.remote_id = r.id;
        p.identity.remote_index = Some(r.profile_index);
        p.identity.created_at = r.created_at;
        p.identity.revision = r.updated_at;
        p.admitted = true;
        p.account = Some(a);
        p
    }
    fn parse(blob: &Value) -> Result<Option<Layout>> {
        decode(&account(), &serde_json::from_value(row()).unwrap(), blob)
    }

    #[test]
    fn malformed_ambiguous_and_cross_scope_responses_are_inert() {
        assert!(parse(&json!([])).unwrap().is_none());
        assert!(
            parse(&json!([{"profile_id":1,"settings_json":{"items":[]}}]))
                .unwrap()
                .is_none()
        );
        let v = sample();
        for invalid in [
            json!({}),
            json!([v[0], v[0]]),
            json!([{"settings_json":{}}]),
            json!([{"profile_id":1,"settings_json":{"items":false}}]),
            json!([{"profile_id":1,"settings_json":{"show_catalog_type":"false"}}]),
        ] {
            assert!(parse(&invalid).is_err())
        }
        for (field, value) in [
            ("user_id", json!("other")),
            ("owner_id", json!("other")),
            ("profile_id", json!(2)),
            ("profile_index", json!(3)),
            ("profile_uuid", json!("other")),
            ("platform", json!("desktop")),
            ("profile_created_at", json!("other")),
            ("profile_updated_at", json!("later")),
        ] {
            let mut raw = v.clone();
            raw[0][field] = value;
            assert!(parse(&raw).is_err());
        }
        let mut duplicate = v.clone();
        duplicate[0]["settings_json"]["items"][0]["key"] = json!("collection_genres");
        assert!(parse(&duplicate).is_err());
        let mut invalid = v.clone();
        invalid[0]["settings_json"]["items"][0]["order"] = json!(2_147_483_648_i64);
        assert!(parse(&invalid).is_err());
    }

    #[test]
    fn scoped_projection_is_inert_and_keeps_only_recognized_flags_and_keys() {
        let mut raw = sample();
        let items = raw[0]["settings_json"]["items"].as_array_mut().unwrap();
        items.extend([
            json!({"key":"server:forbidden:catalog"}),
            json!({"key":"https://other.invalid/private/movie"}),
            json!({"key":"danger:movie:local-example-project"}),
            json!({"key":"collection_extra","custom_title":"local-example-access","auth":"local-example-refresh"})
        ]);
        let layout = parse(&raw).unwrap().unwrap();
        let mut p = admitted();
        p.settings.insert("heroEnabled".into(), "true".into());
        layout.apply(&mut p).unwrap();
        assert_eq!(p.settings.len(), 3);
        assert_eq!(p.settings["showCatalogType"], "false");
        assert_eq!(p.settings["heroEnabled"], "true");
        let stored = &p.settings[ITEMS];
        for forbidden in [
            "server:",
            "other.invalid",
            "local-example",
            "future",
            "heroSourceEnabled",
        ] {
            assert!(!stored.contains(forbidden));
        }
        let entries: Value = serde_json::from_str(stored).unwrap();
        assert_eq!(entries.as_array().unwrap().len(), 6);
        assert_eq!(entries[1]["key"], "collection_genres");
        assert_eq!(entries[1]["customTitle"], "Film / TV");
        assert_eq!(entries[2]["enabled"], false);
        assert_eq!(entries[3]["key"], "org.test:series:abc:today");
        assert_eq!(entries[4]["key"], "catalog:movie:popular");
        assert_eq!(entries[5]["customTitle"], "");
        assert!(p.addons.is_empty() && p.shelves.is_empty());
        let snapshot = p.settings.clone();
        layout.apply(&mut p).unwrap();
        assert_eq!(p.settings, snapshot);
    }

    #[test]
    fn changed_or_unadmitted_viewer_cannot_apply_a_delayed_reply() {
        let layout = parse(&sample()).unwrap().unwrap();
        for n in 0..10 {
            let mut p = admitted();
            match n {
                0 => p.admitted = false,
                1 => p.identity.remote_id = "other".into(),
                2 => p.identity.remote_index = Some(2),
                3 => p.identity.created_at.clear(),
                4 => p.identity.revision.clear(),
                5 => p.locked = true,
                6 => p.account.as_mut().unwrap().device.clear(),
                7 => p.account.as_mut().unwrap().user.clear(),
                8 => p.account.as_mut().unwrap().expires = 0,
                _ => p.account = None,
            }
            assert!(layout.apply(&mut p).is_err());
            assert!(p.settings.is_empty());
        }
    }

    #[test]
    fn edited_or_conflicted_layout_and_local_flags_survive() {
        let layout = parse(&sample()).unwrap().unwrap();
        for n in 0..3 {
            let mut p = admitted();
            match n {
                0 => {
                    p.settings.insert(ITEMS.into(), "[]".into());
                }
                1 => p.replica.collections_dirty = true,
                _ => p.replica.collection_conflict = Some(vec![]),
            }
            let before = p.settings.clone();
            layout.apply(&mut p).unwrap();
            assert_eq!(p.settings, before);
        }
        let mut p = admitted();
        p.settings.insert("showCatalogType".into(), "true".into());
        layout.apply(&mut p).unwrap();
        assert_eq!(p.settings["showCatalogType"], "true");
    }

    fn read(request: &TcpStream) -> (String, Value) {
        request
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = BufReader::new(request);
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        let target = line
            .trim_end()
            .strip_suffix(" HTTP/1.1")
            .unwrap()
            .to_owned();
        let mut length = 0;
        let mut auth = false;
        let mut key = false;
        loop {
            line.clear();
            input.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            let (header, value) = line.split_once(':').unwrap();
            match header.to_ascii_lowercase().as_str() {
                "authorization" => auth = value.trim() == "Bearer local-example-access",
                "apikey" => key = value.trim() == "local-example-project",
                "content-length" => length = value.trim().parse::<usize>().unwrap(),
                "cookie" | "proxy-authorization" => panic!("Unexpected header"),
                _ => {}
            }
        }
        assert!(auth && key && length < 4096);
        let mut raw = vec![0; length];
        input.read_exact(&mut raw).unwrap();
        let mut body = Vec::new();
        if line.as_bytes() == b"\r\n" && length == 0 && target.starts_with("POST ") {
            // ureq may use HTTP/1.1 chunking for send_json.
            loop {
                line.clear();
                input.read_line(&mut line).unwrap();
                let size = usize::from_str_radix(line.trim(), 16).unwrap();
                assert!(size + body.len() < 4096);
                if size == 0 {
                    break;
                }
                let mut chunk = vec![0; size + 2];
                input.read_exact(&mut chunk).unwrap();
                body.extend_from_slice(&chunk[..size]);
            }
            input.read_line(&mut line).unwrap();
        } else {
            body = raw
        }
        (
            target,
            if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            },
        )
    }
    fn exercise(mode: &'static str) -> Result<Data> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut a = account();
        a.base = format!("http://{}", listener.local_addr().unwrap());
        let active = Arc::new(AtomicBool::new(true));
        let done = Arc::new(AtomicBool::new(false));
        let signal = active.clone();
        let finished = done.clone();
        let worker = thread::spawn(move || {
            let mut layouts = 0;
            while !finished.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                let (route, body) = read(&socket);
                let mut code = 200;
                let reply = match route.as_str() {
                    "GET /auth/v1/user" => {
                        if layouts > 0 && mode == "revoked" {
                            code = 401
                        }
                        json!({"id":"owner","email":"one@example.test"})
                    }
                    "POST /rest/v1/rpc/sync_pull_profiles" => {
                        let mut v = row();
                        if layouts > 0 && mode == "changed" {
                            v["updated_at"] = json!("2026-04-04T00:00:00Z")
                        }
                        json!([v])
                    }
                    "POST /rest/v1/rpc/sync_pull_library"
                    | "POST /rest/v1/rpc/sync_pull_watch_progress"
                    | "POST /rest/v1/rpc/sync_pull_watched_items" => {
                        assert_eq!(body["p_profile_id"], 1);
                        json!([])
                    }
                    "POST /rest/v1/rpc/sync_pull_collections" => {
                        assert_eq!(body["p_profile_id"], 1);
                        let items=["networks","archive","genres","top"].map(|id|json!({
                            "id":id,"title":id,"pinToTop":id=="top","folders":[{"id":"A","title":"Tab","sources":[]}]
                        }));
                        json!([{"profile_id":1,"user_id":"owner","collections_json":items}])
                    }
                    "POST /rest/v1/rpc/sync_pull_home_catalog_settings" => {
                        layouts += 1;
                        assert_eq!(
                            body,
                            json!({"p_profile_id":1,"p_platform":"home_catalog_shared"})
                        );
                        match mode {
                            "cancel" => signal.store(false, Ordering::Release),
                            "revoked" => code = 401,
                            "denied" => code = 403,
                            "redirect" => code = 307,
                            "offline" => code = 503,
                            _ => {}
                        }
                        if mode == "malformed" {
                            json!([{"profile_id":1,"settings_json":"invalid"}])
                        } else {
                            sample()
                        }
                    }
                    _ => panic!("Unexpected workflow request"),
                };
                let body = reply.to_string();
                let redirect = if code == 307 {
                    "Location: /other\r\n"
                } else {
                    ""
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 {code} Fixture\r\nContent-Length: {}\r\nContent-Type: application/json\r\n{redirect}Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
            layouts
        });
        let result = (|| {
            let agent = net::client(3);
            let directory = Directory::resume(&agent, &active, a)?;
            let mut data = Data::default();
            let admission = directory.open(&agent, &active, 1, String::new())?;
            admission.apply(&mut data)?;
            Ok(data)
        })();
        done.store(true, Ordering::Release);
        assert_eq!(worker.join().unwrap(), 1);
        result
    }

    #[test]
    fn verified_remote_slot_seeds_only_its_own_projected_rows() {
        let data = exercise("ok").unwrap();
        let p = data.active();
        assert_eq!(p.slot, 2);
        assert_eq!(p.identity.remote_index, Some(1));
        assert!(!p.replica.enabled && !p.replica.automatic);
        assert_eq!(p.replica.collections.len(), 4);
        assert_eq!(
            p.shelves
                .iter()
                .filter(|s| !s.hidden)
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>(),
            ["top", "Film / TV", "Networks"]
        );
        assert!(p.shelves.iter().any(|s| s.catalog == "archive" && s.hidden));
        assert!(data.profiles[0].shelves.is_empty() && data.profiles[0].settings.is_empty());
    }

    #[test]
    fn optional_failure_does_not_replace_admission_or_allow_revoked_sessions() {
        for failure in ["malformed", "offline", "denied", "redirect"] {
            let d = exercise(failure).unwrap();
            assert!(!d.active().settings.contains_key(ITEMS));
            assert_eq!(d.active().replica.collections.len(), 4);
            assert_eq!(d.active().shelves.len(), 4);
        }
        for failure in ["revoked", "changed", "cancel"] {
            assert!(exercise(failure).is_err());
        }
    }
}
