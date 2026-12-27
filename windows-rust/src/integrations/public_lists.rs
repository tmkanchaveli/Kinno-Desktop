//! Public Trakt collection sources. The public reader has no account token,
//! refresh token or client secret. A pasted URL is parsed, never followed.
use super::*;
use crate::providers::{Batch, segment};
use std::collections::BTreeSet;
const BAD: &str = "Use a public Trakt list ID or a Trakt list link.";
pub const PAGE: usize = 50;
const LIMIT: usize = 2_000;
const MISSING_LIST: &str = "This Trakt list could not be found or is private.";
const REGISTRATION: &str = "Reconnect Trakt to use public lists.";

#[derive(Clone)]
pub struct Client {
    client_id: String,
    fixture: Option<String>,
    scope: Option<Scope>,
}
#[derive(Clone, PartialEq)]
pub struct Summary {
    pub id: u64,
    pub title: String,
    pub cover: String,
    pub owner: String,
    pub count: Option<u64>,
    pub likes: Option<u64>,
    pub sort_by: String,
    pub sort_how: String,
}
impl Summary {
    pub fn source(&self, series: bool) -> Value {
        json!({"provider":"trakt","traktListId":self.id,"title":self.title,
            "mediaType":if series{"tv"}else{"movie"},"sortBy":self.sort_by,"sortHow":self.sort_how})
    }
}
fn sort(v: &Value) -> (&'static str, &'static str) {
    let by = v["sortBy"]
        .as_str()
        .or_else(|| v["sort_by"].as_str())
        .unwrap_or_default();
    let how = v["sortHow"]
        .as_str()
        .or_else(|| v["sort_how"].as_str())
        .unwrap_or_default();
    (
        [
            "rank",
            "added",
            "title",
            "released",
            "runtime",
            "popularity",
            "percentage",
            "votes",
        ]
        .into_iter()
        .find(|s| s.eq_ignore_ascii_case(by.trim()))
        .unwrap_or("rank"),
        if how.trim().eq_ignore_ascii_case("desc") {
            "desc"
        } else {
            "asc"
        },
    )
}
fn number(v: &Value) -> Option<u64> {
    let n = v.as_u64().or_else(|| {
        let text = v.as_str()?.trim();
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    })?;
    (1..=i64::MAX as u64).contains(&n).then_some(n)
}

fn safe_text(v: &Value, limit: usize) -> String {
    let Some(raw) = v.as_str() else {
        return String::new();
    };
    let text: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(limit)
        .collect();
    let lower = text.to_ascii_lowercase();
    if [
        "://",
        "bearer ",
        "token=",
        "api_key=",
        "apikey=",
        "client_secret=",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return String::new();
    }
    text.trim().to_owned()
}

pub(super) fn artwork(images: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| match &images[*key] {
            Value::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        })
        .flat_map(|values| values.iter().take(8))
        .filter_map(Value::as_str)
        .find_map(|raw| {
            let raw = raw.trim();
            if raw.len() > 1024
                || raw.contains(['?', '#', '@', '\\'])
                || raw.chars().any(char::is_control)
            {
                return None;
            }
            let path = raw
                .strip_prefix("https://")
                .or_else(|| raw.strip_prefix("//"))
                .unwrap_or(raw);
            let (host, tail) = path.split_once('/')?;
            if !matches!(
                host,
                "image.tmdb.org" | "media.trakt.tv" | "walter.trakt.tv" | "walter-r2.trakt.tv" | "images.trakt.tv"
            ) || tail.is_empty()
                || tail.split('/').any(|s| matches!(s, "." | ".."))
                || !tail
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
            {
                return None;
            }
            Some(format!("https://{path}"))
        })
        .unwrap_or_default()
}

