//! One local, fixed-size record. Never serialize exception addresses, panic
//! messages, paths, command lines or profile information. A missing clean-exit
//! flag is not evidence of a crash.
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE, SYSTEMTIME},
    Storage::FileSystem::{
        CREATE_NEW, CreateFileW, DeleteFileW, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_FLAG_WRITE_THROUGH, WriteFile,
    },
    System::{
        Diagnostics::Debug::{
            EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
        },
        SystemInformation::GetSystemTime,
    },
};

const MAGIC: [u8; 4] = *b"KCF1";
const SIZE: usize = 24;
struct State {
    incoming: Vec<u16>,
    version: [u16; 3],
    previous: PathBuf,
    shown: Option<String>,
    dismissed: AtomicBool,
}
static STATE: OnceLock<State> = OnceLock::new();

fn version_numbers(version: &str) -> [u16; 3] {
    let mut parts = version.trim_start_matches('v').split('.');
    std::array::from_fn(|_| parts.next().and_then(|s| s.parse().ok()).unwrap_or(0))
}

fn read(path: &Path) -> Option<String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() != SIZE as u64 {
        return None;
    }
    let mut record = [0u8; SIZE];
    file.read_exact(&mut record).ok()?;
    if record[..4] != MAGIC {
        return None;
    }
    let code = u32::from_le_bytes(record[4..8].try_into().ok()?);
    let [a, b, c, y, m, d, h, min] =
        std::array::from_fn(|i| u16::from_le_bytes([record[8 + i * 2], record[9 + i * 2]]));
    let date = time::Date::from_calendar_date(
        y.into(),
        time::Month::try_from(u8::try_from(m).ok()?).ok()?,
        u8::try_from(d).ok()?,
    )
    .ok()?;
    if y < 2020 || h > 23 || min > 59 {
        return None;
    }
    let reason = if code == 0 {
        "Application panic".into()
    } else {
        format!("Windows exception 0x{code:08X}")
    };
    Some(format!(
        "{reason} · Kinno {a}.{b}.{c} · {date} {h:02}:{min:02} UTC"
    ))
}

fn record(code: u32) {
    let Some(state) = STATE.get() else { return };
    let mut now = SYSTEMTIME::default();
    // SAFETY: stack storage for all output and a precomputed, process-lifetime
    // wide path. CREATE_NEW refuses to overwrite an existing link or file.
    unsafe {
        GetSystemTime(&mut now);
        let mut bytes = [0u8; SIZE];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..8].copy_from_slice(&code.to_le_bytes());
        let [a, b, c] = state.version;
        for (dest, word) in bytes[8..].chunks_exact_mut(2).zip([
            a,
            b,
            c,
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
        ]) {
            dest.copy_from_slice(&word.to_le_bytes());
        }
        let file = CreateFileW(
            state.incoming.as_ptr(),
            GENERIC_WRITE,
            0,
            ptr::null(),
            CREATE_NEW,
            FILE_FLAG_WRITE_THROUGH,
            ptr::null_mut(),
        );
        if file != INVALID_HANDLE_VALUE {
            let mut written = 0;
            let complete = WriteFile(
                file,
                bytes.as_ptr(),
                SIZE as u32,
                &mut written,
                ptr::null_mut(),
            ) != 0
                && written as usize == SIZE;
            CloseHandle(file);
            if !complete {
                // A short write must not block all future CREATE_NEW attempts.
                DeleteFileW(state.incoming.as_ptr());
            }
        }
    }
}

unsafe extern "system" fn exception(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows owns the exception data for this call only. Consume
    // the numeric exception code, never the pointer, context or stack.
    if let Some(details) = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) } {
        record(details.ExceptionCode as u32);
    }
    EXCEPTION_EXECUTE_HANDLER
}

pub struct CrashGuard;
impl Drop for CrashGuard {
    fn drop(&mut self) {
        // Only a panic escaping the primary run loop counts. A caught or
        // detached worker panic must not flag the next clean launch.
        if std::thread::panicking() {
            record(0)
        }
    }
}

/// Install once, only after the exclusive primary-instance claim.
#[must_use]
pub fn install(root: &Path, version: &str) -> CrashGuard {
    STATE.get_or_init(|| {
        let incoming = root.join("kinno.failure.new");
        let previous = root.join("kinno.failure");
        if read(&incoming).is_some() {
            let _ = fs::rename(&incoming, &previous);
        }
        State {
            version: version_numbers(version),
            incoming: incoming.as_os_str().encode_wide().chain([0]).collect(),
            shown: read(&previous),
            previous,
            dismissed: AtomicBool::new(false),
        }
    });
    // SAFETY: process-lifetime callback and state. No handler borrows App.
    unsafe {
        SetUnhandledExceptionFilter(Some(exception));
    }
    CrashGuard
}

pub fn report() -> Option<String> {
    let state = STATE.get()?;
    if state.dismissed.load(Ordering::Acquire) {
        None
    } else {
        state.shown.clone()
    }
}
pub fn dismiss() -> bool {
    let Some(state) = STATE.get() else {
        return false;
    };
    if report().is_none()
        || read(&state.previous) != state.shown
        || fs::remove_file(&state.previous).is_err()
    {
        return false;
    }
    state.dismissed.store(true, Ordering::Release);
    true
}
