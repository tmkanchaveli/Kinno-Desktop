use super::*;
use std::sync::OnceLock;

#[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Debug)]
pub enum Section{Network(usize),Genre(usize),Shelf(usize)}
impl Section{
    pub fn key(self)->String{
        match self{Self::Network(i)=>format!("network-{i}"),Self::Genre(i)=>format!("genre-{i}"),Self::Shelf(i)=>format!("shelf-{i}")}
    }
    pub fn replaced(self,p:&Profile)->bool{
        matches!(self,Self::Shelf(i) if p.shelves.iter().any(|s|!s.hidden&&!s.duplicate&&s.discovery==Some(i)))
    }
}
#[derive(Clone,PartialEq,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Directory{pub scope:String,pub rows:BTreeMap<String,Row>,pub extras:BTreeMap<String,Extras>}
#[derive(Clone,PartialEq,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Row{
    pub network_policy:u8,
    pub keys:Vec<String>,pub at:u64,pub next:Option<usize>,pub partial:bool,pub last:usize,
}
impl Row{
    pub fn fresh(&self,at:u64)->bool{at.checked_sub(self.at).is_some_and(|elapsed|elapsed<HOUR)}
}
// Never display a pre-filter result, even while offline. Keep other caches intact.
const NETWORK_POLICY:u8=1;
impl Directory{
    pub fn row(&self,s:Section)->Option<&Row>{
        self.rows.get(&s.key()).filter(|r|!matches!(s,Section::Network(_))||r.network_policy==NETWORK_POLICY)
    }
}

// Production origins only. Neither UI language nor streaming availability
// identifies where a series was made. Reject unknown and mixed-outside origins.
const NETWORK_ORIGINS:&str="US KR JP AL AD AM AT AZ BY BE BA BG HR CY CZ DK EE FI FR GE DE GR HU IS IE IT XK LV LI LT LU MT MD MC ME NL MK NO PL PT RO RU SM RS SK SI ES SE CH UA GB VA AX FO GI GG IM JE SJ";
fn network_origin(item:&V)->bool{
    let origins=list(item,"origin_country");
    !origins.is_empty()&&origins.iter().all(|country|{
        country.as_str().is_some_and(|code|NETWORK_ORIGINS.split_ascii_whitespace()
            .any(|allowed|allowed.eq_ignore_ascii_case(code.trim())))
    })
}
#[derive(Default)]
pub struct Page{pub titles:Vec<Title>,pub next:Option<usize>,pub partial:bool}
pub fn apply(p:&mut Profile,s:Section,start:usize,batch:Page){
    let mut row=p.discovery.rows.remove(&s.key()).unwrap_or_default();
    if start<=1||matches!(s,Section::Network(_))&&row.network_policy!=NETWORK_POLICY{row.keys.clear()}
    let (mut keys, mut seen)=(row.keys,BTreeSet::new());
    seen.extend(keys.iter().cloned());
    for t in batch.titles{
        if seen.insert(t.key()){keys.push(t.key())}
        crate::providers::update_title(p,t);
    }
    let next=batch.next.filter(|&n|n>start&&n<=500&&keys.len()<1000);
    p.discovery.rows.insert(s.key(),Row{network_policy:if matches!(s,Section::Network(_)){NETWORK_POLICY}else{0},keys,next,at:now(),partial:batch.partial,last:start});
}
pub fn clear_details(p:&mut Profile){
    for t in &mut p.titles{
        if let Some(entry)=p.discovery.extras.get(&t.key())&&let Some(original)=&entry.original{
            let mut clean=(**original).clone();
            if clean.episodes.is_empty(){
                clean.episodes.clone_from(&t.episodes);
                clean.metadata=false
            }
            *t=clean;
        }
    }
    p.discovery.extras.clear();
}
pub fn clear(p:&mut Profile){
    clear_details(p);
    p.discovery=Directory::default();
    p.fetched.clear();p.hits.clear();
    crate::providers::prune(p)
}
pub fn refresh(p:&mut Profile,scope:&str){
    if p.discovery.scope!=scope{
        clear(p);
        p.discovery.scope=scope.into();
    }
}

