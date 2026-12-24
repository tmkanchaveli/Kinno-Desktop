//! One durable playback reservation at a time. The grant is specific to the
//! measured session, viewer and account. No startup or manual-queue drain.
use super::*;
use integrations::actions;

#[derive(Default)]
pub(crate) struct Delivery {
    running: Option<Ticket<Reply>>,
    account: Option<(u8,Provider)>,
}
impl Delivery {
    /// The event loop is gone. Give this session's last measured stop and any
    /// in-flight receipt a bounded chance to finish. Never replay a saved queue.
    pub fn finish(&mut self,store:&mut Store,pool:&Pool) {
        if self.running.is_none() && actions::automatic_ready(store.data().active()).is_none(){return}
        let deadline=std::time::Instant::now()+Duration::from_millis(2500);
        let ctx=Context::default();
        while std::time::Instant::now()<deadline {
            if self.tick(&ctx,store,pool).is_err() || self.running.is_none(){break}
            std::thread::sleep(Duration::from_millis(15));
        }
        // A timeout retains the durable reservation for review.
        *self=Self::default();
    }

    pub fn tick(&mut self,ctx:&Context,store:&mut Store,pool:&Pool)->Result<()> {
        let data=store.data();
        if data.active().needs_pin()||self.account.is_some_and(|(slot,p)|
            slot!=data.active_slot||!actions::automatic(data.active(),p)) {
            *self=Self::default();
            return Ok(())
        }
        if let Some(reply)=Ticket::take(&mut self.running) {
            self.account=None;
            let outcome=reply.and_then(|r|store.edit(|d|r.apply(d.active_mut())));
            match outcome {
                Ok(Outcome::Sent)=>{},
                Ok(Outcome::Failed(_))=>return Err("Playback update paused. Review changes in Watch trackers.".into()),
                _=>return Err("Check the tracker before retrying this playback update.".into()),
            }
        }
        if self.running.is_some(){return Ok(())}
        let Some(provider)=actions::automatic_ready(store.data().active()) else{return Ok(())};
        let job=store.edit(|d|actions::reserve_automatic(d.active_mut(),provider)).map_err(|_|{
            // A failed commit rolls back the reservation. Invalidate this
            // session so a repaint cannot retry the same failed save or send.
            actions::suspend_automatic(store.data().active());
            "Couldn't save the playback update. Review changes in Watch trackers.".to_string()
        })?;
        self.account=Some((store.data().active_slot,provider));
        self.running=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive)));
        ctx.request_repaint();
        Ok(())
    }
}
