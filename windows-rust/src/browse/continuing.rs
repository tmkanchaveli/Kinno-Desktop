//! Continue Watching resolves episode aliases before sorting and splitting Upcoming.
use super::{available, catalog};
use kinno_windows::{model::*, prefs::Key};

// A sparse catalog can omit already watched episodes. Check saved history
// independently of the available videos, including a verified IMDb alias.
pub(crate) fn unstarted(d: &Data, t: &Title) -> bool {
    let p = d.active();
    if !matches!(t.kind.as_str(), "series" | "show" | "anime")
        || !Key::Premieres.on(d)
        || p.saved.is_empty()
    {
        return false;
    }
    let key = t.key();
    let alias = t.linked_series().map(|id| format!("series:{id}"));
    if !p.saved.contains(&key) && !alias.as_ref().is_some_and(|s| p.saved.contains(s)) {
        return false;
    }
    let started = |id: &str| {
        let prefix = format!("{id}|");
        p.progress
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .any(|(_, v)| v.completed || v.position_ms > 0)
    };
    !started(&key) && !alias.as_deref().is_some_and(started)
}
// Never manufacture an episode ID or a progress record for a date-only card.
pub(super) fn premiere(d: &Data, t: &Title, at: u64) -> Option<(u64, &'static str)> {
    const DAY: u64 = 86_400_000;
    if !unstarted(d, t) {
        return None;
    }
    let first = t.episodes.iter().find(|e| e.season == 1 && e.number == 1);
    if !t.episodes.is_empty() && first.is_none() {
        return None;
    }
    let date = first
        .and_then(|e| kinno_windows::providers::release_time(&e.released))
        .or_else(|| kinno_windows::providers::release_time(&t.released))?;
    if date > at.saturating_add(7 * DAY)
        || at.saturating_sub(date) > 60 * DAY
        || date > at && (!Key::ShowUnaired.on(d) || Key::Upcoming.on(d))
    {
        return None;
    }
    Some((
        date,
        if date > at {
            "Premieres soon"
        } else {
            "Premiere"
        },
    ))
}
pub(crate) fn recent<'a>(d: &'a Data, upcoming: bool) -> Vec<&'a Title> {
    let p = d.active();
    let at = now();
    let cutoff = kinno_windows::integrations::choices::cutoff(p, at);
    let split = Key::WatchingSort.value(d) == "SPLIT_UPCOMING";
    if upcoming && !split {
        return vec![];
    }
    // Resolve aliases before sorting, splitting Upcoming or removing finished
    // series. Otherwise an older alias can resurrect a completed show.
    let mut linked = std::collections::BTreeMap::new();
    for t in &p.titles {
        if let Some(id) = t.linked_series() {
            linked.insert(id, t);
        }
    }
    let older = catalog::older_videos(p, true);
    let mut items = p
        .titles
        .iter()
        .filter_map(|t| {
            if !available(d, t) || p.hidden.contains(&t.id) {
                return None;
            }
            if t.kind == "movie"
                && t.episodes.len() == 1
                && older.contains(&(t.kind.as_str(), t.id.as_str(), t.episodes[0].id.as_str()))
            {
                return None;
            }
            if t.kind == "series"
                && t.server.is_none()
                && let Some(other) = linked.get(t.id.as_str())
            {
                // A partial catalog must not hide a newer episode it cannot play.
                if (!other.episodes.is_empty() || premiere(d, other, at).is_some())
                    && t.episodes
                        .iter()
                        .filter(|e| p.progress.contains_key(&t.episode_key(e)))
                        .all(|e| {
                            other.linked_episode(e).is_some()
                                && other.episodes.iter().any(|v| {
                                    v.id == e.id && v.season == e.season && v.number == e.number
                                })
                        })
                {
                    return None;
                }
            }
            if t.linked_series().is_some_and(|id| p.hidden.contains(id)) {
                return None;
            }
            let last = t
                .episodes
                .iter()
                .filter_map(|e| t.episode_progress(p, e))
                .filter(|v| v.completed || v.position_ms > 0)
                .max_by_key(|v| v.updated_ms);
            let Some(last) = last else {
                let (date, _) = premiere(d, t, at)?;
                // Sort near premieres behind today's active viewing. A sparse
                // catalog can supply a first-air date before a full episode list.
                return (upcoming == (split && date > at)).then_some((
                    if date > at { 0 } else { date },
                    t,
                    date > at,
                    date,
                ));
            };
            let ep = t.episodes.get(t.watching_index(p))?;
            if cutoff.is_some_and(|start| last.updated_ms < start) {
                return None;
            }
            if upcoming != (split && ep.unavailable)
                || ep.unavailable && !Key::ShowUnaired.on(d)
                || t.episode_progress(p, ep).is_some_and(|v| v.completed)
            {
                return None;
            }
            Some((
                last.updated_ms,
                t,
                ep.unavailable,
                kinno_windows::providers::release_time(&ep.released).unwrap_or(0),
            ))
        })
        .collect::<Vec<_>>();
    items.sort_by_key(|v| std::cmp::Reverse(v.0));
    if Key::WatchingSort.value(d) == "STREAMING_STYLE" || upcoming {
        items.sort_by(|a, b| {
            a.2.cmp(&b.2).then_with(|| {
                if a.2 {
                    a.3.cmp(&b.3)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
        })
    }
    items.into_iter().map(|(_, t, _, _)| t).collect()
}
#[cfg(test)]
mod watching_alias_tests {
    use super::*;

    #[test]
    fn premieres_are_saved_unstarted_series_in_a_bounded_window() {
        let mut d = Data::default();
        let t = Title {
            kind: "series".into(),
            id: "tt600".into(),
            released: "2026-12-25".into(),
            ..Default::default()
        };
        let day = |s: &str| kinno_windows::providers::release_time(s).unwrap();
        assert!(premiere(&d, &t, day("2026-12-25")).is_none());
        d.active_mut().saved.insert(t.key());
        assert!(premiere(&d, &t, day("2026-12-17")).is_none());
        assert_eq!(
            premiere(&d, &t, day("2026-12-18")).unwrap().1,
            "Premieres soon"
        );
        assert_eq!(premiere(&d, &t, day("2026-12-25")).unwrap().1, "Premiere");
        assert!(premiere(&d, &t, day("2027-02-24")).is_none());
        Key::ShowUnaired.set(&mut d, Some("false")).unwrap();
        assert!(premiere(&d, &t, day("2026-12-24")).is_none());
        Key::Premieres.set(&mut d, Some("false")).unwrap();
        assert!(premiere(&d, &t, day("2026-12-25")).is_none());
        Key::Premieres.set(&mut d, None).unwrap();
        let t = Title {
            episodes: vec![Episode {
                id: "tt600:1:1".into(),
                season: 1,
                number: 1,
                ..Default::default()
            }],
            ..t
        };
        d.active_mut().progress.insert(
            t.episode_key(&t.episodes[0]),
            Progress {
                position_ms: 80_000,
                ..Default::default()
            },
        );
        assert!(premiere(&d, &t, day("2026-12-25")).is_none());
    }

    fn linked() -> Data {
        let mut d = Data::default();
        let addon = Title {
            kind: "series".into(),
            id: "tt1234567".into(),
            name: "Alternate".into(),
            episodes: (1..=8)
                .map(|n| Episode {
                    id: format!("tt1234567:1:{n}"),
                    season: 1,
                    number: n,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let primary = Title {
            id: "tmdb:99".into(),
            external_ids: vec![addon.id.clone()],
            name: "Canonical".into(),
            ..addon.clone()
        };
        let p = d.active_mut();
        for (t, index) in [(&primary, 2), (&addon, 6)] {
            p.progress.insert(
                t.episode_key(&t.episodes[index]),
                Progress {
                    completed: true,
                    updated_ms: now() + index as u64,
                    ..Default::default()
                },
            );
        }
        p.titles = vec![addon, primary];
        d
    }

    #[test]
    fn sparse_premiere_cannot_revive_progress_or_duplicate_a_saved_alias() {
        let mut d = linked();
        let date = ::time::OffsetDateTime::from_unix_timestamp((now() / 1000) as i64)
            .unwrap()
            .date()
            .to_string();
        let p = d.active_mut();
        for t in &mut p.titles {
            t.released = date.clone();
            p.saved.insert(t.key());
            t.episodes.clear();
        }
        assert!(recent(&d, false).is_empty());
        d.active_mut().progress.clear();
        assert_eq!(recent(&d, false).len(), 1);
    }

    #[test]
    fn one_card_uses_both_histories_without_rewriting_either() {
        let mut d = linked();
        let original = d.active().progress.clone();
        for _ in 0..2 {
            let cards = recent(&d, false);
            assert_eq!(cards.len(), 1);
            let t = cards[0];
            assert_eq!(t.name, "Canonical");
            assert_eq!(t.watching_index(d.active()), 7);
            assert_eq!(t.resume_index(d.active()), 7);
            assert!(d.active().progress == original);
            d.active_mut().titles.reverse();
        }
        let other = d.add("Other").unwrap();
        d.switch(other).unwrap();
        assert!(recent(&d, false).is_empty());
    }

    #[test]
    fn partial_resume_completion_and_reset_use_latest_exact_video() {
        let mut d = linked();
        let keys = d
            .active()
            .titles
            .iter()
            .map(|t| t.episode_key(&t.episodes[7]))
            .collect::<Vec<_>>();
        let at = now() + 100;
        d.active_mut().progress.insert(
            keys[0].clone(),
            Progress {
                position_ms: 45000,
                updated_ms: at,
                ..Default::default()
            },
        );
        let cards = recent(&d, false);
        assert_eq!(cards.len(), 1);
        assert_eq!(
            cards[0]
                .episode_progress(d.active(), &cards[0].episodes[7])
                .unwrap()
                .resume(),
            45.
        );
        d.active_mut().progress.insert(
            keys[1].clone(),
            Progress {
                completed: true,
                updated_ms: at + 1,
                ..Default::default()
            },
        );
        assert!(recent(&d, false).is_empty());
        d.active_mut().progress.insert(
            keys[1].clone(),
            Progress {
                updated_ms: at + 2,
                ..Default::default()
            },
        );
        let t = recent(&d, false)[0];
        assert_eq!(
            t.episode_progress(d.active(), &t.episodes[7])
                .unwrap()
                .resume(),
            0.
        );
    }

    #[test]
    fn same_names_or_different_video_ids_do_not_merge() {
        let mut d = linked();
        d.active_mut().titles[0].name = "Canonical".into();
        d.active_mut().titles[1]
            .external_ids
            .push("tt7654321".into());
        assert_eq!(recent(&d, false).len(), 2);
        d.active_mut().titles[1].external_ids.pop();
        d.active_mut().titles[1].episodes[6].id = "different".into();
        assert_eq!(recent(&d, false).len(), 2);
    }
}
