//! Reuse, automatic matching and recovery are distinct. A manual pick never
//! turns into permission to open an unrelated backup.
use crate::{integrations::plugins, storage::Legacy};
use crate::{model::*, prefs::Key};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const SELECTED_PLUGINS: &str = "stream_auto_play_selected_plugins";
pub const REUSE_GROUP: &str = "stream_auto_play_reuse_binge_group";

/// Viewer-private metadata only. Never retain a playback URL or request headers.
#[derive(Default, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Release {
    group: String,
    filename: String,
    info_hash: String,
}

fn resolved_names(state: &plugins::Plugins, saved: BTreeSet<String>) -> BTreeSet<String> {
    saved
        .into_iter()
        .map(|entry| {
            if entry.starts_with("plugin-") || state.scraper(&entry).is_some() {
                return entry;
            }
            let mut matches = state
                .repositories
                .iter()
                .flat_map(|r| &r.scrapers)
                .filter(|s| s.name == entry);
            match (matches.next(), matches.next()) {
                (Some(s), None) => s.id.clone(),
                _ => entry,
            }
        })
        .collect()
}

pub fn migrate(p: &mut Profile, legacy: &Legacy) {
    import_releases(p, legacy);
    if let Some(store) = legacy.get("nuvio_player_settings") {
        for key in [SELECTED_PLUGINS, REUSE_GROUP] {
            if let Some(v) = store.get(&format!("{key}_{}", p.slot)) {
                p.settings.entry(key.into()).or_insert_with(|| v.clone());
            }
        }
    }
    if let Some(raw) = p.settings.get(SELECTED_PLUGINS)
        && let Some(names) = crate::prefs::names(raw)
        && !names.is_empty()
    {
        let inherited =
            (p.inherited_plugins && p.slot != 1).then(|| plugins::inherited_inventory(legacy));
        let ids = resolved_names(inherited.as_ref().unwrap_or(&p.plugins), names.clone());
        if ids != names
            && let Ok(encoded) = serde_json::to_string(&ids)
        {
            p.settings.insert(SELECTED_PLUGINS.into(), encoded);
        }
    }
}
/// Use the exact, owner-approved scraper identity even when presentation
/// groups several providers under their repository's display name.
fn scraper_id(s: &Source) -> &str {
    if s.plugin_id.is_empty() {
        &s.provider
    } else {
        &s.plugin_id
    }
}

/// Optional transport candidates require a new, manual decision. Neither
/// a URI nor a matching remembered release is permission to open one.
pub fn unresolved(s: &Source) -> bool {
    s.peer.is_some() || s.debrid.is_some()
}

pub fn identity(s: &Source) -> String {
    if unresolved(s) {
        let cloud = s.debrid.as_ref().map(|c| c.identity()).unwrap_or_default();
        let peer = s.peer.as_ref().map(|c| c.identity()).unwrap_or_default();
        return format!(
            "{:x}",
            Sha256::digest(format!("candidate\0{}\0{cloud}\0{peer}", scraper_id(s)))
        );
    }
    format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}\0{}", scraper_id(s), s.group, s.uri).as_bytes())
    )
}

fn inventory(d: &Data) -> std::borrow::Cow<'_, plugins::Plugins> {
    let p = d.active();
    if p.needs_pin() || p.inherited_plugins && p.slot != 1 {
        std::borrow::Cow::Owned(plugins::effective(d))
    } else {
        std::borrow::Cow::Borrowed(&p.plugins)
    }
}

fn selectable<'a>(
    state: &'a plugins::Plugins,
    kind: Option<&'a str>,
) -> impl Iterator<Item = (&'a plugins::Repository, &'a plugins::Scraper)> {
    state
        .repositories
        .iter()
        .filter(move |r| state.enabled && r.enabled && r.network)
        .flat_map(move |r| {
            r.scrapers
                .iter()
                .filter(move |s| {
                    s.enabled
                        && s.network
                        && s.installed()
                        && kind.is_none_or(|kind| s.supports(kind))
                })
                .map(move |s| (r, s))
        })
}

