use super::*;
use std::collections::BTreeMap;
use time::{OffsetDateTime,format_description::well_known::Rfc3339};

/// An encoded server item keeps a stable identity independent of its title
/// or the (possibly shared) external movie database id.
#[derive(Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Item{pub connection:String,pub id:String,pub library:String,pub ids:BTreeMap<String,String>}
impl Item{
    pub fn encode(&self)->String{
        format!("srv1:{}:{}",self.connection,self.id.replace('%',"%25").replace(':',"%3A"))
    }
    pub fn parse(key:&str)->Option<Self>{
        let (connection,raw)=key.strip_prefix("srv1:")?.split_once(':')?;
        if !valid(connection)||!valid(raw)||raw.contains([':','|']){return None}
        let id=raw.replace("%3a",":").replace("%3A",":").replace("%25","%");
        Some(Self{connection:connection.into(),id,..Default::default()})
    }
    pub fn active<'a>(&self,p:&'a Profile)->Option<&'a Connection>{
        connected(p).find(|c|c.id==self.connection&&(self.library.is_empty()||self.library=="resume"||c.libraries.iter().any(|l|l.selected&&l.id==self.library)))
    }
    pub fn imdb(&self)->Option<&str>{
        self.ids.get("imdb").filter(|s|s.starts_with("tt")&&s.len()>2&&s[2..].bytes().all(|c|c.is_ascii_digit())).map(String::as_str)
    }
}
#[derive(Default)]
pub struct Page{pub titles:Vec<Title>,pub states:Vec<Projection>,pub count:usize,pub more:bool}
pub struct Projection{pub key:String,pub value:Progress}
fn labels(v:&V,key:&str)->Vec<String>{
    array(v,key).iter().take(50).filter_map(|item|{
        let s=if let Some(n)=item.as_str(){n}else{text(item,"Name")};
        (!s.trim().is_empty()).then(||s.chars().take(150).collect())
    }).collect()
}
fn ticks(item:&V,key:&str)->u64{item[key].as_u64().unwrap_or_default()/10_000}
fn int(item:&V,key:&str)->u32{item[key].as_u64().unwrap_or_default().min(100_000) as u32}
fn summary(item:&V)->String{text(item,"Overview").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(4096).collect()}
fn release(item:&V)->String{text(item,"PremiereDate").chars().take(10).collect()}
fn project(t:&Title,ep:&Episode,raw:&V)->Option<Projection>{
    let state=&raw["UserData"];
    let value=Progress{
        position_ms:ticks(state,"PlaybackPositionTicks"),duration_ms:ticks(raw,"RunTimeTicks"),
        updated_ms:OffsetDateTime::parse(text(state,"LastPlayedDate"),&Rfc3339).map(|t|(t.unix_timestamp_nanos().max(0)/1_000_000)as u64).unwrap_or(0),
        completed:state["Played"]==true,..Default::default()
    };
    (value.updated_ms>0||value.completed||value.position_ms>0).then(||Projection{key:t.episode_key(ep),value})
}
impl Connection{
    fn image(&self,id:&str,kind:&str,tag:&str,width:usize)->String{
        if !self.safe_id(id)||!valid(tag)||!self.safe_label(tag){return String::new()}
        let Ok(mut url)=self.url(&format!("/Items/{}/Images/{kind}",segment(id)))else{return String::new()};
        url.query_pairs_mut().append_pair("tag",tag).append_pair("maxWidth",&width.to_string());
        url.to_string()
    }
    fn episode(&self,v:&V)->Option<Episode>{
        let item=required(v,"Id").ok()?;
        if !self.safe_id(&item){return None}
        let id=Item{connection:self.id.clone(),id:item.clone(),..Default::default()}.encode();
        let released=release(v);
        Some(Episode{id,season:int(v,"ParentIndexNumber"),number:int(v,"IndexNumber"),
            title:name(v,"Name"),overview:summary(v),art:self.image(&item,"Primary",text(&v["ImageTags"],"Primary"),640),
            unavailable:v["IsMissing"]==true||providers::future(&released),released,..Default::default()})
    }
    fn map(&self,raw:&V,library:&str)->Option<(Title,Option<Projection>)>{
        let kind=match text(raw,"Type").to_ascii_lowercase().as_str(){
            "movie"=>"movie","series"|"episode"=>"series","boxset"|"folder"=>"collection",_=>return None
        };
        let ep=text(raw,"Type").eq_ignore_ascii_case("Episode");
        let id=required(raw,if ep{"SeriesId"}else{"Id"}).ok()?;
        if !self.safe_id(&id){return None}
        let mut item=Item{connection:self.id.clone(),id:id.clone(),library:library.into(),..Default::default()};
        if !ep&&let Some(obj)=raw["ProviderIds"].as_object(){
            for (k,v) in obj.iter().take(40){if let Some(value)=v.as_str()&&valid(value){item.ids.insert(k.to_ascii_lowercase(),value.into());}}
        }
        let title=name(raw,if ep{"SeriesName"}else{"Name"});if title.is_empty(){return None}
        let date=release(raw);let minutes=ticks(raw,"RunTimeTicks")/60_000;let year=int(raw,"ProductionYear");
        let tag=if ep{text(raw,"SeriesPrimaryImageTag")}else{text(&raw["ImageTags"],"Primary")};
        let background=array(raw,if ep{"ParentBackdropImageTags"}else{"BackdropImageTags"}).first().and_then(V::as_str).unwrap_or_default();
        let mut t=Title{id:item.encode(),kind:kind.into(),name:title,description:if ep{String::new()}else{summary(raw)},
            poster:self.image(&id,"Primary",tag,500),art:self.image(&id,"Backdrop",background,1600),provider:self.row_source(),
            released:date,server:Some(item),genres:labels(raw,"Genres"),networks:labels(raw,"Studios"),
            runtime:if minutes>0{format!("{minutes} min")}else{String::new()},
            year:if year>0{year.to_string()}else{String::new()},
            rating:raw["CommunityRating"].as_f64().map_or_else(String::new,|x|format!("{x:.1}")),..Default::default()};
        for p in array(raw,"People").iter().take(120){
            let name=name(p,"Name");if name.is_empty(){continue}
            match text(p,"Type"){"Actor"=>t.cast.push(name),"Director"=>t.director.push(name),_=>{}}
        }
        let mut state=None;
        if (kind=="movie"||ep)&&let Some(e)=self.episode(raw){
            if self.import_watch_state{state=project(&t,&e,raw)}
            t.episodes.push(e)
        }
        Some((t,state))
    }
    fn read_list(&self,agent:&ureq::Agent,mut url:Url,lib:&str,start:usize,limit:usize)->Result<Page>{
        url.query_pairs_mut().append_pair("startIndex",&start.to_string()).append_pair("limit",&limit.to_string())
            .append_pair("fields","Overview,Genres,Studios,ProviderIds,MediaSources,RunTimeTicks").append_pair("enableUserData","true")
            .append_pair("imageTypeLimit","1").append_pair("enableImageTypes","Primary,Backdrop,Logo");
        let data=self.request(agent,url,Method::Get)?;
        let entries=data["Items"].as_array().ok_or(BAD)?;
        let mut out=Page{count:entries.len().min(limit),..Default::default()};
        out.more=out.count>0&&data["TotalRecordCount"].as_u64().map_or(out.count>=limit,|n|((start+out.count)as u64)<n);
        for raw in entries.iter().take(limit){
            if let Some((t,state))=self.map(raw,lib){
                out.titles.push(t);out.states.extend(state)
            }
        }
        Ok(out)
    }
    pub fn library(&self,agent:&ureq::Agent,lib:&str,skip:usize)->Result<Page>{
        if !self.enabled||!self.usable(){return Err(EXPIRED.into())}
        if lib=="resume"{
            let mut page=Page::default();
            // Two libraries may hold the same kind. Filtering the global
            // resume endpoint by "Movie" would also show deselected films.
            let mut selected=self.libraries.iter().filter(|l|l.selected&&l.kind!="COLLECTION");
            let mut rank=BTreeMap::new();
            let mut seen=BTreeSet::new();
            for l in selected.by_ref().take(32){
                let mut url=self.user_url(if self.emby(){"/Items/Resume"}else{"/UserItems/Resume"})?;
                url.query_pairs_mut().append_pair("parentId",&l.id).append_pair("mediaTypes","Video")
                    .append_pair("includeItemTypes",match l.kind.as_str(){"MOVIE"=>"Movie","SERIES"=>"Episode",_=>"Movie,Episode"});
                let mut batch=self.read_list(agent,url,&l.id,0,50)?;
                batch.titles.retain(|t|l.kind=="MIXED"||l.kind.eq_ignore_ascii_case(&t.kind));
                let allowed=batch.titles.iter().flat_map(|t|t.episodes.iter().map(|e|t.episode_key(e))).collect::<BTreeSet<_>>();
                batch.states.retain(|s|allowed.contains(&s.key));
                for projection in &batch.states{rank.insert(projection.key.clone(),projection.value.updated_ms);}
                page.titles.extend(batch.titles);
                page.states.extend(batch.states);
            }
            page.titles.sort_by_cached_key(|t|std::cmp::Reverse(t.episodes.first().and_then(|e|rank.get(&t.episode_key(e))).copied().unwrap_or_default()));
            page.titles.retain(|t|seen.insert(t.key()));
            page.titles.truncate(50);page.count=page.titles.len();
            return Ok(page)
        }
        let l=self.libraries.iter().find(|l|l.id==lib&&l.selected).ok_or(DENIED)?;
        let mut u=self.user_url("/Items")?;
        u.query_pairs_mut().append_pair("parentId",lib).append_pair("recursive",if l.kind=="COLLECTION"{"false"}else{"true"})
            .append_pair("includeItemTypes",item_type(l)).append_pair("sortBy","DateCreated,SortName").append_pair("sortOrder","Descending");
        self.read_list(agent,u,lib,skip,50)
    }
    pub fn collection(&self,agent:&ureq::Agent,item:&Item,skip:usize)->Result<Page>{
        self.authorize(item)?;
        let mut url=self.user_url("/Items")?;
        url.query_pairs_mut().append_pair("parentId",&item.id).append_pair("recursive","false").append_pair("includeItemTypes","Movie,Series,BoxSet");
        self.read_list(agent,url,&item.library,skip,50)
    }
    pub fn search(&self,agent:&ureq::Agent,q:&str,cancel:&AtomicBool)->Result<Vec<Title>>{
        crate::tasks::check(cancel)?;
        if !self.enabled||!self.usable(){return Err(REMOVED.into())}
        if q.len()>512||!self.safe_label(q){return Err("Use a short title to search the server.".into())}
        let mut out=vec![];let mut last=None;
        for l in self.libraries.iter().filter(|l|l.selected).take(32){
            crate::tasks::check(cancel)?;
            let mut u=self.user_url("/Items")?;
            u.query_pairs_mut().append_pair("parentId",&l.id).append_pair("searchTerm",q)
                .append_pair("recursive","true").append_pair("includeItemTypes",item_type(l));
            match self.read_list(agent,u,&l.id,0,30){
                Ok(page)=>out.extend(page.titles),
                Err(e) if e==EXPIRED=>return Err(e),
                Err(e)=>last=Some(e)
            }
        }
        crate::tasks::check(cancel)?;
        if out.is_empty()&&let Some(msg)=last{return Err(msg)}
        Ok(out)
    }
    pub(super) fn get(&self,agent:&ureq::Agent,id:&str,fields:&str)->Result<V>{
        let mut url=self.user_url(&format!("/Items/{}",segment(id)))?;
        url.query_pairs_mut().append_pair("fields",fields).append_pair("enableUserData","true");
        let value=self.request(agent,url,Method::Get)?;
        if text(&value,"Id")!=id{return Err(BAD.into())}
        Ok(value)
    }


