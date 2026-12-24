//! Local subtitle faces are independent of Windows' installed fonts. The
//! profile's protected settings own the index. A filename never comes from it.
//! Prepare in a cloned profile, publish before Store::edit, then finish only
//! after durable persistence. Dropping an unfinished batch rolls back its files.
use crate::{model::Profile, storage::Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const KEY: &str = "windows_subtitle_fonts_v1";
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_FONTS: usize = 128;
const BAD_INDEX: &str = "Couldn’t read this profile’s font list. Restore a copy or retry.";
const MISSING: &str = "This font is unavailable. Import it again or choose a different font.";
const INVALID: &str = "Choose a readable TTF or OTF font up to 10 MB.";
const IO: &str = "Couldn’t save the font. Check folder permissions and free space, then retry.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Font {
    pub id: String,
    pub name: String,
    pub family: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Entry {
    font: Font,
    digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    slot: u8,
    entries: Vec<Entry>,
}

pub fn is_custom(id: &str) -> bool {
    id.strip_prefix("custom-").is_some_and(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                }
            })
    })
}

fn label(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 80
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn entries(p: &Profile) -> Result<Vec<Entry>> {
    if !(1..=6).contains(&p.slot) {
        return Err(BAD_INDEX.into());
    }
    let Some(raw) = p.settings.get(KEY) else {
        return Ok(Vec::new());
    };
    if raw.len() > 256 * 1024 {
        return Err(BAD_INDEX.into());
    }
    let index: Index = serde_json::from_str(raw).map_err(|_| BAD_INDEX)?;
    let mut seen = BTreeSet::new();
    if index.slot != p.slot
        || index.entries.len() > MAX_FONTS
        || index.entries.iter().any(|e| {
            !is_custom(&e.font.id)
                || !label(&e.font.name)
                || !label(&e.font.family)
                || !seen.insert(&e.font.id)
                || e.digest.len() != 64
                || !e
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    {
        return Err(BAD_INDEX.into());
    }
    Ok(index.entries)
}

fn save(p: &mut Profile, entries: Vec<Entry>) -> Result<()> {
    if entries.is_empty() {
        p.settings.remove(KEY);
    } else {
        if entries.len() > MAX_FONTS {
            return Err("Remove an unused font before adding another.".into());
        }
        let raw = serde_json::to_string(&Index {
            slot: p.slot,
            entries,
        })
        .map_err(|_| BAD_INDEX)?;
        p.settings.insert(KEY.into(), raw);
    }
    Ok(())
}

pub fn list(p: &Profile) -> Result<Vec<Font>> {
    Ok(entries(p)?.into_iter().map(|e| e.font).collect())
}

/// Detach only. The content-addressed copy can still back an undo, a
/// previous state file or another id. No original or sibling file is erased.
pub fn remove(p: &mut Profile, id: &str) -> Result<()> {
    let mut current = entries(p)?;
    let i = current
        .iter()
        .position(|e| e.font.id == id)
        .ok_or(MISSING)?;
    current.remove(i);
    save(p, current)
}

mod face;
mod files;
use crate::model::Data;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
const FACE: &str = "subtitle_appearance.fontId";
const CHANGED: &str = "The selected font changed. Check this profile and retry.";

fn selected(p: &Profile) -> Option<&str> {
    p.settings
        .get(FACE)
        .map(String::as_str)
        .filter(|id| is_custom(id))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// New local identifiers use a deterministic UUID-shaped name. The full
/// digest and a byte-for-byte comparison protect against an alias collision.
fn identifier(sha: &str) -> String {
    format!(
        "custom-{}-{}-{}-{}-{}",
        &sha[..8],
        &sha[8..12],
        &sha[12..16],
        &sha[16..20],
        &sha[20..32]
    )
}

fn load(root: &Path, p: &Profile, id: &str) -> Result<(Font, Vec<u8>)> {
    let entry = entries(p)?
        .into_iter()
        .find(|e| e.font.id == id)
        .ok_or(MISSING)?;
    let bytes = files::Directory::private(root, p.slot, false)?.read(&entry.digest)?;
    if digest(&bytes) != entry.digest || face::inspect(&bytes)? != entry.font.family {
        return Err(MISSING.into());
    }
    Ok((entry.font, bytes))
}

pub fn preview(root: &Path, p: &Profile, id: &str) -> Result<Vec<u8>> {
    Ok(load(root, p, id)?.1)
}

pub struct ActiveFont {
    pub family: String,
    playback: files::Playback,
}
impl ActiveFont {
    pub fn dir(&self) -> &Path {
        self.playback.dir()
    }
}

/// Keep this handle until mpv has closed the player using this directory.
pub fn activate(root: &Path, p: &Profile, id: &str) -> Result<ActiveFont> {
    let (font, bytes) = load(root, p, id)?;
    Ok(ActiveFont {
        family: font.family,
        playback: files::Playback::new(root, p.slot, &bytes)?,
    })
}

pub struct Batch {
    root: PathBuf,
    reserved: Vec<(u8, String, files::Reservation)>,
    published: bool,
}
impl Batch {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            reserved: Vec::new(),
            published: false,
        }
    }
    pub fn count(&self) -> usize {
        self.reserved.len()
    }

    fn stage(&mut self, p: &mut Profile, entry: Entry, bytes: &[u8]) -> Result<Font> {
        if self.published {
            return Err(CHANGED.into());
        }
        let mut index = entries(p)?;
        let font = entry.font.clone();
        if let Some(old) = index.iter().find(|e| e.font.id == font.id) {
            if old != &entry {
                return Err(CHANGED.into());
            }
        } else {
            index.push(entry.clone());
        }
        if !self
            .reserved
            .iter()
            .any(|(s, d, _)| *s == p.slot && d == &entry.digest)
        {
            let item = files::Reservation::prepare(&self.root, p.slot, &entry.digest, bytes)?;
            self.reserved.push((p.slot, entry.digest, item));
        }
        save(p, index)?;
        Ok(font)
    }

    /// Mutates a disposable candidate, never the live Store. Reconnecting
    /// identical bytes preserves the existing display name and any legacy id.
    pub fn add(&mut self, p: &mut Profile, path: &Path) -> Result<Font> {
        self.add_preview(p, path).map(|(font, _)| font)
    }

    /// The preview and private copy use the same validated bytes. Never
    /// reopen the external path for confirmation or publication.
    pub fn add_preview(&mut self, p: &mut Profile, path: &Path) -> Result<(Font, Vec<u8>)> {
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf"))
        {
            return Err(INVALID.into());
        }
        let name: String = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(INVALID)?
            .chars()
            .take(80)
            .collect();
        if !label(&name) {
            return Err(INVALID.into());
        }
        let bytes = files::input(path, MAX_BYTES)?;
        let family = face::inspect(&bytes)?;
        let digest = digest(&bytes);
        let entry = if let Some(existing) = entries(p)?.into_iter().find(|e| e.digest == digest) {
            if existing.font.family != family {
                return Err(CHANGED.into());
            }
            existing
        } else {
            Entry {
                font: Font {
                    id: identifier(&digest),
                    name,
                    family,
                },
                digest,
            }
        };
        let font = self.stage(p, entry, &bytes)?;
        Ok((font, bytes))
    }

    /// A legacy index was shared. Only the exact custom id referenced by
    /// each profile is eligible for automatic migration. The caller can
    /// retry a missing copied payload without replacing newer settings.
    pub fn import(
        &mut self,
        legacy_root: &Path,
        data: &mut Data,
        alive: &AtomicBool,
        repair: Option<&BTreeSet<(u8, String)>>,
    ) -> Result<usize> {
        #[derive(Deserialize)]
        struct LegacyFont {
            id: String,
            name: String,
        }
        crate::tasks::check(alive)?;
        if self.published || !self.reserved.is_empty() {
            return Err(CHANGED.into());
        }
        // Raw legacy properties may use a modern-looking key. Never accept
        // a pre-filled native ownership index from those properties.
        for p in &mut data.profiles {
            p.settings.remove(KEY);
        }
        let dir = legacy_root.join("subtitle-fonts");
        let Ok(raw) = files::input(&dir.join("fonts.json"), 1024 * 1024) else {
            return Ok(0);
        };
        let Ok(index) = serde_json::from_slice::<Vec<LegacyFont>>(&raw) else {
            return Ok(0);
        };
        if index.len() > 4096 {
            return Ok(0);
        }
        for p in &mut data.profiles {
            crate::tasks::check(alive)?;
            let Some(id) = selected(p) else { continue };
            if repair.is_some_and(|ids| !ids.contains(&(p.slot, id.into()))) {
                continue;
            }
            let mut candidates = index.iter().filter(|item| item.id == id);
            let Some(item) = candidates.next() else {
                continue;
            };
            if candidates.next().is_some() || !label(&item.name) {
                continue;
            }
            // Absent or incompatible optional assets must not block an
            // unrelated account or progress import. Destination failures
            // still propagate, so no candidate references a failed copy.
            let Ok(bytes) = files::input(&dir.join(id), MAX_BYTES) else {
                continue;
            };
            let Ok(family) = face::inspect(&bytes) else {
                continue;
            };
            crate::tasks::check(alive)?;
            let font = Font {
                id: id.into(),
                name: item.name.clone(),
                family,
            };
            self.stage(
                p,
                Entry {
                    font,
                    digest: digest(&bytes),
                },
                &bytes,
            )?;
        }
        crate::tasks::check(alive)?;
        Ok(self.count())
    }

    pub fn publish(&mut self) -> Result<()> {
        if self.published {
            return Err(CHANGED.into());
        }
        for (_, _, file) in &self.reserved {
            file.publish()?;
        }
        self.published = true;
        Ok(())
    }
    pub fn finish(mut self) {
        if self.published {
            for (_, _, file) in &mut self.reserved {
                file.keep();
            }
        }
    }
}

pub fn missing(root: &Path, p: &Profile) -> BTreeSet<String> {
    selected(p)
        .filter(|id| preview(root, p, id).is_err())
        .map(str::to_owned)
        .into_iter()
        .collect()
}

/// Merge into a candidate cloned from the current Store immediately before
/// publishing. A changed profile, selection or known digest aborts the repair.
pub fn merge_repaired(root: &Path, target: &mut Profile, source: &Profile) -> Result<usize> {
    let mut replacement = entries(source)?;
    if replacement.is_empty() {
        return Ok(0);
    }
    if replacement.len() != 1 || target.slot != source.slot {
        return Err(CHANGED.into());
    }
    let new = replacement.remove(0);
    let id = new.font.id.as_str();
    if selected(source) != Some(id)
        || selected(target) != Some(id)
        || !missing(root, target).contains(id)
    {
        return Err(CHANGED.into());
    }
    let mut index = entries(target)?;
    if let Some(existing) = index.iter().find(|e| e.font.id == id) {
        if existing.digest != new.digest || existing.font.family != new.font.family {
            return Err(CHANGED.into());
        }
    } else {
        index.push(new);
        save(target, index)?;
    }
    Ok(1)
}
