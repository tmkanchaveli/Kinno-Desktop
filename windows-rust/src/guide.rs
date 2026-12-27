//! Live TV configurations are small profile records. Channel and programme
//! snapshots have independent lifetimes and never inflate a progress write.
use crate::{model::{Profile,Source},net,storage::{Properties,Result},tasks};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet,HashMap,HashSet},path::Path,sync::atomic::AtomicBool};
pub mod xml;
pub mod portal;
mod playlist;
pub use playlist::parse;
pub const VLC:&str="VLC/3.0.0 LibVLC/3.0.0";
const INVALID:&str="This playlist could not be read. Check the address, format and access.";
pub fn seconds()->i64{(crate::model::now()/1000)as i64}
fn java_hash(s:&str)->String{format!("{:x}",s.encode_utf16().fold(0u32,|h,c|h.wrapping_mul(31).wrapping_add(c as u32)))}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize,Default)]
pub enum Kind{#[default]Playlist,File,Xml,Xtream,Stalker}
impl Kind{
    pub fn label(self)->&'static str{match self{
        Self::Playlist=>"M3U address",Self::File=>"M3U file",Self::Xml=>"XMLTV guide",
        Self::Xtream=>"Xtream",Self::Stalker=>"Stalker portal"
    }}
}
#[derive(Clone,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default)]
pub struct Feed{
    pub id:String,pub name:String,pub kind:Kind,pub address:String,pub user:String,pub password:String,pub device:String,pub enabled:bool
}
impl Feed{
    pub fn prepare(&mut self)->Result<()>{
        self.name=self.name.trim().chars().take(100).collect();
        if self.kind!=Kind::File{
            self.address=self.address.trim().into();
            let url=net::endpoint(&self.address)?;
            if self.name.is_empty(){self.name=url.host_str().unwrap_or("Playlist").into()}
        }
        match self.kind{
            Kind::Xtream=>{
                self.address=self.address.split("/player_api.php").next().unwrap_or("").trim_end_matches('/').into();
                if self.user.trim().is_empty()||self.password.is_empty(){return Err("Enter your Xtream username and password.".into())}
                self.id="provider:xtream".into()
            }
            Kind::Stalker=>{
                self.device=self.device.trim().to_ascii_uppercase();
                if self.device.len()!=17||self.device.split(':').count()!=6||self.device.split(':').any(|s|s.len()!=2||!s.bytes().all(|c|c.is_ascii_hexdigit())){
                    return Err("Use the six pairs of your portal MAC address.".into())
                }
                self.id="provider:stalker".into()
            }
            Kind::File if self.address.trim().is_empty()=>return Err("Choose a playlist file first.".into()),
            Kind::File|Kind::Playlist|Kind::Xml if self.id.is_empty()=>{
                self.id=format!("{}:{}:0",if self.kind==Kind::Xml{"epg"}else{"playlist"},java_hash(&self.address));
            }
            _=>{}
        }
        if self.name.is_empty(){self.name=self.kind.label().into()}
        Ok(())
    }
    pub fn locator(&self)->String{
        // Display names never expose any path, query or account credentials.
        if self.kind==Kind::File{return "Local copy".into()}
        url::Url::parse(&self.address).ok().and_then(|u|u.host_str().map(str::to_owned)).unwrap_or_else(||"Check address".into())
    }
}
fn records(blob:&str)->Vec<Vec<String>>{
    blob.split('\u{1e}').filter(|s|!s.trim().is_empty()).map(|r|
        r.split('\u{1f}').map(|v|v.replace("%1F","\u{1f}").replace("%1E","\u{1e}").replace("%25","%")).collect()).collect()
}
pub fn migrate(p:&mut Profile,properties:&Properties)->Result<()>{
    let get=|k:&str|properties.get(&format!("{}_{}",k,p.slot)).map_or("",String::as_str);
    for row in records(get("playlists_blob")){
        if row.len()<4||row[0].is_empty(){return Err(INVALID.into())}
        let kind=match row[2].as_str(){"Url"=>Kind::Playlist,"LocalFile"=>Kind::File,_=>continue};
        p.feeds.push(Feed{id:row[0].clone(),name:row[1].clone(),kind,address:row[3].clone(),enabled:row.get(4).is_none_or(|s|s!="false"),..Default::default()})
    }
    if p.feeds.is_empty()&&!get("playlist_url").is_empty(){
        let address=get("playlist_url").to_owned();
        p.feeds.push(Feed{id:format!("playlist:{}:0",java_hash(&address)),name:"M3U playlist".into(),address,enabled:true,..Default::default()})
    }
    for row in records(get("epg_sources_blob")){
        if row.len()<3{return Err(INVALID.into())}
        p.feeds.push(Feed{id:row[0].clone(),name:row[1].clone(),kind:Kind::Xml,address:row[2].clone(),enabled:row.get(3).is_none_or(|s|s!="false"),..Default::default()})
    }
    for (key,kind) in [("xtream_settings",Kind::Xtream),("stalker_settings",Kind::Stalker)]{
        let raw=get(key);
        if raw.is_empty(){continue}
        let fields:Vec<String>=serde_json::from_str(raw).map_err(|_|INVALID)?;
        if fields.first().is_none_or(|s|s.is_empty()){continue}
        let mac=usize::from(kind==Kind::Stalker);
        let part=|n:usize|fields.get(n).cloned().unwrap_or_default();
        p.feeds.push(Feed{id:if mac==1{"provider:stalker"}else{"provider:xtream"}.into(),name:kind.label().into(),
            address:part(0),device:if mac==1{part(1)}else{String::new()},user:part(1+mac),password:part(2+mac),enabled:part(3+mac)!="false",kind})
    }
    p.favourites=get("favorite_channel_ids_blob").lines().filter(|s|!s.is_empty()).map(str::to_owned).collect();
    p.recent=get("recent_channel_ids").lines().filter(|s|!s.is_empty()).take(30).map(str::to_owned).collect();
    if p.recent.is_empty()&&!get("last_watched_channel_id").is_empty(){p.recent.push(get("last_watched_channel_id").into())}
    Ok(())
}
#[derive(Clone,Default,Serialize,Deserialize)]
pub struct Channel{
    pub id:String,pub name:String,pub owner:String,pub group:String,pub station:String,pub url:String,pub logo:String,
    pub headers:Vec<(String,String)>,pub command:String,
}
impl Channel{
    pub fn source(&self)->Source{
        Source{name:self.name.clone(),detail:self.group.clone(),uri:self.url.clone(),headers:self.headers.clone(),provider:self.owner.clone(),..Default::default()}
    }
    pub fn searchable(&self)->String{format!("{} {} {}",self.name,self.group,self.station).to_lowercase()}
}
#[derive(Clone,PartialEq,Default,Debug,Serialize,Deserialize)]
pub struct Show{pub start:i64,pub end:i64,pub title:String,pub category:String,pub description:String,pub art:String}
impl Show{
    pub fn airing(&self,now:i64)->bool{self.start<=now&&now<self.end}
    pub fn progress(&self,now:i64)->f32{if self.end<=self.start{0.}else{((now-self.start)as f32/(self.end-self.start)as f32).clamp(0.,1.)}}
    pub fn hours(&self)->String{format!("{} – {}",clock(self.start),clock(self.end))}
}
pub fn clock(unix:i64)->String{local(unix,false)}
pub fn dated(unix:i64)->String{local(unix,true)}
pub fn calendar_day(unix:i64)->String{
    let Some((utc,local))=clock_parts(unix)else{return String::new()};
    let (year,month,day)=local.map_or((utc.year()as u16,utc.month()as u16,utc.day()as u16),|t|(t.year,t.month,t.day));
    format!("{year:04}-{month:02}-{day:02}")
}
struct CivilTime { year: u16, month: u16, day: u16, weekday: u16, hour: u16, minute: u16 }
fn clock_parts(unix: i64) -> Option<(time::OffsetDateTime, Option<CivilTime>)> {
    let utc = time::OffsetDateTime::from_unix_timestamp(unix).ok()?;
    Some((utc, civil_time(utc)))
}
#[cfg(target_os = "macos")]
fn civil_time(utc: time::OffsetDateTime) -> Option<CivilTime> {
    let timestamp = utc.unix_timestamp();
    let mut out = std::mem::MaybeUninit::uninit();
    // SAFETY: localtime_r uses the caller's buffer and the offset at this instant.
    if unsafe { libc::localtime_r(&timestamp, out.as_mut_ptr()) }.is_null() { return None }
    let t = unsafe { out.assume_init() };
    Some(CivilTime { year: (t.tm_year + 1900).try_into().ok()?,
        month: (t.tm_mon + 1) as u16, day: t.tm_mday as u16,
        weekday: t.tm_wday as u16, hour: t.tm_hour as u16, minute: t.tm_min as u16 })
}
#[cfg(windows)]
fn civil_time(utc: time::OffsetDateTime) -> Option<CivilTime> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME,System::Time::SystemTimeToTzSpecificLocalTimeEx};
    let input=SYSTEMTIME{wYear:utc.year() as u16,wMonth:utc.month() as u16,wDay:utc.day().into(),wHour:utc.hour().into(),wMinute:utc.minute().into(),wSecond:utc.second().into(),..Default::default()};
    let mut out=SYSTEMTIME::default();
    // SAFETY: Windows reads and writes stack values synchronously. A null zone
    // selects the PC's time zone, including rules at the programme's own date.
    let success=unsafe{SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(),&input,&mut out)}!=0;
    success.then_some(CivilTime { year: out.wYear, month: out.wMonth, day: out.wDay,
        weekday: out.wDayOfWeek, hour: out.wHour, minute: out.wMinute })
}
fn local(unix:i64,day:bool)->String{
    let Some((utc,local))=clock_parts(unix)else{return "––:––".into()};
    let Some(out)=local else{return format!("{:02}:{:02} UTC",utc.hour(),utc.minute())};
    if day{
        let name=["Sun","Mon","Tue","Wed","Thu","Fri","Sat"][out.weekday.min(6)as usize];
        format!("{name} {}   {:02}:{:02}",out.day,out.hour,out.minute)
    }else{format!("{:02}:{:02}",out.hour,out.minute)}
}
#[derive(Clone,Default,Serialize,Deserialize)]
pub struct Snapshot{
    pub at:i64,pub channels:Vec<Channel>,pub shows:BTreeMap<String,Vec<Show>>,pub signatures:BTreeMap<String,String>,
    pub detected:BTreeMap<String,Vec<String>>,pub schedule_at:i64,
    #[serde(skip)]pub warnings:Vec<String>,#[serde(skip)]pub cached:bool
}
impl Snapshot{
    pub fn schedule(&self,id:&str)->&[Show]{self.shows.get(id).map_or(&[],Vec::as_slice)}
    pub fn on(&self,id:&str,now:i64)->(Option<&Show>,Option<&Show>){
        let list=self.schedule(id);let pivot=list.partition_point(|s|s.start<=now);
        let current=list[..pivot].iter().rev().find(|s|s.airing(now));
        (current,list[pivot..].iter().find(|s|current.is_none_or(|v|s.start>=v.end)))
    }
    pub fn aliases(&self,p:&Profile)->BTreeMap<String,String>{
        let mut links=BTreeMap::<String,Vec<&str>>::new();
        for ch in self.channels.iter().filter(|c|c.id.starts_with("m3u:")){links.entry(java_hash(&ch.url)).or_default().push(&ch.id)}
        p.favourites.iter().chain(&p.recent).filter_map(|id|{
            let hash=id.strip_prefix("live:")?.split(':').next()?;
            let targets=links.get(hash)?;
            (targets.len()==1).then(||(id.clone(),targets[0].to_string()))
        }).collect()
    }
}

