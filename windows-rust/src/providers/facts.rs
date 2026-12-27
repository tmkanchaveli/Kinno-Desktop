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
    // Credits outlive this request. Never persist signed image queries.
    if raw.is_empty() || raw.contains('?') {
        return String::new();
    }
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

fn actor_photo(actor: &V, addon: Option<&Addon>) -> String {
    let photo = portrait(addon, text(&actor["photo"]));
    if !photo.is_empty() {
        return photo;
    }
    let path = text(&actor["profile_path"]);
    if path.starts_with('/')
        && (3..=240).contains(&path.len())
        && !path.contains("..")
        && path
            .bytes()
            .skip(1)
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return portrait(addon, &format!("https://image.tmdb.org/t/p/w185{path}"));
    }
    portrait(addon, path)
}

fn credit_names(value: &V) -> Vec<String> {
    if value.is_object() {
        vec![visible(&value["name"], 100)]
    } else {
        names(value)
    }
}

fn dedup_credits(people: &mut Vec<String>, limit: usize) {
    let mut seen = BTreeSet::new();
    people.retain(|name| !name.is_empty() && seen.insert(name.to_lowercase()));
    people.truncate(limit);
}

pub(crate) fn detail_fields(t: &mut Title, m: &V, addon: Option<&Addon>) {
    let extra = &m["app_extras"];
    t.detail_version = Some(crate::model::DETAIL_VERSION);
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
    let crew = |keys: &[&str]| {
        [m, extra]
            .into_iter()
            .flat_map(|source| keys.iter().flat_map(move |key| credit_names(&source[*key])))
            .collect::<Vec<_>>()
    };
    t.director = crew(&["director", "directors"]);
    t.writer = crew(&["writer", "writers", "screenplay"]);
    t.creator = crew(&["creator", "creators", "created_by"]);
    let cast = [&extra["cast"], &m["cast"], &m["credits"]["cast"]];
    t.cast = cast.into_iter().flat_map(credit_names).collect();
    for link in array(&m["links"]).iter().take(200) {
        match text(&link["category"]).to_ascii_lowercase().as_str() {
            "cast" | "actor" | "actors" => t.cast.push(visible(&link["name"], 100)),
            "director" | "directors" => t.director.push(visible(&link["name"], 100)),
            "writer" | "writers" | "screenplay" => t.writer.push(visible(&link["name"], 100)),
            "creator" | "creators" => t.creator.push(visible(&link["name"], 100)),
            _ => {}
        }
    }
    for person in array(&m["credits"]["crew"]).iter().take(200) {
        match text(&person["job"]).to_ascii_lowercase().as_str() {
            "director" => t.director.push(visible(&person["name"], 100)),
            "writer" | "screenplay" | "story" => t.writer.push(visible(&person["name"], 100)),
            _ => {}
        }
    }
    for names in [&mut t.director, &mut t.writer, &mut t.creator] {
        dedup_credits(names, 12);
    }
    dedup_credits(&mut t.cast, 32);
    // The starter catalog reparses its sanitized card with stricter image
    // origins. Never inherit a portrait from that first, less restrictive pass.
    t.cast_roles.clear();
    t.cast_photos.clear();
    let people: BTreeMap<_, _> = t.cast.iter().map(|s| (s.to_lowercase(), s)).collect();
    for actor in cast.into_iter().flat_map(|v| {
        v.as_array()
            .map_or_else(|| std::slice::from_ref(v), Vec::as_slice)
            .iter()
            .take(80)
    }) {
        let Some(&name) = people.get(&visible(&actor["name"], 100).to_lowercase()) else {
            continue;
        };
        if let Some(role) = ["character", "role"]
            .iter()
            .map(|key| visible(&actor[*key], 100))
            .find(|s| !s.is_empty())
        {
            t.cast_roles.entry(name.clone()).or_insert(role);
        }
        let url = actor_photo(actor, addon);
        if !url.is_empty() {
            t.cast_photos.entry(name.clone()).or_insert(url);
        }
    }
}

