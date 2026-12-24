//! TMDB collection sources. Imported data describes a source, never a URL,
//! host or arbitrary query. Profiles opt in with their own TMDB credential.
use super::*;
use crate::providers::Batch;
use serde_json::json;
use std::sync::Weak;
mod catalog;
mod options;
pub use options::{FILTERS, choices, set_filter};

const SOURCE: &str = "Choose a supported TMDB collection source.";
const BAD_ID: &str = "Enter a positive TMDB ID or its matching TMDB link.";
const FILTER: &str = "Check the TMDB filters and try again.";
const STALE: &str = "The viewer or TMDB settings changed. Refresh the folder.";
const MISSING: &str = "TMDB could not find this source.";
const MISSING_KEY: &str = "Add your TMDB key or read token in Settings to use this source.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    List,
    Collection,
    Company,
    Network,
    Discover,
    Person,
    Director,
}
impl Kind {
    pub const ALL: [Kind; 7] = [
        Self::List,
        Self::Collection,
        Self::Company,
        Self::Network,
        Self::Discover,
        Self::Person,
        Self::Director,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Collection => "Collection",
            Self::Company => "Production company",
            Self::Network => "Network",
            Self::Discover => "Discover",
            Self::Person => "Person",
            Self::Director => "Director",
        }
    }
    pub fn wire(self) -> &'static str {
        match self {
            Self::List => "LIST",
            Self::Collection => "COLLECTION",
            Self::Company => "COMPANY",
            Self::Network => "NETWORK",
            Self::Discover => "DISCOVER",
            Self::Person => "PERSON",
            Self::Director => "DIRECTOR",
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.wire().eq_ignore_ascii_case(raw.trim()))
    }
    pub fn supports_both(self) -> bool {
        matches!(
            self,
            Self::Company | Self::Discover | Self::Person | Self::Director
        )
    }
    fn directory(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Collection => "collection",
            Self::Company => "company",
            Self::Network => "network",
            Self::Person | Self::Director => "person",
            Self::Discover => "discover",
        }
    }
    fn series(self, series: bool) -> bool {
        self == Self::Network || self.supports_both() && series
    }
    fn default_sort(self) -> &'static str {
        if matches!(self, Self::List | Self::Collection) {
            "original"
        } else {
            "popularity.desc"
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Summary {
    pub kind: Kind,
    pub id: u32,
    pub title: String,
    pub cover: String,
}
impl Summary {
    pub fn source(&self, series: bool) -> V {
        let mut out = json!({"provider":"tmdb","tmdbSourceType":self.kind.wire(),"title":self.title,
            "mediaType":if self.kind.series(series){"TV"}else{"MOVIE"},"sortBy":self.kind.default_sort()});
        if self.kind != Kind::Discover {
            out["tmdbId"] = self.id.into()
        }
        out
    }
}

pub fn presets() -> Vec<Summary> {
    [
        (Kind::Company, options::COMPANIES),
        (Kind::Network, options::NETWORKS),
    ]
    .into_iter()
    .flat_map(|(kind, rows)| {
        rows.iter().map(move |&(id, title)| Summary {
            kind,
            id: id.parse().expect("preset ID"),
            title: title.into(),
            cover: String::new(),
        })
    })
    .collect()
}
pub fn discover(title: &str, series: bool) -> V {
    let title = if title.trim().is_empty() {
        "Discover"
    } else {
        title.trim()
    };
    Summary {
        kind: Kind::Discover,
        id: 0,
        title: title.into(),
        cover: String::new(),
    }
    .source(series)
}
fn positive(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok().filter(|n| *n > 0).map(|n| n as u32)
}

/// Only extract IDs from the matching TMDB path. Never follow a supplied
/// link or retain its query, attribution or language in the client.
pub fn parse_id(kind: Kind, input: &str) -> Result<u32> {
    if kind == Kind::Discover {
        return Err(BAD_ID.into());
    }
    let raw = input.trim();
    if let Some(v) = positive(raw) {
        return Ok(v);
    }
    if raw.len() > 2048 || raw.contains(['\\', '@']) || raw.chars().any(char::is_control) {
        return Err(BAD_ID.into());
    }
    let link = if raw.starts_with("www.themoviedb.org/") || raw.starts_with("themoviedb.org/") {
        format!("https://{raw}")
    } else if raw.starts_with(&format!("{}/", kind.directory()))
        || raw.starts_with('/')
        || raw.starts_with('?')
    {
        format!("https://www.themoviedb.org/{}", raw.trim_start_matches('/'))
    } else {
        raw.to_owned()
    };
    let url = url::Url::parse(&link).map_err(|_| BAD_ID)?;
    if !matches!(url.scheme(), "https" | "http")
        || !matches!(
            url.host_str(),
            Some("themoviedb.org" | "www.themoviedb.org")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(BAD_ID.into());
    }
    let path = url.path().trim_matches('/');
    let id = match path.split_once('/') {
        Some((dir, item)) if dir.eq_ignore_ascii_case(kind.directory()) && !item.contains('/') => {
            let value = item.split_once('-').map_or(item, |(head, _)| head);
            Some(positive(value).ok_or(BAD_ID)?)
        }
        None if path.is_empty() || path.eq_ignore_ascii_case(kind.directory()) => None,
        _ => return Err(BAD_ID.into()),
    };
    let mut ids = url.query_pairs().filter(|(k, _)| k == "id");
    let other = match ids.next() {
        Some((_, x)) => Some(positive(&x).ok_or(BAD_ID)?),
        None => None,
    };
    if ids.next().is_some() || matches!((id,other),(Some(a),Some(b))if a!=b) {
        return Err(BAD_ID.into());
    }
    id.or(other).ok_or_else(|| BAD_ID.into())
}
struct Spec {
    kind: Kind,
    id: u32,
    series: bool,
    sort: &'static str,
    filters: V,
}
impl Spec {
    fn parse(v: &V) -> Result<Self> {
        if !text(v, "provider").eq_ignore_ascii_case("tmdb") {
            return Err(SOURCE.into());
        }
        // CollectionRepository rejects a missing kind on import. Never
        // silently turn an unavailable or damaged list into broad discovery.
        let kind = Kind::parse(text(v, "tmdbSourceType")).ok_or(SOURCE)?;
        let id = if kind == Kind::Discover {
            0
        } else {
            number(&v["tmdbId"])
                .filter(|&n| n <= i32::MAX as u32)
                .ok_or(BAD_ID)?
        };
        if [&v["mediaType"], &v["sortBy"]]
            .iter()
            .any(|v| !v.is_null() && !v.is_string())
        {
            return Err(SOURCE.into());
        }
        let series = kind.series(match text(v, "mediaType").to_ascii_lowercase().as_str() {
            "tv" | "series" => true,
            "movie" | "" => false,
            _ => return Err(SOURCE.into()),
        });
        let sort = match text(v, "sortBy") {
            "" => kind.default_sort(),
            "original" if matches!(kind, Kind::Company | Kind::Network | Kind::Discover) => {
                "popularity.desc"
            }
            "original" => "original",
            "popularity.desc" => "popularity.desc",
            "vote_average.desc" => "vote_average.desc",
            "vote_count.desc" => "vote_count.desc",
            "primary_release_date.desc" | "first_air_date.desc" => {
                if series {
                    "first_air_date.desc"
                } else {
                    "primary_release_date.desc"
                }
            }
            _ => return Err("Choose a supported TMDB ordering.".into()),
        };
        Ok(Self {
            kind,
            id,
            series,
            sort,
            filters: options::filters(&v["filters"])?,
        })
    }
}

pub fn validate(source: &V) -> Result<()> {
    Spec::parse(source).map(|_| ())
}
/// Stable across title edits, distinct by normalized type, sort and all
/// eighteen filter values. This unscoped ID is for duplicate detection.
pub fn query_id(source: &V) -> Option<String> {
    let spec = Spec::parse(source).ok()?;
    let encoded = json!([
        spec.kind.wire(),
        spec.id,
        spec.series,
        spec.sort,
        spec.filters
    ])
    .to_string();
    Some(format!("tmdb:{:x}", Sha256::digest(encoded.as_bytes())))
}

#[derive(Clone)]
pub struct Client {
    api: super::Client,
    owner: Weak<()>,
    scope: String,
}
impl Client {
    /// Catalog sources are like discovery. They do not depend on the
    /// independent add-on metadata enrichment preference.
    pub fn from_data(d: &Data) -> Result<Self> {
        let p = d.active();
        if p.needs_pin() {
            return Err(STALE.into());
        }
        if !configured(d) {
            return Err(MISSING_KEY.into());
        }
        let mut api = super::Client::from_data(d)?;
        api.lang = locale(&api.lang).ok_or(SOURCE)?;
        let id = &p.identity;
        let scope = json!([
            p.slot,
            id.owner,
            id.server,
            id.remote_id,
            p.account.as_ref().map(|a| (&a.user, &a.base, &a.device)),
            api.service,
            api.lang,
            api.key
        ])
        .to_string();
        Ok(Self {
            api,
            scope: format!("{:x}", Sha256::digest(scope)),
            owner: Arc::downgrade(&p.viewer_lifetime),
        })
    }
    pub fn check_data(&self, d: &Data) -> Result<()> {
        let current = Self::from_data(d).map_err(|_| STALE)?;
        if !self.owner.ptr_eq(&current.owner) || self.scope != current.scope {
            return Err(STALE.into());
        }
        Ok(())
    }
    pub fn query_id(&self, source: &V) -> Option<String> {
        Some(format!("{}:{}", query_id(source)?, self.scope))
    }
}
