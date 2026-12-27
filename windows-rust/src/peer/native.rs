//! All native calls, including teardown, run on the same owner thread.
use super::{
    Candidate, Result, Settings, Stats,
    abi::{Aggregate, Api, Config, Event, FAILED, Handle, INVALID, Prepare, Progress, Torrent},
    cache::Lease,
    session::{Engine, Notice},
};
#[cfg(target_os = "macos")]
use libloading::os::unix::Library;
#[cfg(windows)]
use libloading::os::windows::Library;
#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, c_char},
    path::Path,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
#[cfg(windows)]
use std::{fs::{File, OpenOptions}, os::windows::fs::{MetadataExt, OpenOptionsExt}, path::PathBuf};
#[cfg(windows)]
use super::cache::pin_local;
#[cfg(windows)]
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    },
    System::LibraryLoader::{GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

#[cfg(windows)]
const DLL: &str = "nuvio_engine.dll";
#[cfg(windows)]
const SIZE: u64 = 11_726_336;
#[cfg(windows)]
const SHA: &str = "84a149c16bea5ac376a7468c61c7bb2d5f3d8fc8e1b74a7980af2edd8f426743";
static ACTIVE: AtomicBool = AtomicBool::new(false);
pub(super) struct Claim;
impl Claim {
    pub(super) fn acquire() -> Result<Self> {
        ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Wait for the previous peer stream to close.")?;
        Ok(Self)
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release)
    }
}

#[cfg(windows)]
struct Image {
    path: PathBuf,
    _file: File,
    _pins: Vec<File>,
}
#[cfg(windows)]
impl Image {
    fn adjacent() -> Result<Self> {
        let exe = std::env::current_exe().map_err(|_| INVALID)?;
        Self::verify(exe.parent().ok_or(INVALID)?)
    }

    fn verify(root: &Path) -> Result<Self> {
        if !cfg!(target_arch = "x86_64") {
            return Err(INVALID.into());
        }
        let pins = pin_local(root).map_err(|_| INVALID)?;
        let path = root.join(DLL);
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .map_err(|_| INVALID)?;
        let meta = file.metadata().map_err(|_| INVALID)?;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() != SIZE
        {
            return Err(INVALID.into());
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).map_err(|_| INVALID)?;
        if format!("{:x}", hash.finalize()) != SHA {
            return Err(INVALID.into());
        }
        Ok(Self {
            path,
            _file: file,
            _pins: pins,
        })
    }

