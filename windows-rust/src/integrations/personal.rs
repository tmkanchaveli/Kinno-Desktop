//! Personal ratings use the explicit manual outbox. They are separate from
//! public scores, library selection and playback reporting.
use super::*;
use std::collections::BTreeSet;
const UNSUPPORTED: &str = "This tracker cannot rate this title or episode.";
const DUPLICATE_RATING: &str = "Review the pending rating before changing it.";
const INVALID_SCORE: &str = "Choose a rating from 1 to 10.";
const CHANGED: &str = "Select this rating account again before sending.";
fn rating_ids(provider: Provider, p: &Profile, t: &Title) -> Result<Value> {
    if provider != AniList {
        return writes::target(provider, t);
    }
    if let Ok(ids) = writes::target(AniList, t) {
        return Ok(ids);
    }
    let source = writes::target(Simkl, t)?;
    if source["anilist"].is_u64() {
        return Err(INVALID.into());
    }
    let mut mapped = None;
    if let Some(snapshot) = p.tracking.snapshot(AniList) {
        for row in &snapshot.titles {
            if (row.kind == "movie") == (t.kind == "movie")
                && same_ids(&source, &writes::target(Simkl, row)?)?
            {
                if mapped.is_some() {
                    return Err(INVALID.into());
                }
                mapped = Some(writes::target(AniList, row)?)
            }
        }
    }
    if let Some(ids) = mapped {
        return Ok(ids);
    }
    if source["mal"].is_u64() {
        return Ok(json!({"mal":source["mal"]}));
    }
    Err(UNSUPPORTED.into())
}
fn target(
    p: &Profile,
    t: &Title,
    ep: Option<&Episode>,
    value: Option<u8>,
    create_completed: bool,
) -> Result<(Provider, Change)> {
    let provider = choices::effective_rating(p).ok_or(CHANGED)?;
    let movie = match t.kind.as_str() {
        "movie" => true,
        "series" | "show" | "anime" => false,
        _ => return Err(UNSUPPORTED.into()),
    };
    let episode = if let Some(e) = ep {
        if movie
            || e.number == 0
            || e.unavailable
            || !t.episodes.iter().any(|item| {
                item.id == e.id
                    && item.season == e.season
                    && item.number == e.number
                    && !item.unavailable
            })
        {
            return Err(UNSUPPORTED.into());
        }
        Some((e.season, e.number))
    } else {
        None
    };
    let ids = rating_ids(provider, p, t)?;
    let anime = provider == Simkl
        && (t.kind == "anime"
            || ["anidb", "mal", "kitsu", "anilist"]
                .iter()
                .any(|&k| ids[k].is_u64()));
    let login = &p.tracking.accounts.get(&provider).ok_or(MISSING)?.login;
    let c = Change {
        trakt: None,
        ids,
        movie,
        episode,
        action: Action::Rating {
            value,
            create_completed,
            anime,
        },
        at_ms: now(),
        title: actions::safe(&t.name, login),
        list_name: String::new(),
        grant: None,
        automatic: None,
        auto_playback: false,
        selected: true,
        viewer: actions::viewer(p, provider),
        runtime_ms: 0,
    };
    validate(p, provider, &c)?;
    Ok((provider, c))
}
pub(super) fn validate(p: &Profile, v: Provider, c: &Change) -> Result<()> {
    if choices::effective_rating(p) != Some(v)
        || !c.selected
        || c.grant.is_some()
        || c.viewer.is_none()
        || actions::viewer(p, v) != c.viewer
    {
        return Err(CHANGED.into());
    }
    let Action::Rating {
        value,
        create_completed,
        anime,
    } = c.action
    else {
        return Err(INVALID.into());
    };
    if value.is_some_and(|n| !(1..=10).contains(&n)) {
        return Err(INVALID_SCORE.into());
    }
    if (create_completed && (v != AniList || value.is_none()))
        || (anime && v != Simkl)
        || c.episode.is_some_and(|(_, n)| {
            n == 0 || c.movie || !matches!(v, PublicMetaDb | MdbList | WeTrakr)
        })
    {
        return Err(UNSUPPORTED.into());
    }
    let fields = c
        .ids
        .as_object()
        .filter(|fields| !fields.is_empty())
        .ok_or(UNSUPPORTED)?;
    for (k, id) in fields {
        let allowed = match k.as_str() {
            "imdb" | "tvdb" => matches!(v, Simkl | WeTrakr | MdbList),
            "tmdb" => v != AniList,
            "mal" | "anilist" => matches!(v, Simkl | AniList),
            "kitsu" | "anidb" | "simkl" => v == Simkl,
            "trakt" => v == MdbList,
            _ => false,
        };
        let valid = if k == "imdb" {
            id.as_str()
                .and_then(|v| v.strip_prefix("tt"))
                .is_some_and(|raw| (5..=12).contains(&raw.len()) && writes::numeric(raw))
        } else {
            id.as_u64()
                .is_some_and(|n| n > 0 && (v != AniList || n <= i32::MAX as u64))
        };
        if !allowed || !valid {
            return Err(UNSUPPORTED.into());
        }
    }
    Ok(())
}
pub fn writable(p: &Profile, t: &Title) -> bool {
    target(p, t, None, None, false).is_ok()
}
pub fn writable_episode(p: &Profile, t: &Title, ep: &Episode) -> bool {
    target(p, t, Some(ep), None, false).is_ok()
}
fn waiting<'a>(account: &'a Account, c: &Change) -> Result<Option<&'a Change>> {
    for existing in &account.changes {
        if matches!(existing.action, Action::Rating { .. })
            && existing.movie == c.movie
            && existing.episode == c.episode
            && same_ids(&existing.ids, &c.ids)?
        {
            return Ok(Some(existing));
        }
    }
    Ok(None)
}
fn pending_for(p: &Profile, t: &Title, ep: Option<&Episode>) -> Option<Option<u8>> {
    let (v, c) = target(p, t, ep, None, false).ok()?;
    let queued = waiting(p.tracking.accounts.get(&v)?, &c).ok()??;
    validate(p, v, queued).ok()?;
    if let Action::Rating { value, .. } = queued.action {
        Some(value)
    } else {
        None
    }
}
pub fn pending(p: &Profile, t: &Title) -> Option<Option<u8>> {
    pending_for(p, t, None)
}
pub fn pending_episode(p: &Profile, t: &Title, ep: &Episode) -> Option<Option<u8>> {
    pending_for(p, t, Some(ep))
}
fn enqueue(
    p: &mut Profile,
    t: &Title,
    ep: Option<&Episode>,
    value: Option<u8>,
    create: bool,
) -> Result<bool> {
    let (v, c) = target(p, t, ep, value, create)?;
    let account = p.tracking.accounts.get_mut(&v).ok_or(MISSING)?;
    if let Some(existing) = waiting(account, &c)? {
        if existing.action == c.action && existing.viewer == c.viewer {
            return Ok(false);
        }
        return Err(DUPLICATE_RATING.into());
    }
    if account.changes.len() >= 512 {
        return Err("Review waiting changes before adding a rating.".into());
    }
    account.changes.push_back(c);
    Ok(true)
}
pub fn queue(p: &mut Profile, t: &Title, value: Option<u8>) -> Result<bool> {
    enqueue(p, t, None, value, false)
}
pub fn queue_episode(p: &mut Profile, t: &Title, ep: &Episode, value: Option<u8>) -> Result<bool> {
    enqueue(p, t, Some(ep), value, false)
}
/// Explicit additional permission for the legacy AniList new-entry behavior.
pub fn queue_completed(p: &mut Profile, t: &Title, score: u8) -> Result<bool> {
    enqueue(p, t, None, Some(score), true)
}
pub struct Read {
    job: Job,
    target: Change,
}
pub struct Reply {
    inner: scoped::Read<Option<f64>>,
    provider: Provider,
}
impl Read {
    pub fn new(p: &Profile, t: &Title) -> Result<Option<Self>> {
        Self::prepare(p, t, None)
    }
    pub fn episode(p: &Profile, t: &Title, ep: &Episode) -> Result<Option<Self>> {
        Self::prepare(p, t, Some(ep))
    }
    fn prepare(p: &Profile, t: &Title, ep: Option<&Episode>) -> Result<Option<Self>> {
        let Ok((v, c)) = target(p, t, ep, None, false) else {
            return Ok(None);
        };
        Ok(Some(Self {
            job: Job::sync(p, v)?,
            target: c,
        }))
    }
    pub fn run(self, a: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        let provider = self.job.scope.provider;
        let inner = self
            .job
            .read_only(a, alive, |client| read(client, &self.target))?;
        Ok(Reply { inner, provider })
    }
}
impl Reply {
    pub fn apply(self, p: &mut Profile) -> Result<Option<f64>> {
        if choices::effective_rating(p) != Some(self.provider) {
            return Err(STALE.into());
        }
        self.inner.apply(p)
    }
}
fn same_ids(left: &Value, right: &Value) -> Result<bool> {
    let mut found = false;
    let mut conflict = false;
    for (k, v) in left.as_object().ok_or(INVALID)? {
        if !right[k].is_null() {
            if right[k] == *v {
                found = true
            } else {
                conflict = true
            }
        }
    }
    if found && conflict {
        return Err(INVALID.into());
    }
    Ok(found)
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}
fn score(v: &Value) -> Result<f64> {
    number(v)
        .filter(|n| *n > 0.0 && *n <= 10.0)
        .ok_or_else(|| INVALID.into())
}
fn first<'a>(v: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter()
        .find_map(|&k| v.get(k).filter(|v| !v.is_null()))
        .unwrap_or(&Value::Null)
}
fn ids(media: &Value) -> Value {
    let mut result = json!({});
    for id in feeds::ids(media) {
        if let Some((name, s)) = id.split_once(':') {
            result[name] = json!(s.parse::<u64>().ok())
        } else {
            result["imdb"] = json!(id)
        }
    }
    result
}

