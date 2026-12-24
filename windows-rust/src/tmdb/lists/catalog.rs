use super::*;
use std::cmp::Reverse;

const MAX_ROWS: usize = 2_000;
const MAX_PAGE: usize = 500;
const SEARCH: &str = "Enter a company or collection name or a matching TMDB ID.";
type Params = Vec<(&'static str, String)>;

fn query(s: &str) -> Result<&str> {
    let s = s.trim();
    if s.is_empty()
        || s.chars().count() > 120
        || s.contains(['/', '\\', '?', '#', '@', '='])
        || s.chars().any(char::is_control)
        || s.to_ascii_lowercase().contains("www.")
        || s.to_ascii_lowercase().contains("themoviedb.org")
    {
        return Err(SEARCH.into());
    }
    Ok(s)
}

fn verify_id(data: &V, id: u32) -> Result<()> {
    if data.get("id").is_some_and(|v| number(v) != Some(id)) {
        return Err(INVALID.into());
    }
    Ok(())
}
fn objects<'a>(v: &'a V, k: &str) -> Result<&'a [V]> {
    let items = v[k]
        .as_array()
        .filter(|list| list.len() <= MAX_ROWS)
        .ok_or(INVALID)?;
    if items.iter().any(|it| !it.is_object()) {
        return Err(INVALID.into());
    }
    Ok(items)
}

