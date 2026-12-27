//! Translate each service into a profile-private snapshot. Nothing is
//! published until all mandatory pages, including playback, have arrived.
use super::*;
use std::collections::{BTreeSet, HashMap};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn text(v: &Value) -> String {
    if let Some(n) = v.as_u64() {
        return n.to_string();
    }
    v.as_str()
        .filter(|s| !s.contains("://") && !s.contains("Bearer "))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(240)
        .collect::<String>()
        .trim()
        .into()
}
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}
fn first<'a>(v: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter()
        .find_map(|k| v.get(k).filter(|v| !v.is_null()))
        .unwrap_or(&Value::Null)
}
pub(super) fn stamp(v: &Value) -> Option<u64> {
    if let Some(n) = number(v).filter(|n| *n > 0) {
        return Some(if n < 10_000_000_000 { n * 1000 } else { n });
    }
    OffsetDateTime::parse(v.as_str()?, &Rfc3339)
        .ok()
        .and_then(|d| u64::try_from(d.unix_timestamp_nanos() / 1_000_000).ok())
}
pub(super) fn ids(media: &Value) -> Vec<String> {
    let mut keys = vec![];
    for k in [
        "imdb", "tmdb", "tvdb", "trakt", "simkl", "anilist", "mal", "kitsu", "anidb",
    ] {
        let v = first(&media["ids"], &[k]);
        let v = if v.is_null() {
            first(media, &[k, &format!("{k}_id"), &format!("{k}id")])
        } else {
            v
        };
        if k == "imdb" {
            let x = text(v);
            if x.strip_prefix("tt").is_some_and(|s| {
                (5..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
            }) {
                keys.push(x);
            }
        } else if let Some(n) = number(v).filter(|n| *n > 0) {
            keys.push(format!("{k}:{n}"))
        }
    }
    keys
}
#[derive(Default)]
pub(super) struct Builder {
    snapshot: Snapshot,
    indices: HashMap<String, usize>,
    lists: HashMap<String, usize>,
    members: BTreeSet<(usize, usize)>,
    episodes: BTreeSet<(usize, u32, u32)>,
}
impl Builder {
    fn list(&mut self, id: &str, name: &str) -> Result<usize> {
        if !writes::valid_id(id) || name.is_empty() {
            return Err(INVALID.into());
        }
        if let Some(i) = self.lists.get(id) {
            return Ok(*i);
        }
        let i = self.snapshot.lists.len();
        self.snapshot.lists.push(List {
            id: id.into(),
            name: name.into(),
            titles: vec![],
        });
        self.lists.insert(id.into(), i);
        Ok(i)
    }
    pub(super) fn item(
        &mut self,
        media: &Value,
        movie: bool,
        list: Option<usize>,
    ) -> Result<usize> {
        let keys = ids(media);
        let primary = keys.first().ok_or(INVALID)?;
        let kind = if movie { "movie" } else { "series" };
        let name = text(first(media, &["title", "name", "original_title"]));
        let year = text(&media["year"]);
        let mut found = None;
        for k in &keys {
            if let Some(&i) = self.indices.get(&format!("{kind}:{k}")) {
                if found.is_some_and(|prior| prior != i) {
                    return Err(INVALID.into());
                }
                found = Some(i);
            }
        }
        let i = if let Some(i) = found {
            i
        } else {
            if self.snapshot.titles.len() >= 20000 {
                return Err(INVALID.into());
            }
            let i = self.snapshot.titles.len();
            self.snapshot.titles.push(Title {
                id: primary.clone(),
                kind: kind.into(),
                provider: "tracker".into(),
                ..Default::default()
            });
            i
        };
        let t = &mut self.snapshot.titles[i];
        if t.poster.is_empty() {
            t.poster = public_lists::artwork(&media["images"], &["poster"]);
            if t.poster.is_empty() {
                t.poster = public_lists::artwork(media, &["poster"]);
            }
        }
        if t.art.is_empty() {
            t.art = public_lists::artwork(&media["images"], &["fanart", "thumb", "banner"]);
        }
        for k in keys {
            if t.id != k && !t.external_ids.contains(&k) {
                let namespace = |s: &str| s.split_once(':').map_or("imdb", |p| p.0).to_string();
                if std::iter::once(&t.id)
                    .chain(t.external_ids.iter())
                    .any(|id| namespace(id) == namespace(&k))
                {
                    return Err(INVALID.into());
                }
                t.external_ids.push(k.clone());
            }
            self.indices.insert(format!("{kind}:{k}"), i);
        }
        if !name.is_empty() && (t.name.is_empty() || t.name == t.id) {
            t.name = name;
        }
        if t.name.is_empty() {
            t.name = t.id.clone();
        }
        if t.year.is_empty() {
            t.year = year;
        }
        if t.description.is_empty() {
            t.description = text(first(media, &["overview", "description"]));
        }
        if t.runtime.is_empty() {
            t.runtime = text(&media["runtime"]);
        }
        if movie && t.episodes.is_empty() {
            t.episodes.push(Episode {
                id: t.id.clone(),
                title: t.name.clone(),
                ..Default::default()
            });
        }
        if let Some(index) = list
            && self.members.insert((index, i))
        {
            self.snapshot.lists[index].titles.push(t.key())
        }
        Ok(i)
    }
    fn mark(&mut self, index: usize, row: &Value, finished: bool) -> Result<()> {
        let t = &mut self.snapshot.titles[index];
        let ep = if row["episode"].is_object() {
            &row["episode"]
        } else {
            row
        };
        let key = if t.kind == "movie" {
            t.episode_key(&t.episodes[0])
        } else {
            let season = number(first(ep, &["season", "season_number"]))
                .filter(|n| *n <= 100_000)
                .ok_or(INVALID)? as u32;
            let number = number(first(ep, &["number", "episode", "episode_number"]))
                .filter(|n| (1..=100_000).contains(n))
                .ok_or(INVALID)? as u32;
            let id = format!("{}:{season}:{number}", t.id);
            let key = format!("{}|{id}", t.key());
            if self.episodes.insert((index, season, number)) {
                if self.episodes.len() > 50_000 {
                    return Err(INVALID.into());
                }
                let title = text(&ep["title"]);
                t.episodes.push(Episode {
                    id,
                    season,
                    number,
                    title: if title.is_empty() {
                        format!("Episode {number}")
                    } else {
                        title
                    },
                    ..Default::default()
                });
            }
            key
        };
        let updated_ms = stamp(first(
            row,
            &[
                "paused_at",
                "watched_at",
                "last_watched_at",
                "tracked_at",
                "updated_at",
                "updatedAt",
                "updated",
                "modified",
                "created_at",
                "created",
                "last_updated_at",
                "added_at",
            ],
        ))
        .ok_or(INVALID)?;
        if updated_ms > now() + 86_400_000 {
            return Err(INVALID.into());
        }
        let runtime = number(&ep["runtime"])
            .or_else(|| t.runtime.parse().ok())
            .unwrap_or_default();
        let duration_ms = number(first(row, &["runtime_ms", "duration_ms"]))
            .unwrap_or(runtime.saturating_mul(60_000));
        if duration_ms > 7 * 86_400_000 {
            return Err(INVALID.into());
        }
        // A percentage without an actual duration cannot be sent to the
        // player as seconds. Retain it until the client learns the duration.
        let percent = if finished {
            100.
        } else if let Some(pos) =
            number(first(row, &["position_ms", "progress_ms"])).filter(|_| duration_ms > 0)
        {
            pos as f64 * 100. / duration_ms as f64
        } else {
            {
                let val = first(row, &["progress", "progress_percent"]);
                val.as_f64()
                    .or_else(|| val.as_str()?.parse::<f64>().ok())
                    .ok_or(INVALID)?
            }
        };
        if !(0.0..=100.).contains(&percent) {
            return Err(INVALID.into());
        }
        if let Some(prior) = self.snapshot.progress.get(&key) {
            if prior.completed != finished {
                self.snapshot.rewatching.insert(key.clone());
            }
            if prior.updated_ms >= updated_ms {
                return Ok(());
            }
        }
        let position_ms = (duration_ms as f64 * percent / 100.).round() as u64;
        if !finished && duration_ms == 0 {
            self.snapshot.percent.insert(key.clone(), percent);
        } else {
            self.snapshot.percent.remove(&key);
        }
        self.snapshot.progress.insert(
            key,
            Progress {
                duration_ms,
                position_ms,
                completed: finished,
                updated_ms,
                ..Default::default()
            },
        );
        Ok(())
    }
    pub(super) fn finish(mut self) -> Snapshot {
        for title in &mut self.snapshot.titles {
            title
                .episodes
                .sort_by_key(|e| (e.season == 0, e.season, e.number));
        }
        self.snapshot.synced_ms = now();
        self.snapshot
    }
}

pub(super) fn rows(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .or_else(|| {
            first(
                v,
                &[
                    "items",
                    "data",
                    "results",
                    "lists",
                    "watched",
                    "resume",
                    "watched_history",
                ],
            )
            .as_array()
        })
        .map(|v| v.as_slice())
        .ok_or_else(|| INVALID.into())
}
impl Client<'_> {
    pub(super) fn pages(
        &mut self,
        path: &str,
        add: impl FnMut(&Value) -> Result<()>,
    ) -> Result<()> {
        self.paged(path, false, add).map(|_| ())
    }
    // Only an explicitly optional first page can signal an unsupported
    // endpoint. A missing later page is always a failed read.
    fn paged(
        &mut self,
        path: &str,
        optional: bool,
        mut add: impl FnMut(&Value) -> Result<()>,
    ) -> Result<bool> {
        let mut expected = None;
        let mut expected_items = None;
        let mut seen = 0;
        for page in 1..=256 {
            let join = if path.contains('?') { '&' } else { '?' };
            let size = if self.provider == PublicMetaDb {
                "perPage"
            } else {
                "limit"
            };
            let r = self.fetch(&format!("{path}{join}page={page}&{size}=100"), None, false)?;
            if optional && page == 1 && matches!(r.code, 404 | 405) {
                return Ok(false);
            }
            let count = r.pages;
            if self.provider == Trakt {
                if r.page.is_some_and(|n| n != page) || page > 1 && r.items != expected_items {
                    return Err(INVALID.into());
                }
                expected_items = r.items;
            }
            let data = r.value()?;
            let items = rows(&data)?;
            seen += items.len();
            let count = count
                .or_else(|| {
                    number(first(&data, &["totalPages", "total_pages"])).map(|n| n as usize)
                })
                .or_else(|| {
                    number(first(
                        &data["pagination"],
                        &["totalPages", "total_pages", "pages"],
                    ))
                    .map(|n| n as usize)
                });
            if let Some(previous) = expected
                && Some(previous) != count
            {
                return Err(INVALID.into());
            }
            expected = count;
            if count.is_some_and(|n| {
                n > 256 || n == 0 && !items.is_empty() || page < n && items.is_empty()
            }) {
                return Err(INVALID.into());
            }
            for row in items {
                add(row)?;
            }
            if count.map_or(items.len() < 100, |n| page >= n) {
                if expected_items.is_some_and(|n| n != seen) {
                    return Err(INVALID.into());
                }
                return Ok(true);
            }
        }
        Err(INVALID.into())
    }

    fn trakt(&mut self, b: &mut Builder, plan: &trakt::Plan) -> Result<()> {
        plan.progress.set("Reading Trakt lists…");
        let watch = b.list("watchlist", "Watchlist")?;
        for (kind, singular) in [("movies", "movie"), ("shows", "show")] {
            self.pages(
                &format!("/users/me/watchlist/{kind}/rank?extended=full,images"),
                |row| {
                    b.item(&row[singular], singular == "movie", Some(watch))?;
                    Ok(())
                },
            )?;
        }
        let mut lists = vec![];
        self.pages("/users/me/lists", |row| {
            let id = text(&row["ids"]["trakt"]);
            if !writes::numeric(&id) {
                return Err(INVALID.into());
            }
            let list = b.list(&id, &text(&row["name"]))?;
            lists.push((id, list));
            Ok(())
        })?;
        for (id, list) in lists {
            for kind in ["movie", "show"] {
                self.pages(
                    &format!("/users/me/lists/{id}/items/{kind}?extended=full,images"),
                    |row| {
                        b.item(&row[kind], kind == "movie", Some(list))?;
                        Ok(())
                    },
                )?;
            }
        }
        self.trakt_history(b, plan, true)
    }
    fn legacy_history(&mut self, b: &mut Builder, plan: &trakt::Plan) -> Result<()> {
        plan.progress.set("Reading Trakt history…");
        for (path, finished) in [("history", true), ("playback", false)] {
            for (kind, parent) in [("movies", "movie"), ("episodes", "show")] {
                self.pages(&format!("/sync/{path}/{kind}?extended=full"), |row| {
                    let i = b.item(&row[parent], parent == "movie", None)?;
                    b.mark(i, row, finished)
                })?;
            }
        }
        plan.map(self, &mut b.snapshot, false)
    }

    fn trakt_history(&mut self, b: &mut Builder, plan: &trakt::Plan, full: bool) -> Result<()> {
        plan.progress.set("Checking Trakt activity…");
        let response = self.fetch("/sync/last_activities", None, false)?;
        let previous = plan.previous.as_ref().map(|s| s.0.as_ref());
        let prior_state = previous.and_then(|s| s.trakt.as_ref());
        // Older bridges return an empty collection for unsupported /sync
        // routes. Never downgrade a known snapshot or swallow an HTTP failure.
        if prior_state.is_none()
            && (matches!(response.code, 404 | 405)
                || response.code == 200 && response.data.as_array().is_some_and(Vec::is_empty))
        {
            return self.legacy_history(b, plan);
        }
        let activities = response.value()?;
        let mut state = trakt::State::from_activity(&activities, plan)?;
        if !full && let Some(old) = previous {
            if plan.can_reuse && prior_state.is_some_and(|s| s.matches(&state)) {
                plan.progress.set("Checking saved viewing progress…");
                b.snapshot = old.clone();
                return Ok(());
            }
            // Keep the exact saved list keys, aliases and membership. Only
            // history and playback are being refreshed by this operation.
            b.snapshot.lists = old.lists.clone();
            let listed = old
                .lists
                .iter()
                .flat_map(|l| &l.titles)
                .collect::<BTreeSet<_>>();
            for t in old.titles.iter().filter(|t| listed.contains(&t.key())) {
                let i = b.snapshot.titles.len();
                for id in std::iter::once(&t.id).chain(&t.external_ids) {
                    if b.indices
                        .insert(format!("{}:{id}", t.kind), i)
                        .is_some_and(|n| n != i)
                    {
                        return Err(INVALID.into());
                    }
                }
                let mut title = t.clone();
                if t.kind == "series" {
                    title.episodes.clear();
                }
                b.snapshot.titles.push(title);
            }
        }
        plan.progress.set("Reading watched movies…");
        let mut watched = BTreeSet::new();
        let supported = self.paged(
            "/sync/watched/movies?extended=full",
            prior_state.is_none(),
            |row| {
                let i = b.item(&row["movie"], true, None)?;
                if !watched.insert(i) {
                    return Err(INVALID.into());
                }
                b.mark(i, row, true)
            },
        )?;
        if !supported {
            return self.legacy_history(b, plan);
        }
        plan.progress.set("Reading watched episodes…");
        let shows = self.paged(
            "/sync/watched/shows?extended=full,progress",
            prior_state.is_none(),
            |row| {
                let i = b.item(&row["show"], false, None)?;
                if !watched.insert(i) {
                    return Err(INVALID.into());
                }
                let reset = if row["reset_at"].is_null() {
                    0
                } else {
                    let ms = stamp(&row["reset_at"])
                        .filter(|m| *m > 0 && *m <= now() + 86_400_000)
                        .ok_or(INVALID)?;
                    state.resets.insert(b.snapshot.titles[i].key(), ms);
                    ms
                };
                for season in rows(&row["seasons"])? {
                    for ep in rows(&season["episodes"])? {
                        let ms = stamp(&ep["last_watched_at"]).ok_or(INVALID)?;
                        if ms < reset {
                            continue;
                        }
                        if !ep["season"].is_null() && ep["season"] != season["number"] {
                            return Err(INVALID.into());
                        }
                        let mut entry = ep.clone();
                        entry["season"] = season["number"].clone();
                        b.mark(i, &entry, true)?;
                    }
                }
                Ok(())
            },
        )?;
        if !shows {
            self.pages("/sync/history/episodes?extended=full", |row| {
                let i = b.item(&row["show"], false, None)?;
                b.mark(i, row, true)
            })?;
        }
        plan.progress.set("Reading paused playback…");
        for (kind, parent) in [("movies", "movie"), ("episodes", "show")] {
            self.pages(&format!("/sync/playback/{kind}?extended=full"), |row| {
                let i = b.item(&row[parent], parent == "movie", None)?;
                if let Some(reset) = state.resets.get(&b.snapshot.titles[i].key())
                    && stamp(&row["paused_at"]).ok_or(INVALID)? < *reset
                {
                    return Ok(());
                }
                b.mark(i, row, false)
            })?;
        }
        if shows {
            b.snapshot.trakt = Some(state);
        }
        plan.map(self, &mut b.snapshot, !full)
    }

    fn playback(&mut self, b: &mut Builder) -> Result<()> {
        let resume = self.get("/sync/playback")?;
        for row in rows(&resume)? {
            let media = first(row, &["movie", "show", "anime"]);
            let parent = if media.is_null() {
                &row["episode"]["show"]
            } else {
                media
            };
            let i = b.item(parent, row["movie"].is_object(), None)?;
            b.mark(i, row, false)?;
        }
        Ok(())
    }
    fn simkl(&mut self, b: &mut Builder) -> Result<()> {
        let v=self.get("/sync/all-items?extended=full_anime_seasons&episode_watched_at=yes&episode_tvdb_id=yes&include_all_episodes=yes&language=en")?;
        if !v.is_object() || !["movies", "shows", "anime"].iter().any(|k| v[k].is_array()) {
            return Err(INVALID.into());
        }
        for group in ["movies", "shows", "anime"] {
            if v[group].is_null() {
                continue;
            }
            for row in rows(&v[group])? {
                let status = text(&row["status"]);
                let name = match status.as_str() {
                    "watching" => "Watching",
                    "plantowatch" => "Plan to watch",
                    "hold" => "On hold",
                    "completed" => "Completed",
                    "dropped" => "Dropped",
                    _ => return Err(INVALID.into()),
                };
                let list = b.list(&status, name)?;
                let movie = group == "movies" || row["anime_type"] == "movie";
                let i = b.item(first(row, &["movie", "show", "anime"]), movie, Some(list))?;
                if movie && row["last_watched_at"].is_string() {
                    b.mark(i, row, true)?;
                }
                if !movie {
                    nested(b, i, row)?;
                }
            }
        }
        self.playback(b)
    }
    fn ani(&mut self, b: &mut Builder) -> Result<()> {
        let user = self.login.subject.parse::<u64>().map_err(|_| INVALID)?;
        let query = "query($user:Int!, $page:Int!) { Page(page:$page,perPage:50) { pageInfo { hasNextPage } mediaList(userId:$user,type:ANIME) { status progress updatedAt media { id idMal title { userPreferred romaji } format duration } } } }";
        for page in 1..=256 {
            let v = self
                .fetch(
                    "/",
                    Some(&json!({"query":query,"variables":{"user":user,"page":page}})),
                    false,
                )?
                .value()?;
            if !v["errors"].is_null() {
                return Err(INVALID.into());
            }
            let result = &v["data"]["Page"];
            for row in rows(&result["mediaList"])? {
                let status = text(&row["status"]);
                let name = match status.as_str() {
                    "CURRENT" => "Watching",
                    "PLANNING" => "Plan to watch",
                    "COMPLETED" => "Completed",
                    "PAUSED" => "Paused",
                    "DROPPED" => "Dropped",
                    "REPEATING" => "Rewatching",
                    _ => return Err(INVALID.into()),
                };
                let l = b.list(&status, name)?;
                let m = &row["media"];
                let movie = m["format"] == "MOVIE";
                let i=b.item(&json!({"title":first(&m["title"],&["userPreferred","romaji"]),"anilist":m["id"],"mal":m["idMal"],"runtime":m["duration"]}),movie,Some(l))?;
                if let Some(n) = number(&row["progress"]).filter(|n| *n > 0) {
                    if n > 10_000 {
                        return Err(INVALID.into());
                    }
                    // AniList tracks the episode count, not a timestamp per
                    // episode. Project the furthest known position only.
                    b.mark(
                        i,
                        &json!({"updatedAt":row["updatedAt"],"season":1,"number":n}),
                        true,
                    )?;
                }
            }
            if !result["pageInfo"]["hasNextPage"].as_bool().ok_or(INVALID)? {
                return Ok(());
            }
        }
        Err(INVALID.into())
    }

    fn public(&mut self, b: &mut Builder) -> Result<()> {
        let mut lists = vec![];
        self.pages("/api/external/lists", |row| {
            let id = text(&row["id"]);
            let idx = b.list(&id, &text(&row["name"]))?;
            if row["type"] == "watchlist" && b.snapshot.watchlist.replace(id.clone()).is_some() {
                return Err(INVALID.into());
            }
            lists.push((id, idx));
            Ok(())
        })?;
        for (id, list) in lists {
            self.pages(&format!("/api/external/lists/{id}/items"), |row| {
                let mut media = row.clone();
                if let Some(m) = row["media"].as_object() {
                    media.as_object_mut().ok_or(INVALID)?.extend(m.clone());
                }
                b.item(&media, is_movie(&media)?, Some(list))?;
                Ok(())
            })?;
        }
        self.public_history(b)
    }
    fn public_history(&mut self, b: &mut Builder) -> Result<()> {
        for (kind, done) in [("watched", true), ("resume", false)] {
            self.pages(&format!("/api/external/{kind}"), |row| {
                let movie = is_movie(row)
                    .or_else(|_| Ok::<_, String>(number(&row["episode"]).unwrap_or(0) == 0))?;
                let i = b.item(row, movie, None)?;
                b.mark(i, row, done)
            })?;
        }
        Ok(())
    }

    fn wetrakr(&mut self, b: &mut Builder, history_only: bool) -> Result<()> {
        for (status, name) in [
            ("planning", "Plan to watch"),
            ("watching", "Watching"),
            ("waiting", "Waiting"),
            ("watched", "Watched"),
            ("paused", "Paused"),
            ("dropped", "Dropped"),
        ] {
            if history_only && status != "watched" {
                continue;
            }
            let l = b.list(status, name)?;
            for kind in ["movie", "show"] {
                if history_only && kind != "movie" {
                    continue;
                }
                self.pages(
                    &format!("/sync/tracking/{status}/{kind}s?extended={kind}_level_1"),
                    |row| {
                        let m = if row[kind].is_object() {
                            &row[kind]
                        } else {
                            row
                        };
                        let i = b.item(m, kind == "movie", Some(l))?;
                        if kind == "movie" && status == "watched" {
                            b.mark(i, row, true)?
                        }
                        Ok(())
                    },
                )?;
            }
        }
        for (path, movie, done) in [
            ("watched/episodes", false, true),
            ("playing/movies", true, false),
            ("playing/episodes", false, false),
        ] {
            self.pages(&format!("/sync/tracking/{path}"), |row| {
                let mut media = row[if movie { "movie" } else { "show" }].clone();
                if media.is_null() {
                    media = if movie {
                        row.clone()
                    } else {
                        json!({"ids":row["show_ids"]})
                    };
                }
                let i = b.item(&media, movie, None)?;
                let mut position = row.clone();
                if let Some(p) = row["playback"].as_object() {
                    position.as_object_mut().ok_or(INVALID)?.extend(p.clone());
                }
                if let Some(s) = number(&position["runtime_seconds"]) {
                    position["runtime_ms"] = json!(s.saturating_mul(1000))
                }
                b.mark(i, &position, done)
            })?;
        }
        Ok(())
    }
    pub(super) fn mdb_pages(
        &mut self,
        path: &str,
        mut add: impl FnMut(&Value) -> Result<()>,
    ) -> Result<()> {
        let mut suffix = String::new();
        let mut seen = BTreeSet::new();
        for _ in 0..256 {
            let join = if path.contains('?') { '&' } else { '?' };
            let r = self.fetch(&format!("{path}{join}limit=1000{suffix}"), None, false)?;
            let next = r.next.clone();
            let more = r.more;
            let v = r.value()?;
            add(&v)?;
            let cursor = first(&v, &["next_cursor"])
                .as_str()
                .or(v["pagination"]["next_cursor"].as_str())
                .or(next.as_deref());
            if let Some(cursor) = cursor.filter(|s| !s.is_empty()) {
                suffix = format!("&cursor={}", crate::providers::segment(cursor));
            } else if let Some(offset) = mdb_offset(&v)? {
                suffix = format!("&offset={offset}");
            } else if more {
                return Err(INVALID.into());
            } else {
                return Ok(());
            }
            if !seen.insert(suffix.clone()) {
                return Err(INVALID.into());
            }
        }
        Err(INVALID.into())
    }
    fn mdb_catalog(&mut self, kind: &str) -> Result<Vec<List>> {
        let mut output = vec![];
        let mut seen = BTreeMap::new();
        let mut offset = 0;
        for _ in 0..100 {
            let response = match kind {
                "owned" => self.get("/lists/user?unified=false&sort=ranked")?,
                "external" => self.get("/external/lists/user")?,
                "liked" => self.get(&format!("/lists/liked?limit=100&offset={offset}"))?,
                _ => return Err(INVALID.into()),
            };
            let records = if kind == "liked" {
                response["lists"].as_array().ok_or(INVALID)?.as_slice()
            } else {
                rows(&response)?
            };
            for row in records {
                if !row.is_object() {
                    return Err(INVALID.into());
                }
                let owned = text(&row["user_id"]) == self.login.subject;
                if kind == "owned" && !owned && !row["user_id"].is_null()
                    || kind == "liked" && owned
                {
                    continue;
                }
                if !row["mediatype"].is_null() && is_movie(row).is_err() {
                    continue;
                }
                let prefix = if kind == "owned" {
                    if row["dynamic"] == true || row["type"] == "dynamic" {
                        "dynamic"
                    } else if row["type"] == "static" {
                        ""
                    } else {
                        continue;
                    }
                } else {
                    kind
                };
                let n = number(&row["id"])
                    .or_else(|| {
                        row["ids"]
                            .as_array()
                            .filter(|ids| ids.len() == 1)
                            .and_then(|ids| number(&ids[0]))
                    })
                    .filter(|n| *n > 0)
                    .ok_or(INVALID)?;
                let name = text(&row["name"]);
                if name.is_empty() || output.len() >= 4096 {
                    return Err(INVALID.into());
                }
                if let Some(old) = seen.insert(n, name.clone()) {
                    if kind == "liked" && old == name {
                        continue;
                    }
                    return Err(INVALID.into());
                }
                let id = if prefix.is_empty() {
                    n.to_string()
                } else {
                    format!("{prefix}-{n}")
                };
                output.push(List {
                    id,
                    name,
                    titles: vec![],
                });
            }
            if kind != "liked" {
                return Ok(output);
            }
            let Some(next) = mdb_offset(&response)? else {
                return Ok(output);
            };
            if next <= offset || records.is_empty() {
                return Err(INVALID.into());
            }
            offset = next;
        }
        Err(INVALID.into())
    }

    fn mdb_items(&mut self, id: &str) -> Result<Vec<(Value, bool)>> {
        let mut entries = vec![];
        let path = if id == "watchlist" {
            "/watchlist/items".to_owned()
        } else {
            let (kind, n) = id.split_once('-').unwrap_or(("list", id));
            if !writes::numeric(n) {
                return Err(INVALID.into());
            }
            let prefix = if kind == "external" { "/external" } else { "" };
            format!("{prefix}/lists/{n}/items")
        };
        self.mdb_pages(
            &format!("{path}?unified=true&append_to_response=poster,description,genres"),
            |data| {
                let mut add = |row: &Value, bucket: Option<bool>| -> Result<()> {
                    let raw = first(row, &["mediatype", "type"]);
                    if matches!(raw.as_str(), Some("season" | "episode")) {
                        return Ok(());
                    }
                    let movie = if raw.is_null() {
                        bucket.ok_or(INVALID)?
                    } else {
                        is_movie(row)?
                    };
                    if bucket.is_some_and(|b| b != movie) {
                        return Err(INVALID.into());
                    }
                    let mut media = row.clone();
                    if media["ids"]["tmdb"].is_null()
                        && media["tmdb"].is_null()
                        && media["tmdb_id"].is_null()
                        && !media["id"].is_null()
                    {
                        media["tmdb"] = row["id"].clone();
                    }
                    entries.push((media, movie));
                    Ok(())
                };
                if data["movies"].is_array() || data["shows"].is_array() {
                    for (bucket, movie) in [("movies", true), ("shows", false)] {
                        if data[bucket].is_null() {
                            continue;
                        }
                        for row in rows(&data[bucket])? {
                            add(row, Some(movie))?;
                        }
                    }
                } else {
                    for row in rows(data)? {
                        add(row, None)?;
                    }
                }
                Ok(())
            },
        )?;
        Ok(entries)
    }
    fn mdb(&mut self, b: &mut Builder, plan: &lists::Plan) -> Result<()> {
        let watch = b.list("watchlist", "Watchlist")?;
        for (row, movie) in self.mdb_items("watchlist")? {
            b.item(&row, movie, Some(watch))?;
        }
        for kind in ["owned", "external", "liked"] {
            let mut current = vec![];
            let result = (|| -> Result<()> {
                for list in self.mdb_catalog(kind)? {
                    let key = lists::key(&list.id).ok_or(INVALID)?;
                    let items = if plan.hidden.contains(&key) {
                        None
                    } else {
                        Some(self.mdb_items(&list.id)?)
                    };
                    current.push((list, items));
                }
                Ok(())
            })();
            if let Err(error) = result {
                tasks::check(self.alive)?;
                if kind == "owned" || self.retry_ms != 0 || self.login.expires_ms == 1 {
                    return Err(error);
                }
                b.snapshot.lists_incomplete = true;
                if let Some(previous) = &plan.previous {
                    b.cached_lists(&previous.0, kind)?;
                }
                continue;
            }
            for (list, items) in current {
                if let Some(items) = items {
                    let i = b.list(&list.id, &list.name)?;
                    for (row, movie) in items {
                        b.item(&row, movie, Some(i))?;
                    }
                } else {
                    b.snapshot.hidden_lists.push(list)
                }
            }
        }
        self.mdb_history(b)
    }
    fn mdb_history(&mut self, b: &mut Builder) -> Result<()> {
        self.mdb_pages("/sync/watched?append_to_response=poster", |v| {
            if !["movies", "shows", "episodes", "seasons"]
                .iter()
                .any(|k| v[k].is_array())
            {
                return Err(INVALID.into());
            }
            for kind in ["movies", "shows", "episodes"] {
                if v[kind].is_null() {
                    continue;
                }
                for row in rows(&v[kind])? {
                    let parent = first(row, &["movie", "show"]);
                    let i = b.item(
                        if parent.is_null() {
                            &row["episode"]["show"]
                        } else {
                            parent
                        },
                        kind == "movies",
                        None,
                    )?;
                    if kind == "shows" {
                        nested(b, i, row)?
                    } else {
                        b.mark(i, row, true)?
                    }
                }
            }
            Ok(())
        })?;
        self.playback(b)
    }
    pub(super) fn read_history(&mut self, plan: Option<&trakt::Plan>) -> Result<Snapshot> {
        let mut b = Builder::default();
        match self.provider {
            Trakt => {
                let plan = plan.ok_or(STALE)?;
                self.trakt_history(&mut b, plan, false)?;
                if b.snapshot.trakt.is_some() {
                    let old = plan.previous.as_ref().map(|arc| &arc.0);
                    let mut snapshot = b.finish();
                    if let Some(old) = old
                        && !old.lists.is_empty()
                    {
                        snapshot.synced_ms = old.synced_ms;
                    }
                    return Ok(snapshot);
                }
            }
            Simkl => self.simkl(&mut b)?,
            AniList => self.ani(&mut b)?,
            MdbList => self.mdb_history(&mut b)?,
            WeTrakr => self.wetrakr(&mut b, true)?,
            PublicMetaDb => self.public_history(&mut b)?,
        }
        let mut feed = b.finish();
        feed.lists.clear();
        feed.titles.retain(|t| {
            t.episodes
                .iter()
                .any(|e| feed.progress.contains_key(&t.episode_key(e)))
        });
        Ok(feed)
    }
    /// A list reveal refreshes only that membership. Require the same list
    /// kind and owner before reading its items. Other providers and watched
    /// history must not affect the availability of this action.
    fn reveal_list(&mut self, previous: &Snapshot, key: &str) -> Result<Snapshot> {
        let kind = if key.starts_with("mdblist:external:") {
            "external"
        } else if key.starts_with("mdblist:liked:") {
            "liked"
        } else {
            "owned"
        };
        let row = self
            .mdb_catalog(kind)?
            .into_iter()
            .find(|l| lists::key(&l.id).as_deref() == Some(key))
            .ok_or("This list is no longer available. Refresh MDBList.")?;
        let hidden = previous
            .hidden_lists
            .iter()
            .position(|l| l.id == row.id)
            .ok_or(STALE)?;
        if previous.lists.iter().any(|l| l.id == row.id) {
            return Err(INVALID.into());
        }
        let mut b = Builder {
            snapshot: previous.clone(),
            ..Default::default()
        };
        b.snapshot.hidden_lists.remove(hidden);
        for (i, title) in previous.titles.iter().enumerate() {
            for id in std::iter::once(&title.id).chain(&title.external_ids) {
                if b.indices
                    .insert(format!("{}:{id}", title.kind), i)
                    .is_some_and(|old| old != i)
                {
                    return Err(INVALID.into());
                }
            }
        }
        let list = b.list(&row.id, &row.name)?;
        for (media, movie) in self.mdb_items(&row.id)? {
            b.item(&media, movie, Some(list))?;
        }
        // A single-list read must not advance the full-library sync time.
        Ok(b.snapshot)
    }
    pub fn read(&mut self, plan: &lists::Plan) -> Result<Snapshot> {
        if self.provider == MdbList
            && let Some(key) = &plan.reveal
        {
            return self.reveal_list(&plan.previous.as_ref().ok_or(STALE)?.0, key);
        }
        let mut b = Builder::default();
        match self.provider {
            Trakt => self.trakt(&mut b, plan.trakt.as_ref().ok_or(STALE)?)?,
            Simkl => self.simkl(&mut b)?,
            AniList => self.ani(&mut b)?,
            MdbList => self.mdb(&mut b, plan)?,
            WeTrakr => self.wetrakr(&mut b, false)?,
            PublicMetaDb => self.public(&mut b)?,
        }
        Ok(b.finish())
    }
}
fn mdb_offset(v: &Value) -> Result<Option<u64>> {
    let p = if v["pagination"].is_object() {
        &v["pagination"]
    } else {
        v
    };
    if let Some(offset) = number(&p["next_offset"]) {
        return Ok(Some(offset));
    }
    let next = number(&p["offset"])
        .zip(number(&p["limit"]).filter(|n| *n > 0))
        .and_then(|(n, size)| n.checked_add(size));
    if p["has_more"] == true
        || p["has_more"].is_null()
            && next
                .zip(number(&p["total"]))
                .is_some_and(|(next, total)| next < total)
    {
        return Ok(Some(next.ok_or(INVALID)?));
    }
    Ok(None)
}
impl Builder {
    // An unavailable optional endpoint cannot invalidate personal lists.
    // Reuse the last successful category, aligning aliases with current rows.
    fn cached_lists(&mut self, old: &Snapshot, kind: &str) -> Result<()> {
        let prefix = format!("{kind}-");
        let index = old
            .titles
            .iter()
            .map(|t| (t.key(), t))
            .collect::<HashMap<_, _>>();
        for list in old.lists.iter().filter(|l| l.id.starts_with(&prefix)) {
            let i = self.list(&list.id, &list.name)?;
            for key in &list.titles {
                let t = index.get(key).ok_or(INVALID)?;
                let mut values = json!({});
                for raw in std::iter::once(&t.id).chain(&t.external_ids) {
                    let (k, v) = raw.split_once(':').unwrap_or(("imdb", raw));
                    values[k] = json!(v);
                }
                let media = json!({"ids":values,"title":t.name,"poster":t.poster,"year":t.year,"runtime":t.runtime,"description":t.description});
                self.item(&media, t.kind == "movie", Some(i))?;
            }
        }
        self.snapshot.hidden_lists.extend(
            old.hidden_lists
                .iter()
                .filter(|l| l.id.starts_with(&prefix))
                .cloned(),
        );
        Ok(())
    }
}
fn is_movie(row: &Value) -> Result<bool> {
    match first(row, &["mediatype", "media_type", "mediaType", "type"]).as_str() {
        Some("movie" | "movies") => Ok(true),
        Some("tv" | "show" | "series" | "shows") => Ok(false),
        _ => Err(INVALID.into()),
    }
}
fn nested(b: &mut Builder, i: usize, row: &Value) -> Result<()> {
    if row["seasons"].is_null() {
        return Ok(());
    }
    for season in rows(&row["seasons"])? {
        for ep in rows(&season["episodes"])? {
            if first(ep, &["watched_at", "last_watched_at"]).is_null() {
                continue;
            }
            let mut copy = ep.clone();
            copy["season"] = season["number"].clone();
            b.mark(i, &copy, true)?;
        }
    }
    Ok(())
}
