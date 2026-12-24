//! Progress-only account rows can have a video ID and position but no
//! catalog entry. Resolve only missing presentation fields on the visible
//! rails. A metadata provider must never replace the user's episode keys.
use super::{Context, Data, Page, Pool, Result, Store, Ticket, Title, api, tasks, tmdb};
use crate::browse::recent;
use kinno_windows::prefs::Key;
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Watching {
    viewer: Weak<()>,
    slot: u8,
    attempted: BTreeSet<String>,
    pending: Option<Ticket<Title>>,
    successor: Option<super::successor::Query>,
    idle: Option<(Instant, &'static str, usize)>,
}

fn missing_name(t: &Title) -> bool {
    t.name.trim().is_empty() || t.name.trim() == t.id
}

fn missing_image(t: &Title) -> bool {
    t.art.is_empty() && t.poster.is_empty()
}

fn candidate(t: &Title) -> bool {
    t.provider.is_empty()
        && t.server.is_none()
        && matches!(t.kind.as_str(), "movie" | "series")
        && t.id.strip_prefix("tt").is_some_and(|digits| {
            (1..=19).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        })
        && (missing_name(t) || missing_image(t))
}

fn fill(t: &mut Title, source: &Title) {
    if t.id != source.id || t.kind != source.kind {
        return;
    }
    if missing_name(t) && !missing_name(source) {
        t.name.clone_from(&source.name);
    }
    if t.art.is_empty() {
        t.art.clone_from(&source.art);
    }
    if t.poster.is_empty() {
        t.poster.clone_from(&source.poster);
    }
}

fn cards<'a>(d: &'a Data, page: &Page) -> impl Iterator<Item = &'a Title> {
    let rows: &[bool] = match page {
        Page::Home if Key::WatchingSort.value(d) == "SPLIT_UPCOMING" => &[false, true],
        Page::Home | Page::WatchList => &[false],
        Page::Upcoming => &[true],
        _ => &[],
    };
    let limit = if *page == Page::Home { 16 } else { 60 };
    rows.iter()
        .flat_map(move |&upcoming| recent(d, upcoming).into_iter().take(limit))
        .filter(|t| candidate(t))
}

impl Watching {
    fn bind(&mut self, d: &Data, page: &Page) -> bool {
        if !matches!(page, Page::Home | Page::WatchList | Page::Upcoming)
            || !Key::Watching.on(d)
            || d.active().needs_pin()
        {
            *self = Self::default();
            return false;
        }
        let viewer = Arc::downgrade(&d.active().viewer_lifetime);
        if self.slot != d.active_slot || !self.viewer.ptr_eq(&viewer) {
            *self = Self {
                viewer,
                slot: d.active_slot,
                ..Self::default()
            };
        }
        true
    }