fn decode(v: &Value, requested: Option<u64>) -> Option<Summary> {
    if !v.is_object()
        || !v["privacy"].is_null() && !v["privacy"].as_str()?.eq_ignore_ascii_case("public")
    {
        return None;
    }
    let raw_id = &v["ids"]["trakt"];
    let id = if raw_id.is_null() && v["name"].is_string() {
        requested?
    } else {
        number(raw_id)?
    };
    if requested.is_some_and(|n| n != id) {
        return None;
    }
    let name = safe_text(&v["name"], 160);
    let title = if name.is_empty() {
        format!("Trakt list {id}")
    } else {
        name
    };
    let cover = artwork(&v["images"], &["posters"]);
    let owner = safe_text(&v["user"]["username"], 96);
    let (by, how) = sort(v);
    Some(Summary {
        id,
        title,
        cover,
        owner,
        count: v["item_count"].as_u64(),
        likes: v["likes"].as_u64(),
        sort_by: by.into(),
        sort_how: how.into(),
    })
}
fn looks_like_link(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    [
        "://",
        "trakt.tv/",
        "?id=",
        "&id=",
        "www.",
        "https:",
        "http:",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || lower.starts_with("//")
}
fn link_or_id(input: &str) -> bool {
    let digits = input.strip_prefix(['+', '-']).unwrap_or(input);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) || looks_like_link(input)
}
fn list_key(key: &str) -> Result<String> {
    if !writes::valid_id(key) || !key.bytes().any(|c| c.is_ascii_alphanumeric()) {
        return Err(BAD.into());
    }
    if key.bytes().all(|b| b.is_ascii_digit()) {
        let n = key.parse::<i64>().map_err(|_| BAD)?;
        if n <= 0 {
            return Err(BAD.into());
        }
        Ok(n.to_string())
    } else if key.starts_with('-') && key[1..].bytes().all(|b| b.is_ascii_digit()) {
        Err(BAD.into())
    } else {
        Ok(key.to_owned())
    }
}
fn parse(raw: &str) -> Result<String> {
    let raw = raw.trim();
    if writes::valid_id(raw) {
        return list_key(raw);
    }
    if raw.len() > 2048 || raw.contains('\\') || raw.chars().any(char::is_control) {
        return Err(BAD.into());
    }
    let address = raw.split(['?', '#']).next().ok_or(BAD)?;
    if address.contains(['@', '%']) || address.split('/').any(|p| matches!(p, "." | "..")) {
        return Err(BAD.into());
    }
    let u = if raw.to_ascii_lowercase().starts_with("trakt.tv/")
        || raw.to_ascii_lowercase().starts_with("www.trakt.tv/")
    {
        Url::parse(&format!("https://{raw}"))
    } else {
        Url::parse(raw)
    }
    .map_err(|_| BAD)?;
    if u.scheme() != "https"
        || !matches!(u.host_str(), Some("trakt.tv" | "www.trakt.tv"))
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
    {
        return Err(BAD.into());
    }
    let path = u.path().trim_matches('/').split('/').collect::<Vec<_>>();
    let mut ids = u.query_pairs().filter(|(k, _)| k == "id");
    let explicit = ids.next().map(|(_, v)| list_key(&v)).transpose()?;
    if ids.next().is_some() {
        return Err(BAD.into());
    }
    let key = match path.as_slice() {
        [lists, slug] if lists.eq_ignore_ascii_case("lists") => list_key(slug)?,
        [users, user, lists, slug]
            if users.eq_ignore_ascii_case("users")
                && lists.eq_ignore_ascii_case("lists")
                && writes::valid_id(user) =>
        {
            list_key(slug)?
        }
        [lists] if lists.eq_ignore_ascii_case("lists") => {
            return explicit.ok_or_else(|| BAD.into());
        }
        _ => return Err(BAD.into()),
    };
    if explicit.as_ref().is_some_and(|id| id != &key) {
        return Err(BAD.into());
    }
    Ok(key)
}

#[derive(Clone, Copy)]
pub enum Order {
    Popular,
    Trending,
}

fn parts(v: &Value) -> Option<(u64, &'static str, &'static str, &'static str)> {
    if !v["provider"].as_str()?.eq_ignore_ascii_case("trakt") {
        return None;
    }
    let id = number(&v["traktListId"])?;
    let (by, how) = sort(v);
    let media = match &v["mediaType"] {
        Value::Null => "movie",
        other => other.as_str()?.trim(),
    };
    let kind = match media.to_ascii_lowercase().as_str() {
        "tv" | "series" => "show",
        "movie" | "" => "movie",
        _ => return None,
    };
    Some((id, kind, by, how))
}
pub fn query_id(source: &Value) -> Option<String> {
    let (id, kind, by, how) = parts(source)?;
    Some(format!("trakt:{id}:{kind}:{by}:{how}"))
}
/// Public results belong to the viewer who chose this registration. Keep the
/// cache stable on token refresh, but never reuse it after an account change.
pub(crate) fn scoped_id(p: &Profile, source: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let id = query_id(source).ok_or(BAD)?;
    let client = Client::from_profile(p)?;
    let scope = client.scope.as_ref().ok_or(STALE)?;
    let fields = json!([
        scope.slot, scope.owner, scope.server, scope.remote_id, scope.kinno_account,
        p.tracking.accounts[&Trakt].login.subject, client.client_id, client.fixture
    ]);
    Ok(format!("{id}:{:x}", Sha256::digest(fields.to_string())))
}
impl Client {
    pub fn from_profile(p: &Profile) -> Result<Self> {
        if p.needs_pin() || !p.tracking.connected(Trakt) {
            return Err("Connect Trakt for public lists.".into());
        }
        let login = &p.tracking.accounts[&Trakt].login;
        Ok(Self {
            client_id: auth::credential(&login.client).map_err(|_| REGISTRATION)?,
            fixture: login.fixture.clone(),
            scope: Some(Scope::new(p, Trakt)?),
        })
    }
    /// For deployments with a separately supplied app registration.
    pub fn new(client_id: &str) -> Result<Self> {
        Ok(Self {
            client_id: auth::credential(client_id)?,
            fixture: None,
            scope: None,
        })
    }

