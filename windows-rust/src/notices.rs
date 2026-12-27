//! Local desktop package credits. A catalog reads the existing crate index once,
//! with metadata-only checks for the referenced files. Text is read on demand.
//! No browsing, execution of links, directory crawling, or profile access.
use crate::storage::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

mod community;
mod local;
pub use community::{CREDITS, Credit, Directory, PRIVACY_URL, Person};

#[cfg(target_os = "macos")]
const MISSING: &str = "The local notices are unavailable. Restore the Kinno app and try again.";
#[cfg(windows)]
const MISSING: &str = "The local notices are unavailable. Check the Windows package and try again.";
const DAMAGED: &str = "This notice is missing or damaged. Restore the package and try again.";
const MAX_TEXT: usize = 256 * 1024;
const MAX_INDEX: usize = 2 * 1024 * 1024;
const MAX_PAGE: usize = 512 * 1024;
const MAX_CRATES: usize = 1024;
const MAX_FILES: usize = 2048;

enum Document {
    Notice,
    Named(&'static str),
    Text(String),
}

// These texts come from the independent application, playback and font sources.
// The ZIP inventory is outside the installed folder. Keep a digest here so an
// unrelated local file cannot be displayed as one of these documents.
const FIXED: [(&str, &str, Document, &str); 6] = [
    (
        "Kinno",
        "GNU General Public License v3.0",
        Document::Named("Kinno-GPL-3.0.txt"),
        "81cbae84a29ce7e770bf2bc7b178e50bda0ce8de6067aba661b0bc7b05b562f8",
    ),
    (
        if cfg!(windows) { "Windows package" } else { "macOS package" },
        "Project credits, runtime components and distribution status",
        Document::Notice,
        if cfg!(windows) {
            "a9650b02b72a1dc3916fdd3070dd8be13315ea1f94cef4a2b0f015c849eeb31b"
        } else {
            "5901e67a8e526732dc22106a5b1d1468f6a3207cb5ad1088b55e5ecd85edc9c9"
        },
    ),
    (
        "Inter",
        "SIL Open Font License 1.1",
        Document::Named("Inter-OFL-1.1.txt"),
        "262481e844521b326f5ecd053e59b98c8b2da78c8ee1bdbb6e8174305e54935a",
    ),
    (
        "mpv / libmpv",
        "Copyright and attribution",
        Document::Named("mpv-Copyright.txt"),
        "bfe9ee4cceabcb8ecbfadf208d04156f73d801e6a57369a5606bb8341e204a23",
    ),
    (
        "mpv / libmpv",
        "GNU General Public License v2.0",
        Document::Named("mpv-LICENSE.GPL.txt"),
        "edaef632cbb643e4e7a221717a6c441a4c1a7c918e6e4d56debc3d8739b233f6",
    ),
    (
        "mpv / libmpv",
        "GNU Lesser General Public License v2.1",
        Document::Named("mpv-LICENSE.LGPL.txt"),
        "72b672113d642cbb8ef5dcc76938db801983c56e50b1400ab930f1a64d6dc8d9",
    ),
];

struct Part {
    label: String,
    doc: Document,
    digest: String,
}
pub struct Entry {
    pub title: String,
    pub subtitle: String,
    parts: Vec<Part>,
}
impl Entry {
    pub fn matches(&self, query: &str) -> bool {
        let term = query.chars().take(128).collect::<String>();
        let term = term.trim().to_lowercase();
        term.is_empty()
            || self.title.to_lowercase().contains(&term)
            || self.subtitle.to_lowercase().contains(&term)
            || self
                .parts
                .iter()
                .any(|part| part.label.to_lowercase().contains(&term))
    }
}
#[derive(Deserialize)]
struct PackageRow {
    name: String,
    version: String,
    license: String,
    #[serde(default)]
    texts: BTreeMap<String, String>,
    #[serde(default)]
    upstream_texts: BTreeMap<String, String>,
    #[serde(default)]
    source_notices: BTreeMap<String, String>,
}
fn digest_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn printable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b))
}
fn inventory(package: &local::Package, entries: &mut Vec<Entry>) -> Option<bool> {
    let bytes = package.bytes(&Document::Named("crates.json"), MAX_INDEX)?;
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&bytes).ok()?;
    if rows.is_empty() || rows.len() > MAX_CRATES {
        return None;
    }
    let mut incomplete = false;
    let mut files = BTreeMap::new();
    let mut names = BTreeSet::new();
    for item in rows {
        let Ok(row) = serde_json::from_value::<PackageRow>(item) else {
            incomplete = true;
            continue;
        };
        let title = format!("{} {}", row.name, row.version);
        if !printable(&row.name)
            || !printable(&row.version)
            || row.license.trim().is_empty()
            || row.license.len() > 300
            || row.license.contains("..")
            || row.license.starts_with('/')
            || row.license.ends_with('/')
            || row.license.matches('/').count() > 1
            || !row
                .license
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" .-+/()_".contains(&c))
            || !names.insert(title.clone())
        {
            incomplete = true;
            continue;
        }
        let mut parts = Vec::new();
        let mut seen = BTreeSet::new();
        let prefix = format!("{}-{}/", row.name, row.version);
        let items = row
            .texts
            .into_iter()
            .map(|(k, v)| (k, v, false))
            .chain(row.upstream_texts.into_iter().map(|(k, v)| (k, v, true)))
            .chain(row.source_notices.into_iter().map(|(k, v)| (k, v, false)));
        for (offset, (key, digest, upstream)) in items.enumerate() {
            if offset >= 64 || files.len() >= MAX_FILES {
                incomplete = true;
                break;
            }
            if !digest_id(&digest) {
                incomplete = true;
                continue;
            }
            if !seen.insert(digest.clone()) {
                continue;
            }
            let doc = Document::Text(digest.clone());
            // Archive names are descriptive only. Never show paths or URLs, or
            // retain a basename from a traversal or an unrelated source.
            let label = key
                .strip_prefix(if upstream {
                    "https://raw.githubusercontent.com/"
                } else {
                    &prefix
                })
                .filter(|s| {
                    s.split('/')
                        .all(|v| printable(v) && !matches!(v, "." | ".."))
                })
                .and_then(|s| s.rsplit('/').next())
                .unwrap_or("Notice")
                .to_owned();
            if !*files
                .entry(digest.clone())
                .or_insert_with(|| package.present(&doc))
            {
                incomplete = true
            }
            parts.push(Part { label, doc, digest });
        }
        if parts.is_empty() {
            incomplete = true;
            continue;
        }
        entries.push(Entry {
            title,
            subtitle: row.license,
            parts,
        });
    }
    Some(incomplete)
}

