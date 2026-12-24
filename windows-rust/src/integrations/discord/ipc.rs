use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr, thread,
};
use windows_sys::Win32::{
    Storage::FileSystem::SECURITY_ANONYMOUS,
    System::Pipes::{PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState},
};

const MAX_FRAME: usize = 64 * 1024;
const STEP: Duration = Duration::from_millis(5);
pub(super) const CLEAR_TIMEOUT: Duration = Duration::from_millis(200);
const RESPONSE_TIMEOUT: Duration = Duration::from_millis(550);

pub(super) enum Destination {
    Desktop,
    Fixture(String),
    Blocked,
}
impl Destination {
    pub(super) fn new(suffix: Option<&str>) -> Self {
        if cfg!(test) || net::isolated() {
            return match suffix {
                Some(s) if valid_suffix(s) => {
                    Self::Fixture(format!(r"\\.\pipe\KinnoReviewDiscord-{s}"))
                }
                _ => Self::Blocked,
            };
        }
        if suffix.is_some() {
            Self::Blocked
        } else {
            Self::Desktop
        }
    }
    pub(super) fn path(&self, number: u8) -> Option<String> {
        match self {
            Self::Desktop if number <= 9 && !cfg!(test) && !net::isolated() => {
                Some(format!(r"\\.\pipe\discord-ipc-{number}"))
            }
            Self::Fixture(name) if number == 0 && (cfg!(test) || net::isolated()) => {
                Some(name.clone())
            }
            _ => None,
        }
    }
}
fn valid_suffix(raw: &str) -> bool {
    raw.len() == 32
        && raw
            .bytes()
            .all(|v| v.is_ascii_digit() || matches!(v, b'a'..=b'f'))
}

struct Deadline<'a> {
    until: Instant,
    cancelled: &'a dyn Fn() -> bool,
}
impl<'a> Deadline<'a> {
    fn new(timeout: Duration, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            until: Instant::now() + timeout,
            cancelled,
        }
    }
    fn check(&self) -> Option<()> {
        (Instant::now() < self.until && !(self.cancelled)()).then_some(())
    }
}

