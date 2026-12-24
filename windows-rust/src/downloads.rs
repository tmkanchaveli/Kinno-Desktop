//! A queue entry belongs to the original profile until publication or removal.
//! Only the UI writes the encrypted store. Byte counters never wake that writer.
use crate::{model::{Data,Profile,Source,Title,Episode},net,storage::{Store,Result}};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha256};
use std::{sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},fs::{self,File,OpenOptions},path::{Path,PathBuf},
    io::{Read,Write},thread::{self,JoinHandle},time::{Duration,Instant},os::windows::fs::MetadataExt};
mod copy;
pub(crate) use copy::{import,Batch};
const IO:&str="Can't write the download. Check free space and folder access, then retry.";
const FILE:&str="The downloaded file is missing or has changed. Check the folder or download again.";
const SERVER:&str="The source returned an invalid file range. Retry or choose another source.";
const CHANGED:&str="The download changed. Open Downloads again.";
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize,Default,Copy)]
pub enum State{Queued,#[default]Paused,Ready,Failed,Removing,RemoveFailed}
#[derive(Clone,PartialEq,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Item{
    pub id:String,pub title:String,pub key:String,pub episode:String,pub caption:String,
    pub source:Source,pub state:State,pub bytes:u64,pub total:u64,pub error:String,
    #[serde(skip)]pub path:Option<PathBuf>,
    #[serde(skip)]pub sidecars:Vec<String>,
}
impl Item{
    pub(crate) fn repairable(&self)->bool{self.state==State::Failed&&self.path.is_none()&&self.bytes==0&&self.error==copy::MISSING}
    pub fn matches(&self,t:&Title,e:&Episode)->bool{self.key==t.key()&&self.episode==e.id}
    pub fn local(&self)->Option<Source>{
        if self.state!=State::Ready{return None}
        let mut s=Source::file(self.path.as_ref()?);
        s.name="Downloaded".into();s.detail=self.source.name.clone();s.filename=self.source.filename.clone();
        s.video_size=self.bytes;s.video_hash=self.source.video_hash.clone();s.group=self.source.group.clone();
        s.provider="offline".into();s.subtitles=self.sidecars.clone();
        Some(s)
    }
}
pub fn supported(source:&Source)->bool{
    source.server.is_none()&&net::endpoint(&source.uri).is_ok_and(|url| ![".m3u8",".mpd",".torrent"].iter().any(|ext|url.path().to_ascii_lowercase().ends_with(ext)))
}
fn new_id(slot:u8,k:&str,source:&str)->String{
    format!("{:x}",Sha256::digest(format!("{slot}\0{k}\0{source}").as_bytes()))
}
pub fn queue(store:&mut Store,t:&Title,idx:usize,source:Source)->Result<()>{
    if !supported(&source){return Err("Choose a direct video file to download.".into())}
    let e=t.episodes.get(idx).ok_or(CHANGED)?;
    let id=new_id(store.data().active_slot,&t.episode_key(e),&source.uri);
    store.edit(|d|{
        let p=d.active_mut();
        if p.downloads.iter().any(|j|j.matches(t,e)){return Err("This episode is already in Downloads.".into())}
        if !p.titles.iter().any(|x|x.key()==t.key()){p.add_title(t.clone())}
        p.downloads.insert(0,Item{id,key:t.key(),episode:e.id.clone(),title:t.name.clone(),
            caption:if e.number==0{source.name.clone()}else{e.label()},source,state:State::Queued,..Default::default()});
        Ok(())
    })
}
struct Files{finished:PathBuf,part:PathBuf,tag:PathBuf}
fn valid_component(s:&str)->bool{s.len()==64&&s.bytes().all(|c|c.is_ascii_hexdigit())}
/// All output names are generated locally. Reject junctions and other reparse
/// points as well as ordinary symlinks. Never trust a provider's filename.
fn check(path:&Path,dir:bool)->Result<u64>{
    match path.symlink_metadata(){
        Ok(m) if m.file_attributes()&0x400==0 && if dir{m.is_dir()}else{m.is_file()}=>Ok(m.len()),
        Err(e) if !dir&&e.kind()==std::io::ErrorKind::NotFound=>Ok(0),
        _=>Err(IO.into()),
    }
}
fn remove(path:&Path)->Result<()>{
    match fs::remove_file(path){
        Ok(())=>Ok(()),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),_=>Err(IO.into())
    }
}
impl Files{
    fn for_job(root:&Path,slot:u8,id:&str)->Result<Self>{
        if !valid_component(id)||!(1..=6).contains(&slot){return Err(IO.into())}
        let mut dir=root.to_owned();
        for segment in ["downloads",&slot.to_string()]{
            dir.push(segment);
            if !dir.try_exists().map_err(|_|IO)?{fs::create_dir(&dir).or_else(|e|if e.kind()==std::io::ErrorKind::AlreadyExists{Ok(())}else{Err(e)}).map_err(|_|IO)?}
            check(&dir,true)?;
        }
        let files=Self{finished:dir.join(format!("{id}.video")),part:dir.join(format!("{id}.part")),tag:dir.join(format!("{id}.part.etag"))};
        for file in [&files.finished,&files.part,&files.tag]{check(file,false)?;}
        Ok(files)
    }
    fn dir(&self)->PathBuf{self.finished.with_extension("subtitles")}
    fn caption(&self,n:usize,language:&str,ext:&str)->Result<PathBuf>{
        let folder=self.dir();
        if !folder.exists(){fs::create_dir(&folder).map_err(|_|IO)?}
        check(&folder,true)?;
        let ext=ext.to_ascii_lowercase();
        if !matches!(ext.as_str(),"ass"|"ssa"|"srt"|"vtt"|"sub"|"txt"){return Err(FILE.into())}
        let language:String=language.chars().filter(|c|c.is_ascii_alphabetic()||*c=='-').take(15).collect();
        Ok(folder.join(format!("{n:03}.{language}.{ext}")))
    }
    fn tracks(&self)->Result<Vec<String>>{
        let folder=self.dir();if !folder.try_exists().map_err(|_|IO)?{return Ok(Vec::new())}
        check(&folder,true)?;
        let mut tracks=vec![];
        for file in fs::read_dir(&folder).map_err(|_|IO)?{
            let path=file.map_err(|_|IO)?.path();
            if path.file_name().and_then(|n|n.to_str()).is_none_or(|n|n.starts_with('.')){continue}
            if let Some(ext)=path.extension().and_then(|s|s.to_str())&&matches!(ext,"ass"|"ssa"|"srt"|"vtt"|"sub"|"txt")&&
              (1..=4194304).contains(&check(&path,false)?){tracks.push(path.to_string_lossy().into_owned())}
            if tracks.len()>300{return Err(FILE.into())}
        }
        tracks.sort();
        Ok(tracks)
    }
    fn discard(&self)->Result<()>{
        for file in self.tracks()?{remove(Path::new(&file))?}
        if self.dir().exists(){fs::remove_dir(self.dir()).map_err(|_|IO)?}
        remove(&self.part)?;remove(&self.tag)?;remove(&self.finished)
    }
    fn ready(&self,expected:u64)->Result<Option<u64>>{
        let n=check(&self.finished,false)?;
        if n==0{return Ok(None)}
        if (expected!=0&&n!=expected)||self.part.exists(){return Err(FILE.into())}
        Ok(Some(n))
    }
    fn tag(&self)->Option<String>{
        (check(&self.tag,false).ok()?<=1024).then(||fs::read_to_string(&self.tag).ok()).flatten().filter(|v|strong(v))
    }
}
pub fn restore(root:&Path,d:&mut Data)->Result<()>{
    for p in &mut d.profiles{
        let mut ids=std::collections::HashSet::new();
        for j in &mut p.downloads{
            if !ids.insert(&j.id){return Err(CHANGED.into())}
            let f=Files::for_job(root,p.slot,&j.id)?;
            if matches!(j.state,State::Removing|State::RemoveFailed){continue}
            if let Ok(Some(n))=f.ready(j.total){
                j.sidecars=f.tracks()?;j.state=State::Ready;j.bytes=n;j.total=n;j.path=Some(f.finished);j.error.clear()
            }else{
                j.bytes=check(&f.part,false)?;j.path=None;
                if j.state==State::Ready{j.state=State::Failed;j.error=FILE.into()}
                if j.state==State::Queued{j.state=State::Paused}
            }
        }
    }
    Ok(())
}
fn strong(v:&str)->bool{
    (2..=1024).contains(&v.len())&&v.starts_with('"')&&v.ends_with('"')&&v.as_bytes()[1..v.len()-1].iter().all(|c|*c>=33&&*c!=34&&*c!=127)
}
fn range(value:&str)->Option<(u64,u64,u64)>{
    let (kind,s)=value.trim().split_once(' ')?;
    if !kind.eq_ignore_ascii_case("bytes"){return None}
    let (a,rest)=s.split_once('-')?;let (b,n)=rest.split_once('/')?;
    if ![a,b,n].iter().all(|s|s.bytes().all(|x|x.is_ascii_digit())){return None}
    let (a,b,n)=(a.parse().ok()?,b.parse().ok()?,n.parse().ok()?);
    (a<=b&&b<n).then_some((a,b,n))
}
fn managed(k:&str)->bool{
    matches!(k.trim().to_ascii_lowercase().as_str(),
        "host"|"range"|"if-range"|"connection"|"upgrade"|"accept-encoding"|"content-length"|"transfer-encoding"|
        "expect"|"proxy-connection"|"proxy-authorization"|"te"|"trailer"|"keep-alive")
}
#[derive(Default)]
struct Meter{stop:AtomicBool,bytes:AtomicU64,total:AtomicU64}
impl Meter{
    fn stopped(&self)->bool{self.stop.load(Ordering::Acquire)}
    fn progress(&self,n:u64,total:u64){self.total.store(total,Ordering::Relaxed);self.bytes.store(n,Ordering::Release)}
    fn read(&self)->(u64,u64){(self.bytes.load(Ordering::Acquire),self.total.load(Ordering::Relaxed))}
}
// A protocol or disk error must never trigger a network retry loop.
enum Failure{Transient(String),Fatal(String),Paused}
type Attempt<T>=std::result::Result<T,Failure>;
fn file<T>(v:std::io::Result<T>)->Attempt<T>{v.map_err(|_|Failure::Fatal(IO.into()))}
fn active(m:&Meter)->Attempt<()> {if m.stopped(){Err(Failure::Paused)}else{Ok(())}}
fn transfer(agent:&ureq::Agent,source:&Source,f:&Files,m:&Meter)->Attempt<u64>{
    use Failure::*;
    let saved=check(&f.part,false).map_err(Fatal)?;
    let previous=f.tag().filter(|_|saved>0);
    let original=net::endpoint(&source.uri).map_err(Fatal)?;
    let mut request=original.clone();
    let mut resume=previous.as_deref();
    let mut response=loop_request(agent,source,&original,&mut request,saved,resume,m)?;
    if resume.is_some()&&(response.status()==416||response.status()==206&&(
        get(&response,"content-range").and_then(range).is_none_or(|r|r.0!=saved)||
        get(&response,"etag").is_some_and(|tag|Some(tag)!=resume))){
        drop(response);resume=None;request=original.clone();
        response=loop_request(agent,source,&original,&mut request,0,None,m)?;
    }
    active(m)?;
    let status=response.status().as_u16();
    if !matches!(status,200|206){
        let error=net::status(status).err().unwrap_or_else(||SERVER.into());
        return Err(if matches!(status,408|429|500..=599){Transient(error)}else{Fatal(error)})
    }
    let length=get(&response,"content-length").and_then(|s|s.parse::<u64>().ok());
    let (start,end,total)=if status==206{
        let (a,b,n)=get(&response,"content-range").and_then(range).ok_or_else(||Fatal(SERVER.into()))?;
        if a!=0&&(resume.is_none()||a!=saved)||length.is_some_and(|len|len!=b+1-a){return Err(Fatal(SERVER.into()))}
        (a,Some(b+1),n)
    }else{(0,length,length.unwrap_or_default())};
    if get(&response,"content-encoding").is_some_and(|s| !s.eq_ignore_ascii_case("identity"))||
       get(&response,"content-type").is_some_and(|s|{
           let t=s.to_ascii_lowercase();t.contains("mpegurl")||t.contains("dash+xml")||t.contains("text/html")||t.contains("application/json")||t.contains("bittorrent")
       }){return Err(Fatal("This source does not provide a direct video file.".into()))}
    if start==0{
        // A new representation may never inherit the old validator or prefix.
        remove(&f.tag).map_err(Fatal)?;remove(&f.part).map_err(Fatal)?;
    }
    let mut out=if start>0{file(OpenOptions::new().append(true).open(&f.part))?}else{file(File::create_new(&f.part))?};
    if file(out.metadata())?.len()!=start{return Err(Fatal(FILE.into()))}
    if start==0&&let Some(tag)=get(&response,"etag").filter(|v|strong(v)){
        let mut marker=file(File::create_new(&f.tag))?;
        file(marker.write_all(tag.as_bytes()))?;file(marker.sync_all())?;
    }
    let mut written=start;m.progress(start,total);
    let mut reader=response.into_body().into_reader();let mut buffer=vec![0;128*1024];
    loop{
        active(m)?;
        let count=reader.read(&mut buffer).map_err(|_|Transient("The connection closed. Resume to try again.".into()))?;
        active(m)?;
        if count==0{break}
        if end.is_some_and(|n|count as u64>n.saturating_sub(written)){
            remove(&f.tag).map_err(Fatal)?;return Err(Fatal(SERVER.into()))
        }
        file(out.write_all(&buffer[..count]))?;
        written+=count as u64;m.progress(written,total)
    }
    file(out.sync_all())?;
    if written==0||end.is_some_and(|n|written!=n)||total!=0&&written!=total{
        return Err(Transient("The transfer ended early. Resume to try again.".into()))
    }
    active(m)?;Ok(written)
}
fn get<'a>(res:&'a ureq::http::Response<ureq::Body>,key:&str)->Option<&'a str>{
    res.headers().get(key)?.to_str().ok()
}
fn loop_request(agent:&ureq::Agent,source:&Source,origin:&url::Url,url:&mut url::Url,n:u64,tag:Option<&str>,m:&Meter)->Attempt<ureq::http::Response<ureq::Body>>{
    for _ in 0..=4{
        active(m)?;
        let mut req=agent.get(url.as_str()).header("Accept-Encoding","identity");
        if origin.origin()==url.origin(){
            for (k,v) in &source.headers{
                if !managed(k){req=req.header(k.trim(),v.trim())}
            }
        }
        if let Some(t)=tag{req=req.header("Range",format!("bytes={n}-")).header("If-Range",t)}
        let response=req.call().map_err(|e|Failure::Transient(net::failure(e)))?;
        if !matches!(response.status().as_u16(),301|302|303|307|308){return Ok(response)}
        let next=get(&response,"location").and_then(|p|url.join(p).ok()).ok_or_else(||Failure::Fatal(SERVER.into()))?;
        if origin.scheme()=="https"&&next.scheme()!="https"||!net::local(origin)&&net::local(&next){
            return Err(Failure::Fatal("Check the redirect address with the provider.".into()))
        }
        *url=net::endpoint(next.as_str()).map_err(Failure::Fatal)?;
    }
    Err(Failure::Fatal("Too many redirects. Try a different download.".into()))
}

