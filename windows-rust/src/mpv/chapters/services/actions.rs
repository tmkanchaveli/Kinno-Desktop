//! Only explicit verification and confirmation actions can call these methods.
//! No secret, URL or server message crosses the UI error boundary.
use super::{
    ANIME_FIXTURE, INTRO_FIXTURE, Kind, Lookup, Services, V, decode, endpoint, json, valid_key,
};
use crate::{model::Profile, net, storage::Result};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCheck {
    Invalid,
    Accepted,
    Rejected,
    Unavailable,
    Cancelled,
}

/// Redacted errors only. Unknown means delivery may have happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    Changed,
    AlreadyUsed,
    Cancelled,
    RejectedKey,
    RejectedTimes,
    RateLimited,
    Unavailable,
    Unknown,
}
impl SubmitError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Changed => "The viewer, key or episode changed. Review the times again.",
            Self::AlreadyUsed => "This request was already used.",
            Self::Cancelled => "Contribution cancelled before sending.",
            Self::RejectedKey => "IntroDB rejected this key.",
            Self::RejectedTimes => "IntroDB did not accept these times.",
            Self::RateLimited => "IntroDB is busy. Try again later.",
            Self::Unavailable => "IntroDB contributions are unavailable.",
            Self::Unknown => "Delivery is uncertain. Check IntroDB before submitting again.",
        }
    }
}

#[derive(Clone)]
pub struct Contribution {
    slot: u8,
    owner: Weak<()>,
    binding: [u8; 32],
    used: Arc<AtomicBool>,
    imdb: String,
    season: u32,
    episode: u32,
    kind: Kind,
    start_ms: u64,
    end_ms: u64,
    duration_ms: u64,
}
impl Contribution {
    pub fn imdb(&self) -> &str {
        &self.imdb
    }
    pub fn season(&self) -> u32 {
        self.season
    }
    pub fn episode(&self) -> u32 {
        self.episode
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn start_ms(&self) -> u64 {
        self.start_ms
    }
    pub fn end_ms(&self) -> u64 {
        self.end_ms
    }
}

fn alive(flag: &AtomicBool) -> bool {
    flag.load(Ordering::Acquire)
}
fn permitted(key: &str, fixture: &str) -> bool {
    valid_key(key) && (!net::isolated() || key.trim_matches(' ') == fixture)
}
impl Services {
    /// Capture a weak reference to this incarnation. Reconstruct from the
    /// active viewer on confirmation, including after an ordinary Store edit.
    pub fn for_profile(viewer: &Profile) -> Self {
        let mut services = Self::from(&viewer.settings);
        if (1..=6).contains(&viewer.slot) && !viewer.needs_pin() {
            services.owner = Some((viewer.slot, Arc::downgrade(&viewer.viewer_lifetime)));
        } else {
            services.enabled = false;
            services.intro_enabled = false;
            services.anime_enabled = false;
            services.anime_key = false;
            services.submit_enabled = false;
            services.has_submit_key = false;
            services.anime_client.clear();
            services.submit_key.clear();
        }
        services
    }

    /// A fixed public catalogue identifier, never a viewer's title or history.
    /// An empty successful show list is an accepted query. A generic GraphQL
    /// error cannot safely be interpreted as proof of a rejected client ID.
    pub fn check_anime(&self, agent: &ureq::Agent, cancel: &AtomicBool, key: &str) -> KeyCheck {
        use KeyCheck::*;
        if !alive(cancel) || !self.current() {
            return Cancelled;
        }
        if !valid_key(key) {
            return Invalid;
        }
        if !self.anime_enabled || !permitted(key, ANIME_FIXTURE) {
            return Unavailable;
        }
        let Some(url) = endpoint(&self.graphql, "graphql") else {
            return Unavailable;
        };
        let response = agent
            .post(url.as_str())
            .config()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .header("X-Client-ID", key.trim_matches(' '))
            .header("Content-Type", "application/json")
            .send(json!({"query":super::anime::show_query(1)}).to_string());
        if !alive(cancel) || !self.current() {
            return Cancelled;
        }
        let Ok(response) = response else {
            return Unavailable;
        };
        if matches!(response.status().as_u16(), 401 | 403) {
            return Rejected;
        }
        let data = decode(response);
        if !alive(cancel) || !self.current() {
            return Cancelled;
        }
        let Some(v) = data else { return Unavailable };
        if let Some(errors) = v["errors"].as_array()
            && errors.iter().any(|e| {
                matches!(
                    e["extensions"]["code"].as_str(),
                    Some("UNAUTHENTICATED" | "FORBIDDEN")
                )
            })
        {
            return Rejected;
        }
        if super::anime::success(&v)
            && v["data"]["findShowsByExternalId"]
                .as_array()
                .is_some_and(|items| {
                    items
                        .iter()
                        .all(|show| super::anime::show_id(show).is_some())
                })
        {
            Accepted
        } else {
            Unavailable
        }
    }