/// Full add-on refreshes can still send names alone. Match the refreshed
/// billing by name, never by position, and prefer any new role or portrait.
pub(super) fn preserve_credits(new: &mut Title, old: &Title) {
    if new.director.is_empty() {
        new.director.clone_from(&old.director);
    }
    if new.writer.is_empty() {
        new.writer.clone_from(&old.writer);
    }
    if new.creator.is_empty() {
        new.creator.clone_from(&old.creator);
    }
    if new.cast.is_empty() {
        new.cast.clone_from(&old.cast);
    }
    if old.cast_roles.is_empty() && old.cast_photos.is_empty() {
        return;
    }
    let people: BTreeMap<_, _> = old.cast.iter().map(|s| (s.to_lowercase(), s)).collect();
    for name in &new.cast {
        let Some(&prior) = people.get(&name.to_lowercase()) else {
            continue;
        };
        if let Some(role) = old.cast_roles.get(prior) {
            new.cast_roles
                .entry(name.clone())
                .or_insert_with(|| role.clone());
        }
        if let Some(url) = old.cast_photos.get(prior)
            && net::endpoint(url).is_ok_and(|u| u.query().is_none())
            && (new.provider != "starter" || !portrait(None, url).is_empty())
        {
            new.cast_photos
                .entry(name.clone())
                .or_insert_with(|| url.clone());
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
    fn mixed_provider_credits_keep_billing_and_only_use_actor_portraits() {
        let meta = json!({"id":"tt1","name":"Film",
            "director":{"name":"Sam"},"directors":["sam","Alex"],
            "writer":"A, B","writers":[{"name":"C"}],"created_by":[{"name":"Max"}],
            "cast":["Lee",{"name":"Jamie","role":"Lead"},{"name":"Taylor","photo":"https://example.org/p.jpg?key=value"}],
            "app_extras":{"writers":[{"name":"b"},"D"],"creators":["MAX","Erin"],
                "cast":[{"name":"JAMIE","photo":"https://example.org/j.jpg"}]},
            "links":[{"category":"screenplay","name":"E"},{"category":"writer","name":"https://example.org/path"}],
            "credits":{"cast":[{"name":"Lee","profile_path":"/l.jpg","character":"Guide"}],
                "crew":[{"name":"Taylor","job":"Artist","profile_path":"/artist.jpg"},
                    {"name":"F","job":"Writer"}]}});
        let mut t = parse_title(&Addon::default(), &meta, "movie", true).unwrap();
        assert_eq!(t.director, ["Sam", "Alex"]);
        assert_eq!(t.writer, ["A", "B", "C", "D", "E", "F"]);
        assert_eq!(t.creator, ["Max", "Erin"]);
        assert_eq!(t.cast, ["JAMIE", "Lee", "Taylor"]);
        assert_eq!(t.cast_roles["JAMIE"], "Lead");
        assert_eq!(t.cast_roles["Lee"], "Guide");
        assert_eq!(t.cast_photos["JAMIE"], "https://example.org/j.jpg");
        assert_eq!(
            t.cast_photos["Lee"],
            "https://image.tmdb.org/t/p/w185/l.jpg"
        );
        assert!(!t.cast_photos.contains_key("Taylor"));
        detail_fields(&mut t, &meta, None);
        assert_eq!(t.cast_photos.len(), 1);
        assert!(t.cast_photos.contains_key("Lee"));
    }

    #[test]
    fn refresh_matches_portraits_by_name_and_preserves_missing_crew_only() {
        let parse = |meta: V| parse_title(&Addon::default(), &meta, "movie", true).unwrap();
        let mut p = Profile::new(1, "Viewer");
        update_title(
            &mut p,
            parse(json!({"id":"tt1","name":"Film",
            "director":"Old","writers":["Writer"],"creator":{"name":"Creator"},
            "cast":[{"name":"Alex","character":"Lead","photo":"https://example.org/a.jpg"},
                {"name":"Ben","character":"Second","photo":"https://example.org/b.jpg"},
                {"name":"Cory","character":"Third","photo":"https://example.org/c.jpg"}]})),
        );
        update_title(
            &mut p,
            parse(json!({"id":"tt1","name":"Film","director":"New",
            "cast":[{"name":"Ben","photo":"https://example.org/new.jpg"},"Other",
                {"name":"ALEX","role":"Guide"}]})),
        );
        let t = &p.titles[0];
        assert_eq!(t.cast, ["Ben", "Other", "ALEX"]);
        assert_eq!(t.cast_roles.len(), 2);
        assert_eq!(t.cast_photos.len(), 2);
        assert_eq!(t.cast_roles["Ben"], "Second");
        assert_eq!(t.cast_roles["ALEX"], "Guide");
        assert_eq!(t.cast_photos["Ben"], "https://example.org/new.jpg");
        assert_eq!(t.cast_photos["ALEX"], "https://example.org/a.jpg");
        assert_eq!(t.director, ["New"]);
        assert_eq!(t.writer, ["Writer"]);
        assert_eq!(t.creator, ["Creator"]);
    }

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
