//! Native engine 0.1.6, API 3, 64-bit desktop. See the static
//! @FieldOrder, byte-array extents and export inventory in PLAYBACK.md.
//! The Java binding is a read-only declaration reference at development time.
use super::{Profile, Result, Settings};
#[cfg(target_os = "macos")]
use libloading::os::unix::Library;
#[cfg(windows)]
use libloading::os::windows::Library;
use std::{
    ffi::{c_char, c_void},
    mem::{offset_of, size_of},
    ptr,
};

pub(super) const INVALID: &str = "The peer playback library is missing or incompatible.";
pub(super) const FAILED: &str = "The peer engine couldn't prepare this source.";
pub(super) type Handle = *mut c_void;
type Text = *const c_char;

#[repr(C)]
#[derive(Default)]
pub(super) struct Config {
    size: u32,
    pub data: Text,
    pub cache: Text,
    memory_capacity: u64,
    disk_capacity: u64,
    port: u16,
    reserved: u16,
    upload: u32,
    upload_limit: u64,
    inactivity_ms: u32,
    reserved1: u32,
    warm_timeout_ms: u32,
    reserved2: u32,
    tls_bundle: Text,
    profile: u32,
    reserved3: u32,
}
impl Config {
    pub fn configure(&mut self, settings: Settings) {
        self.memory_capacity = 64 << 20;
        self.disk_capacity = settings.cache.bytes();
        self.port = 0;
        // Native defaults allow upload. Always override before creation.
        self.upload = u32::from(settings.upload);
        self.upload_limit = 0;
        self.inactivity_ms = 0; // A paused player still owns the lease.
        self.warm_timeout_ms = 0;
        self.tls_bundle = ptr::null();
        self.profile = match settings.profile {
            Profile::Soft => 0,
            Profile::Balanced => 1,
            Profile::Fast => 2,
        };
    }

    /// Apply exactly the same overrides for an isolated transport. No native
    /// initializer or library is used. Neither directory pointer is exposed.
    pub(super) fn review_options(settings: Settings) -> serde_json::Value {
        let mut config = Self::default();
        config.configure(settings);
        serde_json::json!({"profile":config.profile,"upload":config.upload!=0,
            "memory":config.memory_capacity,"cache":config.disk_capacity})
    }
}

#[repr(C)]
pub(super) struct Torrent {
    size: u32,
    pub magnet: Text,
    pub source: u32,
    reserved: u32,
    bytes: *const u8,
    length: usize,
}

#[repr(C)]
pub(super) struct Prepare {
    size: u32,
    pub torrent: Text,
    pub index: i32,
    reserved: u32,
    pub hint: Text,
}

#[repr(C)]
pub(super) struct Event {
    size: u32,
    pub kind: u32,
    sequence: u64,
    pub request: u64,
    pub lost: u64,
    pub torrent: [u8; 65],
    message: [u8; 256],
    pub index: i32,
    reserved: u32,
    pub total: u64,
    pub id: [u8; 65],
    pub url: [u8; 512],
}

// Preserve native alignment for the unused counters without projecting them.
#[repr(C)]
pub(super) struct Aggregate {
    size: u32,
    active: [u32; 3],
    pub peers: u32,
    pub seeds: u32,
    pending: u32,
    reserved: u32,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    memory: [u64; 6],
    torrents: [u32; 2],
    capacity: u64,
    pub used: u64,
    pub protected: u64,
    disk: [u64; 2],
    over_budget: u8,
    reserved1: [u8; 7],
    activity: [u32; 19],
    events: [u64; 10],
}
#[repr(C)]
pub(super) struct Progress {
    size: u32,
    pub index: i32,
    pub total: u64,
    pub ready: u64,
    pub verified: u64,
    pub delivered: u64,
    pieces: [u32; 6],
    demand: [u64; 5],
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(
        size_of::<Config>() == 88
            && offset_of!(Config, upload) == 44
            && offset_of!(Config, profile) == 80
    );
    assert!(size_of::<Torrent>() == 40 && offset_of!(Torrent, source) == 16);
    assert!(size_of::<Prepare>() == 32 && offset_of!(Prepare, index) == 16);
    assert!(
        size_of::<Event>() == 960
            && offset_of!(Event, index) == 356
            && offset_of!(Event, url) == 441
    );
    assert!(
        size_of::<Aggregate>() == 328
            && offset_of!(Aggregate, peers) == 16
            && offset_of!(Aggregate, used) == 128
            && offset_of!(Aggregate, events) == 248
    );
    assert!(size_of::<Progress>() == 104 && offset_of!(Progress, delivered) == 32);
};

