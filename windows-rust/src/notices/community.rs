//! Read-only community data. Links are suggestions for explicit user confirmation.
//! No account, cookie, image, payment, or navigation action is initiated here.
use crate::{net, storage::Result, tasks};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

pub const PRIVACY_URL: &str = "https://nuvio.tv/privacy-policy";
const SUPPORTERS: &str = "https://nuvio.tv/api/supporters/wall";
const UNCONFIGURED: &str = "A contributor directory is not configured for this build.";
const FAILED: &str = "The community directory is unavailable. Try again later.";
const INVALID: &str = "The directory returned unreadable data.";
const LIMIT: usize = 2048;

pub struct Credit {
    pub title: &'static str,
    pub detail: &'static str,
    pub url: &'static str,
}
// LicensesAttributionsPage.kt and composeResources/values/strings.xml. Keep
// historical desktop credits distinct from the current executable's dependencies.
pub const CREDITS: &[Credit] = &[
    Credit {
        title: "Nuvio Desktop",
        detail: "Kinno is derived from Nuvio. The original desktop source is available under the GNU General Public License v3.",
        url: "https://github.com/NuvioMedia/NuvioDesktop",
    },
    Credit {
        title: "The Movie Database (TMDB)",
        detail: crate::tmdb::NOTICE,
        url: "https://www.themoviedb.org",
    },
    Credit {
        title: "TVmaze",
        detail: "Supplemental episode images for recent releases. Kinno looks up the series by its public IMDb ID. TVmaze data is available under CC BY-SA.",
        url: "https://www.tvmaze.com/api",
    },
    Credit {
        title: "Trakt",
        detail: "Tracking, watched history, progress, lists and comments. Kinno is not affiliated with or endorsed by Trakt.",
        url: "https://trakt.tv",
    },
    Credit {
        title: "Simkl",
        detail: "Simkl provides movie, TV and anime tracking data. Kinno is not affiliated with or endorsed by Simkl.",
        url: "https://simkl.com",
    },
    Credit {
        title: "Premiumize",
        detail: "Cloud library and playback services. Kinno is not affiliated with or endorsed by Premiumize.",
        url: "https://www.premiumize.me",
    },
    Credit {
        title: "TorBox",
        detail: "Cloud library and playback services. Kinno is not affiliated with or endorsed by TorBox.",
        url: "https://torbox.app",
    },
    Credit {
        title: "MDBList",
        detail: "Ratings, watched history and playback tracking. Kinno is not affiliated with or endorsed by MDBList.",
        url: "https://mdblist.com",
    },
    Credit {
        title: "IntroDB",
        detail: "Community timestamps for intros, recaps, credits and previews. Kinno is not affiliated with or endorsed by IntroDB.",
        url: "https://introdb.app/",
    },
    Credit {
        title: "IMDb Non-Commercial Datasets",
        detail: "Original desktop credit for ratings and votes from title.ratings.tsv.gz. Information courtesy of IMDb (https://www.imdb.com). Used with permission. IMDb data is for personal and non-commercial use under IMDb’s terms.",
        url: "https://developer.imdb.com/non-commercial-datasets/",
    },
    Credit {
        title: "mpv / libmpv",
        detail: if cfg!(windows) { "Windows playback engine. See the local package notices for copyright and licence texts." } else { "macOS playback engine. See the local package notices for copyright and licence texts." },
        url: "https://github.com/mpv-player/mpv",
    },
    Credit {
        title: "yt-dlp",
        detail: if cfg!(windows) { "Optional helper for YouTube trailers. Kinno downloads the Windows executable from the yt-dlp project only when you choose Download and play." } else { "Optional helper for YouTube trailers. Kinno downloads the macOS executable from the yt-dlp project only when you choose Download and play." },
        url: "https://github.com/yt-dlp/yt-dlp/releases/tag/2026.12.12",
    },
    Credit {
        title: "Haze 1.7.2",
        detail: "Chris Banes created the blur library used by the original Compose interface. Apache License 2.0.",
        url: "https://github.com/chrisbanes/haze/blob/1.7.2/LICENSE",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Directory {
    Contributors,
    Supporters,
}
#[derive(Clone)]
pub struct Person {
    pub name: String,
    pub detail: String,
    pub profile: Option<String>,
    pub support: Option<&'static str>,
}
impl Directory {
    /// Only call after the user explicitly requests this directory. The public
    /// contributors URL is empty in the checked-in desktop configuration.
    pub fn load(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Vec<Person>> {
        tasks::check(alive)?;
        if agent.config().max_redirects() != 0 {
            return Err(FAILED.into());
        }
        let target = if net::isolated() {
            let port = std::env::var("KINNO_TRACKER_FIXTURE")
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|n| *n >= 1024)
                .ok_or(FAILED)?;
            let path = match self {
                Self::Contributors => "contributors",
                Self::Supporters => "supporters",
            };
            format!("http://127.0.0.1:{port}/about/{path}")
        } else {
            match self {
                Self::Contributors => return Err(UNCONFIGURED.into()),
                Self::Supporters => SUPPORTERS.to_owned(),
            }
        };
        let url = net::endpoint(&target)?;
        let bytes = net::bytes(agent, &url, 1024 * 1024).map_err(|_| FAILED)?;
        tasks::check(alive)?;
        let list = self.decode(&bytes)?;
        tasks::check(alive)?;
        Ok(list)
    }
    pub fn decode(self, bytes: &[u8]) -> Result<Vec<Person>> {
        if bytes.len() > 1024 * 1024 {
            return Err(INVALID.into());
        }
        let response: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let rows = match self {
            Self::Contributors => &response["contributors"],
            Self::Supporters => &response["top"]["members"],
        }
        .as_array()
        .filter(|v| v.len() <= LIMIT)
        .ok_or(INVALID)?;
        match self {
            Self::Contributors => {
                let mut items = rows.iter().filter_map(contributor).collect::<Vec<_>>();
                items.sort_by_cached_key(|(n, p)| (std::cmp::Reverse(*n), p.name.to_lowercase()));
                Ok(items.into_iter().map(|(_, item)| item).collect())
            }
            Self::Supporters => Ok(rows.iter().filter_map(supporter).collect()),
        }
    }
}
fn label(v: &Value) -> Option<&str> {
    let text = v.as_str()?.trim();
    (!text.is_empty()
        && text.len() <= 320
        && !text.contains("://")
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
    .then_some(text)
}
fn contributor(value: &Value) -> Option<(u64, Person)> {
    let name = label(&value["name"])?;
    let count = value["total"]
        .as_u64()
        .filter(|n| (1..=i32::MAX as u64).contains(n))?;
    let profile = value["profile"].as_str().and_then(|raw| {
        let expected = format!("https://github.com/{name}");
        let valid = name.len() <= 39
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        (valid
            && raw
                .trim()
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&expected))
        .then_some(expected)
    });
    let support = match name.to_ascii_lowercase().as_str() {
        "skoruppa" => Some("https://ko-fi.com/skoruppa"),
        "whitegiso" => Some("https://ko-fi.com/whitegiso"),
        "edoedac0" => Some("https://ko-fi.com/edoedac"),
        "crisszollo" | "xrissozollo" => Some("https://ko-fi.com/crisszollo"),
        _ => None,
    };
    let detail = if count == 1 {
        "1 contribution".to_string()
    } else {
        format!("{count} contributions")
    };
    Some((
        count,
        Person {
            name: name.into(),
            detail,
            profile,
            support,
        },
    ))
}
fn date(value: &Value) -> Option<String> {
    let raw = value.as_str()?.trim().split('T').next()?;
    if raw.len() != 10 {
        return None;
    }
    let mut parts = raw.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = time::Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
    let day = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    Some(format!("{} {}, {}", date.month(), date.day(), date.year()))
}
fn supporter(value: &Value) -> Option<Person> {
    let name = label(&value["displayName"])?;
    let mut detail = label(&value["membershipLevel"])
        .unwrap_or_default()
        .split('_')
        .filter_map(|s| {
            let mut chars = s.trim().chars();
            Some(chars.next()?.to_uppercase().to_string() + &chars.as_str().to_lowercase())
        })
        .collect::<Vec<_>>()
        .join(" ");
    if detail.is_empty() {
        detail = "Supporter".into()
    }
    if let Some(day) = date(&value["supporterSince"]) {
        detail.push_str(&format!(" · Since {day}"))
    }
    Some(Person {
        name: name.into(),
        detail,
        profile: None,
        support: None,
    })
}
