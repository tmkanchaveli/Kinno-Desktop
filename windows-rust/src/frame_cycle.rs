//! Desktop events and player transitions. Keep input and rendering in App::update.
use super::*;

impl App {
    pub(super) fn receive_activations(&mut self, ctx: &Context, ready_for_files: bool) -> bool {
        // An activation during video, profile choice or import is delivered
        // when that workflow releases the window. The bounded inbox remains
        // owned by the same process, including across a profile unlock.
        let mut activated = false;
        if ready_for_files && self.forms.copying.is_none() {
            let messages = self.owner.messages();
            #[cfg(target_os = "macos")]
            let messages = messages.chain(shell::drain(ctx));
            for message in messages.collect::<Vec<_>>() {
                activated = true;
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                let batch = match message {
                    Activation::Media(path) => {
                        match Activation::new(Vec::new(), Some(&path))
                            .and_then(|_| self.open_file(&path))
                        {
                            Ok(()) => focus::request("play"),
                            Err(e) => self.notify(e),
                        }
                        continue;
                    }
                    Activation::Links(batch) => batch,
                };
                for raw in batch {
                    if let Err(e) = self.activate(ctx, &raw) {
                        self.notify(e)
                    }
                }
            }
        }
        activated
    }

    pub(super) fn release_inactive_views(&mut self) {
        if !matches!(
            self.nav.current,
            Page::Live | Page::Sports | Page::TvSettings
        ) {
            self.live.deactivate()
        }
        if self.nav.current != Page::Import {
            self.forms.copying = None
        }
        if self.nav.current != Page::Servers {
            self.servers.suspend()
        }
        if self.nav.current != Page::SkipServices {
            self.skipping = Default::default()
        }
        if self.nav.current != Page::Metadata {
            self.metadata = Default::default()
        }
        if !matches!(self.nav.current, Page::Posters | Page::Scores) {
            self.enrich = Default::default()
        }
        if self.nav.current != Page::Badges {
            self.badges = Default::default()
        }
        if self.nav.current != Page::Plugins {
            self.plugins = Default::default()
        }
        if self.nav.current != Page::Trackers {
            self.trackers.suspend()
        }
        if self.nav.current != Page::Cloud {
            self.cloud = Default::default()
        }
        if self.nav.current != Page::Peers {
            self.peers = Default::default()
        }
        if self.player.is_some() || !matches!(self.nav.current, Page::Sources(..)) {
            self.resolve = Default::default()
        }
        if self.nav.current != Page::History {
            self.history.suspend()
        }
    }

    pub(super) fn open_ready_trailer(&mut self) {
        if self.player.is_none()
            && let Page::Trailer(key) = &self.nav.current
        {
            if let Some(stream) = self.trailer.take()
                && let Some(t) = browse::find(self.store.data(), key)
            {
                let (id, name) = (t.id.clone(), t.name.clone());
                self.nav.back(self.store.data());
                let anchor = if focus::waiting_for("trailer-watch") {
                    "trailer-watch"
                } else {
                    "trailer"
                };
                match self.preview_video(id, name, stream.video) {
                    Ok(()) => {
                        self.return_to = Some(anchor.into());
                        if let Some(player) = &mut self.player {
                            player.trailer_id = Some(stream.id);
                            player.trailer_audio = stream.audio
                        }
                    }
                    Err(error) => self.notify(error),
                }
            }
        } else {
            self.trailer = Default::default()
        }
    }

    pub(super) fn player_action(&mut self, ctx: &Context, mut exit: Exit, mut action: Act) -> Act {
        if matches!(exit, Exit::ReloadEngine) {
            self.runtime = None;
            self.loading = Self::engine(ctx);
            ctx.request_repaint();
            exit = Exit::Stay;
        } else if matches!(exit, Exit::Stay) && self.player.is_some() {
            let delta = self.player.as_mut().and_then(Player::take_channel);
            let tune = if let Some(delta) = delta {
                Some(self.live.adjacent(ctx, &self.store, &self.pool, delta))
            } else {
                self.live
                    .take_tune()
                    .map(|r| r.map(|ch| Act::Tune(Box::new(ch))))
            };
            if let Some(result) = tune {
                match result {
                    Ok(a) => action = a,
                    Err(e) => self.notify(e),
                }
            }
        }
        if !matches!(exit, Exit::Stay) {
            ctx.request_repaint();
            self.live.stop_tuning();
            let trailer = self.player.as_ref().is_some_and(Player::is_trailer);
            if let Some(mut player) = self.player.take() {
                player.finish_tracking(&mut self.store);
                if let Exit::Choose(key, i) = &exit
                    && let Some(lookup) = player.take_lookup(*i)
                {
                    self.connections.adopt(key, *i, lookup);
                }
                if let Some(deck) = player.take_deck() {
                    self.browse.player_deck = deck
                }
                self.browse.home_deck.clear_pick();
                self.browse.detail_deck.clear_pick();
            }
            if !trailer
                && self.store.data().active().interrupted.is_some()
                && let Err(e) = self.store.edit(|d| {
                    d.active_mut().interrupted = None;
                    Ok(())
                })
            {
                self.notify(e)
            }
            if let Some(id) = self.return_to.take() {
                focus::request(id)
            }
            if matches!(exit, Exit::Account) {
                action = Act::Go(Page::Account)
            }
            if let Exit::Choose(key, i) = exit {
                if trailer {
                    if let Page::Detail(key) = &self.nav.current {
                        self.go(Page::Trailer(key.clone()));
                        self.trailer.error = Some("This trailer couldn't play here.".into());
                        focus::request("cancel-handoff");
                    }
                } else {
                    action = Act::Go(Page::Sources(key, i))
                }
            }
        }
        action
    }
}
