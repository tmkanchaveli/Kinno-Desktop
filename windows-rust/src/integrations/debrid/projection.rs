//! Non-network boundary between add-on JSON and the manual source picker.
//! A raw row describes capabilities only. Projection selects a method, never
//! an account action, peer session, link, or permission to play.
use super::*;
use crate::{model::Addon, peer, selection};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) fn safe(value: &str) -> bool {
    if value.len() > 8192
        || value.contains(['\\', '/', '?', '#', '='])
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return false;
    }
    let s = value.to_ascii_lowercase();
    ![
        "magnet:",
        "torrent:",
        "data:",
        "file:",
        "urn:bt",
        "bearer ",
        "authorization:",
        "cookie:",
        "password:",
        "%3a%2f",
        "%3fxt",
        "%3d",
    ]
    .iter()
    .any(|v| s.contains(v))
        && !s
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|c| c.len() >= 40)
}
pub(super) fn metadata(value: &Value) -> bool {
    let scalar = |v: &Value| v.is_number() || v.is_boolean() || v.as_str().is_some_and(safe);
    scalar(value)
        || value
            .as_array()
            .is_some_and(|v| v.len() <= 64 && v.iter().all(scalar))
}

pub(super) fn supported(v: &Value) -> bool {
    let h = &v["behaviorHints"];
    if !v.is_object() || (!h.is_null() && !h.is_object()) || !v["ytId"].is_null() {
        return false;
    }
    for row in [v, h, &v["clientResolve"]] {
        if [
            "headers",
            "proxyHeaders",
            "requestHeaders",
            "authorization",
            "cookies",
        ]
        .iter()
        .any(|k| !row[*k].is_null())
        {
            return false;
        }
    }
    true
}

/// Never keep raw magnets, tracking URLs, titles, captions or headers. The
/// displayed media tags are from the fixed local release vocabulary.
pub(crate) fn parse(a: &Addon, v: &Value) -> Option<Source> {
    if !a.enabled || a.needs_setup || !supported(v) {
        return None;
    }
    let h = &v["behaviorHints"];
    let filename = text(&h["filename"]);
    if !safe(filename) || filename.chars().any(char::is_control) {
        return None;
    }
    let debrid = Candidate::parse(v);
    let peer = peer::Candidate::parse(v);
    if debrid.is_none() && peer.is_none() {
        return None;
    }
    let title = if safe(a.display()) {
        files::label(a.display())
    } else {
        String::new()
    };
    let name = if title.is_empty() {
        "Add-on".into()
    } else {
        title
    };
    let fields = [text(&v["name"]), text(&v["title"]), text(&v["description"])];
    let fields = fields.map(|s| if safe(s) { s } else { "" });
    let facts = crate::release::describe("", filename, &fields);
    Some(Source {
        provider: a.identity(),
        debrid,
        peer,
        name,
        detail: facts.facts.join(" · "),
        video_size: unsigned(&h["videoSize"]).unwrap_or_default(),
        ..Default::default()
    })
}
impl Candidate {
    pub(crate) fn identity(&self) -> String {
        let d = &self.details;
        let mut hash = Sha256::new();
        hash.update(d.hash.as_bytes());
        if let Some(index) = d.index {
            hash.update([1]);
            hash.update((index as u64).to_le_bytes())
        } else {
            hash.update([0]);
            hash.update(self.filename().to_lowercase().as_bytes())
        }
        if let Some((s, e)) = d.episode {
            hash.update(s.to_le_bytes());
            hash.update(e.to_le_bytes())
        }
        format!("{:x}", hash.finalize())
    }
}

// A peer row carries only an in-memory binding. It is not an info hash, so
// the ordinary release matcher cannot accidentally use it as one.
fn peer_binding(p: &Profile) -> Option<String> {
    if p.needs_pin() || !(1..=6).contains(&p.slot) || !peer::Settings::from(&p.settings).enabled {
        return None;
    }
    let mut h = Sha256::new();
    h.update([p.slot]);
    let mut add = |v: &str| {
        h.update(v.len().to_le_bytes());
        h.update(v.as_bytes())
    };
    for v in [&p.identity.owner, &p.identity.server, &p.identity.remote_id] {
        add(v)
    }
    if let Some(account) = &p.account {
        add(&account.base);
        add(&account.user);
        add(&account.device)
    }
    for k in peer::KEYS {
        add(setting(p, k))
    }
    Some(format!("peer-{:x}", h.finalize()))
}

