//! Known origins and endpoint paths only. Request bodies and provider error
//! details may contain credentials, so errors use fixed local messages.
use super::*;
mod media;
use std::io::Read;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const TOO_LARGE: &str = "This debrid response exceeds the library size limit.";
const SIGN_IN: &str = "The debrid service rejected the connection. Sign in again.";
const RETRY: &str = "The debrid service is busy. Try again later.";
const EXPIRED: &str = "This pairing code expired. Start sign-in again.";

pub(super) struct Client<'a> {
    agent: &'a ureq::Agent,
    alive: &'a AtomicBool,
    provider: Provider,
    scope: &'a Scope,
    fixture: Option<&'a str>,
    host: &'a str,
    key: &'a str,
    calls: u32,
    bytes: usize,
    start_time: Instant,
}

fn form(fields: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
}

enum Body {
    Empty,
    Json(Value),
    Form(String),
    Cached(String),
}

impl<'a> Client<'a> {
    pub fn new(
        agent: &'a ureq::Agent,
        alive: &'a AtomicBool,
        provider: Provider,
        scope: &'a Scope,
        fixture: Option<&'a str>,
        key: &'a str,
    ) -> Result<Self> {
        if agent.config().max_redirects() != 0
            || fixture.is_some() && !(cfg!(test) || net::isolated())
        {
            return Err("Use a debrid connection without redirects.".into());
        }
        if (cfg!(test) || net::isolated()) && fixture.is_none() {
            return Err("Choose an isolated debrid fixture.".into());
        }
        let host = fixture.unwrap_or(match provider {
            Provider::Torbox => "https://api.torbox.app",
            Provider::Premiumize => "https://www.premiumize.me",
        });
        Ok(Self {
            agent,
            alive,
            provider,
            scope,
            fixture,
            host,
            key,
            calls: 0,
            bytes: 0,
            start_time: Instant::now(),
        })
    }

