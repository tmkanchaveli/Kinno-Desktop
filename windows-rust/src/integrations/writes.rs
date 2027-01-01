use super::*;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
const UNSUPPORTED: &str = "This tracker does not support this change for the selected title.";
const UNKNOWN: &str = "A verified tracker ID is required for this title.";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    Start,
    Pause,
    Stop,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Watchlist(bool),
    List(String, bool),
    Watched(bool),
    Scrobble(Phase, f64),
    Rating {
        value: Option<u8>,
        create_completed: bool,
        anime: bool,
    },
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Change {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) trakt: Option<trakt::Mapping>,
    pub(super) ids: Value,
    pub(super) movie: bool,
    pub(super) episode: Option<(u32, u32)>,
    pub(super) action: Action,
    pub(super) at_ms: u64,
    #[serde(default)]
    pub(super) title: String,
    #[serde(default)]
    pub(super) list_name: String,
    #[serde(default)]
    pub(super) grant: Option<String>,
    #[serde(skip)]
    pub(super) automatic: Option<(String, u64)>,
    // Provenance only. The live permission above never survives a reload.
    #[serde(default)]
    pub(super) auto_playback: bool,
    #[serde(default)]
    pub(super) selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) viewer: Option<String>,
    #[serde(default)]
    pub(super) runtime_ms: u64,
}

fn title_is_private(t: &Title) -> bool {
    t.server.is_some()
        || t.id.starts_with("srv1:")
        || t.id.starts_with("local-")
        || matches!(t.provider.as_str(), "local" | "offline" | "server")
}
pub(super) fn target(provider: Provider, t: &Title) -> Result<Value> {
    if title_is_private(t) {
        return Err(UNKNOWN.into());
    }
    let mut out = json!({});
    for id in std::iter::once(&t.id).chain(&t.external_ids) {
        let (name, raw) = id.split_once(':').unwrap_or(("imdb", id));
        let value = match name {
            "imdb"
                if provider != AniList
                    && provider != PublicMetaDb
                    && raw.strip_prefix("tt").is_some_and(|digits| {
                        (5..=12).contains(&digits.len())
                            && digits.bytes().all(|c| c.is_ascii_digit())
                    }) =>
            {
                json!(raw)
            }
            "tmdb" if provider != AniList => json!(raw.parse::<u64>().ok().filter(|n| *n > 0)),
            "tvdb" if !matches!(provider, AniList | PublicMetaDb) => {
                json!(raw.parse::<u64>().ok().filter(|n| *n > 0))
            }
            "trakt" if matches!(provider, Trakt | MdbList) => {
                json!(raw.parse::<u64>().ok().filter(|n| *n > 0))
            }
            "simkl" | "mal" | "kitsu" | "anidb" if provider == Simkl => {
                json!(raw.parse::<u64>().ok().filter(|n| *n > 0))
            }
            "anilist" if matches!(provider, AniList | Simkl) => {
                json!(raw.parse::<u64>().ok().filter(|n| *n > 0))
            }
            _ => continue,
        };
        if value.is_null() {
            continue;
        }
        if !out[name].is_null() && out[name] != value {
            return Err("This title has conflicting tracker IDs.".into());
        }
        out[name] = value;
    }
    if out == json!({}) {
        return Err(UNKNOWN.into());
    }
    Ok(out)
}

