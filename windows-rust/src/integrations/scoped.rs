//! Read-only worker requests use the same per-account lease, origin guard,
//! authorization and credential rotation as explicit tracker sync.
use super::*;

pub(super) struct Read<T> {
    job: Job,
    value: Result<T>,
    retry_ms: u64,
}

impl Job {
    pub(super) fn environment(&self) -> Result<()> {
        if cfg!(test)
            && !self
                .login
                .fixture
                .as_deref()
                .is_some_and(|u| u.starts_with("http://127.0.0.1:"))
        {
            return Err(STALE.into());
        }
        if self.login.fixture.is_some() != net::isolated() && !cfg!(test) {
            return Err("Tracker credentials belong to a different environment.".into());
        }
        Ok(())
    }
    pub(super) fn read_only<T>(
        mut self,
        agent: &ureq::Agent,
        alive: &AtomicBool,
        request: impl FnOnce(&mut Client<'_>) -> Result<T>,
    ) -> Result<Read<T>> {
        tasks::check(alive)?;
        self.environment()?;
        let mut client = Client::new(agent, alive, self.scope.provider, &mut self.login);
        let value = client.verify().and_then(|()| request(&mut client));
        tasks::check(alive)?;
        let retry_ms = client.retry_ms;
        Ok(Read {
            job: self,
            value,
            retry_ms,
        })
    }
}

impl<T> Read<T> {
    pub(super) fn apply(self, p: &mut Profile) -> Result<T> {
        self.job.scope.check(p)?;
        let tracker = &mut p.tracking;
        let provider = self.job.scope.provider;
        let account = tracker.accounts.get_mut(&provider).ok_or(MISSING)?;
        if account.login.subject != self.job.login.subject
            || account.login.fixture != self.job.login.fixture
        {
            return Err(STALE.into());
        }
        // A verified refresh can rotate credentials before a later page fails.
        if account.login != self.job.login || account.retry_ms != self.retry_ms {
            account.login = self.job.login;
            account.retry_ms = self.retry_ms;
            tracker.bump(provider);
        }
        self.value
    }
}