struct Index {
    root: PathBuf,
    entries: Vec<Entry>,
    incomplete: AtomicBool,
}
#[derive(Clone)]
pub struct Catalog(Arc<Index>);
impl Catalog {
    pub fn packaged() -> Result<Self> {
        let exe = std::env::current_exe().map_err(|_| MISSING)?;
        let bin = exe.parent().ok_or(MISSING)?;
        #[cfg(windows)]
        { Self::open(bin) }
        #[cfg(target_os = "macos")]
        {
            let contents = bin.parent().ok_or(MISSING)?;
            if !bin.ends_with("MacOS") || !contents.ends_with("Contents") { return Err(MISSING.into()) }
            Self::open(&contents.join("Resources"))
        }
    }
    /// A local package directory, never a user-provided manifest or external URL.
    pub fn open(root: &Path) -> Result<Self> {
        let package = local::Package::open(root).ok_or(MISSING)?;
        let mut entries = Vec::new();
        let mut incomplete = false;
        for (title, subtitle, doc, hash) in FIXED {
            if !package.present(&doc) {
                incomplete = true;
                continue;
            }
            entries.push(Entry {
                title: title.into(),
                subtitle: subtitle.into(),
                parts: vec![Part {
                    label: String::new(),
                    doc,
                    digest: hash.into(),
                }],
            })
        }
        incomplete |= inventory(&package, &mut entries).unwrap_or(true);
        if entries.is_empty() {
            return Err(MISSING.into());
        }
        Ok(Self(Arc::new(Index {
            root: root.to_path_buf(),
            entries,
            incomplete: AtomicBool::new(incomplete),
        })))
    }
    pub fn entries(&self) -> &[Entry] {
        &self.0.entries
    }
    /// A missing, invalid or unreadable part is sticky for this catalog. Reopen
    /// after repairing the package to retry discovery of any missing entries.
    pub fn partial(&self) -> bool {
        self.0.incomplete.load(Ordering::Relaxed)
    }
    pub fn text(&self, index: usize) -> Result<String> {
        let entry = self.entries().get(index).ok_or(DAMAGED)?;
        let Some(package) = local::Package::open(&self.0.root) else {
            self.0.incomplete.store(true, Ordering::Relaxed);
            return Err(MISSING.into());
        };
        let mut text = String::new();
        let mut missing = false;
        for part in &entry.parts {
            let Some(body) = read(&package, part) else {
                missing = true;
                continue;
            };
            if text.len() + body.len() + part.label.len() + 8 > MAX_PAGE {
                missing = true;
                break;
            }
            if !text.is_empty() {
                text.push_str("\n\n")
            }
            if entry.parts.len() > 1 {
                text.push_str(&part.label);
                text.push_str("\n\n")
            }
            text.push_str(&body);
        }
        if missing {
            self.0.incomplete.store(true, Ordering::Relaxed)
        }
        if text.is_empty() {
            return Err(DAMAGED.into());
        }
        if missing {
            text.push_str("\n\nSome parts of this notice could not be read.")
        }
        Ok(text)
    }
}
fn read(package: &local::Package, part: &Part) -> Option<String> {
    let bytes = package.bytes(&part.doc, MAX_TEXT)?;
    if format!("{:x}", Sha256::digest(&bytes)) != part.digest {
        return None;
    }
    let mut text = String::from_utf8(bytes).ok()?;
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(text)
}
