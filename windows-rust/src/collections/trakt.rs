//! Public lists for the current folder draft. Drop the request when leaving
//! the picker, and recheck the viewer before displaying or accepting results.
use super::{editor::Change, *};
use kinno_windows::{
    integrations::public_lists::{Client, Order, Summary},
    tasks::{Pool, Ticket},
};

#[derive(Clone, Copy, PartialEq, Default)]
enum Feed {
    #[default]
    Trending,
    Popular,
    Search,
}

#[derive(Default)]
pub(super) struct Picker {
    client: Option<Client>,
    query: String,
    series: bool,
    feed: Feed,
    task: Option<Ticket<Vec<Summary>>>,
    lists: Vec<Summary>,
    empty: bool,
}

impl Picker {
    fn load(&mut self, ui: &Ui, pool: &Pool, feed: Feed, error: &mut String) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let query = self.query.trim().to_owned();
        self.lists.clear();
        self.feed = feed;
        self.empty = false;
        error.clear();
        if feed != Feed::Search {
            self.query.clear();
        } else if query.is_empty() {
            self.task = None;
            *error = "Enter a list name, ID or Trakt link.".into();
            focus::request("list-query");
            return;
        }
        self.task = Some(pool.submit(ui.ctx(), move |agent, alive| match feed {
            Feed::Trending => client.browse(agent, alive, Order::Trending),
            Feed::Popular => client.browse(agent, alive, Order::Popular),
            Feed::Search => client.find(agent, alive, &query),
        }));
    }

    pub fn show(&mut self, ui: &mut Ui, pool: &Pool, d: &Data, error: &mut String) -> Change {
        if let Some(client) = &self.client {
            if let Err(reason) = client.check_profile(d.active()) {
                self.task = None;
                self.lists.clear();
                note(ui, &reason, ERROR);
                return Change::None;
            }
        } else {
            match Client::from_profile(d.active()) {
                Ok(client) => {
                    self.client = Some(client);
                    self.load(ui, pool, Feed::Trending, error);
                }
                Err(reason) => {
                    note(ui, &reason, FG);
                    let r = slot(ui, 52.);
                    return if text_button(
                        ui,
                        "list-connect",
                        rect(r.left(), r.top(), 184., 48.),
                        "Connect Trakt",
                        Tone::Primary,
                    ) {
                        Change::Connect
                    } else {
                        Change::None
                    };
                }
            }
        }
        if let Some(result) = Ticket::take(&mut self.task) {
            match result {
                Ok(lists) => {
                    self.empty = lists.is_empty();
                    self.lists = lists;
                }
                Err(reason) => *error = reason,
            }
            ui.ctx().request_repaint();
        }

        let r = slot(ui, 62.);
        let width = if r.width() < 440. { 92. } else { 118. };
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            focus::request("list-query")
        }
        let resp = edit_line(
            ui,
            "list-query",
            rect(r.left(), r.top() + 4., r.width() - width - 10., 48.),
            &mut self.query,
            "List name, ID or link",
            false,
            false,
        );
        if resp.changed() {
            self.task = None;
            self.lists.clear();
            self.feed = Feed::Search;
            self.empty = false;
            error.clear();
        }
        if text_button(
            ui,
            "list-search",
            rect(r.right() - width, r.top() + 4., width, 48.),
            "Search",
            Tone::Primary,
        ) || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            self.load(ui, pool, Feed::Search, error);
        }
        let r = slot(ui, 56.);
        let w = ((r.width() - 8.) / 2.).min(164.);
        for (pos, feed, id, label) in [
            (0., Feed::Trending, "list-trending", "Trending"),
            (1., Feed::Popular, "list-popular", "Popular"),
        ] {
            if text_button(
                ui,
                id,
                rect(r.left() + pos * (w + 8.), r.top() + 3., w, 44.),
                label,
                if self.feed == feed {
                    Tone::Selected
                } else {
                    Tone::Neutral
                },
            ) {
                self.load(ui, pool, feed, error);
            }
        }
        caption(ui, "Add titles from a public list");
        let r = slot(ui, 59.);
        let w = (r.width() - 8.) / 2.;
        for (is_show, id, label) in [
            (false, "list-movies", "Movies"),
            (true, "list-series", "Series"),
        ] {
            let x = if is_show { r.right() - w } else { r.left() };
            if text_button(
                ui,
                id,
                rect(x, r.top() + 3., w, 45.),
                label,
                if self.series == is_show {
                    Tone::Selected
                } else {
                    Tone::Neutral
                },
            ) {
                self.series = is_show;
                if !self.lists.is_empty() {
                    error.clear();
                }
            }
        }
        if !error.is_empty() {
            note(ui, error, ERROR);
        }
        if self.task.is_some() {
            note(ui, "Loading public lists…", DIM);
        } else if self.lists.is_empty() {
            if !error.is_empty() {
                let r = slot(ui, 56.);
                if click(
                    ui,
                    "list-retry",
                    rect(r.left(), r.top() + 4., 128., 46.),
                    "Retry",
                    Icon::Retry,
                    true,
                    Tone::Neutral,
                ) {
                    self.load(ui, pool, self.feed, error)
                }
            } else if self.empty {
                note(
                    ui,
                    "No public lists found. Try a different name or choose Trending.",
                    DIM,
                );
            } else {
                note(ui, "Search by name or paste a public Trakt list link.", DIM);
            }
        }
        for item in &self.lists {
            let mut detail = if item.owner.is_empty() {
                format!("List {}", item.id)
            } else {
                item.owner.clone()
            };
            if let Some(n) = item.count {
                detail.push_str(&format!("   ·   {n} total"))
            }
            let r = slot(ui, 70.);
            if row(
                ui,
                &format!("list-add-{}", item.id),
                r,
                &item.title,
                &detail,
                Some(Icon::Plus),
                None,
            )
            .clicked()
            {
                return Change::Add(item.source(self.series));
            }
        }
        Change::None
    }
}
