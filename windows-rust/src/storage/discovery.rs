//! Optional one-time, viewer-bound TMDB handoff. No legacy store is ever
//! opened by Kinno. Only an explicit offline preparation command creates it.
use super::*;
use crate::{model::Profile, service::viewers::OFFICIAL, tmdb::CREDENTIAL};
use serde::{Deserialize, Serialize};

const HANDOFF: &str = "discovery-key-v1";
pub(crate) const USED: &str = "kinno.discovery.received.v1";
const BAD: &str = "The discovery settings did not match a complete viewer record.";
const UNSAFE: &str = "Unexpected discovery handoff location.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    binding: String,
    value: String,
}
fn binding(user: &str, id: &str, index: u8) -> String {
    let mut sha = Sha256::new();
    for item in [HANDOFF, OFFICIAL, user, id] {
        sha.update(item.as_bytes());
        sha.update([0]);
    }
    sha.update([index]);
    format!("{:x}", sha.finalize())
}
fn valid(key: &str) -> bool {
    let key = key.strip_prefix("Bearer ").unwrap_or(key);
    (12..=4096).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}
fn safe(path: &Path, dir: bool) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    let info = path.symlink_metadata().map_err(|_| UNSAFE)?;
    if info.file_attributes() & 0x400 != 0
        || (if dir {
            !info.is_dir()
        } else {
            !info.is_file() || info.len() > 1_048_576
        })
    {
        return Err(UNSAFE.into());
    }
    Ok(())
}
fn marked(root: &Path) -> bool {
    root.parent().is_some_and(|parent| {
        let marker = parent.join("preview.owner");
        safe(root, true).is_ok()
            && safe(parent, true).is_ok()
            && safe(&marker, false).is_ok()
            && fs::read(marker).is_ok_and(|v| v == b"Kinno 2.0 Windows Rust Preview v1\n")
    })
}
fn path(root: &Path, n: u8) -> PathBuf {
    root.join(format!("{HANDOFF}-{n}.sealed"))
}

/// Resolve only the encrypted receipt that belongs to a verified official
/// directory. This is a preview hint, never authority to unlock a profile.
pub(crate) fn matches_offer(
    root: &Path,
    account: &crate::service::Account,
    id: &str,
    n: u8,
) -> bool {
    if !account.official() || !(1..=6).contains(&n) || !marked(root) {
        return false;
    }
    let source = path(root, n);
    safe(&source, false).is_ok()
        && bounded(&source)
            .and_then(|bytes| unprotect(&bytes))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Offer>(&raw).ok())
            .is_some_and(|offer| {
                offer.binding == binding(&account.user, id, n) && valid(&offer.value)
            })
}