    fn load(self) -> Result<Api> {
        let name: Vec<_> = DLL.encode_utf16().chain([0]).collect();
        // SAFETY: The supplied module name is NUL-terminated. Do not adopt
        // a module mapped by another consumer, even one of the same name.
        if !unsafe { GetModuleHandleW(name.as_ptr()) }.is_null() {
            return Err(INVALID.into());
        }
        // SAFETY: absolute locked path to a hash-pinned AMD64 image with
        // system-only imports. No PATH, current directory or sibling search.
        let library = unsafe { Library::load_with_flags(&self.path, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|_| INVALID)?;
        // SAFETY: the pinned export table is the sole authority for Api.
        let api = unsafe { Api::bind(library)? };
        if unsafe { (api.api_version)() } != 3 {
            return Err(INVALID.into());
        }
        Ok(api)
    }
}

#[cfg(target_os = "macos")]
struct Image(crate::macos::libraries::Image);
#[cfg(target_os = "macos")]
impl Image {
    fn adjacent() -> Result<Self> {
        crate::macos::libraries::Image::verified("libnuvio_engine.dylib").map(Self)
    }
    fn load(self) -> Result<Api> {
        let library: Library = self.0.load()?;
        // SAFETY: the bundle preflight verifies the universal API 3 image.
        let api = unsafe { Api::bind(library)? };
        if unsafe { (api.api_version)() } != 3 { return Err(INVALID.into()) }
        Ok(api)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn check_abi() -> Result<()> {
    // Bind every symbol and read the version, without creating a network session.
    Image::adjacent()?.load().map(drop)
}

/// Optional diagnostic on a worker. No loader, engine, app data or network.
pub fn verify_installation() -> Result<()> {
    Image::adjacent().map(drop)
}

pub(super) struct Native {
    api: Api,
    handle: Handle,
    magnet: CString,
    hash: CString,
    hint: Option<CString>,
    index: i32,
    _paths: [CString; 2],
    _lease: Lease,
    _claim: Claim,
}

fn text(raw: &str) -> Result<CString> {
    CString::new(raw).map_err(|_| FAILED.into())
}
fn bounded(raw: &[u8]) -> Result<String> {
    let end = raw.iter().position(|b| *b == 0).ok_or(FAILED)?;
    std::str::from_utf8(&raw[..end])
        .map(str::to_owned)
        .map_err(|_| FAILED.into())
}
fn status(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(FAILED.into())
    }
}
fn maybe(s: &Option<CString>) -> *const c_char {
    s.as_ref().map_or(ptr::null(), |s| s.as_ptr())
}

impl Native {
    pub fn open(
        source: &Candidate,
        settings: Settings,
        root: &Path,
        scope: crate::peer::Scope,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let claim = Claim::acquire()?;
        let image = Image::adjacent()?;
        check()?;
        let api = image.load()?;
        let mut config = Config::init(api.config_init_sized)?;
        // Fail before data-directory creation or starting network activity.
        Torrent::init(api.torrent_request_init_sized)?;
        Prepare::init(api.stream_request_init_sized)?;
        Event::init(api.event_init_sized)?;
        Aggregate::init(api.stats_init_sized)?;
        Progress::init(api.stream_stats_init_sized)?;
        check()?;
        let lease = Lease::open_for(root, scope, check)?;
        let paths = [
            text(lease.state.to_str().ok_or(FAILED)?)?,
            text(lease.cache.to_str().ok_or(FAILED)?)?,
        ];
        config.data = paths[0].as_ptr();
        config.cache = paths[1].as_ptr();
        config.configure(settings);
        let magnet = text(&source.magnet())?;
        let hash = text(&source.hash)?;
        let hint = source.name.as_deref().map(text).transpose()?;
        let mut handle = ptr::null_mut();
        check()?;
        if crate::net::isolated() || !settings.enabled {
            return Err(FAILED.into());
        }
        // SAFETY: sized config and owned path buffers outlive the call. Native
        // returns a unique handle on success, destroyed by this thread only.
        status(unsafe { (api.create)(&config, &mut handle) })?;
        if handle.is_null() {
            return Err(FAILED.into());
        }
        Ok(Self {
            api,
            handle,
            magnet,
            hash,
            hint,
            index: source.index.unwrap_or(-1),
            _paths: paths,
            _lease: lease,
            _claim: claim,
        })
    }
}

impl Engine for Native {
    fn add(&self) -> Result<u64> {
        let mut request = Torrent::init(self.api.torrent_request_init_sized)?;
        request.magnet = self.magnet.as_ptr();
        request.source = 0;
        let mut tag = 0;
        // SAFETY: handle and canonical magnet remain alive through destroy.
        status(unsafe { (self.api.add_torrent)(self.handle, &request, &mut tag) })?;
        Ok(tag)
    }
    fn prepare(&self) -> Result<u64> {
        let mut request = Prepare::init(self.api.stream_request_init_sized)?;
        request.torrent = self.hash.as_ptr();
        request.hint = maybe(&self.hint);
        request.index = self.index;
        let mut tag = 0;
        // SAFETY: sized request, with owned stable strings and writable tag.
        status(unsafe { (self.api.prepare_stream)(self.handle, &request, &mut tag) })?;
        Ok(tag)
    }
    fn event(&self) -> Result<Option<Notice>> {
        let mut e = Event::init(self.api.event_init_sized)?;
        // SAFETY: output is a writable, sized event record. Decode strings
        // within the declared arrays only. Never copy native error messages.
        let code = unsafe { (self.api.poll_event)(self.handle, &mut e) };
        if code == 7 {
            return Ok(None);
        }
        status(code)?;
        if e.lost != 0 {
            return Err(FAILED.into());
        }
        Ok(Some(Notice {
            kind: e.kind,
            request: e.request,
            torrent: bounded(&e.torrent)?,
            index: e.index,
            total: e.total,
            id: bounded(&e.id)?,
            url: bounded(&e.url)?,
        }))
    }
    fn sample(&self, id: &str, index: i32, total: u64) -> Result<Stats> {
        let mut engine = Aggregate::init(self.api.stats_init_sized)?;
        let mut stream = Progress::init(self.api.stream_stats_init_sized)?;
        let id = text(id)?;
        // SAFETY: both output buffers were initialized for exactly their
        // declared sizes. The NUL-terminated identifier covers the call.
        unsafe {
            status((self.api.get_stats)(self.handle, &mut engine))?;
            status((self.api.get_stream_stats)(
                self.handle,
                id.as_ptr(),
                &mut stream,
            ))?;
        }
        if stream.index != index
            || stream.total != total
            || stream.ready > total
            || stream.verified > total
        {
            return Err(FAILED.into());
        }
        Ok(Stats {
            peers: engine.peers,
            seeds: engine.seeds,
            downloaded: engine.downloaded,
            uploaded: engine.uploaded,
            download_rate: engine.download_rate,
            upload_rate: engine.upload_rate,
            ready: stream.ready,
            verified: stream.verified,
            delivered: stream.delivered,
            total,
            cache_used: engine.used,
            cache_protected: engine.protected,
            stopped: false,
        })
    }
    fn stop(&self, id: &str) -> Result<u64> {
        let id = text(id)?;
        let mut tag = 0;
        // SAFETY: identifier and writable tag live for the synchronous call.
        status(unsafe { (self.api.stop_stream)(self.handle, id.as_ptr(), &mut tag) })?;
        Ok(tag)
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: unique non-null handle. The claim, lease, path buffers and
        // library all remain live until this call has returned.
        unsafe { (self.api.destroy)(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_native_owner() {
        let first = Claim::acquire().unwrap();
        assert!(Claim::acquire().is_err());
        drop(first);
        assert!(Claim::acquire().is_ok());
    }
    #[test]
    fn reject_unterminated_or_non_utf8_native_text() {
        assert!(bounded(&[b'x'; 65]).is_err());
        assert!(bounded(&[255, 0]).is_err());
        assert_eq!(bounded(b"ok\0unused").unwrap(), "ok");
        assert!(text("x\0y").is_err());
    }
    #[test]
    #[cfg(windows)]
    fn absent_truncated_and_wrong_digest_rejected_without_loading() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert!(Image::verify(root).is_err());
        let path = root.join(DLL);
        File::create(&path).unwrap();
        assert!(Image::verify(root).is_err());
        File::create(&path).unwrap().set_len(SIZE).unwrap();
        assert!(Image::verify(root).is_err());
    }
}
