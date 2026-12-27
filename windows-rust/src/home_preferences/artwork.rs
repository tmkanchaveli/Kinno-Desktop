use crate::{model::Data, net, prefs::Key};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Additional title art retained across preview, details and library import.
/// Title.poster and Title.art remain the main poster and banner.
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Artwork {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub landscape: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub raw_landscape: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub raw_poster: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub logo: String,
}

impl Artwork {
    pub fn is_empty(&self) -> bool {
        self.landscape.is_empty()
            && self.raw_landscape.is_empty()
            && self.raw_poster.is_empty()
            && self.logo.is_empty()
    }

    /// Add-on callers pass their existing manifest-scoped asset resolver.
    pub fn from_json(v: &Value, resolve: impl Fn(&str) -> String) -> Self {
        let get = |key: &str| {
            v[key]
                .as_str()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(&resolve)
                .unwrap_or_default()
        };
        Self {
            landscape: get("landscapePoster"),
            raw_landscape: get("rawLandscapePosterUrl"),
            raw_poster: get("rawPosterUrl"),
            logo: get("logo"),
        }
    }

    pub fn import(v: &Value) -> Self {
        Self::from_json(v, |s| public_media(s).unwrap_or_default().to_owned())
    }

    pub fn fill_missing(&mut self, old: &Self) {
        for (field, previous) in [
            (&mut self.landscape, &old.landscape),
            (&mut self.raw_landscape, &old.raw_landscape),
            (&mut self.raw_poster, &old.raw_poster),
            (&mut self.logo, &old.logo),
        ] {
            if field.is_empty() {
                field.clone_from(previous)
            }
        }
    }
}

/// Shared or migrated artwork must never be interpreted as a local file or a
/// private service. Review mode restricts the same path to its loopback server.
pub fn public_media(raw: &str) -> Option<&str> {
    let value = raw.trim();
    let u = net::endpoint(value).ok()?;
    if !net::isolated() {
        use url::Host;
        let restricted = match u.host()? {
            Host::Domain(name) => {
                let host = name.trim_end_matches('.');
                !host.contains('.') || host.ends_with(".local") || host.ends_with(".localhost")
            }
            Host::Ipv4(ip) => {
                ip.is_unspecified() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast()
            }
            Host::Ipv6(ip) => {
                ip.is_unspecified()
                    || ip.is_unicast_link_local()
                    || ip.is_multicast()
                    || ip.to_ipv4_mapped().is_some()
            }
        };
        if restricted || net::local(&u) {
            return None;
        }
    }
    Some(value)
}

#[derive(Default, Clone, Copy, PartialEq)]
pub struct FolderMedia<'a> {
    pub cover: Option<&'a str>,
    pub focus: Option<&'a str>,
    pub backdrop: Option<&'a str>,
    pub logo: Option<&'a str>,
    /// Explicit selection only. Never pass this to a still image or preview loader.
    pub video: Option<&'a str>,
    pub hide_title: bool,
}

/// This only reads declared media. The caller must check focus_enabled and
/// motion_ms for the current profile before presenting animated focus art.
pub fn folder_media(folder: &Value) -> FolderMedia<'_> {
    let field = |key: &str| folder[key].as_str().and_then(public_media);
    FolderMedia {
        cover: field("coverImageUrl"),
        focus: field("focusGifUrl"),
        backdrop: field("heroBackdropUrl"),
        logo: field("titleLogoUrl"),
        video: field("heroVideoUrl"),
        hide_title: folder["hideTitle"] == true,
    }
}

/// Match the Windows duration scale. The window owner rechecks the system
/// accessibility option when the application regains focus.
pub fn motion_ms(data: &Data, platform_reduced: bool) -> u64 {
    if platform_reduced || Key::Motion.on(data) {
        0
    } else {
        200
    }
}

use crate::model::Title;

fn present(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

#[test]
fn distinct_fallback_for_vertical_and_wide_cards() {
    let mut title = Title{poster:"poster".into(),art:"scene".into(),..Default::default()};
    assert_eq!(card(&title,false,false).fallback,Some("scene"));
    assert_eq!(card(&title,true,false).fallback,Some("poster"));
    title.home_art.raw_poster="poster".into();
    assert_eq!(card(&title,false,false).fallback,Some("scene"));
    title.home_art.raw_poster="original".into();
    assert_eq!(card(&title,false,false).fallback,Some("original"));
}

/// Use the same sequence as WindowsHeroBackdrop. Keep the current image dark
/// until the chosen key resolves. Video and focus images never participate.
pub fn hero_images(t: &Title) -> Vec<&str> {
    let mut keys = Vec::with_capacity(4);
    for key in [
        &t.art,
        &t.home_art.landscape,
        &t.poster,
        &t.home_art.raw_poster,
    ]
    .into_iter()
    .filter_map(|s| present(s))
    {
        if !keys.contains(&key) {
            keys.push(key)
        }
    }
    keys
}

#[derive(Default, Clone, Copy, PartialEq)]
pub struct Card<'a> {
    pub image: Option<&'a str>,
    pub fallback: Option<&'a str>,
    pub logo: Option<&'a str>,
    pub fallback_logo: Option<&'a str>,
    /// True when the art already contains a title. Suppress the text title
    /// overlay as well as the logo, including on a failed logo download.
    pub titled: bool,
    pub fallback_titled: bool,
}

/// Use an independent overlay decision per image. A manifest can repeat a
/// pre-titled landscape image as the banner, even in forced clearlogo mode.
pub fn card(t: &Title, landscape: bool, always_logo: bool) -> Card<'_> {
    let art = &t.home_art;
    let original = present(&art.raw_poster);
    let primary = present(&t.poster).or(original);
    let wide = present(&art.landscape).filter(|_| landscape && !always_logo);
    let backdrop = present(&t.art).filter(|url| Some(*url) != wide);
    let image = if landscape {
        wide.or(backdrop).or(primary)
    } else {
        primary
    };
    let candidates = if wide.is_some() {
        [backdrop, original, primary]
    } else if landscape {
        [original, primary, None]
    } else {
        [original, backdrop, None]
    };
    let fallback = candidates.into_iter().flatten().find(|url| Some(*url) != image);
    let embedded =
        |s: Option<&str>| s.is_some_and(|url| url == art.landscape || url == art.raw_landscape);
    let titled = embedded(image);
    let fallback_titled = embedded(fallback);
    let logo = present(&art.logo).filter(|_| landscape);
    Card {
        image,
        fallback,
        titled,
        fallback_titled,
        logo: logo.filter(|_| !titled),
        fallback_logo: logo.filter(|_| fallback.is_some() && !fallback_titled),
    }
}