    /// Guard asynchronous UI replies. A standalone app client has no viewer binding.
    pub fn check_profile(&self, p: &Profile) -> Result<()> {
        self.scope.as_ref().ok_or(STALE)?.check(p)?;
        let login = &p.tracking.accounts.get(&Trakt).ok_or(STALE)?.login;
        if !p.tracking.connected(Trakt)
            || self.client_id != login.client.trim()
            || self.fixture != login.fixture
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    fn raw(&self, a: &ureq::Agent, alive: &AtomicBool, path: &str) -> Result<http::Response> {
        if self.fixture.is_some() != net::isolated() && !cfg!(test) {
            return Err(STALE.into());
        }
        if cfg!(test) && self.fixture.is_none() {
            return Err(STALE.into());
        }
        let mut public = Login {
            client: self.client_id.clone(),
            fixture: self.fixture.clone(),
            ..Default::default()
        };
        let mut client = http::Client::new(a, alive, Trakt, &mut public);
        let response = client.raw(path, None, false, false)?;
        tasks::check(alive)?;
        match response.code {
            401 => Err(REGISTRATION.into()),
            403 | 404 => Err(MISSING_LIST.into()),
            _ => Ok(response),
        }
    }
    pub fn lookup(&self, a: &ureq::Agent, alive: &AtomicBool, input: &str) -> Result<Summary> {
        let key = parse(input)?;
        let v = self
            .raw(a, alive, &format!("/lists/{key}?extended=full,images"))?
            .value()?;
        let summary = decode(&v, key.parse().ok()).ok_or(INVALID)?;
        tasks::check(alive)?;
        Ok(summary)
    }
    fn results(&self, a: &ureq::Agent, alive: &AtomicBool, path: &str) -> Result<Vec<Summary>> {
        let v = self.raw(a, alive, path)?.value()?;
        let mut seen = BTreeSet::new();
        let results = v
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .take(20)
            .filter(|r| {
                r["type"].is_null()
                    || r["type"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("list"))
            })
            .filter_map(|row| {
                let mut list = decode(&row["list"], None)?;
                list.likes = row["like_count"].as_u64().or(list.likes);
                Some(list)
            })
            .filter(|s| seen.insert(s.id))
            .collect();
        tasks::check(alive)?;
        Ok(results)
    }
    /// Route the editor's single input without forwarding pasted URLs to search.
    pub fn find(&self, a: &ureq::Agent, alive: &AtomicBool, input: &str) -> Result<Vec<Summary>> {
        tasks::check(alive)?;
        let input = input.trim();
        if input.len() > 2048 {
            return Err(BAD.into());
        }
        if link_or_id(input) {
            self.lookup(a, alive, input).map(|s| vec![s])
        } else {
            self.search(a, alive, input)
        }
    }
    pub fn search(&self, a: &ureq::Agent, alive: &AtomicBool, query: &str) -> Result<Vec<Summary>> {
        tasks::check(alive)?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(vec![]);
        }
        if query.len() > 512 || query.chars().any(char::is_control) {
            return Err("Use a shorter search.".into());
        }
        if looks_like_link(query) || safe_text(&Value::String(query.into()), 512) != query {
            return Err(BAD.into());
        }
        self.results(
            a,
            alive,
            &format!(
                "/search/list?query={}&extended=full,images&page=1&limit=20",
                segment(query)
            ),
        )
    }
    pub fn browse(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        order: Order,
    ) -> Result<Vec<Summary>> {
        let rank = match order {
            Order::Popular => "popular",
            Order::Trending => "trending",
        };
        self.results(
            a,
            alive,
            &format!("/lists/{rank}?extended=full,images&page=1&limit=20"),
        )
    }
    /// Pass the previous raw offset from sets::Page. A zero count with
    /// populated titles denotes the terminal page for sets::apply.
    pub fn page(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        source: &Value,
        skip: usize,
    ) -> Result<Batch> {
        let (id, kind, by, how) = parts(source).ok_or(BAD)?;
        if !skip.is_multiple_of(PAGE) || skip >= LIMIT {
            return Err("Refresh this list to load more.".into());
        }
        let page = 1 + skip / PAGE;
        let r=self.raw(a,alive,&format!("/lists/{id}/items/{kind}?extended=full,images&page={page}&limit={PAGE}&sort_by={by}&sort_how={how}"))?;
        let pages = r.pages;
        let received = r.page;
        let data = r.value()?;
        if received.is_some_and(|n| n != page) {
            return Err(INVALID.into());
        }
        let items = data.as_array().ok_or(INVALID)?;
        if items.len() > PAGE || !items.is_empty() && pages.is_some_and(|n| n < page) {
            return Err(INVALID.into());
        }
        let titles = previews(items, kind, alive)?;
        let more = pages.is_some_and(|n| page < n) && !titles.is_empty() && skip + PAGE < LIMIT;
        tasks::check(alive)?;
        Ok(Batch {
            titles,
            count: if more { PAGE } else { 0 },
        })
    }
}

