//! Pin each existing local ancestor against renames and inspect the open
//! handles. Do not canonicalize an untrusted source before checking links.
use super::{INVALID, IO, MAX_BYTES, Result};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};
#[cfg(windows)]
use std::{
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Prefix},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfo, FileDispositionInfoEx, GetDriveTypeW, GetFileInformationByHandle,
    SetFileInformationByHandle,
};

const PRIVATE: &str = "caption-fonts";
#[cfg(target_os = "macos")]
const UNSAFE_PATH: &str = "Use an ordinary local file outside the private font folder.";
#[cfg(windows)]
const UNSAFE_PATH: &str = crate::device_text!("Use an ordinary file on this ", ", outside the private font folder.");
const COLLISION: &str =
    "A different or damaged copy already exists. Check the private font folder.";
#[cfg(windows)]
const UNSUITABLE: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_DEVICE
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN;
#[cfg(windows)]
type Identity = (u32, u32, u32);

#[cfg(windows)]
fn identity(f: &File, directory: bool) -> Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the borrowed file remains open and the output is one writable structure.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & UNSUITABLE != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(UNSAFE_PATH.into());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

#[cfg(windows)]
fn discard(f: &File, value: bool) -> Result<()> {
    let flag = FILE_DISPOSITION_INFO { DeleteFile: value };
    // SAFETY: DELETE-capable handle and input sized for FileDispositionInfo.
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfo,
            (&flag as *const FILE_DISPOSITION_INFO).cast(),
            size_of_val(&flag) as u32,
        )
    } == 0
    {
        return Err(IO.into());
    }
    Ok(())
}

#[cfg(windows)]
fn component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|ch| ch.is_control() || r#"\/:*?"<>|"#.contains(ch))
    {
        return false;
    }
    // Win32 treats device aliases as devices even with a font suffix.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|tail| {
            tail.chars().count() == 1 && tail.starts_with(|c: char| c.is_numeric())
        })
    })
}

#[cfg(windows)]
fn local(path: &Path) -> Result<()> {
    let drive = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return Err(UNSAFE_PATH.into()),
        },
        _ => return Err(UNSAFE_PATH.into()),
    };
    if !path.is_absolute()
        || path.components().any(|p| match p {
            Component::Normal(name) => !name.to_str().is_some_and(component),
            Component::ParentDir | Component::CurDir => true,
            _ => false,
        })
    {
        return Err(UNSAFE_PATH.into());
    }
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a terminated drive-root string. Accept only local
    // removable, fixed and RAM disks, never a mapped network share.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
        return Err(UNSAFE_PATH.into());
    }
    Ok(())
}

#[cfg(windows)]
fn directory(path: &Path, delete: bool) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES | if delete { DELETE } else { 0 })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .map_err(|_| UNSAFE_PATH)?;
    identity(&f, true)?;
    Ok(f)
}

#[cfg(target_os = "macos")]
mod darwin {
    use super::*;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    pub(super) type Identity = (u64, u64, u32);
    pub(super) fn identity(f: &File, directory: bool) -> Result<Identity> {
        let meta = f.metadata().map_err(|_| IO)?;
        if !(if directory { meta.is_dir() } else { meta.is_file() && meta.nlink() == 1 }) {
            return Err(UNSAFE_PATH.into());
        }
        Ok((meta.dev(), meta.ino(), meta.mode()))
    }
    pub(super) fn local(path: &Path) -> Result<()> {
        if !crate::macos::disk_path(path) { return Err(UNSAFE_PATH.into()) }
        Ok(())
    }
    pub(super) fn directory(path: &Path, _: bool) -> Result<File> {
        crate::macos::open_local(path, true).map_err(|_| UNSAFE_PATH.into())
    }
    pub(super) fn reader(path: &Path) -> Result<File> {
        crate::macos::open_local(path, false).map_err(|_| UNSAFE_PATH.into())
    }
    pub(super) fn create(path: &Path) -> std::io::Result<File> {
        OpenOptions::new().read(true).write(true).create_new(true)
            .mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY).open(path)
    }
    impl Drop for Playback {
        fn drop(&mut self) {
            if let Ok(f) = reader(&self.path)
                && identity(&f, false).ok() == Some(self.id)
            {
                let _ = crate::macos::remove_owned(&self.path, &f, false);
            }
            let _ = crate::macos::remove_owned(&self.dir.path, &self.lease, true);
        }
    }
}
#[cfg(target_os = "macos")]
use darwin::*;