    fn check(&self) -> Result<()> {
        tasks::check(self.alive)?;
        self.scope.live()?;
        if self.bytes >= 48 * 1024 * 1024 || self.calls >= 64 {
            return Err(TOO_LARGE.into());
        }
        if self.start_time.elapsed() > Duration::from_secs(60) {
            return Err(RETRY.into());
        }
        Ok(())
    }
    fn raw(&mut self, path: &str, body: Body, key: Option<&str>) -> Result<(u16, Value)> {
        self.check()?;
        self.calls += 1;
        let url = net::endpoint(&format!("{}{path}", self.host))?;
        if !path.starts_with('/') || url.origin().ascii_serialization() != self.host {
            return Err(INVALID.into());
        }
        let mut response=if matches!(body,Body::Empty){
            let mut r=self.agent.get(url.as_str()).config().timeout_global(Some(Duration::from_secs(14))).build()
                .header("Accept","application/json");
            if let Some(k)=key{r=r.header("Authorization",format!("Bearer {k}"))}
            r.call()
        }else{
            let mut r=self.agent.post(url.as_str()).config().timeout_global(Some(Duration::from_secs(14))).build()
                .header("Accept","application/json");
            if let Some(k)=key{r=r.header("Authorization",format!("Bearer {k}"))}
            match body{
                Body::Json(v)=>r.send_json(&v),
                Body::Form(v)=>r.header("Content-Type","application/x-www-form-urlencoded").send(v.as_bytes()),
                Body::Cached(magnet)=>{
                    // magnet is rebuilt exclusively from a validated content hash.
                    let boundary="KinnoCachedMediaBoundary";
                    let mut data=String::new();
                    for (field,value) in [("magnet",magnet.as_str()),("add_only_if_cached","true"),("allow_zip","false")]{
                        data.push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"));
                    }
                    data.push_str(&format!("--{boundary}--\r\n"));
                    r.header("Content-Type",format!("multipart/form-data; boundary={boundary}")).send(data.as_bytes())
                }
                Body::Empty=>unreachable!(),
            }
        }.map_err(|_|"Could not reach the debrid service.")?;
        tasks::check(self.alive)?;
        let code = response.status().as_u16();
        if (300..400).contains(&code) {
            return Err("The debrid service redirected this request.".into());
        }
        if code == 429 || code >= 500 {
            return Err(RETRY.into());
        }
        let max = if path.contains("/mylist?") || path == "/api/item/listall" {
            16 * 1024 * 1024
        } else {
            4 * 1024 * 1024
        };
        let mut bytes = Vec::new();
        let mut reader = response.body_mut().as_reader();
        let mut chunk = [0; 16384];
        loop {
            tasks::check(self.alive)?;
            let n = reader.read(&mut chunk).map_err(|_| INVALID)?;
            if n == 0 {
                break;
            }
            self.bytes += n;
            if bytes.len() + n > max || self.bytes > 48 * 1024 * 1024 {
                return Err(TOO_LARGE.into());
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        let data = serde_json::from_slice(&bytes).unwrap_or_default();
        Ok((code, data))
    }
    fn expect(&self, code: u16, data: Value) -> Result<Value> {
        if matches!(code, 401 | 403) {
            return Err(SIGN_IN.into());
        }
        if !(200..300).contains(&code) || !data.is_object() {
            return Err(INVALID.into());
        }
        let success = match self.provider {
            Provider::Torbox => data["success"] == true,
            Provider::Premiumize => text(&data["status"]).eq_ignore_ascii_case("success"),
        };
        if !success {
            let message = format!(
                "{} {} {}",
                text(&data["code"]),
                text(&data["message"]),
                text(&data["error"])
            )
            .to_ascii_lowercase();
            if message.contains("cache") || message.contains("not found") {
                return Err(MISS.into());
            }
            return Err(INVALID.into());
        }
        Ok(data)
    }
    fn authorized(&mut self, path: &str, body: Body) -> Result<Value> {
        let (code, data) = self.raw(path, body, Some(self.key))?;
        self.expect(code, data)
    }
    pub fn validate(&mut self, key: &str) -> Result<()> {
        let path = match self.provider {
            Provider::Torbox => "/v1/api/user/me",
            Provider::Premiumize => "/api/account/info",
        };
        let (code, data) = self.raw(path, Body::Empty, Some(key))?;
        self.expect(code, data)?;
        Ok(())
    }

    pub fn start(&mut self, client_id: String) -> Result<Device> {
        let (v, user_field, url_field) = match self.provider {
            Provider::Torbox => {
                let (code, v) = self.raw(
                    "/v1/api/user/auth/device/start?app=Kinno",
                    Body::Empty,
                    None,
                )?;
                (
                    self.expect(code, v)?["data"].take(),
                    "code",
                    "verification_url",
                )
            }
            Provider::Premiumize => {
                let (code, v) = self.raw(
                    "/token",
                    Body::Form(form(&[
                        ("client_id", &client_id),
                        ("response_type", "device_code"),
                    ])),
                    None,
                )?;
                if !(200..300).contains(&code) {
                    return Err(SIGN_IN.into());
                }
                (v, "user_code", "verification_uri")
            }
        };
        let device_code = credential(text(&v["device_code"])).map_err(|_| INVALID)?;
        let code = credential(text(&v[user_field])).map_err(|_| INVALID)?;
        let url = net::endpoint(text(&v[url_field])).map_err(|_| INVALID)?;
        let allowed = match self.provider {
            Provider::Torbox => "torbox.app",
            Provider::Premiumize => "premiumize.me",
        };
        let domain = url.domain().unwrap_or_default();
        if code.len() > 64
            || url.as_str().contains(&device_code)
            || if let Some(origin) = self.fixture {
                url.origin().ascii_serialization() != origin
            } else {
                url.scheme() != "https"
                    || url.port().is_some()
                    || !(domain == allowed || domain.ends_with(&format!(".{allowed}")))
            }
        {
            return Err(INVALID.into());
        }
        let start = now();
        let expires_ms = if let Ok(time) = OffsetDateTime::parse(text(&v["expires_at"]), &Rfc3339) {
            u64::try_from(time.unix_timestamp_nanos() / 1_000_000)
                .map_err(|_| EXPIRED)?
                .min(start + 3600000)
        } else {
            start + unsigned(&v["expires_in"]).unwrap_or(600).min(3600) * 1000
        };
        if expires_ms <= start {
            return Err(EXPIRED.into());
        }
        let interval_ms = unsigned(&v["interval"]).unwrap_or(5).clamp(1, 120) * 1000;
        Ok(Device {
            provider: self.provider,
            code,
            url: url.to_string(),
            device_code,
            client_id,
            scope: std::sync::Arc::new(self.scope.clone()),
            next_ms: start + interval_ms,
            expires_ms,
            interval_ms,
            fixture: self.fixture.map(str::to_owned),
        })
    }

    pub fn poll(&mut self, mut d: Device) -> Result<std::result::Result<String, Device>> {
        if now() >= d.expires_ms {
            return Err(EXPIRED.into());
        }
        let (code, v) = match self.provider {
            Provider::Torbox => self.raw(
                "/v1/api/user/auth/device/token",
                Body::Json(json!({"device_code":d.device_code})),
                None,
            )?,
            Provider::Premiumize => self.raw(
                "/token",
                Body::Form(form(&[
                    ("grant_type", "device_code"),
                    ("code", &d.device_code),
                    ("client_id", &d.client_id),
                ])),
                None,
            )?,
        };
        let payload = if self.provider == Provider::Torbox {
            &v["data"]
        } else {
            &v
        };
        if (200..300).contains(&code)
            && v["success"] != false
            && let Ok(key) = credential(text(&payload["access_token"]))
        {
            return Ok(Ok(key));
        }
        let reason = format!("{} {}", text(&v["error"]), text(&v["detail"])).to_ascii_lowercase();
        if reason.contains("expired") || reason.contains("invalid_grant") {
            return Err(EXPIRED.into());
        }
        if reason.contains("slow_down") {
            d.interval_ms = (d.interval_ms + 5000).min(120000)
        } else if !([
            "pending",
            "not authorized",
            "not been used",
            "not used yet",
            "scan the code",
        ]
        .iter()
        .any(|k| reason.contains(k))
            || (code == 400 && reason.trim().is_empty() && v.is_object()))
        {
            return Err(SIGN_IN.into());
        }
        d.next_ms = now() + d.interval_ms;
        Ok(Err(d))
    }
}
