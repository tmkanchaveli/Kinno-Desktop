use super::{Change, DETAILS, INVALID, Object, Profile, REPAIR, Result, Value, integer, value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Background {
    Normal,
    Cinematic,
    #[default]
    DominantColor,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EpisodeStyle {
    #[default]
    Horizontal,
    List,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ratings {
    #[default]
    All,
    None,
    Watched,
}
impl Ratings {
    pub fn show(self, watched: bool) -> bool {
        self == Self::All || (self == Self::Watched && watched)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Actions,
    Overview,
    Episodes,
    Production,
    Cast,
    Comments,
    Trailers,
    Details,
    Collection,
    MoreLikeThis,
}
impl Section {
    pub const ALL: [Self; 10] = [
        Self::Actions,
        Self::Overview,
        Self::Episodes,
        Self::Production,
        Self::Cast,
        Self::Comments,
        Self::Trailers,
        Self::Details,
        Self::Collection,
        Self::MoreLikeThis,
    ];
    pub fn editable(self) -> bool {
        !matches!(self, Self::Actions | Self::Overview)
    }
    fn key(self) -> &'static str {
        match self {
            Self::Actions => "ACTIONS",
            Self::Overview => "OVERVIEW",
            Self::Episodes => "EPISODES",
            Self::Production => "PRODUCTION",
            Self::Cast => "CAST",
            Self::Comments => "COMMENTS",
            Self::Trailers => "TRAILERS",
            Self::Details => "DETAILS",
            Self::Collection => "COLLECTION",
            Self::MoreLikeThis => "MORE_LIKE_THIS",
        }
    }
    fn desktop_group(self) -> Option<u8> {
        matches!(self, Self::Episodes | Self::Cast | Self::Trailers).then_some(1)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub section: Section,
    pub enabled: bool,
    pub group: Option<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    pub background: Background,
    pub tabs: bool,
    pub episodes: EpisodeStyle,
    pub blur: bool,
    pub overall: bool,
    pub ratings: Ratings,
    pub rows: Vec<Row>,
}
fn fresh(p: &Profile) -> bool {
    p.settings.get(DETAILS).is_none_or(|s| s.trim().is_empty())
}
impl Default for Details {
    fn default() -> Self {
        Self::parse(&Value::Null, true)
    }
}
impl Details {
    pub fn read(p: &Profile) -> Self {
        Self::parse(&value(p, DETAILS), fresh(p))
    }
    fn parse(v: &Value, desktop: bool) -> Self {
        let background = match v["background_mode"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "normal" => Background::Normal,
            "cinematic" => Background::Cinematic,
            "dominant_color" => Background::DominantColor,
            _ if v["cinematicBackground"] == true => Background::Cinematic,
            _ => Background::DominantColor,
        };
        let ratings = match v["episode_ratings_visibility"].as_str() {
            Some("HIDE_EPISODES") => Ratings::None,
            Some("HIDE_UNWATCHED_EPISODES") => Ratings::Watched,
            _ => Ratings::All,
        };
        let episodes = if v["episodeCardStyle"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("list"))
        {
            EpisodeStyle::List
        } else {
            EpisodeStyle::Horizontal
        };
        // The Kotlin map keeps the last known occurrence. Equal orders retain
        // repository definition order, with entirely missing rows appended.
        let items = v["items"].as_array().map_or(&[][..], Vec::as_slice);
        let mut ordered = Section::ALL.map(|section| {
            let item = items.iter().rev().find(|it| it["key"] == section.key());
            let order = item.map_or(i32::MAX, |it| integer(&it["order"]).unwrap_or(0));
            let enabled = item.and_then(|it| it["enabled"].as_bool()).unwrap_or(true);
            let group = if desktop {
                section.desktop_group()
            } else {
                item.and_then(|it| it["tabGroup"].as_u64())
                    .filter(|n| section.editable() && (1..=3).contains(n))
                    .map(|n| n as u8)
            };
            (
                order,
                Row {
                    section,
                    enabled,
                    group,
                },
            )
        });
        // The new desktop layout has separate, immediately browsable rows.
        // Preserve imported ordering and group IDs, including dormant tabs.
        if desktop {
            let order = [
                Section::Actions, Section::Overview, Section::Episodes, Section::Cast,
                Section::Trailers, Section::Comments, Section::Collection,
                Section::MoreLikeThis, Section::Details, Section::Production,
            ];
            ordered.sort_by_key(|(_, row)| order.iter().position(|s| *s == row.section));
        } else {
            ordered.sort_by_key(|(order, _)| *order);
        }
        let mut counts = [0; 4];
        let rows = ordered
            .into_iter()
            .map(|(_, mut row)| {
                if let Some(n) = row.group {
                    counts[n as usize] += 1;
                    if counts[n as usize] > 3 {
                        row.group = None
                    }
                }
                row
            })
            .collect();
        Self {
            background,
            tabs: v["tvStyleLayout"].as_bool().unwrap_or(false),
            episodes,
            blur: v["blur_unwatched_episodes"].as_bool().unwrap_or(false),
            overall: v["show_overall_ratings"].as_bool().unwrap_or(true),
            ratings,
            rows,
        }
    }
    pub fn enabled(&self, section: Section) -> bool {
        self.rows.iter().any(|r| r.section == section && r.enabled)
    }
    /// List episodes temporarily leave their tab. The underlying group remains
    /// available when switching back to horizontal episode cards.
    pub fn group(&self, section: Section) -> Option<u8> {
        if !self.tabs || (section == Section::Episodes && self.episodes == EpisodeStyle::List) {
            return None;
        }
        self.rows
            .iter()
            .find(|r| r.section == section && r.enabled)?
            .group
    }
    pub fn can_group(&self, section: Section, group: Option<u8>) -> bool {
        self.tabs
            && section.editable()
            && self.enabled(section)
            && group.is_none_or(|id| {
                (1..=3).contains(&id)
                    && self
                        .rows
                        .iter()
                        .filter(|r| r.section != section && r.group == group)
                        .count()
                        < 3
            })
    }
}
fn item(items: &mut Vec<Value>, section: Section) -> &mut Object {
    let index = items
        .iter()
        .rposition(|v| v["key"] == section.key())
        .unwrap_or_else(|| {
            items.push(serde_json::json!({"key":section.key()}));
            items.len() - 1
        });
    items[index].as_object_mut().expect("matched an object key")
}
fn write_rows(obj: &mut Object, rows: &[Row], reset: bool) -> Result<()> {
    if reset && !obj.get("items").is_some_and(Value::is_array) {
        obj.insert("items".into(), Value::Array(Vec::new()));
    }
    let items = obj
        .entry("items")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or(REPAIR)?;
    for (index, row) in rows.iter().enumerate() {
        let r = item(items, row.section);
        r.insert("order".into(), index.into());
        if reset {
            r.insert("enabled".into(), true.into());
            r.insert("tabGroup".into(), row.group.into());
        }
    }
    Ok(())
}
pub(super) fn edit(p: &Profile, obj: &mut Object, change: Change) -> Result<()> {
    let reset = change == Change::ResetDetails;
    if fresh(p) || reset {
        obj.insert("tvStyleLayout".into(), false.into());
        write_rows(obj, &Details::default().rows, true)?;
    }
    match change {
        Change::Background(v) => {
            obj.insert(
                "cinematicBackground".into(),
                (v != Background::Normal).into(),
            );
            obj.insert(
                "background_mode".into(),
                match v {
                    Background::Normal => "normal",
                    Background::Cinematic => "cinematic",
                    Background::DominantColor => "dominant_color",
                }
                .into(),
            )
        }
        Change::Tabs(v) => obj.insert("tvStyleLayout".into(), v.into()),
        Change::Episodes(v) => obj.insert(
            "episodeCardStyle".into(),
            if v == EpisodeStyle::List {
                "list"
            } else {
                "horizontal"
            }
            .into(),
        ),
        Change::Blur(v) => obj.insert("blur_unwatched_episodes".into(), v.into()),
        Change::Overall(v) => obj.insert("show_overall_ratings".into(), v.into()),
        Change::Ratings(v) => obj.insert(
            "episode_ratings_visibility".into(),
            match v {
                Ratings::All => "SHOW_ALL",
                Ratings::None => "HIDE_EPISODES",
                Ratings::Watched => "HIDE_UNWATCHED_EPISODES",
            }
            .into(),
        ),
        Change::Visible(section, _) | Change::Group(section, _) => {
            let rows = Details::read(p).rows;
            let items = obj
                .entry("items")
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .ok_or(REPAIR)?;
            if !items.iter().any(|it| it["key"] == section.key()) {
                // Materialize normalized order once when the requested section
                // was absent. A new item with no order would jump to the top.
                write_rows(obj, &rows, false)?;
            }
            let row = item(
                obj.get_mut("items")
                    .and_then(Value::as_array_mut)
                    .ok_or(REPAIR)?,
                section,
            );
            match change {
                Change::Visible(_, v) => row.insert("enabled".into(), v.into()),
                Change::Group(_, v) => row.insert("tabGroup".into(), v.into()),
                _ => unreachable!(),
            }
        }
        Change::Move(from, to) => {
            let mut rows = Details::read(p).rows;
            let start = rows.iter().position(|r| r.section == from).ok_or(INVALID)?;
            let end = rows.iter().position(|r| r.section == to).ok_or(INVALID)?;
            let moved = rows.remove(start);
            rows.insert(end, moved);
            write_rows(obj, &rows, false)?;
            None
        }
        Change::ResetDetails => {
            for key in [
                "background_mode",
                "cinematicBackground",
                "episodeCardStyle",
                "blur_unwatched_episodes",
                "show_overall_ratings",
                "episode_ratings_visibility",
                "hero_trailer_playback",
                "poster_transition_enabled",
            ] {
                obj.remove(key);
            }
            None
        }
        _ => return Err(INVALID.into()),
    };
    Ok(())
}