pub(super) struct Receipt {
    path: PathBuf,
    digest: [u8; 32],
}
impl Receipt {
    pub(super) fn finalize(self) {
        if safe(&self.path, false).is_ok()
            && bounded(&self.path).is_ok_and(|v| <[u8; 32]>::from(Sha256::digest(v)) == self.digest)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
pub(super) fn receive(root: &Path, p: &mut Profile) -> Option<Receipt> {
    let account = p.account.as_ref()?;
    if !account.official()
        || !p.admitted
        || p.needs_pin()
        || !p.identity.accepts(account)
        || !marked(root)
    {
        return None;
    }
    let index = p.identity.remote_index?;
    if !(1..=6).contains(&index) || p.identity.remote_id.is_empty() {
        return None;
    }
    let source = path(root, index);
    safe(&source, false).ok()?;
    let bytes = bounded(&source).ok()?;
    let offer: Offer = serde_json::from_slice(&unprotect(&bytes).ok()?).ok()?;
    if offer.binding != binding(&account.user, &p.identity.remote_id, index) || !valid(&offer.value)
    {
        return None;
    }
    if !p.settings.contains_key(USED) {
        // A later explicit Disconnect must not be undone by a repeat copy.
        let imported = !p.settings.contains_key(CREDENTIAL);
        p.settings.entry(CREDENTIAL.into()).or_insert(offer.value);
        p.settings.insert(USED.into(), imported.to_string());
    }
    Some(Receipt {
        path: source,
        digest: Sha256::digest(bytes).into(),
    })
}

// The explicit staging utility never opens the preview's saved session.
fn properties(source: &Path, name: &str) -> Result<Properties> {
    let file = source.join(name);
    safe(&file, false)?;
    let text = String::from_utf8(unprotect(&bounded(&file)?)?).map_err(|_| BAD)?;
    let bytes = text
        .chars()
        .map(|c| u8::try_from(c as u32).map_err(|_| BAD))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    parse_properties(&bytes)
}
#[derive(Deserialize)]
struct Index {
    #[serde(default, rename = "userId")]
    owner: Option<String>,
    profiles: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    #[serde(default)]
    user_id: Option<String>,
    id: String,
    #[serde(default = "one")]
    profile_index: u8,
}
fn one() -> u8 {
    1
}
fn identifier(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn stage(old: &Path, root: &Path, apply: bool) -> Result<usize> {
    safe(old, true)?;
    if !marked(root)
        || root
            .canonicalize()
            .map_err(|_| UNSAFE)?
            .starts_with(old.canonicalize().map_err(|_| UNSAFE)?)
    {
        return Err(UNSAFE.into());
    }
    let rows = properties(old, "nuvio_profiles.properties")?;
    let index: Index = serde_json::from_str(rows.get("profiles").ok_or(BAD)?).map_err(|_| BAD)?;
    if !(1..=6).contains(&index.profiles.len()) {
        return Err(BAD.into());
    }
    let props = properties(old, "nuvio_tmdb_settings.properties")?;
    let mut used = std::collections::BTreeSet::new();
    let mut prepared = Vec::new();
    let mut owner = index.owner.filter(|s| !s.is_empty());
    for row in index.profiles {
        let n = row.profile_index;
        let user = row
            .user_id
            .as_ref()
            .filter(|s| !s.is_empty())
            .or(owner.as_ref())
            .ok_or(BAD)?;
        if !(1..=6).contains(&n)
            || !identifier(user)
            || !identifier(&row.id)
            || owner.as_ref().is_some_and(|s| s != user)
            || !used.insert(row.id.clone())
            || !used.insert(format!("#{n}"))
        {
            return Err(BAD.into());
        }
        owner = Some(user.clone());
        let Some(key) = props
            .get(&format!("{CREDENTIAL}_{n}"))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !valid(key) {
            return Err(BAD.into());
        }
        let dest = path(root, n);
        if dest.symlink_metadata().is_ok() {
            return Err("A handoff is pending. No existing file was replaced.".into());
        }
        let raw = serde_json::to_vec(&Offer {
            binding: binding(owner.as_deref().ok_or(BAD)?, &row.id, n),
            value: key.to_owned(),
        })
        .map_err(|_| BAD)?;
        let sealed = protect(&raw)?;
        if unprotect(&sealed)? != raw {
            return Err(BAD.into());
        }
        prepared.push((dest, sealed));
    }
    if apply {
        let mut written = Vec::new();
        for (dest, bytes) in &prepared {
            let result: Result<()> = (|| {
                let mut stream = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dest)
                    .map_err(|_| IO)?;
                written.push(dest);
                stream.write_all(bytes).map_err(|_| IO)?;
                stream.sync_all().map_err(|_| IO)?;
                drop(stream);
                if bounded(dest)? != *bytes {
                    return Err(IO.into());
                }
                Ok(())
            })();
            if result.is_err() {
                for file in &written {
                    let _ = fs::remove_file(file);
                }
                result?;
            }
        }
    }
    Ok(prepared.len())
}
/// Called only by the operator's explicit, one-shot Windows example binary.
pub fn prepare(apply: bool) -> Result<usize> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or(UNSAFE)?;
    let roaming = std::env::var_os("APPDATA").ok_or(UNSAFE)?;
    let old = Path::new(&roaming).join("NuvioFork");
    let root = Path::new(&local)
        .join("Kinno 2.0 Rust Preview")
        .join("Profile");
    if !old.is_absolute() || !root.is_absolute() {
        return Err(UNSAFE.into());
    }
    stage(&old, &root, apply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::Account;
    use tempfile::tempdir;
    const DEMO: &str = "synthetic-setting-47";
    fn setup(path: &Path) -> (PathBuf, PathBuf) {
        let old = path.join("legacy");
        let destination = path.join("personal/Profile");
        fs::create_dir(&old).unwrap();
        fs::create_dir_all(&destination).unwrap();
        fs::write(
            destination.parent().unwrap().join("preview.owner"),
            b"Kinno 2.0 Windows Rust Preview v1\n",
        )
        .unwrap();
        let index = r#"profiles={"userId":"fixture","profiles":[{"id":"watched","profile_index":5},{"id":"other","profile_index":6}]}"#;
        let props = format!(
            "tmdb_api_key_5={DEMO}\ntmdb_language_5=de\ntmdb_enabled_5=true\nunknown=value\n"
        );
        fs::write(
            old.join("nuvio_profiles.properties"),
            protect(index.as_bytes()).unwrap(),
        )
        .unwrap();
        fs::write(
            old.join("nuvio_tmdb_settings.properties"),
            protect(props.as_bytes()).unwrap(),
        )
        .unwrap();
        (old, destination)
    }
    fn person() -> Profile {
        let mut p = Profile::new(2, "Study");
        let mut account = Account::default();
        account.base = OFFICIAL.to_string();
        account.client = include_str!(concat!(env!("OUT_DIR"), "/project.bin")).to_owned();
        account.user = "fixture".into();
        p.identity.owner = account.user.clone();
        p.identity.server = account.base.clone();
        p.identity.remote_index = Some(5);
        p.identity.remote_id = "watched".into();
        p.identity.managed = true;
        p.account = Some(account);
        p.admitted = true;
        p
    }
    #[test]
    fn receipt_is_exclusive_additive_and_never_revives_removed_providers() {
        if !crate::service::viewers::official_available() {
            return;
        }
        use crate::model::Addon;
        let tmp = tempdir().unwrap();
        let (_, dest) = setup(tmp.path());
        let mut p = person();
        p.settings.insert(USED.into(), "true".into());
        p.addons.push(Addon {
            manifest: "https://example.com/kept/manifest.json".into(),
            name: "Custom".into(),
            ..Default::default()
        });
        let add = Addon {
            manifest: "https://example.com/demo/manifest.json".into(),
            name: "Checked".into(),
            enabled: true,
            id: "fixture".into(),
            ..Default::default()
        };
        let off = Addon {
            manifest: "https://example.com/off/manifest.json".into(),
            name: "Off".into(),
            enabled: false,
            needs_setup: true,
            ..Default::default()
        };
        let mut offer = ProviderOffer {
            recipient: binding("fixture", "watched", 5),
            before: manifest_binding(p.addons.iter().map(|a| a.manifest.as_str())),
            additions: vec![add.clone(), off.clone()],
        };
        write_offer(&dest, 5, &offer).unwrap();
        assert!(write_offer(&dest, 5, &offer).is_err());
        assert!(provider_offer_matches(&dest, &p));
        let source = provider_path(&dest, 5);
        assert!(!String::from_utf8_lossy(&fs::read(&source).unwrap()).contains("example.com"));
        for n in 0..8 {
            let mut other = p.clone();
            match n {
                0 => other.identity.remote_id = "other".into(),
                1 => other.identity.remote_index = Some(6),
                2 => other.identity.owner = "other".into(),
                3 => other.locked = true,
                4 => other.inherited_addons = true,
                5 => other.admitted = false,
                6 => other.addons.clear(),
                _ => {
                    other.settings.remove(USED);
                }
            }
            let original = other.addons.clone();
            assert!(receive_providers(&dest, &mut other).is_none());
            assert!(original == other.addons && source.exists());
        }
        let mut aborted = p.clone();
        assert!(receive_providers(&dest, &mut aborted).is_some());
        assert!(source.exists());
        let receipt = receive_providers(&dest, &mut p).unwrap();
        assert_eq!(p.addons.len(), 3);
        assert!(!provider_offer_matches(&dest, &p));
        assert!(p.addons[0].name == "Custom" && p.addons[1] == add && p.addons[2] == off);
        p.addons.clear();
        assert!(receive_providers(&dest, &mut p).is_some());
        assert!(p.addons.is_empty());
        receipt.finalize();
        assert!(!source.exists());
        offer.additions.push(add);
        p.settings.remove(PROVIDERS_USED);
        p.addons = aborted.addons[0..1].to_vec();
        write_offer(&dest, 5, &offer).unwrap();
        assert!(receive_providers(&dest, &mut p).is_none());
        assert_eq!(p.addons.len(), 1);
    }
    #[test]
    fn disabled_addresses_are_staged_without_contact_or_grant() {
        let tmp = tempdir().unwrap();
        let (_, dest) = setup(tmp.path());
        let address = crate::providers::normalize("https://disabled.invalid/test").unwrap();
        let result = stage_providers(
            &dest,
            5,
            binding("fixture", "watched", 5),
            vec![(address, false)],
            vec![],
        )
        .unwrap();
        assert_eq!(result["prepared"][0]["enabled"], false);
        assert_eq!(result["prepared"][0]["review_needed"], true);
        assert!(!result.to_string().contains("disabled.invalid"));
    }
    #[test]
    fn setting_only_and_no_revival_on_disconnect() {
        if !crate::service::viewers::official_available() {
            return;
        }
        let tmp = tempdir().unwrap();
        let (old, dest) = setup(tmp.path());
        let source = old.join("nuvio_tmdb_settings.properties");
        let before = fs::read(&source).unwrap();
        assert_eq!(stage(&old, &dest, false).unwrap(), 1);
        let sealed = path(&dest, 5);
        assert!(!sealed.exists());
        assert_eq!(stage(&old, &dest, true).unwrap(), 1);
        assert!(stage(&old, &dest, true).is_err());
        let bytes = fs::read(&sealed).unwrap();
        assert!(
            bytes.starts_with(PREFIX) && !bytes.windows(DEMO.len()).any(|b| b == DEMO.as_bytes())
        );
        let mut p = person();
        let r = receive(&dest, &mut p).unwrap();
        assert!(
            p.settings[CREDENTIAL] == DEMO
                && !p.settings.contains_key("unknown")
                && !p.settings.contains_key("tmdb_language")
        );
        assert!(sealed.exists());
        p.settings.remove(CREDENTIAL);
        assert!(receive(&dest, &mut p).is_some());
        assert!(!p.settings.contains_key(CREDENTIAL));
        r.finalize();
        assert!(!sealed.exists() && fs::read(&source).unwrap() == before);
    }
    #[test]
    fn unrelated_owner_server_viewer_missing_pin_and_slot_rejected() {
        let tmp = tempdir().unwrap();
        let (old, dest) = setup(tmp.path());
        stage(&old, &dest, true).unwrap();
        for n in 0..6 {
            let mut p = person();
            match n {
                0 => {
                    p.identity.owner = "changed".into();
                    p.account.as_mut().unwrap().user = "changed".into()
                }
                1 => {
                    p.identity.server = "https://example.test".into();
                    p.account.as_mut().unwrap().base = p.identity.server.clone()
                }
                2 => p.identity.remote_id = "other".into(),
                3 => {
                    p.locked = true;
                    p.admitted = false
                }
                4 => p.identity.remote_index = Some(6),
                _ => p.account = None,
            }
            assert!(receive(&dest, &mut p).is_none() && !p.settings.contains_key(CREDENTIAL));
        }
        assert!(path(&dest, 5).exists());
    }
    #[test]
    fn malformed_staging_and_edited_credentials_stay_untouched() {
        let tmp = tempdir().unwrap();
        let (old, dest) = setup(tmp.path());
        let source = old.join("nuvio_profiles.properties");
        let valid = fs::read(&source).unwrap();
        fs::write(&source, b"not a real vault").unwrap();
        assert!(stage(&old, &dest, true).is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        fs::write(&source, valid).unwrap();
        stage(&old, &dest, true).unwrap();
        let mut p = person();
        p.settings
            .insert(CREDENTIAL.into(), "manually-entered".into());
        let _ = receive(&dest, &mut p);
        assert!(p.settings[CREDENTIAL] == "manually-entered");
    }
}

// Read-only, redacted preview check for the explicitly prepared, unlocked viewer.
// The saved session is skipped. Return only counts and presence flags, never settings or media.
pub fn receipt_status() -> Result<serde_json::Value> {
    use serde::de::IgnoredAny;
    use std::os::windows::fs::MetadataExt;
    #[derive(Deserialize)]
    struct Saved {
        active_slot: u8,
        profiles: Vec<SavedViewer>,
    }
    #[derive(Deserialize)]
    struct SavedViewer {
        slot: u8,
        locked: bool,
        identity: IdentityRef,
        settings: BTreeMap<String, IgnoredAny>,
        replica: Read,
        discovery: Feeds,
    }
    #[derive(Deserialize)]
    struct IdentityRef {
        server: String,
        remote_index: Option<u8>,
        #[serde(default, deserialize_with = "present")]
        avatar_url: bool,
    }
    fn present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
        Ok(!<&str>::deserialize(d)?.is_empty())
    }
    #[derive(Deserialize)]
    struct Read {
        enabled: bool,
        automatic: bool,
        #[serde(default)]
        incomplete: crate::sync::Incomplete,
        collections: Vec<IgnoredAny>,
    }
    #[derive(Deserialize)]
    struct Feeds {
        rows: BTreeMap<String, Feed>,
    }
    #[derive(Deserialize)]
    struct Feed {
        keys: Vec<IgnoredAny>,
        partial: bool,
    }
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(UNSAFE)?)
        .join("Kinno 2.0 Rust Preview")
        .join("Profile");
    if !root.is_absolute() || !marked(&root) {
        return Err(UNSAFE.into());
    }
    let file = root.join(ACCOUNTS);
    let info = file.symlink_metadata().map_err(|_| UNSAFE)?;
    if info.file_attributes() & 0x400 != 0 || !info.is_file() {
        return Err(UNSAFE.into());
    }
    let mut raw = unprotect(&bounded(&file)?)?;
    let result = serde_json::from_slice::<Saved>(&raw);
    raw.fill(0);
    let state = result.map_err(|_| BAD)?;
    let p = state
        .profiles
        .iter()
        .find(|v| v.slot == state.active_slot)
        .ok_or(BAD)?;
    if p.locked
        || p.identity.server != OFFICIAL
        || p.identity.remote_index.is_none()
        || !p.settings.contains_key(USED)
    {
        return Err("No active unlocked recipient.".into());
    }
    let rows = |prefix: &str| {
        p.discovery
            .rows
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, r)| r.keys.len())
            .sum::<usize>()
    };
    Ok(serde_json::json!({
        "discovery_configured":p.settings.contains_key(CREDENTIAL),
        "layout_present":p.settings.contains_key("items"),
        "portrait_reference_present":p.identity.avatar_url,
        "collections_present":!p.replica.collections.is_empty(),
        "sync_enabled":p.replica.enabled, "sync_automatic":p.replica.automatic,
        "incomplete":p.replica.incomplete,
        "network_titles":rows("network-"), "genre_titles":rows("genre-"), "shelf_entries":rows("shelf-"),
        "partial_rows":p.discovery.rows.values().filter(|v|v.partial).count()
    }))
}

