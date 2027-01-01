//! Compatibility is restricted to checked, read-only profile admission.
//! Keep invalid media out of the projection, never treat it as a deletion
//! and disable writes until a complete new read. No IDs in diagnostics.
use super::*;

#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Incomplete {
    pub saved: usize,
    pub progress: usize,
    pub watched: usize,
    pub collections: usize,
    /// Subset of progress that was safely displayed, but cannot be written back.
    #[serde(skip_serializing_if = "zero")]
    pub(super) recovered: usize,
    #[serde(skip)]
    reasons: [usize; REASONS.len()],
}

fn zero(n: &usize) -> bool {
    *n == 0
}

// Reasons are ephemeral diagnostics, never part of the saved profile or
// its equality checks. Each rejected progress record contributes once.
#[derive(Clone, Copy)]
enum Reason {
    EmptyRow,
    MissingType,
    UnsupportedType,
    CloudType,
    ContentId,
    VideoId,
    Coordinates,
    ProgressKey,
    Timestamp,
    Position,
    Duration,
    PastDuration,
    VideoConflict,
    KeyConflict,
    Alias,
}
const REASONS: &[(Reason, &str)] = &[
    (Reason::EmptyRow, "empty_row"),
    (Reason::MissingType, "missing_type"),
    (Reason::UnsupportedType, "unsupported_type"),
    (Reason::CloudType, "cloud_type"),
    (Reason::ContentId, "content_id"),
    (Reason::VideoId, "video_id"),
    (Reason::Coordinates, "coordinates"),
    (Reason::ProgressKey, "progress_key"),
    (Reason::Timestamp, "timestamp"),
    (Reason::Position, "position"),
    (Reason::Duration, "duration"),
    (Reason::PastDuration, "past_duration"),
    (Reason::VideoConflict, "video_conflict"),
    (Reason::KeyConflict, "key_conflict"),
    (Reason::Alias, "alias"),
];

impl PartialEq for Incomplete {
    fn eq(&self, other: &Self) -> bool {
        self.saved == other.saved
            && self.progress == other.progress
            && self.watched == other.watched
            && self.collections == other.collections
            && self.recovered == other.recovered
    }
}
impl Eq for Incomplete {}

impl Incomplete {
    fn reject(&mut self, marked: bool, reason: Reason) {
        if marked {
            self.watched += 1;
        } else {
            self.progress += 1;
            self.reasons[reason as usize] += 1;
        }
    }
    /// The current admission can report sanitized counts. Older snapshots
    /// retain the total alone. Never infer an explanation after a restart.
    pub fn progress_reasons(&self) -> Value {
        let mut result = json!({});
        let mut remaining = self.progress;
        for &(reason, label) in REASONS {
            let n = self.reasons[reason as usize].min(remaining);
            result[label] = json!(n);
            remaining -= n;
        }
        result["unclassified"] = json!(remaining);
        result
    }

