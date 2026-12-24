//! An invocation carries immutable reviewed code and JSON data only. The
//! caller owns runtime isolation, cancellation and the network bridge.
use super::*;

mod engine;

fn input_digest(args: &Value, settings: &Value, language: &str) -> String {
    digest(json!([args, settings, language]).to_string())
}

pub struct Invocation {
    input_digest: String,
    pub code: Arc<str>,
    pub args: Value,
    pub settings: Value,
    pub language: String,
    pub network: bool,
    pub scraper_id: String,
    pub name: String,
    pub repository_name: String,
    scope: Scope,
    owner: Option<Scope>,
    repository_id: String,
    layout: bool,
    grouped: bool,
    original_network: bool,
    original_id: String,
    original_digest: String,
    origin: String,
}

fn ids(title: &Title, episode: &Episode) -> Result<(String, Option<String>)> {
    if title.id.starts_with("srv1:") || title.provider == "local" || title.server.is_some() {
        return Err("Choose a title with a public media ID.".into());
    }
    let mut tmdb = None;
    let mut imdb = None;
    let suffix = format!(":{}:{}", episode.season, episode.number);
    for id in std::iter::once(&title.id).chain(title.external_ids.iter()) {
        let value = id.trim();
        let plain = value
            .strip_prefix("tmdb:")
            .or_else(|| value.strip_prefix("tmdb/"))
            .unwrap_or(value);
        let base = if episode.number > 0 {
            plain.strip_suffix(&suffix).unwrap_or(plain)
        } else {
            plain
        };
        let code = base.split('/').next().unwrap_or_default();
        let numeric = |s: &str| {
            !s.is_empty()
                && s.len() <= 16
                && s.bytes().all(|x| x.is_ascii_digit())
                && s.bytes().any(|x| x != b'0')
        };
        if numeric(code) && (plain != value || id == &title.id) {
            if tmdb.is_some_and(|old| old != code) {
                return Err("This title has conflicting TMDB IDs.".into());
            }
            tmdb = Some(code)
        } else if code.strip_prefix("tt").is_some_and(numeric) {
            if imdb.is_some_and(|old| old != code) {
                return Err("This title has conflicting IMDb IDs.".into());
            }
            imdb = Some(code)
        }
    }
    let id = tmdb
        .or(imdb)
        .ok_or("Choose a title with a TMDB or IMDb ID.")?;
    Ok((id.into(), imdb.map(str::to_owned)))
}

fn configured<'a>(plugins: &'a Plugins, id: &str) -> Result<(&'a Repository, &'a Scraper)> {
    if !plugins.enabled {
        return Err(DISABLED.into());
    }
    let pair = plugins
        .repositories
        .iter()
        .filter(|r| r.enabled)
        .find_map(|r| {
            r.scrapers
                .iter()
                .find(|s| s.id == id && s.enabled && s.installed())
                .map(|s| (r, s))
        })
        .ok_or(DISABLED)?;
    if digest(pair.1.code.0.as_bytes()) != pair.1.digest {
        return Err("The saved scraper changed. Review this repository again.".into());
    }
    Ok(pair)
}

fn build(
    p: &Profile,
    primary: Option<&Profile>,
    plugins: &Plugins,
    id: &str,
    selection: Option<(&Title, &Episode, &str)>,
) -> Result<Invocation> {
    let (r, s) = configured(plugins, id)?;
    let (args, settings, language) = if let Some((title, episode, language)) = selection {
        if !s.supports(&title.kind) {
            return Err("This plugin does not support the title type.".into());
        }
        if !title.episodes.is_empty()
            && !title.episodes.iter().any(|e| {
                e.id == episode.id && e.season == episode.season && e.number == episode.number
            })
        {
            return Err("Choose an episode of this title.".into());
        }
        let language = language.trim();
        if language.len() > 48
            || !language
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        {
            return Err("Choose a supported language code.".into());
        }
        let (tmdb, imdb) = ids(title, episode)?;
        let media = kind(&title.kind);
        let series = episode.number > 0 && media != "movie";
        let args = json!({"tmdbId":tmdb,"imdbId":imdb,"mediaType":media,
            "season":series.then_some(episode.season),"episode":series.then_some(episode.number),"language":language});
        (
            args,
            form::validate(&s.schema, &s.settings)?,
            language.into(),
        )
    } else {
        if !s.has_settings {
            return Err("This scraper has no settings.".into());
        }
        (json!({}), json!({}), String::new())
    };
    let network = selection.is_some() && r.network && s.network;
    let origin = primary
        .and_then(|p| p.plugins.scraper(id))
        .unwrap_or(s)
        .origin
        .clone();
    Ok(Invocation {
        input_digest: input_digest(&args, &settings, &language),
        code: s.code.0.clone(),
        args,
        settings,
        language,
        network,
        scraper_id: id.into(),
        name: s.name.clone(),
        repository_name: r.name.clone(),
        scope: Scope::capture(p)?,
        owner: primary.map(Scope::capture).transpose()?,
        repository_id: r.id.clone(),
        layout: selection.is_none(),
        grouped: plugins.group_by_repository,
        original_network: network,
        original_id: id.into(),
        original_digest: s.digest.clone(),
        origin,
    })
}

