//! A search term limits the response. Only provider identifiers can establish
//! a match. Reject ambiguous episode numbers and conflicting air dates.
use super::*;
use std::collections::BTreeMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

type Ids = BTreeMap<String, String>;
fn ids(raw: &V) -> Option<Ids> {
    let fields = raw.as_object()?;
    if fields.len() > 64 {
        return None;
    }
    let mut values = Ids::new();
    for (key, value) in fields {
        let key = key.trim().to_ascii_lowercase();
        let id = if let Some(s) = value.as_str() {
            s.trim().to_ascii_lowercase()
        } else if let Some(n) = value.as_u64() {
            n.to_string()
        } else {
            continue;
        };
        if !valid(&id) {
            continue;
        }
        if values.insert(key, id.clone()).is_some_and(|old| old != id) {
            return None;
        }
    }
    Some(values)
}
fn numeric(s: &str) -> bool {
    !s.is_empty() && s.len() <= 22 && s.bytes().all(|b| b.is_ascii_digit())
}
fn parse(id: &str) -> Option<(String, String)> {
    let (k, v) = id.split_once(':').unwrap_or(("imdb", id));
    if k == "imdb" && v.strip_prefix("tt").is_some_and(numeric)
        || matches!(
            k,
            "tmdb" | "tvdb" | "kitsu" | "mal" | "anilist" | "anidb" | "trakt" | "simkl"
        ) && numeric(v)
    {
        Some((k.into(), v.into()))
    } else {
        None
    }
}
#[derive(Clone)]
pub struct Lookup {
    ids: Ids,
    kind: &'static str,
    name: String,
    original: Option<String>,
    scope: Option<(relay::Access, Vec<[u8; 32]>)>,
    year: Option<u16>,
    number: Option<(u32, u32, String)>,
}
fn day(stamp: &str) -> Option<i64> {
    let s = stamp.get(..10)?;
    Some(
        OffsetDateTime::parse(&format!("{s}T00:00:00Z"), &Rfc3339)
            .ok()?
            .unix_timestamp()
            / 86400,
    )
}
impl Lookup {
    /// Jellyfin can index a different language from the details overlay.
    /// Reuse a prior name only from this viewer and the same verified title.
    /// It can narrow a query. It never establishes an identity.
    pub fn for_profile(p: &Profile, t: &Title, e: &Episode) -> Option<Self> {
        if p.needs_pin() || t.server.is_some() || matches!(t.provider.as_str(), "local" | "fixture")
        {
            return None;
        }
        let mut q = Self::new(t, e)?;
        q.scope = Some((
            relay::Access::for_profile(p),
            connected(p).map(Connection::binding).collect(),
        ));
        if let Some(original) = p
            .discovery
            .extras
            .get(&t.key())
            .filter(|v| v.fresh())
            .and_then(|v| v.original.as_deref())
            && original.kind == t.kind
            && original.id == t.id
            && original.provider == t.provider
            && original.tracker_origin == t.tracker_origin
            && original.server.is_none()
            && let Some(prior) = Self::new(original, e)
            && prior.ids.iter().all(|(k, v)| q.ids.get(k) == Some(v))
        {
            let name = original.name.trim();
            if !name.is_empty() && name.len() <= 512 && !name.eq_ignore_ascii_case(q.name.trim()) {
                q.original = Some(name.to_owned());
            }
        }
        Some(q)
    }
    fn check(&self, c: &Connection, alive: &AtomicBool) -> Result<()> {
        crate::tasks::check(alive)?;
        if let Some((access, bindings)) = &self.scope {
            access.check()?;
            if !bindings.contains(&c.binding()) {
                return Err(REMOVED.into());
            }
        }
        Ok(())
    }
    pub fn new(t: &Title, e: &Episode) -> Option<Self> {
        let mut ids = Ids::new();
        let key = parse(&t.id)?;
        ids.insert(key.0, key.1);
        for alt in &t.external_ids {
            if let Some((k, v)) = parse(alt)
                && ids.insert(k, v.clone()).is_some_and(|old| old != v)
            {
                return None;
            }
        }
        let (kind, number) = match t.kind.as_str() {
            "movie" => ("Movie", None),
            "series" | "anime" | "show" if e.number > 0 => {
                ("Series", Some((e.season, e.number, e.released.clone())))
            }
            _ => return None,
        };
        Some(Self {
            ids,
            kind,
            name: t.name.clone(),
            original: None,
            scope: None,
            year: t
                .year
                .split(|c: char| !c.is_ascii_digit())
                .find(|year| year.len() == 4)
                .and_then(|s| s.parse().ok()),
            number,
        })
    }
    fn accepted(&self, row: &V) -> bool {
        if !self.kind.eq_ignore_ascii_case(text(row, "Type")) || row["IsMissing"] == true {
            return false;
        }
        let Some(server) = ids(&row["ProviderIds"]) else {
            return false;
        };
        // A title-filtered search can return another production with a
        // reused non-IMDb identifier. The external-ID-only index has no year.
        if !(self.ids.contains_key("imdb") && server.contains_key("imdb"))
            && let (Some(year), Some(other)) = (self.year, row["ProductionYear"].as_u64())
            && u64::from(year).abs_diff(other) > 1
        {
            return false;
        }
        let mut hit = false;
        for (k, v) in &self.ids {
            if let Some(other) = server.get(k) {
                if other != v {
                    return false;
                }
                hit = true;
            }
        }
        hit
    }
    fn episode(&self, list: &V, parent: &str) -> Option<String> {
        let (season, number, date) = self.number.as_ref()?;
        let mut hits = array(list, "Items").iter().filter(|e| {
            (text(e, "Type").is_empty() || text(e, "Type").eq_ignore_ascii_case("Episode"))
                && (text(e, "SeriesId").is_empty() || text(e, "SeriesId") == parent)
                && e["ParentIndexNumber"] == *season
                && e["IndexNumber"] == *number
                && (e["IndexNumberEnd"].is_null() || e["IndexNumberEnd"] == *number)
                && e["IsMissing"] != true
        });
        let e = hits.next()?;
        if hits.next().is_some() {
            return None;
        }
        if let (Some(a), Some(b)) = (day(date), day(text(e, "PremiereDate")))
            && a.abs_diff(b) > 2
        {
            return None;
        }
        required(e, "Id").ok()
    }
    fn selected(&self, l: &Library) -> bool {
        l.selected && (l.kind == "MIXED" || l.kind.eq_ignore_ascii_case(self.kind))
    }
    pub fn supports(&self, c: &Connection) -> bool {
        c.enabled && c.usable() && c.libraries.iter().any(|l| self.selected(l))
    }
}
impl Connection {
    pub fn matching(
        &self,
        agent: &ureq::Agent,
        query: &Lookup,
        cancel: &AtomicBool,
    ) -> Result<Vec<Source>> {
        self.match_sources(agent, query, cancel, false)
    }
    /// Explicit refresh when an indexed lookup is requested by the viewer.
    pub fn matching_full(
        &self,
        agent: &ureq::Agent,
        query: &Lookup,
        cancel: &AtomicBool,
    ) -> Result<Vec<Source>> {
        self.match_sources(agent, query, cancel, true)
    }
    fn match_sources(
        &self,
        agent: &ureq::Agent,
        query: &Lookup,
        cancel: &AtomicBool,
        full: bool,
    ) -> Result<Vec<Source>> {
        query.check(self, cancel)?;
        if !self.enabled || !self.usable() {
            return Err(REMOVED.into());
        }
        let mut seen = BTreeSet::new();
        let mut links = vec![];
        let mut failed = None;
        let started = std::time::Instant::now();
        let filter = query
            .ids
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "imdb" | "tmdb" | "tvdb"))
            .map(|(k, v)| format!("{k}.{v}"))
            .collect::<Vec<_>>()
            .join(",");
        for l in self.libraries.iter().filter(|l| query.selected(l)).take(32) {
            query.check(self, cancel)?;
            let by = if full {
                None
            } else if self.emby() {
                (!filter.is_empty()).then_some(("anyProviderIdEquals", filter.as_str()))
            } else {
                let name = query.name.trim();
                (!name.is_empty() && name.len() <= 512 && self.safe_label(name))
                    .then_some(("searchTerm", name))
            };
            let mut search = self.title_ids(agent, l, query, by, cancel, started);
            if !self.emby()
                && by.is_some()
                && matches!(&search, Ok(v) if v.is_empty())
                && let Some(name) = query.original.as_deref().filter(|s| self.safe_label(s))
            {
                search =
                    self.title_ids(agent, l, query, Some(("searchTerm", name)), cancel, started);
            }
            let rows = match search {
                Ok(v) => v,
                Err(e) if e == EXPIRED => return Err(e),
                Err(e) => {
                    failed = Some(e);
                    continue;
                }
            };
            for parent in rows {
                query.check(self, cancel)?;
                if seen.len() >= 12 || !seen.insert(parent.clone()) {
                    continue;
                }
                let id = if let Some((season, _, _)) = &query.number {
                    let mut url = self.url(&format!("/Shows/{}/Episodes", segment(&parent)))?;
                    url.query_pairs_mut()
                        .append_pair("userId", &self.remote_user_id)
                        .append_pair("season", &season.to_string())
                        .append_pair("fields", "PremiereDate")
                        .append_pair("enableImages", "false")
                        .append_pair("enableUserData", "false");
                    let episodes = match self.request(agent, url, Method::Get) {
                        Ok(v) => v,
                        Err(e) if e == EXPIRED => return Err(e),
                        Err(e) => {
                            failed = Some(e);
                            continue;
                        }
                    };
                    let Some(id) = query.episode(&episodes, &parent) else {
                        continue;
                    };
                    id
                } else {
                    parent
                };
                if id.contains('|') {
                    continue;
                }
                query.check(self, cancel)?;
                let item = Item {
                    connection: self.id.clone(),
                    id,
                    library: l.id.clone(),
                    ..Default::default()
                };
                match self.versions(agent, &item) {
                    Ok(items) => links.extend(items),
                    Err(e) if e == EXPIRED => return Err(e),
                    Err(e) => failed = Some(e),
                }
            }
        }
        query.check(self, cancel)?;
        if links.is_empty()
            && let Some(e) = failed
        {
            return Err(e);
        }
        Ok(links)
    }

    // When there is no provider-specific filter, scan only this enabled library.
    // Retain matching IDs and page boundaries, never the entire remote library.
    fn title_ids(
        &self,
        agent: &ureq::Agent,
        lib: &Library,
        query: &Lookup,
        by: Option<(&str, &str)>,
        cancel: &AtomicBool,
        started: std::time::Instant,
    ) -> Result<Vec<String>> {
        const INCOMPLETE: &str =
            "The library lookup did not finish. Refresh the sources to try again.";
        let mut offset = 0;
        let mut matches = Vec::new();
        let mut starts = BTreeSet::new();
        let mut expected = None;
        let limit = if by.is_some() { 100 } else { 500 };
        for _ in 0..200 {
            query.check(self, cancel)?;
            if started.elapsed().as_secs() >= 12 {
                return Err(INCOMPLETE.into());
            }
            let mut url = self.user_url("/Items")?;
            url.query_pairs_mut()
                .append_pair("parentId", &lib.id)
                .append_pair("recursive", "true")
                .append_pair("includeItemTypes", query.kind)
                .append_pair("enableImages", "false")
                .append_pair("enableUserData", "false")
                .append_pair("limit", &limit.to_string());
            if let Some((key, value)) = by {
                url.query_pairs_mut()
                    .append_pair("fields", "ProviderIds,ProductionYear")
                    .append_pair(key, value);
            } else {
                url.query_pairs_mut()
                    .append_pair("fields", "ProviderIds")
                    .append_pair("enableTotalRecordCount", "true")
                    .append_pair("startIndex", &offset.to_string());
            }
            let list = self.request(agent, url, Method::Get)?;
            query.check(self, cancel)?;
            let rows = list["Items"].as_array().ok_or(BAD)?;
            if rows.len() > limit
                || list["StartIndex"]
                    .as_u64()
                    .is_some_and(|n| n != offset as u64)
            {
                return Err(BAD.into());
            }
            if by.is_none() {
                let count = list["TotalRecordCount"].as_u64();
                if !list["TotalRecordCount"].is_null() && count.is_none()
                    || !list["StartIndex"].is_null() && list["StartIndex"].as_u64().is_none()
                    || offset > 0 && expected != count
                    || count.is_some_and(|total| total < (offset + rows.len()) as u64)
                {
                    return Err(INCOMPLETE.into());
                }
                expected = count;
            }
            if by.is_none()
                && let Some(first) = rows.first()
                && !starts.insert(required(first, "Id")?)
            {
                return Err(INCOMPLETE.into());
            }
            for row in rows.iter().filter(|row| query.accepted(row)) {
                let id = required(row, "Id")?;
                if self.safe_id(&id) && !matches.contains(&id) {
                    matches.push(id)
                }
                if matches.len() >= 12 {
                    return Ok(matches);
                }
            }
            if by.is_some() {
                return Ok(matches);
            }
            offset += rows.len();
            if let Some(total) = list["TotalRecordCount"].as_u64() {
                if offset as u64 >= total {
                    return Ok(matches);
                }
                if rows.is_empty() {
                    return Err(INCOMPLETE.into());
                }
            } else if rows.len() < limit {
                return Ok(matches);
            }
        }
        Err(INCOMPLETE.into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_identity_must_be_consistent() {
        let mut t = Title {
            id: "tmdb:7".into(),
            kind: "movie".into(),
            external_ids: vec!["tt23".into()],
            ..Default::default()
        };
        let q = Lookup::new(&t, &Episode::default()).unwrap();
        assert!(q.accepted(&json!({"Type":"Movie","ProviderIds":{"IMDB":"tt23"}})));
        assert!(q.accepted(&json!({"Type":"Movie","ProviderIds":{"Tmdb":"7"}})));
        assert!(!q.accepted(&json!({"Type":"Movie","ProviderIds":{"Tmdb":"7","Imdb":"tt88"}})));
        assert!(!q.accepted(&json!({"Type":"Series","ProviderIds":{"Tmdb":"7"}})));
        assert!(!q.accepted(&json!({"Type":"Movie","Name":"Same title"})));
        t.external_ids.push("tmdb:8".into());
        assert!(Lookup::new(&t, &Episode::default()).is_none());
        t.id = "srv1:23:movie".into();
        assert!(Lookup::new(&t, &Episode::default()).is_none());
    }
    #[test]
    fn production_year_guards_non_imdb_search_hits() {
        let q = Lookup::new(
            &Title {
                id: "tmdb:7".into(),
                external_ids: vec!["tt23".into()],
                kind: "movie".into(),
                year: "2025–2026".into(),
                ..Default::default()
            },
            &Episode::default(),
        )
        .unwrap();
        assert!(
            q.accepted(&json!({"Type":"Movie","ProviderIds":{"Tmdb":"7"},"ProductionYear":2024}))
        );
        assert!(
            !q.accepted(&json!({"Type":"Movie","ProviderIds":{"Tmdb":"7"},"ProductionYear":2023}))
        );
        assert!(q.accepted(
            &json!({"Type":"Movie","ProviderIds":{"Imdb":"tt23"},"ProductionYear":2023})
        ));
        assert!(!q.accepted(
            &json!({"Type":"Movie","ProviderIds":{"Tmdb":"9","Imdb":"tt23"},"ProductionYear":2025})
        ));
    }
    #[test]
    fn reject_ambiguity_multi_episode_and_air_date_mismatch() {
        let q = Lookup::new(
            &Title {
                id: "tt18".into(),
                kind: "series".into(),
                ..Default::default()
            },
            &Episode {
                season: 1,
                number: 2,
                released: "2026-01-01T23:50:00Z".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let row = json!({"SeriesId":"P","Id":"E","ParentIndexNumber":1,"IndexNumber":2,"PremiereDate":"2025-12-30"});
        assert_eq!(
            q.episode(&json!({"Items":[row]}), "P").as_deref(),
            Some("E")
        );
        assert!(q.episode(&json!({"Items":[row,row]}), "P").is_none());
        assert!(q.episode(&json!({"Items":[row]}), "S").is_none());
        for (k, v) in [
            ("Type", json!("Movie")),
            ("IsMissing", json!(true)),
            ("IndexNumberEnd", json!(3)),
            ("PremiereDate", json!("2026-01-04")),
            ("ParentIndexNumber", json!(0)),
        ] {
            let mut other = row.clone();
            other[k] = v;
            assert!(q.episode(&json!({"Items":[other]}), "P").is_none());
        }
    }
}
