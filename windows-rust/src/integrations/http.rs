use super::*;
use std::time::{Duration, Instant};

pub(super) struct Response {
    pub code: u16,
    pub data: Value,
    pub pages: Option<usize>,
    pub items: Option<usize>,
    pub page: Option<usize>,
    pub next: Option<String>,
    pub more: bool,
    pub retry: u64,
}
impl Response {
    pub fn value(self) -> Result<Value> {
        net::status(self.code)?;
        if self.data.is_null() {
            return Err(INVALID.into());
        }
        Ok(self.data)
    }
}
pub(super) struct Client<'a> {
    agent: &'a ureq::Agent,
    pub alive: &'a AtomicBool,
    pub provider: Provider,
    pub login: &'a mut Login,
    pub attempted: bool,
    pub permission: Option<automatic::Permit>,
    pub retry_ms: u64,
    calls: usize,
    total: usize,
    last: Option<Instant>,
    refreshed: bool,
    pub verified: bool,
}
impl<'a> Client<'a> {
    pub fn new(
        agent: &'a ureq::Agent,
        alive: &'a AtomicBool,
        provider: Provider,
        login: &'a mut Login,
    ) -> Self {
        Self {
            agent,
            alive,
            provider,
            login,
            attempted: false,
            permission: None,
            retry_ms: 0,
            calls: 0,
            total: 0,
            last: None,
            refreshed: false,
            verified: false,
        }
    }
    fn url(&self, path: &str) -> Result<Url> {
        let host = self
            .login
            .fixture
            .as_deref()
            .unwrap_or(match self.provider {
                Trakt if path.starts_with("/oauth/") => "https://auth.trakt.tv",
                Trakt => "https://api.trakt.tv",
                Simkl => "https://api.simkl.com",
                MdbList => "https://api.mdblist.com",
                WeTrakr => "https://api.wetrakr.com",
                PublicMetaDb => "https://publicmetadb.com",
                AniList => "https://graphql.anilist.co",
            });
        if !path.starts_with('/') || path.contains('\\') {
            return Err(INVALID.into());
        }
        let mut url = net::endpoint(&format!("{host}{path}"))?;
        if url.origin().ascii_serialization() != host {
            return Err(INVALID.into());
        }
        if self.provider == Simkl {
            url.query_pairs_mut()
                .append_pair("client_id", &self.login.client)
                .append_pair("app-name", "Kinno")
                .append_pair("app-version", env!("CARGO_PKG_VERSION"));
        }
        Ok(url)
    }

    pub fn raw(
        &mut self,
        path: &str,
        body: Option<&Value>,
        authorized: bool,
        write: bool,
    ) -> Result<Response> {
        if self.agent.config().max_redirects() != 0 {
            return Err("Use a tracker connection without redirects.".into());
        }
        let url = self.url(path)?;
        if self.calls >= 256 || self.total > 24 * 1024 * 1024 {
            return Err("The tracker library is too large for a single update. Your last snapshot is unchanged.".into());
        }
        if self.login.fixture.is_none()
            && let Some(last) = self.last
        {
            let spacing = Duration::from_millis(match self.provider {
                MdbList => 550,
                WeTrakr => 300,
                AniList => 2200,
                _ => 120,
            });
            while last.elapsed() < spacing {
                tasks::check(self.alive)?;
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        tasks::check(self.alive)?;
        if let Some(permission) = &self.permission {
            permission.check()?
        }
        self.calls += 1;
        self.last = Some(Instant::now());
        let mut headers = vec![("Accept", "application/json".to_owned())];
        if authorized {
            headers.push(("Authorization", format!("Bearer {}", self.login.access)));
        }
        if self.provider == Trakt && !path.starts_with("/oauth/") {
            headers.push(("trakt-api-key", self.login.client.clone()));
            headers.push(("trakt-api-version", "2".into()));
        }
        if self.provider == WeTrakr {
            headers.push(("wetrakr-api-key", self.login.client.clone()));
            headers.push(("wetrakr-api-version", "1".into()));
        }
        let mut response = if let Some(body) = body {
            let mut r = self.agent.post(url.as_str());
            for (key, value) in headers {
                r = r.header(key, value)
            }
            if write {
                tasks::check(self.alive)?;
                if let Some(permission) = &self.permission {
                    permission.check()?
                }
                self.attempted = true;
            }
            if self.provider == MdbList && path.starts_with("/oauth/") {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                for (k, v) in body.as_object().ok_or(INVALID)? {
                    form.append_pair(k, v.as_str().ok_or(INVALID)?);
                }
                r.header("Content-Type", "application/x-www-form-urlencoded")
                    .send(form.finish().as_bytes())
            } else {
                r.send_json(body)
            }
        } else if write {
            if self.provider != PublicMetaDb
                || !authorized
                || !self.verified
                || !path.starts_with("/api/external/")
            {
                return Err(INVALID.into());
            }
            let mut r = self.agent.delete(url.as_str());
            for (key, value) in headers {
                r = r.header(key, value)
            }
            self.attempted = true;
            r.call()
        } else {
            let mut r = self.agent.get(url.as_str());
            for (key, value) in headers {
                r = r.header(key, value)
            }
            r.call()
        }
        .map_err(net::failure)?;
        let code = response.status().as_u16();
        let header = |s: &str| {
            response
                .headers()
                .get(s)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let pages = header("x-pagination-page-count")
            .map(|n| n.parse::<usize>().map_err(|_| INVALID))
            .transpose()?;
        let numeric = |s: &str| {
            header(s)
                .map(|n| n.parse::<usize>().map_err(|_| INVALID))
                .transpose()
        };
        let items = numeric("x-pagination-item-count")?;
        let page = numeric("x-pagination-page")?;
        let more = header("x-has-more").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let next = if self.provider == WeTrakr {
            header("x-pagination-next")
        } else {
            header("x-next-cursor")
        };
        let retry = header("retry-after")
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(60)
            .clamp(1, 86400);
        if code == 429 {
            self.retry_ms = now() + retry * 1000;
        }
        if write && matches!(code, 400 | 401 | 403 | 404 | 405 | 422 | 429) {
            self.attempted = false;
        }
        if (300..400).contains(&code) {
            net::status(code)?
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| INVALID)?;
        tasks::check(self.alive)?;
        self.total += bytes.len();
        let data = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(Response {
            code,
            data,
            pages,
            items,
            more,
            page,
            next,
            retry,
        })
    }

    pub fn fetch(&mut self, path: &str, body: Option<&Value>, write: bool) -> Result<Response> {
        if !self.verified
            && !self.refreshed
            && self.login.expires_ms > 0
            && self.login.expires_ms <= now() + 60_000
        {
            self.refreshed = true;
            self.refresh()?;
        }
        let mut response = self.raw(path, body, true, write)?;
        // Never replay a mutation. Renew before the next explicit action.
        if response.code == 401 && !self.verified && !self.refreshed && !write {
            self.refreshed = true;
            self.refresh()?;
            response = self.raw(path, body, true, false)?;
        }
        if response.code == 401 {
            // A later page must not silently continue as a different identity.
            self.login.expires_ms = 1;
            return Err(EXPIRED.into());
        }
        Ok(response)
    }
    pub fn get(&mut self, path: &str) -> Result<Value> {
        self.fetch(path, None, false)?.value()
    }
}
