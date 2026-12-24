//! Optional title-level MDBList scores. Never use a title rating as an
//! episode rating. Credentials, pending requests and cached answers are
//! scoped to one profile, independent of its selected progress provider.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const SOURCES: [&str; 8] = [
    "imdb",
    "tmdb",
    "tomatoes",
    "metacritic",
    "trakt",
    "letterboxd",
    "audience",
    "mal",
];
const BAD: &str = "MDBList returned invalid ratings.";
const LIMIT: usize = 200;
const MAX_CACHE: usize = 400;
#[derive(Clone, PartialEq)]
pub struct Rating {
    pub source: String,
    pub value: f64,
    pub maximum: f64,
    pub certified: bool,
}
impl Rating {
    pub fn label(&self) -> &'static str {
        label(&self.source)
    }
    pub fn formatted(&self) -> String {
        match self.source.as_str() {
            "imdb" | "letterboxd" | "mal" => format!("{:.1}", (self.value * 10.).round() / 10.),
            "tomatoes" | "audience" => format!("{}%", self.value.round() as u64),
            _ => (self.value.round() as u64).to_string(),
        }
    }
}
pub fn label(source: &str) -> &'static str {
    match source {
        "imdb" => "IMDb",
        "tmdb" => "TMDB",
        "tomatoes" => "Rotten Tomatoes",
        "metacritic" => "Metacritic",
        "trakt" => "Trakt",
        "letterboxd" => "Letterboxd",
        "audience" => "Audience",
        "mal" => "MyAnimeList",
        _ => "Unknown",
    }
}

fn decode(media: &Value) -> Result<Vec<Rating>> {
    if !media.is_object() || !media["error"].is_null() || media["success"] == false {
        return Err(BAD.into());
    }
    let Some(scores) = media["ratings"].as_array() else {
        if media["ratings"].is_null() && returned_id(media).is_some() {
            return Ok(vec![]);
        }
        return Err(BAD.into());
    };
    let certified = |key: &str| {
        media["keywords"].as_array().is_some_and(|keywords| {
            keywords.iter().any(|k| {
                k.as_str()
                    .or(k["name"].as_str())
                    .is_some_and(|name| name.rsplit('.').next() == Some(key))
            })
        })
    };
    let mut results = BTreeMap::new();
    for v in scores {
        let source = match v["source"].as_str() {
            Some("popcorn" | "tomatoesaudience") => "audience",
            Some("myanimelist") => "mal",
            Some(name) if SOURCES.contains(&name) => name,
            _ => continue,
        };
        let max = match source {
            "letterboxd" => 5.,
            "imdb" | "mal" => 10.,
            _ => 100.,
        };
        let Some(mut value) = v["value"].as_f64().filter(|n| *n >= 0.) else {
            continue;
        };
        if source == "letterboxd"
            && let Some(score) = v["score"].as_f64()
        {
            value = score / 20.;
        }
        if !(0.0..=max).contains(&value) {
            continue;
        }
        let certified = match source {
            "tomatoes" => certified("certified-fresh"),
            "audience" => certified("certified-hot"),
            _ => false,
        };
        results.entry(source).or_insert_with(|| Rating {
            source: source.to_owned(),
            value,
            maximum: max,
            certified,
        });
    }
    Ok(SOURCES
        .into_iter()
        .filter_map(|k| results.remove(k))
        .collect())
}
fn returned_id(v: &Value) -> Option<&str> {
    v["imdb_id"]
        .as_str()
        .or(v["imdbid"].as_str())
        .or(v["ids"]["imdb"].as_str())
}

fn flag(p: &Profile, key: &str, default: bool) -> bool {
    p.settings.get(key).map_or(default, |s| s == "true")
}
fn enabled(p: &Profile, source: &str) -> bool {
    flag(p, &format!("mdblist_use_{source}"), true)
}
fn key(p: &Profile) -> Option<&str> {
    p.settings
        .get("mdblist_api_key")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}
pub fn configured(p: &Profile) -> bool {
    key(p).is_some() || p.tracking.connected(MdbList)
}
pub fn set_key(p: &mut Profile, value: &str) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    if value.trim().is_empty() {
        p.settings.remove("mdblist_api_key");
    } else {
        p.settings
            .insert("mdblist_api_key".into(), auth::credential(value)?);
    }
    p.tracking.ratings = Cache::default();
    Ok(())
}

