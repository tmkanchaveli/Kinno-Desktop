//! The bundled player uses the default multimedia render endpoint with WASAPI.
//! Identify it on the playback worker. Never expose its name or raw path.
use sha2::{Digest,Sha256};
use windows::Win32::{Media::Audio::{IMMDeviceEnumerator,MMDeviceEnumerator,eMultimedia,eRender},System::Com::{CoInitializeEx,CoUninitialize,CoCreateInstance,CoTaskMemFree,CLSCTX_INPROC_SERVER,COINIT_MULTITHREADED}};
pub(super) const BACKEND: &str = "wasapi";
struct Apartment;
impl Drop for Apartment{
    fn drop(&mut self){
        // SAFETY: created only after a successful initialization on this thread.
        unsafe{CoUninitialize()}
    }
}
pub(super) fn key()->Option<String>{
    // SAFETY: the worker keeps every interface local to the apartment. COM
    // allocates the ID. Hash its UTF-16 units before releasing the allocation.
    unsafe{
        CoInitializeEx(None,COINIT_MULTITHREADED).ok().ok()?;
        let _apt=Apartment;
        let devices:IMMDeviceEnumerator=CoCreateInstance(&MMDeviceEnumerator,None,CLSCTX_INPROC_SERVER).ok()?;
        let device=devices.GetDefaultAudioEndpoint(eRender,eMultimedia).ok()?;
        let id=device.GetId().ok()?;
        if id.is_null(){return None}
        let mut hash=Sha256::new();
        let raw=id.as_wide();
        let present=!raw.is_empty();
        for unit in raw{hash.update(unit.to_le_bytes())}
        CoTaskMemFree(Some(id.0.cast()));
        present.then(||format!("wasapi-{:x}",hash.finalize()))
    }
}