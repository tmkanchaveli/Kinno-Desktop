//! Import reads a sibling downloads directory inside the selected copy only.
//! No absolute paths from a serialized item enter the filesystem API.
use super::*;
use serde_json::Value;
use std::io::Seek;
#[cfg(windows)]
use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    SetFileInformationByHandle,FileDispositionInfo,FILE_DISPOSITION_INFO,FILE_GENERIC_READ,
    FILE_GENERIC_WRITE,FILE_SHARE_READ,DELETE,
};
const BAD:&str="The copied download list or its files are incomplete. Check the copy before importing.";
pub(super) const MISSING:&str="This copy did not include the video. Download it again when connected.";
static SEQUENCE:AtomicU64=AtomicU64::new(0);

/// A worker owns unpublished files until the UI has checked the destination
/// again. Drop also runs if the reply arrives after its ticket was cancelled.
/// Only files created by this batch can be rolled back. An earlier, verified
/// video with the same contents never enters the rollback list.
struct Staged{path:PathBuf,output:PathBuf,published:bool,size:u64,guard:Option<File>}

// Let Windows remove this exact file if the process ends before commit,
// including termination without Drop. Do not wildcard-clean older folders.
// FILE_FLAG_DELETE_ON_CLOSE would prevent cancelling this mutable disposition.
#[cfg(windows)]
fn discard_on_close(file:&File,discard:bool)->Result<()>{
    let flags=FILE_DISPOSITION_INFO{DeleteFile:discard};
    // SAFETY: this call borrows a private, live DELETE-capable handle. The
    // input is the fixed-size Win32 structure corresponding to the info class.
    let ok=unsafe{SetFileInformationByHandle(file.as_raw_handle(),FileDispositionInfo,
        (&flags as *const FILE_DISPOSITION_INFO).cast(),std::mem::size_of_val(&flags)as u32)};
    if ok==0{Err(IO.into())}else{Ok(())}
}
// On macOS, keep the verified media solely in an unlinked descriptor until
// publication. The kernel reclaims it even on an abrupt exit. APFS can clone
// that descriptor without copying the movie again. Other volumes get an
// exclusive private file and the same no-overwrite rename.
#[cfg(target_os = "macos")]
fn publish_anonymous(source: &File, stage: &Path, output: &Path, size: u64) -> Result<File> {
    use crate::macos::{open_local, remove_owned};
    use std::ffi::CString;
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawFd};
    let parent = stage.parent().ok_or(IO)?;
    let dir = open_local(parent, true).map_err(|_| IO)?;
    let name = CString::new(stage.file_name().ok_or(IO)?.as_bytes()).map_err(|_| IO)?;
    // SAFETY: both descriptors and the NUL-terminated leaf live through the
    // call. fclonefileat creates a new entry and cannot replace an existing one.
    let cloned = unsafe {
        libc::fclonefileat(source.as_raw_fd(), dir.as_raw_fd(), name.as_ptr(), 0) == 0
    };
    let mut owned = if cloned {
        open_local(stage, false).map_err(|_| IO)?
    } else {
        OpenOptions::new().read(true).write(true).create_new(true)
            .mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY)
            .open(stage).map_err(|_| IO)?
    };
    let result = (|| -> Result<()> {
        if !cloned {
            let mut reader = source;
            reader.rewind().map_err(|_| IO)?;
            if std::io::copy(&mut reader, &mut owned).map_err(|_| IO)? != size {
                return Err(IO.into());
            }
        }
        if owned.metadata().map_err(|_| IO)?.len() != size {
            return Err(IO.into());
        }
        if !cloned {
            owned.sync_all().map_err(|_| IO)?;
        }
        crate::storage::publish_new(stage, output)
    })();
    if let Err(error) = result {
        let _ = remove_owned(stage, &owned, false);
        return Err(error);
    }
    Ok(owned)
}