pub(super) struct Directory {
    path: PathBuf,
    pins: Vec<File>,
}
impl Directory {
    fn pin(path: &Path) -> Result<Self> {
        local(path)?;
        let parents = path.ancestors().collect::<Vec<_>>();
        if parents.len() > 128 {
            return Err(UNSAFE_PATH.into());
        }
        let pins = parents
            .into_iter()
            .rev()
            .filter(|p| cfg!(windows) || p.file_name().is_some())
            .map(|p| directory(p, false))
            .collect::<Result<_>>()?;
        Ok(Self {
            path: path.into(),
            pins,
        })
    }
    pub(super) fn private(root: &Path, slot: u8, create: bool) -> Result<Self> {
        if !(1..=6).contains(&slot) {
            return Err(UNSAFE_PATH.into());
        }
        let mut dir = Self::pin(root)?;
        for name in [PRIVATE.to_owned(), slot.to_string()] {
            dir.path.push(name);
            if create {
                match fs::create_dir(&dir.path) {
                    Ok(()) => (),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                    Err(_) => return Err(IO.into()),
                }
            }
            dir.pins.push(directory(&dir.path, false)?);
        }
        Ok(dir)
    }
    pub(super) fn read(&self, digest: &str) -> Result<Vec<u8>> {
        let mut f = reader(&self.path.join(digest))?;
        contents(&mut f, MAX_BYTES)
    }
}

#[cfg(windows)]
fn reader(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| INVALID)?;
    identity(&f, false)?;
    Ok(f)
}

fn contents(f: &mut File, max: usize) -> Result<Vec<u8>> {
    let len = f.metadata().map_err(|_| INVALID)?.len();
    if len == 0 || len > max as u64 {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() != len as usize {
        return Err(INVALID.into());
    }
    Ok(bytes)
}

pub(super) fn input(path: &Path, max: usize) -> Result<Vec<u8>> {
    local(path)?;
    if path
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(PRIVATE))
    {
        return Err(UNSAFE_PATH.into());
    }
    let _parent = Directory::pin(path.parent().ok_or(UNSAFE_PATH)?)?;
    contents(&mut reader(path)?, max)
}

