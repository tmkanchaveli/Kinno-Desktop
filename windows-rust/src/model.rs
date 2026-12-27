use std::{collections::{BTreeMap,BTreeSet},time::{SystemTime,UNIX_EPOCH}};
use serde::{Serialize,Deserialize};
use serde_json::Value;
use crate::storage::{Legacy,Properties,Result};
pub fn now()->u64{SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64}
pub fn time(s:f64)->String{let s=s.max(0.) as u64;if s>=3600{format!("{}:{:02}:{:02}",s/3600,(s/60)%60,s%60)}else{format!("{}:{:02}",s/60,s%60)}}
const MALFORMED:&str="The imported preferences are incomplete or invalid. Keep the original files and check the copy.";
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Source{
    #[serde(skip)] pub info_hash:String,
    #[serde(skip)] pub plugin_id:String,
    #[serde(skip)] pub badge_inputs:Vec<String>,
    #[serde(skip)] pub peer:Option<crate::peer::Candidate>,
    #[serde(skip)] pub debrid:Option<crate::integrations::debrid::Candidate>,
    #[serde(skip)] pub server:Option<crate::servers::Candidate>,
    pub name:String,pub detail:String,pub uri:String,pub headers:Vec<(String,String)>,pub group:String,
    pub subtitles:Vec<String>,pub remote:Vec<crate::subtitles::Caption>,pub provider:String,pub video_hash:String,pub video_size:u64,pub filename:String,
}
impl Source{
    pub fn file(path:&std::path::Path)->Self{
        let uri=path.to_string_lossy().to_string();
        Self{uri,name:crate::device_text!("On this ").into(),detail:path.file_name().unwrap_or_default().to_string_lossy().into_owned(),provider:"local".into(),..Default::default()}
    }
    pub fn available(&self)->bool{
        if self.server.is_some(){return true}
        if self.uri.starts_with("https://")||self.uri.starts_with("http://"){return true}
        std::path::Path::new(&self.uri).is_file()
    }
}
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Episode{
    #[serde(skip_serializing_if="String::is_empty")] pub rating:String,
    pub id:String,pub season:u32,pub number:u32,pub title:String,pub overview:String,pub art:String,pub released:String,pub sources:Vec<Source>,pub unavailable:bool
}
impl Episode{
    pub fn score(value:&serde_json::Value)->Option<String>{
        let n=value.as_f64().or_else(||value.as_str()?.trim().parse().ok())?;
        (n>0.0 && n<=10.0).then(||format!("{n:.1}"))
    }
    pub fn code(&self)->String{if self.number==0{String::new()}else{format!("S{} E{}",self.season,self.number)}}
    pub fn label(&self)->String{format!("{}  {}",self.code(),self.title).trim().to_owned()}
}
pub const DETAIL_VERSION:u8=2;
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Title{
    #[serde(skip_serializing_if="crate::home_preferences::Artwork::is_empty")]pub home_art:crate::home_preferences::Artwork,
    pub server:Option<crate::servers::Item>,
    #[serde(skip_serializing_if="Vec::is_empty")]pub external_ids:Vec<String>,
    #[serde(skip_serializing_if="Option::is_none")]pub tracker_origin:Option<crate::integrations::Provider>,
    pub id:String,pub kind:String,pub name:String,pub description:String,pub year:String,
    pub poster:String,pub art:String,pub genres:Vec<String>,pub networks:Vec<String>,pub episodes:Vec<Episode>,
    #[serde(skip_serializing_if="Vec::is_empty")]pub studios:Vec<String>,
    #[serde(skip_serializing_if="String::is_empty")]pub certification:String,
    #[serde(skip_serializing_if="String::is_empty")]pub country:String,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub cast_photos:BTreeMap<String,String>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub cast_roles:BTreeMap<String,String>,
    #[serde(skip_serializing_if="Option::is_none")]pub detail_version:Option<u8>,
    #[serde(skip_serializing_if="Vec::is_empty")]pub writer:Vec<String>,
    #[serde(skip_serializing_if="Vec::is_empty")]pub creator:Vec<String>,
    pub provider:String,pub trailer:String,pub original_language:String,pub rating:String,pub runtime:String,pub cast:Vec<String>,pub director:Vec<String>,pub released:String,pub metadata:bool,
}
impl Title{
    // A pre-upgrade detail may have discarded credits and video IDs. Refresh
    // it lazily, without dropping the available episodes if the request fails.
    pub fn needs_metadata(&self)->bool{
        !self.metadata||self.detail_version.unwrap_or(0)<DETAIL_VERSION&&(self.provider=="starter"||self.provider.starts_with("addon-"))
    }
    pub fn key(&self)->String{format!("{}:{}",self.kind,self.id)}
    pub fn episode_key(&self,ep:&Episode)->String{format!("{}|{}",self.key(),ep.id)}
    /// A TMDB series may also have synced or add-on progress under its IMDb ID.
    /// Require an explicit, unambiguous link. Don't match titles by name.
    pub fn linked_series(&self)->Option<&str>{
        if self.kind!="series"||self.server.is_some()||crate::tmdb::tmdb_id(&self.id).is_none(){return None}
        let mut ids=self.external_ids.iter().filter(|id|crate::tmdb::imdb(id));
        let id=ids.next()?;
        ids.all(|other|other==id).then_some(id)
    }
    pub fn linked_episode(&self,e:&Episode)->Option<&str>{
        let id=self.linked_series()?;
        (e.id==format!("{id}:{}:{}",e.season,e.number)).then_some(id)
    }
    /// Read through to the same video only. Keep both storage and sync keys
    /// intact, including explicit resets that supersede older positions.
    pub fn episode_progress<'a>(&self,p:&'a Profile,e:&Episode)->Option<&'a Progress>{
        let own=p.progress.get(&self.episode_key(e));
        let Some(id)=self.linked_episode(e) else{return own};
        let linked=p.progress.get(&format!("series:{id}|{}",e.id));
        if linked.map(|v|v.updated_ms)>own.map(|v|v.updated_ms){linked}else{own}
    }
    pub fn local(path:&std::path::Path)->Result<Self>{
        use sha2::{Sha256,Digest};
        let path=path.canonicalize().map_err(|_|"The file is missing. Locate it and try again.")?;
        if !path.is_file(){return Err("Choose a video file.".into())}
        let id=format!("local-{:x}",Sha256::digest(path.to_string_lossy().as_bytes()));
        let name=path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let cover=["jpg","png","webp"].into_iter().map(|ext|path.with_extension(ext)).find(|p|p.is_file()).map(|p|p.to_string_lossy().into_owned()).unwrap_or_default();
        let mut source=Source::file(&path);
        for ext in ["srt","vtt","ass","ssa"]{
            let sub=path.with_extension(ext);
            if sub.is_file(){source.subtitles.push(sub.to_string_lossy().into_owned())}
        }
        let episode=Episode{id:id.clone(),title:name.clone(),sources:vec![source],..Default::default()};
        Ok(Self{id,name,provider:"local".into(),kind:"movie".into(),art:cover.clone(),poster:cover,episodes:vec![episode],..Default::default()})
    }
    /// Continue Watching can show a future release. Playback entry points
    /// use the same history but may only target a released episode.
    pub fn watching_index(&self,profile:&Profile)->usize{
        self.continuation(profile,profile.settings.get("show_unaired_next_up").is_none_or(|v|v!="false"))
    }
    pub fn resume_index(&self,profile:&Profile)->usize{self.continuation(profile,false)}
    fn continuation(&self,p:&Profile,upcoming:bool)->usize{
        let prefer_furthest=p.settings.get("upNextFromFurthestEpisode").is_none_or(|v|v!="false");
        let mut newest=None;
        let mut furthest=None;
        let mut partial=None;
        for (i,e) in self.episodes.iter().enumerate(){
            let Some(value)=self.episode_progress(p,e)else{continue};
            if !value.completed&&value.position_ms==0{continue}
            let order=(value.updated_ms,e.season,e.number,value.position_ms,value.completed,i);
            newest=Some(newest.map_or(order,|prev|std::cmp::max(prev,order)));
            if prefer_furthest&&!value.completed&&e.season>0&&e.number>0{
                partial=Some(partial.map_or(order,|prev|std::cmp::max(prev,order)));
            }
            if prefer_furthest&&value.completed&&e.season>0&&e.number>0{
                let order=(e.season,e.number,value.updated_ms,i);
                furthest=Some(furthest.map_or(order,|prev|std::cmp::max(prev,order)));
            }
        }
        let Some((_,_,_,_,completed,index))=newest else{
            if upcoming&&let Some(i)=self.episodes.iter().position(|e|e.season==1&&e.number==1){return i}
            return self.episodes.iter().position(|e|!e.unavailable&&e.season>0)
                .or_else(||self.episodes.iter().position(|e|!e.unavailable)).unwrap_or(0);
        };
        if !completed{return index}
        // Rewatching an earlier episode must not move a later resume back.
        // A newer completion beyond the resume still supersedes it, even
        // when a subsequent rewatch was the most recent event.
        if let Some((when,season,number,_,_,resume))=partial
            && (self.episodes[index].season,self.episodes[index].number)<(season,number)
            && !self.episodes.iter().any(|e| (e.season,e.number)>=(season,number)
                && self.episode_progress(p,e).is_some_and(|v|v.completed&&v.updated_ms>when))
        {
            return resume
        }
        let i=furthest.map_or(index,|(_,_,_,i)|i);
        let last=&self.episodes[i];
        if last.number==0{
            return self.episodes.iter().enumerate().skip(i+1)
                .find(|(_,e)|!e.unavailable).map_or(i,|(n,_)|n)
        }
        self.episodes.iter().enumerate()
            .filter(|(_,e)|e.season>0&&e.number>0&&(e.season,e.number)>(last.season,last.number)
                &&(upcoming||!e.unavailable))
            .min_by_key(|(_,e)|(e.season,e.number)).map_or(i,|(n,_)|n)
    }
}
#[derive(Clone,PartialEq,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Progress{
    pub position_ms:u64,pub duration_ms:u64,pub updated_ms:u64,pub completed:bool,pub source_identity:String,
}
impl Progress{
    pub fn resume(&self)->f64{if self.completed{0.}else{self.position_ms as f64/1000.}}
    pub fn from_playback(position:f64,duration:Option<f64>,ended:bool,identity:String)->Option<Self>{
        if !position.is_finite()||position<0.0{return None}
        let duration=duration.filter(|d|d.is_finite()&&*d>0.);
        let duration_ms=duration.map_or(0,|x|(x*1000.).round() as u64);
        if (1..121_000).contains(&duration_ms)||position<1.&& !ended{return None}
        let position_ms=(position*1000.).round() as u64;
        let position_ms=if duration_ms>0{position_ms.min(duration_ms)}else{position_ms};
        let completed=ended||duration_ms>0&&(position_ms as f64/duration_ms as f64)>=0.90;
        Some(Self{position_ms,duration_ms,updated_ms:now(),completed,source_identity:identity})
    }
}
#[derive(Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Addon{#[serde(skip_serializing_if="String::is_empty")]pub logo:String,pub manifest:String,pub id:String,pub name:String,pub enabled:bool,pub resources:Vec<crate::providers::Resource>,pub catalogs:Vec<crate::providers::Catalog>,pub configurable:bool,pub version:String,pub alias:String,pub needs_setup:bool}
#[derive(Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Shelf{
    pub id:String,pub title:String,pub kind:String,pub titles:Vec<String>,pub hidden:bool,pub exclude_hero:bool,
    pub source:String,pub catalog:String,pub more:bool,pub skip:usize,pub default_title:String,pub discovery:Option<usize>,pub duplicate:bool,
}
#[derive(Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Profile{
    pub account:Option<crate::service::Account>,
    pub tracking:crate::integrations::Tracking,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")] pub binge_groups:BTreeMap<String,crate::selection::Release>,
    pub plugins:crate::integrations::plugins::Plugins,
    pub downloads:Vec<crate::downloads::Item>,
    pub sports:crate::sports::Interests,pub feeds:Vec<crate::guide::Feed>,pub recent:Vec<String>,
    pub shelves:Vec<Shelf>,pub servers:Vec<crate::servers::Connection>,
    pub server_marks:BTreeMap<String,bool>,
    pub set_pages:BTreeMap<String,crate::sets::Page>,
    pub boxes:BTreeMap<String,crate::sets::Page>,
    #[serde(skip)] pub hits:Vec<Title>,
    /// Current and return pages. Never restore a navigation path across viewers.
    #[serde(skip)] pub open_titles:Vec<String>,
    #[serde(skip)] pub fetched:BTreeMap<String,Vec<Source>>,
    pub interrupted:Option<String>,pub hidden:BTreeSet<String>,
    pub replica:crate::sync::Replica,
    pub discovery:crate::tmdb::Directory,
    pub shuffle:BTreeMap<String,crate::shuffle::Settings>,
    pub identity:crate::profiles::Identity,
    #[serde(skip)] pub admitted:bool,
    #[serde(default,skip_serializing_if="Option::is_none")] pub peer_owner:Option<crate::peer::CacheOwner>,
    #[serde(skip)] pub viewer_lifetime:std::sync::Arc<()>,
    pub slot:u8,pub name:String,pub locked:bool,pub inherited_addons:bool,pub inherited_plugins:bool,
    pub settings:Properties,pub titles:Vec<Title>,pub progress:BTreeMap<String,Progress>,pub saved:BTreeSet<String>, pub history:Vec<String>,
    pub addons:Vec<Addon>,pub folders:BTreeMap<String,Vec<String>>,pub pending:BTreeSet<String>,
    pub conflicts:BTreeMap<String,Progress>,pub guides:Vec<String>,pub lists:Vec<String>,pub favourites:BTreeSet<String>,
    pub sources:BTreeMap<String,Vec<Source>>,pub overrides:BTreeMap<String,Properties>,
    #[serde(flatten)] pub extra:BTreeMap<String,Value>,
}
impl Profile{
    pub fn peer_scope(&self)->crate::storage::Result<Option<crate::peer::Scope>>{
        self.peer_owner.as_ref().map(|owner|crate::peer::scope(self.slot,owner)).transpose()
    }
    pub fn ensure_peer_scope(&mut self)->crate::storage::Result<crate::peer::Scope>{
        if self.needs_pin(){return Err("Unlock this profile first.".into())}
        if self.peer_owner.is_none(){self.peer_owner=Some(crate::peer::CacheOwner::new()?)}
        self.peer_scope()?.ok_or_else(||"Couldn't prepare a private cache for this profile.".into())
    }
    pub fn new(slot:u8,name:&str)->Self{
        Self{slot,name:name.into(),identity:crate::profiles::Identity::new(slot),..Default::default()}
    }
    pub fn needs_pin(&self)->bool{(self.locked||self.identity.remote_index.is_some())&&!self.admitted}
    pub fn add_title(&mut self,t:Title){
        if let Some(prev)=self.titles.iter_mut().find(|item|item.key()==t.key()){
            *prev=t
        }else{self.titles.push(t)}
    }
    pub fn record(&mut self,key:&str,value:Progress)->bool{
        if self.progress.get(key).is_some_and(|p|p.updated_ms>value.updated_ms||
            (p.position_ms==value.position_ms&&p.completed==value.completed&&p.duration_ms==value.duration_ms&&p.source_identity==value.source_identity)){return false}
        if (value.completed||value.position_ms>0)&&let Some((title,_))=key.split_once('|')&&let Some((_,id))=title.split_once(':'){
            self.hidden.remove(id);
        }
        self.progress.insert(key.into(),value);
        if !key.starts_with("cloud:")&&!key.split_once('|').is_some_and(|(_,id)|id.starts_with("srv1:")){self.pending.insert(key.into());}
        true
    }
    pub fn merge_remote(&mut self,key:&str,remote:Progress){
        if let Some(current)=self.progress.get(key){
            if remote.updated_ms<current.updated_ms{return}
            if current.position_ms==remote.position_ms&&current.completed==remote.completed{
                self.pending.remove(key);self.conflicts.remove(key);
            }else if self.pending.contains(key)||remote.updated_ms==current.updated_ms{
                if self.conflicts.get(key).is_none_or(|p|p.updated_ms<=remote.updated_ms){self.conflicts.insert(key.into(),remote);}
                return
            }
        }
        self.progress.insert(key.into(),remote);
    }
    pub fn resolve(&mut self,key:&str,use_remote:bool)->Result<()>{
        let remote=self.conflicts.remove(key).ok_or("This conflict has already been resolved.")?;
        if use_remote{
            if remote.updated_ms==0{self.progress.remove(key);}else{self.progress.insert(key.into(),remote);}
            self.pending.remove(key);
        }
        else if let Some(p)=self.progress.get_mut(key){p.updated_ms=now().max(remote.updated_ms.saturating_add(1));self.pending.insert(key.into());}
        Ok(())
    }
    pub fn update_addons(&mut self,items:Vec<Addon>)->Result<()>{
        if self.inherited_addons&&self.slot!=1{return Err("The primary profile manages these add-ons.".into())}
        self.addons=items;Ok(())
    }
}
#[derive(Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Data {
    pub schema:u32,pub active_slot:u8,pub profiles:Vec<Profile>,pub device:Properties,
    pub legacy:Legacy,pub import_id:Option<String>,
    #[serde(flatten)]pub extra:BTreeMap<String,Value>,
}
impl Default for Data{
    fn default()->Self{Self{schema:1,active_slot:1,profiles:vec![Profile::new(1,"Guest")],device:Properties::new(),legacy:Legacy::new(),import_id:None,extra:BTreeMap::new()}}
}
impl Data{
    pub fn validate(&self)->Result<()>{
        let mut slots=BTreeSet::new();
        if self.schema!=1||self.profiles.is_empty()||self.profiles.len()>6||
           self.profiles.iter().any(|p|!(1..=6).contains(&p.slot)||!slots.insert(p.slot)||p.name.trim().is_empty())||!slots.contains(&self.active_slot){
            return Err(MALFORMED.into())
        }
        Ok(())
    }
    pub fn active(&self)->&Profile{self.profiles.iter().find(|p|p.slot==self.active_slot).expect("validated slot")}
    pub fn active_mut(&mut self)->&mut Profile{self.profiles.iter_mut().find(|p|p.slot==self.active_slot).expect("validated slot")}
    pub fn addons(&self)->&[Addon]{
        let p=self.active();
        if p.inherited_addons&&p.slot!=1{self.profiles.iter().find(|p|p.slot==1).map_or(&[],|p|&p.addons)}else{&p.addons}
    }
    pub fn switch(&mut self,slot:u8)->Result<()>{
        let target=self.profiles.iter().find(|p|p.slot==slot).ok_or("Profile not found.")?;
        if target.needs_pin(){return Err("Unlock this profile with its connected account before switching.".into())}
        for p in &mut self.profiles{if p.slot!=slot{
            if p.admitted{p.viewer_lifetime=std::sync::Arc::new(())}
            p.admitted=false;p.fetched.clear();p.hits.clear();
        }}
        self.active_slot=slot;Ok(())
    }
    pub fn add(&mut self,name:&str)->Result<u8>{
        let name=name.trim();
        if name.is_empty()||name.chars().count()>40||name.chars().any(char::is_control){return Err("Enter a name with 1 to 40 characters.".into())}
        if self.profiles.iter().any(|p|p.name.to_lowercase()==name.to_lowercase()){return Err("That profile name is in use.".into())}
        let slot=(1..=6).find(|n|self.profiles.iter().all(|p|p.slot!=*n)).ok_or("All six profile slots are in use.")?;
        self.profiles.push(Profile::new(slot,name));Ok(slot)
    }
    pub fn from_legacy(legacy:Legacy)->Result<Self>{
        let mut data=Self::default();
        if let Some(raw)=legacy.get("nuvio_profiles").and_then(|s|s.get("profiles")){
            let v:Value=serde_json::from_str(raw).map_err(|_|MALFORMED)?;
            let list=v["profiles"].as_array().ok_or(MALFORMED)?;
            data.profiles.clear();
            for profile in list{
                let slot=profile.get("profile_index").map_or(Some(1),Value::as_u64).and_then(|x|u8::try_from(x).ok()).ok_or(MALFORMED)?;
                let mut p=Profile::new(slot,profile["name"].as_str().ok_or(MALFORMED)?);
                p.locked=profile.get("pin_enabled").map_or(Some(false),Value::as_bool).ok_or(MALFORMED)?;
                p.identity=crate::profiles::Identity::import(&v,profile,slot,p.locked,&legacy)?;
                p.inherited_addons=profile.get("uses_primary_addons").map_or(Some(false),Value::as_bool).ok_or(MALFORMED)?;
                p.inherited_plugins=profile.get("uses_primary_plugins").map_or(Some(false),Value::as_bool).ok_or(MALFORMED)?;
                data.profiles.push(p);
            }
            data.active_slot=v.get("activeProfileIndex").map_or(Some(1),Value::as_u64).and_then(|x|u8::try_from(x).ok()).ok_or(MALFORMED)?;
            data.device.insert("remember_last_profile".into(),v["rememberLastProfileEnabled"].as_bool().unwrap_or(false).to_string());
        }
        data.validate()?;
        if let Some(level)=legacy.get("nuvio_player_runtime").and_then(|p|p.get("volume_level")).and_then(|s|s.parse::<f64>().ok()).filter(|v|v.is_finite()){
            data.device.insert("windows_volume".into(),(level.clamp(0.,2.)*100.).round().to_string());
        }
        for p in &mut data.profiles{
            let suffix=format!("_{}",p.slot);
            if let Some(props)=legacy.get("nuvio_player_track_preferences"){crate::tracks::import(p,props)}
            if let Some(props)=legacy.get("server_credentials"){crate::servers::load(p,props)?}
            if let Some(props)=legacy.get("nuvio_live_tv"){crate::guide::migrate(p,props)?}
            for owner in ["nuvio_player_settings","nuvio_search_history","nuvio_live_tv","nuvio_autosync_settings","nuvio_tmdb_settings","nuvio_mdblist_settings"]{
                if let Some(props)=legacy.get(owner){
                    for (k,v) in props{if let Some(key)=k.strip_suffix(&suffix){p.settings.insert(key.into(),v.clone());}}
                }
            }
            crate::tmdb::project_language(&mut p.settings);crate::appearance::project(&mut p.settings);crate::prefs::project_segments(&mut p.settings);
            crate::integrations::migrate(p,&legacy)?;
            crate::selection::migrate(p,&legacy);
            crate::peer::import(&legacy,p.slot,&mut p.settings);
            crate::mpv::chapters::services::import(&legacy,p.slot,&mut p.settings);
            let json=|store:&str,key:&str|->Result<Option<Value>>{
                legacy.get(store).and_then(|s|s.get(&format!("{key}{suffix}"))).map(|s|serde_json::from_str(s).map_err(|_|MALFORMED.into())).transpose()
            };
            if let Some(shuffle)=json("episode_shuffle","episode_shuffle")?{crate::shuffle::migrate(p,shuffle)?}
            if let Some(v)=json("nuvio_home_catalog_settings","home_catalog_settings")?{crate::home_preferences::migrate(p,&v)?}
            crate::home_preferences::migrate_motion(p,&legacy)?;
            if let Some(v)=json("nuvio_continue_watching_preferences","continue_watching_preferences")?{
                for(k,val) in v.as_object().ok_or(MALFORMED)?{p.settings.insert(k.clone(),val.as_str().map_or_else(||val.to_string(),str::to_owned));}
            }
            if let Some(raw)=p.settings.get("dismissedNextUpKeys"){
                p.hidden=serde_json::from_str::<Vec<String>>(raw).map_err(|_|MALFORMED)?.into_iter()
                    .map(|s|s.split('|').next().unwrap_or_default().trim().to_owned()).filter(|s|!s.is_empty()).collect()
            }
            if let Some(v)=json("nuvio_search_history","search_history")?&&let Some(items)=v.as_array(){for s in items.iter().filter_map(Value::as_str).map(str::trim).filter(|s|s.chars().count()>=2){
                if !p.history.iter().any(|h|h==s){p.history.push(s.to_string())}if p.history.len()==10{break}
            }}
            if let Some(v)=json("nuvio_addons","installed_addon_urls")?{
                let states=json("nuvio_addons","addon_enabled_states")?.unwrap_or_default();
                for entry in v.as_array().ok_or(MALFORMED)?{
                    let url=entry.as_str().ok_or(MALFORMED)?;
                    p.addons.push(Addon{manifest:url.into(),name:"Imported add-on".into(),enabled:states[url].as_bool().unwrap_or(true),..Default::default()})
                }
            }
            if let Some(v)=json("nuvio_sports_preferences","sports_preferences")?{
                p.sports=serde_json::from_value(v).map_err(|_|MALFORMED)?;p.sports.normalize();
            }
            if let Some(v)=json("nuvio_library","library")?{
                for item in array_or_empty(&v,"items")?{
                    let image=|key|crate::home_preferences::public_media(&text(item,key)).unwrap_or_default().to_owned();
                    let title=Title{home_art:crate::home_preferences::Artwork::import(item),id:required(item,"id")?,kind:required(item,"type")?,name:required(item,"name")?,poster:image("poster"),description:text(item,"description"),year:text(item,"releaseInfo"),art:image("banner"),..Default::default()};
                    p.replica.added.insert(title.key(),item["savedAtEpochMs"].as_u64().unwrap_or_default());
                    p.saved.insert(title.key());p.add_title(title)
                }
            }
            if let Some(v)=json("nuvio_watch_progress","watch_progress")?{
                for entry in array_or_empty(&v,"entries")?{
                    let title=Title{id:required(entry,"parentMetaId")?,kind:required(entry,"parentMetaType")?,name:required(entry,"title")?,poster:text(entry,"poster"),art:text(entry,"background"),..Default::default()};
                    let ep=Episode{id:required(entry,"videoId")?,title:text(entry,"episodeTitle"),season:entry["seasonNumber"].as_u64().unwrap_or(0) as u32,number:entry["episodeNumber"].as_u64().unwrap_or(0) as u32,..Default::default()};
                    let key=title.episode_key(&ep);
                    let record_id=text(entry,"progressKey");
                    if !record_id.is_empty(){p.replica.keys.insert(key.clone(),record_id);}
                    if !text(entry,"trackingProviderId").is_empty(){p.replica.external.insert(key.clone());}
                    let mut progress=Progress{position_ms:entry["lastPositionMs"].as_u64().ok_or(MALFORMED)?,duration_ms:entry["durationMs"].as_u64().ok_or(MALFORMED)?,updated_ms:entry["lastUpdatedEpochMs"].as_u64().ok_or(MALFORMED)?,completed:entry["isCompleted"].as_bool().unwrap_or(false),..Default::default()};
                    progress.completed|=entry["progressPercent"].as_f64().unwrap_or(0.)>=90.||progress.duration_ms>=121_000&&progress.position_ms as f64>=0.90*progress.duration_ms as f64;
                    if p.progress.get(&key).is_none_or(|prev|prev.updated_ms<progress.updated_ms){p.progress.insert(key,progress);}
                    let idx=p.titles.iter().position(|t|t.key()==title.key()).unwrap_or_else(||{p.titles.push(title);p.titles.len()-1});
                    let episodes=&mut p.titles[idx].episodes;
                    if episodes.iter().all(|other|other.id!=ep.id){episodes.push(ep);episodes.sort_by_key(|e|(e.season,e.number));}
                }
            }
            if let Some(v)=json("nuvio_watched","watched")?{
                for item in array_or_empty(&v,"items")?{crate::sync::import_watched(p,item)?}
            }
            if let Some(v)=json("nuvio_collections","collections")?{
                p.replica.collections=crate::sync::collections(v)?;
            }
        }
        if let Some(saved)=legacy.get("nuvio_resume_prompt")&&saved.get("was_in_player").is_some_and(|s|s=="true")
            &&let Some(id)=saved.get("last_player_video_id"){
            let p=data.active_mut();
            p.interrupted=p.titles.iter().find_map(|t|t.episodes.iter().find(|e|e.id==*id).map(|e|t.episode_key(e)));
        }
        data.legacy=legacy;crate::customization::project(&mut data);Ok(data)
    }
}
fn text(v:&Value,key:&str)->String{v[key].as_str().unwrap_or_default().to_owned()}
fn required(v:&Value,key:&str)->Result<String>{v[key].as_str().filter(|s|!s.is_empty()).map(str::to_owned).ok_or(MALFORMED.into())}
fn array_or_empty<'a>(v:&'a Value,key:&str)->Result<&'a [Value]>{
    match v.as_object().ok_or(MALFORMED)?.get(key){None=>Ok(&[]),Some(Value::Array(a))=>Ok(a),_=>Err(MALFORMED.into())}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn progress_thresholds(){
        assert!(Progress::from_playback(100.,Some(120.),true,String::new()).is_none());
        assert!(Progress::from_playback(0.5,Some(121.),false,String::new()).is_none());
        assert!(!Progress::from_playback(50.,None,false,String::new()).unwrap().completed);
        assert!(Progress::from_playback(180.,Some(200.),false,String::new()).unwrap().completed);
        assert_eq!(time(7199.5),"1:59:59");
    }
    #[test]fn continue_choices_and_episode_order(){
        use crate::prefs::Key;
        let raw=serde_json::json!({"style":"Wide","sort_mode":"SPLIT_UPCOMING","click_action":"DETAILS",
            "upNextFromFurthestEpisode":false,"dismissedNextUpKeys":["tt102"],"showResumePromptOnLaunch":false});
        let legacy=Legacy::from([("nuvio_continue_watching_preferences".into(),Properties::from([("continue_watching_preferences_1".into(),raw.to_string())]))]);
        let mut d=Data::from_legacy(legacy).unwrap();
        assert_eq!(Key::WatchingStyle.value(&d),"Wide");
        assert_eq!(Key::WatchingSort.value(&d),"SPLIT_UPCOMING");
        assert_eq!(Key::WatchingAction.value(&d),"DETAILS");
        assert!(!Key::ResumeAfter.on(&d));assert!(d.active().hidden.contains("tt102"));
        let t=Title{id:"series".into(),episodes:(1..=5).map(|n|Episode{id:n.to_string(),number:n,season:1,..Default::default()}).collect(),..Default::default()};
        for (idx,stamp) in [(2,10),(0,13)]{
            d.active_mut().progress.insert(t.episode_key(&t.episodes[idx]),Progress{completed:true,updated_ms:stamp,..Default::default()});
        }
        assert_eq!(t.watching_index(d.active()),1);
        Key::Furthest.set(&mut d,Some("true")).unwrap();assert_eq!(t.watching_index(d.active()),3);
        let other=d.add("Other").unwrap();d.switch(other).unwrap();
        assert_eq!(Key::WatchingStyle.value(&d),"Card");assert!(Key::ResumeAfter.on(&d));assert!(d.active().hidden.is_empty());
    }
    #[test]
    fn earlier_rewatch_keeps_the_latest_resume_across_sparse_seasons(){
        let t=Title{kind:"series".into(),id:"tt1001".into(),episodes:[(1,3),(2,1),(2,8),(2,9),(2,10)]
            .map(|(season,number)|Episode{id:format!("tt1001:{season}:{number}"),season,number,..Default::default()}).to_vec(),..Default::default()};
        let mut p=Profile::default();
        let key=|i:usize|t.episode_key(&t.episodes[i]);
        let done=|at|Progress{completed:true,updated_ms:at,..Default::default()};
        p.progress.insert(key(2),Progress{position_ms:600000,updated_ms:10,..Default::default()});
        p.progress.insert(key(0),done(40));
        let original=p.progress.clone();
        assert_eq!((t.watching_index(&p),t.resume_index(&p)),(2,2));
        assert!(p.progress==original);
        p.settings.insert("upNextFromFurthestEpisode".into(),"false".into());
        assert_eq!(t.resume_index(&p),1);
        p.settings.clear();
        p.progress.insert(key(3),done(9));
        assert_eq!(t.resume_index(&p),2);
        p.progress.insert(key(3),done(11));
        assert_eq!(t.watching_index(&p),4);
        p.progress.remove(&key(3));
        p.progress.insert(key(2),done(12));
        assert_eq!(t.resume_index(&p),3);
    }
    #[test]fn conflicts_are_profile_owned(){
        let mut d=Data::default();
        let second=d.add("Sam").unwrap();
        let local=Progress{position_ms:7_000,updated_ms:12,..Default::default()};
        assert!(d.active_mut().record("episode",local.clone()));
        assert!(!d.active_mut().record("episode",local));
        d.active_mut().merge_remote("episode",Progress{position_ms:2000,updated_ms:10,..Default::default()});
        assert_eq!(d.active().progress["episode"].position_ms,7000);
        d.active_mut().merge_remote("episode",Progress{position_ms:11000,updated_ms:16,..Default::default()});
        assert_eq!(d.active().conflicts.len(),1);
        d.switch(second).unwrap();assert!(d.active().conflicts.is_empty());
        d.switch(1).unwrap();d.active_mut().resolve("episode",true).unwrap();
        assert_eq!(d.active().progress["episode"].position_ms,11000);
        assert!(d.active().pending.is_empty());
    }
    #[test]fn guard_protected_and_inherited_viewers(){
        let mut d=Data::default();let second=d.add("Other").unwrap();d.profiles[1].locked=true;
        assert!(d.switch(second).is_err());assert_eq!(d.active_slot,1);
        d.profiles[1].locked=false;d.profiles[1].inherited_addons=true;d.switch(second).unwrap();
        assert!(d.active_mut().update_addons(vec![]).is_err());
    }
}