    pub fn detail(&self,agent:&ureq::Agent,item:&Item,metadata:&[Addon],cancel:&AtomicBool)->Result<(Title,Vec<Projection>)>{
        crate::tasks::check(cancel)?;
        self.authorize(item)?;
        let raw=self.get(agent,&item.id,"Overview,Genres,People,Studios,ProviderIds,RunTimeTicks,MediaSources")?;
        let (mut t,state)=self.map(&raw,&item.library).ok_or(BAD)?;
        let mut states=state.into_iter().collect::<Vec<_>>();
        if t.kind=="series"{
            crate::tasks::check(cancel)?;
            let mut url=self.url(&format!("/Shows/{}/Episodes",segment(&item.id)))?;
            url.query_pairs_mut().append_pair("userId",&self.remote_user_id)
                .append_pair("fields","Overview,ProviderIds").append_pair("enableUserData","true");
            let list=self.request(agent,url,Method::Get)?;
            let mut seen=BTreeSet::new();
            for row in list["Items"].as_array().ok_or(BAD)?.iter().take(10000){
                if !text(row,"Type").is_empty()&&!text(row,"Type").eq_ignore_ascii_case("Episode"){continue}
                if !text(row,"SeriesId").is_empty()&&text(row,"SeriesId")!=item.id{continue}
                let Some(e)=self.episode(row)else{continue};
                if seen.insert(e.id.clone()){
                    if self.import_watch_state{states.extend(project(&t,&e,row))}
                    t.episodes.push(e)
                }
            }
            t.episodes.sort_by_key(|e|(e.season==0,e.season,e.number));
        }
        if self.use_catalog_metadata&&let Some(imdb)=t.server.as_ref().and_then(Item::imdb){
            for a in metadata.iter().filter(|a|a.allows("meta",&t.kind,imdb)).take(3){
                crate::tasks::check(cancel)?;
                if let Ok(mut overlay)=providers::metadata(agent,a,&t.kind,imdb){
                    // Only public external ids leave the server scope. Keep
                    // the server's primary key, edition and episode list.
                    overlay.id=t.id;overlay.provider=t.provider;overlay.episodes=t.episodes;overlay.server=t.server;
                    if overlay.art.is_empty(){overlay.art=t.art}
                    if overlay.poster.is_empty(){overlay.poster=t.poster}
                    if overlay.description.is_empty(){overlay.description=t.description}
                    t=overlay;break
                }
            }
        }
        crate::tasks::check(cancel)?;
        t.metadata=true;Ok((t,states))
    }
}
pub fn order(d:&Data,available:&mut Vec<Shelf>){
    let p=d.active();
    for c in connected(p){
        let owner=c.row_source();
        for (lib,name,kind) in std::iter::once(("resume","Continue Watching","mixed".to_owned())).chain(c.libraries.iter().filter(|l|l.selected).map(|l|(l.id.as_str(),l.name.as_str(),l.kind.to_ascii_lowercase()))){
            let id=format!("server:{}:{lib}",c.id);let title=format!("{} · {name}",c.name);
            let mut s=p.shelves.iter().find(|s|s.source==owner&&s.id==id).cloned().unwrap_or_default();
            s.id=id;s.source=owner.clone();s.title=title.clone();s.default_title=title;s.kind=kind;s.catalog=lib.into();
            available.push(s)
        }
    }
}
fn states(p:&mut Profile,states:Vec<Projection>){
    for Projection{key,value} in states{
        // No timestamp means this is advisory initial state. Never replace
        // newer local progress with the default 0 or an undated snapshot.
        if p.progress.get(&key).is_none_or(|v|v.updated_ms<value.updated_ms)&&!p.pending.contains(&key)
            &&!key.split_once('|').is_some_and(|(_,item)|p.server_marks.contains_key(item)){
            p.progress.insert(key,value);
        }
    }
}
pub fn apply_detail(p:&mut Profile,t:Title,events:Vec<Projection>){
    providers::update_title(p,t);states(p,events)
}
pub fn apply(p:&mut Profile,row:&str,skip:usize,page:Page){
    let Some(i)=p.shelves.iter().position(|s|s.id==row)else{return};
    if skip>0&&p.shelves[i].skip!=skip{return}
    let Page{titles,count,more,states:events}=page;
    providers::apply_batch(p,row,skip,more,providers::Batch{titles,count});
    states(p,events)
}
pub fn prune(p:&mut Profile,keys:&BTreeSet<String>){
    p.titles.retain(|t|!t.provider.starts_with("server-")||keys.contains(&t.key()))
}

