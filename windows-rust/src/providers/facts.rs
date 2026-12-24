use super::*;

pub(super) fn trailer(m: &V, addon: Option<&Addon>) -> Option<String> {
    let mut best = None;
    for video in array(&m["trailers"])
        .iter()
        .chain(array(&m["trailerStreams"]))
        .take(64)
    {
        let kind = text(&video["type"]);
        if !kind.is_empty()
            && !kind.eq_ignore_ascii_case("trailer")
            && !kind.eq_ignore_ascii_case("teaser")
        {
            continue;
        }
        let site = text(&video["site"]);
        let id = ["key", "source", "ytId", "ytid"]
            .iter()
            .map(|k| text(&video[*k]))
            .find(|id| {
                id.len() == 11
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            });
        let url = if let Some(id) = id
            && (site.is_empty() || site.eq_ignore_ascii_case("YouTube"))
        {
            format!("https://www.youtube.com/watch?v={id}")
        } else if let Some(a) = addon {
            asset(a, text(&video["url"]))
        } else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        let score = (
            !kind.eq_ignore_ascii_case("teaser"),
            video["official"] == true,
        );
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url))
        }
    }
    best.map(|(_, url)| url)
}

fn portrait(addon: Option<&Addon>, raw: &str) -> String {
    if let Some(a) = addon {
        return asset(a, raw);
    }
    // Public starter metadata cannot choose an arbitrary image host.
    let Ok(url) = net::endpoint(raw) else {
        return String::new();
    };
    if url.scheme() == "https"
        && url.port().is_none()
        && url.query().is_none()
        && matches!(
            url.host_str(),
            Some("image.tmdb.org" | "images.metahub.space" | "m.media-amazon.com")
        )
    {
        url.to_string()
    } else {
        String::new()
    }
}

