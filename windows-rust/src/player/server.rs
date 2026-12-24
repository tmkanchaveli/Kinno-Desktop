//! A media-server edition owns one cancellable negotiation and one reader.
//! A different edition, viewer or connection invalidates the request. Track
//! changes keep position and pause intent, without storing private server IDs.
use super::*;
use kinno_windows::servers::{PlayMethod, Playback, Prepared, Reporter, Request};

#[derive(Default)]
pub(super) struct Transport {
    pub(super) info: Option<Playback>,
    request: Option<Request>,
    retry: bool,
}
impl Transport {
    pub(super) fn revoked(&self) -> bool {
        self.request.as_ref().is_some_and(Request::revoked)
            || self.info.as_ref().is_some_and(Playback::revoked)
    }
    pub(super) fn explicit_retry(&mut self, p: &Profile) -> Result<()> {
        if let Some(request) = &self.request
            && self.revoked()
        {
            self.request = Some(request.explicit_retry(p)?);
            self.retry = false;
            self.info = None;
        }
        Ok(())
    }
    pub(super) fn adaptive(&self) -> Option<&Playback> {
        self.info
            .as_ref()
            .filter(|p| p.method != PlayMethod::DirectPlay)
    }
    pub(super) fn has_audio(&self) -> bool {
        self.adaptive().is_some_and(|p| p.audio.len() > 1)
    }
    pub(super) fn burned(&self) -> bool {
        self.adaptive()
            .is_some_and(|p| p.burn_in.iter().any(|t| t.selected))
    }
    pub(super) fn metrics(&self) -> serde_json::Value {
        let Some(p) = &self.info else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "method": p.method.label(),
            "fallback": self.retry,
            "audio": p.audio.iter().find(|t| t.selected).map(|t| t.index),
            "caption": p.burn_in.iter().find(|t| t.selected).map(|t| t.index),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_preserves_valid_transport_and_rejects_a_retired_viewer() {
        let mut p = Profile::new(1, "Synthetic");
        let mut transport = Transport {
            request: Some(Request::for_profile(&p).unwrap()),
            retry: true,
            ..Default::default()
        };
        transport.explicit_retry(&p).unwrap();
        assert!(transport.retry && !transport.revoked());
        p.viewer_lifetime = std::sync::Arc::new(());
        assert!(transport.revoked());
        assert!(transport.explicit_retry(&p).is_err());
        assert!(transport.revoked());
    }
}

impl Player {
    pub(super) fn negotiate(&mut self, ctx: &Context, d: &Data) -> Result<Option<Prepared>> {
        if self.negotiating.is_some() {
            return kinno_windows::tasks::Ticket::take(&mut self.negotiating).transpose();
        }
        let target = self.sources[self.index]
            .server
            .as_ref()
            .ok_or("Choose a server edition.")?
            .clone();
        let start = self.intent.start;
        let request = match &self.transport.request {
            Some(r) => {
                r.check_viewer(d.active())?;
                r.clone()
            }
            None => {
                // Retain the same access flag even when initial negotiation
                // fails before a Playback can be returned.
                let request = Request::for_profile(d.active())?;
                self.transport.request = Some(request.clone());
                request
            }
        };
        let c = target
            .item
            .active(d.active())
            .cloned()
            .ok_or("Reconnect the media server or enable this library.")?;
        self.negotiating = Some(self.pool.submit(ctx, move |agent, alive| {
            c.prepare_with(agent, &target, start, &request, alive)
        }));
        Ok(None)
    }
    pub(super) fn prepare_server(
        &mut self,
        ctx: &Context,
        d: &Data,
        options: &mut mpv::Options,
    ) -> Result<Option<String>> {
        let Some(prepared) = self.negotiate(ctx, d)? else {
            return Ok(None);
        };
        prepared.check_profile(d.active())?;
        // The reporter owns the network reader. If it cannot start, its
        // loopback stream and subtitle links are no longer usable.
        self.reporting = Some(Reporter::new(prepared.report)?);
        self.transport.info = Some(prepared.info);
        if self.transport.burned() {
            // Server-composited image subtitles must never overlap another track.
            options.subtitles = "none".into();
            options.secondary_subtitles.clear();
            options.forced = false;
            options.restore_sub = None;
            options.external_subs.clear();
        } else {
            let first = options.external_subs.len();
            options
                .external_labels
                .extend((first..).zip(prepared.subtitle_labels));
            options.external_subs.extend(prepared.subtitles);
        }
        Ok(Some(prepared.uri))
    }
    pub(super) fn retry_transport(&mut self) -> bool {
        if self.opened || self.transport.retry || self.transport.revoked() {
            return false;
        }
        let Some(next) = self.transport.info.as_ref().and_then(Playback::fallback) else {
            return false;
        };
        self.transport.request = Some(next);
        self.transport.retry = true;
        self.reopen(self.index);
        true
    }
    fn switch_server_track(&mut self, next: Result<Request>, audio: bool) {
        let request = match next {
            Err(e) => {
                self.warning = Some(e);
                return;
            }
            Ok(r) => r,
        };
        // This is an explicit request to keep the edition. A rejected track
        // must not silently open a different cut.
        self.transport.request = Some(request);
        self.remember_tracks();
        if audio {
            self.intent.audio_track = None;
            self.intent.audio = None;
        } else {
            self.online.cancel();
            self.intent.sub = Some("none".into());
            self.intent.sub_track = None;
            self.last_sub = None;
        }
        self.select(self.index);
    }
    pub(super) fn cycle_server_audio(&mut self) -> bool {
        let Some(info) = self.transport.adaptive().filter(|p| p.audio.len() > 1) else {
            return false;
        };
        let n = info
            .audio
            .iter()
            .position(|t| t.selected)
            .map_or(0, |n| (n + 1) % info.audio.len());
        self.switch_server_track(info.switch_audio(info.audio[n].index), true);
        true
    }
    pub(super) fn stop_burn_in(&mut self) -> bool {
        if !self.transport.burned() {
            return false;
        }
        if let Some(info) = self.transport.adaptive() {
            self.switch_server_track(info.switch_subtitle(None), false);
        }
        true
    }
    /// Returns true when the menu is complete or the player has changed.
    pub(super) fn server_tracks(
        &mut self,
        ui: &mut Ui,
        audio: bool,
        filter: bool,
        d: &Data,
    ) -> bool {
        let Some(info) = self.transport.adaptive() else {
            return false;
        };
        let tracks = if audio { &info.audio } else { &info.burn_in };
        if tracks.is_empty() || (audio && tracks.len() < 2) {
            return false;
        }
        let burned = self.transport.burned();
        if !audio && burned {
            let r = slot(ui, 48.);
            if row(ui, "sub-off", r, "Off", "", None, Some(false)).clicked() {
                self.stop_burn_in();
                return true;
            }
        }
        let mut visible = false;
        for t in tracks {
            if !audio
                && filter
                && !t.selected
                && ![Pref::Subtitles, Pref::SubFallback].iter().any(|k| {
                    let lang = k.value(d);
                    !lang.is_empty()
                        && !t.language.is_empty()
                        && mpv::language(&t.language)
                            == mpv::language(&if lang == "device" {
                                system_language()
                            } else {
                                lang.into()
                            })
                })
            {
                continue;
            }
            if !visible {
                caption(
                    ui,
                    if audio {
                        "From the server"
                    } else {
                        "In the picture"
                    },
                );
                visible = true;
            }
            let id = format!("server-{}-{}", if audio { "audio" } else { "sub" }, t.index);
            let label = if t.label == t.language && !t.language.is_empty() {
                menus::language_name(&t.language)
            } else {
                t.label.clone()
            };
            let r = slot(ui, 49.);
            if row(ui, &id, r, &label, "", None, Some(t.selected)).clicked() {
                if t.selected {
                    self.dismiss();
                } else {
                    let next = if audio {
                        info.switch_audio(t.index)
                    } else {
                        info.switch_subtitle(Some(t.index))
                    };
                    self.switch_server_track(next, audio);
                }
                return true;
            }
        }
        if visible && (audio || !burned) {
            note(ui, "Switching keeps your place.", DIM);
        }
        if burned && !audio {
            if filter {
                let r = slot(ui, 49.);
                if text_button(
                    ui,
                    "show-other-tracks",
                    r,
                    "Show all languages",
                    Tone::Neutral,
                ) {
                    self.show_all_tracks = true;
                    focus::request("sub-off");
                }
            }
            note(ui, "Turn off for text, style or timing controls.", DIM);
            return true;
        }
        false
    }
    pub(super) fn server_detail(&self, ui: &mut Ui) {
        let Some(info) = self.transport.info.as_ref() else {
            return;
        };
        let detail = match info.method {
            PlayMethod::DirectPlay => "The original file is playing.",
            PlayMethod::DirectStream => "The server is repackaging the stream.",
            PlayMethod::Transcode if self.transport.retry => {
                "Direct play failed. The server is converting this edition."
            }
            PlayMethod::Transcode if self.transport.burned() => {
                "The server is adding captions to the picture."
            }
            PlayMethod::Transcode => "The server is converting this edition.",
        };
        caption(ui, info.method.label());
        note(ui, detail, DIM);
    }
}
