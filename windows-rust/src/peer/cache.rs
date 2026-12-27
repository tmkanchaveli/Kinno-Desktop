//! Cache management never instantiates a network engine. A profile-specific
//! app directory is the authority. Never adopt old shared payload directories.
use super::Result;
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
#[cfg(windows)]
use std::{
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Component, Prefix},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_READONLY, FILE_DISPOSITION_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, GetDriveTypeW,
    GetFileInformationByHandle, SetFileInformationByHandle,
};

const ERROR: &str = "Kinno couldn't verify this profile’s peer cache. Check the app data folder.";
const BUSY: &str = "Wait until peer playback has stopped before clearing this cache.";

/// Generate once for this viewer and persist privately before granting access.
/// Never derive an owner from a slot, account identifier or display name.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct CacheOwner([u8; 16]);

impl CacheOwner {
    pub fn new() -> Result<Self> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut id = [0; 16];
        SystemRandom::new().fill(&mut id).map_err(|_| ERROR)?;
        if id == [0; 16] {
            return Err(ERROR.into());
        }
        Ok(Self(id))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub(super) slot: u8,
    owner: CacheOwner,
}

pub fn scope(slot: u8, owner: &CacheOwner) -> Result<Scope> {
    if !(1..=6).contains(&slot) || owner.0 == [0; 16] {
        return Err(ERROR.into());
    }
    Ok(Scope {
        slot,
        owner: *owner,
    })
}

impl Scope {
    #[cfg(test)]
    pub(super) fn fixture(slot: u8) -> Self {
        Self {
            slot,
            owner: CacheOwner([1; 16]),
        }
    }

    pub fn folder(self) -> String {
        format!(
            "peer-v2-{}-{:032x}",
            self.slot,
            u128::from_be_bytes(self.owner.0)
        )
    }

    fn marker(self) -> Vec<u8> {
        format!("Kinno {} peer cache v2\n{}\n", crate::SYSTEM_NAME, self.folder()).into_bytes()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheState {
    /// Logical bytes of idle cache files. During playback use Stream::stats.
    pub bytes: u64,
    pub busy: bool,
}

fn regular(meta: &fs::Metadata, dir: bool) -> bool {
    !crate::storage::linked(meta)
        && if dir { meta.is_dir() } else { meta.is_file() }
}

// Keep all parent directories open without delete sharing so a directory
// cannot be swapped for a junction between verification and use.
#[cfg(windows)]
fn directory(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|_| ERROR)?;
    if !regular(&f.metadata().map_err(|_| ERROR)?, true) {
        return Err(ERROR.into());
    }
    Ok(f)
}

#[cfg(windows)]
pub(super) fn pin_local(root: &Path) -> Result<Vec<File>> {
    let mut parts = root.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(ERROR.into());
    };
    // Store::open returns a canonical verbatim drive path. Both local
    // spellings must pass the same fixed-drive and directory-handle checks.
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || parts.next() != Some(Component::RootDir)
    {
        return Err(ERROR.into());
    }
    let mut path = PathBuf::from(prefix.as_os_str());
    path.push(r"\");
    let drive: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: drive contains a validated, NUL-terminated drive root. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
        return Err(ERROR.into());
    }
    let mut pins = Vec::new();
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(ERROR.into());
        };
        let text = name.to_str().ok_or(ERROR)?;
        if text.contains([':', '\0', '/']) || text.ends_with([' ', '.']) || pins.len() >= 64 {
            return Err(ERROR.into());
        }
        path.push(name);
        pins.push(directory(&path)?);
    }
    if pins.is_empty() {
        return Err(ERROR.into());
    }
    Ok(pins)
}