/// Stable values for the picker. Repository grouping and localized labels
/// must never change the stored selection or grant a different scraper.
pub fn options(d: &Data) -> Vec<(String, String)> {
    let state = inventory(d);
    let active = selectable(&state, None).collect::<Vec<_>>();
    let mut rows = active
        .iter()
        .map(|(r, s)| {
            let label = if active
                .iter()
                .filter(|(_, v)| v.name.eq_ignore_ascii_case(&s.name))
                .count()
                > 1
            {
                format!("{} · {}", s.name, r.name)
            } else {
                s.name.clone()
            };
            (s.id.clone(), label)
        })
        .collect::<Vec<_>>();
    rows.sort_by_cached_key(|(id, label)| (label.to_lowercase(), id.clone()));
    let mut previous = String::new();
    let mut count = 1;
    for (_, name) in &mut rows {
        let normalized = name.to_lowercase();
        if normalized == previous {
            count += 1;
            *name = format!("{name} · {count}");
        } else {
            previous = normalized;
            count = 1;
        }
    }
    rows
}

/// An empty saved set permits all *eligible* scrapers. A malformed set has
/// no automatic candidates. Do not discard missing entries on display.
pub fn selected_plugins(d: &Data) -> Option<BTreeSet<String>> {
    let p = d.active();
    if p.needs_pin() {
        return None;
    }
    // Names are translated once at import, including those from the primary
    // inventory. Never dynamically authorize a newly installed scraper just
    // because it took the name of a missing or ambiguous old provider.
    crate::prefs::names(
        p.settings
            .get(SELECTED_PLUGINS)
            .map_or("[]", String::as_str),
    )
}

fn legacy_key(id: &str) -> String {
    let hash = id
        .encode_utf16()
        .fold(0u64, |h, c| h.wrapping_mul(31).wrapping_add(u64::from(c)));
    format!("legacy-{hash}")
}
fn release_key(t: &Title) -> String {
    format!("title-{:x}", Sha256::digest(t.key().as_bytes()))
}
fn canonical(raw: &str) -> String {
    if matches!(raw.len(), 40 | 64) && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        raw.to_ascii_lowercase()
    } else {
        String::new()
    }
}
fn release(group: &str, filename: &str, info_hash: &str) -> Option<Release> {
    let group = group.trim();
    if group.is_empty() || group.len() > 640 || group.chars().any(char::is_control) {
        return None;
    }
    let file = filename.trim();
    let file = if file.len() > 1024
        || file.contains(['/', '\\', '?', '#', '=', '@'])
        || file.chars().any(char::is_control)
    {
        ""
    } else {
        file
    };
    Some(Release {
        group: format!("{:x}", Sha256::digest(group.as_bytes())),
        filename: file.into(),
        info_hash: canonical(info_hash),
    })
}
fn import_releases(p: &mut Profile, legacy: &Legacy) {
    let Some(store) = legacy.get("nuvio_binge_group_cache") else {
        return;
    };
    let suffix = format!("_{}", p.slot);
    for (key, group) in store {
        let Some(hash) = key
            .strip_prefix("binge_group_")
            .and_then(|s| s.strip_suffix(&suffix))
        else {
            continue;
        };
        if !hash.bytes().all(|b| b.is_ascii_digit()) || hash.parse::<u64>().is_err() {
            continue;
        }
        let extra = |field: &str| {
            store
                .get(&format!("binge_group_{field}_{hash}{suffix}"))
                .map_or("", String::as_str)
        };
        if let Some(entry) = release(group, extra("fn"), extra("ih")) {
            p.binge_groups
                .entry(format!("legacy-{hash}"))
                .or_insert(entry);
        }
    }
}
/// Call only after the selected source successfully started. Desktop
/// remembers this per title even when future reuse is currently disabled.
pub fn playback_release(t: &Title, s: &Source) -> Option<(String, Release)> {
    if unresolved(s)
        || t.id.is_empty()
        || matches!(t.kind.as_str(), "tv" | "trailer")
        || matches!(s.provider.as_str(), "offline" | "local")
    {
        return None;
    }
    Some((release_key(t), release(&s.group, &s.filename, &s.info_hash)?))
}
pub fn remember(p: &mut Profile, t: &Title, s: &Source) -> bool {
    if p.needs_pin() { return false; }
    let Some((key, entry)) = playback_release(t, s) else { return false; };
    if p.binge_groups.get(&key) == Some(&entry) {
        return false;
    }
    p.binge_groups.insert(key, entry);
    true
}
fn remembered<'a>(d: &'a Data, t: &Title) -> Option<&'a Release> {
    let p = d.active();
    if p.needs_pin()
        || !Key::SameGroup.on(d)
        || p.settings.get(REUSE_GROUP).is_none_or(|v| v != "true")
    {
        return None;
    }
    p.binge_groups
        .get(&release_key(t))
        .or_else(|| p.binge_groups.get(&legacy_key(&t.id)))
}