pub fn signature(feeds:&[Feed],detect:bool)->String{
    let mut hash=Sha256::new();hash.update([detect as u8]);
    for f in feeds.iter().filter(|f|f.enabled){hash.update(serde_json::to_vec(f).unwrap_or_default())}
    format!("{:x}",hash.finalize())
}
fn signatures(feeds:&[Feed])->BTreeMap<String,String>{
    feeds.iter().filter(|f|f.enabled).map(|f|(f.id.clone(),signature(std::slice::from_ref(f),false))).collect()
}
fn xmltv(agent:&ureq::Agent,url:&str,channels:&[&Channel],now:i64,active:&AtomicBool)->Result<xml::Listing>{
    let url=net::endpoint(url)?;
    let response=agent.get(url.as_str()).header("Accept-Encoding","identity").call().map_err(net::failure)?;
    net::status(response.status().as_u16())?;
    xml::decode(response.into_body().into_reader(),channels,now,active)
}
pub fn channels(agent:&ureq::Agent,f:&Feed,active:&AtomicBool)->Result<(Vec<Channel>,Vec<String>)>{
    tasks::check(active)?;
    let result=match f.kind{
        Kind::Playlist=>{
            let raw=net::bytes(agent,&net::endpoint(&f.address)?,32*1024*1024)?;
            parse(f,std::str::from_utf8(&raw).map_err(|_|INVALID)?,active)
        }
        Kind::File=>parse(f,&f.address,active),
        Kind::Xtream=>portal::xtream(agent,f,active),
        Kind::Stalker=>portal::stalker(agent,f,active),
        Kind::Xml=>Err(INVALID.into())
    }?;
    if result.0.is_empty(){return Err("No channels were returned. Check your settings.".into())}
    Ok(result)
}
fn gap(saved:i64,now:i64,limit:i64)->bool{saved<=0||now<saved||now-saved>=limit}
fn limit_list(entries:&mut BTreeMap<String,Vec<Show>>)->Result<()>{
    let mut count=0;let mut size=0;
    for list in entries.values_mut(){
        count+=list.len();size+=list.iter().map(|s|s.title.len()+s.description.len()+s.category.len()+s.art.len()).sum::<usize>();
        if count>100_000||size>24*1024*1024{return Err("Too many programme listings. Select fewer sources.".into())}
        list.sort_by_key(|s|s.start);
    }
    Ok(())
}
fn schedule(agent:&ureq::Agent,active:&AtomicBool,feeds:&[Feed],detect:bool,out:&mut Snapshot,now:i64)->Result<()>{
    // Scope detected guides to their owners. Explicit shared guides are
    // considered only for stations that did not match a source-specific guide.
    let mut shared=vec![];let mut owned=BTreeMap::<String,Vec<String>>::new();
    if detect{
        for(owner,urls)in &out.detected{
            for url in urls{owned.entry(url.clone()).or_default().push(owner.clone())}
        }
        if let Some(f)=feeds.iter().find(|f|f.enabled&&f.kind==Kind::Stalker){
            match portal::programmes(agent,f,now,active){Ok(entries)=>out.shows=entries,Err(e)=>out.warnings.push(format!("Stalker guide. {e}"))}
        }
    }
    for f in feeds.iter().filter(|f|f.enabled&&f.kind==Kind::Xml){shared.push((f.address.clone(),Vec::new()))}
    let mut mapped=0;let mut size=0;
    for (url,owners)in owned.into_iter().chain(shared){
        tasks::check(active)?;
        let selected=out.channels.iter().filter(|c|!out.shows.contains_key(&c.id)&&(owners.is_empty()||owners.contains(&c.owner))).collect::<Vec<_>>();
        if selected.is_empty(){continue}
        match xmltv(agent,&url,&selected,now,active){
            Ok(guide)=>{
                for c in selected{
                    if let Some(list)=guide.matching(c){
                        mapped+=list.len();size+=list.iter().map(|s|s.title.len()+s.description.len()+s.category.len()+s.art.len()).sum::<usize>();
                        if mapped>100000||size>24*1024*1024{return Err("The guide exceeds the saved programme limit.".into())}
                        out.shows.insert(c.id.clone(),list.to_vec());
                    }
                }
            }
            Err(e)=>out.warnings.push(format!("Programme guide. {e}"))
        }
    }
    limit_list(&mut out.shows)
}
fn cache(root:&Path,slot:u8)->std::path::PathBuf{root.join(format!("guide-{slot}.cache"))}
pub fn forget(root:&Path,slot:u8)->Result<()>{
    let path=cache(root,slot);
    if path.try_exists().map_err(|_|INVALID)?{std::fs::remove_file(path).map_err(|_|"Close the programme guide and try again.")?}
    Ok(())
}
/// Hand the exact checked lineup to the refresh worker once. Discard it if
/// another edit has since replaced the feed or disabled the source.
pub struct Verified {pub feed:Feed, lineup:Option<(Vec<Channel>,Vec<String>)>}
pub fn load(root:&Path,slot:u8,feeds:&[Feed],detect:bool,force:bool,active:&AtomicBool,mut checked:Option<Verified>)->Result<Snapshot>{
    let now=seconds();
    let key=signature(feeds,detect);
    let enabled=feeds.iter().filter(|f|f.kind!=Kind::Xml&&f.enabled).collect::<Vec<_>>();
    if enabled.is_empty(){return Ok(Snapshot::default())}
    let path=cache(root,slot);
    let (prior,mut old):(String,Snapshot)=crate::storage::read_cache(&path).unwrap_or_default();
    let same=prior==key;
    let need_channels=force||!same||gap(old.at,now,86400);
    if !need_channels&&!gap(old.schedule_at,now,43200){
        old.cached=true;return Ok(old)
    }
    let agent=net::client(180);
    let mut out=Snapshot{signatures:signatures(feeds),..Default::default()};
    if need_channels{
        for f in enabled{
            tasks::check(active)?;
            let supplied=checked.as_mut().filter(|v|v.feed==*f).and_then(|v|v.lineup.take());
            match supplied.map_or_else(||channels(&agent,f,active),Ok){
                Ok((mut list,urls))=>{
                    out.channels.append(&mut list);out.detected.insert(f.id.clone(),urls);
                }
                Err(e)=>{
                    out.warnings.push(format!("{}. {e}",f.name));
                    if old.signatures.get(&f.id)==out.signatures.get(&f.id){
                        out.channels.extend(old.channels.iter().filter(|c|c.owner==f.id).cloned());
                        if let Some(urls)=old.detected.get(&f.id){out.detected.insert(f.id.clone(),urls.clone());}
                        out.cached=true;
                    }
                }
            }
            if out.channels.len()>50_000{return Err("The combined playlist exceeds 50,000 channels.".into())}
        }
        if out.warnings.is_empty(){out.at=now}else if same{out.at=old.at}
    }else{
        out.channels=std::mem::take(&mut old.channels);
        out.detected=std::mem::take(&mut old.detected);out.at=old.at;out.cached=true
    }
    if out.channels.is_empty(){return Err(out.warnings.into_iter().next().unwrap_or_else(||INVALID.into()))}
    let warnings=out.warnings.len();
    schedule(&agent,active,feeds,detect,&mut out,now)?;
    if out.warnings.len()==warnings{out.schedule_at=now}
    else if same{
        out.schedule_at=old.schedule_at;
        for c in &out.channels{
            if !out.shows.contains_key(&c.id)&&let Some(mut list)=old.shows.remove(&c.id){
                list.retain(|s|s.end>=now-10800&&s.start<=now+172800);
                out.shows.insert(c.id.clone(),list);out.cached=true
            }
        }
    }
    tasks::check(active)?;
    if crate::storage::write_cache(&path,&(key,&out)).is_err(){out.warnings.push("Couldn't save the offline guide. Check free space.".into())}
    Ok(out)
}


pub fn validate_media(ch:&Channel)->Result<()>{
    let _=net::endpoint(&ch.url)?;
    Ok(())
}
pub fn test_feed(agent:&ureq::Agent,feed:Feed,active:&AtomicBool,stations:&[Channel])->Result<Verified>{
    let lineup=if feed.kind==Kind::Xml{
        let list=stations.iter().collect::<Vec<_>>();
        xmltv(agent,&feed.address,&list,seconds(),active)?;
        None
    }else{
        let data=channels(agent,&feed,active)?;
        if feed.enabled&&data.0.len()+stations.iter().filter(|c|c.owner!=feed.id).count()>50_000{
            return Err("More than 50,000 channels. Disable another source before saving this one.".into())
        }
        Some(data)
    };
    tasks::check(active)?;
    Ok(Verified{feed,lineup})
}

