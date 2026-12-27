//! Save the title, library membership and search history in the same
//! transaction. Never navigate on a late response to an abandoned search.
use super::{App, Page, Pref, Progress, browse, now};
use kinno_windows::{providers, servers, storage::Save, sync::Replica};

pub(super) enum Change {
    Saved(bool),
    Open { key: String, query: String },
    Watched,
}

impl App {
    pub(super) fn finish_library_change(&mut self) {
        match Save::take(&mut self.library_change) {
            Some(Err(e)) => self.notify(e),
            Some(Ok(Change::Saved(true))) => self.notify("Saved to Library"),
            Some(Ok(Change::Saved(false))) => self.notify("Removed from Library"),
            Some(Ok(Change::Open { key, query }))
                if self.nav.current == Page::Search && self.browse.query.trim() == query =>
            {
                self.go(Page::Detail(key))
            }
            _ => {}
        }
    }

    pub(super) fn save_title(&mut self, key: String) {
        self.library_change = Some(self.store.save_later(move |d| {
            let p = d.active_mut();
            if let Some(t) = p.hits.iter().find(|t| t.key() == key).cloned() {
                providers::update_title(p, t);
            }
            let save = !p.saved.contains(&key);
            Replica::saved(p, &key, save);
            Ok(Change::Saved(save))
        }));
    }

    pub(super) fn open_result(&mut self, key: String) {
        let query = self.browse.query.trim().to_owned();
        self.library_change = Some(self.store.save_later(move |d| {
            if let Some(t) = d.active().hits.iter().find(|t| t.key() == key).cloned() {
                providers::update_title(d.active_mut(), t);
            }
            if query.chars().count() >= 2 && Pref::History.on(d) {
                let items = &mut d.active_mut().history;
                let normalized = browse::catalog::search_key(&query);
                items.retain(|h| browse::catalog::search_key(h) != normalized);
                items.insert(0, query.clone());
                items.truncate(10);
            }
            Ok(Change::Open { key, query })
        }));
    }

    pub(super) fn toggle_watched(&mut self, key: String, index: usize) {
        let time = now();
        self.library_change = Some(self.store.save_later(move |d| {
            let unavailable = "This title isn't available.";
            let title = browse::find(d, &key).ok_or(unavailable)?;
            let ep = title.episodes.get(index).ok_or(unavailable)?;
            let video = title.episode_key(ep);
            let server = servers::Item::parse(&ep.id).map(|_| ep.id.clone());
            let mut item: Progress = title
                .episode_progress(d.active(), ep)
                .cloned()
                .unwrap_or_default();
            item.completed = !item.completed;
            item.position_ms = if item.completed { item.duration_ms } else { 0 };
            item.updated_ms = time;
            let marked = item.completed;
            let p = d.active_mut();
            if p.record(&video, item)
                && let Some(id) = server
            {
                p.server_marks.insert(id, marked);
            }
            Ok(Change::Watched)
        }));
    }
}
