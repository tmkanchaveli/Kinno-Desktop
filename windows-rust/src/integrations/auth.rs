use super::*;
use sha2::{Digest, Sha256};

const ENDED: &str = "The code expired. Request a new code.";
const DENIED: &str = "Authorization was denied. No account was connected.";

pub(super) fn credential(raw: &str) -> Result<String> {
    let v = raw.trim();
    if v.is_empty() || v.len() > 8192 || !v.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("Enter a valid tracker credential.".into());
    }
    Ok(v.to_string())
}

fn token(v: &Value) -> Result<String> {
    credential(v.as_str().ok_or(INVALID)?).map_err(|_| INVALID.into())
}

fn verify_url(p: Provider, v: &Value) -> Result<String> {
    let (host, fallback) = match p {
        Trakt => ("trakt.tv", "https://trakt.tv/activate"),
        Simkl => ("simkl.com", "https://simkl.com/pin"),
        WeTrakr => ("wetrakr.com", "https://wetrakr.com/activate"),
        MdbList => ("mdblist.com", "https://mdblist.com/device"),
        _ => return Err(INVALID.into()),
    };
    let candidate = v["verification_uri"]
        .as_str()
        .or(v["verification_url"].as_str())
        .unwrap_or(fallback);
    let url = Url::parse(candidate).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || url
            .host_str()
            .is_none_or(|h| h != host && h != format!("www.{host}") && h != format!("auth.{host}"))
    {
        return Err("The tracker supplied an untrusted sign-in address.".into());
    }
    Ok(url.into())
}
impl Client<'_> {
    pub(super) fn begin(&mut self, scope: &Scope) -> Result<Outcome> {
        let v = match self.provider {
            Trakt | WeTrakr => self.raw(
                "/oauth/device/code",
                Some(&json!({"client_id":self.login.client})),
                false,
                false,
            )?,
            Simkl => self.raw("/oauth/pin", None, false, false)?,
            MdbList => self.raw(
                "/oauth/device-authorization/",
                Some(&json!({"scope":"write","client_id":self.login.client})),
                false,
                false,
            )?,
            AniList | PublicMetaDb => {
                self.verify()?;
                return Ok(Outcome::Connected);
            }
        }
        .value()?;
        if self.provider == Simkl && v["result"] != "OK" {
            return Err(INVALID.into());
        }
        let code = token(&v["user_code"])?;
        if code.len() > 64 || !code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(INVALID.into());
        }
        let device = if self.provider == Simkl {
            code.clone()
        } else {
            token(&v["device_code"])?
        };
        let interval = v["interval"].as_u64().unwrap_or(5);
        let lifetime = v["expires_in"].as_u64().unwrap_or(600);
        if !(1..=3600).contains(&interval) || !(1..=86400).contains(&lifetime) {
            return Err(INVALID.into());
        }
        let stamp = now();
        Ok(Outcome::Device(Device {
            code,
            url: verify_url(self.provider, &v)?,
            device,
            next_ms: stamp + interval * 1000,
            expires_ms: stamp + lifetime * 1000,
            interval_ms: interval * 1000,
            scope: Arc::new(scope.clone()),
            login: Arc::new(self.login.clone()),
        }))
    }

    pub(super) fn poll(&mut self, mut d: Device) -> Result<Outcome> {
        if now() >= d.expires_ms {
            return Err(ENDED.into());
        }
        if now() < d.next_ms {
            return Ok(Outcome::Device(d));
        }
        let response=match self.provider{
            Trakt=>{
                let mut body=json!({"client_id":self.login.client,"code":d.device});
                if !self.login.secret.is_empty(){body["client_secret"]=json!(self.login.secret);}
                self.raw("/oauth/device/token",Some(&body),false,false)?
            }
            Simkl=>self.raw(&format!("/oauth/pin/{}",d.device),None,false,false)?,
            WeTrakr=>self.raw("/oauth/device/token",Some(&json!({"client_id":self.login.client,"code":d.device,"device_code":d.device})),false,false)?,
            MdbList=>self.raw("/oauth/token/",Some(&json!({"client_id":self.login.client,"scope":"write",
                "grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":d.device})),false,false)?,
            _=>return Err(INVALID.into())
        };
        let v = response.data;
        let error = v["error"].as_str().or(v["code"].as_str()).unwrap_or("");
        let status = response.code;
        if matches!(status, 410 | 409)
            || matches!(error, "expired_token" | "expired_code")
            || self.provider == Simkl && v["device_code"].is_string()
        {
            return Err(ENDED.into());
        }
        if matches!(status, 418 | 403) || error == "access_denied" {
            return Err(DENIED.into());
        }
        let slow = status == 429 || error == "slow_down";
        if slow
            || error == "authorization_pending"
            || self.provider == Trakt && status == 400 && error.is_empty()
            || self.provider == Simkl && v["result"] == "KO"
        {
            if slow {
                d.interval_ms = (d.interval_ms + 5000).min(3600000)
            }
            d.next_ms = now()
                + d.interval_ms.max(if status == 429 {
                    response.retry * 1000
                } else {
                    0
                });
            return Ok(Outcome::Device(d));
        }
        net::status(status)?;
        if self.provider == Simkl && v["result"] != "OK" {
            return Err(INVALID.into());
        }
        self.tokens(&v)?;
        self.verify()?;
        Ok(Outcome::Connected)
    }

    pub(super) fn tokens(&mut self, v: &Value) -> Result<()> {
        let access = token(&v["access_token"])?;
        let refresh = if !v["refresh_token"].is_null() {
            token(&v["refresh_token"])?
        } else if !v["new_refresh_token"].is_null() {
            token(&v["new_refresh_token"])?
        } else {
            self.login.refresh.clone()
        };
        if matches!(self.provider, Trakt | MdbList | WeTrakr) && refresh.is_empty() {
            return Err(INVALID.into());
        }
        if self.provider == MdbList
            && v["scope"]
                .as_str()
                .is_some_and(|s| !s.split_whitespace().any(|p| p == "write"))
        {
            return Err("Authorize write access to connect MDBList.".into());
        }
        if v["token_type"]
            .as_str()
            .is_some_and(|t| !t.eq_ignore_ascii_case("bearer"))
        {
            return Err(INVALID.into());
        }
        let expires = match v["expires_in"].as_u64() {
            Some(s @ 1..=315_360_000) => v["created_at"]
                .as_u64()
                .unwrap_or(now() / 1000)
                .saturating_add(s)
                .saturating_mul(1000),
            None if matches!(self.provider, Simkl | WeTrakr) => 0,
            _ => return Err(INVALID.into()),
        };
        if expires != 0 && expires <= now() {
            return Err(EXPIRED.into());
        }
        self.login.access = access;
        self.login.refresh = refresh;
        self.login.expires_ms = expires;
        Ok(())
    }

    pub(super) fn refresh(&mut self) -> Result<()> {
        if self.login.refresh.is_empty() {
            return Err(EXPIRED.into());
        }
        let mut body = json!({"grant_type":"refresh_token","client_id":self.login.client,"refresh_token":self.login.refresh});
        let path = match self.provider {
            Trakt => {
                if !self.login.secret.is_empty() {
                    body["client_secret"] = json!(self.login.secret);
                }
                body["redirect_uri"] = json!("nuvio://auth/trakt");
                "/oauth/token"
            }
            MdbList => "/oauth/token/",
            WeTrakr => {
                body = json!({"refresh_token":self.login.refresh});
                "/oauth/token/refresh"
            }
            _ => return Err(EXPIRED.into()),
        };
        let r = self.raw(path, Some(&body), false, false)?;
        if matches!(r.code, 400 | 401 | 403) {
            return Err(EXPIRED.into());
        }
        self.tokens(&r.value()?)
    }

    pub(super) fn verify(&mut self) -> Result<()> {
        let id = |v: &Value| {
            v.as_u64()
                .filter(|n| *n > 0)
                .map(|n| n.to_string())
                .or_else(|| {
                    v.as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
                        })
                        .map(str::to_string)
                })
        };
        let (subject, name) = match self.provider {
            Trakt => {
                let v = self.get("/users/settings")?;
                let u = &v["user"];
                (
                    if self.login.subject.starts_with("slug:") {
                        id(&u["ids"]["slug"]).map(|s| format!("slug:{s}"))
                    } else {
                        id(&u["ids"]["trakt"])
                            .or_else(|| id(&u["ids"]["slug"]).map(|s| format!("slug:{s}")))
                    },
                    id(&u["username"]),
                )
            }
            Simkl => {
                let v = self
                    .fetch("/users/settings", Some(&json!({})), false)?
                    .value()?;
                (id(&v["account"]["id"]), id(&v["user"]["name"]))
            }
            WeTrakr => {
                let v = self.get("/account/settings")?;
                (
                    id(&v["id"])
                        .or_else(|| id(&v["user"]["id"]))
                        .or_else(|| id(&v["info"]["id"])),
                    id(&v["info"]["username"])
                        .or_else(|| id(&v["user"]["username"]))
                        .or_else(|| id(&v["username"])),
                )
            }
            MdbList => {
                let v = self.get("/user")?;
                (
                    id(&v["user_id"]).or_else(|| id(&v["id"])),
                    id(&v["username"]),
                )
            }
            AniList => {
                let v = self
                    .fetch(
                        "/",
                        Some(&json!({"query":"query { Viewer { id name } }"})),
                        false,
                    )?
                    .value()?;
                let user = &v["data"]["Viewer"];
                (id(&user["id"]), id(&user["name"]))
            }
            PublicMetaDb => {
                let v = self.get("/api/external/lists?page=1&perPage=1")?;
                if !v.is_array()
                    && !v["data"].is_array()
                    && !v["lists"].is_array()
                    && !v["items"].is_array()
                {
                    return Err(INVALID.into());
                }
                (
                    Some(format!(
                        "{:x}",
                        Sha256::digest(self.login.access.as_bytes())
                    )),
                    None,
                )
            }
        };
        let subject = subject.ok_or(INVALID)?;
        if !self.login.subject.is_empty() && self.login.subject != subject {
            // A rotated token for a different account is unusable. Do not
            // issue a second request on that account or retain its secrets.
            self.login.access.clear();
            self.login.refresh.clear();
            return Err(
                "This account does not match. Reconnect the original tracker account.".into(),
            );
        }
        self.verified = true;
        self.login.subject = subject;
        self.login.display = name
            .filter(|n| {
                !n.contains("://")
                    && [
                        &self.login.access,
                        &self.login.refresh,
                        &self.login.secret,
                        &self.login.client,
                    ]
                    .into_iter()
                    .all(|s| s.is_empty() || !n.contains(s))
            })
            .unwrap_or_default();
        Ok(())
    }
}
