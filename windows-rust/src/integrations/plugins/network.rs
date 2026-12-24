//! Manifest inspection and package download are separate user actions.
//! The latter consumes the immutable reviewed snapshot and never re-reads
//! the manifest or changes any profile from a worker thread.
use super::*;
use std::{
    io::Read,
    time::{Duration, Instant},
};

const EXPIRED: &str = "This repository review expired. Review it again.";
const INVALID_CODE: &str = "The downloaded plugin is invalid. The installed version is unchanged.";
const INTEGRITY: &str =
    "The plugin digest does not match the manifest. The installed version is unchanged.";
const RETRY: &str = "The plugin repository took too long. Try again.";

#[derive(Clone)]
pub struct Review {
    scope: Scope,
    repository: Box<Repository>,
    deadline: Instant,
    update: bool,
}

impl Review {
    pub fn repository(&self) -> &Repository {
        &self.repository
    }
    pub fn is_update(&self) -> bool {
        self.update
    }
}

enum Fetch {
    Inspect(Url, bool),
    Download(Box<Review>),
}
pub struct Job {
    scope: Scope,
    fetch: Fetch,
}
pub struct Reply {
    scope: Scope,
    stage: Stage,
}
enum Stage {
    Manifest(Box<Review>),
    Package(Box<Repository>),
}
pub enum Outcome {
    Review(Review),
    Installed(String),
}

fn read(
    agent: &ureq::Agent,
    alive: &AtomicBool,
    url: &Url,
    max: usize,
    deadline: Instant,
) -> Result<Vec<u8>> {
    tasks::check(alive)?;
    if agent.config().max_redirects() != 0 {
        return Err("Plugin requests cannot follow redirects.".into());
    }
    if cfg!(test) && !matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback()) {
        return Err("Use a loopback plugin fixture.".into());
    }
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(RETRY)?;
    let cap = Duration::from_secs(14);
    let timeout = agent
        .config()
        .timeouts()
        .global
        .unwrap_or(cap)
        .min(cap)
        .min(remaining);
    let mut response = agent
        .get(url.as_str())
        .config()
        .timeout_global(Some(timeout))
        .build()
        .call()
        .map_err(net::failure)?;
    let status = response.status().as_u16();
    net::status(status)?;
    if status != 200 {
        return Err(INVALID_CODE.into());
    }
    let expected = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|n| n.parse::<u64>().ok());
    if expected.is_some_and(|n| n > max as u64) {
        return Err(LIMIT.into());
    }
    let mut reader = response.body_mut().as_reader();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        tasks::check(alive)?;
        if Instant::now() > deadline {
            return Err(RETRY.into());
        }
        let n = reader
            .read(&mut chunk)
            .map_err(|_| "The plugin download was interrupted.")?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > max {
            return Err(LIMIT.into());
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    if bytes.is_empty() {
        return Err(INVALID_CODE.into());
    }
    Ok(bytes)
}

