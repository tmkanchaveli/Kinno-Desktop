//! Small, disposable cache of public image bytes. All disk work stays on
//! artwork workers. The key separates viewers without persisting URLs.
use kinno_windows::{model::Profile, net};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const AGE: u64 = 7 * 86400;
const MAX_FILE: u64 = 1024 * 1024;
const BUDGET: u64 = 112 * MAX_FILE; // 16 MiB headroom between sweeps
pub(super) struct Cache {
    dir: PathBuf,
    viewer: Sha256,
    writes: AtomicUsize,
}

fn ordinary(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

pub(super) fn lifetime(headers: &ureq::http::HeaderMap) -> u64 {
    let mut ttl = AGE;
    for v in headers.get_all("cache-control") {
        let Ok(raw) = v.to_str() else { return 0 };
        for directive in raw.split(',') {
            let (key, value) = directive
                .trim()
                .split_once('=')
                .unwrap_or((directive.trim(), ""));
            match key.trim().to_ascii_lowercase().as_str() {
                "no-store" | "private" | "no-cache" => return 0,
                "max-age" => ttl = ttl.min(value.trim().trim_matches('"').parse().unwrap_or(0)),
                _ => {}
            }
        }
    }
    ttl.saturating_sub(
        headers
            .get("age")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(0),
    )
}

impl Cache {
    pub fn new(root: &Path, p: &Profile) -> Self {
        let mut viewer = Sha256::new();
        viewer.update([p.slot]);
        for field in [
            &p.identity.server,
            &p.identity.owner,
            &p.identity.remote_id,
            &p.identity.created_at,
        ] {
            viewer.update(field.as_bytes());
            viewer.update([0]);
        }
        Self {
            dir: root.join("artwork-v1"),
            viewer,
            writes: AtomicUsize::new(0),
        }
    }
    pub fn path(&self, url: &url::Url) -> Option<PathBuf> {
        if url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        let public = url.scheme() == "https"
            && url.port().is_none()
            && matches!(
                url.host_str(),
                Some(
                    "image.tmdb.org"
                        | "media.trakt.tv"
                        | "walter.trakt.tv"
                        | "walter-r2.trakt.tv"
                        | "images.trakt.tv"
                        | "episodes.metahub.space"
                        | "images.metahub.space"
                        | "img.youtube.com"
                        | "i.ytimg.com"
                )
            );
        if !(public || net::isolated() && url.host_str() == Some("127.0.0.1")) {
            return None;
        }
        if !self.dir.exists() {
            let _ = fs::create_dir(&self.dir);
        }
        let meta = self.dir.symlink_metadata().ok()?;
        if !meta.is_dir() || !ordinary(&meta) {
            return None;
        }
        let key = self.viewer.clone().chain_update(url.as_str()).finalize();
        Some(self.dir.join(format!("{key:x}.img")))
    }
    pub fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let meta = path.symlink_metadata().ok()?;
        if !ordinary(&meta) || !meta.is_file() || meta.len() > MAX_FILE + 8 {
            return None;
        }
        let age = meta.modified().ok()?.elapsed().ok()?;
        let bytes = fs::read(path).ok()?;
        let ttl = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
        (age < Duration::from_secs(ttl.min(AGE))).then(|| bytes[8..].to_vec())
    }
    pub fn save(&self, path: &Path, bytes: &[u8], ttl: u64) {
        if ttl == 0 || bytes.len() as u64 + 8 > MAX_FILE {
            return;
        }
        if self
            .writes
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(16)
        {
            self.prune()
        }
        let Ok(mut file) = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
        else {
            return;
        };
        if file
            .write_all(&ttl.to_le_bytes())
            .and_then(|_| file.write_all(bytes))
            .is_err()
        {
            drop(file);
            let _ = fs::remove_file(path);
        }
    }
    fn prune(&self) {
        let Ok(dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files = Vec::new();
        for entry in dir.flatten() {
            let path = entry.path();
            if !path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".img"))
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && ordinary(&meta)
                && meta.is_file()
                && let Ok(modified) = meta.modified()
            {
                files.push((modified, meta.len(), path));
            }
        }
        files.sort_unstable_by_key(|(time, _, _)| std::cmp::Reverse(*time));
        let mut total = 0u64;
        for (n, (time, size, path)) in files.into_iter().enumerate() {
            total = total.saturating_add(size);
            if n >= 1200 || total > BUDGET || time.elapsed().is_ok_and(|age| age.as_secs() > AGE) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_is_disposable_private_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let p = Profile::new(1, "A");
        let first = Cache::new(root.path(), &p);
        let url = url::Url::parse("https://image.tmdb.org/t/p/w500/abc.jpg").unwrap();
        let path = first.path(&url).unwrap();
        first.save(&path, b"pixels", 900);
        assert_eq!(Cache::new(root.path(), &p).read(&path).unwrap(), b"pixels");
        let mut other = p.clone();
        other.identity.remote_id = "different".into();
        assert_ne!(
            Cache::new(root.path(), &other).path(&url),
            Some(path.clone())
        );
        assert_ne!(
            Cache::new(root.path(), &Profile::new(2, "B")).path(&url),
            Some(path.clone())
        );
        for u in [
            "https://image.tmdb.org/t/p/q.jpg?token=unused",
            "https://private.test/p.jpg",
            "https://image.tmdb.org:99/hi",
            "http://127.0.0.1/hi",
        ] {
            assert!(first.path(&url::Url::parse(u).unwrap()).is_none());
        }
        let mut headers = ureq::http::HeaderMap::new();
        headers.insert("Cache-Control", "max-age=7200, public".parse().unwrap());
        headers.insert("Age", "60".parse().unwrap());
        assert_eq!(lifetime(&headers), 7140);
        headers.append("Cache-Control", "no-store".parse().unwrap());
        assert_eq!(lifetime(&headers), 0);
        fs::write(&path, 0u64.to_le_bytes()).unwrap();
        assert!(first.read(&path).is_none());
        let large = first.dir.join("large");
        first.save(&large, &vec![0; MAX_FILE as usize], 900);
        assert!(!large.exists());
    }
}
