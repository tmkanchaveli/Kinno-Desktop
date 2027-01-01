use super::*;
mod reading;
pub use reading::Incomplete;

const PAGE:usize=200;
const SIZE:usize=20_000;
const PARTIAL:&str="The server returned an incomplete snapshot. No local changes were replaced.";
#[derive(Clone)]
pub struct Session{slot:u8,pub account:Account,write_identity:Option<(crate::profiles::Identity,bool,std::sync::Weak<()>)>}
impl Session{
    pub fn start(p:&Profile)->Result<Self>{
        let account=p.account.as_ref().ok_or(NO_ACCOUNT)?;
        if !p.replica.incomplete.clear()||!p.replica.enabled||p.needs_pin()||!p.replica.matches(account){return Err(OTHER.into())}
        if account.expires_soon(){return Err("Check the connection in Account, then retry.".into())}
        let slot=p.identity.remote_index.ok_or(OTHER)?;
        if !p.identity.accepts(account){return Err(OTHER.into())}
        Ok(Self{slot,account:account.clone(),write_identity:Some((p.identity.clone(),p.locked,std::sync::Arc::downgrade(&p.viewer_lifetime)))})
    }
    pub(crate) fn snapshot(a:&Account,slot:u8,agent:&ureq::Agent,active:&AtomicBool)->Result<Remote>{
        Self{slot,account:a.clone(),write_identity:None}.pull(agent,active)
    }
    fn confirm(&self,agent:&ureq::Agent,active:&AtomicBool)->Result<()>{
        let (id,locked,instance)=self.write_identity.as_ref().ok_or(OTHER)?;
        if instance.upgrade().is_none(){return Err(OTHER.into())}
        self.account.confirm_identity(agent,id,*locked,active)
    }
    pub fn current(&self,p:&Profile)->bool{
        !p.needs_pin()&&p.replica.incomplete.clear()&&p.identity.remote_index==Some(self.slot)&&self.write_identity.as_ref().is_some_and(|(id,lock,instance)|id==&p.identity&&*lock==p.locked&&instance.ptr_eq(&std::sync::Arc::downgrade(&p.viewer_lifetime)))&&p.replica.enabled&&p.account.as_ref().is_some_and(|a|
            a.user==self.account.user&&a.base==self.account.base&&a.device==self.account.device)
    }
    fn rows(&self,agent:&ureq::Agent,name:&str,mut data:Value,alive:&AtomicBool)->Result<Vec<Value>>{
        tasks::check(alive)?;
        data["p_profile_id"]=json!(self.slot);
        let rows=match self.account.rpc(agent,name,data)?{
            Value::Array(rows)=>rows,
            // Preserve a missing section as one unread issue. Never interpret
            // an unavailable scalar result as an empty snapshot for writing.
            Value::Null if self.write_identity.is_none()=>vec![json!({})],
            row@Value::Object(_) if self.write_identity.is_none()&&name=="sync_pull_collections"&&row.get("collections_json").is_some()=>vec![row],
            _=>return Err(INVALID.into()),
        };
        if rows.iter().any(|v|!v.is_object()||v.get("profile_id").is_some_and(|n|n!=self.slot)||
            v.get("user_id").is_some_and(|v|v.as_str()!=Some(self.account.user.as_str()))){return Err(OTHER.into())}
        Ok(rows)
    }
    fn paged(&self,agent:&ureq::Agent,library:bool,active:&AtomicBool)->Result<Vec<Value>>{
        let mut out=Vec::new();let mut page=1;
        loop{
            let (name,args)=if library{("sync_pull_library",json!({"p_limit":PAGE,"p_offset":out.len()}))}
                else{("sync_pull_watched_items",json!({"p_page_size":PAGE,"p_page":page}))};
            let rows=self.rows(agent,name,args,active)?;
            let count=rows.len();
            if count>PAGE||out.len()+count>SIZE{return Err(PARTIAL.into())}
            if count>0&&page>1&&rows.first()==out.get(out.len()-PAGE){return Err(PARTIAL.into())}
            out.extend(rows);
            if count<PAGE{break}
            page+=1;
        }
        Ok(out)
    }
    pub fn pull(self,agent:&ureq::Agent,active:&AtomicBool)->Result<Remote>{
        tasks::check(active)?;
        if self.write_identity.is_some(){self.confirm(agent,active)?}
        let library=self.paged(agent,true,active)?;
        let progress=self.rows(agent,"sync_pull_watch_progress",json!({"p_limit":SIZE}),active)?;
        if progress.len()>=SIZE{return Err(PARTIAL.into())}
        let watched=self.paged(agent,false,active)?;
        let sets=self.rows(agent,"sync_pull_collections",json!({}),active)?;
        let mut incomplete=Incomplete::default();
        let sets=if self.write_identity.is_none(){
            reading::sets(sets,&mut incomplete)
        }else{
            if sets.len()>1||sets.first().is_some_and(|v|v.get("collections_json").is_none()){return Err(INVALID.into())}
            sets.into_iter().next().map(|mut v|collections(v["collections_json"].take())).transpose()?
        };
        if self.write_identity.is_some(){self.confirm(agent,active)?}
        tasks::check(active)?;
        Ok(Remote{session:self,library,progress,watched,sets,incomplete})
    }
}
// A forced Continue Watching refresh reads only these two RPCs. Never build
// a send plan or interpret an absent entry as deletion of local history.
impl Session{
    pub(crate) fn pull_history(self,agent:&ureq::Agent,alive:&AtomicBool)
        ->Result<impl FnOnce(&mut Profile)->Result<usize> + Send + use<>>{
        if agent.config().max_redirects()!=0{return Err(INVALID.into())}
        self.confirm(agent,alive)?;
        let progress=self.rows(agent,"sync_pull_watch_progress",json!({"p_limit":SIZE}),alive)?;
        if progress.len()>=SIZE{return Err(PARTIAL.into())}
        let watched=self.paged(agent,false,alive)?;
        let mut records=BTreeMap::new();
        let mut codes=HashMap::new();
        let mut videos=HashMap::new();
        for (marked,rows) in [(false,progress),(true,watched)]{
            for row in rows{
                tasks::check(alive)?;
                let title=remote_title(&row)?;
                let ep=episode(&row,&title)?;
                let item=(title.key(),ep.season,ep.number);
                if videos.insert(title.episode_key(&ep),item.clone()).is_some_and(|old|old!=item){
                    return Err(INVALID.into())
                }
                let when=stamp(&row,if marked{"watched_at"}else{"last_watched"})?;
                if when==0||when>now()+86_400_000{return Err(INVALID.into())}
                let (key,value)=if marked{
                    (None,Progress{completed:true,updated_ms:when,..Default::default()})
                }else{
                    let code=remote_key(&row,&title,&ep)?;
                    if codes.insert(code.clone(),item.clone()).is_some_and(|old|old!=item){return Err(INVALID.into())}
                    let pos=row["position"].as_u64().ok_or(INVALID)?;
                    let dur=row["duration"].as_u64().ok_or(INVALID)?;
                    if pos>31_536_000_000||dur>31_536_000_000{return Err(INVALID.into())}
                    let pos=reading::end_sample(pos,dur);
                    if dur>0&&pos>dur{return Err(INVALID.into())}
                    (Some(code),Progress{position_ms:pos,duration_ms:dur,completed:dur>=121000&&pos as f64/dur as f64>=0.90,updated_ms:when,..Default::default()})
                };
                let record=records.entry(item).or_insert_with(||(title,ep,None,Progress::default()));
                if let Some(key)=key && record.2.replace(key).is_some(){return Err(PARTIAL.into())}
                if record.3.updated_ms<=when{
                    let duration=record.3.duration_ms;
                    record.3=value;
                    if marked{record.3.duration_ms=duration;record.3.position_ms=duration}
                }
            }
        }
        tasks::check(alive)?;
        self.confirm(agent,alive)?;
        Ok(move |p:&mut Profile|{
            if !self.current(p)||!p.replica.matches(&self.account){return Err(OTHER.into())}
            let mut index=HashMap::new();
            for (i,t) in p.titles.iter().enumerate(){
                if index.insert(t.key(),i).is_some(){return Err(INVALID.into())}
            }
            // Validate episode identity against the current profile before
            // attaching any new metadata, including edits made during the read.
            for ((title,season,n),(_,ep,_,_)) in &records{
                if let Some(&i)=index.get(title){
                    let mut candidates=p.titles[i].episodes.iter().filter(|e|e.id==ep.id||e.season==*season&&e.number==*n);
                    if candidates.next().is_some_and(|e|e.season!=*season||e.number!=*n)||candidates.next().is_some(){
                        return Err(INVALID.into())
                    }
                }
            }
            let mut changed=0;
            for (_, (title,ep,code,mut value)) in records{
                let i=locate(p,&mut index,title);
                let key=ensure_episode(&mut p.titles[i],ep);
                if p.replica.external.contains(&key)||p.replica.observed.get(&key).is_some_and(|v|v.updated_ms>value.updated_ms){continue}
                let old=p.progress.get(&key);
                if old.is_some_and(|v|v.updated_ms>value.updated_ms){continue}
                if value.completed&&value.duration_ms==0{
                    value.duration_ms=old.map_or(0,|v|v.duration_ms);
                    value.position_ms=value.duration_ms;
                }
                if p.pending.contains(&key)||p.conflicts.contains_key(&key)||old.is_some_and(|v|v.updated_ms==value.updated_ms){
                    if old.is_some_and(|v|!same(v,&value))&&p.conflicts.get(&key).is_none_or(|v|v.updated_ms<value.updated_ms){
                        p.conflicts.insert(key,value);
                    }
                    continue
                }
                if let Some(code)=code{p.replica.keys.insert(key.clone(),code);}
                p.replica.observed.insert(key.clone(),value.clone());
                p.progress.insert(key,value);
                changed+=1;
            }
            Ok(changed)
        })
    }
}
pub struct Remote{
    incomplete:Incomplete,
    pub session:Session,library:Vec<Value>,progress:Vec<Value>,watched:Vec<Value>,sets:Option<Vec<Value>>,
}
fn remote_title(v:&Value)->Result<Title>{
    let mut kind=required(v,"content_type")?.trim().to_ascii_lowercase();
    match kind.as_str(){
        "episode"|"show"|"tv"|"tvshow"=>kind="series".into(),
        "film"=>kind="movie".into(),
        _=>{}
    }
    let id=required(v,"content_id")?.trim().to_owned();
    if id.contains('|')||!eligible(&format!("{kind}:{id}")){return Err(INVALID.into())}
    let name=if v["name"].is_string(){field(v,"name")}else{field(v,"title")};
    let image=|field:&str|v[field].as_str().and_then(crate::home_preferences::public_media).unwrap_or_default().to_owned();
    let genres=v["genres"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    Ok(Title{id,kind,name,home_art:crate::home_preferences::Artwork::import(v),description:field(v,"description"),poster:image("poster"),art:image("background"),year:field(v,"release_info"),genres,
        rating:v["imdb_rating"].as_f64().map_or(String::new(),|n|format!("{n:.1}")),..Default::default()})
}
/// Use an index for a large first import. The profile is committed by Store::edit
/// only once, after all pages, IDs and payload types have been checked.
fn locate(p:&mut Profile,idx:&mut HashMap<String,usize>,t:Title)->usize{
    let key=t.key();
    if let Some(&i)=idx.get(&key){
        let old=&mut p.titles[i];
        if old.name.is_empty()||old.name==old.id{if !t.name.is_empty(){old.name=t.name}}
        if old.poster.is_empty(){old.poster=t.poster}
        if old.art.is_empty(){old.art=t.art}
        return i
    }
    idx.insert(key,p.titles.len());
    let mut t=t;
    if t.name.is_empty(){t.name=t.id.clone()}
    p.titles.push(t);p.titles.len()-1
}
impl Remote{
    pub fn reconcile(self,p:&mut Profile)->Result<Plan>{
        if !self.session.current(p){return Err(OTHER.into())}
        self.integrate(p,false)?.ok_or_else(||OTHER.into())
    }
    pub(crate) fn apply_snapshot(mut self,p:&mut Profile)->Result<()>{
        if self.session.write_identity.is_some()||p.needs_pin()||p.replica.enabled||p.replica.automatic||
            p.identity.remote_index!=Some(self.session.slot)||!p.identity.accepts(&self.session.account)||
            p.account.as_ref()!=Some(&self.session.account){return Err(OTHER.into())}
        self.prepare_read(p);
        self.integrate(p,true)?;
        Ok(())
    }
    fn integrate(self,p:&mut Profile,snapshot:bool)->Result<Option<Plan>>{
        let mut index=p.titles.iter().enumerate().map(|(i,t)|(t.key(),i)).collect::<HashMap<_,_>>();
        let mut library=BTreeMap::new();
        for v in self.library{
            let t=remote_title(&v)?;let key=t.key();
            let at=if v.get("added_at").is_none(){0}else{stamp(&v,"added_at")?};
            if library.insert(key,at).is_some(){return Err(PARTIAL.into())}
            locate(p,&mut index,t);
        }
        let mut remote:BTreeMap<String,Progress>=BTreeMap::new();
        let mut positions=HashSet::new();let mut watched=HashSet::new();
        let mut seen=HashMap::new();
        let mut accepted_keys=HashMap::new();
        let mut past_ends=HashSet::new();
        let mut videos=HashMap::new();
        for (marked,rows) in [(false,self.progress),(true,self.watched)]{
            for v in rows{
                let t=remote_title(&v)?;let ep=episode(&v,&t)?;
                let i=locate(p,&mut index,t);
                let code=remote_key(&v,&p.titles[i],&ep)?;
                let target=&mut p.titles[i];
                let identity=(ep.season,ep.number);
                if videos.insert(target.episode_key(&ep),identity).is_some_and(|old|old!=identity)||
                    target.episodes.iter().any(|e|e.id==ep.id&&(e.season,e.number)!=identity){return Err(INVALID.into())}
                let key=ensure_episode(target,ep);
                if p.replica.external.contains(&key){continue}
                let when=stamp(&v,if marked{"watched_at"}else{"last_watched"})?;
                let value=if marked{
                    watched.insert(key.clone());
                    let duration=remote.get(&key).map_or(0,|v|v.duration_ms);
                    Progress{updated_ms:when,position_ms:duration,duration_ms:duration,completed:true,..Default::default()}
                }else{
                    if code.len()>2048||code.chars().any(char::is_control)||seen.insert(code.clone(),key.clone()).is_some_and(|k|k!=key){return Err(INVALID.into())}
                    let quantity=|field:&str| match v.get(field){
                        Some(raw)=>raw.as_u64().ok_or(INVALID),
                        None if snapshot=>Ok(0),
                        None=>Err(INVALID)
                    };
                    let pos=quantity("position")?;
                    let dur=quantity("duration")?;
                    if pos>31_536_000_000||dur>31_536_000_000{return Err(INVALID.into())}
                    let pos=reading::end_sample(pos,dur);
                    if dur>0&&pos>dur{
                        if !snapshot||dur<121_000{return Err(INVALID.into())}
                        past_ends.insert(key.clone());
                        // Never replace a real resume with an inferred completion.
                        if remote.contains_key(&key)||p.progress.get(&key).is_some_and(|v|!reading::provisional(p,&key,v)){continue}
                    }
                    if remote.get(&key).is_none_or(|prev|prev.updated_ms<=when){
                        if snapshot{accepted_keys.insert(key.clone(),code);}
                        else{p.replica.keys.insert(key.clone(),code);}
                    }
                    positions.insert(key.clone());
                    Progress{position_ms:pos,duration_ms:dur,completed:dur>=121000&&pos as f64/dur as f64>=0.90,updated_ms:when,..Default::default()}
                };
                if remote.get(&key).is_none_or(|prev|prev.updated_ms<=when||reading::past_end(prev)){remote.insert(key,value);}
            }
        }
        if snapshot{
            let mut issues=self.incomplete;
            // Read-only admission never computes a send plan. No missing row
            // deletes local data, and local edits and conflicts always win.
            for (key,at) in library{
                if p.replica.saved_dirty.contains(&key){continue}
                p.saved.insert(key.clone());
                p.replica.known_saved.insert(key.clone());
                p.replica.added.insert(key,at);
            }
            for (key,mut value) in remote{
                if p.conflicts.contains_key(&key)||p.pending.contains(&key)||
                    p.progress.get(&key).is_some_and(|v|v.updated_ms>=value.updated_ms&&!reading::provisional(p,&key,v)){continue}
                if let Some(code)=accepted_keys.remove(&key){p.replica.keys.insert(key.clone(),code);}
                // Keep the actual server sample for comparison. A corrected
                // sample can replace this display-only end even at equal time.
                p.replica.observed.insert(key.clone(),value.clone());
                if reading::past_end(&value){value.position_ms=value.duration_ms;}
                p.progress.insert(key,value);
            }
            if let Some(sets)=self.sets && !p.replica.collections_dirty && p.replica.collection_conflict.is_none(){
                // Refresh the returned folder order, sources and artwork. Retain
                // earlier local-only rows and never overwrite a pending change.
                let mut ordered=sets.clone();
                for old in &p.replica.collections{
                    if sets.iter().all(|new|new["id"]!=old["id"]){
                        ordered.push(old.clone())
                    }else if self.incomplete.collections!=0&&let Some(item)=ordered.iter_mut().find(|v|v["id"]==old["id"]){
                        *item=old.clone()
                    }
                }
                p.replica.collections=ordered;
                if self.incomplete.collections==0&&p.replica.collections==sets{p.replica.collections_base=Some(sets)}
            }
            p.replica.last=now();
            // A valid watched record can already cover a server overrun. Count it
            // once after merging, even if no local progress needed to change.
            // Keep all server issues in the write guard until the next clean read.
            issues.recovered=past_ends.iter().filter(|k|p.progress.get(*k).is_some_and(|v|v.completed)).count();
            p.replica.incomplete=issues;
            return Ok(None)
        }
        // An absent row may be pagination or a server-side cap. Never use
        // absence alone to delete an observed position on this PC.
        for (key,previous) in &p.replica.observed{
            if !p.pending.contains(key)&&!remote.contains_key(key){remote.insert(key.clone(),previous.clone());}
        }
        merge_positions(p,&remote);merge_library(p,&library);if let Some(sets)=self.sets{merge_collections(p,sets)}
        let plan=Plan::build(p,self.session,&positions,&watched)?;
        if plan.is_empty(){p.replica.last=now()}
        Ok(Some(plan))
    }
}
#[derive(Default)]
struct Batch{
    push_library:Vec<Value>,delete_library:Vec<Value>,push_progress:Vec<Value>,delete_progress:Vec<Value>,
    push_watched:Vec<Value>,delete_watched:Vec<Value>,collections:Option<Value>,
}
pub struct Plan{
    pub session:Session,batch:Batch,
}
fn art(value:&str)->Option<String>{
    // Never send Windows paths, signed links or private addresses.
    let u=crate::net::endpoint(value).ok()?;
    if u.query().is_some()||crate::net::local(&u){None}else{Some(u.into())}
}
impl Plan{
    pub fn is_empty(&self)->bool{
        let b=&self.batch;
        b.collections.is_none()&&b.push_progress.is_empty()&&b.push_watched.is_empty()&&b.delete_progress.is_empty()&&
            b.delete_watched.is_empty()&&b.push_library.is_empty()&&b.delete_library.is_empty()
    }
    fn build(p:&Profile,session:Session,positions:&HashSet<String>,watched:&HashSet<String>)->Result<Self>{
        let mut b=Batch::default();
        let mut used=HashMap::new();
        let titles=p.titles.iter().filter(|t|eligible(&t.key())&&t.provider!="local").map(|t|(t.key(),t)).collect::<HashMap<_,_>>();
        for key in &p.replica.saved_dirty{
            let Some(t)=titles.get(key)else{continue};
            let mut item=json!({"content_id":t.id,"content_type":t.kind});
            if p.saved.contains(key){
                item["name"]=json!(t.name);item["release_info"]=json!(t.year);item["genres"]=json!(t.genres);
                item["added_at"]=json!(p.replica.added.get(key).copied().filter(|n|*n>0).unwrap_or_else(now));
                item["poster"]=json!(art(&t.poster));item["background"]=json!(art(&t.art));
                item["imdb_rating"]=json!(t.rating.parse::<f64>().ok());item["description"]=json!(t.description);
                b.push_library.push(item)
            }else{b.delete_library.push(item)}
        }
        for key in &p.pending{
            if p.conflicts.contains_key(key)||p.replica.external.contains(key){continue}
            let Some((title_key,episode_id))=key.split_once('|')else{continue};
            let Some(t)=titles.get(title_key)else{continue};
            let Some(ep)=t.episodes.iter().find(|e|e.id==episode_id)else{continue};
            let Some(v)=p.progress.get(key)else{continue};
            let canonical=p.replica.keys.get(key).cloned().unwrap_or_else(||canonical(t,ep));
            let season=(ep.number>0).then_some(ep.season);let number=(ep.number>0).then_some(ep.number);
            if used.insert(canonical.clone(),key).is_some(){return Err("Two pending edits refer to one server episode. Check the source metadata.".into())}
            if v.completed{
                if !watched.contains(key){b.push_watched.push(json!({"content_id":t.id,"content_type":t.kind,"title":t.name,"season":season,"episode":number,"watched_at":v.updated_ms}))}
            }else if watched.contains(key){b.delete_watched.push(json!({"content_id":t.id,"season":season,"episode":number}))}
            if empty(v)||v.completed{
                if positions.contains(key){b.delete_progress.push(json!(canonical))}
            }else{
                b.push_progress.push(json!({"content_id":t.id,"content_type":t.kind,"season":season,"episode":number,
                    "video_id":ep.id,"progress_key":canonical,"position":v.position_ms,"duration":v.duration_ms,"last_watched":v.updated_ms}))
            }
        }
        if p.replica.collections_dirty&&p.replica.collection_conflict.is_none(){b.collections=Some(json!(&p.replica.collections))}
        Ok(Self{session,batch:b})
    }
    pub fn execute(self,agent:&ureq::Agent,active:&AtomicBool)->Result<Remote>{
        let b=self.batch;
        for (rpc,param,items) in [
            ("sync_push_library_items","p_items",b.push_library),("sync_delete_library_items","p_keys",b.delete_library),
            ("sync_push_watched_items","p_items",b.push_watched),("sync_delete_watched_items","p_keys",b.delete_watched),
            ("sync_push_watch_progress","p_entries",b.push_progress),("sync_delete_watch_progress","p_keys",b.delete_progress)
        ]{
            for chunk in items.chunks(100){
                tasks::check(active)?;
                self.session.confirm(agent,active)?;
                tasks::check(active)?;
                let body=json!({"p_profile_id":self.session.slot,"p_origin_client_id":self.session.account.device,(param):chunk});
                let v=self.session.account.rpc(agent,rpc,body)?;
                if v==false||v["success"]==false{return Err("The server declined an update. Retry to check which changes arrived.".into())}
            }
        }
        if let Some(sets)=b.collections{
            tasks::check(active)?;
            self.session.confirm(agent,active)?;
            tasks::check(active)?;
            self.session.account.rpc(agent,"sync_push_collections",json!({"p_profile_id":self.session.slot,"p_origin_client_id":self.session.account.device,"p_collections_json":sets}))?;
        }
        self.session.pull(agent,active)
    }
}