#[cfg(windows)]
fn create(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

fn write_verified(f: &mut File, bytes: &[u8]) -> Result<Identity> {
    let id = identity(f, false)?;
    // Windows reports zero links while delete-on-close is pending. Check
    // the new handle first, then again after publishing without reopening.
    #[cfg(windows)]
    discard(f, true)?;
    f.write_all(bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| f.rewind())
        .map_err(|_| IO)?;
    if contents(f, MAX_BYTES)? != bytes {
        return Err(IO.into());
    }
    Ok(id)
}

/// The reserved immutable digest path doubles as the stage. Exclusive
/// ownership avoids a path-based delete after a rename or a failed save.
pub(super) struct Reservation {
    #[cfg(target_os = "macos")]
    path: PathBuf,
    file: File,
    _dir: Directory,
    owned: bool,
}
impl Reservation {
    pub(super) fn prepare(root: &Path, slot: u8, digest: &str, bytes: &[u8]) -> Result<Self> {
        let dir = Directory::private(root, slot, true)?;
        let path = dir.path.join(digest);
        match create(&path) {
            Ok(file) => {
                let mut item = Self {
                    file,
                    #[cfg(target_os = "macos")]
                    path,
                    _dir: dir,
                    owned: true,
                };
                write_verified(&mut item.file, bytes)?;
                Ok(item)
            }
            Err(e)
                if e.kind() == ErrorKind::AlreadyExists
                    || e.kind() == ErrorKind::PermissionDenied =>
            {
                let mut file = reader(&path)?;
                if contents(&mut file, MAX_BYTES)? != bytes {
                    return Err(COLLISION.into());
                }
                Ok(Self {
                    file,
                    #[cfg(target_os = "macos")]
                    path,
                    _dir: dir,
                    owned: false,
                })
            }
            Err(_) => Err(IO.into()),
        }
    }
    pub(super) fn publish(&self) -> Result<()> {
        if self.owned {
            #[cfg(windows)]
            discard(&self.file, false)?;
            #[cfg(target_os = "macos")]
            if identity(&reader(&self.path)?, false)? != identity(&self.file, false)? {
                return Err(IO.into());
            }
        }
        identity(&self.file, false)?;
        Ok(())
    }
    pub(super) fn keep(&mut self) {
        self.owned = false;
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        if self.owned {
            #[cfg(windows)]
            let _ = discard(&self.file, true);
            #[cfg(target_os = "macos")]
            let _ = crate::macos::remove_owned(&self.path, &self.file, false);
        }
    }
}

pub(super) struct Playback {
    dir: Directory,
    lease: File,
    path: PathBuf,
    reader: Option<File>,
    id: Identity,
}
impl Playback {
    pub(super) fn dir(&self) -> &Path {
        &self.dir.path
    }
    pub(super) fn new(root: &Path, slot: u8, bytes: &[u8]) -> Result<Self> {
        let mut dir = Directory::private(root, slot, false)?;
        let mut nonce = [0u8; 16];
        SystemRandom::new().fill(&mut nonce).map_err(|_| IO)?;
        dir.path
            .push(format!("active-{:032x}", u128::from_le_bytes(nonce)));
        fs::create_dir(&dir.path).map_err(|_| IO)?;
        let lease = directory(&dir.path, true)?;
        let path = dir.path.join(if bytes.starts_with(b"OTTO") {
            "face.otf"
        } else {
            "face.ttf"
        });
        let mut active = Self {
            dir,
            lease,
            path,
            reader: None,
            id: (0, 0, 0),
        };
        let mut writer = create(&active.path).map_err(|_| IO)?;
        #[cfg(target_os = "macos")]
        { active.id = identity(&writer, false)?; }
        active.id = write_verified(&mut writer, bytes)?;
        #[cfg(windows)]
        discard(&writer, false)?;
        drop(writer);
        // mpv's CRT may not share DELETE. Hold a read-only pin during playback.
        let f = reader(&active.path)?;
        if identity(&f, false)? != active.id {
            return Err(IO.into());
        }
        active.reader = Some(f);
        if fs::read_dir(&active.dir.path).map_err(|_| IO)?.count() != 1 {
            return Err(IO.into());
        }
        Ok(active)
    }
}
#[cfg(windows)]
impl Drop for Playback {
    fn drop(&mut self) {
        drop(self.reader.take());
        // Recheck the volume and file identity before deleting. Never sweep
        // a directory or remove anything supplied by the user.
        if self.id != (0, 0, 0)
            && let Ok(f) = OpenOptions::new()
                .read(true)
                .access_mode(FILE_READ_ATTRIBUTES | DELETE)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&self.path)
            && identity(&f, false).ok() == Some(self.id)
        {
            // A final reader may still hold a shared handle. Unlink our
            // own name first so the parent directory can be retired now.
            let flag = FILE_DISPOSITION_INFO_EX {
                Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
            };
            // SAFETY: identity-checked handle, matching flags and size.
            if unsafe {
                SetFileInformationByHandle(
                    f.as_raw_handle(),
                    FileDispositionInfoEx,
                    (&flag as *const FILE_DISPOSITION_INFO_EX).cast(),
                    size_of_val(&flag) as u32,
                )
            } == 0
            {
                let _ = discard(&f, true);
            }
        }
        let _ = discard(&self.lease, true);
    }
}

#[cfg(test)]
#[test]
#[cfg(windows)]
fn device_aliases_rejected_before_open() {
    for name in [
        "NUL.ttf",
        "prn .otf",
        "COM1.otf",
        "lpt².TTF",
        "CONIN$.ttf",
        "alias:stream.ttf",
        "x/other.ttf",
        "..",
    ] {
        assert!(!component(name), "{name}");
    }
    assert!(component("Common Sans.ttf"));
}
