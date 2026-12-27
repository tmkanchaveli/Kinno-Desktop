//! The desktop v1 callback protocol. The capability is ephemeral, stays local
//! and is removed before the exclusive file lock is released.
use std::{
    fs::{self, File, OpenOptions}, io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener,TcpStream},
    path::{Path,PathBuf},
    sync::{atomic::{AtomicBool,Ordering},mpsc::{self,Receiver,SyncSender},Arc,OnceLock},
    thread::{self,JoinHandle}, time::{Duration, Instant}
};
#[cfg(windows)]
use base64::{Engine as _,engine::general_purpose::URL_SAFE_NO_PAD};
use subtle::ConstantTimeEq;
#[cfg(windows)]
use std::{os::windows::{ffi::OsStrExt,fs::MetadataExt},ptr};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::LocalFree,Security::{Authorization::*, Cryptography::*,*},Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT};
const WINDOW:Duration=Duration::from_secs(1);
const WAIT:Duration=Duration::from_secs(5);
const BUSY:&str="Kinno couldn't reach the other window. Close it before opening this profile again.";
const PRIVATE:&str="Choose a private, writable local preview folder.";
mod frame;
use frame::Frame;
mod route;
pub use route::{route, Route};
#[cfg(target_os = "macos")]
use crate::macos::{private, disk_path};
#[cfg(target_os = "macos")]
pub use crate::macos::nonce;
#[cfg(windows)]
fn private(path:&Path,dir:bool)->io::Result<()>{
    let file=fs::symlink_metadata(path)?;
    if file.is_dir()!=dir||file.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0{
        return Err(io::ErrorKind::PermissionDenied.into())
    }
    let path=path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let rules=if dir{"D:P(A;OICI;FA;;;OW)"}else{"D:P(A;;FA;;;OW)"};
    let sddl=rules.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: the converted descriptor is allocated by Windows, used synchronously
    // with these null-terminated buffers and released exactly once with LocalFree.
    unsafe{
        let mut desc=ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(),SDDL_REVISION_1,&mut desc,ptr::null_mut())==0{return Err(io::Error::last_os_error())}
        let ok=SetFileSecurityW(path.as_ptr(),DACL_SECURITY_INFORMATION|PROTECTED_DACL_SECURITY_INFORMATION,desc);
        let e=io::Error::last_os_error();
        LocalFree(desc);
        if ok==0{return Err(e)}
    }
    Ok(())
}
#[cfg(windows)]
pub fn nonce()->io::Result<String>{
    let mut raw=[0u8;32];
    // SAFETY: fixed writable buffer, system RNG, no algorithm handle.
    if unsafe{BCryptGenRandom(ptr::null_mut(),raw.as_mut_ptr(),raw.len() as u32,BCRYPT_USE_SYSTEM_PREFERRED_RNG)}<0{return Err(io::ErrorKind::Other.into())}
    Ok(URL_SAFE_NO_PAD.encode(raw))
}
pub fn normalize(input:&str)->Option<&str>{
    if input.chars().any(char::is_control){return None}
    let raw=input.trim();
    if raw.encode_utf16().count()>8192||raw.chars().any(|c|c.is_whitespace()||c.is_control()||"\\<>\"{}|^`".contains(c)){return None}
    let (_,tail)=raw.split_once("://")?;
    let authority=tail.split(['/', '?','#']).next()?;
    if authority.is_empty()||authority.contains(['@','%'])||authority.ends_with(':'){return None}
    for (i,b) in raw.bytes().enumerate(){
        if b==b'%'&&!raw.as_bytes().get(i+1..i+3).is_some_and(|b|b.iter().all(u8::is_ascii_hexdigit)){return None}
    }
    let url=url::Url::parse(raw).ok()?;
    let host=url.host_str()?;
    if !matches!(url.scheme(),"nuviofork"|"nuvio"|"stremio")||host.is_empty()||url.password().is_some()||!url.username().is_empty(){return None}
    if url.scheme()=="nuviofork"&&host.eq_ignore_ascii_case("auth")&&
        (url.port().is_some()||tail[authority.len()..].split(['?','#']).next()!=Some("/anilist")){return None}
    Some(raw)
}
fn valid(urls:&[String])->bool{urls.len()<=8&&urls.iter().all(|s|normalize(s)==Some(s.as_str()))}
/// The legacy message stays byte-compatible with Java. An explicit
/// local file launch is a different frame. A URL can never mean a file.
#[derive(PartialEq)]
pub enum Activation{Links(Vec<String>),Media(PathBuf)}
impl std::fmt::Debug for Activation {
    fn fmt(&self, f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        match self {
            Self::Links(batch)=>f.debug_struct("Links").field("count",&batch.len()).finish(),
            Self::Media(_)=>f.write_str("Local media"),
        }
    }
}
#[cfg(windows)]
fn disk_path(path:&Path)->bool{
    use std::path::{Component,Prefix};
    let mut parts=path.components();
    let Some(Component::Prefix(prefix))=parts.next()else{return false};
    matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))
        &&parts.next()==Some(Component::RootDir)
        &&path.file_name().is_some()
        &&parts.all(|c|matches!(c,Component::Normal(n) if n.to_str().is_some_and(|s|!s.contains(':')&&!s.chars().any(char::is_control))))
}
impl Activation{
    pub fn new(urls:Vec<String>,file:Option<&Path>)->Result<Self,String>{
        if let Some(path)=file{
            let error="Choose one local video to open in Kinno.";
            let absolute=std::path::absolute(path).map_err(|_|error)?;
            if !urls.is_empty()||!disk_path(&absolute){return Err(error.into())}
            let canonical=absolute.canonicalize().map_err(|_|error)?;
            if !disk_path(&canonical)||!canonical.is_file()||canonical.to_str().is_none_or(|v|v.encode_utf16().count()>8192){return Err(error.into())}
            Ok(Self::Media(canonical))
        }else if valid(&urls){Ok(Self::Links(urls))}
        else{Err("This Kinno link is invalid.".into())}
    }
}
pub enum Claim{Primary(Owner),Forwarded}
pub struct Owner{
    wake:Arc<OnceLock<eframe::egui::Context>>,
    _lock:File,endpoint:PathBuf,rx:Receiver<Activation>,alive:Arc<AtomicBool>,join:Option<JoinHandle<()>>,addr:SocketAddr,
}
impl Owner{
    pub fn acquire(root:&Path,urls:Vec<String>)->Result<Claim,String>{
        Self::with_media(root,urls,None)
    }
    pub fn with_media(root:&Path,urls:Vec<String>,file:Option<&Path>)->Result<Claim,String>{
        let request=Activation::new(urls,file)?;
        let mut name=root.file_name().ok_or(PRIVATE)?.to_os_string();
        name.push(".instance");
        let dir=root.with_file_name(name);
        fs::create_dir_all(&dir).map_err(|_|PRIVATE)?;
        private(&dir,true).map_err(|_|PRIVATE)?;
        let path=dir.join("owner.lock");
        if path.try_exists().map_err(|_|PRIVATE)?{private(&path,false).map_err(|_|PRIVATE)?}
        let mut open=OpenOptions::new();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY|libc::O_NONBLOCK);
        }
        let file=open.write(true).create(true).truncate(false).open(&path).map_err(|_|PRIVATE)?;
        private(&path,false).map_err(|_|PRIVATE)?;
        let endpoint=dir.join("endpoint");
        let deadline=Instant::now()+WAIT;
        loop{
            match file.try_lock(){
                Ok(())=>break,
                Err(std::fs::TryLockError::WouldBlock)=>{
                    if forward(&endpoint,&request,deadline).unwrap_or(false){return Ok(Claim::Forwarded)}
                    let remaining=deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero(){return Err(BUSY.into())}
                    thread::sleep(remaining.min(Duration::from_millis(50)));
                }
                Err(_)=>return Err(PRIVATE.into())
            }
        }
        let secret=nonce().map_err(|_|PRIVATE)?;
        let server=TcpListener::bind((Ipv4Addr::LOCALHOST,0)).map_err(|_|BUSY)?;
        let addr=server.local_addr().map_err(|_|BUSY)?;
        let temp=dir.join(format!("endpoint-{}.tmp",std::process::id()));
        let mut output=File::create_new(&temp).map_err(|_|PRIVATE)?;
        let prepare=||->io::Result<()>{
            private(&temp,false)?;
            write!(output,"1\n{}\n{}\n",addr.port(),secret)?;
            output.sync_all()?;
            drop(output);
            crate::storage::replace(&temp,&endpoint).map_err(io::Error::other)
        };
        if prepare().is_err(){let _=fs::remove_file(temp);return Err(PRIVATE.into())}
        let (tx,rx)=mpsc::sync_channel(32);
        if !matches!(&request,Activation::Links(batch) if batch.is_empty()){tx.try_send(request).map_err(|_|BUSY)?}
        let alive=Arc::new(AtomicBool::new(true));
        let wake=Arc::new(OnceLock::<eframe::egui::Context>::new());
        let signal=wake.clone();
        let flag=alive.clone();
        let join=thread::Builder::new().name("Kinno links".into()).spawn(move||{
            for client in server.incoming(){
                if !flag.load(Ordering::Acquire){break}
                let Ok(client)=client else{break};
                let mut frame=Frame::new(&client,Instant::now()+WINDOW);
                let accepted=receive(&mut frame,&secret,&tx,&flag).unwrap_or(false);
                let _=frame.write_all(&[accepted as u8]);
                if !flag.load(Ordering::Acquire){break}
                if accepted&&let Some(ctx)=signal.get(){ctx.request_repaint()}
            }
        }).map_err(|_|{let _=fs::remove_file(&endpoint);BUSY})?;
        Ok(Claim::Primary(Owner{wake,_lock:file,endpoint,rx,alive,join:Some(join),addr}))
    }
    pub fn set_receiver(&self,ctx:&eframe::egui::Context){let _=self.wake.set(ctx.clone());}
    pub fn messages(&self)->impl Iterator<Item=Activation>+'_ {self.rx.try_iter()}
}
impl Drop for Owner{
    fn drop(&mut self){
        self.alive.store(false,Ordering::Release);
        let _=TcpStream::connect_timeout(&self.addr,WINDOW);
        if let Some(j)=self.join.take(){let _=j.join();}
        let _=fs::remove_file(&self.endpoint);
    }
}
fn read<const N:usize>(s:&mut impl Read)->io::Result<[u8;N]>{
    let mut data=[0;N];s.read_exact(&mut data)?;Ok(data)
}
// Java DataInput/OutputStream use a byte length followed by modified UTF-8
// encoded in UTF-16 code units. Controls are illegal callback characters.
fn write_utf(s:&mut impl Write,text:&str)->io::Result<()>{
    let mut bytes=Vec::new();
    for c in text.encode_utf16(){
        if (1..128).contains(&c){bytes.push(c as u8)}
        else if c<=0x7ff{bytes.extend([0xc0|(c>>6) as u8,0x80|(c&63) as u8])}
        else{bytes.extend([0xe0|(c>>12) as u8,0x80|((c>>6)&63) as u8,0x80|(c&63) as u8])}
    }
    let len=u16::try_from(bytes.len()).map_err(|_|io::ErrorKind::InvalidData)?;
    s.write_all(&len.to_be_bytes())?;s.write_all(&bytes)
}
fn read_utf(s:&mut impl Read,bound:usize)->io::Result<String>{
    let len=u16::from_be_bytes(read(s)?) as usize;
    let invalid=io::ErrorKind::InvalidData;
    if len>bound*3{return Err(invalid.into())}
    let mut raw=vec![0;len];s.read_exact(&mut raw)?;
    let mut iter=raw.iter().copied();let mut units=Vec::with_capacity(len);
    while let Some(first)=iter.next(){
        let mut cont=||iter.next().filter(|n|n&0xc0==0x80).map(|n|(n&0x3f)as u16).ok_or(invalid);
        let c=match first{
            1..=127=>first as u16,
            0xc2..=0xdf=>((first&31)as u16)<<6|cont()?,
            0xe0..=0xef=>{let c=((first&15)as u16)<<12|cont()?<<6|cont()?;if c<0x800{return Err(invalid.into())}c}
            _=>return Err(invalid.into())
        };units.push(c)
    }
    if units.len()>bound{return Err(invalid.into())}
    String::from_utf16(&units).map_err(|_|invalid.into())
}
fn receive(s:&mut Frame<'_>,secret:&str,tx:&SyncSender<Activation>,alive:&AtomicBool)->io::Result<bool>{
    let kind=u32::from_be_bytes(read(s)?);
    if !matches!(kind,1|2){return Ok(false)}
    let given=read_utf(s,43)?;
    if !bool::from(given.as_bytes().ct_eq(secret.as_bytes())){return Ok(false)}
    let request=if kind==2{
        let path=PathBuf::from(read_utf(s,8192)?);
        // Never perform file IO on the receiver thread. Recheck at point of use.
        if !disk_path(&path){return Ok(false)}
        Activation::Media(path)
    }else{
        let count=u32::from_be_bytes(read(s)?);
        if count>8{return Ok(false)}
        let urls=(0..count).map(|_|read_utf(s,8192)).collect::<io::Result<Vec<_>>>()?;
        if !valid(&urls){return Ok(false)}
        Activation::Links(urls)
    };
    s.remaining()?;
    Ok(alive.load(Ordering::Acquire)&&tx.try_send(request).is_ok())
}
fn forward(endpoint:&Path,command:&Activation,deadline:Instant)->io::Result<bool>{
    let meta=fs::symlink_metadata(endpoint)?;
    if crate::storage::linked(&meta)||!meta.is_file()||meta.len()>512{return Ok(false)}
    let data=fs::read_to_string(endpoint)?;
    let parts=data.lines().collect::<Vec<_>>();
    let ["1",port,secret]=parts.as_slice() else{return Ok(false)};
    let Ok(port)=port.parse::<u16>()else{return Ok(false)};
    if port==0||secret.len()!=43||!secret.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-'){return Ok(false)}
    let deadline=deadline.min(Instant::now()+WINDOW);
    let stream=TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST,port).into(),frame::remaining(deadline)?)?;
    let mut s=Frame::new(&stream,deadline);
    let kind=if matches!(command,Activation::Links(_)){1u32}else{2u32};
    s.write_all(&kind.to_be_bytes())?;write_utf(&mut s,secret)?;
    match command{
        Activation::Links(urls)=>{
            s.write_all(&(urls.len() as u32).to_be_bytes())?;
            for url in urls{write_utf(&mut s,url)?}
        }
        Activation::Media(path)=>write_utf(&mut s,path.to_str().ok_or(io::ErrorKind::InvalidData)?)?,
    }
    Ok(read::<1>(&mut s)?==[1])
}
#[cfg(test)]
mod rehearsal;
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cold_pending_forwarded_and_released(){
        let tmp=tempfile::tempdir().unwrap();
        let root=tmp.path().join("portable");
        let cold=vec!["nuviofork://auth/anilist?state=fixture".into()];
        let hot=vec!["stremio://fixture/catalog/კინო".into(),"nuvio://detail/🎞".into()];
        let Claim::Primary(a)=Owner::acquire(&root,cold.clone()).unwrap()else{panic!()};
        assert!(matches!(Owner::acquire(&root,hot.clone()).unwrap(),Claim::Forwarded));
        assert!(matches!(Owner::acquire(&root,vec![]).unwrap(),Claim::Forwarded));
        assert_eq!(a.messages().collect::<Vec<_>>(),[cold,hot,vec![]].map(Activation::Links));
        let path=a.endpoint.clone();drop(a);assert!(!path.exists());
        assert!(matches!(Owner::acquire(&root,vec![]).unwrap(),Claim::Primary(_)));
    }
    #[test]fn only_local_file_arguments_cross_the_media_channel(){
        let tmp=tempfile::tempdir().unwrap();
        let root=tmp.path().join("portable");
        let path=tmp.path().join("კინო 🎞.mkv");
        fs::write(&path,b"fixture").unwrap();
        let Claim::Primary(a)=Owner::acquire(&root,vec![]).unwrap()else{panic!()};
        assert!(matches!(Owner::with_media(&root,vec![],Some(&path)).unwrap(),Claim::Forwarded));
        assert_eq!(a.messages().next(),Some(Activation::Media(path.canonicalize().unwrap())));
        assert!(Owner::with_media(&root,vec!["nuvio://detail/abc".into()],Some(&path)).is_err());
        for p in [r"\\server\media\f.mp4",r"\\?\UNC\server\media\f.mp4","file://test",r"C:\media\file:stream",r"C:\media\..\other","nuvio://detail/a",r"\\.\PIPE\test"]{
            assert!(!disk_path(Path::new(p)),"{p}")
        }
        assert!(a.messages().next().is_none());
    }
    #[test]fn invalid_links(){
        for value in ["file://abc","nuviofork://auth/bad","nuviofork://auth:90/anilist","stremio://@host","nuvio:///empty","nuviofork://auth/x/../anilist","nuviofork://auth/anilist?x=%1","nuvio://user@host","nuvio://a/\nb"]{assert!(normalize(value).is_none(),"{value}")}
    }
    #[test]fn java_framing(){
        let mut bytes=vec![];write_utf(&mut bytes,"a🎞").unwrap();
        assert_eq!(bytes,[0,7,97,237,160,188,237,190,158]);
        assert_eq!(read_utf(&mut &bytes[..],3).unwrap(),"a🎞");
    }
}