fn read(client: &mut Client<'_>, c: &Change) -> Result<Option<f64>> {
    if client.provider == AniList {
        return Ok(ani_entry(client, c)?.score);
    }
    if client.provider == PublicMetaDb {
        return Ok(public_entry(client, c)?.map(|v| v.score));
    }
    let mut result = None;
    let mut record = |v: f64| -> Result<()> {
        if result.replace(v).is_some() {
            return Err("More than one rating matched. Check the tracker account.".into());
        }
        Ok(())
    };
    let kind = if c.episode.is_some() {
        "episode"
    } else if c.movie {
        "movie"
    } else {
        "show"
    };
    let bucket = format!("{kind}s");
    match client.provider {
        Simkl => {
            let v = client.get("/sync/all-items?extended=full_anime_seasons&language=en")?;
            if !["movies", "shows", "anime"].iter().any(|k| v[k].is_array()) {
                return Err(INVALID.into());
            }
            for group in [&bucket[..], "anime"] {
                if v[group].is_null() {
                    continue;
                }
                for row in feeds::rows(&v[group])? {
                    let media = first(row, &["movie", "show", "anime"]);
                    let movie = group == "movies"
                        || row["anime_type"] == "movie"
                        || media["anime_type"] == "movie";
                    if movie == c.movie
                        && same_ids(&c.ids, &ids(media))?
                        && !row["user_rating"].is_null()
                        && row["user_rating"] != 0
                    {
                        record(score(&row["user_rating"])?)?
                    }
                }
            }
        }
        MdbList => client.mdb_pages("/sync/ratings", |data| {
            if !["movies", "shows", "episodes", "seasons"]
                .iter()
                .any(|k| data[k].is_array())
            {
                return Err(INVALID.into());
            }
            if data[&bucket].is_null() {
                return Ok(());
            }
            for row in feeds::rows(&data[&bucket])? {
                let item = row.get(kind).unwrap_or(row);
                let parent = if let Some((season, n)) = c.episode {
                    if item["season"] != season || first(item, &["number", "episode"]) != n {
                        continue;
                    }
                    row.get("show")
                        .or_else(|| item.get("show"))
                        .ok_or(INVALID)?
                } else {
                    item
                };
                if same_ids(&c.ids, &ids(parent))? {
                    record(score(first(row, &["rating_precise", "rating"]))?)?
                }
            }
            Ok(())
        })?,
        WeTrakr => {
            let mut seen = BTreeSet::new();
            let mut suffix = String::new();
            loop {
                let r = client.fetch(
                    &format!("/sync/ratings/{bucket}?compact=true&limit=1000{suffix}"),
                    None,
                    false,
                )?;
                if r.code == 404 && seen.is_empty() {
                    return Ok(None);
                }
                let next = r.next.clone();
                let page = r.value()?;
                for row in feeds::rows(&page)? {
                    if row["status"] == "removed" {
                        continue;
                    }
                    let parent = if let Some((s, e)) = c.episode {
                        if first(row, &["season_number", "season"]) != s
                            || first(row, &["episode_number", "number", "episode"]) != e
                        {
                            continue;
                        }
                        row.get("show_ids").unwrap_or(&row["show"])
                    } else {
                        row
                    };
                    if same_ids(&c.ids, &ids(parent))? {
                        let nested = &row["interactions"]["user"]["rating"];
                        let direct = first(row, &["rating", "user_rating"]);
                        record(
                            score(if direct.is_null() {
                                nested.get("rating").unwrap_or(nested)
                            } else {
                                direct
                            })?
                            .round()
                            .clamp(1., 10.),
                        )?
                    }
                }
                let Some(token) = next.filter(|s| !s.is_empty()) else {
                    break;
                };
                if token.len() > 1024 || seen.len() >= 59 || !seen.insert(token.clone()) {
                    return Err(INVALID.into());
                }
                suffix = format!("&after={}", crate::providers::segment(&token))
            }
        }
        _ => return Err(UNSUPPORTED.into()),
    }
    Ok(result)
}

