//! One ordered writer. The UI reads the last committed snapshot while a
//! transaction is running. An error never publishes an optimistic change.
use super::{Arc, Data, IO, Path, Result, Store, persist};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) type Commit = Box<dyn FnOnce(&mut Store) + Send>;

/// A one-shot receipt, delivered only after the verified data is visible.
pub struct Save<T>(Receiver<Result<T>>);

impl<T> Save<T> {
    pub fn take(slot: &mut Option<Self>) -> Option<Result<T>> {
        let result = match slot.as_ref()?.0.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(IO.into()),
        };
        *slot = None;
        Some(result)
    }
}

pub(super) fn prepare<T>(
    root: &Path,
    current: &Data,
    change: impl FnOnce(&mut Data) -> Result<T>,
) -> Result<(Option<Arc<Data>>, T)> {
    let mut next = current.clone();
    let value = change(&mut next)?;
    if next == *current {
        return Ok((None, value));
    }
    persist(root, &next)?;
    Ok((Some(Arc::new(next)), value))
}

impl Store {
    pub(super) fn publish(&mut self, next: Option<Arc<Data>>) {
        let Some(next) = next else { return };
        if next.active_slot != self.data.active_slot
            || (next.active().needs_pin() && !self.data.active().needs_pin())
        {
            crate::integrations::actions::suspend_automatic(self.data.active());
        }
        self.data = next;
    }

    /// Serialize with checkpoints and explicit writes. The caller can leave
    /// the view or drop its receipt without cancelling an accepted save.
    pub fn save_later<T: Send + 'static>(
        &mut self,
        change: impl FnOnce(&mut Data) -> Result<T> + Send + 'static,
    ) -> Save<T> {
        let (send, receive) = mpsc::channel();
        if let Err(error) = self.finish_checkpoint() {
            let _ = send.send(Err(error));
            return Save(receive);
        }
        let current = Arc::clone(&self.data);
        let root = self.root.clone();
        // On thread creation failure the sender disconnects and the receipt
        // follows the same error path as a failed disk write.
        self.writing = std::thread::Builder::new()
            .name("save-changes".into())
            .spawn(move || -> Commit {
                let prepared = prepare(&root, &current, change);
                Box::new(move |store| {
                    let result = prepared.map(|(next, value)| {
                        store.publish(next);
                        value
                    });
                    let _ = send.send(result);
                })
            })
            .ok();
        Save(receive)
    }

    pub fn poll_save(&mut self) -> bool {
        if self.writing.as_ref().is_some_and(|job| !job.is_finished()) {
            return false;
        }
        self.finish_save();
        true
    }

    pub fn saving(&self) -> bool {
        self.writing.is_some() || self.pending.is_some()
    }

    pub(super) fn finish_save(&mut self) {
        if let Some(job) = self.writing.take()
            && let Ok(commit) = job.join()
        {
            commit(self);
        }
    }

    // Retain navigation, search or stream results that arrive mid-save.
    // Progress checkpoints only merge their delta and need no such barrier.
    pub(super) fn transient(&mut self) -> &mut Data {
        self.finish_save();
        Arc::make_mut(&mut self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::Key;
    use std::time::Duration;

    #[test]
    fn delayed_edit_is_off_the_render_thread_and_publishes_only_after_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let current = Key::Volume.number(store.data());
        let (started, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let caller = std::thread::current().id();
        let mut receipt = Some(store.save_later(move |d| {
            assert_ne!(std::thread::current().id(), caller);
            Key::Volume.set(d, Some("32"))?;
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok("saved")
        }));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!store.poll_save());
        assert!(Save::take(&mut receipt).is_none());
        assert_eq!(Key::Volume.number(store.data()), current);
        release.send(()).unwrap();
        store.finish_checkpoint().unwrap();
        assert_eq!(Save::take(&mut receipt).unwrap().unwrap(), "saved");
        assert_eq!(Key::Volume.number(store.data()), 32);
        assert_eq!(
            Key::Volume.number(Store::open(dir.path()).unwrap().data()),
            32
        );
    }

    #[test]
    fn failed_write_preserves_disk_and_ui_then_retry_and_switch_are_ordered() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store.edit(|d| d.add("Second")).unwrap();
        let file = dir.path().join(super::super::FILENAME);
        let before = std::fs::read(&file).unwrap();
        let hold = crate::test_store::deny_save(&file);
        let add = |d: &mut Data| {
            d.active_mut().history.push("isolated".to_string());
            Ok(())
        };
        let mut receipt = Some(store.save_later(add));
        store.finish_checkpoint().unwrap();
        assert!(Save::take(&mut receipt).unwrap().is_err());
        assert!(store.data().active().history.is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), before);
        drop(hold);
        let mut receipt = Some(store.save_later(add));
        store.edit(|d| d.switch(2)).unwrap();
        Save::take(&mut receipt).unwrap().unwrap();
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(reopened.data().profiles[0].history, ["isolated"]);
        assert!(reopened.data().active().history.is_empty());
    }

    #[test]
    fn ignored_receipt_never_discards_later_search_state_or_the_final_position() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let point = |ms| super::super::PlaybackSave {
            slot: 1,
            volume: 48,
            release: None,
            position: Some((
                "movie:title|ep".into(),
                crate::model::Progress {
                    position_ms: ms,
                    updated_ms: ms,
                    duration_ms: 90000,
                    ..Default::default()
                },
            )),
        };
        store.checkpoint(point(18000)).unwrap();
        drop(store.save_later(|d| {
            d.active_mut().saved.insert("movie:title".into());
            Ok(())
        }));
        store.retain_routes(["movie:title"].into_iter());
        assert_eq!(store.data().active().open_titles, ["movie:title"]);
        store.checkpoint(point(30000)).unwrap();
        drop(store.save_later(|d| Key::Volume.set(d, Some("51"))));
        drop(store);
        let reopened = Store::open(dir.path()).unwrap();
        let p = reopened.data().active();
        assert!(p.saved.contains("movie:title"));
        assert_eq!(p.progress["movie:title|ep"].position_ms, 30000);
        assert_eq!(Key::Volume.number(reopened.data()), 51);
    }
}