#[cfg(target_os = "macos")]
fn directory(path: &Path) -> Result<File> {
    crate::macos::open_local(path, true).map_err(|_| ERROR.into())
}
#[cfg(target_os = "macos")]
pub(super) fn pin_local(root: &Path) -> Result<Vec<File>> {
    Ok(vec![directory(root)?])
}
fn exclusive(path: &Path, fresh: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(fresh).create_new(fresh);
    #[cfg(windows)]
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).share_mode(0);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::{OpenOptionsExt, MetadataExt};
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK);
        let file = options.open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || !crate::macos::owned(&meta) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        file.try_lock().map_err(|_| ErrorKind::WouldBlock)?;
        Ok(file)
    }
    #[cfg(windows)]
    options.open(path)
}

pub(super) struct Lease {
    pub state: PathBuf,
    pub cache: PathBuf,
    _lock: File,
    _pins: Vec<File>,
}

impl Lease {
    fn acquire(root: &Path, scope: Scope, create: bool) -> Result<Option<Self>> {
        if !(1..=6).contains(&scope.slot) {
            return Err(ERROR.into());
        }
        let mut pins = pin_local(root)?;
        let path = root.join(scope.folder());
        let marker = scope.marker();
        let fresh = match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if !create {
                    return Ok(None);
                }
                fs::create_dir(&path).map_err(|_| ERROR)?;
                true
            }
            Err(_) => return Err(ERROR.into()),
            Ok(_) => false,
        };
        pins.push(directory(&path)?);
        let mut lock = exclusive(&path.join("owner"), fresh)
            .map_err(|e| {
                if (cfg!(windows) && e.raw_os_error() == Some(32)) || e.kind() == ErrorKind::WouldBlock {
                    BUSY
                } else {
                    ERROR
                }
            })?;
        if fresh {
            lock.write_all(&marker)
                .and_then(|_| lock.sync_all())
                .map_err(|_| ERROR)?;
        } else {
            let meta = lock.metadata().map_err(|_| ERROR)?;
            let mut check = vec![0; marker.len()];
            if !regular(&meta, false)
                || meta.len() != marker.len() as u64
                || lock.read_exact(&mut check).is_err()
                || check != marker
            {
                return Err(ERROR.into());
            }
        }
        let state = path.join("state");
        let cache = path.join("cache");
        for sub in [&state, &cache] {
            if fresh {
                fs::create_dir(sub).map_err(|_| ERROR)?
            }
            pins.push(directory(sub)?);
        }
        Ok(Some(Self {
            state,
            cache,
            _lock: lock,
            _pins: pins,
        }))
    }

    #[cfg(test)]
    pub fn open(root: &Path, slot: u8, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        Self::open_for(root, Scope::fixture(slot), check)
    }

    pub fn open_for(root: &Path, scope: Scope, check: &dyn Fn() -> Result<()>) -> Result<Self> {
        let lease = Self::acquire(root, scope, true)?.ok_or(ERROR)?;
        // Never pass an existing redirection in either tree to native code.
        scan(&lease.state, Operation::Read, check)?;
        scan(&lease.cache, Operation::Read, check)?;
        Ok(lease)
    }

    /// The optional review engine writes one bounded synthetic block under
    /// the real exclusive lease. Never overwrite, evict or follow existing files.
    pub(super) fn review_block(&self, capacity: u64) -> Result<u64> {
        if !crate::net::isolated() {
            return Err(ERROR.into());
        }
        if capacity == 0 {
            return Ok(0);
        }
        const BLOCK: u64 = 64 * 1024;
        let used = scan(&self.cache, Operation::Read, &|| Ok(()))?;
        if used > capacity {
            return Err(ERROR.into());
        }
        if capacity - used < BLOCK {
            return Ok(used);
        }
        let path = self.cache.join("kinno-review-v1.block");
        match exclusive(&path, true) {
            Ok(mut f) => {
                f.write_all(&vec![0x5a; BLOCK as usize])
                    .and_then(|()| f.sync_all())
                    .map_err(|_| ERROR)?;
                Ok(used + BLOCK)
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                file_size(&path, Operation::Read)?;
                Ok(used)
            }
            Err(_) => Err(ERROR.into()),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Read,
    CheckDelete,
    Delete,
}

#[cfg(windows)]
fn file_size(path: &Path, op: Operation) -> Result<u64> {
    let rights = if op == Operation::Read {
        FILE_READ_ATTRIBUTES
    } else {
        FILE_READ_ATTRIBUTES | DELETE
    };
    let file = OpenOptions::new()
        .access_mode(rights)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| ERROR)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is owned by this scope and the output buffer is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        // Windows can grant DELETE on a read-only file but reject disposition
        // later. Catch this during the first pass, before deleting any files.
        || (op != Operation::Read && info.dwFileAttributes & FILE_ATTRIBUTE_READONLY != 0)
        || !regular(&file.metadata().map_err(|_| ERROR)?, false)
    {
        return Err(ERROR.into());
    }
    if op == Operation::Delete {
        let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: mark only the regular, single-link file just verified through
        // this handle. No name lookup or following a substituted link.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&delete).cast(),
                std::mem::size_of_val(&delete) as u32,
            )
        } == 0
        {
            return Err(ERROR.into());
        }
    }
    Ok((u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow))
}

