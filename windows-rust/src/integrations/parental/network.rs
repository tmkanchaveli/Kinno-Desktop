use super::*;
use std::io::Read;

const BUDGET: Duration = Duration::from_secs(6);
const GUIDE_BYTES: usize = 512 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Endpoints {
    guide: String,
    mapping: Option<String>,
}

impl Endpoints {
    #[cfg(not(test))]
    pub(super) fn current(map: bool) -> Option<Self> {
        if net::isolated() {
            return Self::review(
                std::env::var("KINNO_PARENTAL_FIXTURE").ok().as_deref(),
                map,
                std::env::var("KINNO_TMDB_FIXTURE").ok().as_deref(),
            );
        }
        Some(Self {
            guide: "https://api.tiffara.com".into(),
            mapping: map.then(|| "https://api.themoviedb.org/3".into()),
        })
    }

    pub(super) fn review(guide: Option<&str>, map: bool, metadata: Option<&str>) -> Option<Self> {
        fn local(raw: &str) -> Option<String> {
            if !raw.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port = raw.parse::<u16>().ok().filter(|port| *port > 0)?;
            Some(format!("http://127.0.0.1:{port}"))
        }
        Some(Self {
            guide: local(guide?)?,
            mapping: if map {
                Some(format!("{}/3", local(metadata?)?))
            } else {
                None
            },
        })
    }
}

pub(super) fn credential(p: &Profile) -> Option<&str> {
    let value = p.settings.get(tmdb::CREDENTIAL)?.trim();
    let key = value.strip_prefix("Bearer ").unwrap_or(value).trim();
    (!key.is_empty()
        && key.len() <= 4096
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)))
    .then_some(key)
}

fn read(
    agent: &ureq::Agent,
    alive: &AtomicBool,
    deadline: Instant,
    address: &str,
    credential: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>> {
    tasks::check(alive)?;
    let mut url = net::endpoint(address)?;
    if agent.config().max_redirects() != 0
        || (cfg!(test) || net::isolated()) && url.host_str() != Some("127.0.0.1")
    {
        return Err(INVALID.into());
    }
    let bearer = credential.filter(|v| v.contains('.'));
    if let Some(key) = credential
        && bearer.is_none()
    {
        url.query_pairs_mut().append_pair("api_key", key);
    }
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(INVALID)?;
    let mut req = agent
        .get(url.as_str())
        .config()
        .timeout_global(Some(remaining))
        .build()
        .header("Accept", "application/json");
    if let Some(token) = bearer {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = req.call().map_err(net::failure)?;
    tasks::check(alive)?;
    if response.status().as_u16() != 200
        || response
            .headers()
            .get("content-length")
            .and_then(|n| n.to_str().ok())
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|n| n > limit)
    {
        return Err(INVALID.into());
    }
    let mut reader = response.body_mut().as_reader();
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        tasks::check(alive)?;
        if Instant::now() >= deadline {
            return Err(INVALID.into());
        }
        let n = reader.read(&mut buf).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > limit {
            return Err(INVALID.into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    tasks::check(alive)?;
    Ok(bytes)
}

#[derive(Deserialize)]
struct External {
    id: Option<u32>,
    imdb_id: String,
}

pub(super) fn fetch(job: &Job, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Vec<Warning>> {
    let total = agent
        .config()
        .timeouts()
        .global
        .unwrap_or(BUDGET)
        .min(BUDGET);
    let deadline = Instant::now() + total;
    let id = match &job.scope.target {
        Lookup::Imdb(id) => id.clone(),
        &Lookup::Tmdb { movie, id } => {
            let base = job.endpoints.mapping.as_deref().ok_or(INVALID)?;
            let kind = if movie { "movie" } else { "tv" };
            let data = read(
                agent,
                alive,
                deadline,
                &format!("{base}/{kind}/{id}/external_ids"),
                Some(job.credential.as_deref().ok_or(INVALID)?),
                64 * 1024,
            )?;
            let mapped: External = serde_json::from_slice(&data).map_err(|_| INVALID)?;
            if mapped.id.is_some_and(|got| got != id) {
                return Err(INVALID.into());
            }
            imdb(mapped.imdb_id.trim()).ok_or(INVALID)?.to_owned()
        }
    };
    let address = format!("{}/titles/{id}/parentsGuide", job.endpoints.guide);
    let body = read(agent, alive, deadline, &address, None, GUIDE_BYTES)?;
    parse(&body)
}