/// Compare by complete normalized address in memory, never by provider name.
/// Emit only ordinals and counts for the authorized recipient. No sessions,
/// settings values or media are included in the comparison or its report.
pub fn provider_status(inspect_missing: bool, prepare: bool) -> Result<serde_json::Value> {
    use serde::de::IgnoredAny;
    use std::os::windows::fs::MetadataExt;
    #[derive(Deserialize)]
    struct Saved {
        active_slot: u8,
        profiles: Vec<Viewer>,
    }
    #[derive(Deserialize)]
    struct Viewer {
        slot: u8,
        locked: bool,
        identity: Ident,
        settings: BTreeMap<String, IgnoredAny>,
        addons: Vec<Provider>,
        #[serde(default)]
        inherited_addons: bool,
    }
    #[derive(Deserialize)]
    struct Ident {
        server: String,
        owner: String,
        remote_id: String,
        remote_index: Option<u8>,
    }
    #[derive(Deserialize)]
    struct Provider {
        manifest: String,
        enabled: bool,
        needs_setup: bool,
        resources: Vec<Resource>,
    }
    #[derive(Deserialize)]
    struct Resource {
        name: String,
    }
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(UNSAFE)?)
        .join("Kinno 2.0 Rust Preview")
        .join("Profile");
    let old = PathBuf::from(std::env::var_os("APPDATA").ok_or(UNSAFE)?).join("NuvioFork");
    if !old.is_absolute() || !root.is_absolute() || !marked(&root) {
        return Err(UNSAFE.into());
    }
    safe(&old, true)?;
    let file = root.join(ACCOUNTS);
    let info = file.symlink_metadata().map_err(|_| UNSAFE)?;
    if info.file_attributes() & 0x400 != 0 || !info.is_file() {
        return Err(UNSAFE.into());
    }
    let mut raw = unprotect(&bounded(&file)?)?;
    let result = serde_json::from_slice::<Saved>(&raw);
    raw.fill(0);
    let state = result.map_err(|_| BAD)?;
    let p = state
        .profiles
        .iter()
        .find(|v| v.slot == state.active_slot)
        .ok_or(BAD)?;
    let n = p.identity.remote_index.ok_or(BAD)?;
    if p.locked
        || p.identity.server != OFFICIAL
        || !(1..=6).contains(&n)
        || !p.settings.contains_key(USED)
    {
        return Err("No active unlocked recipient.".into());
    }
    let rows = properties(&old, "nuvio_profiles.properties")?;
    let idx: Index = serde_json::from_str(rows.get("profiles").ok_or(BAD)?).map_err(|_| BAD)?;
    if idx
        .profiles
        .iter()
        .filter(|r| {
            r.profile_index == n
                && r.id == p.identity.remote_id
                && r.user_id.as_ref().or(idx.owner.as_ref()) == Some(&p.identity.owner)
        })
        .count()
        != 1
    {
        return Err(BAD.into());
    }
    let props = properties(&old, "nuvio_addons.properties")?;
    let legacy: Vec<String> = serde_json::from_str(
        props
            .get(&format!("installed_addon_urls_{n}"))
            .ok_or("No installed add-on list for this viewer.")?,
    )
    .map_err(|_| BAD)?;
    let enabled: BTreeMap<String, bool> = props
        .get(&format!("addon_enabled_states_{n}"))
        .map(|v| serde_json::from_str(v))
        .transpose()
        .map_err(|_| BAD)?
        .unwrap_or_default();
    let original = legacy
        .iter()
        .map(|v| {
            crate::providers::normalize(v).map(|url| (url, enabled.get(v).copied().unwrap_or(true)))
        })
        .collect::<Result<Vec<_>>>()?;
    let local = p
        .addons
        .iter()
        .map(|a| crate::providers::normalize(&a.manifest))
        .collect::<Result<Vec<_>>>()?;
    let same = local
        .iter()
        .map(|url| original.iter().position(|(u, _)| u == url))
        .collect::<Vec<_>>();
    let missing = original
        .iter()
        .enumerate()
        .filter_map(|(i, (url, on))| (*on && !local.contains(url)).then_some(i))
        .collect::<Vec<_>>();
    if prepare {
        if p.inherited_addons
            || p.settings.contains_key(PROVIDERS_USED)
            || !identifier(&p.identity.owner)
            || !identifier(&p.identity.remote_id)
        {
            return Err(BAD.into());
        }
        let recipient = binding(&p.identity.owner, &p.identity.remote_id, n);
        return stage_providers(&root, n, recipient, original, local);
    }
    if inspect_missing {
        let agent = crate::net::client(12);
        let mut results = Vec::new();
        for &i in &missing {
            let url = crate::service::addon_preview::manifest(original[i].0.as_str())?;
            let facts = match crate::net::json(&agent, &url) {
                Ok(root) => {
                    let id = root["id"].as_str().unwrap_or_default().trim();
                    let name = root["name"].as_str().unwrap_or_default().trim();
                    serde_json::json!({
                        "ordinal": i,
                        "id_valid": !id.is_empty() && id.len() <= 1024 && !matches!(id, "." | "..") && !id.chars().any(char::is_control),
                        "name_nonempty": !name.is_empty(), "name_url":name.contains("://"),
                        "resources_count": root["resources"].as_array().map(Vec::len),
                        "resources_string": root["resources"].is_string(),
                        "catalogs_count": root["catalogs"].as_array().map(Vec::len),
                        "requires_setup":root["behaviorHints"]["configurationRequired"]==true,
                        "provider_error": !root["error"].is_null()
                    })
                }
                Err(_) => serde_json::json!({"ordinal":i, "response_unavailable":true}),
            };
            results.push(facts);
        }
        return Ok(serde_json::json!({"missing_enabled": results}));
    }
    let mismatch = original
        .iter()
        .filter(|(u, on)| {
            local
                .iter()
                .zip(&p.addons)
                .any(|(a, b)| a == u && b.enabled != *on)
        })
        .count();
    let providers = |res: &str| {
        p.addons
            .iter()
            .filter(|a| a.enabled && !a.needs_setup && a.resources.iter().any(|r| r.name == res))
            .count()
    };
    Ok(serde_json::json!({
        "legacy_count":original.len(),"legacy_enabled":original.iter().filter(|(_,v)|*v).count(),"preview_count":local.len(),
        "matched_ordinals":same,"missing_enabled_ordinals":missing,"state_mismatches":mismatch,
        "receipt_consumed":p.settings.contains_key(PROVIDERS_USED),
        "admission_reasons":partial_counts(&root,n,&binding(&p.identity.owner,&p.identity.remote_id,n)),
        "preview_enabled":p.addons.iter().filter(|a|a.enabled&&!a.needs_setup).count(),
        "stream":providers("stream"),"metadata":providers("meta"),"subtitle":providers("subtitles"),"catalog":providers("catalog")
    }))
}