/// Reuse the tracker alias checks for numeric IDs. Keep the legacy slug-only
/// fallback separate so it never collides with a numeric tracker account ID.
fn previews(items: &[Value], kind: &str, alive: &AtomicBool) -> Result<Vec<Title>> {
    let movie = kind == "movie";
    let media_type = if movie { "movie" } else { "series" };
    let mut builder = feeds::Builder::default();
    let mut indexed = Vec::new();
    let mut slugs = BTreeSet::new();
    let mut extra = Vec::new();
    for item in items {
        tasks::check(alive)?;
        let media = &item[kind];
        if !item.is_object() || !media.is_null() && !media.is_object() {
            return Err(INVALID.into());
        }
        if media.is_null() {
            continue;
        }
        let name = safe_text(
            if media["title"].is_null() {
                &media["name"]
            } else {
                &media["title"]
            },
            240,
        );
        if name.is_empty() {
            continue;
        }
        let ids = &media["ids"];
        let imdb = ids["imdb"].as_str().filter(|s| {
            s.strip_prefix("tt").is_some_and(|n| {
                (5..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
            })
        });
        let tmdb = number(&ids["tmdb"]);
        let trakt = number(&ids["trakt"]);
        let tvdb = number(&ids["tvdb"]);
        if imdb.is_none() && tmdb.is_none() && trakt.is_none() && tvdb.is_none() {
            let Some(slug) = ids["slug"].as_str().filter(|s| writes::valid_id(s)) else {
                continue;
            };
            if slugs.insert(slug) {
                let title = Title {
                    id: format!("{media_type}:{slug}"),
                    kind: media_type.into(),
                    name,
                    provider: "tracker".into(),
                    ..Default::default()
                };
                extra.push((indexed.len() + extra.len(), decorate(title, media, movie)));
            }
            continue;
        }
        let normalized =
            json!({"title":name,"ids":{"imdb":imdb,"tmdb":tmdb,"trakt":trakt,"tvdb":tvdb}});
        let index = builder.item(&normalized, movie, None)?;
        if index == indexed.len() {
            indexed.push(media)
        }
    }
    let mut titles: Vec<_> = builder
        .finish()
        .titles
        .into_iter()
        .zip(indexed)
        .map(|(t, m)| decorate(t, m, movie))
        .collect();
    for (index, title) in extra {
        titles.insert(index, title)
    }
    Ok(titles)
}

fn decorate(mut t: Title, media: &Value, movie: bool) -> Title {
    if t.id.starts_with("tvdb:")
        && let Some(i) = t.external_ids.iter().position(|s| s.starts_with("trakt:"))
    {
        std::mem::swap(&mut t.id, &mut t.external_ids[i])
    }
    if movie {
        t.episodes = vec![Episode {
            id: t.id.clone(),
            title: t.name.clone(),
            ..Default::default()
        }];
    }
    let images = &media["images"];
    t.poster = artwork(images, &["poster", "fanart"]);
    t.art = artwork(images, &["fanart", "banner", "thumb", "poster"]);
    t.description = safe_text(&media["overview"], 1500);
    t.genres = media["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .map(|g| safe_text(g, 48))
        .filter(|g| !g.is_empty())
        .collect();
    if let Some(rating) = media["rating"]
        .as_f64()
        .filter(|n| (0.0..=10.0).contains(n))
    {
        t.rating = format!("{:.1}", (rating * 10.0).round() / 10.0)
    }
    if let Some(runtime) = number(&media["runtime"]).filter(|n| *n <= 24 * 60) {
        t.runtime = runtime.to_string()
    }
    let release = &media[if movie { "released" } else { "first_aired" }];
    if let Some(date) = release.as_str().and_then(|s| s.get(..10)).filter(|d| {
        d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    }) {
        t.released = date.into();
        t.year = date[..4].into()
    }
    if let Some(year) = number(&media["year"]).filter(|n| (1000..=9999).contains(n)) {
        t.year = year.to_string()
    }
    t
}
