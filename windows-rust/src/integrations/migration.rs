//! Legacy tracker credentials are inert until a user chooses to reconnect.
//! Never copy an in-progress device authorization, outbox or another slot.
use super::*;
use crate::storage::Legacy;
use sha2::{Digest, Sha256};

const ABSENT: &str = "This profile has no verified saved tracker login. Sign in again.";
fn choice(v: &Value) -> Option<Provider> {
    let raw = v.as_str()?;
    Provider::ALL
        .into_iter()
        .find(|p| p.label().eq_ignore_ascii_case(raw))
}

fn saved(slot: u8, p: Provider, legacy: &Legacy) -> Option<Login> {
    let name = p.label().to_ascii_lowercase();
    let props = legacy.get(&format!("nuvio_{name}_auth"))?;
    let raw = if p == Simkl {
        props.get(&format!("simkl_auth_metadata_{slot}"))
    } else {
        props
            .get(&format!("{name}_auth_payload_{slot}"))
            .or_else(|| {
                if p == Trakt && slot == 1 {
                    props.get("trakt_auth")
                } else {
                    None
                }
            })
    }?;
    let v: Value = serde_json::from_str(raw).ok()?;
    let credentials = if p == MdbList { &v["tokens"] } else { &v };
    let access = auth::credential(match p {
        Simkl => props.get(&format!("simkl_access_token_{slot}"))?,
        PublicMetaDb => v["apiKey"].as_str()?,
        _ => credentials["accessToken"].as_str()?,
    })
    .ok()?;
    let refresh = if matches!(p, Trakt | MdbList | WeTrakr) {
        auth::credential(credentials["refreshToken"].as_str()?).ok()?
    } else {
        String::new()
    };
    let subject = match p {
        Trakt => format!("slug:{}", auth::credential(v["userSlug"].as_str()?).ok()?),
        PublicMetaDb => format!("{:x}", Sha256::digest(access.as_bytes())),
        _ => match p {
            Simkl => &v["accountId"],
            AniList => &v["viewer"]["id"],
            MdbList => &v["user"]["user_id"],
            _ => &v["user"]["id"],
        }
        .as_u64()
        .filter(|n| *n > 0)?
        .to_string(),
    };
    let expires_ms = if p == Trakt {
        v["createdAt"]
            .as_u64()?
            .checked_add(v["expiresIn"].as_u64()?)?
            .checked_mul(1000)?
    } else {
        credentials["expiresAtEpochMs"]
            .as_u64()
            .or(v["tokenExpiresAtEpochMs"].as_u64())
            .unwrap_or_default()
    };
    Some(Login {
        access,
        refresh,
        subject,
        expires_ms,
        ..Default::default()
    })
}

pub fn migrate(p: &mut Profile, legacy: &Legacy) -> Result<()> {
    if let Some(value) = legacy
        .get("nuvio_trakt_comments")
        .and_then(|s| s.get(&format!("{}_{}", comments::ENABLED, p.slot)))
    {
        p.settings
            .entry(comments::ENABLED.into())
            .or_insert_with(|| value.clone());
    }
    lists::migrate(p, legacy);
    posters::import(p, legacy)?;
    debrid::import(p, legacy)?;
    plugins::import(p, legacy);
    let settings = legacy
        .get("nuvio_trakt_settings")
        .and_then(|s| s.get(&format!("trakt_settings_{}", p.slot)));
    if let Some(s) = settings {
        let prefs: Value =
            serde_json::from_str(s).map_err(|_| "The copied tracker settings are unreadable.")?;
        if !prefs.is_object() {
            return Err("The copied tracker settings are unreadable.".into());
        }
        choices::import(p, &prefs);
        p.tracking.library = choice(&prefs["librarySourceMode"]);
        p.tracking.progress = choice(&prefs["watchProgressSource"]);
    }
    for provider in Provider::ALL {
        let login = saved(p.slot, provider, legacy);
        if login.is_some()
            || p.tracking.library == Some(provider)
            || p.tracking.progress == Some(provider)
        {
            p.tracking.remember_authority(provider, login.as_ref());
        }
        if login.is_some() {
            p.tracking.copied.push(provider)
        }
    }
    Ok(())
}
impl Tracking {
    pub fn imported(&self, p: Provider) -> bool {
        self.copied.contains(&p) && !self.connected(p)
    }
}

impl Job {
    /// Explicit activation only. Trakt, MDBList, Simkl and WeTrakr need
    /// their own original app registrations. Never route these to fixtures.
    pub fn restore(
        p: &Profile,
        provider: Provider,
        legacy: &Legacy,
        client_id: &str,
        client_secret: &str,
    ) -> Result<Self> {
        let scope = Scope::new(p, provider)?;
        if net::isolated() || !p.tracking.imported(provider) {
            return Err(ABSENT.into());
        }
        let mut login = saved(p.slot, provider, legacy).ok_or(ABSENT)?;
        if provider.device() {
            login.client = auth::credential(client_id)?;
        }
        if provider == Trakt && !client_secret.is_empty() {
            login.secret = auth::credential(client_secret)?;
        }
        if login.expires_ms > 0 && login.expires_ms <= now() && login.refresh.is_empty() {
            return Err(EXPIRED.into());
        }
        let lease = scope.acquire()?;
        Ok(Self {
            scope,
            login,
            lease,
            request: Request::Restore,
        })
    }
}
