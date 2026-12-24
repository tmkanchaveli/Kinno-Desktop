//! The machine-wide layout is selected by the executable's physical location.
//! Never infer installation from a name, environment variable or a saved profile.
use kinno_windows::storage::{Result, checked_root};
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::{
    Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::*,
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_ProgramFilesX64, KF_FLAG_DONT_VERIFY, KF_FLAG_NO_ALIAS,
            SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

const INVALID: &str = "Kinno couldn’t verify its Windows folders. Check the location and permissions, then try again.";
const UNSAFE_ATTRIBUTES: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const PRIVATE: &str = "D:P(A;OICI;FA;;;OW)";
const DIRECTORY_WRITE: u32 = FILE_ADD_SUBDIRECTORY | FILE_ADD_FILE;

fn known(id: &GUID) -> Result<PathBuf> {
    let mut raw = ptr::null_mut();
    // SAFETY: SHGetKnownFolderPath returns a task-allocated NUL-terminated
    // string. Copy it before freeing, including the error return path.
    unsafe {
        let hr = SHGetKnownFolderPath(
            id,
            (KF_FLAG_NO_ALIAS | KF_FLAG_DONT_VERIFY) as u32,
            ptr::null_mut(),
            &mut raw,
        );
        if raw.is_null() {
            return Err(INVALID.into());
        }
        let answer = if hr < 0 {
            Err(INVALID.into())
        } else {
            let length = windows_sys::Win32::Globalization::lstrlenW(raw) as usize;
            Ok(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(raw, length),
            )))
        };
        CoTaskMemFree(raw.cast());
        answer
    }
}

// Do not let Windows normalize relative, short, trailing-dot or stream aliases
// into a different layout. A canonical extended drive path is valid.
fn disk(path: &Path) -> Result<&Path> {
    let text = path.to_str().ok_or(INVALID)?;
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let bytes = text.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic)
        || bytes.get(1..3) != Some(b":\\")
        || text[3..].split('\\').any(|part| {
            part.is_empty()
                || part.ends_with(['.', ' '])
                || part.contains([':', '/', '<', '>', '"', '|', '?', '*'])
                || part.chars().any(char::is_control)
        })
    {
        return Err(INVALID.into());
    }
    Ok(Path::new(text))
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn beneath(path: &Path, parent: &Path) -> bool {
    path.ancestors().any(|part| same(part, parent))
}

fn verified(path: &Path, directory: bool, access: u32) -> Result<File> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| INVALID)?;
    let meta = file.metadata().map_err(|_| INVALID)?;
    if meta.file_attributes() & UNSAFE_ATTRIBUTES != 0 || meta.is_dir() != directory {
        return Err(INVALID.into());
    }
    if !directory {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file retains its open handle and info is writable for this call.
        let success = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if success == 0 || info.nNumberOfLinks != 1 || !meta.is_file() {
            return Err(INVALID.into());
        }
    }
    Ok(file)
}

fn canonical(path: &Path) -> Result<PathBuf> {
    let actual = path.canonicalize().map_err(|_| INVALID)?;
    if !same(disk(&actual)?, disk(path)?) {
        return Err(INVALID.into());
    }
    Ok(actual)
}

// Pin ancestors without delete sharing while creating the two private
// components. Reject a junction even if it resolves to the same volume.
fn pin(path: &Path, is_directory: bool) -> Result<Vec<File>> {
    let mut chain: Vec<_> = path.ancestors().collect();
    let drive = chain.pop().ok_or(INVALID)?;
    let wide: Vec<_> = drive.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is a NUL-terminated drive root. Reject mapped network drives.
    const DRIVE_REMOTE: u32 = 4;
    if unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_REMOTE {
        return Err(INVALID.into());
    }
    let mut guards = Vec::with_capacity(chain.len());
    for entry in chain.into_iter().rev() {
        guards.push(verified(entry, is_directory || entry != path, 0)?);
    }
    canonical(path)?;
    Ok(guards)
}