pub(crate) struct Batch{
    root:PathBuf,files:Vec<Staged>,dirs:Vec<PathBuf>,committed:bool
}
impl Batch{
    pub(crate) fn new(root:&Path)->Self{
        Self{root:root.to_owned(),files:vec![],dirs:vec![],committed:false}
    }
    fn folder(&mut self,path:&Path)->Result<()>{
        if !path.starts_with(&self.root){return Err(IO.into())}
        match fs::create_dir(path){
            Ok(())=>self.dirs.push(path.to_owned()),
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            _=>return Err(IO.into())
        }
        check(path,true)?;
        Ok(())
    }
    fn within(&self,parent:&Path)->bool{
        parent.starts_with(&self.root)&&parent.canonicalize().is_ok_and(|p|p==parent)
    }
    pub(crate) fn publish(&mut self)->Result<()>{
        for i in 0..self.files.len(){
            let src=&self.files[i];
            let file=src.guard.as_ref().ok_or(IO)?;
            if !self.within(src.path.parent().ok_or(IO)?)||file.metadata().map_err(|_|IO)?.len()!=src.size{return Err(IO.into())}
            #[cfg(windows)]
            {
                discard_on_close(file,false)?;
                let src=&mut self.files[i];
                drop(src.guard.take());
                crate::storage::publish_new(&src.path,&src.output)?;
            }
            #[cfg(target_os = "macos")]
            {
                let published=publish_anonymous(file,&src.path,&src.output,src.size)?;
                self.files[i].guard=Some(published);
            }
            self.files[i].published=true;
        }
        Ok(())
    }
    pub(crate) fn accept(&mut self){self.committed=true}
}
impl Drop for Batch{
    fn drop(&mut self){
        if self.committed{return}
        for i in (0..self.files.len()).rev(){
            if let Some(guard)=self.files[i].guard.take(){
                #[cfg(target_os = "macos")]
                {
                    let file=&self.files[i];
                    if file.published && file.output.parent().is_some_and(|p|self.within(p)){
                        let _=crate::macos::remove_owned(&file.output,&guard,false);
                    }
                }
                drop(guard);
                continue
            }
            let file=&self.files[i];
            let path=if file.published{&file.output}else{&file.path};
            if path.parent().is_some_and(|parent|self.within(parent))&&check(path,false).is_ok(){
                let _=remove(path);
            }
        }
        for folder in self.dirs.iter().rev(){
            if self.within(folder){let _=fs::remove_dir(folder);}
        }
    }
}
fn name(file:&str)->Result<&str>{
    if file.is_empty()||file.len()>210||file.chars().any(|c|c.is_control()||r#"\/:*?"<>|"#.contains(c))||
        file.trim_end_matches([' ','.'])!=file||matches!(file.split('.').next().unwrap_or("").trim().to_ascii_uppercase().as_str(),"CON"|"NUL"|"PRN"|"AUX"|"CONIN$"|"CONOUT$")||
        ["LPT","COM"].iter().any(|n|file.to_ascii_uppercase().strip_prefix(n).is_some_and(|e|e.starts_with(|c:char|c.is_numeric()))){Err(BAD.into())}else{Ok(file)}
}
fn copy_stream(input:&Path,output:&Path,alive:&AtomicBool,batch:&mut Batch)->Result<()>{
    let size=check(input,false)?;
    if size==0{return Err(BAD.into())}
    let mut reader=File::open(input).map_err(|_|BAD)?;
    let stage=output.with_file_name(format!(".copy-{}-{}-{}",std::process::id(),crate::model::now(),SEQUENCE.fetch_add(1,Ordering::Relaxed)));
    let mut options=OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    options.access_mode(FILE_GENERIC_READ|FILE_GENERIC_WRITE|DELETE).share_mode(FILE_SHARE_READ);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY);
    }
    let mut writer=options.open(&stage).map_err(|_|IO)?;
    #[cfg(windows)]
    if discard_on_close(&writer,true).is_err(){drop(writer);let _=remove(&stage);return Err(IO.into())}
    #[cfg(target_os = "macos")]
    crate::macos::remove_owned(&stage,&writer,false).map_err(|_|IO)?;
    let result:Result<bool>=(||{
        let mut hash=Sha256::new();let mut buf=vec![0u8;512*1024];let mut count=0;
        loop{
            crate::tasks::check(alive)?;
            let n=reader.read(&mut buf).map_err(|_|BAD)?;
            if n==0{break}
            count+=n as u64;
            if count>size{return Err(BAD.into())}
            hash.update(&buf[..n]);writer.write_all(&buf[..n]).map_err(|_|IO)?
        }
        writer.sync_all().map_err(|_|IO)?;
        writer.rewind().map_err(|_|IO)?;
        if count!=size{return Err(BAD.into())}
        let digest=hash.finalize();
        let mut verify=|f:&mut File|->Result<()>{
            if f.metadata().map_err(|_|IO)?.len()!=size{return Err(BAD.into())}
            let mut sha=Sha256::new();
            loop{
                crate::tasks::check(alive)?;
                let n=f.read(&mut buf).map_err(|_|IO)?;
                if n==0{break}
                sha.update(&buf[..n]);
            }
            if sha.finalize()!=digest{return Err(BAD.into())}
            Ok(())
        };
        verify(&mut writer)?;
        crate::tasks::check(alive)?;
        if output.try_exists().map_err(|_|IO)?{
            if check(output,false)?!=size{return Err(BAD.into())}
            verify(&mut File::open(output).map_err(|_|IO)?)?;Ok(false)
        }else{Ok(true)}
    })();
    if result?{batch.files.push(Staged{path:stage,output:output.to_owned(),published:false,size,guard:Some(writer)})}
    Ok(())
}
fn read_string(path:&Path,limit:u64)->Result<String>{
    if !(1..=limit).contains(&check(path,false)?){return Err(BAD.into())}
    let mut text=String::new();
    File::open(path).map_err(|_|BAD)?.take(limit+1).read_to_string(&mut text).map_err(|_|BAD)?;
    if text.len() as u64>limit{return Err(BAD.into())}
    Ok(text)
}
fn copy_tracks(src:&Path,f:&Files,alive:&AtomicBool,batch:&mut Batch)->Result<Vec<String>>{
    let mut tracks=Vec::new();
    if !src.try_exists().map_err(|_|BAD)?{return Ok(tracks)}
    check(src,true)?;
    let manifest=src.join("manifest.json");
    if !manifest.exists(){return Ok(tracks)}
    let value:Value=serde_json::from_str(&read_string(&manifest,4*1024*1024)?).map_err(|_|BAD)?;
    for (n,t) in value["tracks"].as_array().ok_or(BAD)?.iter().enumerate(){
        let old=name(t["fileName"].as_str().ok_or(BAD)?)?;
        let file=src.join(old);
        if n>=300||check(&file,false)?>4*1024*1024{return Err(BAD.into())}
        let ext=old.rsplit_once('.').map(|(_,v)|v).ok_or(BAD)?;
        if n==0{batch.folder(&f.dir())?}
        let dest=f.caption(n,t["language"].as_str().unwrap_or("und"),ext)?;
        copy_stream(&file,&dest,alive,batch)?;
        tracks.push(dest.to_string_lossy().into_owned());
    }
    Ok(tracks)
}
fn decode(p:&mut Profile,v:&Value,salt:&str)->Result<Item>{
    let field=|k:&str|v[k].as_str().unwrap_or("").to_owned();
    let t=Title{id:field("parentMetaId"),kind:field("parentMetaType"),name:field("title"),poster:field("poster"),art:field("background"),..Default::default()};
    let e=Episode{id:field("videoId"),number:v["episodeNumber"].as_u64().unwrap_or(0) as u32,season:v["seasonNumber"].as_u64().unwrap_or(0) as u32,
        title:field("episodeTitle"),art:field("episodeThumbnail"),..Default::default()};
    if t.id.is_empty()||t.kind.is_empty()||e.id.is_empty()||field("id").is_empty(){return Err(BAD.into())}
    let mut headers=Vec::new();
    if let Some(map)=v["sourceHeaders"].as_object(){
        for (k,v) in map{
            if managed(k){continue}
            let s=v.as_str().ok_or(BAD)?;
            if k.is_empty()||!k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')||s.chars().any(char::is_control)||s.len()>8192{return Err(BAD.into())}
            headers.push((k.clone(),s.into()));
        }
    }
    let source=Source{name:field("streamTitle"),detail:field("streamSubtitle"),uri:field("sourceUrl"),headers,
        provider:field("providerName"),filename:field("fileName"),..Default::default()};
    let id=new_id(p.slot,&t.episode_key(&e),&format!("copy:{salt}:{}",field("id")));
    if p.downloads.iter().any(|j|j.matches(&t,&e)){return Err(BAD.into())}
    let item=Item{id,title:t.name.clone(),key:t.key(),episode:e.id.clone(),caption:if e.number>0{e.label()}else{source.name.clone()},source,
        total:v["totalBytes"].as_u64().unwrap_or(0),..Default::default()};
    let idx=p.titles.iter().position(|old|old.key()==t.key()).unwrap_or_else(||{p.titles.push(t);p.titles.len()-1});
    let episodes=&mut p.titles[idx].episodes;
    if !episodes.iter().any(|ep|ep.id==e.id){episodes.push(e);episodes.sort_by_key(|e|(e.season,e.number))}
    Ok(item)
}
pub(crate) fn import(batch:&mut Batch,source:&Path,data:&mut Data,salt:&str,alive:&AtomicBool,missing:Option<&std::collections::BTreeSet<String>>)->Result<()>{
    let Some(store)=data.legacy.get("nuvio_downloads")else{return Ok(())};
    let inputs=source.join("downloads");
    if inputs.try_exists().map_err(|_|BAD)?{check(&inputs,true)?;}
    for p in &mut data.profiles{
        let Some(payload)=store.get(&format!("downloads_{}",p.slot))else{continue};
        let list:Value=serde_json::from_str(payload).map_err(|_|BAD)?;
        let entries=match list.get("items"){None if list.is_object()=>continue,Some(v)=>v.as_array().ok_or(BAD)?,_=>return Err(BAD.into())};
        for v in entries{
            crate::tasks::check(alive)?;
            let original=name(v["fileName"].as_str().ok_or(BAD)?)?;
            let mut item=decode(p,v,salt)?;
            if missing.is_some_and(|ids|!ids.contains(&item.id)){continue}
            let complete=inputs.join(original);
            let partial=inputs.join(format!("{original}.part"));
            let size=check(&complete,false)?;let prefix=check(&partial,false)?;
            if missing.is_some()&&size==0{continue}
            let dir=batch.root.join("downloads");
            batch.folder(&dir)?;
            batch.folder(&dir.join(p.slot.to_string()))?;
            let f=Files::for_job(&batch.root,p.slot,&item.id)?;
            if size>0{
                if prefix>0||item.total!=0&&size!=item.total{return Err(BAD.into())}
                copy_stream(&complete,&f.finished,alive,batch)?;
                item.sidecars=copy_tracks(&inputs.join(format!("{original}.subtitles")),&f,alive,batch)?;
                item.state=State::Ready;item.path=Some(f.finished);item.bytes=size;item.total=size
            }else if v["status"]=="Completed"{
                // A preferences-only copy is recoverable. Keep a visible entry
                // and the source locator so the viewer can retry it explicitly.
                item.state=State::Failed;item.error=MISSING.into()
            }else if prefix>0{
                if item.total>0&&prefix>item.total{return Err(BAD.into())}
                copy_stream(&partial,&f.part,alive,batch)?;
                let tag=inputs.join(format!("{original}.part.etag"));
                if check(&tag,false)?>0&&strong(&read_string(&tag,1024)?){copy_stream(&tag,&f.tag,alive,batch)?}
                item.bytes=prefix
            }
            p.downloads.push(item)
        }
    }
    Ok(())
}


