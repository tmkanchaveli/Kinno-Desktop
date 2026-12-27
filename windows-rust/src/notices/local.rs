//! Pin the source directory hierarchy during each read. No content lookup follows
//! a reparse point or accepts a device, network drive or hard link.
use super::Document;
use std::{fs::File, io::Read, path::Path};
#[cfg(windows)]
use std::{
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Prefix},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    GetFileInformationByHandle,
};
#[cfg(windows)]
const UNSAFE: u32 = FILE_ATTRIBUTE_DEVICE
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN;

#[cfg(windows)]
fn inspect(file: &File, directory: bool) -> Option<u64> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The file is live for the entire synchronous metadata query.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & UNSAFE != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return None;
    }
    Some((u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow))
}
#[cfg(windows)]
fn pin(path: &Path) -> Option<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .ok()?;
    inspect(&file, true)?;
    Some(file)
}
#[cfg(target_os = "macos")]
fn inspect(file: &File, _: bool) -> Option<u64> {
    Some(file.metadata().ok()?.len())
}
#[cfg(target_os = "macos")]
fn pin(path: &Path) -> Option<File> {
    crate::macos::open_local(path, true).ok()
}
pub(super) struct Package<'a> {
    root: &'a Path,
    _ancestors: Vec<File>,
    licenses: Option<File>,
    texts: Option<File>,
}
impl<'a> Package<'a> {
    pub fn open(root: &'a Path) -> Option<Self> {
        #[cfg(windows)]
        let Component::Prefix(prefix) = root.components().next()? else {
            return None;
        };
        #[cfg(windows)]
        let drive = match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return None,
        };
        #[cfg(windows)]
        if !root.is_absolute()
            || root.components().count() > 128
            || root.components().any(|c| match c {
                Component::Normal(s) => s.to_str().is_none_or(|t| {
                    t.ends_with([' ', '.'])
                        || t.chars()
                            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
                }),
                Component::ParentDir | Component::CurDir => true,
                _ => false,
            })
        {
            return None;
        }
        #[cfg(windows)]
        let drive = [u16::from(drive), 58, 92, 0];
        // SAFETY: nul-terminated DOS drive root. Reject remote, unknown and unavailable volumes.
        #[cfg(windows)]
        if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 5 | 6) {
            return None;
        }
        let mut paths: Vec<_> = root
            .ancestors()
            .filter(|p| cfg!(windows) || p.file_name().is_some())
            .collect();
        paths.reverse();
        let ancestors = paths.into_iter().map(pin).collect::<Option<Vec<_>>>()?;
        let licenses = pin(&root.join("licenses"));
        let texts = licenses
            .as_ref()
            .and_then(|_| pin(&root.join("licenses/texts")));
        Some(Self {
            root,
            _ancestors: ancestors,
            licenses,
            texts,
        })
    }

    fn file(&self, doc: &Document, read: bool, limit: usize) -> Option<(File, usize)> {
        let path = match doc {
            Document::Notice => self.root.join("NOTICE.md"),
            Document::Named(name) => {
                self.licenses.as_ref()?;
                self.root.join("licenses").join(name)
            }
            Document::Text(digest) => {
                self.texts.as_ref()?;
                // Only a validated digest becomes a filename. Ignore all archive paths and URLs.
                if !super::digest_id(digest) {
                    return None;
                }
                self.root
                    .join("licenses/texts")
                    .join(format!("{digest}.txt"))
            }
        };
        #[cfg(target_os = "macos")]
        let file = {
            let _ = read;
            crate::macos::open_local(&path, false).ok()?
        };
        #[cfg(windows)]
        let file = {
            let mut options = OpenOptions::new();
            if read {
                options.read(true);
            } else {
                options.access_mode(FILE_READ_ATTRIBUTES);
            }
            options
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .ok()?
        };
        let size = usize::try_from(inspect(&file, false)?).ok()?;
        (1..=limit).contains(&size).then_some((file, size))
    }
    pub fn present(&self, doc: &Document) -> bool {
        self.file(doc, false, super::MAX_TEXT).is_some()
    }
    pub fn bytes(&self, doc: &Document, limit: usize) -> Option<Vec<u8>> {
        let (file, size) = self.file(doc, true, limit)?;
        let mut buf = Vec::with_capacity(size);
        file.take((limit + 1) as u64).read_to_end(&mut buf).ok()?;
        (buf.len() == size).then_some(buf)
    }
}
