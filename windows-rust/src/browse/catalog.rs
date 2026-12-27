//! One card per confirmed work within a list. This is a display projection:
//! original keys still own navigation, provider requests, library and progress.
use super::media_type;
use eframe::egui::{Context, Id};
use kinno_windows::{
    model::{Data, Profile, Title},
    tasks::{Pool, Ticket},
    tmdb,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

type Key = (usize, u32);
type Answer = Result<Option<String>, String>;

pub(crate) fn search_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
#[derive(Default, Clone)]
struct Checks {
    wanted: Option<Key>,
    answers: Arc<HashMap<Key, Option<String>>>,
    retry: HashMap<Key, Instant>,
}

fn scope(p: &Profile) -> Id {
    Id::new((
        "catalog-links",
        p.slot,
        &p.identity.server,
        &p.identity.owner,
        &p.identity.remote_id,
        &p.discovery.scope,
    ))
}

// One optional lookup at a time, served by the existing metadata pool. The
// response never enters the store, tracker IDs, or another viewer's requests.
#[derive(Default)]
pub(crate) struct Lookup {
    task: Option<Ticket<(Id, Key, Answer)>>,
}
impl Lookup {
    pub fn tick(&mut self, ctx: &Context, pool: &Pool, p: &Profile, client: &tmdb::Client) {
        let id = scope(p);
        if let Some(Ok((owner, key, answer))) = Ticket::take(&mut self.task)
            && owner == id
        {
            ctx.data_mut(|m| {
                let cache = m.get_temp_mut_or_default::<Checks>(id);
                match answer {
                    Ok(imdb) => {
                        Arc::make_mut(&mut cache.answers).insert(key, imdb);
                        cache.retry.remove(&key);
                    }
                    Err(_) => {
                        // Keep both cards on a failed lookup. Let a later visit retry.
                        cache
                            .retry
                            .insert(key, Instant::now() + Duration::from_secs(60));
                    }
                }
                if cache.wanted == Some(key) {
                    cache.wanted = None;
                }
            });
        }
        if self.task.is_some() {
            return;
        }
        let next = ctx.data_mut(|m| {
            let cache = m.get_temp_mut_or_default::<Checks>(id);
            cache
                .wanted
                .take()
                .filter(|k| !cache.answers.contains_key(k))
        });
        if let Some(key) = next {
            let client = client.clone();
            self.task = Some(pool.submit(ctx, move |agent, _| {
                Ok((id, key, client.catalog_imdb(agent, key.0 == 1, key.1)))
            }));
        }
    }
}

pub(crate) enum Keep<'a> {
    Best,
    First,
    Member(&'a [String]),
}

fn public(t: &Title) -> bool {
    t.server.is_none()
        && !matches!(t.provider.as_str(), "server" | "offline" | "local")
        && media_type(t) != 0
        && (tmdb::imdb(&t.id) || tmdb::tmdb_id(&t.id).is_some())
}

fn quality(p: &Profile, t: &Title, keep: &Keep<'_>) -> (bool, bool, bool, bool, bool, bool) {
    let member = matches!(keep, Keep::Member(keys) if keys.contains(&t.key()));
    let saved = !p.saved.is_empty() && p.saved.contains(&t.key());
    let poster = kinno_windows::home_preferences::card(t, false, false)
        .image
        .is_some();
    (
        member,
        saved,
        poster,
        t.metadata,
        !t.art.trim().is_empty(),
        tmdb::tmdb_id(&t.id).is_some(),
    )
}

// Repeated or contradictory links must not depend on provider response order.
type Links<'a> = HashMap<(usize, &'a str), Option<&'a str>>;
fn link<'a>(links: &mut Links<'a>, media: usize, id: &'a str, other: &'a str) {
    if id == other || !(tmdb::imdb(other) || tmdb::tmdb_id(other).is_some()) {
        return;
    }
    for (a, b) in [(id, other), (other, id)] {
        let entry = links.entry((media, a)).or_insert(Some(b));
        if *entry != Some(b) {
            *entry = None;
        }
    }
}