impl Job {
    pub fn inspect(p: &Profile, raw: &str) -> Result<Self> {
        check_local(p)?;
        let url = manifest::normalize(raw)?;
        if p.plugins
            .repositories
            .iter()
            .any(|r| r.manifest == url.as_str())
        {
            return Err("This repository is already saved. Review its updates instead.".into());
        }
        if p.plugins.repositories.len() >= MAX_REPOSITORIES {
            return Err(LIMIT.into());
        }
        Ok(Self {
            scope: Scope::capture(p)?,
            fetch: Fetch::Inspect(url, false),
        })
    }
    pub fn refresh(p: &Profile, repository: &str) -> Result<Self> {
        check_local(p)?;
        let r = p.plugins.repository(repository).ok_or(STALE)?;
        let url = manifest::normalize(&r.manifest)?;
        Ok(Self {
            scope: Scope::capture(p)?,
            fetch: Fetch::Inspect(url, true),
        })
    }
    pub fn install(p: &Profile, review: &Review) -> Result<Self> {
        check_local(p)?;
        review.scope.check(p)?;
        if Instant::now() > review.deadline {
            return Err(EXPIRED.into());
        }
        if review.update != p.plugins.repository(&review.repository.id).is_some() {
            return Err(STALE.into());
        }
        Ok(Self {
            scope: Scope::capture(p)?,
            fetch: Fetch::Download(Box::new(review.clone())),
        })
    }
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let stage = match self.fetch {
            Fetch::Inspect(url, update) => {
                let bytes = read(agent, alive, &url, 256 * 1024, deadline)?;
                let repository = manifest::parse(&url, &bytes)?;
                Stage::Manifest(Box::new(Review {
                    scope: self.scope.clone(),
                    repository: Box::new(repository),
                    update,
                    deadline: Instant::now() + Duration::from_secs(600),
                }))
            }
            Fetch::Download(review) => {
                if Instant::now() > review.deadline {
                    return Err(EXPIRED.into());
                }
                let mut repo = review.repository;
                let base = manifest::normalize(&repo.manifest)?;
                let mut budget = MAX_PACKAGE;
                for scraper in &mut repo.scrapers {
                    if !scraper.manifest_enabled || !scraper.compatible {
                        continue;
                    }
                    if budget == 0 {
                        return Err(LIMIT.into());
                    }
                    let url = manifest::code_url(&base, &scraper.filename)?;
                    if url.origin().ascii_serialization() != scraper.origin {
                        return Err(INVALID_CODE.into());
                    }
                    let bytes = read(agent, alive, &url, budget.min(MAX_CODE), deadline)?;
                    budget -= bytes.len();
                    let hash = digest(&bytes);
                    if scraper.expected_digest.as_ref().is_some_and(|d| d != &hash) {
                        return Err(INTEGRITY.into());
                    }
                    let code = String::from_utf8(bytes).map_err(|_| INVALID_CODE)?;
                    let body = code.trim_start_matches('\u{feff}').trim();
                    if body.is_empty() || body.starts_with('<') || code.contains('\0') {
                        return Err(INVALID_CODE.into());
                    }
                    scraper.code = Script(Arc::from(code));
                    scraper.digest = hash;
                }
                repo.updated_ms = now();
                Stage::Package(repo)
            }
        };
        tasks::check(alive)?;
        Ok(Reply {
            scope: self.scope,
            stage,
        })
    }
}

fn unchanged(a: &Scraper, b: &Scraper) -> bool {
    a.installed()
        && a.id == b.id
        && a.digest == b.digest
        && a.filename == b.filename
        && a.version == b.version
        && a.types == b.types
        && a.formats == b.formats
        && a.languages == b.languages
        && a.has_settings == b.has_settings
        && a.platforms == b.platforms
        && a.disabled_platforms == b.disabled_platforms
        && a.limited == b.limited
        && a.external_player == b.external_player
        && a.manifest_enabled == b.manifest_enabled
        && a.expected_digest == b.expected_digest
        && a.compatible == b.compatible
}

impl Reply {
    /// Call inside the owner's transactional Store::edit. Nothing is replaced
    /// until the entire approved package has passed validation and size checks.
    pub fn apply(self, p: &mut Profile) -> Result<Outcome> {
        self.scope.check(p)?;
        check_local(p)?;
        let mut repo = match self.stage {
            Stage::Manifest(review) => return Ok(Outcome::Review(*review)),
            Stage::Package(repo) => *repo,
        };
        let id = repo.id.clone();
        let slot = p.plugins.repositories.iter().position(|r| r.id == id);
        if let Some(index) = slot {
            let old = &p.plugins.repositories[index];
            let mut renewed = false;
            for s in &mut repo.scrapers {
                if let Some(prior) = old.scrapers.iter().find(|a| a.id == s.id) {
                    if unchanged(prior, s) {
                        s.enabled = prior.enabled;
                        s.network = prior.network;
                        s.schema = prior.schema.clone();
                        s.settings = prior.settings.clone();
                    } else if s.installed() {
                        renewed = true;
                    }
                    if let Some(pending) = &prior.pending
                        && pending.0 == s.digest
                    {
                        s.pending = Some(pending.clone())
                    }
                } else if s.installed() {
                    renewed = true
                }
            }
            repo.enabled = old.enabled;
            repo.network = old.network && !renewed;
            repo.consent = if renewed || old.scrapers.len() != repo.scrapers.len() {
                p.plugins.revision.wrapping_add(1)
            } else {
                old.consent
            };
        } else {
            // Approval installs the package only. Each executable entry and
            // each network permission starts disabled.
            repo.enabled = true;
            repo.consent = p.plugins.revision.wrapping_add(1);
        }
        let mut next = p.plugins.clone();
        match slot {
            Some(i) => next.repositories[i] = repo,
            None => next.repositories.push(repo),
        }
        next.bump();
        next.validate_size()?;
        p.plugins = next;
        Ok(Outcome::Installed(id))
    }
}
