//! A single explicit invocation for the plugin settings screen. The job
//! owns the approved program and configuration only until execution ends.
//! Its reply contains neither of them, and cannot be used for playback.
use super::*;
use std::sync::Weak;

const NEED_NETWORK: &str = "Allow network access for this repository and scraper before testing.";
const BAD_TYPE: &str = "This scraper does not support a movie or episode test.";
const SAMPLE_ROWS: usize = 8;

pub struct ScraperTest {
    invocation: Invocation,
    stamp: Stamp,
    episode: bool,
}
pub struct TestReply {
    stamp: Stamp,
    result: Result<TestSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestSummary {
    pub episode: bool,
    pub count: usize,
    /// Up to eight labels from a fixed vocabulary. No plugin-controlled text.
    pub qualities: Vec<&'static str>,
}

struct Stamp {
    viewer: Scope,
    owner: Option<Scope>,
    id: String,
    code: Weak<str>,
    fingerprint: String,
}

fn exact<'a>(plugins: &'a Plugins, id: &str) -> Result<(&'a Repository, &'a Scraper)> {
    let mut found = plugins.repositories.iter().flat_map(|r| {
        r.scrapers
            .iter()
            .filter(|s| s.id == id)
            .map(move |s| (r, s))
    });
    let (repo, script) = found.next().ok_or(DISABLED)?;
    if id.is_empty()
        || repo.id.is_empty()
        || found.next().is_some()
        || plugins
            .repositories
            .iter()
            .filter(|r| r.id == repo.id)
            .count()
            != 1
    {
        return Err(STALE.into());
    }
    if !plugins.enabled || !repo.enabled || !script.installed() || !script.enabled {
        return Err(DISABLED.into());
    }
    Ok((repo, script))
}

impl Stamp {
    fn capture(d: &Data, id: &str) -> Result<(Self, bool)> {
        let p = d.active();
        let viewer = Scope::capture(p)?;
        let primary = access::owner(d);
        let (repo, script) = exact(&primary.unwrap_or(p).plugins, id)?;
        let shared = primary.map(|_| effective(d));
        let (granted, local) = if let Some(plugins) = &shared {
            exact(plugins, id)?
        } else {
            (repo, script)
        };
        if !granted.network || !local.network {
            return Err(NEED_NETWORK.into());
        }
        let episode = if local.supports("movie") {
            false
        } else if local.supports("tv") {
            true
        } else {
            return Err(BAD_TYPE.into());
        };
        // Guard even an in-place replacement with identical script bytes or
        // a configuration change that did not advance the profile revision.
        // Only the active viewer's form contributes to a shared test.
        let fingerprint = digest(
            json!([
                repo.id,
                repo.version,
                repo.consent,
                repo.network,
                repo.origin,
                script.version,
                script.digest,
                script.origin,
                script.network,
                script.types,
                local.schema,
                local.settings,
                local.has_settings
            ])
            .to_string(),
        );
        Ok((
            Self {
                viewer,
                owner: primary.map(Scope::capture).transpose()?,
                id: id.into(),
                code: Arc::downgrade(&script.code.0),
                fingerprint,
            },
            episode,
        ))
    }
    fn check(&self, d: &Data) -> Result<()> {
        self.viewer.check(d.active())?;
        match (&self.owner, access::owner(d)) {
            (Some(saved), Some(now)) => saved.check(now)?,
            (None, None) => (),
            _ => return Err(STALE.into()),
        }
        let (next, _) = Self::capture(d, &self.id).map_err(|_| STALE)?;
        if !Weak::ptr_eq(&self.code, &next.code) || self.fingerprint != next.fingerprint {
            return Err(STALE.into());
        }
        Ok(())
    }
}

/// Construct only on a Test action. This reads no title, history, metadata
/// service or profile language. The sample matches the old desktop contract.
pub fn test_data(d: &Data, id: &str) -> Result<ScraperTest> {
    let (stamp, episode) = Stamp::capture(d, id)?;
    let title = Title {
        id: "tmdb:603".into(),
        kind: if episode { "tv" } else { "movie" }.into(),
        ..Default::default()
    };
    let sample = if episode {
        Episode {
            season: 1,
            number: 1,
            ..Default::default()
        }
    } else {
        Episode::default()
    };
    let invocation = prepare_data(d, id, &title, &sample, "en")?;
    invocation.check_data(d)?;
    Ok(ScraperTest {
        invocation,
        stamp,
        episode,
    })
}

fn quality(v: &Value) -> &'static str {
    let Some(s) = v["quality"].as_str().filter(|v| v.len() <= 16) else {
        return "Unspecified";
    };
    match s.trim().to_ascii_lowercase().as_str() {
        "2160p" | "4k" | "uhd" => "2160p",
        "1440p" | "2k" => "1440p",
        "1080p" | "fhd" => "1080p",
        "720p" => "720p",
        "576p" => "576p",
        "480p" => "480p",
        "360p" => "360p",
        _ => "Unspecified",
    }
}

impl ScraperTest {
    /// Call immediately before submitting to the cancellable worker pool.
    pub fn check_data(&self, d: &Data) -> Result<()> {
        self.stamp.check(d)?;
        self.invocation.check_data(d)
    }

    /// One submission only. Drop the ticket on cancellation, navigation,
    /// a viewer change or a grant change. Retry requires a new Test action.
    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> TestReply {
        let result = (|| {
            let raw = self.invocation.execute(agent, alive)?;
            tasks::check(alive)?;
            let mut qualities = self.invocation.project(&raw, |item, _| quality(item))?;
            tasks::check(alive)?;
            let count = qualities.len();
            qualities.truncate(SAMPLE_ROWS);
            Ok(TestSummary {
                episode: self.episode,
                count,
                qualities,
            })
        })();
        TestReply {
            stamp: self.stamp,
            result,
        }
    }
}

impl TestReply {
    /// Validate successful, empty, and failed results against the current
    /// screen context. Keep the reply only while this scraper is selected.
    pub fn finish(&self, d: &Data) -> Result<TestSummary> {
        self.stamp.check(d)?;
        self.result.clone()
    }
}