    fn post(
        &self,
        agent: &ureq::Agent,
        cancel: &AtomicBool,
        key: &str,
        body: V,
    ) -> std::result::Result<u16, SubmitError> {
        use SubmitError::*;
        if !self.submit_enabled || !permitted(key, INTRO_FIXTURE) {
            return Err(Unavailable);
        }
        let url = endpoint(&self.intro, "submit").ok_or(Unavailable)?;
        let request = agent
            .post(url.as_str())
            .config()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .header("Authorization", format!("Bearer {}", key.trim_matches(' ')))
            .header("Content-Type", "application/json");
        if !alive(cancel) || !self.current() {
            return Err(Cancelled);
        }
        let status = request
            .send(body.to_string())
            .map_err(|_| Unknown)?
            .status()
            .as_u16();
        if !alive(cancel) || !self.current() {
            return Err(Unknown);
        }
        match status {
            401 | 403 => Err(RejectedKey),
            429 => Err(RateLimited),
            n => Ok(n),
        }
    }
    /// Desktop contract. Validation sends the empty object only. Never invoke
    /// this on open, import, reset, typing or ordinary episode lookup.
    pub fn check_intro(&self, agent: &ureq::Agent, cancel: &AtomicBool, key: &str) -> KeyCheck {
        use KeyCheck::*;
        if !alive(cancel) || !self.current() {
            return Cancelled;
        }
        if !valid_key(key) {
            return Invalid;
        }
        let response = self.post(agent, cancel, key, json!({}));
        if !alive(cancel) || !self.current() {
            return Cancelled;
        }
        match response {
            Ok(200 | 201 | 400) => Accepted,
            Err(SubmitError::RejectedKey) => Rejected,
            _ => Unavailable,
        }
    }

    /// Compatibility wrapper for callers that only need success or a message.
    pub fn verify_key(&self, agent: &ureq::Agent, cancel: &AtomicBool, key: &str) -> Result<()> {
        match self.check_intro(agent, cancel, key) {
            KeyCheck::Accepted => Ok(()),
            KeyCheck::Invalid => Err("Enter a valid IntroDB key.".into()),
            KeyCheck::Rejected => Err("IntroDB rejected this key.".into()),
            KeyCheck::Cancelled => Err("Verification cancelled.".into()),
            KeyCheck::Unavailable => Err("IntroDB could not verify this key.".into()),
        }
    }
    fn binding(&self) -> [u8; 32] {
        Sha256::new()
            .chain_update(&self.intro)
            .chain_update([0u8])
            .chain_update(&self.submit_key)
            .finalize()
            .into()
    }
    fn owner(&self, slot: u8) -> Result<&Weak<()>> {
        let Some((bound, owner)) = &self.owner else {
            return Err("Select an unlocked viewer.".into());
        };
        if slot != *bound || owner.upgrade().is_none() {
            return Err("Select the original viewer again.".into());
        }
        if !self.capabilities().submit_ready {
            return Err("Set up IntroDB contributions first.".into());
        }
        Ok(owner)
    }
    /// Pure preview. No request is sent. Only an explicit IMDb episode
    /// and finite boundaries inside the current media are eligible.
    pub fn prepare(
        &self,
        slot: u8,
        lookup: &Lookup,
        kind: Kind,
        start_ms: u64,
        end_ms: u64,
        duration_ms: u64,
    ) -> Result<Contribution> {
        let owner = self.owner(slot)?;
        let (id, season, episode) = lookup
            .imdb_episode()
            .ok_or("Select an episode with an IMDb ID.")?;
        if !matches!(kind, Kind::Intro | Kind::Recap | Kind::Outro)
            || start_ms >= end_ms
            || end_ms > duration_ms
            || duration_ms > 9_007_199_254_740_991
        {
            return Err("Choose a valid start and end within this episode.".into());
        }
        Ok(Contribution {
            slot,
            owner: owner.clone(),
            binding: self.binding(),
            used: Arc::new(AtomicBool::new(false)),
            imdb: id.into(),
            season,
            episode,
            kind,
            start_ms,
            end_ms,
            duration_ms,
        })
    }
    /// Confirm only after the viewer has reviewed the immutable preview.
    /// Rebuild Services from the active viewer, and pass the *current*
    /// episode and duration. Any attempt consumes all copies of a preview.
    pub fn confirm(
        &self,
        agent: &ureq::Agent,
        active: &AtomicBool,
        slot: u8,
        current: &Lookup,
        duration_ms: u64,
        request: Contribution,
    ) -> std::result::Result<(), SubmitError> {
        if request.used.swap(true, Ordering::AcqRel) {
            return Err(SubmitError::AlreadyUsed);
        }
        if !alive(active) {
            return Err(SubmitError::Cancelled);
        }
        if current.imdb_episode() != Some((request.imdb(), request.season, request.episode))
            || duration_ms != request.duration_ms
        {
            return Err(SubmitError::Changed);
        }
        self.deliver(agent, active, slot, request)
    }

    /// Compatibility API for an already reviewed request. Playback controls
    /// should prefer confirm, which revalidates the open episode as well.
    pub fn contribute(
        &self,
        agent: &ureq::Agent,
        cancel: &AtomicBool,
        slot: u8,
        request: Contribution,
    ) -> Result<()> {
        if request.used.swap(true, Ordering::AcqRel) {
            return Err(SubmitError::AlreadyUsed.message().into());
        }
        self.deliver(agent, cancel, slot, request)
            .map_err(|error| error.message().into())
    }

    fn deliver(
        &self,
        agent: &ureq::Agent,
        cancel: &AtomicBool,
        slot: u8,
        request: Contribution,
    ) -> std::result::Result<(), SubmitError> {
        let owner = self.owner(slot).map_err(|_| SubmitError::Changed)?;
        if request.slot != slot
            || !owner.ptr_eq(&request.owner)
            || request.binding != self.binding()
        {
            return Err(SubmitError::Changed);
        }
        let body = json!({"imdb_id":request.imdb,"season":request.season,"episode":request.episode,
            "segment_type":request.kind.key(),"start_sec":request.start_ms as f64/1000.,
            "end_sec":request.end_ms as f64/1000.,"start_ms":request.start_ms,"end_ms":request.end_ms});
        match self.post(agent, cancel, &self.submit_key, body)? {
            200 | 201 => Ok(()),
            400 | 409 | 422 => Err(SubmitError::RejectedTimes),
            _ => Err(SubmitError::Unknown),
        }
    }
}