/// History and Continue Watching must keep the actual video with the latest
/// progress, including a completion or reset. A title match alone isn't enough.
pub(crate) fn older_videos(p: &Profile, movies_only: bool) -> HashSet<(&str, &str, &str)> {
    let mut older = HashSet::new();
    if p.progress.len() < 2 {
        return older;
    }
    let eligible = |t: &&Title| {
        (t.kind == "movie" || (!movies_only && t.kind == "series"))
            && !t.episodes.is_empty()
            && public(t)
    };
    let mut links = Links::new();
    for t in p.titles.iter().filter(eligible) {
        for id in &t.external_ids {
            link(&mut links, media_type(t), &t.id, id);
        }
    }
    if links.is_empty() {
        return older;
    }
    let mut newest = HashMap::new();
    for t in p.titles.iter().filter(eligible) {
        let media = media_type(t);
        let Some(&Some(other)) = links.get(&(media, t.id.as_str())) else {
            continue;
        };
        if links.get(&(media, other)) != Some(&Some(t.id.as_str()))
            || tmdb::imdb(other) == tmdb::imdb(&t.id)
        {
            continue;
        }
        let imdb = if tmdb::imdb(other) { other } else { &t.id };
        for e in &t.episodes {
            if media == 1 {
                if t.episodes.len() != 1
                    || e.number != 0
                    || e.season != 0
                    || (e.id != imdb && e.id != t.id)
                {
                    continue;
                }
            } else if e.number == 0 || e.id != format!("{imdb}:{}:{}", e.season, e.number) {
                continue;
            }
            let Some(progress) = p.progress.get(&t.episode_key(e)) else {
                continue;
            };
            let priority = (
                progress.updated_ms,
                progress.completed || progress.position_ms == 0,
                t.id == imdb,
            );
            let mut candidate = (priority, (t.kind.as_str(), t.id.as_str(), e.id.as_str()));
            let key = (media, imdb, e.season, e.number);
            if let Some(best) = newest.get_mut(&key) {
                if candidate > *best {
                    std::mem::swap(&mut candidate, best);
                }
                if candidate.1 != best.1 {
                    older.insert(candidate.1);
                }
            } else {
                newest.insert(key, candidate);
            }
        }
    }
    older
}

pub(crate) fn distinct<'a>(
    ctx: &Context,
    d: &Data,
    cards: Vec<&'a Title>,
    keep: Keep<'_>,
) -> Vec<&'a Title> {
    project(ctx, d, cards, keep, |_, _| {})
}

/// Count the visible works and find the selected card's actual member keys.
/// The selected card goes first only for this check, never into stored data.
pub(crate) fn membership<'a>(
    ctx: &Context,
    d: &Data,
    selected: Option<&'a Title>,
    members: impl Iterator<Item = &'a Title>,
) -> (usize, Vec<String>) {
    let mut matches = Vec::new();
    let cards = selected.into_iter().chain(members).collect();
    let visible = project(ctx, d, cards, Keep::First, |first, other| {
        if selected.is_some_and(|t| std::ptr::eq(first, t)) {
            matches.push(other.key());
        }
    });
    let extra = usize::from(selected.is_some() && matches.is_empty());
    (visible.len() - extra, matches)
}