/// Successful metadata and lists are shared across rails within one profile
/// and one language. Failures are evicted so Retry only repeats missing work.
#[derive(Default,Clone)]
pub struct Cache(Arc<Mutex<BTreeMap<String,Entry>>>);
type Reply=Result<Option<Arc<V>>>;
struct Entry{started:Instant,reply:Arc<OnceLock<Reply>>}
impl Cache{
    fn get(&self,key:String,ttl:u64,load:impl FnOnce()->Result<Option<V>>)->Reply{
        let cell={
            let mut state=self.0.lock().map_err(|_|INVALID)?;
            if state.get(&key).is_some_and(|e|e.started.elapsed()>=Duration::from_millis(ttl)){state.remove(&key);}
            if state.len()>=512&&!state.contains_key(&key)
                &&let Some(first)=state.iter().min_by_key(|(_,e)|e.started).map(|(key,_)|key.clone()){state.remove(&first);}
            state.entry(key.clone()).or_insert_with(||Entry{started:Instant::now(),reply:Default::default()}).reply.clone()
        };
        let reply=cell.get_or_init(||load().map(|v|v.map(Arc::new))).clone();
        if reply.is_err()&&let Ok(mut state)=self.0.lock()&&state.get(&key).is_some_and(|e|Arc::ptr_eq(&cell,&e.reply)){
            state.remove(&key);
        }
        reply
    }
}
fn objects(v:&V,page:usize)->Result<(&[V],usize)>{
    if v["page"]!=page{return Err(INVALID.into())}
    Ok((v["results"].as_array().ok_or(INVALID)?,v["total_pages"].as_u64().ok_or(INVALID)?.min(500)as usize))
}
pub(super) fn references(v:&V,kind:&str)->Result<Vec<u32>>{
    let mut seen=BTreeSet::new();let mut refs=vec![];
    for item in v.as_array().ok_or(INVALID)?{
        if !item.is_object(){return Err(INVALID.into())}
        let Some(id)=number(&item["id"])else{continue};
        if kind_for(text(item,"mediatype"))!=Some(kind)||!matches!(item["adult"],V::Bool(false))&&item["adult"]!=0&&item["adult"]!="0"{continue}
        if seen.insert(id){refs.push(id)}
        if refs.len()>=1000{break}
    }
    Ok(refs)
}
impl Client{
    pub fn page(&self,a:&ureq::Agent,cancel:&AtomicBool,cache:&Cache,s:Section,page:usize,hide:bool)->Result<Page>{
        if !(1..=500).contains(&page){return Err(INVALID.into())}
        let day=today();
        match s{
            Section::Network(i)=>self.network(a,cancel,cache,i,page,&day),
            Section::Genre(i)=>self.genre(a,cancel,cache,i,page,&day),
            Section::Shelf(i)=>self.shelf(a,cancel,cache,i,page,&day,hide),
        }
    }
    fn card(&self,a:&ureq::Agent,cache:&Cache,kind:&str,id:u32)->Reply{
        let path=format!("{}/{id}",api_kind(kind));
        cache.get(path.clone(),24*HOUR,||{
            let Some(data)=self.get(a,&path,&[])?else{return Ok(None)};
            if number(&data["id"])!=Some(id)||kind=="series"&&(!data["networks"].is_array()||list(&data,"networks").iter().any(|v|number(&v["id"]).is_none())){return Err(INVALID.into())}
            Ok(Some(data))
        })
    }
    /// A small shared group resolves metadata in parallel without changing
    /// feed order. A service denial or rate limit stops the current batch.
    fn cards(&self,a:&ureq::Agent,cancel:&AtomicBool,cache:&Cache,kind:&str,ids:&[u32])->Result<Vec<Reply>>{
        use std::sync::atomic::{AtomicUsize,Ordering};
        tasks::check(cancel)?;
        let next=AtomicUsize::new(0);
        let stop=AtomicBool::new(false);
        let replies=(0..ids.len()).map(|_|OnceLock::new()).collect::<Vec<_>>();
        let limited=net::status(429).unwrap_err();
        let run=||->Result<()>{
            while !stop.load(Ordering::Relaxed){
                tasks::check(cancel)?;
                let n=next.fetch_add(1,Ordering::Relaxed);
                let Some(&id)=ids.get(n)else{break};
                let answer=self.card(a,cache,kind,id);
                if let Err(e)=&answer&&(e==AUTH||e==&limited){
                    stop.store(true,Ordering::Relaxed);
                    return Err(e.clone())
                }
                let _=replies[n].set(answer);
            }
            Ok(())
        };
        // Reuse three helpers and this worker for the whole page, including
        // warm lookups. Avoid a thread for each entry on the weekly list.
        std::thread::scope(|scope|{
            let jobs=(1..ids.len().min(4)).map(|_|scope.spawn(run)).collect::<Vec<_>>();
            run()?;
            for job in jobs{job.join().map_err(|_|INVALID)??}
            Ok::<_,String>(())
        })?;
        replies.into_iter().map(|r|r.into_inner().ok_or_else(||INVALID.into())).collect()
    }
    #[allow(clippy::too_many_arguments)]
    fn shelf(&self,a:&ureq::Agent,cancel:&AtomicBool,cache:&Cache,n:usize,page:usize,day:&str,hide:bool)->Result<Page>{
        let (key,_,url,kind)=*SHELVES.get(n).ok_or(INVALID)?;
        let max=matches!(n,3|4);
        if page>1&&max{return Ok(Page::default())}
        let body=cache.get(format!("feed-{key}"),HOUR,||{
            let target=self.feed.as_ref().map_or_else(||url.into(),|base|format!("{base}/lists/{key}/json"));
            let bytes=net::bytes(a,&net::endpoint(&target)?,1_048_576)?;
            let v:V=serde_json::from_slice(&bytes).map_err(|_|INVALID)?;
            references(&v,kind)?;Ok(Some(v))
        })?.ok_or(INVALID)?;
        let refs=references(&body,kind)?;
        let start=(page-1)*20;let target=if max{10}else{20};
        let mut pos=start;let end=refs.len().min(start+if max{30}else{20});
        let mut out=Page::default();
        while pos<end&&out.titles.len()<target{
            let limit=end.min(pos+target-out.titles.len());
            let items=self.cards(a,cancel,cache,kind,&refs[pos..limit])?;
            for entry in items{
                let data=match entry{Ok(Some(v))=>v,Ok(None)=>continue,Err(_)=>{out.partial=true;continue}};
                let Some(t)=self.preview(kind,&data)else{continue};
                if !t.released.is_empty(){
                    let later=t.released.as_str()>day;
                    if n==8&&!later||n!=8&&hide&&later{continue}
                }
                out.titles.push(t)
            }
            pos=limit;
        }
        if !max&&pos<refs.len(){out.next=Some(page+1)}
        Ok(out)
    }
    #[allow(clippy::too_many_arguments)]
    fn popular(&self,a:&ureq::Agent,cache:&Cache,kind:&str,field:&str,id:&str,page:usize,day:&str)->Result<(Vec<Title>,bool)>{
        let path=format!("discover/{}",api_kind(kind));
        let key=format!("{path}/{field}/{id}/{page}/{day}");
        let data=cache.get(key,HOUR,||{
            let page_no=page.to_string();
            let mut query=vec![(field,id),("sort_by","popularity.desc"),("include_adult","false"),("page",&page_no)];
            if kind=="series"{query.push(("first_air_date.lte",day));query.push(("include_null_first_air_dates","false"));}
            else{query.push(("primary_release_date.lte",day))}
            let v=self.get(a,&path,&query)?.ok_or(INVALID)?;
            objects(&v,page)?;Ok(Some(v))
        })?.ok_or(INVALID)?;
        let (rows,total)=objects(&data,page)?;
        let items=rows.iter().take(50)
            .filter(|e|field!="with_networks"||network_origin(e))
            .filter_map(|e|self.preview(kind,e))
            .filter(|t|!t.released.is_empty()&&t.released.as_str()<=day).collect();
        Ok((items,page<total))
    }