    pub(super) fn tick(
        &mut self,
        ctx: &Context,
        pool: &Pool,
        store: &mut Store,
        page: &Page,
    ) -> Result<()> {
        let d = store.data();
        if !self.bind(d, page) {
            return Ok(());
        }
        super::successor::Query::poll(&mut self.successor, store)?;
        let d = store.data();
        if let Some(Ok(reply)) = Ticket::take(&mut self.pending)
            && (!missing_name(&reply) || !missing_image(&reply))
            && cards(d, page).any(|t| t.kind == reply.kind && t.id == reply.id)
        {
            store.edit(|d| {
                if let Some(t) = d
                    .active_mut()
                    .titles
                    .iter_mut()
                    .find(|t| t.kind == reply.kind && t.id == reply.id)
                {
                    fill(t, &reply);
                }
                Ok(())
            })?;
        }
        let d = store.data();
        let count = d.active().progress.len();
        // A snapshot can arrive after Home opens. Avoid re-sorting a large
        // history on each animation frame or retrying a failed ID in a loop.
        if self.pending.is_some() || self.successor.is_some()
            || self.idle.is_some_and(|(at, route, n)| {
                route == page.label() && n == count && at.elapsed() < Duration::from_secs(3)
            })
        {
            return Ok(());
        }
        self.idle = None;
        // Completed last-known episodes have already fallen out of cards().
        for t in super::successor::recent(d) {
            let key = format!("next:{}", t.key());
            if self.attempted.insert(key)
                && let Some(job) = super::successor::Query::start(ctx, pool, d, t)
            {
                self.successor = Some(job);
                return Ok(());
            }
        }
        for t in cards(d, page) {
            if self.attempted.contains(&t.key()) {
                continue;
            }
            let name = missing_name(t);
            let image = missing_image(t);
            let basic = Key::TmdbBasic.on(d);
            let art = Key::TmdbArt.on(d);
            let client = if name && basic || image && art {
                tmdb::Client::from_data(d).ok()
            } else {
                None
            };
            let addons: Vec<_> = d
                .addons()
                .iter()
                .filter(|a| a.allows("meta", &t.kind, &t.id))
                .take(2)
                .cloned()
                .collect();
            if client.is_none() && addons.is_empty() {
                continue;
            }
            self.attempted.insert(t.key());
            let mut card = Title {
                kind: t.kind.clone(),
                id: t.id.clone(),
                ..Default::default()
            };
            self.pending = Some(pool.submit(ctx, move |agent, alive| {
                if let Some(client) = client
                    && let Ok(source) = client.watching_preview(agent, &card.kind, &card.id)
                {
                    fill(&mut card, &source);
                    if !basic {
                        card.name.clear()
                    }
                    if !art {
                        card.art.clear();
                        card.poster.clear()
                    }
                }
                for addon in addons {
                    if (!name || !missing_name(&card)) && (!image || !missing_image(&card)) {
                        break;
                    }
                    tasks::check(alive)?;
                    if let Ok(source) = api::metadata(agent, &addon, &card.kind, &card.id) {
                        fill(&mut card, &source);
                    }
                }
                Ok(card)
            }));
            return Ok(());
        }
        self.idle = Some((Instant::now(), page.label(), count));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinno_windows::model::{Episode, Profile, Progress};

    fn history() -> Data {
        let mut d = Data::default();
        let title = Title {
            kind: "series".into(),
            id: "tt12345678".into(),
            name: "tt12345678".into(),
            episodes: vec![Episode {
                id: "original-video".into(),
                season: 2,
                number: 4,
                ..Default::default()
            }],
            ..Default::default()
        };
        let key = title.episode_key(&title.episodes[0]);
        d.active_mut().progress.insert(
            key,
            Progress {
                position_ms: 48_000,
                duration_ms: 900_000,
                updated_ms: 123,
                ..Default::default()
            },
        );
        d.active_mut().titles.push(title);
        d
    }

    #[test]
    fn fills_display_only_without_replacing_episode_keys_or_marking_sync_dirty() {
        let mut d = history();
        assert_eq!(cards(&d, &Page::Home).count(), 1);
        let source = Title {
            kind: "series".into(),
            id: "tt12345678".into(),
            name: "Sample show".into(),
            art: "backdrop".into(),
            poster: "poster".into(),
            metadata: true,
            provider: "other".into(),
            episodes: vec![Episode {
                id: "replacement".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut expected = d.clone();
        let t = &mut expected.active_mut().titles[0];
        t.name = source.name.clone();
        t.art = source.art.clone();
        t.poster = source.poster.clone();
        fill(&mut d.active_mut().titles[0], &source);
        assert!(d == expected);
        assert_eq!(cards(&d, &Page::WatchList).count(), 0);
        let t = recent(&d, false)[0];
        assert_eq!(t.episodes[t.resume_index(d.active())].id, "original-video");
    }

    #[test]
    fn preserves_existing_fields_and_rejects_different_identifiers() {
        let mut d = history();
        let t = &mut d.active_mut().titles[0];
        t.art = "original".into();
        let mut source = Title {
            kind: "movie".into(),
            id: t.id.clone(),
            name: "Different".into(),
            art: "other".into(),
            ..Default::default()
        };
        fill(t, &source);
        assert!(missing_name(t));
        source.kind = t.kind.clone();
        source.id = "tt7777777".into();
        fill(t, &source);
        assert!(missing_name(t));
        source.id.clone_from(&t.id);
        t.name = "Arrived during lookup".into();
        fill(t, &source);
        assert_eq!(t.name, "Arrived during lookup");
        assert_eq!(t.art, "original");
    }

    #[test]
    fn excludes_hidden_completed_local_and_malformed_history() {
        let mut d = history();
        d.active_mut().hidden.insert("tt12345678".into());
        assert_eq!(cards(&d, &Page::Home).count(), 0);
        d.active_mut().hidden.clear();
        d.active_mut()
            .progress
            .values_mut()
            .next()
            .unwrap()
            .completed = true;
        assert_eq!(cards(&d, &Page::Home).count(), 0);
        let t = &mut d.active_mut().titles[0];
        t.provider = "local".into();
        assert!(!candidate(t));
        t.provider.clear();
        for id in [
            "tt",
            "tt2/1",
            "tt42:1:2",
            "tmdb:53",
            "srv1:12",
            "tt12?secret",
        ] {
            t.id = id.into();
            assert!(!candidate(t));
        }
    }

    #[test]
    fn resets_pending_scope_on_switch_replacement_and_lock() {
        let mut d = history();
        let mut state = Watching::default();
        assert!(state.bind(&d, &Page::Home));
        state.attempted.insert("series:tt12345678".into());
        assert!(state.bind(&d.clone(), &Page::WatchList));
        assert_eq!(state.attempted.len(), 1);
        d.profiles.push(Profile::new(2, "Other"));
        d.switch(2).unwrap();
        assert!(state.bind(&d, &Page::Home));
        assert!(state.attempted.is_empty());
        state.attempted.insert("series:tt12345678".into());
        d.active_mut().viewer_lifetime = Arc::new(());
        assert!(state.bind(&d, &Page::Home));
        assert!(state.attempted.is_empty());
        Key::Watching.set(&mut d, Some("false")).unwrap();
        assert!(!state.bind(&d, &Page::Home));
        Key::Watching.set(&mut d, Some("true")).unwrap();
        assert!(!state.bind(&d, &Page::Detail("series:tt12345678".into())));
        d.active_mut().locked = true;
        assert!(!state.bind(&d, &Page::Home));
    }
}