impl Client {
    fn get(
        &self,
        agent: &ureq::Agent,
        alive: &AtomicBool,
        path: &str,
        params: &Params,
    ) -> Result<V> {
        tasks::check(alive)?;
        if self.owner.strong_count() == 0 || self.api.feed.is_some() != net::isolated() {
            return Err(STALE.into());
        }
        let query: Vec<_> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        // All application pool agents use a finite timeout and no redirects.
        // Enforce the same boundary if a different caller supplies an agent.
        let safe;
        let a = if agent.config().max_redirects() != 0
            || agent
                .config()
                .timeouts()
                .global
                .is_none_or(|t| t > Duration::from_secs(12))
        {
            safe = net::client(12);
            &safe
        } else {
            agent
        };
        let response = self.api.get(a, path, &query);
        tasks::check(alive)?;
        if self.owner.strong_count() == 0 {
            return Err(STALE.into());
        }
        response?.ok_or_else(|| MISSING.into())
    }
    fn safe(&self, s: &str) -> bool {
        let lower = s.to_ascii_lowercase();
        !(lower.contains("://")
            || lower.contains("api_key=")
            || lower.contains("bearer ")
            || lower.contains("authorization:")
            || self.api.key.len() >= 6 && s.contains(&self.api.key)
            || s.chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
    }
    fn summary(&self, kind: Kind, id: u32, v: &V) -> Result<Summary> {
        verify_id(v, id)?;
        let title = label(v, "name");
        if title.is_empty() || !self.safe(&title) {
            return Err(INVALID.into());
        }
        let mut cover = match kind {
            Kind::Company | Kind::Network => self.api.image(text(v, "logo_path"), "w500"),
            Kind::Person | Kind::Director => self.api.image(text(v, "profile_path"), "w500"),
            Kind::Collection => {
                let poster = self.api.image(text(v, "poster_path"), "w500");
                if poster.is_empty() {
                    self.api.image(text(v, "backdrop_path"), "w1280")
                } else {
                    poster
                }
            }
            _ => String::new(),
        };
        if cover.contains(&self.api.key) && self.api.key.len() >= 6 {
            cover.clear()
        }
        Ok(Summary {
            kind,
            id,
            title,
            cover,
        })
    }

    pub fn lookup(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        kind: Kind,
        input: &str,
    ) -> Result<Summary> {
        tasks::check(alive)?;
        let id = parse_id(kind, input)?;
        let path = format!("{}/{id}", kind.directory());
        let mut params = vec![];
        if kind == Kind::List {
            params.push(("page", "1".into()))
        }
        let data = self.get(a, alive, &path, &params)?;
        self.summary(kind, id, &data)
    }

    pub fn find(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        kind: Kind,
        input: &str,
    ) -> Result<Vec<Summary>> {
        tasks::check(alive)?;
        let q = input.trim();
        if !matches!(kind, Kind::Company | Kind::Collection)
            || q.contains(['/', '?', '\\'])
            || q.bytes().all(|b| b.is_ascii_digit())
        {
            return Ok(vec![self.lookup(a, alive, kind, q)?]);
        }
        let path = format!("search/{}", kind.directory());
        let data = self.get(a, alive, &path, &vec![("query", query(q)?.into())])?;
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        for v in objects(&data, "results")?.iter().take(80) {
            tasks::check(alive)?;
            let id = number(&v["id"])
                .filter(|&n| n <= i32::MAX as u32)
                .ok_or(INVALID)?;
            if seen.insert(id) {
                rows.push(self.summary(kind, id, v)?)
            }
        }
        Ok(rows)
    }

    fn names(&self, items: &[V], alive: &AtomicBool) -> Result<Vec<(u32, String)>> {
        let mut names = vec![];
        let mut seen = BTreeSet::new();
        for row in items.iter().take(128) {
            tasks::check(alive)?;
            let id = number(&row["id"])
                .filter(|&n| n <= i32::MAX as u32)
                .ok_or(INVALID)?;
            let title = label(row, "name");
            if title.is_empty() || !self.safe(&title) {
                return Err(INVALID.into());
            }
            if seen.insert(id) {
                names.push((id, title))
            }
        }
        Ok(names)
    }
    pub fn keywords(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        input: &str,
    ) -> Result<Vec<(u32, String)>> {
        tasks::check(alive)?;
        let data = self.get(
            a,
            alive,
            "search/keyword",
            &vec![("query", query(input)?.into())],
        )?;
        self.names(objects(&data, "results")?, alive)
    }
    pub fn genres(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        series: bool,
    ) -> Result<Vec<(u32, String)>> {
        let path = if series {
            "genre/tv/list"
        } else {
            "genre/movie/list"
        };
        let data = self.get(a, alive, path, &vec![])?;
        self.names(objects(&data, "genres")?, alive)
    }

    /// skip is a zero-based page cursor for sets::apply. count advances that
    /// cursor by exactly one when another TMDB page is available.
    pub fn page(
        &self,
        a: &ureq::Agent,
        alive: &AtomicBool,
        source: &V,
        skip: usize,
    ) -> Result<Batch> {
        tasks::check(alive)?;
        let spec = Spec::parse(source)?;
        let paging = matches!(
            spec.kind,
            Kind::List | Kind::Company | Kind::Network | Kind::Discover
        );
        if skip >= MAX_PAGE || !paging && skip > 0 {
            return Err("Refresh the folder to load this TMDB source.".into());
        }
        let page = skip + 1;
        let mut params = vec![];
        let (path, items) = match spec.kind {
            Kind::List => (format!("list/{}", spec.id), "items"),
            Kind::Collection => (format!("collection/{}", spec.id), "parts"),
            Kind::Person | Kind::Director => (
                format!("person/{}/combined_credits", spec.id),
                if spec.kind == Kind::Director {
                    "crew"
                } else {
                    "cast"
                },
            ),
            _ => {
                params = options::discover_params(&spec);
                (
                    if spec.series {
                        "discover/tv"
                    } else {
                        "discover/movie"
                    }
                    .into(),
                    "results",
                )
            }
        };
        if paging {
            params.push(("page", page.to_string()))
        }
        let data = self.get(a, alive, &path, &params)?;
        if matches!(
            spec.kind,
            Kind::List | Kind::Collection | Kind::Person | Kind::Director
        ) {
            verify_id(&data, spec.id)?
        }
        let rows = objects(&data, items)?;
        let pages = if paging {
            if data
                .get("page")
                .is_some_and(|p| p.as_u64() != Some(page as u64))
            {
                return Err(INVALID.into());
            }
            let pages = match data.get("total_pages") {
                Some(n) => n.as_u64().ok_or(INVALID)?,
                None => page as u64,
            };
            if pages < page as u64 && !rows.is_empty() {
                return Err(INVALID.into());
            }
            pages.min(MAX_PAGE as u64) as usize
        } else {
            1
        };
        let titles = self.titles(&spec, rows, alive)?;
        tasks::check(alive)?;
        Ok(Batch {
            count: usize::from(page < pages && !titles.is_empty()),
            titles,
        })
    }

    fn titles(&self, spec: &Spec, rows: &[V], alive: &AtomicBool) -> Result<Vec<Title>> {
        let mut records = Vec::new();
        let sort_first = matches!(spec.kind, Kind::List | Kind::Collection);
        let mut seen = BTreeSet::new();
        let mut bad = false;
        for row in rows {
            tasks::check(alive)?;
            if row["adult"] == true || row["adult"] == 1 {
                continue;
            }
            if spec.kind == Kind::Director && !text(row, "job").eq_ignore_ascii_case("Director") {
                continue;
            }
            let media = text(row, "media_type");
            let kind = if spec.kind == Kind::List {
                match media {
                    "movie" | "" => "movie",
                    "tv" => "series",
                    _ => continue,
                }
            } else {
                let kind = if spec.series { "series" } else { "movie" };
                if (!media.is_empty() || matches!(spec.kind, Kind::Person | Kind::Director))
                    && media != api_kind(kind)
                {
                    continue;
                }
                kind
            };
            let Some(mut t) = self.api.preview_item(kind, row, false) else {
                bad = true;
                continue;
            };
            if !self.safe(&t.name) {
                bad = true;
                continue;
            }
            if !self.safe(&t.description) {
                t.description.clear()
            }
            if !self.safe(&t.original_language) {
                t.original_language.clear()
            }
            t.genres.retain(|s| self.safe(s));
            t.networks.retain(|s| self.safe(s));
            if self.api.key.len() >= 6 {
                if t.poster.contains(&self.api.key) {
                    t.poster.clear()
                }
                if t.art.contains(&self.api.key) {
                    t.art.clear()
                }
            }
            if !sort_first && !seen.insert(t.key()) {
                continue;
            }
            let rating = row["vote_average"]
                .as_f64()
                .filter(|v| (0.0..=10.0).contains(v))
                .map(|v| (v * 10.).round() as u16);
            if let Some(score) = rating {
                t.rating = format!("{:.1}", score as f64 / 10.)
            }
            records.push((t, rating, row["vote_count"].as_u64().unwrap_or_default()));
        }
        if records.is_empty() && bad {
            return Err(INVALID.into());
        }
        // Discovery is already sorted on the server. Preserve list and credit
        // order for original/popularity, exactly as on the desktop.
        if matches!(
            spec.kind,
            Kind::List | Kind::Collection | Kind::Person | Kind::Director
        ) {
            match spec.sort {
                "vote_average.desc" => {
                    records.sort_by(|a, b| (b.1, &b.0.released).cmp(&(a.1, &a.0.released)))
                }
                "vote_count.desc" => records.sort_by_key(|r| Reverse(r.2)),
                "primary_release_date.desc" | "first_air_date.desc" => {
                    records.sort_by(|a, b| b.0.released.cmp(&a.0.released))
                }
                _ => (),
            }
        }
        if sort_first {
            records.retain(|r| seen.insert(r.0.key()))
        }
        Ok(records.into_iter().map(|r| r.0).collect())
    }
}