    fn genre(&self,a:&ureq::Agent,cancel:&AtomicBool,cache:&Cache,i:usize,start:usize,day:&str)->Result<Page>{
        let (_,_,films,series)=*GENRES.get(i).ok_or(INVALID)?;
        let mut sources=vec![("movie",films),("series",series)];
        sources.retain(|v|!v.1.is_empty());
        let mut seen=BTreeSet::new();let mut out=Page::default();
        for current in start..=(start+2).min(500){
            let mut next=vec![];let mut pages=vec![];
            for &(kind,g) in &sources{
                tasks::check(cancel)?;
                match self.popular(a,cache,kind,"with_genres",g,current,day){
                    Ok((items,more))=>{if more{next.push((kind,g))}pages.push(items);}
                    Err(e)if e==AUTH=>return Err(e),
                    Err(_)=>out.partial=true
                }
            }
            let size=pages.iter().map(Vec::len).max().unwrap_or_default();
            for j in 0..size{
                for page in &pages{
                    if let Some(t)=page.get(j)&&seen.insert(t.key()){out.titles.push(t.clone())}
                }
            }
            sources=next;
            out.next=(!sources.is_empty()).then_some(current+1);
            if out.titles.len()>=20||sources.is_empty()||out.partial{break}
        }
        Ok(out)
    }
    fn network(&self,a:&ureq::Agent,cancel:&AtomicBool,cache:&Cache,i:usize,page:usize,day:&str)->Result<Page>{
        let (id,label)=*NETWORKS.get(i).ok_or(INVALID)?;
        let mut out=Page::default();
        let mut seen=BTreeSet::new();
        if page==1{
            let mut weekly=vec![];let mut ordered=BTreeSet::new();
            for current in 1..=5{
                tasks::check(cancel)?;
                let result=cache.get(format!("weekly-{current}"),HOUR,||{
                    let data=self.get(a,"trending/tv/week",&[("page",&current.to_string())])?.ok_or(INVALID)?;
                    objects(&data,current)?;Ok(Some(data))
                });
                let data=match result{
                    Ok(Some(data))=>data,Err(e) if current==1||e==AUTH=>return Err(e),
                    _=>{out.partial=true;break}
                };
                let (rows,total)=objects(&data,current)?;
                for row in rows{
                    let Some(n)=number(&row["id"])else{continue};
                    if ordered.len()==100{break}
                    if !ordered.insert(n)||!network_origin(row){continue}
                    if let Some(t)=self.preview("series",row)&&!t.released.is_empty()&&t.released.as_str()<=day{weekly.push((n,t))}
                }
                if current>=total||ordered.len()>=100{break}
            }
            let ids=weekly.iter().map(|v|v.0).collect::<Vec<_>>();
            for ((_,mut t),data) in weekly.into_iter().zip(self.cards(a,cancel,cache,"series",&ids)?){
                let details=match data{Ok(Some(v))=>v,Ok(None)=>continue,Err(_)=>{out.partial=true;continue}};
                let members=list(&details,"networks");
                if members.iter().any(|n|number(&n["id"])==Some(id)){
                    t.networks=names(&details,"networks");
                    if t.networks.is_empty(){t.networks.push(label.into())}
                    if seen.insert(t.key()){out.titles.push(t)}
                }
            }
            // Filling a broken ranking with popularity would conceal a partial
            // result. Keep its successful titles and offer a row-level retry.
            if out.partial{return Ok(out)}
        }
        if out.titles.len()>=20{
            out.titles.truncate(20);out.next=Some(2);
        }else{
            tasks::check(cancel)?;
            // Continue with page 1 when the weekly rail was already full.
            // Every following page deduplicates the previous one on apply.
            let first=page.saturating_sub(1).max(1);
            // Skip empty filtered pages without an unbounded scan of a network.
            for popular in first..=(first+2).min(500){
                tasks::check(cancel)?;
                match self.popular(a,cache,"series","with_networks",&id.to_string(),popular,day){
                    Ok((items,more))=>{
                        for mut t in items{
                            if seen.insert(t.key()){t.networks=vec![label.into()];out.titles.push(t)}
                        }
                        out.next=more.then_some(popular+2);
                        if !more||!out.titles.is_empty(){break}
                    }
                    Err(e)if out.titles.is_empty()=>return Err(e),
                    Err(_)=>{out.partial=true;break}
                }
            }
        }
        Ok(out)
    }
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn origins_are_strict_and_network_only(){
        use serde_json::json;
        for a in [json!(["US"]),json!(["jp"," KR "]),json!(["FR","GB","DE","GE"]),json!(["IS","UA"])]{
            assert!(network_origin(&json!({"origin_country":a})))
        }
        for a in [json!(["TR"]),json!(["BR"]),json!(["IN"]),json!(["US","CA"]),json!(["KR",null]),json!([""]),json!(["XX"]),json!([]),json!("US"),V::Null]{
            assert!(!network_origin(&json!({"origin_country":a,"original_language":"en"})))
        }
        let mut p=Profile::new(1,"Test");
        let n=Section::Network(0);
        let g=Section::Genre(0);
        let old:Row=serde_json::from_value(json!({"keys":["series:old"],"next":3})).unwrap();
        for s in [n,g]{p.discovery.rows.insert(s.key(),old.clone());}
        assert!(p.discovery.row(n).is_none());
        assert_eq!(p.discovery.row(g).unwrap().keys,["series:old"]);
        apply(&mut p,n,3,Page::default());
        assert!(p.discovery.row(n).unwrap().keys.is_empty());
    }
    #[test]fn order_is_not_rank(){
        let data=serde_json::json!([
            {"id":5,"mediatype":"show","adult":0,"rank":35},
            {"id":5,"mediatype":"show","adult":false,"rank":1},
            {"id":9,"mediatype":"movie","adult":0},
            {"id":8,"mediatype":"show","adult":1},
            {"id":7,"mediatype":"show"},
            {"id":"2","mediatype":"show","adult":false,"rank":5}
        ]);
        assert_eq!(references(&data,"series").unwrap(),[5,2]);
        assert_eq!(references(&data,"movie").unwrap(),[9]);
        assert!(references(&serde_json::json!([42]),"movie").is_err());
        for bad in ["2024","2023-02-29","2026-13-01","2026-10-88"]{assert!(date(bad).is_empty())}
        assert_eq!(date("2024-02-29"),"2024-02-29");
    }
    #[test]fn typed_dedup_and_cache_expiry(){
        let mut p=Profile::new(1,"Test");
        let item=|kind:&str|Title{id:"tmdb:1".into(),provider:"tmdb".into(),kind:kind.into(),..Default::default()};
        let s=Section::Genre(1);
        apply(&mut p,s,1,Page{titles:vec![item("movie"),item("series"),item("series")],next:Some(4),partial:false});
        let row=p.discovery.row(s).unwrap();
        assert_eq!(row.keys,["movie:tmdb:1","series:tmdb:1"]);
        assert!(!row.fresh(row.at-1));assert!(row.fresh(row.at+HOUR-1));assert!(!row.fresh(row.at+HOUR));
        p.saved.insert("movie:tmdb:1".into());clear(&mut p);
        assert_eq!(p.titles.len(),1);
        assert_eq!(p.titles[0].kind,"movie");
    }
}