// A separate request explicitly restores the viewer's Kinno add-ons. The
// application reads only its native receipt, never the previous app's store.
const PROVIDERS_USED: &str = "kinno.providers.received.v1";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderOffer {
    recipient: String,
    before: String,
    additions: Vec<crate::model::Addon>,
}
fn provider_path(root: &Path, n: u8) -> PathBuf {
    root.join(format!("provider-list-v1-{n}.sealed"))
}
fn manifest_binding<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let mut sha = Sha256::new();
    for entry in items {
        sha.update(entry.as_bytes());
        sha.update([0]);
    }
    format!("{:x}", sha.finalize())
}

fn stage_providers(
    root: &Path,
    n: u8,
    recipient: String,
    original: Vec<(url::Url, bool)>,
    local: Vec<url::Url>,
) -> Result<serde_json::Value> {
    if !marked(root) || original.len() > 200 || original.is_empty() || !(1..=6).contains(&n) {
        return Err(BAD.into());
    }
    let mut offer = ProviderOffer {
        recipient,
        before: manifest_binding(local.iter().map(url::Url::as_str)),
        additions: Vec::new(),
    };
    let agent = crate::net::client(18);
    let mut checked = Vec::new();
    for (ordinal, (address, enabled)) in original.iter().enumerate() {
        if local.contains(address)
            || offer
                .additions
                .iter()
                .any(|a| a.manifest == address.as_str())
        {
            continue;
        }
        let normalized = crate::service::addon_preview::manifest(address.as_str())?;
        let provider = if *enabled {
            let mut addon = crate::providers::inspect(&agent, normalized.as_str()).map_err(
                |_| "An enabled provider could not be checked. The preview is unchanged.",
            )?;
            if addon.needs_setup || !addon.enabled || addon.id.is_empty() {
                return Err(BAD.into());
            }
            addon.alias = format!("Add-on {}", ordinal + 1);
            addon
        } else {
            // Do not send even a manifest request to a disabled service.
            crate::model::Addon {
                name: format!("Add-on {}", ordinal + 1),
                manifest: normalized.to_string(),
                enabled: false,
                needs_setup: true,
                ..Default::default()
            }
        };
        checked.push(serde_json::json!({"ordinal":ordinal,"enabled":enabled,"catalogs":provider.catalogs.len(),"review_needed":provider.needs_setup}));
        offer.additions.push(provider);
    }
    if !offer.additions.is_empty() {
        write_offer(root, n, &offer)?
    }
    Ok(
        serde_json::json!({"existing":local.len(),"prepared":checked,"sealed":!offer.additions.is_empty()}),
    )
}