const NO_CAM: &str = r"^(?!.*\b(cam|hdcam|ts|telesync)\b).*$";
const NO_REMUX: &str = r"(?is)^(?!.*\b(hdr|hdr10|dv|dolby|vision|hevc|remux|2160p)\b).+$";

pub const RULE_PRESETS: &[(&str, &str)] = &[
    ("Any 1080p+", r"(2160p|4k|1080p)"),
    ("4K / Remux", r"(2160p|4k|remux)"),
    ("1080p Standard", r"(1080p|full\s*hd)"),
    ("720p / Smaller", r"(720p|webrip|web-dl)"),
    ("WEB Sources", r"(web[-\s]?dl|webrip)"),
    ("BluRay Quality", r"(bluray|b[dr]rip|remux)"),
    ("HEVC / x265", r"(hevc|x265|h\.265)"),
    ("AVC / x264", r"(x264|h\.264|avc)"),
    ("HDR / Dolby Vision", r"(hdr|hdr10\+?|dv|dolby\s*vision)"),
    ("Dolby Atmos / DTS", r"(atmos|truehd|dts[-\s]?hd|dtsx?)"),
    ("English", r"(\beng\b|english)"),
    ("No CAM/TS", NO_CAM),
    ("No REMUX/HDR", NO_REMUX),
];

