//! A signed-in viewer without TMDB or a household handoff can still browse.
//! No session, playback provider, search text or history is used by these requests.
use super::*;
use serde_json::json;

pub(super) fn eligible(d: &Data) -> bool {
    let p = d.active();
    p.admitted
        && !p.needs_pin()
        && p.identity.remote_index.is_some()
        && !p.identity.remote_id.is_empty()
        && p.account.as_ref().is_some_and(|a| p.identity.accepts(a))
        && local_origin().is_ok()
}

pub fn active(d: &Data) -> bool {
    let p = d.active();
    !p.settings.contains_key(OPT_OUT)
        && !p.settings.contains_key(CREDENTIAL)
        && !p.settings.contains_key(crate::storage::discovery::USED)
        && eligible(d)
        && !configured(d)
}

fn origin() -> Result<String> {
    Ok(local_origin()?.unwrap_or_else(|| "https://v3-cinemeta.strem.io".into()))
}

pub(crate) fn artwork(id: &str) -> Result<(String, String)> {
    if !imdb(id) {
        return Err(INVALID.into());
    }
    let root = local_origin()?.unwrap_or_else(|| "https://images.metahub.space".into());
    Ok((
        format!("{root}/poster/small/{id}/img"),
        format!("{root}/background/medium/{id}/img"),
    ))
}

// Only accept metadata. Never pass public streams, playback hints or
// arbitrary URLs through to the player.
fn card(item: &V, kind: &str, full: bool) -> Option<Title> {
    let id = text(item, "id");
    if !imdb(id) || text(item, "type") != kind || item["adult"] == true || item["adult"] == 1 {
        return None;
    }
    let mut data = json!({});
    for k in [
        "name",
        "type",
        "id",
        "description",
        "overview",
        "longDescription",
        "plot",
        "released",
        "releaseInfo",
        "genres",
        "imdbRating",
        "runtime",
        "cast",
        "director",
    ] {
        if let Some(v) = item.get(k) {
            data[k] = v.clone()
        }
    }
    if full && kind == "series" {
        let mut videos = Vec::new();
        for e in list(item, "videos").iter().take(4000) {
            let Some(season) = e["season"].as_u64().filter(|n| *n <= 10000) else {
                continue;
            };
            let Some(n) = number(&e["number"]).or_else(|| number(&e["episode"])) else {
                continue;
            };
            if text(e, "id") != format!("{id}:{season}:{n}") {
                continue;
            }
            let root = local_origin()
                .ok()?
                .unwrap_or_else(|| "https://episodes.metahub.space".into());
            videos.push(
                json!({"id":e["id"],"season":season,"number":n,"title":e["title"],
                "name":e["name"],"overview":e["overview"],"released":e["released"],
                "imdbRating":e["imdbRating"],"rating":e["rating"],"vote_average":e["vote_average"],
                "thumbnail":format!("{root}/{id}/{season}/{n}/w780.jpg")}),
            );
        }
        data["videos"] = V::Array(videos);
    }
    let source = Addon {
        manifest: origin().ok()?,
        ..Default::default()
    };
    let mut title = crate::providers::parse_title(&source, &data, kind, full)?;
    if full {
        crate::providers::detail_fields(&mut title, item, None);
    }
    title.provider = "starter".into();
    (title.poster, title.art) = artwork(&title.id).ok()?;
    Some(title)
}

pub fn details(agent: &ureq::Agent, kind: &str, id: &str) -> Result<Title> {
    if !imdb(id) || !matches!(kind, "series" | "movie") {
        return Err(INVALID.into());
    }
    let url = net::endpoint(&format!("{}/meta/{kind}/{id}.json", origin()?))?;
    let data = net::json(agent, &url)?;
    card(&data["meta"], kind, true)
        .filter(|v| v.id == id)
        .ok_or_else(|| INVALID.into())
}

fn networks(n: usize) -> Result<Page> {
    let (_, network) = NETWORKS.get(n).ok_or(INVALID)?;
    let rows: V = serde_json::from_str(include_str!("../../assets/starter-networks.json"))
        .map_err(|_| INVALID)?;
    let titles=list(&rows,network).iter().filter_map(|row|{
        let mut t=card(&json!({"type":"series","id":row[0],"name":row[1],"releaseInfo":row[2].to_string()}),"series",false)?;
        t.networks.push((*network).into());
        Some(t)
    }).collect();
    Ok(Page {
        titles,
        ..Default::default()
    })
}

fn genres(agent: &ureq::Agent, cancel: &AtomicBool, n: usize, hide: bool) -> Result<Page> {
    let (_, name, _, _) = *GENRES.get(n).ok_or(INVALID)?;
    let genre = if name == "Science Fiction" {
        "Sci-Fi"
    } else {
        name
    };
    let mut groups = vec![];
    let mut seen = BTreeSet::new();
    for kind in ["movie", "series"] {
        tasks::check(cancel)?;
        // Use the fixed catalog origin directly. Keep HTTP redirects disabled.
        let base =
            local_origin()?.unwrap_or_else(|| "https://cinemeta-catalogs.strem.io/top".into());
        let url = net::endpoint(&format!("{base}/catalog/{kind}/top/genre={genre}.json"))?;
        let reply = net::json(agent, &url)?;
        groups.push(
            reply["metas"]
                .as_array()
                .ok_or(INVALID)?
                .iter()
                .filter_map(|item| card(item, kind, false))
                .filter(|t| {
                    (!hide || !crate::providers::future(&t.released)) && seen.insert(t.key())
                })
                .take(50)
                .collect::<Vec<_>>(),
        );
    }
    let mut out = Page::default();
    for i in 0..50 {
        for group in &groups {
            if let Some(t) = group.get(i) {
                out.titles.push(t.clone())
            }
        }
    }
    Ok(out)
}