pub fn prepare(
    p: &Profile,
    id: &str,
    title: &Title,
    episode: &Episode,
    language: &str,
) -> Result<Invocation> {
    check_local(p)?;
    build(p, None, &p.plugins, id, Some((title, episode, language)))
}
pub fn prepare_data(
    d: &Data,
    id: &str,
    title: &Title,
    episode: &Episode,
    language: &str,
) -> Result<Invocation> {
    if d.active().inherited_plugins && d.active_slot != 1 {
        build(
            d.active(),
            access::owner(d),
            &effective(d),
            id,
            Some((title, episode, language)),
        )
    } else {
        prepare(d.active(), id, title, episode, language)
    }
}
pub fn layout(p: &Profile, id: &str) -> Result<Invocation> {
    check_local(p)?;
    build(p, None, &p.plugins, id, None)
}
pub fn layout_data(d: &Data, id: &str) -> Result<Invocation> {
    if d.active().inherited_plugins && d.active_slot != 1 {
        build(d.active(), access::owner(d), &effective(d), id, None)
    } else {
        layout(d.active(), id)
    }
}

impl Invocation {
    fn verify(&self, plugins: &Plugins) -> Result<()> {
        let (r, s) = configured(plugins, &self.original_id)?;
        if !Arc::ptr_eq(&s.code.0, &self.code)
            || s.digest != self.original_digest
            || r.id != self.repository_id
            || self.original_network != (!self.layout && r.network && s.network)
            || self.input_digest != input_digest(&self.args, &self.settings, &self.language)
            || self.network != self.original_network
            || self.scraper_id != self.original_id
            || plugins.group_by_repository != self.grouped
            || !self.layout && self.settings != s.settings
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    pub fn check(&self, p: &Profile) -> Result<()> {
        check_local(p)?;
        self.scope.check(p)?;
        if self.owner.is_some() {
            return Err(STALE.into());
        }
        self.verify(&p.plugins)
    }
    pub fn check_data(&self, d: &Data) -> Result<()> {
        self.scope.check(d.active())?;
        match (&self.owner, access::owner(d)) {
            (None, None) => self.check(d.active()),
            (Some(previous), Some(current)) => {
                previous.check(current)?;
                self.verify(&effective(d))
            }
            _ => Err(STALE.into()),
        }
    }
    pub fn apply_layout(&self, p: &mut Profile, raw: &str) -> Result<()> {
        self.check(p)?;
        if !self.layout {
            return Err(STALE.into());
        }
        access::set_layout(p, &self.scraper_id, form::parse(raw)?)
    }
    pub fn apply_layout_data(&self, d: &mut Data, raw: &str) -> Result<()> {
        self.check_data(d)?;
        if !self.layout {
            return Err(STALE.into());
        }
        access::set_layout_data(d, &self.scraper_id, form::parse(raw)?)
    }
    pub fn sources(&self, p: &Profile, raw: &str) -> Result<Vec<Source>> {
        self.check(p)?;
        self.parse(raw)
    }
    pub fn sources_data(&self, d: &Data, raw: &str) -> Result<Vec<Source>> {
        self.check_data(d)?;
        self.parse(raw)
    }
    fn parse(&self, raw: &str) -> Result<Vec<Source>> {
        self.project(raw, |_, source| source)
    }
    // Tests and playback must apply the same source eligibility, limits and
    // deduplication. A test projects just a fixed display label on its worker.
    pub(super) fn project<T>(
        &self,
        raw: &str,
        mut keep: impl FnMut(&Value, Source) -> T,
    ) -> Result<Vec<T>> {
        if self.layout {
            return Err(STALE.into());
        }
        if raw.len() > 1024 * 1024 {
            return Err(LIMIT.into());
        }
        let values: Vec<Value> = serde_json::from_str(raw).map_err(|_| BAD_RESULT)?;
        if values.len() > 300 {
            return Err(LIMIT.into());
        }
        if !values.is_empty() && !self.network {
            return Err("Allow network access for this repository and scraper first.".into());
        }
        let mut rows = Vec::new();
        let mut seen = BTreeSet::new();
        for v in &values {
            let Some(row) = self.row(v) else { continue };
            if seen.insert(row.uri.clone()) {
                rows.push(keep(v, row))
            }
        }
        if !values.is_empty() && rows.is_empty() {
            return Err(BAD_RESULT.into());
        }
        Ok(rows)
    }
    fn row(&self, v: &Value) -> Option<Source> {
        // The legacy result accepts a direct URL or a nested {url: ...}.
        let raw = v["url"].as_str().or_else(|| v["url"]["url"].as_str())?;
        let url = engine::media(&self.origin, raw)?;
        let mut headers = crate::providers::headers(&v["headers"])?;
        headers.retain(|(k, v)| !k.eq_ignore_ascii_case("range") && !v.trim().is_empty());
        let mut names = BTreeSet::new();
        for (k, _) in &headers {
            let key = k.to_ascii_lowercase();
            if key.starts_with("proxy-")
                || matches!(key.as_str(), "keep-alive" | "upgrade" | "trailer" | "te")
                || matches!(
                    key.as_str(),
                    "cookie" | "cookie2" | "authorization" | "x-api-key" | "x-auth-token"
                )
                || url.origin().ascii_serialization() != self.origin
                || !names.insert(key)
            {
                return None;
            }
        }
        let visible = |key: &str| safe_label(&v[key]);
        let name = ["name", "title"]
            .iter()
            .map(|s| visible(s))
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.clone());
        let mut detail = Vec::new();
        if self.grouped {
            detail.push(self.name.clone())
        }
        detail.extend(
            ["quality", "size", "language"]
                .iter()
                .map(|s| visible(s))
                .filter(|s| !s.is_empty()),
        );
        let mut source = Source {
            // Grouping changes presentation only. The source still belongs
            // to this reviewed scraper when evaluating automatic playback.
            plugin_id: self.scraper_id.clone(),
            info_hash: v["infoHash"]
                .as_str()
                .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()))
                .unwrap_or("")
                .to_ascii_lowercase(),
            group: safe_label(&v["behaviorHints"]["bingeGroup"]),
            provider: if self.grouped {
                self.repository_id.clone()
            } else {
                self.scraper_id.clone()
            },
            name,
            detail: detail.join(" • "),
            uri: url.to_string(),
            headers,
            ..Default::default()
        };
        if let Some(file) = url.path_segments().and_then(|mut x| x.next_back())
            && file.contains('.')
            && file.len() <= 260
        {
            source.filename = file.into()
        }
        for sub in v["subtitles"].as_array().into_iter().flatten().take(20) {
            if !sub["headers"].is_null()
                && !sub["headers"].as_object().is_some_and(|o| o.is_empty())
            {
                continue;
            }
            if !crate::subtitles::matches_release(&source, sub) {
                continue;
            }
            let Some(uri) = sub["url"]
                .as_str()
                .and_then(|raw| engine::media(&self.origin, raw))
            else {
                continue;
            };
            let lang = safe_label(&sub["language"]);
            source.remote.push(crate::subtitles::Caption {
                uri: uri.to_string(),
                name: safe_label(&sub["name"]),
                lang: if lang.is_empty() {
                    "Unknown".into()
                } else {
                    lang
                },
            });
        }
        Some(source)
    }
}
fn safe_label(v: &Value) -> String {
    let Some(raw) = v
        .as_str()
        .filter(|s| !s.contains("[object") && !s.contains("://"))
    else {
        return String::new();
    };
    raw.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(180)
        .collect::<String>()
        .trim()
        .into()
}