fn create_directory(path: &Path, rules: &str) -> Result<()> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let descriptor: Vec<_> = rules.encode_utf16().chain([0]).collect();
    // SAFETY: both strings and the attributes live through CreateDirectoryW.
    // The converted descriptor is owned here and released exactly once.
    unsafe {
        let mut raw = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            SDDL_REVISION_1,
            &mut raw,
            ptr::null_mut(),
        ) == 0
        {
            return Err(INVALID.into());
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: raw,
            bInheritHandle: 0,
        };
        let success = CreateDirectoryW(wide.as_ptr(), &attrs);
        let error = io::Error::last_os_error();
        LocalFree(raw);
        if success == 0 && error.kind() != io::ErrorKind::AlreadyExists {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.file_attributes() & UNSAFE_ATTRIBUTES == 0 => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(INVALID.into()),
    }
}

fn validate_files(root: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        let file = root.join(name);
        if present(&file)? {
            verified(&file, false, 0)?;
        }
    }
    Ok(())
}

fn installed(local: &Path, programs: &Path, create: bool) -> Result<PathBuf> {
    let local = disk(local)?;
    if beneath(local, programs)
        || beneath(programs, local)
        || local
            .file_name()
            .is_none_or(|name| name.eq_ignore_ascii_case("NuvioFork"))
    {
        return Err(INVALID.into());
    }
    let mut guards = pin(local, true)?;
    let home = local.join("Kinno Windows");
    let data = home.join("Data");
    let instance = home.join("Data.instance");
    if create && !present(&home)? {
        create_directory(&home, PRIVATE)?;
    }
    guards.push(verified(
        &home,
        true,
        if create { FILE_ADD_SUBDIRECTORY } else { 0 },
    )?);
    canonical(&home)?;
    if present(&instance)? {
        guards.push(verified(
            &instance,
            true,
            if create { DIRECTORY_WRITE } else { 0 },
        )?);
        canonical(&instance)?;
        validate_files(&instance, &["owner.lock", "endpoint"])?;
    }
    if create && !present(&data)? {
        create_directory(&data, PRIVATE)?;
    }
    guards.push(verified(
        &data,
        true,
        if create { DIRECTORY_WRITE } else { 0 },
    )?);
    validate_files(&data, &["kinno.state"])?;
    canonical(&data)
}

fn resolve(
    exe: &Path,
    programs: &Path,
    local: impl FnOnce() -> Result<PathBuf>,
    create: bool,
) -> Result<PathBuf> {
    let programs = disk(programs)?;
    let exe = disk(exe)?;
    let _executable = pin(exe, false)?;
    let expected = programs.join(r"Kinno\Kinno.exe");
    if same(exe, &expected) {
        // In a case-sensitive Windows directory, differently cased names
        // can be two separate files. Require the very same resolved path.
        if exe != expected && canonical(exe)? != canonical(&expected)? {
            return Err(INVALID.into());
        }
        return installed(&local()?, programs, create);
    }
    // No portable fallback inside Program Files, and no portable app can
    // qualify as the installed callback owner.
    if !create || beneath(exe, programs) {
        return Err(INVALID.into());
    }
    let preview = super::preview_data(exe);
    if present(&preview)? {
        let _directory = verified(&preview, true, 0)?;
        canonical(&preview)?;
    }
    checked_root(&preview)
}

pub(super) fn default_root() -> Result<PathBuf> {
    resolve(
        &std::env::current_exe().map_err(|_| INVALID)?,
        &known(&FOLDERID_ProgramFilesX64)?,
        || known(&FOLDERID_LocalAppData),
        true,
    )
}

fn matches(
    exe: &Path,
    root: &Path,
    programs: &Path,
    local: impl FnOnce() -> Result<PathBuf>,
) -> bool {
    resolve(exe, programs, local, false)
        .is_ok_and(|expected| expected.as_os_str() == root.as_os_str())
}

pub(super) fn matches_default(exe: &Path, root: &Path) -> bool {
    known(&FOLDERID_ProgramFilesX64)
        .is_ok_and(|programs| matches(exe, root, &programs, || known(&FOLDERID_LocalAppData)))
}

#[cfg(test)]
mod tests;