pub(crate) struct Access {
    peer: Option<String>,
    debrid: Option<(Provider, Arc<Scope>)>,
}
impl Access {
    pub(crate) fn new(p: &Profile) -> Self {
        let settings = Settings::from_profile(p);
        let debrid = settings
            .provider
            .filter(|_| settings.enabled && (1..=6).contains(&p.slot))
            .and_then(|pr| Scope::new(p, pr).ok().map(|scope| (pr, Arc::new(scope))));
        Self {
            peer: peer_binding(p),
            debrid,
        }
    }
    pub(crate) fn eligible(&self, s: &Source) -> bool {
        if !selection::unresolved(s) {
            return !s.uri.is_empty() || s.server.is_some();
        }
        if !clean(s) {
            return false;
        }
        match (&s.peer, &s.debrid) {
            (Some(_), None) => self.peer.as_ref() == Some(&s.info_hash),
            (None, Some(c)) => self.debrid.as_ref().is_some_and(|(provider, scope)| {
                c.checked.as_ref() == Some(scope)
                    && c.cached != Some(false)
                    && c.provider().is_none_or(|pr| pr == *provider)
            }),
            _ => false,
        }
    }
}
fn clean(s: &Source) -> bool {
    s.uri.is_empty()
        && s.headers.is_empty()
        && s.server.is_none()
        && s.remote.is_empty()
        && s.subtitles.is_empty()
        && s.plugin_id.is_empty()
        && s.group.is_empty()
        && s.provider.starts_with("addon-")
}
/// Recheck at the point of manual selection. Still require the existing
/// foreground debrid decision or single-use peer review.
pub fn eligible(p: &Profile, s: &Source) -> bool {
    if !selection::unresolved(s) {
        return !s.uri.is_empty() || s.server.is_some();
    }
    Access::new(p).eligible(s)
}
fn caption(p: &Profile, name: &str, detail: &str) -> String {
    // Rendered templates may use punctuation such as a slash separator.
    // Apply the same display policy as the preview, not the raw URI parser.
    if template::sensitive(p, detail) || detail.trim().is_empty() {
        name.into()
    } else {
        format!("{name} · {detail}")
    }
}
fn describe(p: &Profile, s: &mut Source, provider: Provider) {
    let Some(c) = &s.debrid else { return };
    let label = provider.label();
    if template::sensitive(p, &s.name) {
        s.name = label.into()
    }
    if s.name != label && !s.name.starts_with(&format!("{label} · ")) {
        s.name = caption(p, label, &s.name)
    }
    let status = if c.cached == Some(true) {
        "Cached"
    } else {
        "Cache unchecked"
    };
    let detail = s
        .detail
        .strip_prefix("Cache unchecked · ")
        .or_else(|| s.detail.strip_prefix("Cached · "))
        .unwrap_or(&s.detail);
    s.detail = if matches!(detail, "Cached" | "Cache unchecked") {
        status.into()
    } else {
        caption(p, status, detail)
    };
}
/// Project a single provider response before merging with other providers.
/// Direct sources come first. Equal ranks keep their original feed order.
pub fn project(p: &Profile, rows: Vec<Source>) -> Vec<Source> {
    if !rows.iter().any(selection::unresolved) {
        return rows;
    }
    let access = Access::new(p);
    let mut direct = vec![];
    let mut cloud = Vec::<Source>::new();
    let mut peers = vec![];
    let mut codes = BTreeMap::<String, usize>::new();
    let mut seen = BTreeSet::new();
    for mut row in rows {
        if !selection::unresolved(&row) {
            direct.push(row);
            continue;
        }
        if !clean(&row) {
            continue;
        }
        let peer = row.peer.take();
        if let Some(mut c) = row.debrid.take()
            && let Some((provider, scope)) = &access.debrid
            && c.checked.as_ref().is_none_or(|prev| prev == scope)
            && c.provider().is_none_or(|pr| pr == *provider)
            && c.cached != Some(false)
        {
            c.checked = Some(scope.clone());
            let mut item = row.clone();
            item.debrid = Some(c);
            let id = selection::identity(&item);
            if let Some(&index) = codes.get(&id) {
                if cloud[index]
                    .debrid
                    .as_ref()
                    .and_then(|v| v.cached)
                    .is_none()
                    && item.debrid.as_ref().and_then(|v| v.cached) == Some(true)
                {
                    cloud[index] = item
                }
            } else {
                codes.insert(id, cloud.len());
                cloud.push(item)
            }
        }
        if let Some(peer) = peer
            && let Some(binding) = &access.peer
            && (row.info_hash.is_empty() || &row.info_hash == binding)
        {
            row.peer = Some(peer);
            if seen.insert(selection::identity(&row)) {
                if row.info_hash.is_empty() {
                    row.name = caption(p, "Peer playback", &row.name)
                }
                row.info_hash.clone_from(binding);
                peers.push(row)
            }
        }
    }
    if let Some((provider, _)) = access.debrid {
        prepare(p, &mut cloud);
        for s in &mut cloud {
            describe(p, s, provider)
        }
        direct.extend(cloud)
    }
    direct.extend(peers);
    direct
}

/// Pass the same projected add-on batch used for the cache job. An empty
/// successful result means all queried debrid entries missed. Errors leave
/// the original batch alone. The caller must drop replies from old lookups.
pub fn merge_availability(p: &Profile, rows: &mut Vec<Source>, checked: Vec<Source>) {
    let access = Access::new(p);
    rows.retain(|r| access.eligible(r));
    let Some((provider, _)) = &access.debrid else {
        return;
    };
    let mut expected = rows
        .iter()
        .filter(|r| r.debrid.is_some())
        .map(selection::identity)
        .collect::<BTreeSet<_>>();
    let mut cloud = vec![];
    for mut s in checked.into_iter().filter(|s| s.debrid.is_some()) {
        if !access.eligible(&s) || !expected.remove(&selection::identity(&s)) {
            return;
        }
        describe(p, &mut s, *provider);
        cloud.push(s)
    }
    rows.retain(|s| s.debrid.is_none());
    let pos = rows
        .iter()
        .position(|s| s.peer.is_some())
        .unwrap_or(rows.len());
    rows.splice(pos..pos, cloud);
}
