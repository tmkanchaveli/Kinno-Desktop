//! Public metadata only. No access token, refresh secret or user-scoped
//! headers are copied into this worker, even on an authenticated profile.
use super::*;
use std::collections::BTreeSet;
const LIMIT: usize = 20;
struct Viewer {
    scope: Scope,
    choice: choices::More,
    anime: choices::Anime,
}
pub struct Request {
    viewer: Viewer,
    public: Login,
    source: Title,
    path: String,
    search: bool,
}
pub struct Reply {
    viewer: Viewer,
    items: Vec<Title>,
}

fn direct(ids: &Value) -> Option<String> {
    ids["imdb"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| ids["trakt"].as_u64().map(|id| id.to_string()))
}
fn path(kind: &str, id: &str) -> String {
    format!("/{kind}s/{id}/related?extended=full,images&page=1&limit={LIMIT}")
}
fn get(client: &mut Client<'_>, path: &str) -> Result<Option<Value>> {
    let r = client.raw(path, None, false, false)?;
    tasks::check(client.alive)?;
    match r.code {
        404 => Ok(None),
        401 | 403 => Err("Check the tracker app registration.".into()),
        _ => r.value().map(Some),
    }
}
impl Request {
    pub fn new(p: &Profile, title: &Title) -> Result<Option<Self>> {
        let choice = choices::effective_recommendations(p);
        let Some(provider) = choice.provider() else {
            return Ok(None);
        };
        let kind = match title.kind.as_str() {
            "movie" => "movie",
            "series" | "show" | "anime" => "show",
            _ => return Ok(None),
        };
        let Ok(ids) = writes::target(provider, title) else {
            return Ok(None);
        };
        let (path, search) = if provider == Trakt {
            if let Some(id) = direct(&ids) {
                (path(kind, &id), false)
            } else if let Some(id) = ids["tmdb"].as_u64() {
                (
                    format!("/search/tmdb/{id}?type={kind}&page=1&limit={LIMIT}"),
                    true,
                )
            } else {
                return Ok(None);
            }
        } else {
            let Some(id) = std::iter::once(&title.id)
                .chain(&title.external_ids)
                .find_map(|s| {
                    let (name, raw) = s.split_once(':').unwrap_or(("imdb", s));
                    if ids[name].is_null() {
                        return None;
                    }
                    if name == "imdb" && ids[name] == raw
                        || ids[name].as_u64().is_some_and(|n| n.to_string() == raw)
                    {
                        Some(format!("/search/id?{name}={raw}"))
                    } else {
                        None
                    }
                })
            else {
                return Ok(None);
            };
            (id, true)
        };
        let login = &p.tracking.accounts.get(&provider).ok_or(MISSING)?.login;
        let public = Login {
            client: auth::credential(&login.client)?,
            fixture: login.fixture.clone(),
            ..Default::default()
        };
        let viewer = Viewer {
            scope: Scope::new(p, provider)?,
            choice,
            anime: choices::anime(p),
        };
        let source = Title {
            id: title.id.clone(),
            kind: title.kind.clone(),
            external_ids: title.external_ids.clone(),
            ..Default::default()
        };
        Ok(Some(Self {
            viewer,
            public,
            source,
            path,
            search,
        }))
    }
    pub fn run(mut self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        if cfg!(test)
            && !self
                .public
                .fixture
                .as_deref()
                .is_some_and(|url| url.starts_with("http://127.0.0.1:"))
            || !cfg!(test) && self.public.fixture.is_some() != net::isolated()
        {
            return Err(STALE.into());
        }
        let provider = self.viewer.scope.provider;
        let mut client = Client::new(agent, alive, provider, &mut self.public);
        let first = get(&mut client, &self.path)?;
        let data = match first {
            Some(rows) if self.search => match resolve(provider, &self.source, &rows)? {
                Some(path) => get(&mut client, &path)?,
                None => None,
            },
            other => other,
        };
        let items = match data {
            Some(rows) => decode(provider, &self.source, &rows, self.viewer.anime)?,
            None => vec![],
        };
        tasks::check(alive)?;
        Ok(Reply {
            viewer: self.viewer,
            items,
        })
    }
}
fn resolve(provider: Provider, source: &Title, rows: &Value) -> Result<Option<String>> {
    let mut routes = BTreeSet::new();
    let movie = source.kind == "movie";
    let src = writes::target(provider, source)?;
    let rows = rows.as_array().filter(|r| r.len() <= 100).ok_or(INVALID)?;
    for row in rows {
        let t = row["type"].as_str().ok_or(INVALID)?;
        let kind = if movie { "movie" } else { "show" };
        if provider == Trakt {
            if t != kind {
                continue;
            }
            let ids = &row[kind]["ids"];
            if ids["tmdb"] != src["tmdb"] {
                continue;
            }
            let mut title = Title {
                external_ids: feeds::ids(&row[kind]),
                ..Default::default()
            };
            title.id = title.external_ids.first().ok_or(INVALID)?.clone();
            let id = direct(&writes::target(Trakt, &title)?).ok_or(INVALID)?;
            routes.insert(path(kind, &id));
        } else {
            let prefix = match t {
                "movie" if movie => "movies",
                "show" | "tv" if !movie => "tv",
                "anime" if !movie || row["anime_type"] == "movie" => "anime",
                _ => continue,
            };
            let id = row["ids"]["simkl"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or(INVALID)?;
            if src
                .as_object()
                .ok_or(INVALID)?
                .iter()
                .any(|(name, requested)| {
                    let got = &row["ids"][name];
                    !got.is_null()
                        && got != requested
                        && got.as_str().is_none_or(|v| {
                            Some(v) != requested.as_u64().map(|n| n.to_string()).as_deref()
                        })
                })
            {
                return Err(INVALID.into());
            }
            routes.insert(format!("/{prefix}/{id}"));
        }
    }
    if routes.len() > 1 {
        return Err("More than one tracker title matched. Check this title’s IDs.".into());
    }
    Ok(routes.pop_first())
}

fn decode(
    provider: Provider,
    source: &Title,
    rows: &Value,
    anime: choices::Anime,
) -> Result<Vec<Title>> {
    let mut incoming = vec![];
    if provider == Trakt {
        incoming.extend(rows.as_array().ok_or(INVALID)?.iter().take(LIMIT));
    } else {
        if !rows.is_object() || !rows["error"].is_null() || rows["success"] == false {
            return Err(INVALID.into());
        }
        for name in ["users_recommendations", "similar"] {
            if !rows[name].is_null() {
                incoming.extend(rows[name].as_array().ok_or(INVALID)?.iter().take(LIMIT))
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    let mut valid = 0;
    for row in &incoming {
        let is_movie = if provider == Trakt {
            source.kind == "movie"
        } else {
            row["type"] == "movie" || row["anime_type"] == "movie"
        };
        let mut preview = (*row).clone();
        if provider == Simkl {
            if row["year"].as_u64().is_none() {
                continue;
            }
            if row["en_title"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty())
            {
                preview["title"] = row["en_title"].clone()
            }
        }
        let mut builder = feeds::Builder::default();
        if builder.item(&preview, is_movie, None).is_err() {
            continue;
        }
        let mut t = builder.finish().titles.pop().ok_or(INVALID)?;
        if t.name == t.id {
            continue;
        }
        valid += 1;
        let kind = t.kind.clone();
        let keys = std::iter::once(&t.id).chain(&t.external_ids);
        if keys.clone().any(|id| {
            seen.contains(&(kind.clone(), id.clone()))
                || (is_movie == (source.kind == "movie")
                    && (*id == source.id || source.external_ids.contains(id)))
        }) {
            continue;
        }
        seen.extend(keys.map(|id| (kind.clone(), id.clone())));
        if provider == Simkl {
            if row["type"] == "anime" {
                let next = choices::preferred(&t, Simkl, anime);
                if let Some(index) = t.external_ids.iter().position(|id| id == &next) {
                    std::mem::swap(&mut t.id, &mut t.external_ids[index]);
                    if let Some(ep) = t.episodes.first_mut() {
                        ep.id.clone_from(&t.id)
                    }
                }
            }
            if let Some(id) = row["poster"]
                .as_str()
                .map(|s| s.trim_matches('/'))
                .filter(|v| writes::valid_id(v))
            {
                t.poster = format!("https://simkl.in/posters/{id}_m.webp")
            }
        }
        if t.poster.contains(['?', '#']) || t.poster.len() > 512 {
            t.poster.clear()
        }
        if (t.poster.is_empty() || t.art.is_empty())
            && let Some(id) = posters::imdb(&t)
            && let Ok((poster, backdrop)) = crate::tmdb::starter::artwork(id)
        {
            if t.poster.is_empty() {
                t.poster = poster;
            }
            if t.art.is_empty() {
                t.art = backdrop;
            }
        }
        items.push(t);
        if items.len() == LIMIT {
            break;
        }
    }
    if valid == 0 && !incoming.is_empty() {
        return Err(INVALID.into());
    }
    Ok(items)
}

impl Reply {
    pub fn apply(self, p: &mut Profile) -> Result<Vec<String>> {
        self.viewer.scope.check(p)?;
        if choices::effective_recommendations(p) != self.viewer.choice
            || choices::anime(p) != self.viewer.anime
        {
            return Err(STALE.into());
        }
        let index = aliases(p);
        let mut keys = vec![];
        let mut add = vec![];
        let mut repairs = vec![];
        for t in self.items {
            // A suggestion is independent of its neighbours. Reuse a confirmed
            // Trakt pair, but never add a third copy or guess between conflicts.
            let Ok(matched) = browse_target(p, &index, &t, self.viewer.scope.provider) else {
                continue;
            };
            let key = match matched {
                Some(i) => {
                    repairs.push((i, t.poster, t.art));
                    p.titles[i].key()
                }
                None => {
                    let key = t.key();
                    if p.titles
                        .iter()
                        .any(|old| old.id == t.id && old.kind == t.kind)
                    {
                        continue;
                    }
                    add.push(t);
                    key
                }
            };
            if !keys.contains(&key) {
                keys.push(key)
            }
        }
        // Only resolved rows can fill empty artwork. Leave local choices intact.
        for (i, poster, backdrop) in repairs {
            let old = &mut p.titles[i];
            if old.poster.is_empty() {
                old.poster = poster;
            }
            if old.art.is_empty() {
                old.art = backdrop;
            }
        }
        p.titles.extend(add);
        Ok(keys)
    }
}
