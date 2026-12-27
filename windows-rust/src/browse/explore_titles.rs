//! Explore is a view of catalogs, not the backing store for watch history,
//! saved items, search hits, recommendations and open detail pages.
use super::{kind_matches, visible};
use kinno_windows::{
    labels::{GENRES, NETWORKS, SHELVES},
    model::{Data, Title},
    tmdb::{self, Section},
};
use std::collections::HashMap;

pub(super) fn all<'a>(d: &'a Data, media: usize) -> Vec<&'a Title> {
    let p = d.active();
    let ranked = tmdb::home_enabled(d);
    // This runs on each paint. Index borrowed keys once instead of scanning
    // every saved record per card. Match browse::find's first-record policy.
    let mut index = p
        .titles
        .iter()
        .rev()
        .map(|t| ((t.kind.as_str(), t.id.as_str()), (t, false)))
        .collect::<HashMap<_, _>>();
    let mut cards = vec![];
    let mut add = |keys: &'a [String], limit: usize| {
        let mut count = 0;
        for key in keys {
            let Some((t, seen)) = key.split_once(':').and_then(|k| index.get_mut(&k)) else { continue };
            if !kind_matches(t, media) || !visible(d, t) {
                continue;
            }
            // A card also present in another shelf still occupies its rank
            // in a Top 10. Don't pull the eleventh title into Explore.
            count += 1;
            if count > limit {
                break;
            }
            if std::mem::replace(seen, true) {
                continue;
            }
            let name = t.name.trim();
            if name.is_empty() || name == t.id && (tmdb::imdb(name) || tmdb::tmdb_id(name).is_some()) {
                continue;
            }
            cards.push(*t);
        }
    };
    let shelves = p.shelves.iter().filter(|s| !s.hidden && !s.duplicate);
    for n in 0..SHELVES.len() {
        if let Some(s) = shelves.clone().find(|s| s.discovery == Some(n)) {
            add(&s.titles, if matches!(n, 3 | 4) { 10 } else { usize::MAX });
        } else if ranked && let Some(row) = p.discovery.row(Section::Shelf(n)) {
            add(&row.keys, usize::MAX);
        }
    }
    for s in shelves.filter(|s| s.discovery.is_none() && s.source != "collection") {
        add(&s.titles, usize::MAX);
    }
    if ranked {
        // Read only already loaded selectors, respecting Directory's network
        // policy. Do not trigger requests or consume arbitrary stale row keys.
        for section in (0..NETWORKS.len()).map(Section::Network).chain((0..GENRES.len()).map(Section::Genre))
        {
            if let Some(row) = p.discovery.row(section) {
                add(&row.keys, usize::MAX);
            }
        }
    }
    if !ranked && p.shelves.is_empty() {
        cards.extend(
            p.titles.iter().filter(|t| t.provider == "fixture" && kind_matches(t, media) && visible(d, t)),
        );
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinno_windows::model::{Progress, Shelf};

    fn title(kind: &str, id: &str) -> Title {
        Title { kind: kind.into(), id: id.into(), name: format!("Name of {id}"), ..Default::default() }
    }

    fn keys(d: &Data, media: usize) -> Vec<String> {
        use crate::browse::catalog::{distinct, Keep};
        distinct(&Default::default(), d, all(d, media), Keep::Best).into_iter().map(Title::key).collect()
    }

    #[test]
    fn history_and_hidden_rows_are_not_catalogs_or_an_empty_state_fallback() {
        let mut d = Data::default();
        let p = d.active_mut();
        p.titles = vec![
            title("series", "tt123"),
            title("movie", "tt456"),
            title("movies", "a"),
            title("anime", "b"),
            title("series", "hidden"),
            title("movie", "duplicate"),
        ];
        p.titles[1].name = "tt456".into();
        p.saved.insert("series:tt123".into());
        p.progress
            .insert("series:tt123|tt123:1:1".into(), Progress { completed: true, ..Default::default() });
        assert!(all(&d, 0).is_empty());
        d.active_mut().shelves = vec![
            Shelf { hidden: true, titles: vec!["series:hidden".into()], ..Default::default() },
            Shelf { duplicate: true, titles: vec!["movie:duplicate".into()], ..Default::default() },
            Shelf {
                titles: vec!["anime:b".into(), "movie:tt456".into(), "movies:a".into(), "broken".into()],
                ..Default::default()
            },
        ];
        let before = d.clone();
        assert_eq!(keys(&d, 0), ["anime:b", "movies:a"]);
        assert_eq!(keys(&d, 1), ["movies:a"]);
        assert_eq!(keys(&d, 2), ["anime:b"]);
        assert!(before == d);
        let second = d.add("Second").unwrap();
        d.switch(second).unwrap();
        assert!(all(&d, 0).is_empty());
    }

    #[test]
    fn catalog_order_replacements_and_network_policy_survive_aggregation() {
        let mut d = Data::default();
        tmdb::set_private_key(&mut d, "fixture");
        let p = d.active_mut();
        for (section, id) in [
            (Section::Shelf(0), "replaced"),
            (Section::Shelf(1), "ranked"),
            (Section::Network(0), "network"),
            (Section::Genre(0), "genre"),
        ] {
            tmdb::apply(
                p,
                section,
                1,
                tmdb::Page { titles: vec![title("series", id)], ..Default::default() },
            );
        }
        p.discovery.rows.insert(
            Section::Network(1).key(),
            tmdb::Row { keys: vec!["series:replaced".into()], ..Default::default() },
        );
        p.titles.extend([title("movie", "custom"), title("movie", "first")]);
        p.shelves = vec![
            Shelf { titles: vec!["movie:custom".into(), "series:ranked".into()], ..Default::default() },
            Shelf { discovery: Some(0), titles: vec!["movie:first".into()], ..Default::default() },
        ];
        assert_eq!(
            keys(&d, 0),
            ["movie:first", "series:ranked", "movie:custom", "series:network", "series:genre"]
        );
        d.active_mut().settings.remove(tmdb::CREDENTIAL);
        assert_eq!(keys(&d, 0), ["movie:first", "movie:custom", "series:ranked"]);
    }

    #[test]
    fn aliases_use_real_art_at_the_first_position_without_name_or_cross_type_merges() {
        let mut d = Data::default();
        let p = d.active_mut();
        let mut primary = title("series", "tmdb:5");
        primary.poster = "fixture:arena".into();
        primary.external_ids.push("tt123".into());
        let mut other = title("series", "tt124");
        other.name.clone_from(&primary.name);
        p.titles = vec![title("series", "tt123"), other, title("movie", "tt123"), primary];
        p.shelves.push(Shelf { titles: p.titles.iter().map(Title::key).collect(), ..Default::default() });
        assert_eq!(keys(&d, 0), ["series:tmdb:5", "series:tt124", "movie:tt123"]);
        d.active_mut().titles[3].external_ids.push("tt124".into());
        assert_eq!(keys(&d, 2), ["series:tt123", "series:tt124", "series:tmdb:5"]);
        d.active_mut().titles[3].external_ids.clear();
        d.active_mut().titles[0].external_ids.push("tmdb:5".into());
        assert_eq!(keys(&d, 2), ["series:tmdb:5", "series:tt124"]);
    }

    #[test]
    fn repeated_top_ten_card_does_not_admit_rank_eleven() {
        let mut d = Data::default();
        let p = d.active_mut();
        p.titles = (1..=11).map(|i| title("movie", &i.to_string())).collect();
        p.shelves = vec![
            Shelf { discovery: Some(0), titles: vec!["movie:1".into()], ..Default::default() },
            Shelf {
                discovery: Some(3),
                titles: p.titles.iter().map(Title::key).collect(),
                ..Default::default()
            },
        ];
        assert_eq!(keys(&d, 0), (1..=10).map(|i| format!("movie:{i}")).collect::<Vec<_>>());
    }
}
