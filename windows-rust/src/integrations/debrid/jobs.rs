use super::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const LOCKED: &str = "Unlock this profile first.";
const OFF: &str = "Enable a connected debrid service first.";
const EXPIRED: &str = "This selection expired. Choose the source again.";
const FIXTURE: &str = "Use a fresh connection in the isolated review.";

// The proof covers profile replacements, Kinno account changes and edits to
// any resolver credential or filter. Do not retain a whole Profile in a job.
#[derive(Clone)]
pub(super) struct Scope {
    lifetime: super::super::Lifetime,
    provider: Provider,
    pub(super) activity: Arc<Budget>,
    session: std::sync::Weak<()>,
    credential: [u8; 32],
    fingerprint: [u8; 32],
}

impl PartialEq for Scope {
    fn eq(&self, other: &Self) -> bool {
        self.session.ptr_eq(&other.session)
            && Arc::ptr_eq(&self.lifetime.0, &other.lifetime.0)
            && self.credential == other.credential
            && self.fingerprint == other.fingerprint
    }
}
impl Eq for Scope {}
impl Scope {
    pub(super) fn accepts(&self, c: &Candidate) -> bool {
        c.checked.as_ref().is_none_or(|old| {
            self.session.ptr_eq(&old.session)
                && Arc::ptr_eq(&self.lifetime.0, &old.lifetime.0)
                && old.credential == self.credential
        })
    }
    pub(super) fn new(p: &Profile, provider: Provider) -> Result<Self> {
        if p.needs_pin() {
            return Err(LOCKED.into());
        }
        let mut hash = Sha256::new();
        hash.update([p.slot]);
        let mut add = |s: &str| {
            hash.update(s.len().to_le_bytes());
            hash.update(s.as_bytes())
        };
        for s in [&p.identity.owner, &p.identity.server, &p.identity.remote_id] {
            add(s)
        }
        if let Some(a) = &p.account {
            add(&a.base);
            add(&a.user);
            add(&a.device)
        }
        add(provider.id());
        add(setting(p, provider.key()));
        add(setting(p, &origin_key(provider)));
        let credential = hash.clone().finalize().into();
        let mut add = |s: &str| {
            hash.update(s.len().to_le_bytes());
            hash.update(s.as_bytes())
        };
        for (k, v) in p.settings.iter().filter(|(k, _)| k.starts_with("debrid_")) {
            add(k);
            add(v)
        }
        Ok(Self {
            lifetime: p.tracking.lifetime.clone(),
            activity: p.tracking.debrid.budget.clone(),
            session: Arc::downgrade(&p.tracking.debrid.session),
            provider,
            credential,
            fingerprint: hash.finalize().into(),
        })
    }
    pub(super) fn live(&self) -> Result<()> {
        self.session
            .upgrade()
            .map(|_| ())
            .ok_or_else(|| STALE.into())
    }
    fn check(&self, p: &Profile) -> Result<()> {
        if *self != Self::new(p, self.provider)? {
            return Err(STALE.into());
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Device {
    pub provider: Provider,
    pub code: String,
    pub url: String,
    pub expires_ms: u64,
    pub next_ms: u64,
    pub(super) interval_ms: u64,
    pub(super) client_id: String,
    pub(super) device_code: String,
    pub(super) scope: Arc<Scope>,
    pub(super) fixture: Option<String>,
}

#[derive(Clone)]
pub(super) enum Link {
    Torbox {
        kind: &'static str,
        id: String,
        file: String,
    },
    Premiumize {
        id: String,
    },
    Signed(String),
}

#[derive(Clone)]
pub struct CloudItem {
    pub provider: Provider,
    pub name: String,
    pub folder: String,
    pub size: u64,
    pub(super) link: Link,
    pub(super) scope: Scope,
}

impl CloudItem {
    /// Stable across list refresh, signed query rotation and local restart.
    /// The resume record needs only this digest, never the account or link.
    pub fn identity(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"kinno-cloud-v1");
        hash.update(self.scope.credential);
        let mut field = |value: &str| {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        };
        field(self.provider.id());
        match &self.link {
            Link::Torbox { kind, id, file } => {
                field(kind);
                field(id);
                field(file)
            }
            Link::Premiumize { id } => {
                field("item");
                field(id)
            }
            Link::Signed(raw) => {
                field("signed");
                if let Ok(u) = Url::parse(raw) {
                    field(&u.origin().ascii_serialization());
                    field(u.path());
                }
                field(&self.folder);
                field(&self.name);
            }
        }
        format!("{:x}", hash.finalize())
    }
}

#[derive(Clone)]
pub struct FileChoice {
    pub provider: Provider,
    pub name: String,
    pub folder: String,
    pub size: u64,
    pub(super) link: Link,
    pub(super) scope: Scope,
    pub(super) source: Arc<Source>,
    pub(super) expires_ms: u64,
}

/// Availability returns the original ordinary rows alongside the ordered
/// resolver rows. Choose and Playable are transient. Never persist link URLs.
pub enum Outcome {
    Device(Device),
    Connected(Provider),
    Cloud(Vec<CloudItem>),
    Availability(Vec<Source>),
    Choose(Vec<FileChoice>),
    Playable(Box<Source>),
}

pub struct Reply {
    scope: Scope,
    outcome: Outcome,
    accepted: Option<(String, Option<String>)>,
}

impl Reply {
    pub fn apply(mut self, p: &mut Profile) -> Result<Outcome> {
        self.scope.check(p)?;
        if let (Outcome::Connected(provider), Some((token, fixture))) =
            (&self.outcome, self.accepted)
        {
            p.tracking.debrid.session = Arc::new(());
            p.settings.insert(provider.key().into(), token);
            if let Some(origin) = fixture {
                p.settings.insert(origin_key(*provider), origin);
            } else {
                p.settings.remove(&origin_key(*provider));
            }
            if Provider::parse(setting(p, PREFERRED)).is_none() {
                p.settings.insert(PREFERRED.into(), provider.id().into());
            }
        }
        if let Outcome::Availability(rows) = &mut self.outcome {
            prepare(p, rows)
        }
        Ok(self.outcome)
    }
}

enum Operation {
    Start(String),
    Poll(Device),
    Validate,
    Check(Vec<Source>, usize, bool),
    Resolve(Box<Source>, Option<(u32, u32)>),
    Browse,
    Open(Box<Source>, Link),
}

pub struct Job {
    scope: Scope,
    provider: Provider,
    key: String,
    fixture: Option<String>,
    op: Operation,
}

impl Job {
    /// Recheck a staged decision immediately before dispatching a worker.
    pub fn check_profile(&self, p: &Profile) -> Result<()> {
        self.scope.check(p)
    }
    fn active(p: &Profile, provider: Provider, op: Operation) -> Result<Self> {
        let settings = Settings::from_profile(p);
        if !settings.connected(provider) {
            return Err(OFF.into());
        }
        let fixture = p.settings.get(&origin_key(provider)).cloned();
        Ok(Self {
            scope: Scope::new(p, provider)?,
            provider,
            key: credential(setting(p, provider.key()))?,
            fixture,
            op,
        })
    }

    /// A device sign-in refreshes no other provider and never opens a browser.
    pub fn connect(p: &Profile, provider: Provider, client_id: &str) -> Result<Self> {
        let client_id = match provider {
            Provider::Torbox => String::new(),
            Provider::Premiumize => {
                credential(client_id).map_err(|_| "Enter the Premiumize client ID to sign in.")?
            }
        };
        Ok(Self {
            scope: Scope::new(p, provider)?,
            provider,
            key: String::new(),
            fixture: None,
            op: Operation::Start(client_id),
        })
    }

    pub fn poll(p: &Profile, d: &Device) -> Result<Self> {
        d.scope.check(p)?;
        if d.provider != d.scope.provider {
            return Err(STALE.into());
        }
        if now() >= d.expires_ms {
            return Err(EXPIRED.into());
        }
        if now() < d.next_ms {
            return Err("Wait a moment before checking this code.".into());
        }
        Ok(Self {
            scope: (*d.scope).clone(),
            provider: d.provider,
            key: String::new(),
            fixture: d.fixture.clone(),
            op: Operation::Poll(d.clone()),
        })
    }

    pub fn validate(p: &Profile, provider: Provider, key: &str) -> Result<Self> {
        Ok(Self {
            scope: Scope::new(p, provider)?,
            provider,
            key: credential(key)?,
            fixture: None,
            op: Operation::Validate,
        })
    }

    /// Explicit cache check for one bounded group. Never fetch link URLs.
    pub fn availability(p: &Profile, sources: &[Source]) -> Result<Option<Self>> {
        Self::check(p, sources, 300, false)
    }
    /// Opt-in background preparation. Never create content or request links.
    pub fn preflight(p: &Profile, sources: &[Source]) -> Result<Option<Self>> {
        Self::check(
            p,
            sources,
            Settings::from_profile(p).preparation_limit,
            true,
        )
    }
    fn check(
        p: &Profile,
        sources: &[Source],
        limit: usize,
        background: bool,
    ) -> Result<Option<Self>> {
        let settings = Settings::from_profile(p);
        if sources.iter().any(|s| {
            s.debrid.is_some() && (s.peer.is_some() || !s.uri.is_empty() || s.server.is_some())
        }) {
            return Err(STALE.into());
        }
        if limit == 0
            || !settings.enabled
            || !sources
                .iter()
                .filter_map(|s| s.debrid.as_ref())
                .any(|c| c.details.direct.is_none() && c.cached.is_none())
        {
            return Ok(None);
        }
        if sources.len() > 300 {
            return Err("Check one add-on group at a time.".into());
        }
        Self::active(
            p,
            settings.provider.ok_or(OFF)?,
            Operation::Check(sources.to_vec(), limit, background),
        )
        .map(Some)
    }

    /// Explicit user approval only. Torbox may add a cached item to the
    /// user's account. This request is never retried or queued automatically.
    pub fn resolve(p: &Profile, s: &Source, ep: &Episode) -> Result<Self> {
        let settings = Settings::from_profile(p);
        let provider = settings.provider.filter(|_| settings.enabled).ok_or(OFF)?;
        let c = s.debrid.as_ref().ok_or(STALE)?;
        if ep.unavailable
            || !Scope::new(p, provider)?.accepts(c)
            || c.details.direct.is_some_and(|d| d != provider)
            || !s.uri.is_empty()
            || s.peer.is_some()
            || s.server.is_some()
        {
            return Err(STALE.into());
        }
        if c.cached == Some(false) {
            return Err(MISS.into());
        }
        let episode = (ep.number > 0).then_some((ep.season, ep.number));
        if !c.matches_episode(ep) {
            return Err("Choose a source for the selected episode.".into());
        }
        let mut source = s.clone();
        source.headers.clear();
        source.remote.clear();
        source.subtitles.clear();
        Self::active(
            p,
            provider,
            Operation::Resolve(Box::new(source), episode.or(c.details.episode)),
        )
    }
    pub fn choose(p: &Profile, item: &FileChoice) -> Result<Self> {
        item.scope.check(p)?;
        if item.provider != item.scope.provider {
            return Err(STALE.into());
        }
        if item.expires_ms <= now() {
            return Err(EXPIRED.into());
        }
        let mut source = (*item.source).clone();
        source.filename = item.name.clone();
        source.video_size = item.size;
        Self::active(
            p,
            item.provider,
            Operation::Open(Box::new(source), item.link.clone()),
        )
    }
    pub fn cloud(p: &Profile, provider: Provider) -> Result<Self> {
        if !Settings::from_profile(p).cloud_library_enabled {
            return Err("Enable the cloud library first.".into());
        }
        Self::active(p, provider, Operation::Browse)
    }
    pub fn open(p: &Profile, item: &CloudItem) -> Result<Self> {
        item.scope.check(p)?;
        if item.provider != item.scope.provider {
            return Err(STALE.into());
        }
        if !Settings::from_profile(p).cloud_library_enabled {
            return Err("Enable the cloud library first.".into());
        }
        let source = Source {
            name: item.provider.label().into(),
            detail: item.name.clone(),
            filename: item.name.clone(),
            video_size: item.size,
            provider: format!("debrid:{}", item.provider.id()),
            ..Default::default()
        };
        Self::active(
            p,
            item.provider,
            Operation::Open(Box::new(source), item.link.clone()),
        )
    }

    /// Synthetic connections only. A saved production key cannot be routed
    /// to a fixture and a paired fixture cannot be changed in place.
    pub fn fixture(mut self, base: &str) -> Result<Self> {
        let origin = net::endpoint(base)?;
        if !(net::isolated() || cfg!(test))
            || origin.query().is_some()
            || origin.path() != "/"
            || !matches!(origin.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        {
            return Err(FIXTURE.into());
        }
        let origin = origin.origin().ascii_serialization();
        if !matches!(self.op, Operation::Start(_) | Operation::Validate)
            && self.fixture.as_ref() != Some(&origin)
        {
            return Err(FIXTURE.into());
        }
        self.fixture = Some(origin);
        Ok(self)
    }

    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        self.scope.live()?;
        let mut api = api::Client::new(
            agent,
            alive,
            self.provider,
            &self.scope,
            self.fixture.as_deref(),
            &self.key,
        )?;
        let mut accepted = None;
        let outcome = match self.op {
            Operation::Start(id) => Outcome::Device(api.start(id)?),
            Operation::Poll(device) => match api.poll(device)? {
                Ok(key) => {
                    api.validate(&key)?;
                    accepted = Some((key, self.fixture.clone()));
                    Outcome::Connected(self.provider)
                }
                Err(next) => Outcome::Device(next),
            },
            Operation::Validate => {
                api.validate(&self.key)?;
                accepted = Some((self.key.clone(), self.fixture.clone()));
                Outcome::Connected(self.provider)
            }
            Operation::Browse => Outcome::Cloud(api.browse()?),
            Operation::Check(mut rows, limit, background) => {
                api.availability(&mut rows, limit, background)?;
                Outcome::Availability(rows)
            }
            Operation::Resolve(source, episode) => {
                let _guard = self
                    .scope
                    .activity
                    .resolving
                    .try_lock()
                    .map_err(|_| "A debrid source is already being prepared.")?;
                api.resolve(*source, episode)?
            }
            Operation::Open(source, link) => Outcome::Playable(Box::new(api.open(*source, link)?)),
        };
        tasks::check(alive)?;
        Ok(Reply {
            scope: self.scope,
            outcome,
            accepted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cloud(p: &Profile, provider: Provider, link: Link) -> CloudItem {
        CloudItem {
            provider,
            name: "Clip.mp4".into(),
            folder: "Folder".into(),
            size: 23,
            link,
            scope: Scope::new(p, provider).unwrap(),
        }
    }
    fn item(kind: &'static str, id: &str, file: &str) -> Link {
        Link::Torbox {
            kind,
            id: id.into(),
            file: file.into(),
        }
    }
    #[test]
    fn resume_key_uses_exact_provider_item_and_viewer_across_restarts() {
        let mut p = Profile::new(1, "One");
        let provider = Provider::Torbox;
        p.settings
            .insert(provider.key().into(), "synthetic-session".into());
        let id = cloud(&p, provider, item("torrents", "1", "2")).identity();
        assert_eq!(id.len(), 64);
        let mut copy: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        copy.settings
            .insert(super::super::SORT.into(), "SIZE_DESC".into());
        let mut renamed = cloud(&copy, provider, item("torrents", "1", "2"));
        renamed.folder = "Other".into();
        assert_eq!(id, renamed.identity());
        for link in [
            item("torrents", "1", "3"),
            item("torrents", "2", "2"),
            item("webdl", "1", "2"),
        ] {
            assert_ne!(cloud(&p, provider, link).identity(), id);
        }
        copy.slot = 2;
        assert_ne!(
            cloud(&copy, provider, item("torrents", "1", "2")).identity(),
            id
        );
        p.settings
            .insert(provider.key().into(), "replacement-session".into());
        assert_ne!(
            cloud(&p, provider, item("torrents", "1", "2")).identity(),
            id
        );
    }
    #[test]
    fn signed_resume_key_drops_query_fragment_and_credentials() {
        let p = Profile::new(1, "One");
        let id = |s: &str| cloud(&p, Provider::Premiumize, Link::Signed(s.into())).identity();
        let first = id("https://example.invalid/v/clip?signature=synthetic-A");
        assert_eq!(
            first,
            id("https://example.invalid/v/clip?signature=synthetic-B#start")
        );
        assert_ne!(
            first,
            id("https://example.invalid/v/another?signature=synthetic-A")
        );
        assert_ne!(
            first,
            id("https://another.invalid/v/clip?signature=synthetic-A")
        );
    }
}
