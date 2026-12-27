//! One durable playback reservation at a time. The grant is specific to the
//! measured session, viewer and account. No startup or manual-queue drain.
use super::*;
use integrations::actions;
use kinno_windows::storage::Save;

#[derive(Default)]
pub(crate) struct Delivery {
    reserving: Option<Save<Job>>,
    running: Option<Ticket<Reply>>,
    acknowledging: Option<Save<Outcome>>,
    account: Option<(u8, Provider)>,
}
impl Delivery {
    fn idle(&self) -> bool {
        self.reserving.is_none() && self.running.is_none() && self.acknowledging.is_none()
    }

    /// The event loop is gone. Give this session's last measured stop and any
    /// in-flight receipt a bounded chance to finish. Never replay a saved queue.
    pub fn finish(&mut self, store: &mut Store, pool: &Pool) {
        if self.idle() && actions::automatic_ready(store.data().active()).is_none() {
            return;
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(2500);
        let ctx = Context::default();
        while std::time::Instant::now() < deadline {
            if store.poll_save() && (self.tick(&ctx, store, pool).is_err() || self.idle()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        // A timeout retains the durable reservation for review.
        *self = Self::default();
    }

    pub fn tick(&mut self, ctx: &Context, store: &mut Store, pool: &Pool) -> Result<()> {
        if store.saving() {
            return Ok(());
        }
        let data = store.data();
        if data.active().needs_pin()
            || self.account.is_some_and(|(slot, p)| {
                slot != data.active_slot || !actions::automatic(data.active(), p)
            })
        {
            *self = Self::default();
            return Ok(());
        }
        if let Some(outcome) = Save::take(&mut self.acknowledging) {
            self.account = None;
            match outcome {
                Ok(Outcome::Sent) => {}
                Ok(Outcome::Failed(_)) => {
                    return Err("Playback update paused. Review changes in Watch trackers.".into());
                }
                _ => return Err("Check the tracker before retrying this playback update.".into()),
            }
        }
        if let Some(reply) = Ticket::take(&mut self.running) {
            let Ok(reply) = reply else {
                self.account = None;
                return Err("Check the tracker before retrying this playback update.".into());
            };
            self.acknowledging = Some(store.save_later(move |d| reply.apply(d.active_mut())));
        } else if let Some(result) = Save::take(&mut self.reserving) {
            let job = result.map_err(|_| {
                self.account = None;
                actions::suspend_automatic(store.data().active());
                "Couldn't save the playback update. Review changes in Watch trackers.".to_string()
            })?;
            // A disk receipt, a matching profile and the job's live permission
            // are all required before the first network request.
            self.running = Some(pool.submit(ctx, move |agent, alive| job.run(agent, alive)));
        } else if self.idle() {
            let Some(provider) = actions::automatic_ready(store.data().active()) else {
                return Ok(());
            };
            self.account = Some((store.data().active_slot, provider));
            self.reserving = Some(
                store.save_later(move |d| actions::reserve_automatic(d.active_mut(), provider)),
            );
        } else {
            return Ok(());
        }
        ctx.request_repaint();
        Ok(())
    }
}