fn project<'a>(
    ctx: &Context,
    d: &Data,
    cards: Vec<&'a Title>,
    keep: Keep<'_>,
    mut duplicate: impl FnMut(&Title, &Title),
) -> Vec<&'a Title> {
    if cards.len() < 2 {
        return cards;
    }
    let p = d.active();
    let mut links = Links::new();
    let mut both = [0u8; 3];
    for &t in &cards {
        if !public(t) {
            continue;
        }
        let media = media_type(t);
        both[media] |= if tmdb::imdb(&t.id) { 1 } else { 2 };
        for id in &t.external_ids {
            link(&mut links, media, &t.id, id);
        }
    }
    // A fresh search or add-on page may lack the cross-reference already
    // supplied by this viewer's Trakt snapshot. Do not scan it on pure rows.
    let mixed = both.contains(&3);
    if mixed && !p.needs_pin() {
        for t in p.tracking.trakt_titles().iter().filter(|t| public(t)) {
            for id in &t.external_ids {
                link(&mut links, media_type(t), &t.id, id);
            }
        }
    }
    let mut wanted = None;
    let verify = mixed && !p.needs_pin() && tmdb::configured(d);
    let checks = if verify {
        ctx.data(|m| m.get_temp::<Checks>(scope(p)))
            .unwrap_or_default()
    } else {
        Checks::default()
    };
    if verify {
        let mut names = HashSet::new();
        for &t in &cards {
            if public(t) && tmdb::imdb(&t.id) && !t.name.trim().is_empty() {
                names.insert((media_type(t), t.name.trim().to_lowercase()));
            }
        }
        for &t in &cards {
            let Some(n) = tmdb::tmdb_id(&t.id) else {
                continue;
            };
            let media = media_type(t);
            if !public(t) || both[media] != 3 {
                continue;
            }
            let key = (media, n);
            if let Some(answer) = checks.answers.get(&key) {
                if let Some(imdb) = answer {
                    link(&mut links, media, &t.id, imdb);
                }
            } else if wanted.is_none()
                && checks.answers.len() < 256
                && checks
                    .retry
                    .get(&key)
                    .is_none_or(|&until| Instant::now() >= until)
                && !links.contains_key(&(media, &t.id))
                && names.contains(&(media, t.name.trim().to_lowercase()))
            {
                // The name can request verification. It never establishes identity.
                wanted = Some(key);
            }
        }
    }
    if let Some(key) = wanted
        && checks.wanted.is_none()
    {
        ctx.data_mut(|m| m.get_temp_mut_or_default::<Checks>(scope(p)).wanted = Some(key));
        ctx.request_repaint();
    }
    let mut result: Vec<&Title> = Vec::with_capacity(cards.len());
    let mut positions = HashMap::<_, usize>::new();
    for t in cards {
        let media = media_type(t);
        let mut id = t.id.as_str();
        let kind = if public(t) {
            if tmdb::tmdb_id(id).is_some()
                && let Some(&Some(imdb)) = links.get(&(media, id))
                && tmdb::imdb(imdb)
                && links.get(&(media, imdb)) == Some(&Some(id))
            {
                id = imdb;
            }
            ""
        } else {
            &t.kind
        };
        let key = (media, kind, id);
        if let Some(&at) = positions.get(&key) {
            let old = result[at];
            duplicate(old, t);
            if !matches!(keep, Keep::First)
                && (old.id != t.id || old.kind != t.kind)
                && quality(p, t, &keep) > quality(p, old, &keep)
            {
                result[at] = t;
            }
            continue;
        }
        positions.insert(key, result.len());
        result.push(t);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinno_windows::model::{Episode, Progress};

    #[test]
    fn recent_queries_ignore_only_capitalization_and_spacing() {
        assert_eq!(search_key(" GÓMEZ   King "), search_key("gómez king"));
        assert_ne!(search_key("king 2"), search_key("king"));
    }

    #[test]
    fn movies_use_the_newer_video_even_if_it_was_finished_or_reset() {
        let mut d = Data::default();
        let mut a = title("tt12", &[]);
        let mut b = title("tmdb:12", &["tt12"]);
        for t in [&mut a, &mut b] {
            t.kind = "movie".into();
            t.episodes.push(Episode {
                id: t.id.clone(),
                ..Default::default()
            });
        }
        let a_key = a.episode_key(&a.episodes[0]);
        let b_key = b.episode_key(&b.episodes[0]);
        let progress = |at| Progress {
            position_ms: 76_000,
            updated_ms: at,
            ..Default::default()
        };
        let p = d.active_mut();
        p.titles = vec![a, b];
        p.progress.insert(a_key.clone(), progress(12));
        p.progress.insert(b_key.clone(), progress(13));
        let result = |d: &Data| {
            crate::browse::recent(d, false)
                .into_iter()
                .map(Title::key)
                .collect::<Vec<_>>()
        };
        let original = d.clone();
        assert_eq!(result(&d), ["movie:tmdb:12"]);
        assert!(original == d);
        d.active_mut().titles.reverse();
        d.active_mut().progress.insert(a_key.clone(), progress(14));
        assert_eq!(result(&d), ["movie:tt12"]);
        for completed in [true, false] {
            d.active_mut().progress.insert(
                a_key.clone(),
                Progress {
                    completed,
                    updated_ms: 15,
                    ..Default::default()
                },
            );
            assert!(result(&d).is_empty());
        }
        d.active_mut().titles[1].episodes[0].id = "alternate-cut".into();
        assert_eq!(result(&d), ["movie:tmdb:12"]);
    }

    #[test]
    fn history_drops_only_an_older_copy_of_the_exact_episode() {
        let mut d = Data::default();
        let p = d.active_mut();
        for (id, alternate, at) in [("tt800", vec![], 10), ("tmdb:88", vec!["tt800"], 11)] {
            let mut t = title(id, &alternate);
            for number in [1, 2] {
                let e = Episode {
                    id: format!("tt800:1:{number}"),
                    season: 1,
                    number,
                    ..Default::default()
                };
                p.progress.insert(
                    t.episode_key(&e),
                    Progress {
                        completed: true,
                        updated_ms: at,
                        ..Default::default()
                    },
                );
                t.episodes.push(e);
            }
            p.titles.push(t);
        }
        assert!(older_videos(p, true).is_empty());
        assert_eq!(older_videos(p, false).len(), 2);
        p.titles[1].episodes[0].id = "other".into();
        assert_eq!(
            older_videos(p, false),
            HashSet::from([("series", "tt800", "tt800:1:2")])
        );
        p.titles[1].external_ids.push("tt999".into());
        assert!(older_videos(p, false).is_empty());
    }
    fn title(id: &str, aliases: &[&str]) -> Title {
        Title {
            name: "Same name".into(),
            year: "2022".into(),
            kind: "series".into(),
            id: id.into(),
            external_ids: aliases.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn later_hit_can_prove_a_link_without_replacing_local_metadata() {
        let d = Data::default();
        let ctx = Context::default();
        let mut tm = title("tmdb:4", &[]);
        tm.poster = "fixture:studio".into();
        let extra = title("tmdb:4", &["tt125"]);
        let local = title("tt125", &[]);
        let other = title("tt900", &[]);
        let result = distinct(&ctx, &d, vec![&local, &other, &tm, &extra], Keep::Best);
        assert_eq!(result.len(), 2);
        assert!(std::ptr::eq(result[0], &tm) && std::ptr::eq(result[1], &other));
        let mut cards = vec![&local; 40];
        cards.extend([&tm, &extra]);
        assert_eq!(distinct(&ctx, &d, cards, Keep::First)[0].key(), local.key());
    }

    #[test]
    fn saved_and_folder_targets_win_without_changing_keys_or_chart_order() {
        let mut d = Data::default();
        let ctx = Context::default();
        let mut tm = title("tmdb:1", &["tt112233"]);
        tm.poster = "fixture:studio".into();
        let imdb = title("tt112233", &[]);
        d.active_mut().saved.insert(imdb.key());
        let before = d.clone();
        let first = |keep| distinct(&ctx, &d, vec![&tm, &imdb], keep)[0].key();
        assert_eq!(first(Keep::Best), imdb.key());
        assert_eq!(first(Keep::First), tm.key());
        assert_eq!(first(Keep::Member(&[tm.key()])), tm.key());
        let mut show = imdb.clone();
        show.kind = "show".into();
        let member = distinct(&ctx, &d, vec![&imdb, &show], Keep::Member(&[show.key()]));
        assert_eq!(member.len(), 1);
        assert_eq!(member[0].key(), show.key());
        assert!(before == d);
    }

    #[test]
    fn multiple_claimants_do_not_create_an_order_dependent_bridge() {
        let d = Data::default();
        let ctx = Context::default();
        let a = title("tmdb:7", &["tt123"]);
        let b = title("tmdb:8", &["tt123"]);
        let c = title("tt123", &["tmdb:7"]);
        for cards in [vec![&a, &b, &c], vec![&b, &c, &a], vec![&c, &a, &b]] {
            assert_eq!(distinct(&ctx, &d, cards, Keep::Best).len(), 3);
        }
    }

    #[test]
    fn different_media_private_providers_and_similar_names_remain_separate() {
        let d = Data::default();
        let ctx = Context::default();
        let tm = title("tmdb:8", &["tt1"]);
        let mut movie = title("tt1", &[]);
        movie.kind = "movie".into();
        let other = title("tt2", &[]);
        for provider in ["local", "server", "offline"] {
            let mut private = title("tt1", &["tmdb:8"]);
            private.provider = provider.into();
            assert_eq!(
                distinct(&ctx, &d, vec![&tm, &movie, &other, &private], Keep::Best).len(),
                4
            );
        }
    }

    #[test]
    fn same_name_only_requests_verification_and_proof_stays_with_its_viewer() {
        let mut d = Data::default();
        tmdb::set_private_key(&mut d, "fixture");
        let ctx = Context::default();
        let a = title("tmdb:12", &[]);
        let b = title("tt33", &[]);
        let count = |d: &Data| distinct(&ctx, d, vec![&a, &b], Keep::Best).len();
        let owner = scope(d.active());
        assert_eq!(count(&d), 2);
        ctx.data_mut(|data| {
            let c = data.get_temp_mut_or_default::<Checks>(owner);
            assert_eq!(c.wanted.take(), Some((2, 12)));
            Arc::make_mut(&mut c.answers).insert((2, 12), Some(b.id.clone()));
        });
        assert_eq!(count(&d), 1);
        d.active_mut().identity.owner = "other".into();
        assert_eq!(count(&d), 2);
        d.active_mut().identity.owner.clear();
        d.active_mut().locked = true;
        d.active_mut().admitted = false;
        assert_eq!(count(&d), 2);
        d.active_mut().locked = false;
        d.active_mut().settings.remove(tmdb::CREDENTIAL);
        assert_eq!(count(&d), 2);
    }
}
