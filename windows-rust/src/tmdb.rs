//! TMDB v3 data and the existing Home feeds. Never send the TMDB key to
//! artwork or list services. Only the isolated review may change origins.
use crate::{guide,labels::{GENRES,NETWORKS,SHELVES},model::*,net,prefs::Key,storage::Result,tasks};
use serde::{Serialize,Deserialize};
use serde_json::Value as V;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,Mutex,atomic::AtomicBool},time::{Duration,Instant}};
use time::{Date,macros::format_description};

mod discovery;
mod metadata;
mod stills;
pub mod starter;
pub fn home_enabled(d:&Data)->bool{configured(d)||starter::active(d)}
pub mod lists;
pub use discovery::{Page,Row,Section,Directory,apply,clear,refresh,Cache};
pub use metadata::{Choices,Details,Extras,apply_details,eligible,reviews_enabled};
const INVALID:&str="TMDB returned incomplete data. Try again.";
const AUTH:&str="Check your TMDB key or read access token.";
const HOUR:u64=60*60*1000;
pub const CREDENTIAL:&str="tmdb_api_key";
/// Apply the data change in the same durable transaction as the editor.
/// Display preferences should not invalidate weekly membership or artwork
/// reads. Changes to language or eligibility also change discovery rows.
pub fn update_scope(data:&mut Data,details_only:bool){
    if let Ok(client)=Client::from_data(data){
        let scope=client.scope(data);
        let p=data.active_mut();
        if p.discovery.scope!=scope{refresh(p,&scope)}
        else if details_only{
            discovery::clear_details(p);
            crate::providers::prune(p)
        }
    }
}
// The local preview handoff is the only source of a household default.
// Never copy keys to another viewer, inherit a bearer token, or use a
// profile's add-ons, tracking account or cached titles for discovery.
const OPT_OUT:&str="kinno.discovery.private.v1";
fn home_default(d:&Data)->Option<&str>{
    let viewer=d.active();
    let account=viewer.account.as_ref()?;
    if viewer.needs_pin()||!viewer.admitted||!viewer.identity.accepts(account)
        ||viewer.identity.remote_index.is_none()||viewer.identity.remote_id.is_empty()
        ||account.device.is_empty()||account.user.is_empty()
        ||!(account.official()||net::isolated()&&account.base.starts_with("http://127.0.0.1:")){return None}
    let mut candidates=d.profiles.iter().filter(|other|{
        !other.locked&&other.slot!=viewer.slot&&other.identity.accepts(account)
        &&other.identity.remote_index.is_some()&&other.identity.remote_index!=viewer.identity.remote_index
        &&!other.identity.remote_id.is_empty()&&other.identity.remote_id!=viewer.identity.remote_id
        &&other.account.as_ref().is_some_and(|a|a.user==account.user&&a.device==account.device&&a.base==account.base&&a.client==account.client)
        &&other.settings.get(crate::storage::discovery::USED).is_some_and(|v|v=="true")
        &&!other.settings.contains_key(OPT_OUT)
    });
    let source=candidates.next()?;
    if candidates.next().is_some(){return None}
    let key=source.settings.get(CREDENTIAL)?.trim();
    (key.len()==32&&key.bytes().all(|b|b.is_ascii_hexdigit())).then_some(key)
}
fn access(d:&Data)->Option<&str>{
    let p=d.active();
    if let Some(v)=p.settings.get(CREDENTIAL){return (!v.trim().is_empty()).then_some(v)}
    if p.settings.contains_key(OPT_OUT)||p.settings.contains_key(crate::storage::discovery::USED){return None}
    home_default(d)
}
pub fn configured(d:&Data)->bool{access(d).is_some()}
pub fn using_default(d:&Data)->bool{!d.active().settings.contains_key(CREDENTIAL)&&configured(d)}
pub fn can_restore_default(d:&Data)->bool{
    !d.active().settings.contains_key(CREDENTIAL)&&d.active().settings.contains_key(OPT_OUT)&&!d.active().settings.contains_key(crate::storage::discovery::USED)&&(home_default(d).is_some()||starter::eligible(d))
}
pub fn use_home_default(d:&mut Data)->Result<()>{
    if !can_restore_default(d){return Err(AUTH.into())}
    d.active_mut().settings.remove(OPT_OUT);
    update_scope(d,false);
    Ok(())
}
pub fn set_private_key(d:&mut Data,key:&str){
    let p=d.active_mut();
    if p.settings.contains_key(crate::storage::discovery::USED){
        p.settings.insert(OPT_OUT.into(),"true".into());
    }
    p.settings.insert(CREDENTIAL.into(),key.into());
}
pub fn disconnect(d:&mut Data){
    let p=d.active_mut();
    p.settings.remove(CREDENTIAL);
    p.settings.insert(OPT_OUT.into(),"true".into());
    clear(p);
}
pub fn language(d:&Data)->&str{Key::TmdbLanguage.value(d)}