pub fn page(
    agent: &ureq::Agent,
    cancel: &AtomicBool,
    section: Section,
    page: usize,
    hide: bool,
) -> Result<Page> {
    tasks::check(cancel)?;
    if !(1..=50).contains(&page) {
        return Err(INVALID.into());
    }
    let i = match section {
        Section::Network(n) => return networks(n),
        Section::Genre(n) => return genres(agent, cancel, n, hide),
        Section::Shelf(i) => i,
    };
    let (key, _, url, kind) = *SHELVES.get(i).ok_or(INVALID)?;
    let target =
        local_origin()?.map_or_else(|| url.to_owned(), |s| format!("{s}/lists/{key}/json"));
    let data = net::json(agent, &net::endpoint(&target)?)?;
    let mut seen = BTreeSet::new();
    let current_year = today()
        .get(..4)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(9999);
    let candidates = data.as_array().ok_or(INVALID)?;
    let mut items = candidates
        .iter()
        .take(1000)
        .filter_map(|item| {
            let adult = &item["adult"];
            let safe = matches!(adult, V::Bool(false)) || adult == 0 || adult == "0";
            if !safe || kind_for(text(item, "mediatype")) != Some(kind) {
                return None;
            }
            let year = number(&item["release_year"]).filter(|n| (1800..=2200).contains(n));
            if hide && i != 8 && year.is_some_and(|n| n > current_year) {
                return None;
            }
            let summary = json!({"type":kind,"id":item["imdb_id"],"name":item["title"],
            "releaseInfo":year.map(|y|y.to_string()),"genres":item["genres"]});
            let t = card(&summary, kind, false)?;
            seen.insert(t.id.clone()).then_some(t)
        })
        .skip((page - 1) * 20);
    let chart = matches!(i, 3 | 4);
    let mut titles = items
        .by_ref()
        .take(if chart { 10 } else { 20 })
        .collect::<Vec<_>>();
    let next = (!chart && items.next().is_some()).then_some(page + 1);
    // Give the first hero a synopsis and genre without fetching every card.
    if i == 0
        && page == 1
        && let Some(first) = titles.first_mut()
    {
        tasks::check(cancel)?;
        if let Ok(detail) = details(agent, kind, &first.id) {
            *first = detail
        }
    }
    Ok(Page {
        titles,
        next,
        partial: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn starter_uses_credits_and_video_ids_without_accepting_arbitrary_urls() {
        let raw = json!({"id":"tt1234567","type":"movie","name":"Movie","country":"Canada",
            "ageRating":"PG","links":[{"category":"cast","name":"Actor"}],
            "app_extras":{"cast":[{"name":"Actor","photo":"https://invalid.example/a.jpg","character":"Captain"}]},
            "trailers":[{"url":"https://invalid.example/movie.mp4"}],
            "trailerStreams":[{"ytId":"1234-abcd_5"}],
            "streams":[{"url":"https://invalid.example/movie.mp4"}]});
        let t = card(&raw, "movie", true).unwrap();
        assert_eq!(t.cast, ["Actor"]);
        assert_eq!(t.cast_roles["Actor"], "Captain");
        assert_eq!(t.trailer, "https://www.youtube.com/watch?v=1234-abcd_5");
        assert_eq!(t.certification, "PG");
        assert!(t.cast_photos.is_empty() && t.episodes[0].sources.is_empty());
    }
    #[test]
    fn every_network_has_eight_distinct_series() {
        // Only parse the packaged identifiers. No request leaves the test.
        let rows: V =
            serde_json::from_str(include_str!("../../assets/starter-networks.json")).unwrap();
        let mut seen = BTreeSet::new();
        assert_eq!(rows.as_object().unwrap().len(), NETWORKS.len());
        for (_, network) in NETWORKS {
            let row = list(&rows, network);
            assert_eq!(row.len(), 8);
            for t in row {
                let id = t[0].as_str().unwrap();
                assert!(imdb(id) && seen.insert(id));
                assert!(!t[1].as_str().unwrap().is_empty() && t[2].is_u64());
            }
        }
    }
    #[test]
    fn catalog_updates_do_not_replace_personal_progress_or_its_source() {
        let mut p = Profile::new(1, "Viewer");
        let own = Title {
            id: "tt1234567".into(),
            kind: "series".into(),
            provider: "addon-private".into(),
            name: "My series".into(),
            episodes: vec![Episode {
                id: "own-id".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        p.titles.push(own.clone());
        let mut incoming = own.clone();
        incoming.provider = "starter".into();
        incoming.episodes.clear();
        incoming.name = "Other".into();
        crate::providers::update_title(&mut p, incoming);
        assert!(p.titles == [own]);
    }
}
