//! A requested tracker can outlive a login. An account-specific authorization
//! does not transfer to the next person signing in on that same viewer.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Binding {
    library: String,
    progress: String,
}
pub(super) fn fingerprint(login: &Login) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!(
            "{}\0{}",
            login.fixture.as_deref().unwrap_or_default(),
            login.subject
        ))
    )
}
impl Tracking {
    pub(super) fn remember_authority(&mut self, provider: Provider, login: Option<&Login>) {
        let id = login
            .filter(|l| !l.subject.is_empty())
            .map(fingerprint)
            .unwrap_or_default();
        self.authority.entry(provider).or_insert_with(|| Binding {
            library: id.clone(),
            progress: id,
        });
    }
    fn allowed(&self, provider: Provider, library: bool) -> bool {
        self.connected(provider)
            && self.authority.get(&provider).is_none_or(|binding| {
                let expected = if library {
                    &binding.library
                } else {
                    &binding.progress
                };
                !expected.is_empty()
                    && self
                        .accounts
                        .get(&provider)
                        .is_some_and(|a| fingerprint(&a.login) == *expected)
            })
    }
    pub fn effective_library(&self) -> Option<Provider> {
        self.library.filter(|&p| self.allowed(p, true))
    }
    pub fn effective_progress(&self) -> Option<Provider> {
        self.progress.filter(|&p| self.allowed(p, false))
    }
    pub(super) fn destination(&self, provider: Provider, library: bool) -> Result<()> {
        if !self.connected(provider) {
            return Err(MISSING.into());
        }
        if !self.allowed(provider, library) {
            return Err(if library {
                "Select Library again for this tracker account."
            } else {
                "Select Viewing progress again for this tracker account."
            }
            .into());
        }
        Ok(())
    }
    fn select(&mut self, provider: Option<Provider>, library: bool) -> Result<()> {
        let old = if library { self.library } else { self.progress };
        if self
            .lifetime
            .0
            .lock()
            .map_err(|_| STALE)?
            .iter()
            .any(|p| Some(*p) == old || Some(*p) == provider)
        {
            return Err("Wait for the tracker request to finish.".into());
        }
        if let Some(next) = provider {
            if !self.connected(next) {
                return Err(MISSING.into());
            }
            if old == provider && self.allowed(next, library) {
                return Ok(());
            }
            let id = fingerprint(&self.accounts.get(&next).ok_or(MISSING)?.login);
            let binding = self.authority.entry(next).or_insert_with(|| Binding {
                library: id.clone(),
                progress: id.clone(),
            });
            if library {
                binding.library = id
            } else {
                binding.progress = id
            }
        } else if old.is_none() {
            return Ok(());
        }
        if library {
            self.library = provider
        } else {
            if let Some(account) = old.and_then(|p| self.accounts.get_mut(&p)) {
                account.revoke_auto();
                account.reporting = None;
            }
            // A secondary grant cannot become primary, even for the same login.
            if let Some(account) = provider.and_then(|v| self.accounts.get_mut(&v)) {
                account.revoke_auto();
                account.additional = None;
                account.reporting = None;
            }
            self.progress = provider
        }
        if let Some(previous) = old {
            self.bump(previous)
        }
        if let Some(next) = provider
            && provider != old
        {
            self.bump(next)
        }
        Ok(())
    }
    pub fn select_progress(&mut self, provider: Option<Provider>) -> Result<()> {
        self.select(provider, false)
    }
    pub fn select_library(&mut self, provider: Option<Provider>) -> Result<()> {
        self.select(provider, true)
    }
}
