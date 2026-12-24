//! SkipIntroApi contracts. Request credentials only go to their configured
//! service. Reject redirects, stale responses and oversized bodies. No
//! account/token, source URL or provider-supplied text is returned to the UI.
use super::{
    Interval, Kind, Lookup, Policy, Properties, intervals,
    lookup::{Ids, imdb, number},
    milliseconds,
};
use crate::net;
use serde_json::{Value as V, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use url::Url;

mod actions;
mod anime;
mod mapping;
mod settings;
pub use actions::{Contribution, KeyCheck, SubmitError};
pub use settings::{Capabilities, KEYS, import, set, valid_key};
const ANIME_FIXTURE: &str = "review-anime-client";
const INTRO_FIXTURE: &str = "review-intro-key";
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct Services {
    enabled: bool,
    anime_enabled: bool,
    intro_enabled: bool,
    submit_enabled: bool,
    anime_key: bool,
    has_submit_key: bool,
    owner: Option<(u8, std::sync::Weak<()>)>,
    intro: String,
    aniskip: String,
    graphql: String,
    simkl: String,
    tmdb: String,
    anime_client: String,
    simkl_client: String,
    tmdb_key: String,
    submit_key: String,
}
impl From<&Properties> for Services {
    fn from(settings: &Properties) -> Self {
        let read = |name: &str| settings.get(name).map_or("", String::as_str);
        let isolated = net::isolated();
        let anime_enabled = read("animeskip_enabled") == "true";
        let server = option_env!("INTRODB_API_URL")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/');
        // A configured legacy build retains its behavior. New public reads are opt-in.
        let intro_enabled = match settings.get("introdb_lookup_enabled") {
            Some(value) => value == "true",
            None => !server.is_empty() || isolated,
        };
        let submit_enabled = read("intro_submit_enabled") == "true";
        let anime_key = valid_key(read("animeskip_client_id"));
        let has_submit_key = valid_key(read("introdb_api_key"));
        let mut services = Self {
            enabled: Policy::from(settings).enabled,
            anime_enabled,
            intro_enabled,
            submit_enabled,
            anime_key,
            has_submit_key,
            owner: None,
            intro: if server.is_empty() {
                "https://api.introdb.app"
            } else {
                server
            }
            .into(),
            aniskip: "https://api.aniskip.com/v2".into(),
            graphql: "https://api.anime-skip.com".into(),
            simkl: "https://api.simkl.com".into(),
            tmdb: "https://api.themoviedb.org/3".into(),
            anime_client: if anime_enabled && anime_key {
                read("animeskip_client_id").trim_matches(' ').into()
            } else {
                String::new()
            },
            simkl_client: option_env!("SIMKL_CLIENT_ID")
                .unwrap_or_default()
                .trim()
                .into(),
            tmdb_key: read("tmdb_api_key").into(),
            submit_key: if submit_enabled && has_submit_key {
                read("introdb_api_key").trim_matches(' ').into()
            } else {
                String::new()
            },
        };
        if isolated {
            // Do not forward stored credentials to an overridden test server.
            let root = std::env::var("KINNO_REVIEW_SKIP_URL").unwrap_or_default();
            let root = root.trim_end_matches('/');
            let fixture = net::endpoint(root)
                .ok()
                .filter(|u| u.query().is_none() && u.path() == "/");
            services.enabled &= fixture.is_some();
            services.intro = if fixture.is_some() {
                root.into()
            } else {
                String::new()
            };
            services.aniskip = format!("{}/v2", services.intro);
            services.graphql = services.intro.clone();
            services.simkl = services.intro.clone();
            services.tmdb = format!("{}/3", services.intro);
            services.simkl_client.clear();
            services.tmdb_key.clear();
            if services.anime_client != ANIME_FIXTURE {
                services.anime_client.clear();
            }
            if services.submit_key != INTRO_FIXTURE {
                services.submit_key.clear();
            }
        } else if !services.intro.starts_with("https://") {
            services.intro.clear();
        }
        services
    }
}
struct Run<'a> {
    services: &'a Services,
    agent: &'a ureq::Agent,
    alive: &'a AtomicBool,
    started: Instant,
}
impl Run<'_> {
    fn remaining(&self) -> Option<Duration> {
        if !self.alive.load(Ordering::Acquire) || !self.services.current() {
            return None;
        }
        Duration::from_secs(4)
            .checked_sub(self.started.elapsed())
            .filter(|d| !d.is_zero())
    }
    fn get(&self, url: &Url, bearer: Option<&str>) -> Option<V> {
        let mut request = self
            .agent
            .get(url.as_str())
            .config()
            .max_redirects(0)
            .timeout_global(Some(self.remaining()?))
            .build();
        if let Some(token) = bearer {
            request = request.header("Authorization", format!("Bearer {token}"))
        }
        let response = request.call().ok()?;
        let result = decode(response)?;
        self.remaining()?;
        Some(result)
    }
}
fn decode(mut response: ureq::http::Response<ureq::Body>) -> Option<V> {
    if response.status() != 200 {
        return None;
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .ok()?;
    serde_json::from_slice(&body).ok()
}
fn endpoint(root: &str, path: &str) -> Option<Url> {
    let url = net::endpoint(root).ok()?;
    if url.query().is_some() {
        return None;
    }
    net::endpoint(&format!("{root}/{path}")).ok()
}
fn token(key: &str) -> bool {
    !key.is_empty() && key.len() <= 4096 && key.bytes().all(|b| b.is_ascii_graphic())
}
impl Services {
    fn current(&self) -> bool {
        self.owner
            .as_ref()
            .is_none_or(|(_, viewer)| viewer.strong_count() != 0)
    }
    pub fn configured(&self) -> bool {
        endpoint(&self.intro, "segments").is_some()
    }
    pub fn fetch(&self, agent: &ureq::Agent, alive: &AtomicBool, lookup: &Lookup) -> Vec<Interval> {
        if !self.capabilities().lookup_ready || !alive.load(Ordering::Acquire) {
            return vec![];
        }
        let run = Run {
            services: self,
            agent,
            alive,
            started: Instant::now(),
        };
        let mut result = run.resolve(lookup).unwrap_or_default();
        if !alive.load(Ordering::Acquire) || !self.current() {
            result.clear()
        }
        result
    }
}

fn time(v: &V, key: &str) -> Option<u64> {
    let seconds = &v[format!("{key}_sec")];
    if !seconds.is_null() {
        milliseconds(seconds.as_f64()?)
    } else {
        v[format!("{key}_ms")].as_u64()
    }
}
fn introdb(data: &V, id: &str, episode: Option<(u32, u32)>) -> Vec<Interval> {
    if !data["imdb_id"].is_null() && data["imdb_id"] != id {
        return vec![];
    }
    let mut output = Vec::new();
    let mut add = |field: &str, kind: Kind| {
        let v = &data[field];
        if let (Some(start_ms), Some(end_ms)) = (time(v, "start"), time(v, "end")) {
            let i = Interval {
                start_ms,
                end_ms,
                kind,
                provider: "introdb",
            };
            if i.valid() {
                output.push(i);
            }
        }
    };
    if let Some((s, e)) = episode {
        if (!data["season"].is_null() && data["season"] != s)
            || (!data["episode"].is_null() && data["episode"] != e)
        {
            return vec![];
        }
        add("intro", Kind::Intro);
        add("recap", Kind::Recap);
        add("outro", Kind::Outro);
        output
    } else {
        add("outro", Kind::MovieCredits);
        add("post_credits", Kind::PostCredits);
        intervals(&[], 0, &output, true)
    }
}
impl Run<'_> {
    fn intro(&self, imdb: &str, episode: Option<(u32, u32)>) -> Option<Vec<Interval>> {
        if !self.services.intro_enabled {
            return None;
        }
        let mut url = endpoint(&self.services.intro, "segments")?;
        url.query_pairs_mut().append_pair("imdb_id", imdb);
        if let Some((s, e)) = episode {
            url.query_pairs_mut()
                .append_pair("season", &s.to_string())
                .append_pair("episode", &e.to_string());
        } else {
            url.query_pairs_mut().append_pair("is_movie", "true");
        }
        Some(introdb(&self.get(&url, None)?, imdb, episode))
    }
}