pub(crate) fn detail_fields(t: &mut Title, m: &V, addon: Option<&Addon>) {
    let extra = &m["app_extras"];
    t.detail_version = Some(1);
    t.certification = [
        &m["ageRating"],
        &extra["certificationLocal"],
        &extra["certification"],
        &m["certification"],
    ]
    .into_iter()
    .map(|v| visible(v, 32))
    .find(|v| !v.is_empty())
    .unwrap_or_default();
    t.country = names(&m["country"])
        .into_iter()
        .take(5)
        .collect::<Vec<_>>()
        .join(", ");
    t.trailer = trailer(m, addon).unwrap_or_default();
    let mut cast = names(&extra["cast"]);
    cast.append(&mut t.cast);
    t.director.extend(names(&extra["directors"]));
    for link in array(&m["links"]).iter().take(200) {
        match text(&link["category"]).to_ascii_lowercase().as_str() {
            "cast" | "actor" | "actors" => cast.push(visible(&link["name"], 100)),
            "director" | "directors" => t.director.push(visible(&link["name"], 100)),
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    t.director
        .retain(|s| !s.is_empty() && seen.insert(s.to_lowercase()));
    t.director.truncate(12);
    let mut people = BTreeMap::new();
    for name in cast.into_iter().filter(|s| !s.is_empty()) {
        if let std::collections::btree_map::Entry::Vacant(entry) = people.entry(name.to_lowercase())
        {
            entry.insert(t.cast.len());
            t.cast.push(name);
            if t.cast.len() == 32 {
                break;
            }
        }
    }
    for actor in array(&extra["cast"])
        .iter()
        .chain(array(&m["cast"]))
        .take(160)
    {
        let Some(&index) = people.get(&visible(&actor["name"], 100).to_lowercase()) else {
            continue;
        };
        let name = &t.cast[index];
        let role = visible(&actor["character"], 100);
        if !role.is_empty() {
            t.cast_roles.entry(name.clone()).or_insert(role);
        }
        let url = portrait(addon, text(&actor["photo"]));
        if !url.is_empty() {
            t.cast_photos.entry(name.clone()).or_insert(url);
        }
    }
}

/// Only compare titles already held by the active viewer. The caller applies
/// visibility preferences and labels this separately from provider suggestions.
pub fn related_titles<'a>(p: &'a Profile, t: &Title) -> Vec<&'a Title> {
    if p.needs_pin() || !matches!(t.kind.as_str(), "movie" | "series") {
        return vec![];
    }
    let overlaps = |a: &[String], b: &[String]| {
        a.iter()
            .take(12)
            .filter(|s| b.iter().take(12).any(|v| v.eq_ignore_ascii_case(s)))
            .count()
    };
    let mut top = Vec::new();
    for other in &p.titles {
        if other.kind != t.kind
            || other.poster.is_empty()
            || p.hidden.contains(&other.id)
            || other.id == t.id
            || other.external_ids.contains(&t.id)
            || t.external_ids.contains(&other.id)
            || other
                .external_ids
                .iter()
                .any(|id| t.external_ids.contains(id))
        {
            continue;
        }
        let score = overlaps(&t.genres, &other.genres) * 3
            + overlaps(&t.director, &other.director) * 5
            + overlaps(&t.cast, &other.cast);
        if score == 0 {
            continue;
        }
        let index = top.partition_point(|(s, _)| *s >= score);
        if index < 24 {
            top.insert(index, (score, other));
            top.truncate(24)
        }
    }
    top.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn addon_merges_cast_links_and_extra_credits_without_replacing_movie_identity() {
        let a = Addon {
            manifest: "https://example.org/manifest.json".into(),
            ..Default::default()
        };
        let meta = json!({"id":"tt1234567","name":"Film","type":"movie","country":"Canada, France",
            "cast":["a. actor","Third"],"links":[{"category":"actor","name":"Other"},{"category":"director","name":"Director"}],
            "app_extras":{"cast":[{"name":"A. Actor","character":"Scout","photo":"https://example.org/a.jpg"}],
            "certificationLocal":"12","certification":"PG"},
            "trailers":[{"source":"malformed/id"},{"source":"abcdefghijk","type":"Trailer"}]});
        let mut t = parse_title(&a, &meta, "movie", true).unwrap();
        assert_eq!(t.cast, ["A. Actor", "Third", "Other"]);
        assert_eq!(t.director, ["Director"]);
        assert_eq!(t.cast_photos["A. Actor"], "https://example.org/a.jpg");
        assert_eq!(t.cast_roles["A. Actor"], "Scout");
        assert_eq!(t.trailer, "https://www.youtube.com/watch?v=abcdefghijk");
        assert_eq!(t.country, "Canada, France");
        assert_eq!(t.certification, "12");
        assert_eq!(t.episodes[0].id, "tt1234567");
        assert!(!t.needs_metadata());
        t.detail_version = None;
        assert!(t.needs_metadata());
    }

    #[test]
    fn related_ranks_overlap_but_excludes_hidden_aliases_and_other_viewers() {
        let movie = |id: &str| Title {
            id: id.into(),
            kind: "movie".into(),
            poster: "poster".into(),
            genres: vec!["Adventure".into()],
            ..Default::default()
        };
        let mut t = movie("tt1");
        t.external_ids.push("tmdb:1".into());
        t.cast.push("Actor".into());
        let mut better = movie("tt3");
        better.cast = t.cast.clone();
        let mut p = Profile::new(1, "Viewer");
        p.titles = vec![
            movie("tt2"),
            t.clone(),
            movie("tmdb:1"),
            better,
            movie("tt4"),
        ];
        p.hidden.insert("tt4".into());
        assert_eq!(
            related_titles(&p, &t)
                .iter()
                .map(|v| v.id.as_str())
                .collect::<Vec<_>>(),
            ["tt3", "tt2"]
        );
        p.locked = true;
        assert!(related_titles(&p, &t).is_empty());
        assert!(related_titles(&Profile::new(2, "Other"), &t).is_empty());
    }
}
