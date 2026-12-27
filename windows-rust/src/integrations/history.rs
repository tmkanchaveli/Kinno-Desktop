//! Explicit refresh of the active progress source only. Never modify the
//! Library selector, stage account writes, or import a tracker list here.
use super::*;
use crate::sync::Session;

struct Viewer {
    lifetime: Lifetime,
    requested: Option<Provider>,
    identity: crate::profiles::Identity,
}
enum Request {
    Tracker(super::Job),
    Kinno(Session, Viewer),
}
pub struct Job(Request);
type Merge = Box<dyn FnOnce(&mut Profile) -> Result<usize> + Send>;
enum Answer {
    Tracker(Provider, Box<scoped::Read<Snapshot>>),
    Kinno(Box<Viewer>, Merge),
}
pub struct Reply(Answer);

impl Job {
    pub fn progress(&self) -> Option<SyncProgress> {
        match &self.0 {
            Request::Tracker(job) => job.progress(),
            Request::Kinno(..) => None,
        }
    }
    pub fn new(p: &Profile) -> Result<Self> {
        if p.needs_pin() {
            return Err(STALE.into());
        }
        if p.tracking.effective_progress().is_none()
            && (p.identity.managed || !p.identity.owner.is_empty())
            && !p
                .account
                .as_ref()
                .is_some_and(|account| p.identity.accepts(account))
        {
            return Err(STALE.into());
        }
        Ok(Self(match p.tracking.effective_progress() {
            Some(provider) => Request::Tracker(super::Job::sync(p, provider)?),
            None => Request::Kinno(
                Session::start(p).map_err(|error| {
                    if p.tracking.progress.is_some() {
                        "Reconnect or reselect this tracker, or enable Kinno progress sync first."
                            .to_owned()
                    } else {
                        error
                    }
                })?,
                Viewer {
                    lifetime: p.tracking.lifetime.clone(),
                    requested: p.tracking.progress,
                    identity: p.identity.clone(),
                },
            ),
        }))
    }
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        Ok(Reply(match self.0 {
            Request::Tracker(mut job) => {
                let provider = job.scope.provider;
                let super::Request::Sync(plan) = &mut job.request else {
                    return Err(STALE.into());
                };
                let trakt = plan.trakt.take();
                Answer::Tracker(
                    provider,
                    Box::new(
                        job.read_only(agent, alive, |client| client.read_history(trakt.as_ref()))?,
                    ),
                )
            }
            Request::Kinno(session, viewer) => {
                let apply = session.pull_history(agent, alive)?;
                Answer::Kinno(Box::new(viewer), Box::new(apply))
            }
        }))
    }
}
impl Reply {
    /// Returns the number of local positions advanced or added. An empty
    /// snapshot or an unchanged timeline is a successful refresh with zero.
    pub fn apply(self, p: &mut Profile) -> Result<usize> {
        self.merge(p, false).map(|(updated, _)| updated)
    }
    /// Newly advanced positions and ambiguous titles left untouched.
    pub fn apply_summary(self, p: &mut Profile) -> Result<(usize, usize)> {
        self.merge(p, true)
    }
    // Only the History screen can report skipped titles. Callers that only
    // accept a count retain the original all-or-nothing behavior.
    fn merge(self, p: &mut Profile, can_report_skips: bool) -> Result<(usize, usize)> {
        match self.0 {
            Answer::Tracker(provider, read) => {
                if p.tracking.effective_progress() != Some(provider) {
                    return Err(STALE.into());
                }
                let mut snapshot = read.apply(p)?;
                choices::prepare(p, provider, &mut snapshot)?;
                let result = project_feed(
                    p,
                    &snapshot,
                    false,
                    true,
                    can_report_skips && provider == Trakt,
                )?;
                if provider == Trakt
                    && let Some(state) = &snapshot.trakt
                {
                    let account = p.tracking.accounts.get_mut(&provider).ok_or(STALE)?;
                    // Projection can also discover conflicting IDs after the
                    // episode check. Retain the last complete snapshot, but
                    // do not replay it indefinitely when activity is unchanged.
                    account.trakt_retry = result.1 > 0 || !state.deferred.is_empty();
                    if account.trakt_retry {
                        return Ok(result);
                    }
                    let saved = Some(ArcSnapshot(Arc::new(snapshot)));
                    if account.snapshot.is_some() {
                        account.snapshot = saved;
                    } else {
                        account.trakt_history = saved;
                    }
                }
                Ok(result)
            }
            Answer::Kinno(viewer, apply) => {
                if p.tracking.effective_progress().is_some()
                    || p.tracking.progress != viewer.requested
                    || p.identity != viewer.identity
                    || !Arc::ptr_eq(&viewer.lifetime.0, &p.tracking.lifetime.0)
                {
                    return Err(STALE.into());
                }
                apply(p).map(|n| (n, 0))
            }
        }
    }
}
