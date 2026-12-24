//! Legacy collection editor values. Every outgoing parameter comes from this
//! closed table. Extra JSON remains in the saved source and is never forwarded.
use super::*;

type Choices = &'static [(&'static str, &'static str)];
pub const FILTERS: Choices = &[
    ("withGenres", "Genres"),
    ("withoutGenres", "Exclude genres"),
    ("releaseDateGte", "Released from"),
    ("releaseDateLte", "Released through"),
    ("voteAverageGte", "Minimum score"),
    ("voteAverageLte", "Maximum score"),
    ("voteCountGte", "Minimum votes"),
    ("withOriginalLanguage", "Original language"),
    ("withOriginCountry", "Country of origin"),
    ("withKeywords", "Keywords"),
    ("withoutKeywords", "Exclude keywords"),
    ("withCompanies", "Production companies"),
    ("withoutCompanies", "Exclude companies"),
    ("withNetworks", "Networks"),
    ("year", "Year"),
    ("watchRegion", "Watch region"),
    ("withWatchProviders", "Watch providers"),
    ("withoutWatchProviders", "Exclude providers"),
];
pub(super) const COMPANIES: Choices = &[
    ("420", "Marvel Studios"),
    ("2", "Walt Disney Pictures"),
    ("3", "Pixar"),
    ("1", "Lucasfilm"),
    ("174", "Warner Bros."),
];
pub(super) const NETWORKS: Choices = &[
    ("213", "Netflix"),
    ("49", "HBO"),
    ("2739", "Disney+"),
    ("1024", "Prime Video"),
    ("453", "Hulu"),
    ("2552", "Apple TV+"),
];

/// Tuples are (saved value, display label), never a translated wire value.
pub fn choices(key: &str, series: bool) -> Choices {
    match key {
        "sortBy" if series => &[
            ("popularity.desc", "Popular"),
            ("vote_average.desc", "Top rated"),
            ("vote_count.desc", "Most votes"),
            ("first_air_date.desc", "Newest"),
        ],
        "sortBy" => &[
            ("popularity.desc", "Popular"),
            ("vote_average.desc", "Top rated"),
            ("vote_count.desc", "Most votes"),
            ("primary_release_date.desc", "Newest"),
        ],
        "withGenres" | "withoutGenres" if series => &[
            ("18", "Drama"),
            ("35", "Comedy"),
            ("16", "Animation"),
            ("80", "Crime"),
            ("10765", "Sci-Fi & Fantasy"),
            ("10764", "Reality"),
        ],
        "withGenres" | "withoutGenres" => &[
            ("28", "Action"),
            ("12", "Adventure"),
            ("16", "Animation"),
            ("35", "Comedy"),
            ("27", "Horror"),
            ("878", "Science fiction"),
        ],
        "withOriginalLanguage" => &[
            ("en", "English"),
            ("ko", "Korean"),
            ("ja", "Japanese"),
            ("hi", "Hindi"),
            ("es", "Spanish"),
        ],
        "withOriginCountry" => &[
            ("US", "United States"),
            ("KR", "South Korea"),
            ("JP", "Japan"),
            ("IN", "India"),
            ("GB", "United Kingdom"),
        ],
        "withKeywords" | "withoutKeywords" => &[
            ("9715", "Superhero"),
            ("818", "Based on a novel"),
            ("4379", "Time travel"),
            ("9882", "Space"),
        ],
        "withCompanies" | "withoutCompanies" => COMPANIES,
        "withNetworks" => &NETWORKS[..5],
        "watchRegion" => &[
            ("US", "United States"),
            ("GB", "United Kingdom"),
            ("CA", "Canada"),
            ("AU", "Australia"),
            ("DE", "Germany"),
        ],
        "withWatchProviders" | "withoutWatchProviders" => &[
            ("8", "Netflix"),
            ("119", "Prime Video"),
            ("337", "Disney+"),
            ("350", "Apple TV+"),
            ("15", "Hulu"),
        ],
        _ => &[],
    }
}

const IDS: &str = "Use positive TMDB IDs separated with a comma or a vertical bar.";
const DATE: &str = "Use a valid date in YYYY-MM-DD format.";
const SCORE: &str = "Use a rating from 0 to 10.";
const CODE: &str = "Use a two-letter language or country code.";