enum End{Ready(PathBuf,u64,Vec<String>),Paused,Removed,Failed(String)}
fn save_captions(f:&Files,j:&Item,m:&Meter,addons:&[crate::model::Addon]){
    // Optional sidecars cannot make a completed video unusable. Bound both
    // lookup time and the amount of text saved beside each video.
    use crate::subtitles::{self,Caption};
    let agent=net::client(4);let start=Instant::now();
    let done=||m.stopped()||start.elapsed()>Duration::from_secs(12);
    let mut extras=Vec::new();
    let kind=j.key.split_once(':').map_or("",|(s,_)|s);
    for a in addons.iter().filter(|a|a.allows("subtitles",kind,&j.episode)).take(12){
        if done(){break}
        if let Ok(items)=crate::providers::captions(&agent,a,kind,&j.episode,&j.source){
            extras.extend(items.into_iter().map(|(lang,uri)|Caption{uri,lang,name:a.display().into()}))
        }
    }
    let mut budget=32*1024*1024;
    for (n,track) in subtitles::merge(&j.source.remote,&extras).iter().enumerate(){
        if done(){break}
        let Ok(body)=subtitles::read(&agent,&j.source,track)else{continue};
        if body.len()>budget{break}
        budget-=body.len();
        let ext=if body.contains("[Events]"){"ass"}else if body.trim_start_matches('\u{feff}').starts_with("WEBVTT"){"vtt"}else{"srt"};
        if let Ok(path)=f.caption(n,&crate::mpv::language(&track.lang),ext)&&let Ok(mut file)=File::create_new(&path)
            &&file.write_all(body.as_bytes()).and_then(|_|file.sync_all()).is_err(){drop(file);let _=remove(&path);}
    }
}
fn run(root:&Path,slot:u8,j:&Item,m:&Meter,addons:&[crate::model::Addon])->Result<End>{
    let f=Files::for_job(root,slot,&j.id)?;
    if j.state==State::Removing{f.discard()?;return Ok(End::Removed)}
    if let Some(len)=f.ready(j.total)?{return Ok(End::Ready(f.finished.clone(),len,f.tracks()?))}
    let agent=ureq::Agent::new_with_config(ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(6))).timeout_recv_response(Some(Duration::from_secs(12)))
        .timeout_per_read(Some(Duration::from_secs(8))).max_redirects(0)
        .http_status_as_error(false).user_agent("Kinno/Windows").build());
    for attempt in 0..=3{
        match transfer(&agent,&j.source,&f,m){
            Ok(bytes)=>{
                if m.stopped(){return Ok(End::Paused)}
                fs::rename(&f.part,&f.finished).map_err(|_|IO)?;
                let _=remove(&f.tag);
                save_captions(&f,j,m,addons);
                return Ok(End::Ready(f.finished.clone(),bytes,f.tracks()?))
            }
            Err(Failure::Paused)=>return Ok(End::Paused),
            Err(Failure::Fatal(e))=>return Err(e),
            Err(Failure::Transient(e)) if attempt==3=>return Err(e),
            Err(Failure::Transient(_))=>for _ in 0..(5<<attempt){
                if m.stopped(){return Ok(End::Paused)}
                thread::sleep(Duration::from_millis(50));
            },
        }
    }
    Err(SERVER.into())
}
struct Running{slot:u8,id:String,meter:Arc<Meter>,thread:Option<JoinHandle<End>>,end:Option<End>,removing:bool}
impl Running{
    fn stop(&self){self.meter.stop.store(true,Ordering::Release)}
    fn finish(&mut self,store:&mut Store)->Result<()>{
        if self.end.is_none(){
            if self.thread.as_ref().is_none_or(|h|!h.is_finished()){return Ok(())}
            self.end=Some(self.thread.take().unwrap().join().unwrap_or_else(|_|End::Failed(IO.into())));
        }
        let Some(end)=&self.end else{return Ok(())};
        let (bytes,total)=self.meter.read();
        store.edit(|d|{
            let Some(p)=d.profiles.iter_mut().find(|p|p.slot==self.slot)else{return Ok(())};
            let Some(n)=p.downloads.iter().position(|j|j.id==self.id)else{return Ok(())};
            let j=&mut p.downloads[n];
            if j.state==State::Removing&&!self.removing{return Ok(())}
            j.bytes=bytes;j.total=total;
            match end{
                End::Ready(path,size,sidecars)=>{j.sidecars=sidecars.clone();j.state=State::Ready;j.bytes=*size;j.total=*size;j.path=Some(path.clone());j.error.clear()}
                End::Removed=>{p.downloads.remove(n);}
                End::Paused=>{} // A fast Resume may already have queued the next writer.
                End::Failed(e) if self.removing||!self.meter.stopped()=>{
                    j.state=if self.removing{State::RemoveFailed}else{State::Failed};j.error=e.clone();
                }
                End::Failed(_)=>{}
            }
            Ok(())
        })?;
        self.end=None;
        Ok(())
    }
}
#[derive(Default)]
pub struct Transfers{workers:Vec<Running>,retry_at:Option<Instant>}
impl Transfers{
    fn worker(&self,slot:u8,id:&str)->Option<&Running>{self.workers.iter().find(|w|w.slot==slot&&w.id==id)}
    pub fn working(&self)->bool{!self.workers.is_empty()||self.retry_at.is_some()}
    pub fn progress(&self,slot:u8,j:&Item)->(u64,u64){self.worker(slot,&j.id).map_or((j.bytes,j.total),|w|w.meter.read())}
    pub fn change(&self,store:&mut Store,id:&str,state:State)->Result<()>{
        let worker=self.worker(store.data().active_slot,id);
        store.edit(|d|{
            let j=d.active_mut().downloads.iter_mut().find(|j|j.id==id).ok_or(CHANGED)?;
            match (j.state,state){
                (State::Queued,State::Paused)|(State::Paused|State::Failed,State::Queued)|(_,State::Removing)=>{},
                _=>return Err(CHANGED.into())
            }
            if let Some(w)=worker{(j.bytes,j.total)=w.meter.read()}
            j.state=state;j.error.clear();Ok(())
        })?;
        if let Some(w)=worker&&state!=State::Queued{w.stop()}
        Ok(())
    }
    pub fn update(&mut self,store:&mut Store)->Result<()>{
        if self.retry_at.is_some_and(|at|Instant::now()<at){return Ok(())}
        self.retry_at=None;
        for w in &mut self.workers{
            if let Err(e)=w.finish(store){self.retry_at=Some(Instant::now()+Duration::from_secs(5));return Err(e)}
        }
        self.workers.retain(|w|w.thread.is_some()||w.end.is_some());
        for p in &store.data().profiles{
            for item in &p.downloads{
                if self.workers.len()>=2{return Ok(())}
                if !matches!(item.state,State::Queued|State::Removing)||self.worker(p.slot,&item.id).is_some(){continue}
                let meter=Arc::new(Meter::default());meter.progress(item.bytes,item.total);
                let (root,slot,j,m)=(store.root().to_owned(),p.slot,item.clone(),meter.clone());
                let owner=if p.inherited_addons{store.data().profiles.iter().find(|p|p.slot==1).unwrap_or(p)}else{p};
                let addons=owner.addons.clone();
                let handle=thread::spawn(move||run(&root,slot,&j,&m,&addons).unwrap_or_else(End::Failed));
                self.workers.push(Running{slot,id:item.id.clone(),meter,thread:Some(handle),end:None,removing:item.state==State::Removing})
            }
        }
        Ok(())
    }
    pub fn close(&mut self,store:&mut Store){
        for w in &self.workers{w.stop()}
        for w in &mut self.workers{
            if let Some(h)=w.thread.take(){w.end=Some(h.join().unwrap_or_else(|_|End::Failed(IO.into())))}
            let _=w.finish(store);
        }
        self.workers.clear()
    }
}
impl Drop for Transfers{fn drop(&mut self){for w in &self.workers{w.stop()}}}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn validates_transport(){
        assert!(strong("\"v1\""));
        for v in ["","\"","W/\"a\"","\"a b\"","\"a\n\"","\"\0\"","\"a\"b\"","*"]{assert!(!strong(v))}
        assert_eq!(range("bytes 1-10/100"),Some((1,10,100)));
        for r in ["bytes +0-1/3","bytes 10-2/11","bytes 0-100/100","bytes 7-10/*","bits 1-2/4","bytes 0-4/4"]{assert!(range(r).is_none())}
        for key in ["Range","Host","cOnNection","IF-RANGE","Accept-Encoding","trailer","Content-Length","Expect","TE"]{assert!(managed(key))}
        assert!(!managed("User-Agent"));assert!(!managed("x-test"));
        let mut s=Source::default();
        for uri in ["magnet:video","https://x.test/movie.M3U8?format=abc","https://x.test/live.mpd","https://x.test/file.torrent"]{
            s.uri=uri.into();assert!(!supported(&s))
        }
        s.uri="https://x.test/video.mp4".into();assert!(supported(&s))
    }
    #[test]fn interrupted_copy_preserves_old_and_recovers_new(){
        let tmp=tempfile::tempdir().unwrap();
        let legacy=tmp.path().join("old");let src=legacy.join("downloads");fs::create_dir_all(&src).unwrap();
        let mut store=Store::open(&tmp.path().join("new")).unwrap();
        let list=serde_json::json!({"items":[{"id":"1","fileName":"one.mkv","parentMetaType":"series","parentMetaId":"A","videoId":"A:1:1",
            "title":"Series","seasonNumber":1,"episodeNumber":1,"sourceUrl":"http://127.0.0.1/test","status":"Downloading","totalBytes":11,
            "sourceHeaders":{"X-Demo":"test","RaNge":"bytes=0-","Host":"stray","If-Range":"old"}}]});
        fs::write(legacy.join("nuvio_downloads.properties"),format!("downloads_1={list}")).unwrap();
        fs::write(src.join("one.mkv.part"),b"partial").unwrap();
        fs::write(src.join("one.mkv.part.etag"),b"\"arc\"").unwrap();
        assert!(store.importer().prepare(&legacy,&AtomicBool::new(false)).is_err());
        assert!(store.data()==&Data::default());
        drop(store.importer().prepare(&legacy,&AtomicBool::new(true)).unwrap());
        assert!(Store::open(store.root()).unwrap().data()==&Data::default());
        store.import(&legacy).unwrap();
        let item=&store.data().active().downloads[0];
        assert_eq!(item.state,State::Paused);assert_eq!(item.bytes,7);assert_eq!(item.source.headers.len(),1);
        let f=Files::for_job(store.root(),1,&item.id).unwrap();assert_eq!(f.tag().as_deref(),Some("\"arc\""));
        fs::write(&f.part,b"partial1234").unwrap();
        fs::rename(&f.part,&f.finished).unwrap(); // Process died before metadata publication.
        let mut loaded=Store::open(store.root()).unwrap();
        assert_eq!(loaded.data().active().downloads[0].state,State::Ready);
        loaded.import(&legacy).unwrap();
        assert_eq!(loaded.data().active().downloads[0].bytes,11);
        assert_eq!(fs::read(src.join("one.mkv.part")).unwrap(),b"partial");
        assert!(f.finished.exists());
    }
    #[test]fn untrusted_names_and_wrong_lengths_never_become_playable(){
        let tmp=tempfile::tempdir().unwrap();let legacy=tmp.path().join("old");let src=legacy.join("downloads");
        fs::create_dir_all(&src).unwrap();fs::write(src.join("one.mp4"),b"wrong length").unwrap();
        let mut store=Store::open(&tmp.path().join("new")).unwrap();
        for name in ["..","NUL","COM1.mp4","my s:video",r"..\foo","../path","one.mp4"]{
            let list=serde_json::json!({"items":[{"id":"2","parentMetaType":"movie","parentMetaId":"B","videoId":"B",
            "fileName":name,"title":"test","status":"Completed","totalBytes":100}]});
            fs::write(legacy.join("nuvio_downloads.properties"),format!("downloads_1={}",list.to_string().replace('\\',"\\\\"))).unwrap();
            assert!(store.import(&legacy).is_err(),"{name}");
            assert!(store.data()==&Data::default())
        }
    }
}