// Only the two exact legacy exclusions need negative lookahead. Run the
// bounded positive word test and negate its result. Never drop an unsupported
// user expression or replace it with a catch-all.
enum RuleMatcher {
    Include(regex::Regex),
    NoCam(regex::Regex),
    NoRemux(regex::Regex),
}
impl RuleMatcher {
    fn compile(raw: &str) -> Option<Self> {
        if raw.len() > 2048 || !raw.chars().any(char::is_alphanumeric) {
            return None;
        }
        let regex = |pattern: &str| {
            regex::RegexBuilder::new(pattern)
                .size_limit(1_048_576)
                .case_insensitive(true)
                .build()
                .ok()
        };
        Some(match raw.trim() {
            NO_CAM => Self::NoCam(regex(r"\b(cam|hdcam|ts|telesync)\b")?),
            NO_REMUX => Self::NoRemux(regex(r"\b(hdr|hdr10|dv|dolby|vision|hevc|remux|2160p)\b")?),
            pattern => Self::Include(regex(pattern)?),
        })
    }
    fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Include(re) => re.is_match(text),
            Self::NoCam(re) => {
                !text.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) && !re.is_match(text)
            }
            Self::NoRemux(re) => !text.is_empty() && !re.is_match(text),
        }
    }
}
pub fn valid_rule(value: &str) -> bool {
    value.is_empty() || RuleMatcher::compile(value).is_some()
}
fn rule(d: &Data) -> Option<RuleMatcher> {
    RuleMatcher::compile(Key::Rule.saved(d)?)
}
pub fn wants_auto(d: &Data, t: &Title) -> bool {
    !d.active().needs_pin()
        && (Key::Reuse.on(d)
            || remembered(d, t).is_some()
            || match Key::Selection.value(d) {
                "FIRST_STREAM" => true,
                "REGEX_MATCH" => rule(d).is_some(),
                _ => false,
            })
}
pub fn choices(d: &Data, t: &Title, i: usize) -> Vec<Source> {
    let Some(e) = t.episodes.get(i) else {
        return vec![];
    };
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in &d.active().downloads {
        if item.matches(t, e)
            && let Some(s) = item.local()
        {
            seen.insert(identity(&s));
            out.push(s)
        }
    }
    let embedded = e
        .sources
        .iter()
        .any(unresolved)
        .then(|| crate::providers::project(d.active(), e.sources.clone()));
    let mut access = None;
    let mut installed = None;
    for s in embedded
        .as_deref()
        .unwrap_or(&e.sources)
        .iter()
        .chain(
            d.active()
                .sources
                .get(&t.episode_key(e))
                .into_iter()
                .flatten(),
        )
        .chain(
            d.active()
                .fetched
                .get(&t.episode_key(e))
                .into_iter()
                .flatten(),
        )
    {
        if unresolved(s) {
            if e.unavailable
                || s.debrid.as_ref().is_some_and(|c| !c.matches_episode(e))
                || !installed
                    .get_or_insert_with(|| {
                        d.addons()
                            .iter()
                            .filter(|a| a.enabled && !a.needs_setup)
                            .map(Addon::identity)
                            .collect::<BTreeSet<_>>()
                    })
                    .contains(&s.provider)
                || !access
                    .get_or_insert_with(|| {
                        crate::integrations::debrid::projection::Access::new(d.active())
                    })
                    .eligible(s)
            {
                continue;
            }
        } else if s.uri.is_empty() {
            continue;
        }
        if seen.insert(identity(s)) {
            out.push(s.clone())
        }
    }
    out
}
fn target_filename(file: &str, ep: &Episode) -> String {
    use std::sync::LazyLock;
    static PARTS: LazyLock<[regex::Regex; 3]> = LazyLock::new(|| {
        [
            regex::Regex::new(r"(?i)(S)\s*([0-9]{1,3})\s*(E)\s*([0-9]{1,4})").unwrap(),
            regex::Regex::new(r"(?:^|[^0-9])([0-9]{1,2})([xX])([0-9]{1,4})").unwrap(),
            regex::Regex::new(r"(?i)\bEP?[.\s]?([0-9]{1,4})\b").unwrap(),
        ]
    });
    if ep.number == 0 || file.is_empty() {
        return file.into();
    }
    for (i, re) in PARTS.iter().enumerate() {
        if let Some(c) = re.captures(file) {
            let (season, episode) = match i {
                0 => (Some(2), 4),
                1 => (Some(1), 3),
                _ => (None, 1),
            };
            let mut name = file.to_owned();
            let mut replace = |n: usize, value: u32| {
                if let Some(m) = c.get(n) {
                    name.replace_range(m.range(), &format!("{value:0width$}", width = m.len()));
                }
            };
            replace(episode, ep.number);
            if let Some(n) = season {
                replace(n, ep.season);
            }
            return name;
        }
    }
    file.into()
}

#[derive(Default)]
struct Decision {
    order: Vec<usize>,
    early: bool,
}