fn ids(raw: &str) -> Result<String> {
    let mut value = String::new();
    for (index, part) in raw.split_inclusive([',', '|']).enumerate() {
        if index >= 64 {
            return Err(IDS.into());
        }
        let sep = part.ends_with([',', '|']);
        let n = if sep { &part[..part.len() - 1] } else { part };
        value.push_str(&positive(n.trim()).ok_or(IDS)?.to_string());
        if sep {
            value.push(part.as_bytes()[part.len() - 1] as char)
        }
    }
    if value.is_empty() || value.ends_with([',', '|']) {
        return Err(IDS.into());
    }
    Ok(value)
}
fn value(key: &str, v: &V) -> Result<V> {
    let raw = match v {
        V::String(s) => s.trim().to_owned(),
        V::Number(n)
            if matches!(
                key,
                "year" | "voteCountGte" | "voteAverageGte" | "voteAverageLte"
            ) =>
        {
            n.to_string()
        }
        _ => return Err(FILTER.into()),
    };
    if raw.len() > 1024 {
        return Err(FILTER.into());
    }
    let numeric = || !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit());
    match key {
        "year" => numeric()
            .then(|| raw.parse::<u16>().ok())
            .flatten()
            .filter(|y| (1000..=9999).contains(y))
            .map(V::from)
            .ok_or_else(|| "Use a four-digit year.".into()),
        "voteCountGte" => numeric()
            .then(|| raw.parse::<i32>().ok())
            .flatten()
            .map(V::from)
            .ok_or_else(|| "Use zero or a positive vote count.".into()),
        "voteAverageGte" | "voteAverageLte" => {
            if !raw.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return Err(SCORE.into());
            }
            let n = raw
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..=10.0).contains(n))
                .ok_or(SCORE)?;
            Ok(json!(n))
        }
        "releaseDateGte" | "releaseDateLte" if date(&raw).is_empty() => Err(DATE.into()),
        "releaseDateGte" | "releaseDateLte" => Ok(raw.into()),
        "withOriginalLanguage" | "withOriginCountry" | "watchRegion" => {
            if raw.len() != 2 || !raw.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(CODE.into());
            }
            Ok(if key == "withOriginalLanguage" {
                raw.to_ascii_lowercase()
            } else {
                raw.to_ascii_uppercase()
            }
            .into())
        }
        "withGenres"
        | "withoutGenres"
        | "withKeywords"
        | "withoutKeywords"
        | "withCompanies"
        | "withoutCompanies"
        | "withNetworks"
        | "withWatchProviders"
        | "withoutWatchProviders" => Ok(ids(&raw)?.into()),
        _ => Err(FILTER.into()),
    }
}

pub(super) fn filters(raw: &V) -> Result<V> {
    if !raw.is_null() && !raw.is_object() {
        return Err(FILTER.into());
    }
    let mut map = json!({});
    for &(key, _) in FILTERS {
        let v = &raw[key];
        if v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) {
            continue;
        }
        map[key] = value(key, v)?;
    }
    if matches!((map["voteAverageGte"].as_f64(),map["voteAverageLte"].as_f64()),(Some(a),Some(b)) if a>b)
    {
        return Err("The maximum score must be at least the minimum score.".into());
    }
    if matches!((map["releaseDateGte"].as_str(),map["releaseDateLte"].as_str()),(Some(a),Some(b)) if a>b)
    {
        return Err("The end date must be on or after the start date.".into());
    }
    Ok(map)
}

/// Update a draft without rewriting imported values in unrelated fields.
pub fn set_filter(source: &mut V, key: &str, input: &str) -> Result<()> {
    if !source.is_object() || !FILTERS.iter().any(|(k, _)| *k == key) {
        return Err(FILTER.into());
    }
    let mut next = source["filters"].clone();
    if next.is_null() {
        next = json!({})
    }
    let map = next.as_object_mut().ok_or(FILTER)?;
    if input.trim().is_empty() {
        map.remove(key);
    } else {
        map.insert(key.into(), value(key, &V::from(input))?);
    }
    filters(&next)?;
    source["filters"] = next;
    Ok(())
}

pub(super) fn discover_params(spec: &Spec) -> Vec<(&'static str, String)> {
    let mut out = vec![("sort_by", spec.sort.into())];
    let raw = &spec.filters;
    let mut add = |k: &'static str, field: &str| {
        let v = &raw[field];
        if let Some(s) = v.as_str() {
            out.push((k, s.into()))
        } else if v.is_number() {
            out.push((k, v.to_string()))
        }
    };
    for (key, field) in [
        ("with_genres", "withGenres"),
        ("without_genres", "withoutGenres"),
        ("vote_count.gte", "voteCountGte"),
        ("vote_average.gte", "voteAverageGte"),
        ("vote_average.lte", "voteAverageLte"),
        ("with_original_language", "withOriginalLanguage"),
        ("with_origin_country", "withOriginCountry"),
        ("with_keywords", "withKeywords"),
        ("without_keywords", "withoutKeywords"),
        ("without_companies", "withoutCompanies"),
        ("with_watch_providers", "withWatchProviders"),
        ("without_watch_providers", "withoutWatchProviders"),
    ] {
        add(key, field)
    }
    if spec.kind != Kind::Company {
        add("with_companies", "withCompanies")
    }
    if spec.kind != Kind::Network {
        add("with_networks", "withNetworks")
    }
    if spec.series {
        add("first_air_date_year", "year");
        add("first_air_date.gte", "releaseDateGte");
        add("first_air_date.lte", "releaseDateLte")
    } else {
        add("year", "year");
        add("primary_release_date.gte", "releaseDateGte");
        add("primary_release_date.lte", "releaseDateLte")
    }
    match spec.kind {
        Kind::Company => out.push(("with_companies", spec.id.to_string())),
        Kind::Network => out.push(("with_networks", spec.id.to_string())),
        _ => (),
    }
    if !raw["withWatchProviders"].is_null() || !raw["withoutWatchProviders"].is_null() {
        out.push((
            "watch_region",
            raw["watchRegion"].as_str().unwrap_or("US").into(),
        ));
        if !raw["withWatchProviders"].is_null() {
            out.push((
                "with_watch_monetization_types",
                "flatrate|free|ads|rent|buy".into(),
            ))
        }
    }
    out
}
