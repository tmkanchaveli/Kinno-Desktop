use super::*;
use regex::Regex;
use std::sync::{Arc, LazyLock};

static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s([0-9]+)e([0-9]+)|([0-9]+)x([0-9]+))").unwrap()
});

fn episodes(name: &str) -> impl Iterator<Item = (u32, u32)> + '_ {
    EPISODE.captures_iter(name).filter_map(|c| {
        let season = c.get(1).or_else(|| c.get(3))?.as_str().parse().ok()?;
        let episode = c.get(2).or_else(|| c.get(4))?.as_str().parse().ok()?;
        Some((season, episode))
    })
}
pub(super) fn video(name: &str, mime: &str) -> bool {
    mime.to_ascii_lowercase().starts_with("video/")
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "3g2"
                    | "3gp"
                    | "avi"
                    | "divx"
                    | "flv"
                    | "m2ts"
                    | "m4v"
                    | "mkv"
                    | "mov"
                    | "mp4"
                    | "mpeg"
                    | "mpg"
                    | "mts"
                    | "ogm"
                    | "ogv"
                    | "ts"
                    | "vob"
                    | "webm"
                    | "wmv"
            )
        })
}

pub(super) fn label(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(512)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn path(s: &str) -> String {
    s.replace('\\', "/").trim_matches('/').to_owned()
}

pub(super) fn id(v: &Value) -> Option<String> {
    let s = v
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| text(v).to_owned());
    (!s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)))
    .then_some(s)
}

pub(super) fn file_name(v: &Value, parent: &str) -> String {
    let raw = text(&v["name"]);
    let short = text(&v["short_name"]);
    let absolute = text(&v["absolute_path"]);
    let candidates = [raw, short, absolute, text(&v["path"])];
    let best = candidates
        .iter()
        .find(|&&name| !name.is_empty() && name != parent && video(name, ""))
        .or_else(|| candidates.iter().find(|name| !name.is_empty()))
        .copied()
        .unwrap_or_default();
    path(best)
}

fn location(file: &FileChoice) -> String {
    format!("{}/{}", file.folder, file.name)
        .trim_start_matches('/')
        .to_owned()
}

fn matches_name(files: &[(usize, FileChoice)], requested: &str) -> Vec<usize> {
    let wanted = path(requested);
    let basename = wanted.rsplit('/').next().unwrap_or_default();
    for base_only in [false, true] {
        for insensitive in [false, true] {
            let matches: Vec<_> = files
                .iter()
                .enumerate()
                .filter_map(|(i, (_, f))| {
                    let candidate = if base_only {
                        f.name.clone()
                    } else {
                        location(f)
                    };
                    let target = if base_only { basename } else { &wanted };
                    let (left, right) = if insensitive {
                        (candidate.to_lowercase(), target.to_lowercase())
                    } else {
                        (candidate, target.to_string())
                    };
                    (left == right || right.contains('/') && left.ends_with(&format!("/{right}")))
                        .then_some(i)
                })
                .collect();
            if !matches.is_empty() {
                return matches;
            }
        }
    }
    Vec::new()
}

// Prefer a unique path, then a unique episode. Never let a stale index or a
// larger neighboring episode override explicit metadata. A tie is a choice.
fn automatic(
    files: &[(usize, FileChoice)],
    c: &Candidate,
    episode: Option<(u32, u32)>,
) -> Option<usize> {
    for requested in &c.details.names {
        let exact = matches_name(files, requested);
        if let [i] = exact[..] {
            let name = &files[i].1.name;
            if let Some(ep) = episode
                && episodes(name).next().is_some()
                && !episodes(name).any(|e| e == ep)
            {
                continue;
            }
            return Some(i);
        }
        if !exact.is_empty() {
            return None;
        }
    }
    if let Some(ep) = episode {
        let mut hits = files
            .iter()
            .enumerate()
            .filter(|(_, (_, f))| episodes(&f.name).any(|e| e == ep));
        let (i, _) = hits.next()?;
        return hits.next().is_none().then_some(i);
    }
    if !c.details.names.is_empty() {
        return None;
    }
    if let Some(index) = c.details.index {
        return files.iter().position(|(raw, _)| *raw == index);
    }
    let max = files.iter().map(|(_, f)| f.size).max()?;
    let mut hits = files.iter().enumerate().filter(|(_, (_, f))| f.size == max);
    let (i, _) = hits.next()?;
    hits.next().is_none().then_some(i)
}

pub(super) fn select(
    scope: &Scope,
    source: Source,
    episode: Option<(u32, u32)>,
    torrent: Option<&str>,
    values: &Value,
) -> Result<std::result::Result<FileChoice, Vec<FileChoice>>> {
    let all = values
        .as_array()
        .filter(|a| a.len() <= 10_000)
        .ok_or(INVALID)?;
    let expires_ms = now() + 15 * 60 * 1000;
    let source = Arc::new(source);
    let mut files = Vec::new();
    for (index, v) in all.iter().enumerate() {
        let file = file_name(v, "");
        let mime = text(&v["mimetype"]);
        if file.is_empty()
            || file.len() > 1024
            || file.chars().any(char::is_control)
            || !video(&file, mime)
        {
            continue;
        }
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", &file));
        let (provider, link) = if let Some(torrent) = torrent {
            let Some(file) = id(&v["id"]) else { continue };
            (
                Provider::Torbox,
                Link::Torbox {
                    kind: "torrents",
                    id: torrent.to_owned(),
                    file,
                },
            )
        } else {
            let raw = text(&v["link"]);
            if raw.is_empty() || raw.len() > 8192 {
                continue;
            }
            (Provider::Premiumize, Link::Signed(raw.into()))
        };
        files.push((
            index,
            FileChoice {
                provider,
                name: label(name),
                folder: label(folder),
                size: unsigned(&v["size"]).unwrap_or_default(),
                scope: scope.clone(),
                source: source.clone(),
                link,
                expires_ms,
            },
        ));
    }
    if files.is_empty() {
        return Err("No playable video files were returned.".into());
    }
    if let Some(i) = automatic(&files, source.debrid.as_ref().ok_or(STALE)?, episode) {
        return Ok(Ok(files.swap_remove(i).1));
    }
    Ok(Err(files.into_iter().map(|(_, f)| f).collect()))
}
