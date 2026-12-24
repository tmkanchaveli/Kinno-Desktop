//! Playback staging and sending are independent grants. Only measured events
//! staged during a live automatic session can enter the background sender.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Default)]
pub(super) struct Gate(Arc<AtomicU64>);
impl PartialEq for Gate {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
#[derive(Clone)]
pub(super) struct Permit(Gate, u64);
impl Permit {
    pub(super) fn check(&self) -> Result<()> {
        if self.0.current() != self.1 {
            return Err("Automatic reporting stopped. Review the pending change.".into());
        }
        Ok(())
    }
}
impl Gate {
    pub(super) fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    fn cancel(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}
impl Account {
    pub(super) fn revoke_auto(&mut self) {
        self.gate.cancel();
        self.automatic = None;
        self.hold_auto();
    }
    pub(super) fn hold_auto(&mut self) {
        for change in &mut self.changes {
            change.automatic = None
        }
    }
}
/// Invalidate the departing viewer's live jobs and old recorders without
/// persisting runtime state or enabling a different viewer.
pub fn suspend_automatic(p: &Profile) {
    for account in p.tracking.accounts.values() {
        account.gate.cancel()
    }
}
pub fn automatic(p: &Profile, provider: Provider) -> bool {
    stamp(p, provider).is_some()
}
pub(super) fn stamp(p: &Profile, provider: Provider) -> Option<(String, u64)> {
    let account = p.tracking.accounts.get(&provider)?;
    let (id, grant) = account.automatic.as_ref()?;
    if id.is_empty() || &actions::grant(p, provider)?.id != grant {
        return None;
    }
    Some((id.clone(), account.gate.current()))
}
pub fn set_automatic(p: &mut Profile, provider: Provider, on: bool) -> Result<()> {
    let scope = Scope::new(p, provider)?;
    if on && automatic(p, provider) {
        return Ok(());
    }
    // Revocation must still work while an automatic job owns the lease.
    let _lease = if on { Some(scope.acquire()?) } else { None };
    let next = if on {
        let reporting = actions::grant(p, provider)
            .ok_or("Enable playback reporting for this account first.")?;
        Some((
            crate::instance::nonce().map_err(|_| "Unable to enable automatic reporting.")?,
            reporting.id.clone(),
        ))
    } else {
        None
    };
    let account = p.tracking.accounts.get_mut(&provider).ok_or(MISSING)?;
    if account.automatic != next {
        account.revoke_auto();
        account.automatic = next;
        p.tracking.bump(provider)
    }
    Ok(())
}
/// Only the unreserved head of the outbox is eligible. A manual change,
/// previously interrupted request or restored outbox never gains consent.
pub fn automatic_ready(p: &Profile) -> Option<Provider> {
    // Each account owns its own FIFO. The oldest eligible event wins,
    // with the primary breaking ties. A held queue never blocks another.
    p.tracking
        .accounts
        .keys()
        .copied()
        .filter_map(|v| ready(p, v).map(|at| (at, Some(v) != p.tracking.progress, v)))
        .min()
        .map(|(_, _, v)| v)
}
fn ready(p: &Profile, provider: Provider) -> Option<u64> {
    let account = p.tracking.accounts.get(&provider)?;
    let change = account.changes.front()?;
    let expected = change.automatic.as_ref()?;
    if account.reserved
        || account.retry_ms > now()
        || p.tracking.lifetime.0.lock().ok()?.contains(&provider)
    {
        return None;
    }
    if expected != &stamp(p, provider)?
        || change.grant.is_none()
        || !matches!(change.action, Action::Scrobble(..) | Action::Watched(true))
    {
        return None;
    }
    actions::can_send(p, provider, change).ok()?;
    Some(change.at_ms)
}
/// Call only inside Store::edit. Dispatch the returned job after durable
/// reservation. Failure or interrupted acknowledgement requires review.
pub fn reserve_automatic(p: &mut Profile, provider: Provider) -> Result<Job> {
    if ready(p, provider).is_none() {
        return Err("Review pending changes before sending.".into());
    }
    let gate = p
        .tracking
        .accounts
        .get(&provider)
        .ok_or(MISSING)?
        .gate
        .clone();
    let epoch = p
        .tracking
        .accounts
        .get(&provider)
        .and_then(|a| a.changes.front()?.automatic.as_ref())
        .ok_or(STALE)?
        .1;
    let permission = Permit(gate, epoch);
    permission.check()?;
    let mut job = Job::reserve_inner(p, provider, false, true)?;
    if let Request::Send(change) = job.request {
        job.request = Request::Automatic(change, permission);
    } else {
        return Err(STALE.into());
    }
    Ok(job)
}
