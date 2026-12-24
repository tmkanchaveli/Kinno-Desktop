use super::{Result, Settings};
use serde_json::Value;
use std::time::{Duration, Instant};

/// Retain only the canonical identifier, file index and an optional basename.
/// This type intentionally has no serde or debug representation.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    pub(super) hash: String,
    pub(super) index: Option<i32>,
    pub(super) name: Option<String>,
}

fn merge<T: Eq>(dst: &mut Option<T>, next: T) -> Option<()> {
    if dst.as_ref().is_some_and(|prev| *prev != next) {
        return None;
    }
    *dst = Some(next);
    Some(())
}

fn canonical(raw: &str) -> Option<String> {
    (matches!(raw.len(), 40 | 64) && raw.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| raw.to_ascii_lowercase())
}

fn index(s: &str) -> Option<i32> {
    if s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl Candidate {
    /// Prefer the explicit file index. Without it the basename selects the file.
    pub fn identity(&self) -> String {
        use sha2::{Digest, Sha256};
        let hint = if self.index.is_none() {
            self.name.as_deref().unwrap_or("").to_lowercase()
        } else {
            String::new()
        };
        let key = format!("peer\0{}\0{:?}\0{hint}", self.hash, self.index);
        format!("{:x}", Sha256::digest(key))
    }

    pub fn parse(stream: &Value) -> Option<Self> {
        // No downgrade from an explicitly resolved or authenticated service.
        if !stream["clientResolve"].is_null()
            || !stream["ytId"].is_null()
            || !stream["behaviorHints"]["proxyHeaders"].is_null()
        {
            return None;
        }
        let mut hash = None;
        let mut file = None;
        if !stream["infoHash"].is_null() {
            hash = Some(canonical(stream["infoHash"].as_str()?)?);
        }
        let idx = &stream["fileIdx"];
        if !idx.is_null() {
            file = Some(match idx.as_u64() {
                Some(i) => i32::try_from(i).ok()?,
                None => index(idx.as_str()?)?,
            });
        }
        for key in ["url", "externalUrl", "magnetUri"] {
            if stream[key].is_null() {
                continue;
            }
            let raw = stream[key].as_str()?;
            if raw.is_empty() {
                continue;
            }
            if raw.len() > 8192 || raw.contains('#') || raw.chars().any(char::is_control) {
                return None;
            }
            let (scheme, rest) = raw.split_once(':')?;
            if scheme.eq_ignore_ascii_case("magnet") {
                let mut found = false;
                for (key, value) in url::form_urlencoded::parse(rest.strip_prefix('?')?.as_bytes())
                {
                    if !key.eq_ignore_ascii_case("xt") {
                        continue;
                    }
                    let topic = value.to_ascii_lowercase();
                    let key = match topic.strip_prefix("urn:btih:") {
                        Some(s) if s.len() == 40 => s,
                        _ => topic
                            .strip_prefix("urn:btmh:1220")
                            .filter(|s| s.len() == 64)?,
                    };
                    merge(&mut hash, canonical(key)?)?;
                    found = true;
                }
                if !found {
                    return None;
                }
            } else if scheme.eq_ignore_ascii_case("torrent") {
                let path = rest.strip_prefix("//")?.split('?').next()?;
                let (key, part) = path.split_once('/').unwrap_or((path, ""));
                merge(&mut hash, canonical(key)?)?;
                if !part.is_empty() {
                    merge(&mut file, index(part)?)?
                }
            } else {
                return None;
            }
        }
        let hint = &stream["behaviorHints"]["filename"];
        let name = if hint.is_null() || hint == "" {
            None
        } else {
            let s = hint.as_str()?;
            if s.len() > 255
                || s.chars().any(char::is_control)
                || s.contains(['/', '\\', ':', '?', '*', '"', '|', '<', '>'])
                || s.ends_with('.')
                || s.trim().is_empty()
            {
                return None;
            }
            Some(s.to_owned())
        };
        Some(Self {
            hash: hash?,
            index: file,
            name,
        })
    }

    pub(super) fn magnet(&self) -> String {
        let kind = if self.hash.len() == 40 {
            "btih:"
        } else {
            "btmh:1220"
        };
        format!("magnet:?xt=urn:{kind}{}", self.hash)
    }
}

const STALE: &str = "Peer playback options changed or expired. Review this source again.";
const TTL: Duration = Duration::from_secs(120);

/// The caller shows the settings and source for this request together. Discard
/// the review on navigation, profile switch or sign-out.
pub struct Review {
    scope: super::Scope,
    settings: Settings,
    candidate: Candidate,
    created: Instant,
}

/// Deliberately non-clonable and single-use. Never save this object in a profile.
pub struct Consent(Review);

impl Review {
    #[cfg(test)]
    pub fn new(slot: u8, settings: &Settings, candidate: Candidate) -> Result<Self> {
        Self::new_for(super::Scope::fixture(slot), settings, candidate)
    }

    pub fn new_for(scope: super::Scope, settings: &Settings, candidate: Candidate) -> Result<Self> {
        if !(1..=6).contains(&scope.slot) || !settings.enabled {
            return Err("Peer playback is disabled for this profile.".into());
        }
        Ok(Self {
            scope,
            settings: *settings,
            candidate,
            created: Instant::now(),
        })
    }

    /// Call only from the affirmative action of this source's review. Upload
    /// requires both the profile option and explicit acknowledgement.
    pub fn confirm(self, allow_upload: bool) -> Result<Consent> {
        if self.settings.upload != allow_upload || self.created.elapsed() >= TTL {
            return Err(STALE.into());
        }
        Ok(Consent(self))
    }
}

impl Consent {
    #[cfg(test)]
    pub(super) fn take(self, slot: u8, settings: &Settings) -> Result<Candidate> {
        self.take_for(super::Scope::fixture(slot), settings)
    }
    pub(super) fn take_for(self, scope: super::Scope, settings: &Settings) -> Result<Candidate> {
        let review = self.0;
        if review.scope != scope || review.settings != *settings || review.created.elapsed() >= TTL
        {
            return Err(STALE.into());
        }
        Ok(review.candidate)
    }
}

#[test]
fn stale_approval_cannot_start_later() {
    let settings = Settings {
        enabled: true,
        ..Default::default()
    };
    let source = Candidate::parse(&serde_json::json!({"infoHash":"f0".repeat(20)})).unwrap();
    let mut review = Review::new(1, &settings, source.clone()).unwrap();
    review.created -= TTL;
    assert!(review.confirm(false).is_err());
    let mut consent = Review::new(1, &settings, source)
        .unwrap()
        .confirm(false)
        .unwrap();
    consent.0.created -= TTL;
    assert!(consent.take(1, &settings).is_err());
}
