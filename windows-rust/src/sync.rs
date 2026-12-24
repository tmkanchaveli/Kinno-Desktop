//! Per-viewer replica of the Kinno RPC contracts. Separate pulling, committing
//! and sending. A response never owns a Profile, and cannot replace a later edit.
use crate::{model::{Episode,Profile,Progress,Title,now},service::Account,storage::Result,tasks};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use std::{collections::{BTreeMap,BTreeSet,HashMap,HashSet},sync::atomic::AtomicBool};

mod transport;
pub use transport::{Remote,Plan,Session,Incomplete};
const INVALID:&str="The server sent incomplete viewing data. Your local copy is unchanged.";
const OTHER:&str="These changes belong to a different account. Open that account or use a separate profile.";
pub const NO_ACCOUNT:&str="Connect this viewer to a Kinno account first.";
#[derive(Clone,Default,Serialize,Deserialize,PartialEq)]
#[serde(default)]
pub struct Replica{
    pub enabled:bool,pub automatic:bool,pub last:u64,server:String,owner:String,
    #[serde(skip_serializing_if="Incomplete::clear")] pub incomplete:Incomplete,
    pub added:BTreeMap<String,u64>,pub keys:BTreeMap<String,String>,pub external:BTreeSet<String>,
    pub(crate) saved_dirty:BTreeSet<String>,known_saved:BTreeSet<String>,
    observed:BTreeMap<String,Progress>,pub collections:Vec<Value>,
    pub collection_conflict:Option<Vec<Value>>,pub collections_dirty:bool,collections_base:Option<Vec<Value>>,
}
impl Replica{
    pub fn matches(&self,a:&Account)->bool{a.user==self.owner&&a.base==self.server}
    pub fn enable(p:&mut Profile)->Result<()>{
        if p.needs_pin(){return Err("Unlock this profile first.".into())}
        if !p.replica.incomplete.clear(){return Err(p.replica.incomplete.message())}
        let a=p.account.as_ref().ok_or(NO_ACCOUNT)?;
        if p.identity.remote_index.is_none()||!p.identity.accepts(a){return Err("Sign in and select an existing Kinno profile first.".into())}
        let r=&mut p.replica;
        if (!r.owner.is_empty()&&!r.matches(a))||(!p.identity.owner.is_empty()&&!p.identity.accepts(a)){return Err(OTHER.into())}
        r.enabled=true;r.owner.clone_from(&a.user);r.server.clone_from(&a.base);Ok(())
    }
    pub fn saved(p:&mut Profile,key:&str,enabled:bool){
        let changed=if enabled{
            let inserted=p.saved.insert(key.into());
            if inserted{p.replica.added.insert(key.into(),now());}
            inserted
        }else{
            for folder in p.folders.values_mut(){folder.retain(|k|k!=key)}
            p.replica.added.remove(key);
            p.saved.remove(key)
        };
        if changed{p.replica.saved_dirty.insert(key.into());}
    }
    pub fn outstanding(&self,p:&Profile)->usize{
        p.pending.iter().filter(|k|eligible(k)&&!self.external.contains(*k)).count()+
            self.saved_dirty.iter().filter(|k|eligible(k)).count()+usize::from(self.collections_dirty)
    }
    pub(crate) fn edited_collections(&mut self,values:Vec<Value>){
        self.collections_dirty=self.collections_base.as_ref()!=Some(&values);
        self.collections=values;
    }
    pub fn resolve_sets(&mut self,remote:bool)->Result<()>{
        let values=self.collection_conflict.take().ok_or("This difference is already resolved.")?;
        self.collections_dirty=!remote;
        if remote{self.collections=values}
        Ok(())
    }
}
fn eligible(key:&str)->bool{
    let Some((kind,id))=key.split_once(':')else{return false};
    matches!(kind,"movie"|"series"|"anime"|"other")&&!["local-","server-","offline-","srv1:"].iter().any(|prefix|id.starts_with(prefix))&&!id.is_empty()
}
pub fn collections(v:Value)->Result<Vec<Value>>{
    if v.is_null(){return Ok(Vec::new())}
    let mut ids=HashSet::new();
    let mut out=Vec::new();
    for c in v.as_array().ok_or(INVALID)?{
        if !ids.insert(required(c,"id")?)||required(c,"title")?.chars().count()>512||out.len()>=256{return Err(INVALID.into())}
        if let Some(raw)=c.get("folders"){
            let folders=raw.as_array().ok_or(INVALID)?;
            if folders.len()>512{return Err(INVALID.into())}
            let mut seen=HashSet::new();
            for f in folders{
                if !seen.insert(required(f,"id")?){return Err(INVALID.into())}
                if !(f["hideTitle"]==true&&f["title"]==""){required(f,"title")?;}
                for key in ["sources","catalogSources"]{
                    if let Some(sources)=f.get(key)&&!sources.is_null()&&!sources.as_array().is_some_and(|items|items.len()<=512&&items.iter().all(Value::is_object)){return Err(INVALID.into())}
                }
            }
        }
        out.push(c.clone())
    }
    Ok(out)
}
fn field(v:&Value,key:&str)->String{v[key].as_str().unwrap_or_default().to_owned()}
fn required(v:&Value,key:&str)->Result<String>{
    let s=v[key].as_str().ok_or(INVALID)?;
    if s.trim().is_empty()||s.len()>2048||s.chars().any(char::is_control){return Err(INVALID.into())}
    Ok(s.into())
}
fn stamp(v:&Value,key:&str)->Result<u64>{
    let value=if v.get(key).is_none(){0}else{v[key].as_u64().ok_or(INVALID)?};
    if key=="watched_at" && (10_000_000_000_000..100_000_000_000_000).contains(&value){
        let code=time::macros::format_description!("[year][month][day][hour][minute][second]");
        let dt=time::PrimitiveDateTime::parse(&value.to_string(),code).map_err(|_|INVALID)?;
        return u64::try_from(dt.assume_utc().unix_timestamp()*1000).map_err(|_|INVALID.into())
    }
    if value>253_402_300_799_999{return Err(INVALID.into())}
    Ok(if (1_000_000_000..10_000_000_000).contains(&value){value*1000}else{value})
}
fn number(v:&Value,key:&str)->Result<u32>{
    if v[key].is_null(){return Ok(0)}
    v[key].as_u64().and_then(|n|u32::try_from(n).ok()).ok_or_else(||INVALID.into())
}
fn episode(v:&Value,t:&Title)->Result<Episode>{
    let season=number(v,"season")?;let n=number(v,"episode")?;
    let mut id=field(v,"video_id");
    if id.trim().is_empty(){id=if v["season"].is_null()||v["episode"].is_null(){t.id.clone()}else{format!("{}:{season}:{n}",t.id)}}
    if id.len()>2048||id.contains('|')||id.chars().any(char::is_control){return Err(INVALID.into())}
    Ok(Episode{id,season,number:n,..Default::default()})
}
fn remote_key(v:&Value,t:&Title,e:&Episode)->Result<String>{
    if !field(v,"progress_key").trim().is_empty(){return required(v,"progress_key")}
    if v["season"].is_null()||v["episode"].is_null(){return Ok(t.id.clone())}
    Ok(format!("{}_s{}e{}",t.id,e.season,e.number))
}
fn canonical(t:&Title,e:&Episode)->String{
    if e.number>0{format!("{}_s{}e{}",t.id,e.season,e.number)}else{t.id.clone()}
}
fn ensure_title(p:&mut Profile,mut title:Title)->usize{
    if let Some(i)=p.titles.iter().position(|t|t.kind==title.kind&&t.id==title.id){
        let t=&mut p.titles[i];
        if (t.name.is_empty()||t.name==t.id)&&!title.name.is_empty(){t.name=title.name}
        if t.art.is_empty(){t.art=title.art}
        if t.poster.is_empty(){t.poster=title.poster}
        if t.year.is_empty(){t.year=title.year}
        if t.genres.is_empty(){t.genres=title.genres}
        return i
    }
    if title.name.is_empty(){title.name=title.id.clone()}
    p.titles.push(title);p.titles.len()-1
}
fn ensure_episode(t:&mut Title,e:Episode)->String{
    if let Some(ep)=t.episodes.iter().find(|i|i.id==e.id).or_else(||t.episodes.iter().find(|i|
        (e.number>0&&i.season==e.season&&e.number==i.number)||(t.kind=="movie"&&i.number==0))){
        return t.episode_key(ep)
    }
    let key=t.episode_key(&e);
    t.episodes.push(e);t.episodes.sort_by_key(|ep|(ep.season,ep.number));key
}
pub fn import_watched(p:&mut Profile,item:&Value)->Result<()>{
    let t=Title{id:required(item,"id")?,kind:required(item,"type")?,name:field(item,"name"),poster:field(item,"poster"),year:field(item,"releaseInfo"),..Default::default()};
    let mut e=episode(item,&t)?;
    if let Some(id)=item["videoId"].as_str().filter(|s|!s.is_empty()){e.id=id.into()}
    let when=stamp(item,"markedAtEpochMs")?;
    let idx=ensure_title(p,t);let key=ensure_episode(&mut p.titles[idx],e);
    if !field(item,"trackingProviderId").is_empty(){p.replica.external.insert(key.clone());}
    if p.progress.get(&key).is_none_or(|v|v.updated_ms<=when){
        let progress=p.progress.entry(key).or_default();
        progress.completed=true;progress.position_ms=progress.duration_ms;progress.updated_ms=when;
    }
    Ok(())
}