fn decide(
    d: &Data,
    key: &str,
    media: Option<(&Title, &Episode)>,
    sources: &[Source],
    current: Option<&str>,
    early_only: bool,
) -> Decision {
    use Key::*;
    let mut result = Decision::default();
    if sources.is_empty() || d.active().needs_pin() {
        return result;
    }
    let next = current.is_some();
    if next
        && let Some(i) = sources
            .iter()
            .position(|s| s.provider == "offline" && s.available())
    {
        return Decision {
            order: vec![i],
            early: true,
        };
    }
    let mode = Selection.value(d);
    let manual = mode == "MANUAL";
    let manual_next = manual && next;
    let prefer = SameGroup.on(d);
    let group_only = manual_next && prefer && (!Next.on(d) || !NextFallback.on(d));
    let saved = if next {
        None
    } else {
        media.and_then(|(t, _)| remembered(d, t))
    };
    if manual_next && !Next.on(d) && !prefer || manual && !next && saved.is_none() && !Reuse.on(d) {
        return result;
    }

    // A manual next-episode request uses the currently enabled providers,
    // independent of hidden automatic mode settings. It cannot revive a
    // disabled provider, a revoked permission or a stale repository row.
    let scope = if manual_next {
        "ALL_SOURCES"
    } else if Scope.saved(d).is_some_and(|v| Scope.validate(v).is_err()) {
        ""
    } else {
        Scope.value(d)
    };
    let names = if manual_next {
        Some(BTreeSet::new())
    } else {
        crate::prefs::names(ProvidersList.saved(d).unwrap_or("[]"))
    };
    let addons = d
        .addons()
        .iter()
        .filter(|a| {
            a.enabled
                && !a.needs_setup
                && names
                    .as_ref()
                    .is_some_and(|n| n.is_empty() || n.contains(&a.name) || n.contains(a.display()))
        })
        .map(|a| a.identity())
        .collect::<BTreeSet<_>>();
    let selected = if manual_next {
        Some(BTreeSet::new())
    } else {
        selected_plugins(d)
    };
    let state = sources
        .iter()
        .any(|s| s.provider.starts_with("plugin-") || !s.plugin_id.is_empty())
        .then(|| inventory(d));
    let plugins = state
        .iter()
        .flat_map(|state| selectable(state, media.map(|(t, _)| t.kind.as_str())))
        .filter(|(_, s)| {
            selected
                .as_ref()
                .is_some_and(|ids| ids.is_empty() || ids.contains(&s.id))
        })
        .map(|(r, s)| (s.id.as_str(), r.id.as_str()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let allowed = |s: &Source| {
        if unresolved(s) || media.is_some() && !s.available() {
            return false;
        }
        if !s.plugin_id.is_empty() || s.provider.starts_with("plugin-") {
            let id = scraper_id(s);
            return matches!(scope, "ALL_SOURCES" | "ENABLED_PLUGINS_ONLY")
                && plugins
                    .get(id)
                    .is_some_and(|r| s.provider == id || s.provider == *r);
        }
        if matches!(s.provider.as_str(), "offline" | "local") {
            return true;
        }
        if let Some(server) = &s.server {
            return matches!(scope, "ALL_SOURCES" | "INSTALLED_ADDONS_ONLY")
                && server
                    .item
                    .active(d.active())
                    .is_some_and(|c| c.row_source() == s.provider);
        }
        if s.provider.starts_with("addon-") {
            return matches!(scope, "ALL_SOURCES" | "INSTALLED_ADDONS_ONLY")
                && addons.contains(&s.provider);
        }
        // Embedded and generated sources have no named add-on or scraper.
        scope == "ALL_SOURCES" && matches!(s.provider.as_str(), "" | "fixture" | "embedded")
    };
    let eligible = sources
        .iter()
        .enumerate()
        .filter_map(|(i, s)| allowed(s).then_some(i))
        .collect::<Vec<_>>();
    if !next
        && Reuse.on(d)
        && let Some(v) = d.active().progress.get(key)
        && now()
            .checked_sub(v.updated_ms)
            .is_some_and(|ms| ms < ReuseFor.number(d) as u64 * 3_600_000)
        && let Some(&i) = eligible
            .iter()
            .find(|&&i| sources[i].available() && identity(&sources[i]) == v.source_identity)
    {
        result.order.push(i);
    }
    // The current session's release wins on Next. Ordinary Play only looks
    // up the saved title when both preference switches are enabled.
    let matches = |s: &Source| {
        if !prefer || s.group.trim().is_empty() {
            return false;
        }
        match current {
            Some(group) => s.group.trim() == group.trim(),
            None => saved.is_some_and(|r| {
                r.group == format!("{:x}", Sha256::digest(s.group.trim().as_bytes()))
            }),
        }
    };
    let same = eligible
        .iter()
        .copied()
        .filter(|&i| matches(&sources[i]))
        .collect::<Vec<_>>();
    let most_precise = if let (Some(r), Some((_, ep))) = (saved, media) {
        let filename = target_filename(&r.filename, ep);
        same.iter()
            .copied()
            .find(|&i| !filename.is_empty() && filename.eq_ignore_ascii_case(&sources[i].filename))
            .or_else(|| {
                same.iter().copied().find(|&i| {
                    !r.info_hash.is_empty()
                        && r.info_hash.eq_ignore_ascii_case(&sources[i].info_hash)
                })
            })
    } else {
        None
    };
    if let Some(i) = most_precise.or_else(|| same.first().copied()) {
        result.order.push(i);
    }
    result.early = !result.order.is_empty();
    if early_only {
        return result;
    }
    if !group_only {
        match mode {
            "MANUAL" if manual_next && Next.on(d) => result.order.extend(eligible),
            "FIRST_STREAM" => result.order.extend(eligible),
            "REGEX_MATCH" => {
                if let Some(re) = rule(d) {
                    result.order.extend(eligible.into_iter().filter(|&i| {
                        let s = &sources[i];
                        re.is_match(&format!(
                            "{} {} {} {}",
                            s.name, s.detail, s.provider, s.filename
                        ))
                    }));
                }
            }
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    result.order.retain(|&i| {
        if !seen.insert(i) {
            return false;
        }
        let s = &sources[i];
        let hash = canonical(&s.info_hash);
        hash.is_empty() || hashes.insert((scraper_id(s), hash))
    });
    let max = if !manual && Fallback.on(d) {
        Attempts.number(d) as usize
    } else {
        1
    };
    result.order.truncate(max);
    result
}

pub fn automatic_for(
    d: &Data,
    t: &Title,
    ep: &Episode,
    sources: &[Source],
    current: Option<&str>,
) -> Vec<usize> {
    decide(
        d,
        &t.episode_key(ep),
        Some((t, ep)),
        sources,
        current,
        false,
    )
    .order
}
/// The presentation may bypass the ordinary search deadline only if the
/// chosen source is a valid exact reuse or a preferred group match.
pub fn preferred(
    d: &Data,
    t: &Title,
    ep: &Episode,
    sources: &[Source],
    current: Option<&str>,
) -> bool {
    if current.is_none() && !Key::Reuse.on(d) && remembered(d, t).is_none() {
        return false;
    }
    decide(d, &t.episode_key(ep), Some((t, ep)), sources, current, true).early
}

pub fn automatic(d: &Data, key: &str, sources: &[Source], group: Option<&str>) -> Vec<usize> {
    let media = d.active().titles.iter().find_map(|t| {
        t.episodes
            .iter()
            .find(|e| t.episode_key(e) == key)
            .map(|ep| (t, ep))
    });
    decide(d, key, media, sources, group, false).order
}
pub fn preload(d: &Data, position: f64, duration: f64) -> bool {
    let lead = Key::Deadline.number(d).clamp(10, 30) as f64;
    Key::Preload.on(d)
        && duration >= 121.
        && position > 0.
        && (duration - position <= lead || next_prompt(d, position + lead, duration))
}
#[derive(Default, Debug, Clone, Copy)]
pub struct Seek {
    target: Option<f64>,
    pub commits: u32,
}
impl Seek {
    pub fn preview(&mut self, to: f64, duration: f64) {
        if to.is_finite() && duration > 0. {
            self.target = Some(to.clamp(0., duration))
        }
    }
    pub fn position(&self, actual: f64) -> f64 {
        self.target.unwrap_or(actual)
    }
    pub fn active(&self) -> bool {
        self.target.is_some()
    }
    pub fn cancel(&mut self) -> bool {
        self.target.take().is_some()
    }
    pub fn commit(&mut self) -> Option<f64> {
        let target = self.target.take()?;
        self.commits += 1;
        Some(target)
    }
}
// One automatic reopen per interruption. Only sustained playback re-arms it.
#[derive(Default)]
pub struct Recovery {
    from: Option<f64>,
}
impl Recovery {
    pub fn pending(&self) -> bool {
        self.from.is_some()
    }
    pub fn arm(&mut self, position: f64, duration: Option<f64>, seekable: bool) -> bool {
        if !seekable || self.pending() || !duration.is_some_and(|d| d > position + 5.) {
            return false;
        }
        self.from = Some(position);
        true
    }
    pub fn observe(&mut self, position: f64, seeking: bool) {
        if !seeking && self.from.is_some_and(|t| position >= t + 10.) {
            self.from = None
        }
    }
}
pub fn next_prompt(d: &Data, position: f64, duration: f64) -> bool {
    duration >= 121. && position > 0. && position >= next_threshold(d, duration)
}
pub fn next_threshold(d: &Data, duration: f64) -> f64 {
    if Key::NextThreshold.value(d) == "PERCENTAGE" {
        duration * Key::NextPercent.value(d).parse::<f64>().unwrap_or(99.) / 100.
    } else {
        (duration - Key::NextMinutes.value(d).parse::<f64>().unwrap_or(2.) * 60.).max(0.)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_reopen_waits_for_progress() {
        let mut repair = Recovery::default();
        assert!(!repair.arm(31., None, true));
        assert!(!repair.arm(31., Some(36.), true));
        assert!(!repair.arm(31., Some(120.), false));
        assert!(repair.arm(31., Some(120.), true));
        assert!(!repair.arm(31., Some(120.), true));
        repair.observe(83., true);
        assert!(repair.pending());
        repair.observe(40., false);
        assert!(repair.pending());
        repair.observe(41., false);
        assert!(!repair.pending());
    }
    #[test]
    fn next_threshold_preserves_legacy_fractions() {
        let mut d = Data::default();
        Key::NextPercent.set(&mut d, Some("99.5")).unwrap();
        assert!(!next_prompt(&d, 198., 200.));
        assert!(next_prompt(&d, 199., 200.));
        Key::NextThreshold
            .set(&mut d, Some("MINUTES_BEFORE_END"))
            .unwrap();
        Key::NextMinutes.set(&mut d, Some("2.0")).unwrap();
        assert!(next_prompt(&d, 80., 200.));
        assert!(!next_prompt(&d, 79., 200.));
    }
    #[test]
    fn preview_never_follows_ticks_or_commits_twice() {
        let mut s = Seek::default();
        s.preview(34., 120.);
        assert_eq!(s.position(26.), 34.);
        assert!(s.cancel());
        assert_eq!(s.commit(), None);
        s.preview(129., 120.);
        assert_eq!(s.commit(), Some(120.));
        assert!(s.commit().is_none());
        assert_eq!(s.commits, 1)
    }
    #[test]
    fn selection_bounds_and_invalid_rules() {
        let mut d = Data::default();
        let sources = ["A 720P", "B 1080p", "C 1080p", "D 1080p"].map(|s| Source {
            name: s.into(),
            ..Default::default()
        });
        let run = |d: &Data| automatic(d, "k", &sources, None);
        assert!(run(&d).is_empty());
        Key::Selection.set(&mut d, Some("REGEX_MATCH")).unwrap();
        assert!(run(&d).is_empty());
        Key::Rule.set(&mut d, Some("1080P")).unwrap();
        assert_eq!(run(&d), [1]);
        Key::Fallback.set(&mut d, Some("true")).unwrap();
        Key::Attempts.set(&mut d, Some("2")).unwrap();
        assert_eq!(run(&d), [1, 2]);
        d.active_mut()
            .settings
            .insert("stream_auto_play_regex".into(), "(?=x)".into());
        assert!(run(&d).is_empty());
        assert_eq!(Key::Rule.saved(&d), Some("(?=x)"));
    }
}