fn write_offer(root: &Path, n: u8, offer: &ProviderOffer) -> Result<()> {
    let dest = provider_path(root, n);
    if !marked(root) || !matches!(n, 1..=6) || dest.try_exists().map_err(|_| IO)? {
        return Err(UNSAFE.into());
    }
    let mut raw = serde_json::to_vec(offer).map_err(|_| BAD)?;
    let sealed = protect(&raw)?;
    if sealed.len() > 1_048_576 || unprotect(&sealed)? != raw {
        return Err(BAD.into());
    }
    raw.fill(0);
    let mut stream = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .map_err(|_| IO)?;
    let result = stream.write_all(&sealed).and_then(|_| stream.sync_all());
    drop(stream);
    if result.is_err() || !bounded(&dest).is_ok_and(|b| b == sealed) {
        let _ = fs::remove_file(&dest);
        return Err(IO.into());
    }
    Ok(())
}
pub(crate) fn provider_offer_matches(root: &Path, p: &Profile) -> bool {
    let Some(n) = p.identity.remote_index else {
        return false;
    };
    if p.locked
        || p.inherited_addons
        || !marked(root)
        || p.identity.server != OFFICIAL
        || !p.settings.contains_key(USED)
        || p.settings.contains_key(PROVIDERS_USED)
    {
        return false;
    }
    let file = provider_path(root, n);
    if safe(&file, false).is_err() {
        return false;
    }
    let Ok(mut raw) = bounded(&file).and_then(|b| unprotect(&b)) else {
        return false;
    };
    let result = serde_json::from_slice::<ProviderOffer>(&raw);
    raw.fill(0);
    let Ok(offer) = result else { return false };
    let Ok(manifests) = p
        .addons
        .iter()
        .map(|a| crate::providers::normalize(&a.manifest))
        .collect::<Result<Vec<_>>>()
    else {
        return false;
    };
    offer.recipient == binding(&p.identity.owner, &p.identity.remote_id, n)
        && offer.before == manifest_binding(manifests.iter().map(url::Url::as_str))
        && !offer.additions.is_empty()
}
pub(super) fn receive_providers(root: &Path, p: &mut Profile) -> Option<Receipt> {
    let account = p.account.as_ref()?;
    let n = p.identity.remote_index?;
    if !account.official()
        || !p.admitted
        || p.locked
        || p.needs_pin()
        || p.inherited_addons
        || !p.identity.accepts(account)
        || !marked(root)
        || !(1..=6).contains(&n)
        || !p.settings.contains_key(USED)
        || p.identity.remote_id.is_empty()
    {
        return None;
    }
    let source = provider_path(root, n);
    safe(&source, false).ok()?;
    let bytes = bounded(&source).ok()?;
    let mut raw = unprotect(&bytes).ok()?;
    let value = serde_json::from_slice::<ProviderOffer>(&raw);
    raw.fill(0);
    let offer = value.ok()?;
    if offer.recipient != binding(&account.user, &p.identity.remote_id, n) {
        return None;
    }
    if !p.settings.contains_key(PROVIDERS_USED) {
        let manifests = p
            .addons
            .iter()
            .map(|a| crate::providers::normalize(&a.manifest))
            .collect::<Result<Vec<_>>>()
            .ok()?;
        if offer.before != manifest_binding(manifests.iter().map(url::Url::as_str))
            || offer.additions.is_empty()
            || offer.additions.len() > 200
        {
            return None;
        }
        let mut seen = manifests
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        for a in &offer.additions {
            let checked = crate::service::addon_preview::manifest(&a.manifest).ok()?;
            if checked.as_str() != a.manifest
                || !seen.insert(checked)
                || a.enabled && (a.needs_setup || a.id.is_empty() || a.name.is_empty())
                || !a.enabled
                    && (!a.needs_setup || !a.resources.is_empty() || !a.catalogs.is_empty())
            {
                return None;
            }
        }
        p.addons.extend(offer.additions);
        p.settings.insert(PROVIDERS_USED.into(), "true".into());
    }
    Some(Receipt {
        path: source,
        digest: Sha256::digest(bytes).into(),
    })
}

