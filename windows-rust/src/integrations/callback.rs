//! Profile-bound browser approval for the existing Windows URI contracts.
//! Begin, consume and revoke only inside Store::edit. Never dispatch the browser or
//! start a worker until that edit commits. No raw return URL belongs in storage.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const LIMIT: u64 = 5 * 60 * 1000;
const BAD: &str = "This sign-in link is incomplete. Start sign-in again.";
const CLOSED: &str = "No matching sign-in is waiting for this profile. Start again.";
const STOPPED: &str = "The tracker could not confirm sign-in. Start again.";
const REVIEW: &str = "The local review service is unavailable.";
const UNSUPPORTED: &str = "Choose a supported browser sign-in provider.";

fn endpoints(p: Provider) -> Result<(&'static str, &'static str)> {
    Ok(match p {
        Trakt => (
            "https://auth.trakt.tv/oauth/authorize",
            "nuvio://auth/trakt",
        ),
        Simkl => ("https://simkl.com/oauth/authorize", "nuvio://auth/simkl"),
        AniList => (
            "https://anilist.co/api/v2/oauth/authorize",
            "nuviofork://auth/anilist",
        ),
        _ => return Err(UNSUPPORTED.into()),
    })
}
fn fixture() -> Result<Option<String>> {
    if !net::isolated() {
        return Ok(None);
    }
    let port = std::env::var("KINNO_TRACKER_FIXTURE")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .ok_or(REVIEW)?;
    Ok(Some(format!("http://127.0.0.1:{port}")))
}
fn fingerprint(scope: &Scope) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(&(
        scope.slot,
        &scope.owner,
        &scope.server,
        &scope.remote_id,
        &scope.kinno_account,
        scope.provider,
        scope.revision,
    ))
    .map_err(|_| CLOSED)?;
    Ok(Sha256::digest(bytes).into())
}
fn elapsed(start: u64, stamp: u64) -> bool {
    stamp.checked_sub(start).is_none_or(|age| age >= LIMIT)
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Pending {
    binding: [u8; 32],
    started: u64,
    state_hash: [u8; 32],
    client: String,
    secret: String,
    verifier: String,
    fixture: Option<String>,
}
impl Pending {
    fn valid(&self, scope: &Scope) -> bool {
        !elapsed(self.started, now())
            && fingerprint(scope).is_ok_and(|h| h == self.binding)
            && fixture().is_ok_and(|f| f == self.fixture)
    }
}

pub fn pending(p: &Profile, provider: Provider) -> bool {
    p.tracking
        .callbacks
        .get(&provider)
        .is_some_and(|a| Scope::new(p, provider).is_ok_and(|scope| a.valid(&scope)))
}

/// Return the single approval URL to open, without storing it or the random state.
/// In isolated review the URL always points at the explicit tracker fixture.
pub fn begin(
    p: &mut Profile,
    provider: Provider,
    client_id: &str,
    client_secret: &str,
) -> Result<String> {
    let (authorize, redirect) = endpoints(provider)?;
    let current = Scope::new(p, provider)?;
    let _lease = current.acquire()?;
    let client = auth::credential(client_id)?;
    if client.len() > 256
        || !client
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err("Enter a valid tracker client ID.".into());
    }
    let secret = if provider == Trakt {
        auth::credential(client_secret)?
    } else {
        String::new()
    };
    let random = || crate::instance::nonce().map_err(|_| "Sign-in could not start.".to_owned());
    let state = random()?;
    let origin = fixture()?;
    let mut address = if let Some(base) = origin.as_deref() {
        net::endpoint(&format!(
            "{base}/authorize/{}",
            provider.label().to_ascii_lowercase()
        ))?
    } else {
        net::endpoint(authorize)?
    };
    let verifier = if provider == Simkl {
        random()?
    } else {
        String::new()
    };
    {
        let mut params = address.query_pairs_mut();
        params
            .append_pair("client_id", &client)
            .append_pair(
                "response_type",
                if provider == AniList { "token" } else { "code" },
            )
            .append_pair("redirect_uri", redirect)
            .append_pair("state", &state);
        if provider == Simkl {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            params
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("app-name", "Kinno")
                .append_pair("app-version", env!("CARGO_PKG_VERSION"));
        }
    }
    p.tracking.bump(provider);
    let binding = fingerprint(&Scope::new(p, provider)?)?;
    p.tracking.callbacks.insert(
        provider,
        Pending {
            binding,
            started: now(),
            state_hash: Sha256::digest(state.as_bytes()).into(),
            client,
            secret,
            verifier,
            fixture: origin,
        },
    );
    Ok(address.into())
}