    pub fn clear(&self) -> bool {
        *self == Self::default()
    }
    pub fn summary(&self) -> String {
        [
            (self.saved, "saved titles"),
            (self.progress, "resume positions"),
            (self.watched, "history"),
            (self.collections, "collections"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(n, label)| format!("{label} ({n})"))
        .collect::<Vec<_>>()
        .join(", ")
    }
    pub fn only_recovered(&self) -> bool {
        self.recovered > 0 && self.recovered == self.progress
            && self.saved == 0 && self.watched == 0 && self.collections == 0
    }
    pub fn message(&self) -> String {
        if self.only_recovered() {
            return crate::device_text!("Some saved positions were past the end. They appear as watched on this ", ". Sync stays off until the server sends valid positions.").into();
        }
        format!(
            "Some records need review in {}. Server data is unchanged. Reopen this profile to retry. Sync is off.",
            self.summary()
        )
    }
}

pub(super) fn sets(mut rows: Vec<Value>, issues: &mut Incomplete) -> Option<Vec<Value>> {
    if rows.is_empty() {
        return None;
    }
    if rows.len() != 1 || rows[0].get("collections_json").is_none() {
        issues.collections += 1;
        return None;
    }
    let raw = rows[0]["collections_json"].take();
    if raw.is_null() {
        return Some(vec![]);
    }
    let mut entries = match raw {
        Value::Array(v) => v,
        Value::String(s) => match serde_json::from_str::<Vec<Value>>(&s) {
            Ok(v) => v,
            Err(_) => {
                issues.collections += 1;
                return None;
            }
        },
        _ => {
            issues.collections += 1;
            return None;
        }
    };
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    if entries.len() > 256 {
        issues.collections += entries.len() - 256;
        entries.truncate(256)
    }
    for mut item in entries {
        if let Some(folders) = item.get_mut("folders").and_then(Value::as_array_mut) {
            let mut ids = HashSet::new();
            let before = folders.len();
            folders.truncate(512);
            folders.retain(|f| {
                let Ok(id) = required(f, "id") else {
                    return false;
                };
                if required(f, "title").is_err() && !(f["hideTitle"] == true && f["title"] == "") {
                    return false;
                }
                if ["sources", "catalogSources"].iter().any(|key| {
                    f.get(*key).is_some_and(|v| {
                        !v.is_null()
                            && !v
                                .as_array()
                                .is_some_and(|a| a.len() <= 512 && a.iter().all(Value::is_object))
                    })
                }) {
                    return false;
                }
                ids.insert(id)
            });
            issues.collections += before - folders.len();
        }
        let Some(id) = item["id"].as_str() else {
            issues.collections += 1;
            continue;
        };
        if seen.contains(id) || collections(Value::Array(vec![item.clone()])).is_err() {
            issues.collections += 1;
            continue;
        }
        seen.insert(id.to_owned());
        result.push(item)
    }
    Some(result)
}

fn normalize_time(row: &mut Value, field: &str) -> Result<u64> {
    if row[field].is_null() {
        row[field] = json!(0)
    }
    if let Some(s) = row[field].as_str() {
        let value = if let Ok(n) = s.parse::<u64>() {
            n
        } else {
            crate::profiles::timestamp(s).map_err(|_| INVALID)?
        };
        row[field] = json!(value)
    }
    stamp(row, field)
}

fn position(
    row: &mut Value,
    marked: bool,
) -> std::result::Result<(Title, Episode, String), Reason> {
    if row.as_object().is_some_and(|v| v.is_empty()) {
        return Err(Reason::EmptyRow);
    }
    if !marked {
        let kind = required(row, "content_type").map_err(|_| Reason::MissingType)?;
        match kind.trim().to_ascii_lowercase().as_str() {
            "movie" | "film" | "episode" | "show" | "tv" | "tvshow" | "series" | "anime"
            | "other" => {}
            "cloud" => return Err(Reason::CloudType),
            _ => return Err(Reason::UnsupportedType),
        }
    }
    let title = remote_title(row).map_err(|_| Reason::ContentId)?;
    for key in ["season", "episode"] {
        // The legacy cache uses -1 as the absent coordinate. Season zero is valid.
        if row[key].as_i64() == Some(-1) {
            row[key] = Value::Null
        }
        number(row, key).map_err(|_| Reason::Coordinates)?;
    }
    if !marked && !row["video_id"].is_null() && !row["video_id"].is_string() {
        return Err(Reason::VideoId);
    }
    let ep = episode(row, &title).map_err(|_| Reason::VideoId)?;
    if !marked && !row["progress_key"].is_null() && !row["progress_key"].is_string() {
        return Err(Reason::ProgressKey);
    }
    let code = remote_key(row, &title, &ep).map_err(|_| Reason::ProgressKey)?;
    if code.len() > 2048 || code.chars().any(char::is_control) {
        return Err(Reason::ProgressKey);
    }
    normalize_time(row, if marked { "watched_at" } else { "last_watched" })
        .map_err(|_| Reason::Timestamp)?;
    if !marked {
        if row["position"].is_null() {
            row["position"] = json!(0)
        }
        if row["duration"].is_null()
            || matches!(row["duration"].as_i64(), Some(-1 | -9223372036854775807))
        {
            row["duration"] = json!(0)
        }
        let pos = row["position"]
            .as_u64()
            .filter(|n| *n <= 31_536_000_000)
            .ok_or(Reason::Position)?;
        let dur = row["duration"]
            .as_u64()
            .filter(|n| *n <= 31_536_000_000)
            .ok_or(Reason::Duration)?;
        let rounded = end_sample(pos, dur);
        if pos != rounded {
            row["position"] = json!(rounded);
        }
        if dur > 0 && dur < 121_000 && pos > dur {
            return Err(Reason::PastDuration);
        }
    }
    Ok((title, ep, code))
}

// A final clock sample may land a few milliseconds after the container ends.
// Match the completion threshold below. Leave unknown and short runtimes alone.
pub(super) fn end_sample(pos: u64, dur: u64) -> u64 {
    if dur >= 121_000 && pos > dur && pos - dur <= 10 { dur } else { pos }
}

pub(super) fn past_end(v: &Progress) -> bool {
    v.completed && v.duration_ms >= 121_000 && v.position_ms > v.duration_ms
}

pub(super) fn provisional(p: &Profile, key: &str, local: &Progress) -> bool {
    p.replica.observed.get(key).is_some_and(|raw| {
        past_end(raw)
            && local.completed
            && local.position_ms == raw.duration_ms
            && local.duration_ms == raw.duration_ms
            && local.updated_ms == raw.updated_ms
            && local.source_identity.is_empty()
    })
}

impl Remote {
    pub(super) fn prepare_read(&mut self, p: &Profile) {
        let mut keys = HashSet::new();
        let before = self.library.len();
        self.library.retain_mut(|row| {
            let Ok(title) = remote_title(row) else {
                return false;
            };
            if normalize_time(row, "added_at").is_err() {
                // Sorting information alone must not hide the saved title.
                self.incomplete.saved += 1;
                row["added_at"] = json!(0)
            }
            keys.insert(title.key())
        });
        self.incomplete.saved += before - self.library.len();

        // Reject conflicts across titles or coordinates. Older players can
        // use different video IDs for the same logical episode. Select
        // one deterministic newest read, keeping writes disabled until
        // the legacy aliases are no longer present.
        let mut coords = HashMap::new();
        for title in &p.titles {
            for ep in &title.episodes {
                coords.insert(title.episode_key(ep), (ep.season, ep.number));
            }
        }
        let mut codes = HashMap::new();
        let mut rejected = HashSet::new();
        let mut invalid_codes = HashSet::new();
        let mut aliases = HashSet::new();
        let mut preferred = HashMap::new();
        // A legacy player can report the final sample beyond the file length.
        // Such samples are a last resort for history, never a resume or a write.
        let mut ends = Vec::new();
        let mut end_codes = HashSet::new();
        let mut end_keys = HashSet::new();
        let mut duplicate_keys = HashSet::new();
        let mut duplicates = HashSet::new();
        let mut candidates = Vec::with_capacity(self.progress.len() + self.watched.len());
        for (marked, rows) in [(false, &mut self.progress), (true, &mut self.watched)] {
            for mut row in std::mem::take(rows) {
                let (title, ep, code) = match position(&mut row, marked) {
                    Ok(v) => v,
                    Err(reason) => {
                        self.incomplete.reject(marked, reason);
                        continue;
                    }
                };
                let key = title.episode_key(&ep);
                let shape = (ep.season, ep.number);
                if !marked
                    && row["duration"]
                        .as_u64()
                        .is_some_and(|d| d > 0 && row["position"].as_u64().is_some_and(|n| n > d))
                {
                    self.incomplete.reject(false, Reason::PastDuration);
                    if !end_keys.insert(key.clone()) {
                        duplicate_keys.insert(key.clone());
                    }
                    if !end_codes.insert(code.clone()) {
                        duplicates.insert(code.clone());
                    }
                    if stamp(&row, "last_watched").is_ok_and(|n| n > 0 && n <= now() + 86_400_000) {
                        ends.push((row, key, code, shape));
                    }
                    continue;
                }
                if coords
                    .insert(key.clone(), shape)
                    .is_some_and(|old| old != shape)
                {
                    rejected.insert(key.clone());
                }
                if !marked {
                    let logical = (title.key(), shape);
                    if let Some((old, other)) =
                        codes.insert(code.clone(), (logical.clone(), key.clone()))
                    {
                        if old != logical
                            || (other != key && ep.number == 0 && title.kind != "movie")
                        {
                            invalid_codes.insert(code.clone());
                        } else if other != key {
                            aliases.insert(code.clone());
                        }
                    }
                    let rank = (
                        stamp(&row, "last_watched").unwrap_or(0),
                        row["position"].as_u64().unwrap_or(0),
                        row["duration"].as_u64().unwrap_or(0),
                        key.clone(),
                    );
                    let winner = preferred
                        .entry(code.clone())
                        .or_insert_with(|| rank.clone());
                    if rank > *winner {
                        *winner = rank;
                    }
                }
                candidates.push((marked, row, key, code));
            }
        }
        for (marked, mut row, key, code) in candidates {
            if rejected.contains(&key) {
                self.incomplete.reject(marked, Reason::VideoConflict)
            } else if !marked && invalid_codes.contains(&code) {
                self.incomplete.reject(false, Reason::KeyConflict)
            } else if !marked
                && aliases.contains(&code)
                && preferred.get(&code).is_none_or(|best| best.3 != key)
            {
                self.incomplete.reject(false, Reason::Alias)
            } else if marked {
                self.watched.push(row)
            } else {
                // Repeated copies of one logical video may carry different
                // metadata. Preserve those rows, but apply Kotlin's tie-break
                // when last_watched matches exactly so arrival order cannot
                // roll back the position or duration.
                if let Some((when, position, duration, _)) = preferred.get(&code)
                    && stamp(&row, "last_watched").ok() == Some(*when)
                    && (row["position"] != *position || row["duration"] != *duration)
                {
                    row["position"] = json!(*position);
                    row["duration"] = json!(*duration);
                }
                self.progress.push(row)
            }
        }
        for (row, key, code, shape) in ends {
            if codes.contains_key(&code)
                || duplicates.contains(&code)
                || duplicate_keys.contains(&key)
                || rejected.contains(&key)
                || coords.get(&key).is_some_and(|v| *v != shape)
            {
                continue;
            }
            self.progress.push(row);
        }
    }
}

#[cfg(test)]
mod tests;