#[cfg(target_os = "macos")]
fn file_size(path: &Path, op: Operation) -> Result<u64> {
    let file = crate::macos::open_local(path, false).map_err(|_| ERROR)?;
    let meta = file.metadata().map_err(|_| ERROR)?;
    if !crate::macos::owned(&meta) || (op != Operation::Read && meta.permissions().readonly()) {
        return Err(ERROR.into());
    }
    if op == Operation::Delete {
        crate::macos::remove_owned(path, &file, false).map_err(|_| ERROR)?;
    }
    Ok(meta.len())
}

fn scan(path: &Path, op: Operation, check: &dyn Fn() -> Result<()>) -> Result<u64> {
    fn visit(
        path: &Path,
        depth: u8,
        budget: &mut usize,
        op: Operation,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<u64> {
        if depth > 24 {
            return Err(ERROR.into());
        }
        let mut bytes = 0u64;
        for entry in fs::read_dir(path).map_err(|_| ERROR)? {
            check()?;
            *budget = budget.checked_sub(1).ok_or(ERROR)?;
            let child = entry.map_err(|_| ERROR)?.path();
            let meta = child.symlink_metadata().map_err(|_| ERROR)?;
            let size = if regular(&meta, true) {
                let _pin = directory(&child)?;
                visit(&child, depth + 1, budget, op, check)?
            } else if regular(&meta, false) {
                file_size(&child, op)?
            } else {
                return Err(ERROR.into());
            };
            bytes = bytes.checked_add(size).ok_or(ERROR)?;
        }
        Ok(bytes)
    }
    let mut budget = 65_536;
    visit(path, 0, &mut budget, op, check)
}

#[cfg(test)]
pub fn cache_state(root: &Path, slot: u8) -> Result<CacheState> {
    cache_state_for(root, Scope::fixture(slot))
}

/// Run on a worker. A busy lease has no authoritative idle byte count.
pub fn cache_state_for(root: &Path, scope: Scope) -> Result<CacheState> {
    match Lease::acquire(root, scope, false) {
        Ok(None) => Ok(CacheState::default()),
        Ok(Some(lease)) => Ok(CacheState {
            bytes: scan(&lease.cache, Operation::Read, &|| Ok(()))?,
            busy: false,
        }),
        Err(e) if e == BUSY => Ok(CacheState {
            bytes: 0,
            busy: true,
        }),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
pub fn clear_cache(root: &Path, slot: u8) -> Result<u64> {
    clear_cache_for(root, Scope::fixture(slot))
}

/// Explicit user action only. Validate the entire tree before removing any
/// files. Leave profile state, the owner marker and all directories intact.
pub fn clear_cache_for(root: &Path, scope: Scope) -> Result<u64> {
    let Some(lease) = Lease::acquire(root, scope, false)? else {
        return Ok(0);
    };
    scan(&lease.cache, Operation::CheckDelete, &|| Ok(()))?;
    scan(&lease.cache, Operation::Delete, &|| Ok(()))
}
