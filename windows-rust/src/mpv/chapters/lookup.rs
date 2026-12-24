//! Resolve explicit metadata before parsing episode suffixes. Only normalized
//! identifiers leave the process. Unknown video IDs are never used as URLs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Ids {
    pub imdb: Option<String>,
    pub tmdb: Option<u32>,
    pub mal: Option<u32>,
    pub kitsu: Option<u32>,
    pub anilist: Option<u32>,
}

pub(super) fn imdb(id: &str) -> Option<String> {
    let id = id.trim().to_ascii_lowercase();
    let value = id.strip_prefix("tt")?;
    ((1..=18).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_digit())).then_some(id)
}
pub(super) fn number(s: &str) -> Option<u32> {
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse::<u32>().ok())
        .flatten()
}
impl Ids {
    fn add(&mut self, id: &str) {
        let mut parts = id.trim().split(':');
        let Some(prefix) = parts.next() else { return };
        if let Some(s) = imdb(prefix) {
            self.imdb.get_or_insert(s);
        } else if let Some(n) = parts.next().and_then(number).filter(|n| *n > 0) {
            let field = match prefix.to_ascii_lowercase().as_str() {
                "tmdb" => &mut self.tmdb,
                "mal" => &mut self.mal,
                "kitsu" => &mut self.kitsu,
                "anilist" => &mut self.anilist,
                _ => return,
            };
            field.get_or_insert(n);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    pub(super) ids: Ids,
    pub(super) season: Option<u32>,
    pub(super) episode: Option<u32>,
    pub(super) anime: Option<(&'static str, u32)>,
}
impl Lookup {
    /// Explicit episode submission follows the desktop video-ID then
    /// parent-ID rule. Never infer the coordinates from an unrelated
    /// suffix, a mapped provider result or a source address.
    pub fn submission(content_id: &str, video_id: &str, season: u32, episode: u32) -> Option<Self> {
        if episode == 0 {
            return None;
        }
        let id = imdb(video_id.split(':').next()?).or_else(|| imdb(content_id))?;
        Self::new(&id, &id, Some(season), Some(episode), false)
    }

    pub fn new(
        content_id: &str,
        video_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
        movie: bool,
    ) -> Option<Self> {
        let mut ids = Ids::default();
        if movie {
            ids.add(content_id);
            ids.add(video_id);
            return (ids.imdb.is_some()
                || ids.tmdb.is_some()
                || ids.mal.is_some()
                || ids.kitsu.is_some())
            .then_some(Self {
                ids,
                season: None,
                episode: None,
                anime: None,
            });
        }
        let mut parts = video_id.trim().split(':');
        let prefix = parts.next()?;
        ids.add(video_id);
        let (season, episode, anime) = if let Some(id) = imdb(prefix) {
            ids.imdb = Some(id);
            let s = parts.next().and_then(number);
            let e = parts.next().and_then(number);
            (Some(season.or(s)?), episode.or(e)?, None)
        } else {
            let id = number(parts.next()?).filter(|n| *n > 0)?;
            let source = match prefix.to_ascii_lowercase().as_str() {
                "mal" => "mal",
                "kitsu" => "kitsu",
                _ => return None,
            };
            ids.add(content_id);
            (
                season,
                episode.or_else(|| parts.next_back().and_then(number))?,
                Some((source, id)),
            )
        };
        if episode == 0 {
            return None;
        }
        Some(Self {
            ids,
            season,
            episode: Some(episode),
            anime,
        })
    }
    pub fn with_external(mut self, aliases: &[String]) -> Self {
        for alias in aliases.iter().take(32) {
            self.ids.add(alias)
        }
        self
    }
    /// Only an explicit IMDb episode can be submitted. Mapping is read-only.
    pub fn imdb_episode(&self) -> Option<(&str, u32, u32)> {
        Some((self.ids.imdb.as_deref()?, self.season?, self.episode?))
    }
}
