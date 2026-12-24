//! Explicit IMDb, MAL and Kitsu episode lookup, including Simkl's separate
//! season entries and TVDB to anime episode numbering.
use super::*;

struct Entry {
    id: u64,
    media: &'static str,
    season: Option<u32>,
    ids: Ids,
}
fn int(v: &V) -> Option<u32> {
    let n = v
        .as_u64()
        .and_then(|i| u32::try_from(i).ok())
        .or_else(|| number(v.as_str()?))?;
    (n > 0).then_some(n)
}
impl Run<'_> {
    fn simkl(&self, path: &str, pairs: &[(&str, &str)]) -> Option<V> {
        let client = &self.services.simkl_client;
        if !token(client) {
            return None;
        }
        let mut url = endpoint(&self.services.simkl, path)?;
        url.query_pairs_mut()
            .extend_pairs(pairs)
            .append_pair("client_id", client)
            .append_pair("app-name", option_env!("SIMKL_APP_NAME").unwrap_or("nuvio"))
            .append_pair("app-version", "1.0");
        self.get(&url, None)
    }
    fn entry(&self, id: u64, media: &'static str) -> Option<Entry> {
        let data = self.simkl(&format!("{media}/{id}"), &[("extended", "full")])?;
        let ids = &data["ids"];
        if !ids.is_object() || (!ids["simkl"].is_null() && ids["simkl"] != id) {
            return None;
        }
        Some(Entry {
            id,
            media,
            season: int(&data["season"]),
            ids: Ids {
                mal: int(&ids["mal"]),
                anilist: int(&ids["anilist"]),
                kitsu: int(&ids["kitsu"]),
                imdb: ids["imdb"].as_str().and_then(imdb),
                tmdb: None,
            },
        })
    }
    fn find(&self, source: &str, key: &str, season: Option<u32>) -> Option<Entry> {
        let search = self.simkl("search/id", &[(source, key)])?;
        let item = search.as_array()?.first()?;
        let id = item["ids"]["simkl"].as_u64().filter(|n| *n > 0)?;
        let media = match item["type"].as_str() {
            Some("movie") => "movies",
            Some("show" | "tv") => "tv",
            Some("anime") | None => "anime",
            _ => return None,
        };
        let parent = self.entry(id, media)?;
        if media != "anime" || season.is_none() || parent.season == season {
            return Some(parent);
        }
        let seasons = self.simkl(
            &format!("{media}/{id}"),
            &[("extended", "full_anime_seasons")],
        )?;
        let sibling = seasons["mapped_tvdb_seasons"]
            .as_array()?
            .iter()
            .find(|s| int(&s["tvdb_season"]) == season)?["simkl_id"]
            .as_u64()
            .filter(|n| *n > 0)?;
        if sibling == id {
            Some(parent)
        } else {
            self.entry(sibling, media)
        }
    }
    fn mapping(&self, entry: &Entry, episode: u32, season: Option<u32>) -> Option<(u32, u32, u32)> {
        let rows = self.simkl(&format!("{}/episodes/{}", entry.media, entry.id), &[])?;
        rows.as_array()?.iter().find_map(|row| {
            let local = int(&row["episode"])?;
            let s = int(&row["tvdb"]["season"])?;
            let e = int(&row["tvdb"]["episode"])?;
            match season {
                Some(wanted) if (s, e) == (wanted, episode) => Some((local, s, e)),
                None if local == episode => Some((local, s, e)),
                _ => None,
            }
        })
    }
    fn movie_id(&self, ids: &Ids) -> Option<String> {
        if let Some(id) = &ids.imdb {
            return Some(id.clone());
        }
        if let Some(id) = ids.tmdb {
            let key = self
                .services
                .tmdb_key
                .trim()
                .trim_start_matches("Bearer ")
                .trim();
            if token(key) {
                let mut url = endpoint(&self.services.tmdb, &format!("movie/{id}/external_ids"))?;
                let bearer = key.contains('.');
                if !bearer {
                    url.query_pairs_mut().append_pair("api_key", key);
                }
                if let Some(data) = self.get(&url, bearer.then_some(key))
                    && (data["id"].is_null() || data["id"] == id)
                    && let Some(result) = data["imdb_id"].as_str().and_then(imdb)
                {
                    return Some(result);
                }
            }
        }
        for (name, id) in [("mal", ids.mal), ("kitsu", ids.kitsu)] {
            if let Some(id) = id
                && let Some(entry) = self.find(name, &id.to_string(), None)
                && let Some(result) = entry.ids.imdb
            {
                return Some(result);
            }
        }
        None
    }
    pub(super) fn resolve(&self, lookup: &Lookup) -> Option<Vec<Interval>> {
        let ids = &lookup.ids;
        let Some(episode) = lookup.episode else {
            if !self.services.intro_enabled || !self.services.configured() {
                return None;
            }
            return self.intro(&self.movie_id(ids)?, None);
        };
        let mut result = Vec::new();
        let mut local_episode = episode;
        let mut mal = ids.mal;
        let mut anilist = ids.anilist;
        let mut take = |items: Option<Vec<Interval>>| {
            for i in items.into_iter().flatten() {
                if !result.iter().any(|r: &Interval| r.kind == i.kind) {
                    result.push(i);
                }
            }
        };
        if let Some((source, id)) = lookup.anime {
            let entry = self.find(source, &id.to_string(), None);
            if let Some(entry) = &entry {
                mal = mal.or(entry.ids.mal);
                anilist = anilist.or(entry.ids.anilist);
            }
            if self.services.intro_enabled
                && self.services.configured()
                && let Some(id) = ids
                    .imdb
                    .as_ref()
                    .or_else(|| entry.as_ref()?.ids.imdb.as_ref())
            {
                let coords = lookup.season.map(|s| (s, episode)).or_else(|| {
                    let (_, s, e) = self.mapping(entry.as_ref()?, episode, None)?;
                    Some((s, e))
                });
                if coords.is_some() {
                    take(self.intro(id, coords))
                }
            }
        } else {
            let id = ids.imdb.as_ref()?;
            let season = lookup.season?;
            take(self.intro(id, Some((season, episode))));
            if let Some(entry) = self.find("imdb", id, Some(season)) {
                mal = entry.ids.mal.or(mal);
                anilist = entry.ids.anilist.or(anilist);
                if mal.is_some() || anilist.is_some() {
                    local_episode = self
                        .mapping(&entry, episode, Some(season))
                        .map_or(episode, |m| m.0);
                }
            }
        }
        if let Some(id) = mal {
            take(self.mal(id, local_episode))
        }
        if let Some(id) = anilist {
            take(self.anilist(id, local_episode))
        }
        Some(result)
    }
}