// Capture only the causes of skipped rows for the requested one-time
// handoff. No title, locator, timestamps or playback state leave the store.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialReport {
    recipient: String,
    counts: BTreeMap<String, usize>,
}
pub(super) fn record_partial(root: &Path, p: &Profile) {
    let Some(n) = p.identity.remote_index else {
        return;
    };
    if !p.admitted || !marked(root) || p.locked || !p.settings.contains_key(PROVIDERS_USED) {
        return;
    }
    let Ok(counts) = serde_json::from_value(p.replica.incomplete.progress_reasons()) else {
        return;
    };
    let report = PartialReport {
        recipient: binding(&p.identity.owner, &p.identity.remote_id, n),
        counts,
    };
    let Ok(raw) = serde_json::to_vec(&report) else {
        return;
    };
    let Ok(body) = protect(&raw) else { return };
    let path = root.join(format!("import-counts-v1-{n}.sealed"));
    if let Ok(mut f) = OpenOptions::new().create_new(true).write(true).open(path) {
        let _ = f.write_all(&body).and_then(|_| f.sync_all());
    }
}
fn partial_counts(root: &Path, n: u8, recipient: &str) -> Option<BTreeMap<String, usize>> {
    let path = root.join(format!("import-counts-v1-{n}.sealed"));
    safe(&path, false).ok()?;
    let report: PartialReport =
        serde_json::from_slice(&unprotect(&bounded(&path).ok()?).ok()?).ok()?;
    if report.recipient != recipient {
        return None;
    }
    let keys = crate::model::Profile::new(1, "Local")
        .replica
        .incomplete
        .progress_reasons();
    report
        .counts
        .keys()
        .all(|k| keys.get(k).is_some())
        .then_some(report.counts)
}