fn active(p: &Profile, hero: bool) -> bool {
    !p.needs_pin()
        && flag(p, "mdblist_enabled", false)
        && (!hero || flag(p, "mdblist_show_on_hero", false))
        && configured(p)
        && SOURCES.iter().any(|k| enabled(p, k))
}
fn target(title: &Title) -> Option<(&'static str, &str)> {
    if title.server.is_some()
        || title.id.starts_with("srv1:")
        || matches!(title.provider.as_str(), "local" | "fixture")
    {
        return None;
    }
    let kind = match title.kind.as_str() {
        "movie" => "movie",
        "series" | "anime" | "show" | "tv" => "show",
        _ => return None,
    };
    Some((kind, posters::imdb(title)?))
}
fn credential(p: &Profile) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    if let Some(api_key) = key(p) {
        h.update(b"key");
        h.update(api_key.as_bytes());
    } else {
        let login = &p.tracking.accounts.get(&MdbList)?.login;
        h.update(b"account");
        h.update(login.subject.as_bytes());
        h.update([0]);
        h.update(login.access.as_bytes());
    }
    Some(h.finalize().into())
}

#[derive(Clone, Default)]
pub(super) struct Cache(Arc<Mutex<CacheData>>);
impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
type CacheKey = ([u8; 32], &'static str, String);
#[derive(Default)]
struct CacheData {
    entries: BTreeMap<CacheKey, (u64, Vec<Rating>)>,
    in_flight: BTreeSet<CacheKey>,
    retry_ms: BTreeMap<[u8; 32], u64>,
}
struct Pending {
    cache: Cache,
    keys: Vec<CacheKey>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut data) = self.cache.0.lock() {
            for k in &self.keys {
                data.in_flight.remove(k);
            }
        }
    }
}

pub fn get(p: &Profile, title: &Title, hero: bool) -> Vec<Rating> {
    if !active(p, hero) {
        return vec![];
    }
    let Some((kind, id)) = target(title) else {
        return vec![];
    };
    let Some(auth) = credential(p) else {
        return vec![];
    };
    let Ok(data) = p.tracking.ratings.0.lock() else {
        return vec![];
    };
    let Some((until, ratings)) = data.entries.get(&(auth, kind, id.into())) else {
        return vec![];
    };
    if *until < now() {
        return vec![];
    }
    ratings
        .iter()
        .filter(|r| enabled(p, &r.source))
        .cloned()
        .collect()
}

pub struct Request {
    scope: Scope,
    pending: Pending,
    login: Login,
    use_account: bool,
    hero: bool,
}
pub struct Reply {
    scope: Scope,
    pending: Pending,
    values: Vec<Vec<Rating>>,
    hero: bool,
}

