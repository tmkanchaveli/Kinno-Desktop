//! A history import is not a season listing. Never replace the playback
//! record or reorder indices held by the player, sources or navigation.
use super::{Context, Data, Pool, Result, Store, Ticket, Title, api, tasks, tmdb};
use kinno_windows::{model::Episode, prefs::Key};
use kinno_windows::storage::Save;

fn number(e: &Episode) -> (u32, u32) {
    (e.season, e.number)
}

fn sparse(t: &Title) -> bool {
    t.kind == "series" && t.server.is_none() && t.needs_metadata() && tmdb::imdb(&t.id)
}

fn anchor(t: &Title) -> Option<&Episode> {
    if !sparse(t) {
        return None;
    }
    let last = t
        .episodes
        .iter()
        .filter(|e| e.season > 0 && e.number > 0)
        .max_by_key(|e| number(e))?;
    (last.id == format!("{}:{}:{}", t.id, last.season, last.number)).then_some(last)
}

pub(super) fn recent(d: &Data) -> Vec<&Title> {
    let p = d.active();
    let mut list = p
        .titles
        .iter()
        .filter_map(|t| {
            let e = anchor(t)?;
            let v = t.episode_progress(p, e)?;
            if (!v.completed && v.position_ms == 0) || p.hidden.contains(&t.id) {
                return None;
            }
            Some((v.updated_ms, t))
        })
        .collect::<Vec<_>>();
    list.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    list.into_iter().take(6).map(|(_, t)| t).collect()
}

fn tail(id: &str, after: (u32, u32), mut items: Vec<Episode>) -> Vec<Episode> {
    items.retain(|e| {
        e.number > 0 && number(e) > after && e.id == format!("{id}:{}:{}", e.season, e.number)
    });
    items.sort_by_key(number);
    items.dedup_by_key(|e| number(e));
    items
}

pub(crate) struct Query {
    id: String,
    after: (u32, u32),
    slot: u8,
    pending: Option<Ticket<Vec<Episode>>>,
    saving: Option<Save<bool>>,
}
impl Query {
    pub(crate) fn start(ctx: &Context, pool: &Pool, d: &Data, t: &Title) -> Option<Self> {
        let after = number(anchor(t)?);
        let routes = api::metadata_routes(d, t);
        let client = Key::TmdbEpisodes
            .on(d)
            .then(|| tmdb::Client::from_data(d).ok())
            .flatten();
        if routes.is_empty() && client.is_none() {
            return None;
        }
        let id = t.id.clone();
        let art = Key::TmdbArt.on(d);
        let pending = pool.submit(ctx, move |agent, alive| {
            for (addon, lookup) in routes.into_iter().take(2) {
                tasks::check(alive)?;
                if let Ok(show) = api::metadata_at(agent, &addon, "series", &lookup, &id)
                    && show.kind == "series"
                    && show.episodes.iter().any(|e| {
                        number(e) == after && e.id == format!("{id}:{}:{}", after.0, after.1)
                    })
                {
                    let more = tail(&id, after, show.episodes);
                    if !more.is_empty() {
                        return Ok(more);
                    }
                }
            }
            if let Some(c) = client {
                tasks::check(alive)?;
                return c
                    .following_episodes(agent, alive, &id, after.0, after.1, art)
                    .map(|items| tail(&id, after, items));
            }
            Ok(vec![])
        });
        Some(Self {
            id: t.id.clone(),
            after,
            slot: d.active_slot,
            pending: Some(pending),
            saving: None,
        })
    }

    pub(crate) fn poll(job: &mut Option<Self>, store: &mut Store) -> Result<bool> {
        let Some(query) = job else { return Ok(false) };
        if query.saving.is_some() {
            let Some(result) = Save::take(&mut query.saving) else { return Ok(false) };
            *job = None;
            return result;
        }
        // Never wait on a progress checkpoint or write a profile on the video thread.
        if store.saving() { return Ok(false); }
        let Some(reply) = Ticket::take(&mut query.pending) else {
            return Ok(false);
        };
        let mut query = job.take().unwrap();
        let d = store.data();
        let Ok(more) = reply else { return Ok(false) };
        if query.slot != d.active_slot || d.active().needs_pin() || more.is_empty() {
            return Ok(false);
        }
        let Some(i) = d
            .active()
            .titles
            .iter()
            .position(|t| t.id == query.id && anchor(t).map(number) == Some(query.after))
        else {
            return Ok(false);
        };
        query.saving = Some(store.save_later(move |d| {
            d.active_mut().titles[i].episodes.extend(more);
            Ok(true)
        }));
        *job = Some(query);
        Ok(false)
    }
}