macro_rules! record {
    ($($t:ty),+) => {$(
        impl $t {
            // SAFETY: all fields are integers, byte arrays or nullable raw pointers.
            // The sized initializer writes at most the supplied storage. These
            // function pointers are resolved only from the pinned DLL.
            pub(super) fn init(f:unsafe extern "C" fn(*mut Self,u32))->Result<Self>{
                let mut value:Self=unsafe{std::mem::zeroed()};
                let size=size_of::<Self>() as u32;
                unsafe{f(&mut value,size)}
                if value.size!=size{return Err(INVALID.into())}
                Ok(value)
            }
        }
    )+}
}
record!(Config, Torrent, Prepare, Event, Aggregate, Progress);

macro_rules! bind {
    ($($name:ident($($arg:ty),*) -> $ret:ty),* $(,)?) => {
        pub(super) struct Api {
            $(pub $name:unsafe extern "C" fn($($arg),*) -> $ret,)*
            _library:Library
        }
        impl Api {
            // SAFETY: caller has verified the platform image.
            pub(super) unsafe fn bind(library:Library)->Result<Self>{
                Ok(Self{
                    $($name:unsafe{*library.get(concat!("nuvio_engine_",stringify!($name),"\0").as_bytes()).map_err(|_|INVALID)?},)*
                    _library:library,
                })
            }
        }
    }
}
bind! {
    api_version()->u32,
    config_init_sized(*mut Config,u32)->(),
    torrent_request_init_sized(*mut Torrent,u32)->(),
    event_init_sized(*mut Event,u32)->(),
    stream_request_init_sized(*mut Prepare,u32)->(),
    stats_init_sized(*mut Aggregate,u32)->(),
    stream_stats_init_sized(*mut Progress,u32)->(),
    create(*const Config,*mut Handle)->i32,
    destroy(Handle)->(),
    add_torrent(Handle,*const Torrent,*mut u64)->i32,
    prepare_stream(Handle,*const Prepare,*mut u64)->i32,
    stop_stream(Handle,Text,*mut u64)->i32,
    poll_event(Handle,*mut Event)->i32,
    get_stats(Handle,*mut Aggregate)->i32,
    get_stream_stats(Handle,Text,*mut Progress)->i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn override_upload_default_and_capacities() {
        // SAFETY: Config consists only of raw pointers and integer fields.
        let mut cfg: Config = unsafe { std::mem::zeroed() };
        cfg.upload = 1;
        cfg.configure(Settings::default());
        assert_eq!(
            (cfg.port, cfg.upload, cfg.disk_capacity, cfg.profile),
            (0, 0, 2 << 30, 1)
        );
        cfg.configure(Settings {
            upload: true,
            profile: Profile::Fast,
            cache: super::super::Cache::None,
            ..Default::default()
        });
        assert_eq!(
            (cfg.port, cfg.upload, cfg.disk_capacity, cfg.profile),
            (0, 1, 0, 2)
        );
        assert_eq!(cfg.memory_capacity, 64 << 20);
    }
    #[test]
    fn bad_sized_init_fails_closed() {
        unsafe extern "C" fn no_write(_: *mut Config, _: u32) {}
        assert!(Config::init(no_write).is_err());
    }
}