/// Match the desktop import's underscore handling, including region and
/// script tags absent from the media track language list.
pub fn locale(value:&str)->Option<String>{
    let input=value.trim().replace('_',"-");
    let mut parts=input.split('-').peekable();
    let lang=parts.next()?;
    let alpha=|s:&str|s.bytes().all(|b|b.is_ascii_alphabetic());
    if !matches!(lang.len(),2|3)||!alpha(lang){return None}
    let mut v=lang.to_ascii_lowercase();
    if let Some(&script)=parts.peek().filter(|s|s.len()==4&&alpha(s)){
        v.push('-');v.push_str(&script[..1].to_ascii_uppercase());v.push_str(&script[1..].to_ascii_lowercase());
        parts.next();
    }
    if let Some(region)=parts.next(){
        if !(region.len()==2&&alpha(region)||region.len()==3&&region.bytes().all(|b|b.is_ascii_digit())){return None}
        v.push('-');v.push_str(&region.to_ascii_uppercase());
    }
    parts.next().is_none().then_some(v)
}
pub fn project_language(settings:&mut crate::storage::Properties){
    if let Some(v)=settings.get_mut(Key::TmdbLanguage.spec().id)&&let Some(valid)=locale(v){*v=valid;}
}
fn local_origin()->Result<Option<String>>{
    if !net::isolated(){return Ok(None)}
    let port=std::env::var("KINNO_TMDB_FIXTURE").ok().and_then(|v|v.parse::<u16>().ok()).filter(|&port|port>0)
        .ok_or("No local metadata service is running.")?;
    Ok(Some(format!("http://127.0.0.1:{port}")))
}
pub fn today()->String{guide::calendar_day((now()/1000)as i64)}
pub fn date(value:&str)->&str{
    if value.len()==10&&Date::parse(value,format_description!("[year]-[month]-[day]")).is_ok(){value}else{""}
}
pub fn number(v:&V)->Option<u32>{
    let n=if let Some(n)=v.as_str(){n.parse::<u32>().ok()?}else{v.as_u64()?.try_into().ok()?};
    (n>0).then_some(n)
}
fn text<'a>(v:&'a V,k:&str)->&'a str{v[k].as_str().unwrap_or_default().trim()}
fn label(v:&V,key:&str)->String{
    let raw=text(v,key);
    if raw.contains("://"){return String::new()}
    raw.chars().filter(|c|!c.is_control()).take(300).collect()
}
fn list<'a>(v:&'a V,k:&str)->&'a[V]{v[k].as_array().map_or(&[],Vec::as_slice)}
fn names(v:&V,k:&str)->Vec<String>{
    list(v,k).iter().map(|e|label(e,"name")).filter(|s|!s.is_empty()).take(32).collect()
}
fn api_kind(kind:&str)->&'static str{if kind=="movie"{"movie"}else{"tv"}}
fn kind_for(id:&str)->Option<&'static str>{match id{"movie"=>Some("movie"),"tv"|"show"=>Some("series"),_=>None}}
pub fn tmdb_id(key:&str)->Option<u32>{key.strip_prefix("tmdb:")?.parse().ok().filter(|&n|n>0)}
pub fn imdb(v:&str)->bool{v.len()>2&&v.len()<22&&v.starts_with("tt")&&v[2..].bytes().all(|b|b.is_ascii_digit())}
fn rate_limit()->Result<()>{
    if net::isolated(){return Ok(())}
    static PACE:Mutex<Option<Instant>>=Mutex::new(None);
    let target={
        let mut next=PACE.lock().map_err(|_|INVALID)?;
        let instant=Instant::now();
        let target=next.unwrap_or(instant).max(instant);
        *next=Some(target+Duration::from_millis(50));target
    };
    std::thread::sleep(target.saturating_duration_since(Instant::now()));
    Ok(())
}
#[derive(Clone)]
pub struct Client{key:String,lang:String,service:String,art:String,feed:Option<String>}
impl Client{
    pub fn new(key:&str,lang:&str)->Result<Self>{
        let key=key.trim().strip_prefix("Bearer ").unwrap_or(key.trim()).trim();
        if key.is_empty()||key.len()>4096||!key.bytes().all(|b|b.is_ascii_alphanumeric()||b"-._".contains(&b)){return Err(AUTH.into())}
        let local=local_origin()?;
        Ok(Self{key:key.into(),lang:lang.into(),
            service:local.as_ref().map_or_else(||"https://api.themoviedb.org/3".into(),|s|format!("{s}/3")),
            art:local.as_ref().map_or_else(||"https://image.tmdb.org/t/p".into(),|s|format!("{s}/img")),feed:local})
    }
    pub fn from_data(d:&Data)->Result<Self>{
        Self::new(access(d).ok_or(AUTH)?,language(d))
    }
    pub fn scope(&self,d:&Data)->String{
        let mut h=Sha256::new();
        for field in [&self.key,&self.lang,&self.service]{h.update(field.as_bytes());h.update([0]);}
        h.update([d.active().slot, Key::Upcoming.on(d)as u8]);
        format!("{:x}",h.finalize())
    }
    pub fn validate(&self,agent:&ureq::Agent)->Result<()>{
        let v=self.get(agent,"configuration",&[])?.ok_or(AUTH)?;
        if !v["images"].is_object(){return Err(INVALID.into())}
        Ok(())
    }
    fn get(&self,agent:&ureq::Agent,path:&str,pairs:&[(&str,&str)])->Result<Option<V>>{
        if path.starts_with('/')||path.contains("..")||!path.bytes().all(|b|b.is_ascii_alphanumeric()||b"/_-".contains(&b)){return Err(INVALID.into())}
        let mut u=net::endpoint(&format!("{}/{path}",self.service))?;
        let bearer=self.key.contains('.');
        if !bearer{u.query_pairs_mut().append_pair("api_key",&self.key);}
        if path!="configuration"{u.query_pairs_mut().append_pair("language",&self.lang);}
        u.query_pairs_mut().extend_pairs(pairs);
        let mut request=agent.get(u.as_str()).header("Accept","application/json");
        if bearer{request=request.header("Authorization",format!("Bearer {}",self.key))}
        rate_limit()?;
        let mut reply=request.call().map_err(net::failure)?;
        match reply.status().as_u16(){
            401|403=>return Err(AUTH.into()),
            404=>return Ok(None),
            other=>net::status(other)?
        }
        let raw=reply.body_mut().with_config().limit(8*1024*1024).read_to_vec().map_err(|_|INVALID)?;
        let v:V=serde_json::from_slice(&raw).map_err(|_|INVALID)?;
        if !v.is_object()||v["success"]==false{return Err(INVALID.into())}
        Ok(Some(v))
    }
    fn image(&self,path:&str,size:&str)->String{
        if !path.starts_with('/')||path.len()<3||path.len()>240||!path.bytes().skip(1).all(|b|b.is_ascii_alphanumeric()||b"-_.".contains(&b))||path.contains(".."){return String::new()}
        format!("{}/{size}{path}",self.art)
    }
    fn preview(&self,kind:&str,item:&V)->Option<Title>{self.preview_item(kind,item,true)}
    fn preview_item(&self,kind:&str,item:&V,require_poster:bool)->Option<Title>{
        let id=number(&item["id"])?;
        if item["adult"]==true{return None}
        let name=["title","name","original_title","original_name"].iter().map(|k|label(item,k)).find(|s|!s.is_empty())?;
        let mut poster=self.image(text(item,"poster_path"),"w500");
        let art=self.image(text(item,"backdrop_path"),"w1280");
        if poster.is_empty(){poster=self.image(text(item,"backdrop_path"),"w780")}
        if require_poster&&poster.is_empty(){return None}
        let day=date(text(item,if kind=="movie"{"release_date"}else{"first_air_date"}));
        let mut external_ids=vec![];
        for v in [text(item,"imdb_id"),text(&item["external_ids"],"imdb_id")]{
            if imdb(v){external_ids.push(v.into());break}
        }
        if let Some(tvdb)=number(&item["external_ids"]["tvdb_id"]){external_ids.push(format!("tvdb:{tvdb}"))}
        Some(Title{id:format!("tmdb:{id}"),name,kind:kind.into(),poster,art,year:day.chars().take(4).collect(),
            released:day.into(),description:text(item,"overview").chars().take(4096).collect(),provider:"tmdb".into(),
            external_ids,original_language:label(item,"original_language"),genres:names(item,"genres"),networks:names(item,"networks"),..Default::default()})
    }
    pub fn search(&self,agent:&ureq::Agent,query:&str)->Result<Vec<Title>>{
        let data=self.get(agent,"search/multi",&[("include_adult","false"),("query",query)])?.ok_or(INVALID)?;
        Ok(data["results"].as_array().ok_or(INVALID)?.iter().take(80).filter_map(|e|self.preview(kind_for(text(e,"media_type"))?,e)).collect())
    }
    // Only verify a public catalog ID. No title text or viewing data is sent.
    pub fn catalog_imdb(&self,agent:&ureq::Agent,movie:bool,id:u32)->Result<Option<String>>{
        let kind=if movie{"movie"}else{"tv"};
        let Some(data)=self.get(agent,&format!("{kind}/{id}/external_ids"),&[])? else{return Ok(None)};
        if number(&data["id"])!=Some(id){return Err(INVALID.into())}
        let key=text(&data,"imdb_id");
        Ok(imdb(key).then(||key.to_owned()))
    }
}
pub const NOTICE:&str="This product uses the TMDB API but is not endorsed or certified by TMDB.";
