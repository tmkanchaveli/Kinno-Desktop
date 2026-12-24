use super::*;
use std::{
    io::Read,
    time::{Duration, Instant},
};
use url::Url;

pub struct Job {
    plan: Plan,
    url: Url,
    address: String,
    keep_active: Option<usize>,
}

pub struct Review {
    plan: Plan,
    encoded: String,
    pub summary: Summary,
}

impl Job {
    /// An import or refresh is the only network operation in this module.
    /// No redirects, inherited headers, image downloads or polling.
    pub fn import(p: &Profile, raw: &str) -> Result<Self> {
        if p.needs_pin() {
            return Err(STALE.into());
        }
        let address = raw.trim();
        if address.contains('\\')
            || address.chars().any(char::is_whitespace)
            || address
                .split_once("://")
                .is_none_or(|(_, rest)| rest.starts_with('/'))
        {
            return Err("Check the badge set address.".into());
        }
        let url = net::endpoint(address)?;
        let rules = Rules::read(&p.settings)?;
        if rules.entries.len() >= LIMIT && rules.index(address).is_none() {
            return Err(FULL.into());
        }
        Ok(Self {
            plan: Plan::new(p),
            url,
            address: address.into(),
            keep_active: None,
        })
    }

    pub fn refresh(p: &Profile, index: usize) -> Result<Self> {
        if p.needs_pin() {
            return Err(STALE.into());
        }
        let rules = Rules::read(&p.settings)?;
        let mut job = Self::import(p, source(rules.entries.get(index).ok_or(STALE)?))?;
        job.keep_active = rules.entries.iter().position(|item|item["isActive"]==true);
        Ok(job)
    }

    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Review> {
        tasks::check(alive)?;
        if agent.config().max_redirects() != 0
            || cfg!(test)
                && !matches!(self.url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        {
            return Err("The badge service is unavailable in this mode.".into());
        }
        let cap = Duration::from_secs(10);
        let timeout = agent.config().timeouts().global.unwrap_or(cap).min(cap);
        let deadline = Instant::now() + timeout;
        let mut response = agent
            .get(self.url.as_str())
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("Accept", "application/json")
            .call()
            .map_err(net::failure)?;
        tasks::check(alive)?;
        net::status(response.status().as_u16())?;
        if response.status().as_u16() != 200 {
            return Err(UNKNOWN.into());
        }
        if response
            .headers()
            .get("content-length")
            .and_then(|s| s.to_str().ok())
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|n| n > MAX_BYTES)
        {
            return Err(TOO_LARGE.into());
        }
        let mut bytes = Vec::new();
        let mut reader = response.body_mut().as_reader();
        let mut chunk = [0u8; 8192];
        loop {
            tasks::check(alive)?;
            if Instant::now() >= deadline {
                return Err("The badge download took too long.".into());
            }
            let n = reader
                .read(&mut chunk)
                .map_err(|_| "The badge download was interrupted.")?;
            if n == 0 {
                break;
            }
            if bytes.len() + n > MAX_BYTES {
                return Err(TOO_LARGE.into());
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        self.review(&bytes, alive)
    }

    fn review(self, bytes: &[u8], alive: &AtomicBool) -> Result<Review> {
        tasks::check(alive)?;
        if bytes.len() > MAX_BYTES {
            return Err(TOO_LARGE.into());
        }
        let mut item: Value = serde_json::from_slice(bytes).map_err(|_| UNKNOWN)?;
        if filters(&item).len() > MAX_FILTERS {
            return Err(TOO_LARGE.into());
        }
        validate_shapes(&item)?;
        // Only the requested URL determines identity. The response cannot
        // redirect a future refresh or activate a different saved source.
        item["sourceUrl"] = self.address.into();
        item["isActive"] = true.into();
        let mut rules = Rules::read(&self.plan.settings)?;
        let index = rules.index(source(&item)).unwrap_or(rules.entries.len());
        let mut summary = summary(index, &item);
        engine::validate(&item, &mut summary, alive)?;
        if index == rules.entries.len() {
            rules.entries.push(item);
        } else {
            rules.entries[index] = item;
        }
        let selected = self.keep_active.unwrap_or(index);
        summary.active = selected == index;
        rules.select(selected);
        let encoded = rules.encode()?;
        tasks::check(alive)?;
        Ok(Review {
            plan: self.plan,
            encoded,
            summary,
        })
    }
}

impl Review {
    /// Apply inside Store::edit. A late or duplicate reply cannot overwrite
    /// a different viewer's choices, a removal or a more recent import.
    pub fn apply(&self, p: &mut Profile) -> Result<()> {
        if !self.plan.current(p) {
            return Err(STALE.into());
        }
        p.settings.insert(RULES.into(), self.encoded.clone());
        Ok(())
    }
}