#[cfg(test)]
mod tests{
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn publish_and_rollback_do_not_replace_other_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let input = root.join("source.mkv");
        let output = root.join("destination.mkv");
        fs::write(&input, b"new media").unwrap();
        let stage = || {
            let mut batch = Batch::new(&root);
            copy_stream(&input, &output, &AtomicBool::new(true), &mut batch).unwrap();
            assert!(!batch.files[0].path.exists());
            batch
        };
        let mut first = stage();
        let mut other = stage();
        first.publish().unwrap();
        assert!(other.publish().is_err());
        drop(other);
        assert_eq!(fs::read(&output).unwrap(), b"new media");
        drop(first);
        assert!(!output.exists());

        let mut last = stage();
        last.publish().unwrap();
        fs::remove_file(&output).unwrap();
        fs::write(&output, b"unrelated").unwrap();
        drop(last);
        assert_eq!(fs::read(&output).unwrap(), b"unrelated");
    }

    #[test]
    fn interruption_removes_only_the_owned_stage(){
        let marker="KINNO_TEST_STAGED_EXIT";
        if let Some(temp)=std::env::var_os(marker){
            let temp=PathBuf::from(temp);
            assert_eq!(temp.file_name().and_then(|s|s.to_str()),Some("copy-abort"));
            let root=temp.canonicalize().unwrap();
            let mut batch=Batch::new(&root);
            copy_stream(&root.join("original.bin"),&root.join("target.video"),&AtomicBool::new(true),&mut batch).unwrap();
            assert_eq!(batch.files.len(),1);
            std::process::exit(29)
        }
        let dir=tempfile::tempdir().unwrap();
        let root=dir.path().join("copy-abort");fs::create_dir(&root).unwrap();
        fs::write(root.join(".copy-123-456-0"),b"unrelated").unwrap();
        fs::write(root.join("original.bin"),vec![36u8;1_000_000]).unwrap();
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .env(marker,&root).arg("--exact").arg("downloads::copy::tests::interruption_removes_only_the_owned_stage")
            .status().unwrap();
        assert_eq!(status.code(),Some(29));
        assert_eq!(fs::read_dir(&root).unwrap().count(),2);
        assert_eq!(fs::read(root.join(".copy-123-456-0")).unwrap(),b"unrelated");
        let root=root.canonicalize().unwrap();
        let mut batch=Batch::new(&root);
        copy_stream(&root.join("original.bin"),&root.join("target.video"),&AtomicBool::new(true),&mut batch).unwrap();
        batch.publish().unwrap();
        batch.accept();
        assert_eq!(fs::read(root.join("target.video")).unwrap(),vec![36u8;1_000_000]);
    }
}