/// Also invalidate a previously consumed approval if its worker is already running.
pub fn cancel(p: &mut Profile, provider: Provider) -> Result<()> {
    endpoints(provider)?;
    Scope::new(p, provider)?;
    p.tracking.bump(provider);
    Ok(())
}

enum Grant {
    Bearer(String, Option<u64>),
    Code(String),
    Denied,
}
pub struct Return {
    provider: Provider,
    state_hash: [u8; 32],
    grant: Grant,
}
impl Return {
    pub fn provider(&self) -> Provider {
        self.provider
    }
}
fn graphic(s: &str) -> bool {
    !s.is_empty() && s.len() <= 8192 && s.bytes().all(|c| c.is_ascii_graphic())
}

/// Called only after the desktop URL shape, length and percent escapes pass normalize().
pub(crate) fn parse(raw: &str) -> Result<Return> {
    let cut = raw.find(['?', '#']).ok_or(BAD)?;
    let (target, tail) = raw.split_at(cut);
    let provider = [AniList, Trakt, Simkl]
        .into_iter()
        .find(|p| endpoints(*p).is_ok_and(|(_, redirect)| target.eq_ignore_ascii_case(redirect)))
        .ok_or(BAD)?;
    if (provider != AniList && tail.starts_with('#'))
        || tail[1..].contains(['?', '#'])
        || tail[1..].split('&').any(|s| !s.contains('='))
    {
        return Err(BAD.into());
    }
    let mut fields = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(&tail.as_bytes()[1..]) {
        if key.is_empty()
            || value.contains('\u{fffd}')
            || value.chars().any(char::is_control)
            || fields
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(BAD.into());
        }
    }
    let state = fields
        .remove("state")
        .filter(|s| {
            s.len() == 43
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        })
        .ok_or(BAD)?;
    let grant = if let Some(error) = fields.remove("error") {
        if !graphic(&error)
            || fields
                .keys()
                .any(|k| !matches!(k.as_str(), "error_description" | "error_uri"))
        {
            return Err(BAD.into());
        }
        Grant::Denied
    } else if provider == AniList {
        let token = fields
            .remove("access_token")
            .filter(|s| graphic(s))
            .ok_or(BAD)?;
        if fields
            .remove("token_type")
            .is_some_and(|s| !s.eq_ignore_ascii_case("bearer"))
        {
            return Err(BAD.into());
        }
        let expiry = fields
            .remove("expires_in")
            .map(|v| {
                v.parse::<u64>()
                    .ok()
                    .filter(|s| (1..=315_360_000).contains(s))
                    .ok_or(BAD)
            })
            .transpose()?;
        if !fields.is_empty() {
            return Err(BAD.into());
        }
        Grant::Bearer(token, expiry)
    } else {
        let code = fields.remove("code").filter(|s| graphic(s)).ok_or(BAD)?;
        if !fields.is_empty() {
            return Err(BAD.into());
        }
        Grant::Code(code)
    };
    Ok(Return {
        provider,
        state_hash: Sha256::digest(state.as_bytes()).into(),
        grant,
    })
}
/// A one-use request kept off disk. It holds the provider lease until the caller
/// commits or drops its reply and cannot be cloned or submitted twice.
pub struct Exchange {
    job: Job,
    started: u64,
    authorization: Option<(String, String)>,
}
impl Exchange {
    pub fn provider(&self) -> Provider {
        self.job.scope.provider
    }
    pub fn run(mut self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        tasks::check(alive)?;
        self.job.environment()?;
        if elapsed(self.started, now()) || self.job.login.fixture != fixture()? {
            return Err(CLOSED.into());
        }
        if let Some((code, verifier)) = self.authorization.take() {
            let provider = self.job.scope.provider;
            let mut body = json!({"grant_type":"authorization_code","code":code,
                "client_id":self.job.login.client,"redirect_uri":endpoints(provider)?.1});
            match provider {
                Trakt => body["client_secret"] = json!(self.job.login.secret),
                Simkl => body["code_verifier"] = json!(verifier),
                _ => return Err(BAD.into()),
            }
            let mut client = Client::new(agent, alive, provider, &mut self.job.login);
            let response = client
                .raw("/oauth/token", Some(&body), false, false)
                .and_then(|r| r.value())
                .map_err(|_| STOPPED)?;
            tasks::check(alive)?;
            if response.get("expires_in").is_some_and(|v| !v.is_u64())
                || response.get("token_type").is_some_and(|v| !v.is_string())
                || response
                    .get("created_at")
                    .is_some_and(|v| v.as_u64().is_none_or(|stamp| stamp > now() / 1000 + 300))
            {
                return Err(STOPPED.into());
            }
            client.tokens(&response).map_err(|_| STOPPED)?;
        }
        // Use the existing verified identity and stale-reply guards. A failed sign-in
        // must not write an unverified credential or expose an error response.
        let result = self.job.run(agent, alive)?;
        if !matches!(result.outcome, Outcome::Connected) {
            return Err(STOPPED.into());
        }
        Ok(result)
    }
}