struct AniEntry {
    id: u64,
    score: Option<f64>,
    existing: bool,
    episodes: Option<u64>,
}
fn ani_entry(client: &mut Client<'_>, c: &Change) -> Result<AniEntry> {
    let by_mal = c.ids["anilist"].is_null();
    let (lookup, id) = if by_mal {
        ("idMal", &c.ids["mal"])
    } else {
        ("id", &c.ids["anilist"])
    };
    let query = format!(
        "query($id:Int!){{Media({lookup}:$id,type:ANIME){{id idMal format episodes mediaListEntry{{score(format:POINT_100)}}}}}}"
    );
    let v = client
        .fetch(
            "/",
            Some(&json!({"query":query,"variables":{"id":id}})),
            false,
        )?
        .value()?;
    let m = &v["data"]["Media"];
    if !v["errors"].is_null()
        || m[lookup] != *id
        || m.get("mediaListEntry").is_none()
        || m["format"]
            .as_str()
            .is_none_or(|s| (s == "MOVIE") != c.movie)
    {
        return Err(INVALID.into());
    }
    let id = m["id"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= i32::MAX as u64)
        .ok_or(INVALID)?;
    let existing = !m["mediaListEntry"].is_null();
    let score = if existing {
        let raw = number(&m["mediaListEntry"]["score"])
            .filter(|n| (0.0..=100.0).contains(n))
            .ok_or(INVALID)?;
        (raw > 0.).then(|| (raw / 10.).round().clamp(1., 10.))
    } else {
        None
    };
    Ok(AniEntry {
        id,
        score,
        existing,
        episodes: m["episodes"].as_u64().filter(|n| *n > 0 && *n <= 100_000),
    })
}
fn ani_send(client: &mut Client<'_>, c: &Change, value: Option<u8>, create: bool) -> Result<()> {
    let current = ani_entry(client, c)?;
    if current.score == value.map(f64::from) {
        return Ok(());
    }
    let raw = value.unwrap_or(0) * 10;
    let mut vars = json!({"mediaId":current.id,"scoreRaw":raw});
    let query = if current.existing {
        "mutation($mediaId:Int!,$scoreRaw:Int!){SaveMediaListEntry(mediaId:$mediaId,scoreRaw:$scoreRaw){mediaId score(format:POINT_100)}}"
    } else {
        if !create {
            return Err(
                "Add this title to AniList first, or confirm adding it as completed.".into(),
            );
        }
        if let Some(n) = current.episodes.or_else(|| c.movie.then_some(1)) {
            vars["progress"] = json!(n)
        }
        "mutation($mediaId:Int!,$scoreRaw:Int!,$progress:Int){SaveMediaListEntry(mediaId:$mediaId,scoreRaw:$scoreRaw,status:COMPLETED,progress:$progress){mediaId score(format:POINT_100) status progress}}"
    };
    let v = client
        .fetch("/", Some(&json!({"query":query,"variables":vars})), true)?
        .value()?;
    let r = &v["data"]["SaveMediaListEntry"];
    if !v["errors"].is_null()
        || r["mediaId"] != current.id
        || r["score"].as_f64() != Some(f64::from(raw))
        || !current.existing
            && (r["status"] != "COMPLETED"
                || !vars["progress"].is_null() && r["progress"] != vars["progress"])
    {
        return Err(INVALID.into());
    }
    Ok(())
}
struct PublicEntry {
    id: String,
    score: f64,
}
fn public_path(c: &Change) -> &'static str {
    if c.episode.is_some() {
        "/api/external/episode-ratings"
    } else {
        "/api/external/ratings"
    }
}
fn public_entry(client: &mut Client<'_>, c: &Change) -> Result<Option<PublicEntry>> {
    let path = public_path(c);
    let kind = if c.movie { "movie" } else { "tv" };
    let tmdb = c.ids["tmdb"].as_u64().ok_or(INVALID)?;
    let suffix = c
        .episode
        .map(|(s, e)| format!("&season={s}&episode={e}"))
        .unwrap_or_default();
    let path = format!("{path}?tmdb_id={tmdb}&media_type={kind}&label=Overall{suffix}");
    let mut found = None;
    client.pages(&path, |row| {
        let raw = first(row, &["tmdb_id", "tmdbId"]);
        let id = raw
            .as_u64()
            .or_else(|| raw.as_str()?.parse().ok())
            .ok_or(INVALID)?;
        let media = first(row, &["media_type", "mediaType"])
            .as_str()
            .ok_or(INVALID)?;
        let label = row["label"].as_str().ok_or(INVALID)?;
        if id != tmdb || media != kind || label != "Overall" {
            return Ok(());
        }
        if let Some((s, e)) = c.episode {
            let season = row["season"].as_u64().ok_or(INVALID)?;
            let episode = row["episode"].as_u64().ok_or(INVALID)?;
            if season != u64::from(s) || episode != u64::from(e) {
                return Ok(());
            }
        } else if !row["season"].is_null() || !row["episode"].is_null() {
            return Ok(());
        }
        let raw = first(row, &["id", "rating_id"]);
        let id = raw
            .as_u64()
            .map(|v| v.to_string())
            .or_else(|| raw.as_str().map(str::to_owned))
            .filter(|v| writes::valid_id(v))
            .ok_or(INVALID)?;
        let v = number(first(row, &["score", "rating"]))
            .filter(|v| *v > 0.0 && *v <= 100.)
            .ok_or(INVALID)?;
        let score = if row["score"].is_null() && v <= 10. {
            v
        } else {
            v / 10.
        }
        .round()
        .clamp(1., 10.);
        if found.replace(PublicEntry { id, score }).is_some() {
            return Err("Multiple ratings matched. Review them on PublicMetaDB.".into());
        }
        Ok(())
    })?;
    Ok(found)
}
fn public_send(client: &mut Client<'_>, c: &Change, value: Option<u8>) -> Result<()> {
    let current = public_entry(client, c)?;
    let path = public_path(c);
    if let Some(n) = value {
        if let Some(prior) = current {
            if prior.score == f64::from(n) {
                return Ok(());
            }
            return Err(
                "Remove the existing PublicMetaDB rating before setting a new score.".into(),
            );
        }
        let mut body = json!({"tmdb_id":c.ids["tmdb"],"media_type":if c.movie{"movie"}else{"tv"},"label":"Overall","score":n*10});
        if let Some((s, e)) = c.episode {
            body["season"] = json!(s);
            body["episode"] = json!(e)
        }
        let v = client.fetch(path, Some(&body), true)?.value()?;
        let receipt = first(&v, &["item", "rating", "data"]);
        let r = if receipt.is_object() { receipt } else { &v };
        if v["success"] == false
            || !v["error"].is_null()
            || !matches!(first(r, &["id","rating_id"]),Value::String(id) if writes::valid_id(id))
                && !first(r, &["id", "rating_id"]).is_u64()
            || [
                "tmdb_id",
                "media_type",
                "label",
                "score",
                "season",
                "episode",
            ]
            .into_iter()
            .any(|k| !r[k].is_null() && r[k] != body[k])
        {
            return Err(INVALID.into());
        }
    } else if let Some(prior) = current {
        let r = client.fetch(&format!("{path}/{}", prior.id), None, true)?;
        net::status(r.code)?;
        if r.code != 204 && r.data["success"] != true {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

pub(super) fn send(client: &mut Client<'_>, c: &Change) -> Result<()> {
    let Action::Rating {
        value,
        create_completed,
        anime,
    } = c.action
    else {
        return Err(INVALID.into());
    };
    match client.provider {
        AniList => return ani_send(client, c, value, create_completed),
        PublicMetaDb => return public_send(client, c, value),
        Trakt => return Err(UNSUPPORTED.into()),
        _ => {}
    }
    let bucket = if anime && value.is_some() {
        "anime"
    } else if c.movie && !anime {
        "movies"
    } else {
        "shows"
    };
    let mut item = json!({"ids":c.ids});
    if let Some((season, n)) = c.episode {
        let mut ep = json!({"number":n});
        if let Some(rating) = value {
            ep["rating"] = json!(rating)
        }
        item["seasons"] = json!([{"number":season,"episodes":[ep]}]);
    } else if let Some(n) = value {
        item["rating"] = json!(n)
    }
    let path = if value.is_some() {
        "/sync/ratings"
    } else {
        "/sync/ratings/remove"
    };
    let v = client
        .fetch(path, Some(&json!({bucket:[item]})), true)?
        .value()?;
    if !v.is_object()
        || !v["error"].is_null()
        || v["success"] == false
        || !v["errors"].is_null() && v["errors"] != json!([])
        || !v["not_found"].is_null()
            && v["not_found"]
                .as_object()
                .is_none_or(|map| map.values().any(|entry| entry != 0 && entry != &json!([])))
    {
        return Err(INVALID.into());
    }
    let field = if c.episode.is_some() {
        "episodes"
    } else {
        bucket
    };
    let keys: &[&str] = if value.is_some() {
        &["added", "updated", "rated", "existing"]
    } else {
        &["removed", "deleted"]
    };
    if v["success"] == true || keys.iter().any(|&k| v[k][field] == 1 || v[k] == 1) {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}