fn same(a:&Progress,b:&Progress)->bool{
    a.completed==b.completed&&(a.completed||a.position_ms==b.position_ms)
}
fn empty(item:&Progress)->bool{item.position_ms==0&&!item.completed}
fn merge_positions(p:&mut Profile,positions:&BTreeMap<String,Progress>){
    let previous=std::mem::take(&mut p.replica.observed);
    let mut keys:BTreeSet<_>=previous.keys().chain(positions.keys()).chain(p.progress.keys()).cloned().collect();
    keys.extend(p.pending.iter().cloned());
    for key in keys{
        if !eligible(&key)||p.replica.external.contains(&key){continue}
        let local=p.progress.get(&key);
        let remote=positions.get(&key);
        let prior=previous.get(&key);
        match (local,remote){
            (None,Some(value))=>{p.progress.insert(key.clone(),value.clone());}
            (Some(local),Some(remote))if same(local,remote)=>{
                let mut accepted=local.clone();
                accepted.updated_ms=accepted.updated_ms.max(remote.updated_ms);
                if accepted.duration_ms==0{accepted.duration_ms=remote.duration_ms}
                p.progress.insert(key.clone(),accepted);p.pending.remove(&key);p.conflicts.remove(&key);
            }
            (Some(local),Some(remote))=>{
                if prior.is_some_and(|old|old.updated_ms>remote.updated_ms){
                    if let Some(old)=prior{p.replica.observed.insert(key.clone(),old.clone());}
                    continue
                }
                let changed=prior.is_none_or(|old|!same(old,remote));
                if p.conflicts.contains_key(&key)||p.pending.contains(&key)&&changed||
                    (prior.is_none()&&local.updated_ms>=remote.updated_ms){
                    p.pending.insert(key.clone());p.conflicts.insert(key.clone(),remote.clone());
                }else if !p.pending.contains(&key)&&changed{
                    p.progress.insert(key.clone(),remote.clone());
                }
            }
            (Some(local),None)=>{
                if empty(local){
                    p.pending.remove(&key);p.conflicts.remove(&key);p.progress.remove(&key);
                }else if prior.is_some()||p.conflicts.contains_key(&key){
                    if p.pending.contains(&key){
                        p.conflicts.insert(key.clone(),Progress::default());
                    }else{p.progress.remove(&key);}
                }else{p.pending.insert(key.clone());}
            }
            (None,None)=>{p.pending.remove(&key);p.conflicts.remove(&key);}
        }
        if let Some(value)=remote{p.replica.observed.insert(key,value.clone());}
    }
}
fn merge_library(p:&mut Profile,remote:&BTreeMap<String,u64>){
    let prior=std::mem::take(&mut p.replica.known_saved);
    let keys:BTreeSet<String>=p.saved.iter().chain(remote.keys()).chain(&prior).chain(&p.replica.saved_dirty).cloned().collect();
    for key in keys{
        if !eligible(&key){continue}
        let local=p.saved.contains(&key);
        let there=remote.contains_key(&key);
        if local==there{p.replica.saved_dirty.remove(&key);}
        else if !p.replica.saved_dirty.contains(&key){
            if local&&!prior.contains(&key){p.replica.saved_dirty.insert(key.clone());}
            else{Replica::saved(p,&key,there);p.replica.saved_dirty.remove(&key);}
        }
        if let Some(when)=remote.get(&key){
            p.replica.known_saved.insert(key.clone());
            if p.saved.contains(&key){p.replica.added.insert(key,*when);}
        }
    }
}
fn merge_collections(p:&mut Profile,values:Vec<Value>){
    let r=&mut p.replica;
    if r.collections==values{r.collections_dirty=false;r.collection_conflict=None}
    else if r.collections_base.as_ref()!=Some(&values){
        if r.collections_dirty||r.collections_base.is_none()&&!r.collections.is_empty(){
            if values.is_empty()&&r.collections_base.is_none(){r.collections_dirty=true}
            else{r.collection_conflict=Some(values.clone())}
        }else{r.collections=values.clone()}
    }
    r.collections_base=Some(values)
}
