use super::{Change, DEPTH, INVALID, Object, Profile, Result, STYLE, Value, integer, value};

pub const WIDTHS: &[i32] = &[104, 112, 120, 126, 134, 140];
pub const CORNERS: &[i32] = &[0, 4, 8, 12, 16];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Artwork {
    #[default]
    Always,
    OnHover,
    Off,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub width: i32,
    pub height: i32,
    pub corners: i32,
    pub hover: bool,
    pub delay_ms: i32,
    pub artwork: Artwork,
    pub landscape: bool,
    pub hide_labels: bool,
    pub clearlogo: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self::from_value(&Value::Null)
    }
}
impl Style {
    pub fn read(p: &Profile) -> Self {
        Self::from_value(&value(p, STYLE))
    }
    fn from_value(v: &Value) -> Self {
        // Accept non-preset geometry saved by previous clients. Keep absurd
        // dimensions out of the renderer without changing the imported value.
        let width = integer(&v["widthDp"])
            .filter(|n| (1..=4096).contains(n))
            .unwrap_or(126);
        let height = integer(&v["heightDp"]).map_or(189, |n| {
            if (1..=6144).contains(&n) {
                n
            } else {
                width * 3 / 2
            }
        });
        let delay = integer(&v["hoverPreviewOpenDelayMillis"])
            .unwrap_or(2000)
            .clamp(500, 5000);
        Self {
            width,
            height,
            corners: integer(&v["cornerRadiusDp"]).unwrap_or(12).clamp(0, 4096),
            hover: v["hoverPreviewEnabled"].as_bool().unwrap_or(true),
            delay_ms: ((delay + 250) / 500) * 500,
            artwork: match v["animatedArtworkMode"].as_str() {
                Some("OnHover") => Artwork::OnHover,
                Some("Off") => Artwork::Off,
                _ => Artwork::Always,
            },
            landscape: v["catalogLandscapeModeEnabled"].as_bool().unwrap_or(false),
            hide_labels: v["hideLabelsEnabled"].as_bool().unwrap_or(false),
            clearlogo: v["alwaysShowLandscapeClearlogo"].as_bool().unwrap_or(false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Posters,
    ContinueWatching,
    EpisodeCards,
    Cast,
    Trailers,
}
impl Surface {
    pub const ALL: [Self; 5] = [
        Self::Posters,
        Self::ContinueWatching,
        Self::EpisodeCards,
        Self::Cast,
        Self::Trailers,
    ];
    fn key(self) -> &'static str {
        match self {
            Self::Posters => "postersEnabled",
            Self::ContinueWatching => "continueWatchingEnabled",
            Self::EpisodeCards => "episodeCardsEnabled",
            Self::Cast => "castEnabled",
            Self::Trailers => "trailersEnabled",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Depth {
    pub enabled: bool,
    pub edge: i32,
    pub coverage: i32,
    pub sheen: i32,
    selected: [bool; 5],
}
impl Default for Depth {
    fn default() -> Self {
        Self::from_value(&Value::Null)
    }
}
impl Depth {
    pub fn read(p: &Profile) -> Self {
        Self::from_value(&value(p, DEPTH))
    }
    fn from_value(v: &Value) -> Self {
        let percent = |key: &str, default| integer(&v[key]).unwrap_or(default).clamp(0, 100);
        Self {
            enabled: v["enabled"].as_bool().unwrap_or(false),
            edge: percent("edgeStrength", 28),
            coverage: percent("edgeCoverage", 0),
            sheen: percent("sheenStrength", 10),
            selected: Surface::ALL.map(|s| v[s.key()].as_bool().unwrap_or(true)),
        }
    }
    pub fn selected(&self, surface: Surface) -> bool {
        self.selected[surface as usize]
    }
    pub fn applies(&self, surface: Surface) -> bool {
        self.enabled && self.selected(surface)
    }
}
pub(super) fn edit(obj: &mut Object, change: Change) -> Result<()> {
    use Change::*;
    match change {
        Hover(v) => obj.insert("hoverPreviewEnabled".into(), v.into()),
        Delay(v) => obj.insert("hoverPreviewOpenDelayMillis".into(), v.into()),
        Width(v) => {
            obj.insert("heightDp".into(), (v * 3 / 2).into());
            obj.insert("widthDp".into(), v.into())
        }
        Corners(v) => obj.insert("cornerRadiusDp".into(), v.into()),
        Landscape(v) => obj.insert("catalogLandscapeModeEnabled".into(), v.into()),
        HideLabels(v) => obj.insert("hideLabelsEnabled".into(), v.into()),
        Clearlogo(v) => obj.insert("alwaysShowLandscapeClearlogo".into(), v.into()),
        Artwork(v) => obj.insert(
            "animatedArtworkMode".into(),
            match v {
                self::Artwork::Always => "Always",
                self::Artwork::OnHover => "OnHover",
                self::Artwork::Off => "Off",
            }
            .into(),
        ),
        Depth(v) => obj.insert("enabled".into(), v.into()),
        Edge(v) => obj.insert("edgeStrength".into(), v.into()),
        Coverage(v) => obj.insert("edgeCoverage".into(), v.into()),
        Sheen(v) => obj.insert("sheenStrength".into(), v.into()),
        Surface(surface, v) => obj.insert(surface.key().into(), v.into()),
        ResetStyle => {
            // The original style reset intentionally retains animation and the
            // entire hover configuration, including inactive trailer choices.
            for key in [
                "widthDp",
                "heightDp",
                "cornerRadiusDp",
                "catalogLandscapeModeEnabled",
                "hideLabelsEnabled",
                "alwaysShowLandscapeClearlogo",
            ] {
                obj.remove(key);
            }
            None
        }
        ResetDepth => {
            for key in ["enabled", "edgeStrength", "edgeCoverage", "sheenStrength"]
                .into_iter()
                .chain(self::Surface::ALL.map(self::Surface::key))
            {
                obj.remove(key);
            }
            None
        }
        _ => return Err(INVALID.into()),
    };
    Ok(())
}