impl Tracking {
    pub fn enqueue(
        &mut self,
        p: Provider,
        title: &Title,
        episode: Option<&Episode>,
        action: Action,
    ) -> Result<()> {
        let minutes = title
            .runtime
            .trim()
            .strip_suffix(" min")
            .unwrap_or(title.runtime.trim())
            .parse::<u64>()
            .unwrap_or_default();
        self.queue(
            p,
            title,
            episode,
            action,
            minutes.saturating_mul(60_000),
            None,
        )
    }
    /// Prefer measured playback time to metadata estimates.
    pub fn enqueue_playback(
        &mut self,
        p: Provider,
        title: &Title,
        episode: Option<&Episode>,
        phase: Phase,
        progress: &Progress,
    ) -> Result<()> {
        if progress.duration_ms == 0 || progress.position_ms > progress.duration_ms {
            return Err("Wait for playback duration before reporting progress.".into());
        }
        let percent = 100. * progress.position_ms as f64 / progress.duration_ms as f64;
        self.queue(
            p,
            title,
            episode,
            Action::Scrobble(phase, percent),
            progress.duration_ms,
            None,
        )
    }
    pub(super) fn queue(
        &mut self,
        p: Provider,
        title: &Title,
        episode: Option<&Episode>,
        mut action: Action,
        runtime_ms: u64,
        grant: Option<&str>,
    ) -> Result<()> {
        if matches!(action, Action::Rating { .. }) {
            return Err(UNSUPPORTED.into());
        }
        // The additional grant authorizes measured playback only. It never
        // changes tracker selection or enables a library or history action.
        let secondary = self.progress != Some(p)
            && matches!(action, Action::Scrobble(..))
            && grant.is_some_and(|id| {
                self.connected(p)
                    && self
                        .accounts
                        .get(&p)
                        .and_then(|a| a.additional.as_ref())
                        .is_some_and(|g| g.id == id)
            });
        if !secondary {
            self.destination(
                p,
                matches!(action, Action::List(_, _) | Action::Watchlist(_)),
            )?;
        }
        let account = self.accounts.get_mut(&p).ok_or(MISSING)?;
        if account.changes.len() >= 512 {
            return Err("Sync waiting changes before adding more.".into());
        }
        let movie = match title.kind.as_str() {
            "movie" => true,
            "series" | "show" | "anime" => false,
            _ => return Err(UNKNOWN.into()),
        };
        let coordinate = if movie || matches!(action, Action::List(_, _) | Action::Watchlist(_)) {
            None
        } else {
            let ep = episode
                .filter(|e| e.number > 0 && !e.unavailable)
                .ok_or("Choose a released episode first.")?;
            if !title
                .episodes
                .iter()
                .any(|e| e.id == ep.id && e.season == ep.season && e.number == ep.number)
            {
                return Err(UNKNOWN.into());
            }
            Some((ep.season, ep.number))
        };
        if let Action::Scrobble(_, percent) = action
            && !(0.0..=100.0).contains(&percent)
        {
            return Err("Invalid playback percentage.".into());
        }
        if let Action::Scrobble(phase, percent) = action {
            // Trakt rejects stops below 1% with HTTP 422. Keep the local bookmark
            // without blocking later reports or rounding up the viewing time.
            if p == Trakt && phase == Phase::Stop && percent < 1. {
                return Ok(());
            }
            if p == AniList {
                if phase != Phase::Stop || percent < 80. {
                    return Ok(());
                }
                action = Action::Watched(true);
            } else if p == PublicMetaDb {
                if percent < 1. {
                    return Ok(());
                }
                if phase == Phase::Stop && percent >= 80. {
                    action = Action::Watched(true);
                }
            }
        }
        if p == PublicMetaDb
            && let Action::Watchlist(add) = action
        {
            let list = account
                .snapshot
                .as_ref()
                .and_then(|s| s.0.watchlist.clone())
                .ok_or("Sync a PublicMetaDB watchlist first.")?;
            action = Action::List(list, add);
        }
        if matches!(&action,Action::List(id,_) if id=="watchlist")
            && matches!(p, Trakt | MdbList)
            && let Action::List(_, on) = action
        {
            action = Action::Watchlist(on)
        }
        if let Action::List(ref id, _) = action
            && !account
                .snapshot
                .as_ref()
                .is_some_and(|s| s.0.lists.iter().any(|list| list.id == *id))
        {
            return Err("Refresh the list first.".into());
        }
        let list_name = if let Action::List(ref id, _) = action {
            account
                .snapshot
                .as_ref()
                .and_then(|s| s.0.lists.iter().find(|l| &l.id == id))
                .map(|l| actions::safe(&l.name, &account.login))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let change = Change {
            trakt: if p == Trakt && coordinate.is_some() {
                Some(trakt::mapping(title, episode.ok_or(UNKNOWN)?)?)
            } else {
                None
            },
            title: actions::safe(&title.name, &account.login),
            list_name,
            grant: grant.map(str::to_owned),
            automatic: None,
            auto_playback: false,
            selected: grant.is_some(),
            viewer: None,
            ids: target(p, title)?,
            movie,
            episode: coordinate,
            action,
            at_ms: now(),
            runtime_ms,
        };
        change.payload(p)?;
        if let Some(last) = account
            .changes
            .iter()
            .rev()
            .find(|old| actions::same_lane(old, &change))
            .or_else(|| {
                account
                    .last_sent
                    .as_ref()
                    .filter(|last| change.at_ms.saturating_sub(last.at_ms) < 8000)
            })
            && change.grant == last.grant
            && change.ids == last.ids
            && change.movie == last.movie
            && change.episode == last.episode
            && (change.action == last.action
                || matches!((&last.action,&change.action), (Action::Scrobble(a,x),Action::Scrobble(b,y)) if a==b && (x-y).abs()<=1.5 && change.at_ms.saturating_sub(last.at_ms)<8000))
        {
            return Ok(());
        }
        account.changes.push_back(change);
        Ok(())
    }
}

impl Change {
    pub(super) fn library(&self) -> bool {
        matches!(self.action, Action::List(_, _) | Action::Watchlist(_))
    }
    pub(super) fn payload(&self, p: Provider) -> Result<(String, Value)> {
        let at = OffsetDateTime::from_unix_timestamp((self.at_ms / 1000) as i64)
            .map_err(|_| INVALID)?
            .format(&Rfc3339)
            .map_err(|_| INVALID)?;
        let kind = if self.movie { "movie" } else { "show" };
        let group = if self.movie { "movies" } else { "shows" };
        let mut media = json!({"ids":self.ids});
        let mut episode = Value::Null;
        if let Some((season, n)) = self.episode {
            episode = json!({"season":season,"number":n});
        }
        if p == AniList {
            let (status, progress) = match self.action {
                Action::Watchlist(true) => ("PLANNING", None),
                Action::Watched(true) if self.movie => ("COMPLETED", Some(1)),
                Action::Watched(true) if episode["season"] == 1 => {
                    ("CURRENT", episode["number"].as_u64())
                }
                _ => return Err(UNSUPPORTED.into()),
            };
            let mut vars = json!({"mediaId":self.ids["anilist"],"status":status});
            if progress.is_some() {
                vars["progress"] = json!(progress);
            }
            return Ok((
                "/".into(),
                json!({"query":"mutation($mediaId:Int!,$status:MediaListStatus!,$progress:Int){SaveMediaListEntry(mediaId:$mediaId,status:$status,progress:$progress){id mediaId status progress}}","variables":vars}),
            ));
        }
        if p == PublicMetaDb {
            let mut body =
                json!({"tmdb_id":self.ids["tmdb"],"media_type":if self.movie{"movie"}else{"tv"}});
            return match &self.action {
                Action::Scrobble(_, percent) if (2..=604_800_000).contains(&self.runtime_ms) => {
                    let (s, e) = self.episode.unwrap_or_default();
                    body["season"] = json!(s);
                    body["episode"] = json!(e);
                    body["runtime_ms"] = json!(self.runtime_ms);
                    body["position_ms"] = json!(
                        ((percent / 100. * self.runtime_ms as f64).round() as u64)
                            .clamp(1, self.runtime_ms - 1)
                    );
                    Ok(("/api/external/resume".into(), body))
                }
                Action::Watched(false) => {
                    let id = self.ids["tmdb"].as_u64().ok_or(UNKNOWN)?;
                    let media = if self.movie { "movie" } else { "tv" };
                    let ep = self
                        .episode
                        .map_or_else(String::new, |(s, n)| format!("&season={s}&episode={n}"));
                    Ok((
                        format!("/api/external/watched?tmdb_id={id}&media_type={media}{ep}"),
                        Value::Null,
                    ))
                }
                Action::Watched(true) => {
                    if let Some((s, e)) = self.episode {
                        body["season"] = json!(s);
                        body["episode"] = json!(e);
                    }
                    body["watched_at"] = json!(at);
                    Ok(("/api/external/watched?dedupe=true".into(), body))
                }
                Action::List(id, _) if valid_id(id) => {
                    Ok((format!("/api/external/lists/{id}/items"), body))
                }
                _ => Err(UNSUPPORTED.into()),
            };
        }
        if let Action::Scrobble(phase, progress) = self.action {
            let phase = match phase {
                Phase::Start => "start",
                Phase::Pause => "pause",
                Phase::Stop => "stop",
            };
            let mut body = json!({kind:media,"progress":progress});
            if let Some((season, number)) = self.episode {
                if p == MdbList {
                    body["show"]["season"] = json!(season);
                    body["show"]["episode"] = json!(number);
                } else {
                    body["episode"] = episode;
                }
            }
            return Ok((format!("/scrobble/{phase}"), body));
        }
        let adding = match self.action {
            Action::Watchlist(on) | Action::List(_, on) | Action::Watched(on) => on,
            _ => return Err(UNSUPPORTED.into()),
        };
        let suffix = if adding { "" } else { "/remove" };
        let operation = if adding { "add" } else { "remove" };
        let path = match (&self.action, p) {
            (Action::Watchlist(_), Trakt) => format!("/sync/watchlist{suffix}"),
            (Action::Watchlist(_), MdbList) => format!("/watchlist/items/{operation}"),
            (Action::Watchlist(true), Simkl) => {
                media["to"] = json!("plantowatch");
                "/sync/add-to-list".into()
            }
            (Action::Watchlist(_), WeTrakr) => {
                media["status"] = json!("planning");
                format!("/sync/tracking{suffix}")
            }
            (Action::List(id, _), Trakt) if numeric(id) => {
                format!("/users/me/lists/{id}/items{suffix}")
            }
            (Action::List(id, _), MdbList) if numeric(id) => {
                media = self.ids.clone();
                format!("/lists/{id}/items/{operation}")
            }
            (Action::Watched(_), _) => {
                let mut target = json!({});
                if adding {
                    target[if p == WeTrakr {
                        "tracked_at"
                    } else {
                        "watched_at"
                    }] = json!(at);
                }
                if p == WeTrakr {
                    target["status"] = json!("watched");
                    media["status"] = json!("watched");
                }
                if let Some((season, number)) = self.episode {
                    target["number"] = json!(number);
                    media["seasons"] = json!([{"number":season,"episodes":[target]}]);
                } else {
                    media
                        .as_object_mut()
                        .ok_or(INVALID)?
                        .extend(target.as_object().ok_or(INVALID)?.clone());
                }
                format!(
                    "/sync/{}{suffix}",
                    match p {
                        WeTrakr => "tracking",
                        MdbList => "watched",
                        _ => "history",
                    }
                )
            }
            _ => return Err(UNSUPPORTED.into()),
        };
        Ok((path, json!({group:[media]})))
    }
}

pub(super) fn numeric(id: &str) -> bool {
    id.parse::<u64>().is_ok_and(|n| n > 0) && id.bytes().all(|c| c.is_ascii_digit())
}
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

// Trakt can report a recent watch instead of creating another history entry.
// Keep unrecognized conflicts, errors and contradictory targets for review.
fn duplicate_watch(v: &Value) -> bool {
    let timestamp = |key: &str| OffsetDateTime::parse(v[key].as_str()?, &Rfc3339).ok();
    v.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "watched_at" | "expires_at" => true,
            "id" => value.as_u64().is_some_and(|n| n > 0),
            _ => false,
        })
    }) && timestamp("watched_at")
        .zip(timestamp("expires_at"))
        .is_some_and(|(watched, expires)| watched < expires)
}