pub(super) struct Pipe {
    file: File,
    sent: bool,
    outstanding: Option<String>,
}
impl Pipe {
    pub(super) fn connect(
        target: &Destination,
        id: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let limit = Deadline::new(RESPONSE_TIMEOUT, cancelled);
        let mut file = None;
        for i in 0..10 {
            limit.check()?;
            let path = target.path(i)?;
            if let Ok(handle) = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_ANONYMOUS)
                .open(path)
            {
                file = Some(handle);
                break;
            }
        }
        let mut pipe = Self::from_file(file?)?;
        let payload = serde_json::to_vec(&json!({"v":1,"client_id":id})).ok()?;
        pipe.write_frame(&limit, 0, &payload)?;
        let reply = pipe.reply(&limit)?;
        (reply["evt"] == "READY").then_some(pipe)
    }

    // PIPE_NOWAIT is deliberate. The worker never issues a synchronous
    // blocking read or write and owns this file exclusively until close.
    pub(super) fn from_file(file: File) -> Option<Self> {
        // SAFETY: this handle is live for the entire call. Only the mode
        // input is provided, with both optional settings intentionally null.
        let ok = unsafe {
            SetNamedPipeHandleState(file.as_raw_handle(), &PIPE_NOWAIT, ptr::null(), ptr::null())
        };
        (ok != 0).then_some(Self {
            file,
            sent: false,
            outstanding: None,
        })
    }
    fn available(&self) -> Option<usize> {
        let mut count = 0u32;
        // SAFETY: no byte buffer is supplied. The OS writes the current
        // available count into one u32 while the worker owns the live handle.
        let ok = unsafe {
            PeekNamedPipe(
                self.file.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut count,
                ptr::null_mut(),
            )
        };
        (ok != 0).then_some(count as usize)
    }
    fn read_exact(&mut self, limit: &Deadline<'_>, mut out: &mut [u8]) -> Option<()> {
        while !out.is_empty() {
            limit.check()?;
            let count = self.available()?.min(out.len());
            if count == 0 {
                thread::sleep(STEP);
                continue;
            }
            let read = self.file.read(&mut out[..count]).ok()?;
            if read == 0 {
                return None;
            }
            out = &mut out[read..]
        }
        Some(())
    }
    fn frame(&mut self, limit: &Deadline<'_>) -> Option<(u32, Vec<u8>)> {
        let mut header = [0; 8];
        self.read_exact(limit, &mut header)?;
        let opcode = u32::from_le_bytes(header[..4].try_into().ok()?);
        let length = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        if length > MAX_FRAME {
            return None;
        }
        let mut body = vec![0; length];
        self.read_exact(limit, &mut body)?;
        Some((opcode, body))
    }
    fn write_frame(&mut self, limit: &Deadline<'_>, opcode: u32, payload: &[u8]) -> Option<()> {
        if payload.len() > MAX_FRAME {
            return None;
        }
        let mut bytes = Vec::with_capacity(8 + payload.len());
        bytes.extend_from_slice(&opcode.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(payload);
        let mut offset = 0;
        while offset < bytes.len() {
            limit.check()?;
            let n = self.file.write(&bytes[offset..]).ok()?;
            if n == 0 {
                thread::sleep(STEP)
            }
            offset += n;
        }
        Some(())
    }

    fn reply(&mut self, limit: &Deadline<'_>) -> Option<Value> {
        for _ in 0..8 {
            let (opcode, body) = self.frame(limit)?;
            match opcode {
                1 => return serde_json::from_slice(&body).ok(),
                3 => self.write_frame(limit, 4, &body)?,
                _ => return None,
            }
        }
        None
    }
    pub(super) fn poll(&mut self, cancelled: &dyn Fn() -> bool) -> Option<()> {
        if self.available()? == 0 {
            return Some(());
        }
        let limit = Deadline::new(RESPONSE_TIMEOUT, cancelled);
        let (op, body) = self.frame(&limit)?;
        if op != 3 {
            return None;
        }
        self.write_frame(&limit, 4, &body)
    }

    fn activity(&mut self, snapshot: Option<&Snapshot>, limit: &Deadline<'_>) -> Option<()> {
        let nonce = nonce()?;
        let bytes = serde_json::to_vec(&json!({
            "cmd":"SET_ACTIVITY","nonce":nonce,
            "args":{"pid":std::process::id(),"activity":snapshot}
        }))
        .ok()?;
        self.write_frame(limit, 1, &bytes)?;
        if snapshot.is_some() {
            self.sent = true;
            self.outstanding = Some(nonce.clone());
        }
        let mut response = self.reply(limit)?;
        // Revocation can interrupt the previous read after its request has
        // already reached the server. Drain only that known stale response
        // and keep the original clear deadline.
        if snapshot.is_none()
            && response["cmd"] == "SET_ACTIVITY"
            && self
                .outstanding
                .as_ref()
                .is_some_and(|prior| response["nonce"] == *prior)
        {
            response = self.reply(limit)?;
        }
        if response["cmd"] != "SET_ACTIVITY"
            || !response["evt"].is_null()
            || response["nonce"] != nonce
        {
            return None;
        }
        self.outstanding = None;
        Some(())
    }
    pub(super) fn send(&mut self, snapshot: &Snapshot, cancelled: &dyn Fn() -> bool) -> Option<()> {
        self.activity(Some(snapshot), &Deadline::new(RESPONSE_TIMEOUT, cancelled))
    }
    pub(super) fn clear(&mut self) {
        if self.sent {
            let _ = self.activity(None, &Deadline::new(CLEAR_TIMEOUT, &|| false));
            self.sent = false;
        }
    }
}
fn nonce() -> Option<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}
#[cfg(test)]
mod contract;