/// Consume once in a committed Store::edit, including when the provider denies access.
/// An unrelated callback must not cancel an outstanding request.
pub fn take(p: &mut Profile, returned: Return) -> Result<Option<Exchange>> {
    let Return {
        provider,
        state_hash,
        grant,
    } = returned;
    let scope = Scope::new(p, provider)?;
    let pending = p.tracking.callbacks.get(&provider).ok_or(CLOSED)?;
    if !pending.valid(&scope) || !bool::from(pending.state_hash.ct_eq(&state_hash)) {
        return Err(CLOSED.into());
    }
    let lease = scope.acquire()?;
    let pending = p.tracking.callbacks.remove(&provider).ok_or(CLOSED)?;
    let mut login = Login {
        client: pending.client,
        secret: pending.secret,
        fixture: pending.fixture,
        ..Default::default()
    };
    let authorization = match grant {
        Grant::Denied => return Ok(None),
        Grant::Bearer(access, lifetime) => {
            login.access = access;
            login.expires_ms = lifetime.map_or(0, |seconds| now().saturating_add(seconds * 1000));
            None
        }
        Grant::Code(code) => Some((code, pending.verifier)),
    };
    Ok(Some(Exchange {
        job: Job {
            scope,
            login,
            request: Request::Restore,
            lease,
        },
        started: pending.started,
        authorization,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_bounds_and_locked_or_changed_profile() {
        assert!(elapsed(100, 99));
        assert!(!elapsed(100, 100 + LIMIT - 1));
        assert!(elapsed(100, 100 + LIMIT));
        let mut p = Profile::default();
        let _ = begin(&mut p, AniList, "fixture", "").unwrap();
        assert!(pending(&p, AniList));
        p.locked = true;
        assert!(!pending(&p, AniList));
        assert!(begin(&mut p, AniList, "fixture", "").is_err());
        p.locked = false;
        p.identity.remote_id.push('x');
        assert!(!pending(&p, AniList));
        p.identity.remote_id.pop();
        let item = p.tracking.callbacks.get_mut(&AniList).unwrap();
        item.started = now() - LIMIT;
        assert!(!pending(&p, AniList));
    }
}