impl Client<'_> {
    pub fn write(&mut self, c: &Change) -> Result<()> {
        let mapped = if self.provider == Trakt {
            trakt::outgoing(self, c)?
        } else {
            None
        };
        let c = mapped.as_ref().unwrap_or(c);
        if matches!(c.action, Action::Rating { .. }) {
            return personal::send(self, c);
        }
        let (mut path, mut body) = c.payload(self.provider)?;
        if self.provider == PublicMetaDb {
            if let Action::List(_, false) = c.action {
                let mut item = None;
                self.pages(&path, |v| {
                    let kind = v["media_type"]
                        .as_str()
                        .or(v["mediaType"].as_str())
                        .ok_or(INVALID)?;
                    let tmdb = v["tmdb_id"]
                        .as_u64()
                        .or(v["media"]["tmdb_id"].as_u64())
                        .ok_or(INVALID)?;
                    if c.ids["tmdb"] == tmdb && body["media_type"] == kind {
                        let raw = if v["id"].is_null() {
                            &v["item_id"]
                        } else {
                            &v["id"]
                        };
                        let id = raw
                            .as_u64()
                            .map(|v| v.to_string())
                            .or_else(|| raw.as_str().map(str::to_string))
                            .ok_or(INVALID)?;
                        if !valid_id(&id) || item.replace(id).is_some() {
                            return Err(INVALID.into());
                        }
                    }
                    Ok(())
                })?;
                let Some(id) = item else { return Ok(()) };
                path.push('/');
                path.push_str(&id);
                body = Value::Null;
            }
            if body.is_null() {
                let r = self.fetch(&path, None, true)?;
                net::status(r.code)?;
                return if r.code == 204 || r.data["success"] == true {
                    Ok(())
                } else {
                    Err(INVALID.into())
                };
            }
        }
        if self.provider == AniList && matches!(c.action, Action::Watched(true)) {
            let query = json!({"query":"query($id:Int!){ Media(id:$id,type:ANIME){id episodes mediaListEntry{progress status}} }","variables":{"id":c.ids["anilist"]}});
            let reply = self.fetch("/", Some(&query), false)?.value()?;
            let m = &reply["data"]["Media"];
            if !reply["errors"].is_null()
                || m["id"] != c.ids["anilist"]
                || m.get("mediaListEntry").is_none()
            {
                return Err(INVALID.into());
            }
            let count = body["variables"]["progress"].as_u64().ok_or(INVALID)?;
            let current = &m["mediaListEntry"];
            if !current.is_null() && current["progress"].as_u64().ok_or(INVALID)? >= count {
                return Ok(());
            }
            if let Some(total) = m["episodes"].as_u64().filter(|n| *n > 0)
                && count >= total
            {
                if count > total {
                    return Err("Check the AniList episode mapping.".into());
                }
                body["variables"]["status"] = json!("COMPLETED");
            } else if current["status"] == "REPEATING" {
                body["variables"]["status"] = json!("REPEATING")
            }
        }
        let response = self.fetch(&path, Some(&body), true)?;
        if self.provider == Trakt
            && matches!(c.action, Action::Scrobble(Phase::Stop, _))
            && response.code == 409
            && duplicate_watch(&response.data)
        {
            return Ok(());
        }
        let v = response.value()?;
        if v["success"] == false
            || !v["error"].is_null()
            || v["errors"].as_array().is_some_and(|e| !e.is_empty())
        {
            return Err(INVALID.into());
        }
        if self.provider == AniList {
            let entry = &v["data"]["SaveMediaListEntry"];
            if entry["mediaId"] == c.ids["anilist"]
                && entry["status"] == body["variables"]["status"]
                && (body["variables"]["progress"].is_null()
                    || entry["progress"] == body["variables"]["progress"])
            {
                return Ok(());
            }
            return Err(INVALID.into());
        }
        if self.provider == PublicMetaDb {
            if v["success"] == true || !v["id"].is_null() || !v["item"]["id"].is_null() {
                return Ok(());
            }
            return Err(INVALID.into());
        }
        if let Action::Scrobble(phase, _) = c.action {
            let action = v["action"].as_str().ok_or(INVALID)?;
            if match phase {
                Phase::Start => action != "start",
                Phase::Pause | Phase::Stop => !matches!(action, "pause" | "stop" | "scrobble"),
            } {
                return Err(INVALID.into());
            }
            if !v["progress"]
                .as_f64()
                .is_some_and(|n| (0.0..=100.0).contains(&n))
            {
                return Err(INVALID.into());
            }
            // Providers can omit the echoed target. If they include one,
            // it must not contradict the approved item or episode.
            for name in ["movie", "show", "anime"] {
                let media = &v[name];
                if media.is_null() {
                    continue;
                }
                if !media.is_object()
                    || match name {
                        "movie" => !c.movie,
                        "show" => c.movie,
                        _ => self.provider != Simkl,
                    }
                {
                    return Err(INVALID.into());
                }
                if let Some(raw) = media.get("ids") {
                    let ids = raw.as_object().ok_or(INVALID)?;
                    let mut verified = false;
                    for (key, id) in ids {
                        let k = if key == "simkl_id" { "simkl" } else { key };
                        if id.is_null() || c.ids[k].is_null() {
                            continue;
                        }
                        if c.ids[k] != *id
                            && !c.ids[k].as_u64().is_some_and(|n| {
                                id.as_str().and_then(|s| s.parse::<u64>().ok()) == Some(n)
                            })
                        {
                            return Err(INVALID.into());
                        }
                        verified = true;
                    }
                    if !verified {
                        return Err(INVALID.into());
                    }
                }
            }
            if !v["episode"].is_null() {
                let (s, e) = c.episode.ok_or(INVALID)?;
                if v["episode"]["season"] != s || v["episode"]["number"] != e {
                    return Err(INVALID.into());
                }
            }
            if self.provider == MdbList
                && (!v["show"]["episode"].is_null() || !v["show"]["season"].is_null())
            {
                let (s, e) = c.episode.ok_or(INVALID)?;
                if v["show"]["season"] != s || v["show"]["episode"] != e {
                    return Err(INVALID.into());
                }
            }
            return Ok(());
        }
        let bucket = if c.movie {
            "movies"
        } else if c.episode.is_some() {
            "episodes"
        } else {
            "shows"
        };
        let count = |key: &str| {
            v[key][bucket]
                .as_u64()
                .or(v[key].as_u64())
                .unwrap_or_default()
        };
        if ["not_found", "notFound"].iter().any(|k| {
            v[*k].as_object().is_some_and(|o| {
                o.values().any(|a| {
                    a.as_array().is_some_and(|v| !v.is_empty()) || a.as_u64().is_some_and(|n| n > 0)
                })
            })
        }) {
            return Err("The tracker could not match the selected title.".into());
        }
        if self.provider == Simkl && matches!(c.action, Action::Watchlist(true)) {
            let rows = v["added"][bucket].as_array().ok_or(INVALID)?;
            if rows.len() != 1 || rows[0]["to"] != "plantowatch" {
                return Err(INVALID.into());
            }
            let mut matched = false;
            for (key, id) in rows[0]["ids"].as_object().ok_or(INVALID)? {
                if !c.ids[key].is_null() {
                    if c.ids[key] != *id {
                        return Err(INVALID.into());
                    }
                    matched = true;
                }
            }
            return if matched { Ok(()) } else { Err(INVALID.into()) };
        }
        let ok = match c.action {
            Action::Watchlist(true) | Action::List(_, true) | Action::Watched(true) => {
                count("added")
                    .saturating_add(count("existing"))
                    .saturating_add(count("updated"))
                    == 1
            }
            _ => count("removed").saturating_add(count("deleted")) == 1,
        };
        if !ok {
            return Err(INVALID.into());
        }
        Ok(())
    }
}
