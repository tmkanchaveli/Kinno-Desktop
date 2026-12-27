//! New episodes sometimes arrive before the primary still and rating.
use super::*;

// A fresh, unauthenticated client. Never replay a redirect or a TMDB header.
fn lookup(id: &str) -> Option<V> {
    if !imdb(id) || net::isolated() {
        return None;
    }
    let client = net::client(2);
    let url = format!("https://api.tvmaze.com/lookup/shows?imdb={id}");
    let response = client.get(&url).call().ok()?;
    if response.status().as_u16() != 301 {
        return None;
    }
    let n = response
        .headers()
        .get("location")?
        .to_str()
        .ok()?
        .strip_prefix("https://api.tvmaze.com/shows/")?
        .parse::<u32>()
        .ok()?;
    let url = net::endpoint(&format!("https://api.tvmaze.com/shows/{n}?embed=episodes")).ok()?;
    net::json(&client, &url).ok()
}

fn fill(episodes: &mut [Episode], id: &str, show: &V) {
    if !imdb(id) || text(&show["externals"], "imdb") != id {
        return;
    }
    let mut images = BTreeMap::new();
    for row in list(&show["_embedded"], "episodes").iter().take(10000) {
        let (Some(s), Some(n)) = (number(&row["season"]), number(&row["number"])) else {
            continue;
        };
        let day = date(text(row, "airdate"));
        if day.is_empty() || text(row, "type") != "regular" {
            continue;
        }
        let url = text(&row["image"], "original");
        let Some((dir, file)) = url
            .strip_prefix("https://static.tvmaze.com/uploads/images/original_untouched/")
            .and_then(|s| s.strip_suffix(".jpg"))
            .and_then(|s| s.split_once('/'))
        else {
            continue;
        };
        if [dir, file]
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|v| v.is_ascii_digit()))
        {
            images
                .entry((s, n, day))
                .and_modify(|v| *v = None)
                .or_insert(Some(url));
        }
    }
    for ep in episodes {
        if ep.season > 0
            && !ep.unavailable
            && ep.art.is_empty()
            && let Some(Some(url)) = images.get(&(ep.season, ep.number, ep.released.as_str()))
        {
            ep.art = (*url).to_owned();
        }
    }
}

/// Recheck on the next visit after release, then hourly for the first week
/// while incomplete. A season needs at most one supplemental lookup.
pub(super) fn refresh(
    episodes: &mut [Episode],
    id: Option<&str>,
    art: bool,
    at: u64,
) -> Option<u64> {
    let mut next = at + 24 * HOUR;
    let mut missing = false;
    for ep in episodes.iter().filter(|e| e.season > 0) {
        let Some(day) = crate::providers::release_time(&ep.released) else {
            continue;
        };
        if day > at {
            next = next.min(day);
            continue;
        }
        if at - day >= 7 * 24 * HOUR || ep.unavailable {
            continue;
        }
        missing |= art && ep.art.is_empty();
        if missing || ep.rating.is_empty() {
            next = next.min(at + HOUR)
        }
    }
    if missing
        && let Some(id) = id
        && let Some(show) = lookup(id)
    {
        fill(episodes, id, &show)
    }
    (next < at + 24 * HOUR).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn ep(n: u32) -> Episode {
        Episode {
            season: 1,
            number: n,
            released: "2026-12-25".into(),
            ..Default::default()
        }
    }
    #[test]
    fn exact_still_only_no_wrong_show_date_duplicate_or_external_url() {
        let mut eps = (18..=23).map(ep).collect::<Vec<_>>();
        eps[0].art = "original".into();
        eps[1].released = "2026-12-24".into();
        let image = "https://static.tvmaze.com/uploads/images/original_untouched/123/456.jpg";
        let row = |n: u32, url: &str| json!({"type":"regular","season":1,"number":n,"airdate":"2026-12-25","image":{"original":url}});
        let show = json!({"externals":{"imdb":"tt123"},"_embedded":{"episodes":[row(18,image),row(19,image),row(20,image),
            row(21,&format!("{image}?token=x")),row(22,image),row(22,image),row(23,"https://wrong.test/a.jpg")]}});
        let mut expected = eps.clone();
        fill(&mut eps, "tt456", &show);
        assert_eq!(eps[2].art, "");
        fill(&mut eps, "tt123", &show);
        expected[2].art = image.into();
        assert!(eps == expected);
    }
    #[test]
    fn release_boundary_and_recent_incomplete_results_recheck_without_a_timer() {
        let mut eps = [ep(20)];
        let day = crate::providers::release_time("2026-12-25").unwrap();
        assert_eq!(refresh(&mut eps, None, true, day - HOUR), Some(day));
        assert_eq!(
            refresh(&mut eps, None, true, day + HOUR),
            Some(day + 2 * HOUR)
        );
        assert_eq!(refresh(&mut eps, None, true, day + 7 * 24 * HOUR), None);
        eps[0].rating = "8.7".into();
        assert_eq!(refresh(&mut eps, None, false, day + HOUR), None);
        eps[0].art = "existing".into();
        assert_eq!(refresh(&mut eps, None, true, day + HOUR), None);
    }
}