impl Request {
    pub fn new(p: &Profile, title: &Title, hero: bool) -> Result<Option<Self>> {
        Self::batch(p, std::slice::from_ref(title), hero)
    }
    /// Submit one job for all visible eligible cards. Movie and series IDs
    /// are deliberately kept in separate requests, even if their IDs match.
    pub fn batch(p: &Profile, titles: &[Title], hero: bool) -> Result<Option<Self>> {
        if !active(p, hero) {
            return Ok(None);
        }
        let scope = Scope::new(p, MdbList)?;
        let auth = credential(p).ok_or(MISSING)?;
        let cache = p.tracking.ratings.clone();
        let mut data = cache.0.lock().map_err(|_| STALE)?;
        let time = now();
        if data.retry_ms.get(&auth).is_some_and(|until| *until > time) {
            return Ok(None);
        }
        let mut keys = vec![];
        for (kind, id) in titles.iter().filter_map(target) {
            let k = (auth, kind, id.to_owned());
            if data.entries.get(&k).is_some_and(|(end, _)| *end >= time)
                || !data.in_flight.insert(k.clone())
            {
                continue;
            }
            keys.push(k);
            if keys.len() == LIMIT {
                break;
            }
        }
        if keys.is_empty() {
            return Ok(None);
        }
        drop(data);
        let pending = Pending { cache, keys };
        let (login, use_account) = if let Some(value) = key(p) {
            (
                Login {
                    client: auth::credential(value)?,
                    ..Default::default()
                },
                false,
            )
        } else {
            let login = &p.tracking.accounts.get(&MdbList).ok_or(MISSING)?.login;
            if login.expires_ms != 0 && login.expires_ms <= now() + 30_000 {
                return Err("Sync MDBList to renew ratings access.".into());
            }
            (
                Login {
                    access: login.access.clone(),
                    fixture: login.fixture.clone(),
                    ..Default::default()
                },
                true,
            )
        };
        Ok(Some(Self {
            scope,
            pending,
            login,
            use_account,
            hero,
        }))
    }
    pub fn fixture(mut self, base: &str) -> Result<Self> {
        let url = net::endpoint(base)?;
        if !(net::isolated() || cfg!(test) && url.host_str() == Some("127.0.0.1"))
            || url.path() != "/"
            || url.query().is_some()
        {
            return Err(STALE.into());
        }
        let origin = url.origin().ascii_serialization();
        if self.use_account && self.login.fixture.as_ref() != Some(&origin) {
            return Err(STALE.into());
        }
        self.login.fixture = Some(origin);
        Ok(self)
    }
    pub fn run(mut self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        if cfg!(test) && self.login.fixture.is_none()
            || !cfg!(test) && self.login.fixture.is_some() != net::isolated()
        {
            return Err(STALE.into());
        }
        let auth = self.pending.keys[0].0;
        let query = if self.use_account {
            String::new()
        } else {
            format!("apikey={}&", crate::providers::segment(&self.login.client))
        };
        let mut http = Client::new(agent, alive, MdbList, &mut self.login);
        let mut values = vec![vec![]; self.pending.keys.len()];
        let result = (|| {
            for kind in ["movie", "show"] {
                let mut ids = self
                    .pending
                    .keys
                    .iter()
                    .enumerate()
                    .filter(|(_, k)| k.1 == kind)
                    .map(|(i, k)| (k.2.as_str(), i))
                    .collect::<BTreeMap<_, _>>();
                if ids.is_empty() {
                    continue;
                }
                let single = ids.len() == 1;
                let mut path = format!("/imdb/{kind}/");
                let mut body = None;
                if single {
                    let id = ids.keys().next().ok_or(BAD)?;
                    path.push_str(&format!("{id}/?{query}append_to_response=keyword"));
                } else {
                    if !self.use_account {
                        path.push('?');
                        path.push_str(query.trim_end_matches('&'));
                    }
                    body = Some(
                        json!({"ids":ids.keys().collect::<Vec<_>>(),"append_to_response":["keyword"]}),
                    );
                }
                let value = http
                    .raw(&path, body.as_ref(), self.use_account, false)?
                    .value()?;
                if single {
                    let (id, i) = ids.pop_first().ok_or(BAD)?;
                    if returned_id(&value).is_some_and(|got| got != id) {
                        return Err(BAD.into());
                    }
                    values[i] = decode(&value)?;
                } else {
                    for row in value.as_array().ok_or(BAD)? {
                        let id = returned_id(row).ok_or(BAD)?;
                        let i = ids.remove(id).ok_or(BAD)?;
                        values[i] = decode(row)?;
                    }
                }
            }
            tasks::check(alive)
        })();
        if let Err(error) = result {
            if alive.load(std::sync::atomic::Ordering::Acquire)
                && let Ok(mut data) = self.pending.cache.0.lock()
            {
                data.retry_ms.retain(|_, t| *t > now());
                data.retry_ms
                    .insert(auth, http.retry_ms.max(now() + 15_000));
            }
            return Err(error);
        }
        Ok(Reply {
            scope: self.scope,
            pending: self.pending,
            values,
            hero: self.hero,
        })
    }
}
impl Reply {
    pub fn apply(self, p: &Profile) -> Result<()> {
        self.scope.check(p)?;
        if !active(p, self.hero)
            || !Arc::ptr_eq(&self.pending.cache.0, &p.tracking.ratings.0)
            || credential(p) != Some(self.pending.keys[0].0)
        {
            return Err(STALE.into());
        }
        let mut data = self.pending.cache.0.lock().map_err(|_| STALE)?;
        for (key, ratings) in self.pending.keys.iter().zip(self.values) {
            if data.entries.len() >= MAX_CACHE
                && let Some(oldest) = data
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.0)
                    .map(|(k, _)| k.clone())
            {
                data.entries.remove(&oldest);
            }
            data.entries.insert(
                key.clone(),
                (
                    now()
                        + if ratings.is_empty() {
                            300_000
                        } else {
                            3_600_000
                        },
                    ratings,
                ),
            );
        }
        Ok(())
    }
}
