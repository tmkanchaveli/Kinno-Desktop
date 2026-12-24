//! Dispatch only after the owner has unlocked a profile. An invitation
//! never joins a room, changes playback or sends a request by itself.
use super::*;
use kinno_windows::instance::{Route, route};

impl App {
    pub(super) fn activate(&mut self, ctx: &Context, raw: &str) -> Result<()> {
        match route(raw)? {
            Route::Callback(returned) => {
                self.trackers
                    .accept(ctx, &mut self.store, &self.pool, returned)?;
                self.go(Page::Trackers);
                focus::request(self.trackers.after_return());
            }
            Route::Addon(address) => {
                if self.store.data().active().inherited_addons {
                    return Err("Open the profile that manages these add-ons.".into());
                }
                self.go(Page::Addons);
                self.connections.offer(&address)
            }
            Route::Downloads => self.go(Page::Downloads),
            Route::Party(code) => {
                self.invitation = Some((self.store.data().active_slot, code, Instant::now()));
                self.notify("Watch Party link ready. Open the video to review the invitation.");
            }
            Route::Meta { kind, id } => {
                let d = self.store.data();
                let key = format!("{kind}:{id}");
                let key = if browse::find(d, &key).is_some() {
                    key
                } else if let Some(title) = d
                    .active()
                    .titles
                    .iter()
                    .find(|t| t.kind == kind && t.external_ids.contains(&id))
                {
                    title.key()
                } else {
                    // Unknown title links require a configured metadata reader.
                    // A URL never supplies a network destination or stream.
                    let tmdb = id.starts_with("tmdb:") && kinno_windows::tmdb::configured(d);
                    let provider = if tmdb {
                        "tmdb".to_owned()
                    } else {
                        d.addons()
                            .iter()
                            .find(|a| a.allows("meta", &kind, &id))
                            .ok_or(
                                "This title is unavailable. Check your metadata providers first.",
                            )?
                            .identity()
                    };
                    let title = Title {
                        kind,
                        id,
                        provider,
                        name: "Finding title…".into(),
                        ..Default::default()
                    };
                    self.store.link_title(title);
                    key
                };
                self.go(Page::Detail(key))
            }
        }
        Ok(())
    }
    pub(super) fn offer_invitation(&mut self, player: &mut Player) {
        if let Some((slot, code, seen)) = self.invitation.take()
            && slot == self.store.data().active_slot
            && seen.elapsed() < Duration::from_secs(600)
        {
            player.offer_invitation(code)
        }
    }
}
