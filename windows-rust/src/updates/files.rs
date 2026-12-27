//! Use generated names under the app data directory. Pin ancestors and the
//! reviewed setup file against rename, replacement and unexpected links.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
};
#[cfg(windows)]
use std::{
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Prefix},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetBinaryTypeW, GetDriveTypeW,
    GetFileInformationByHandle,
};
const STORAGE: &str =
    "Can't access the local update folder. Check folder permissions and free space.";

pub struct Verified {
    path: PathBuf,
    _installer: File,
    _directories: Vec<File>,
}
impl Verified {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(windows)]
fn inspect(file: &File, dir: bool) -> Result<u64> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file and metadata storage stay live through this synchronous query.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_DEVICE
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir
        || !dir && info.nNumberOfLinks != 1
    {
        return Err(STORAGE.into());
    }
    Ok((u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow))
}
#[cfg(windows)]
fn pin(dir: &Path) -> Result<File> {
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir)
        .map_err(|_| STORAGE)?;
    inspect(&handle, true)?;
    Ok(handle)
}
#[cfg(target_os = "macos")]
fn inspect(file: &File, _: bool) -> Result<u64> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(|_| STORAGE)?;
    if !m.is_file() || m.nlink() != 1 || !crate::macos::owned(&m) || m.mode() & 0o022 != 0 {
        return Err(STORAGE.into())
    }
    Ok(m.len())
}
#[cfg(target_os = "macos")]
fn pin(dir: &Path) -> Result<File> {
    crate::macos::open_local(dir, true).map_err(|_| STORAGE.into())
}
fn directory(ready: &Ready, create: bool) -> Result<(PathBuf, Vec<File>)> {
    let root = &ready.root;
    #[cfg(windows)]
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return Err(STORAGE.into());
    };
    #[cfg(windows)]
    let (Prefix::Disk(d) | Prefix::VerbatimDisk(d)) = prefix.kind() else {
        return Err(STORAGE.into());
    };
    #[cfg(windows)]
    let drive = [u16::from(d), 58, 92, 0];
    // SAFETY: NUL-terminated drive root. Only accept a local fixed volume.
    #[cfg(windows)]
    if !root.is_absolute()
        || unsafe { GetDriveTypeW(drive.as_ptr()) } != 3
        || root.components().count() > 128
        || root.components().any(|part| match part {
            Component::ParentDir | Component::CurDir => true,
            Component::Normal(s) => s
                .to_str()
                .is_none_or(|n| n.ends_with([' ', '.']) || n.contains([':', '/', '\\', '\0'])),
            _ => false,
        })
    {
        return Err(STORAGE.into());
    }
    #[cfg(target_os = "macos")]
    crate::macos::check_data_directory(root)?;
    let mut chain = root.ancestors().filter(|p| cfg!(windows) || p.file_name().is_some()).collect::<Vec<_>>();
    chain.reverse();
    let mut pins = chain.into_iter().map(pin).collect::<Result<Vec<_>>>()?;
    let mut dir = root.to_owned();
    for name in std::iter::once("updates").chain(ready.review_only().then_some("review")) {
        dir.push(name);
        if create
            && let Err(e) = fs::create_dir(&dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(STORAGE.into());
        }
        pins.push(pin(&dir)?);
    }
    let mut path = if ready.release.trailer {dir.join(HELPER)} else {dir.join(filename(ready.version()))};
    if ready.review_only() {
        path.set_extension("fixture");
    }
    Ok((path, pins))
}
fn digest(
    release: &Release,
    mut src: impl Read,
    mut dest: impl Write,
    alive: &AtomicBool,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut read = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        tasks::check(alive)?;
        let n = src.read(&mut chunk).map_err(|_| DOWNLOAD)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        if read > release.size {
            return Err(DOWNLOAD.into());
        }
        hash.update(&chunk[..n]);
        dest.write_all(&chunk[..n]).map_err(|_| STORAGE)?;
    }
    if read != release.size || format!("{:x}", hash.finalize()) != release.digest {
        return Err(DOWNLOAD.into());
    }
    tasks::check(alive)
}
#[cfg(target_os = "macos")]
fn executable(path: &Path, trailer: bool) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut file = crate::macos::open_local(path, false).map_err(|_| STORAGE)?;
    if trailer {
        // Only the exact, compile-time pinned universal Mach-O helper runs.
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic).map_err(|_| DOWNLOAD)?;
        if magic != [0xca, 0xfe, 0xba, 0xbe] || file.metadata().map_err(|_| STORAGE)?.mode() & 0o100 == 0 {
            return Err(DOWNLOAD.into())
        }
    } else {
        // A DMG is opened as a document. Never run it as a program.
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::End(-512)).map_err(|_| DOWNLOAD)?;
        let mut signature = [0u8; 4];
        file.read_exact(&mut signature).map_err(|_| DOWNLOAD)?;
        if &signature != b"koly" { return Err(DOWNLOAD.into()) }
    }
    Ok(())
}
#[cfg(windows)]
pub(super) fn executable(path: &Path, _: bool) -> Result<()> {
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut kind = u32::MAX;
    // SAFETY: NUL-terminated local path and live output storage. Windows
    // identifies the image without running it. WiX can use a 32-bit bootstrapper
    // for the x64 MSI, so allow SCS_32BIT_BINARY and SCS_64BIT_BINARY.
    if unsafe { GetBinaryTypeW(wide.as_ptr(), &mut kind) } == 0 || !matches!(kind, 0 | 6) {
        return Err(DOWNLOAD.into());
    }
    Ok(())
}
pub(super) fn verify(ready: &Ready, alive: &AtomicBool) -> Result<Verified> {
    let (path, pins) = directory(ready, false)?;
    #[cfg(target_os = "macos")]
    let mut file = crate::macos::open_local(&path, false).map_err(|_| STORAGE)?;
    #[cfg(windows)]
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .map_err(|_| STORAGE)?;
    if inspect(&file, false)? != ready.release.size {
        return Err(DOWNLOAD.into());
    }
    digest(&ready.release, &mut file, std::io::sink(), alive)?;
    if !ready.review_only() {
        executable(&path, ready.release.trailer)?;
    }
    Ok(Verified {
        path,
        _installer: file,
        _directories: pins,
    })
}
pub(super) fn stage(release: &Release, root: &Path, alive: &AtomicBool) -> Result<Ready> {
    tasks::check(alive)?;
    let ready = Ready {
        root: root.into(),
        release: release.clone(),
    };
    let (path, _pins) = directory(&ready, true)?;
    if path.symlink_metadata().is_ok() {
        match verify(&ready, alive) {
            Ok(_) => return Ok(ready),
            // Replace only corrupt ordinary files in the dedicated cache,
            // after their replacement has passed the digest check.
            Err(e) if e == DOWNLOAD => (),
            Err(e) => return Err(e),
        }
    }
    let reader = release.stream(alive)?;
    let temp = path.with_file_name(format!(
        ".kinno-{}-{}.part",
        std::process::id(),
        crate::model::now()
    ));
    #[cfg(target_os = "macos")]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new().create_new(true).write(true).mode(if release.trailer { 0o700 } else { 0o600 })
            .custom_flags(libc::O_NOFOLLOW_ANY).open(&temp).map_err(|_| STORAGE)?
    };
    #[cfg(windows)]
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&temp)
        .map_err(|_| STORAGE)?;
    let result = (|| {
        inspect(&file, false)?;
        digest(release, reader, &mut file, alive)?;
        file.sync_all().map_err(|_| STORAGE)?;
        drop(file);
        tasks::check(alive)?;
        if !ready.review_only() {
            executable(&temp, release.trailer)?;
        }
        crate::storage::replace(&temp, &path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    verify(&ready, alive)?;
    Ok(ready)
}
