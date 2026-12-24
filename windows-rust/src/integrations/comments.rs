//! Authenticated Trakt title comments. Text stays in a bounded per-viewer
//! memory cache. This path never sends reactions, comments or playback.
use super::*;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub const ENABLED: &str = "trakt_comments_enabled";
const BAD: &str = "Trakt returned incomplete comments. Try again.";
const TARGET: &str = "A unique movie or series ID is needed to load comments.";
const TTL: Duration = Duration::from_secs(600);
const MAX_PAGES: usize = 12;

#[derive(Clone, PartialEq)]
pub struct Comment {
    pub id: u64,
    pub author: String,
    pub username: String,
    pub text: String,
    pub created: String,
    pub updated: String,
    pub spoiler: bool,
    pub review: bool,
    pub likes: u64,
    pub rating: Option<u8>,
}
#[derive(Clone, PartialEq)]
pub struct Page {
    pub items: Vec<Comment>,
    pub page: usize,
    pub pages: usize,
    pub total: usize,
}

#[derive(Clone, PartialEq)]
struct Target {
    title: String,
    kind: &'static str,
    imdb: Option<String>,
    tmdb: Option<u32>,
}
#[derive(Clone)]
struct Entry {
    target: Target,
    page: Page,
    started: Instant,
}
#[derive(Clone, Default)]
pub(super) struct Cache(Arc<Mutex<VecDeque<Entry>>>);
impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Cache {
    fn get(&self, target: &Target, page: usize) -> Option<Page> {
        self.0
            .lock()
            .ok()?
            .iter()
            .find(|entry| {
                entry.target == *target && entry.page.page == page && entry.started.elapsed() < TTL
            })
            .map(|e| e.page.clone())
    }
    fn insert(&self, target: Target, page: &Page, force: bool) {
        let Ok(mut entries) = self.0.lock() else {
            return;
        };
        entries.retain(|entry| {
            entry.started.elapsed() < TTL
                && (entry.target != target
                    || !force && entry.page.page != page.page && entry.page.total == page.total)
        });
        while entries.len() >= MAX_PAGES {
            entries.pop_front();
        }
        entries.push_back(Entry {
            target,
            page: page.clone(),
            started: Instant::now(),
        });
    }
}
fn imdb(value: &str) -> bool {
    value
        .strip_prefix("tt")
        .is_some_and(|s| (5..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
}
fn target(t: &Title) -> Option<Target> {
    if t.id.is_empty()
        || t.id.starts_with("srv1:")
        || matches!(t.provider.as_str(), "local" | "server" | "offline")
    {
        return None;
    }
    let kind = match t.kind.as_str() {
        "movie" => "movie",
        "series" | "show" | "tv" => "show",
        _ => return None,
    };
    let mut direct = None;
    let mut mapped = None;
    for raw in std::iter::once(&t.id).chain(&t.external_ids) {
        for part in raw.split(':').map(str::trim).filter(|s| imdb(s)) {
            if direct
                .replace(part.to_owned())
                .is_some_and(|old| old != part)
            {
                return None;
            }
        }
        // Numeric media IDs are TMDB candidates only in a TMDB field or
        // as the entire ID. Never interpret an episode coordinate as a title.
        let raw = raw.strip_prefix("tmdb:").unwrap_or(raw);
        if let Ok(id) = raw.parse::<u32>()
            && id > 0
            && mapped.replace(id).is_some_and(|old| old != id)
        {
            return None;
        }
    }
    (direct.is_some() || mapped.is_some()).then(|| Target {
        title: t.key(),
        kind,
        imdb: direct,
        tmdb: mapped,
    })
}

pub fn enabled(p: &Profile) -> bool {
    !p.needs_pin()
        && p.tracking.connected(Trakt)
        && p.settings.get(ENABLED).is_none_or(|v| v == "true")
}
pub fn eligible(p: &Profile, t: &Title) -> bool {
    enabled(p) && target(t).is_some()
}
pub fn set_enabled(p: &mut Profile, on: bool) -> Result<()> {
    if p.needs_pin() || !p.tracking.connected(Trakt) {
        return Err(MISSING.into());
    }
    if enabled(p) != on {
        p.settings.insert(ENABLED.into(), on.to_string());
        p.tracking.comments = Cache::default();
        p.tracking.bump(Trakt);
    }
    Ok(())
}

pub struct Job {
    request: super::Job,
    target: Target,
    page: usize,
    cached: Option<Page>,
    force: bool,
}
pub struct Reply {
    target: Target,
    force: bool,
    response: Response,
}
enum Response {
    Cached(Scope, Page, Lease),
    Fetched(Box<scoped::Read<Page>>),
}
impl Job {
    pub fn new(p: &Profile, t: &Title, page: usize, force: bool) -> Result<Self> {
        if !enabled(p) {
            return Err("Connect Trakt and enable comments first.".into());
        }
        if !(1..=10_000).contains(&page) {
            return Err(BAD.into());
        }
        let target = target(t).ok_or(TARGET)?;
        let request = super::Job::sync(p, Trakt)?;
        let cached = if force {
            None
        } else {
            p.tracking.comments.get(&target, page)
        };
        Ok(Self {
            request,
            target,
            page,
            cached,
            force,
        })
    }
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        let response = if let Some(page) = self.cached {
            Response::Cached(self.request.scope, page, self.request.lease)
        } else {
            Response::Fetched(Box::new(self.request.read_only(
                agent,
                alive,
                |client| fetch(client, &self.target, self.page),
            )?))
        };
        Ok(Reply {
            target: self.target,
            force: self.force,
            response,
        })
    }
}
impl Reply {
    pub fn apply(self, p: &mut Profile, t: &Title) -> Result<Page> {
        if !enabled(p) || target(t).as_ref() != Some(&self.target) {
            return Err(STALE.into());
        }
        match self.response {
            Response::Cached(scope, page, _lease) => {
                scope.check(p)?;
                Ok(page)
            }
            Response::Fetched(read) => {
                let page = read.apply(p)?;
                p.tracking.comments.insert(self.target, &page, self.force);
                Ok(page)
            }
        }
    }
}

fn resolve(client: &mut Client<'_>, target: &Target) -> Result<Option<String>> {
    if let Some(id) = &target.imdb {
        return Ok(Some(id.clone()));
    }
    let tmdb = target.tmdb.ok_or(TARGET)?;
    let matches = client.get(&format!("/search/tmdb/{tmdb}?type={}", target.kind))?;
    let rows = matches
        .as_array()
        .filter(|rows| rows.len() <= 100)
        .ok_or(BAD)?;
    let mut found = None;
    for row in rows.iter().filter(|r| r["type"] == target.kind) {
        let ids = &row[target.kind]["ids"];
        if ids["tmdb"].as_u64() != Some(tmdb.into()) || found.is_some() {
            return Err(TARGET.into());
        }
        found = Some(if let Some(id) = ids["imdb"].as_str().filter(|s| imdb(s)) {
            id.to_owned()
        } else if let Some(id) = ids["trakt"].as_u64().filter(|n| *n > 0) {
            id.to_string()
        } else {
            ids["slug"]
                .as_str()
                .filter(|s| writes::valid_id(s))
                .ok_or(BAD)?
                .to_owned()
        });
    }
    Ok(found)
}
fn fetch(client: &mut Client<'_>, target: &Target, page: usize) -> Result<Page> {
    let empty = || Page {
        items: vec![],
        page,
        pages: 0,
        total: 0,
    };
    let Some(id) = resolve(client, target)? else {
        return Ok(empty());
    };
    let path = format!(
        "/{}s/{id}/comments/likes?page={page}&limit=100",
        target.kind
    );
    let reply = client.fetch(&path, None, false)?;
    if reply.code == 404 {
        return Ok(empty());
    }
    let pages = reply.pages.unwrap_or(page);
    let count = reply.items;
    if pages > 10_000 || reply.page.is_some_and(|p| p != page) {
        return Err(BAD.into());
    }
    let data = reply.value()?;
    let rows = data
        .as_array()
        .filter(|rows| rows.len() <= 100)
        .ok_or(BAD)?;
    let total = count.unwrap_or(rows.len());
    if !rows.is_empty() && pages < page || total < rows.len() {
        return Err(BAD.into());
    }
    let mut items = vec![];
    let mut seen = BTreeMap::<u64, usize>::new();
    let tags = regex::Regex::new(r"(?i)\[/?spoiler\]").map_err(|_| BAD)?;
    for row in rows {
        if !row.is_object() {
            return Err(BAD.into());
        }
        if row["comment"].is_null() {
            continue;
        }
        let raw = row["comment"].as_str().ok_or(BAD)?;
        if raw.len() > 32768 {
            return Err(BAD.into());
        }
        let text = clean(&tags.replace_all(raw, ""), 8192);
        if text.is_empty() {
            continue;
        }
        let id = row["id"].as_u64().filter(|n| *n > 0).ok_or(BAD)?;
        let username = clean(row["user"]["username"].as_str().unwrap_or(""), 96);
        let mut author = clean(row["user"]["name"].as_str().unwrap_or(""), 96);
        if author.is_empty() {
            author = if username.is_empty() {
                "Trakt user".into()
            } else {
                username.clone()
            }
        }
        let stamp = |s: &str| clean(row[s].as_str().unwrap_or(""), 48);
        let comment = Comment {
            id,
            author,
            username,
            text,
            created: stamp("created_at"),
            updated: stamp("updated_at"),
            // Malformed spoiler flags and partial tags also require a reveal.
            spoiler: (!row["spoiler"].is_null() && row["spoiler"] != false) || tags.is_match(raw),
            review: row["review"] == true,
            likes: row["likes"].as_u64().unwrap_or_default(),
            rating: row["user_stats"]["rating"]
                .as_u64()
                .filter(|n| (1..=10).contains(n))
                .map(|n| n as u8),
        };
        if [
            &client.login.access,
            &client.login.secret,
            &client.login.refresh,
            &client.login.client,
        ]
        .into_iter()
        .filter(|k| k.len() >= 8)
        .any(|key| {
            [
                &comment.author,
                &comment.username,
                &comment.text,
                &comment.created,
                &comment.updated,
            ]
            .into_iter()
            .any(|s| s.contains(key.as_str()))
        }) {
            return Err(BAD.into());
        }
        if let Some(index) = seen.get(&id) {
            if items[*index] != comment {
                return Err(BAD.into());
            }
        } else {
            seen.insert(id, items.len());
            items.push(comment);
        }
    }
    Ok(Page {
        items,
        page,
        pages,
        total,
    })
}
fn clean(value: &str, max: usize) -> String {
    let mut chars = value.chars();
    let end = chars.nth(max * 4).map_or(value.len(), |c| {
        value.len() - chars.as_str().len() - c.len_utf8()
    });
    value[..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}
