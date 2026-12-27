//! Catalog collections retain the wire objects verbatim, including fields a
//! later version may own. Personal folders are separate and never pushed.
use crate::{model::*,providers::{self,Batch,Catalog},storage::Result,sync};
use ring::rand::{SecureRandom,SystemRandom};
use serde_json::{json,Value as V};
use serde::{Serialize,Deserialize};
use std::collections::{BTreeSet,HashSet};
mod lists;
pub use lists::{Load,Reply,source_key};

pub fn text<'a>(v:&'a V,key:&str)->&'a str{v.get(key).and_then(V::as_str).unwrap_or_default()}
pub fn id(v:&V)->&str{text(v,"id")}
pub fn title(v:&V)->&str{text(v,"title").trim()}
pub fn folders(v:&V)->&[V]{v["folders"].as_array().map_or(&[],Vec::as_slice)}
pub fn sources(v:&V)->&[V]{
    v["sources"].as_array().filter(|list|!list.is_empty()).or_else(||v["catalogSources"].as_array()).map_or(&[],Vec::as_slice)
}
pub fn genre(v:&V)->Option<&str>{
    let g=text(v,"genre").trim();
    (!g.is_empty()&&!g.eq_ignore_ascii_case("none")).then_some(g)
}
pub fn key(v:&V)->String{format!("collection_{}",id(v))}
/// Imported browse shortcuts remain available in Collections. Match provider
/// IDs so a user's own collection with the same display name is unaffected.
pub fn on_home(id:&str)->bool{
    !matches!(id,"arvio-service"|"arvio-genre"|"arvio-franchise"|"arvio-decade")
}
pub fn uid()->Result<String>{
    let mut b=[0u8;16];
    SystemRandom::new().fill(&mut b).map_err(|_|"Could not assign an identifier. Please try again.")?;
    b[6]=(b[6]&15)|64;b[8]=(b[8]&63)|128;
    let hex=format!("{:032x}",u128::from_be_bytes(b));
    Ok(format!("{}-{}-{}-{}-{}",&hex[..8],&hex[8..12],&hex[12..16],&hex[16..20],&hex[20..]))
}
pub fn new_folder()->Result<V>{Ok(json!({"id":uid()?,"title":"","tileShape":"landscape","sources":[]}))}
pub fn new_set()->Result<V>{Ok(json!({"id":uid()?,"title":"","viewMode":"TABBED_GRID","folders":[]}))}
pub fn find<'a>(p:&'a Profile,key:&str)->Option<&'a V>{p.replica.collections.iter().find(|c|id(c)==key)}
pub fn set_sources(folder:&mut V,list:Vec<V>){
    // Clear the legacy projection on removal too. An empty modern array
    // otherwise brings old entries back through the catalogSources fallback.
    if folder.get("catalogSources").is_some(){
        folder["catalogSources"]=V::Array(list.iter().filter(|s|is_addon(s)).cloned().collect())
    }
    folder["sources"]=V::Array(list)
}
fn is_addon(s:&V)->bool{let name=text(s,"provider");name.is_empty()||name.eq_ignore_ascii_case("addon")}
pub fn source(a:&Addon,c:&Catalog,filter:Option<&str>)->V{
    json!({"provider":"addon","addonId":a.id,"type":c.kind,"catalogId":c.id,"genre":filter})
}
pub fn same_source(x:&V,y:&V)->bool{
    if !is_addon(x)||!is_addon(y){
        return x==y||lists::normalized(x).is_some_and(|key|lists::normalized(y)==Some(key))
    }
    ["addonId","type","catalogId"].iter().all(|k|text(x,k)==text(y,k))&&genre(x)==genre(y)
}
/// Match the declared provider first, including the legacy comma suffix.
/// Another enabled provider can only serve the same exact type and catalog.
pub fn resolve<'a>(d:&'a Data,src:&V)->Option<(&'a Addon,&'a Catalog)>{
    if !is_addon(src){return None}
    let addon=text(src,"addonId");let catalog=text(src,"catalogId");let kind=text(src,"type");
    if addon.is_empty()||catalog.is_empty()||kind.is_empty(){return None}
    let mut active=d.addons().iter().filter(|a|a.enabled&&!a.needs_setup);
    let matching=|c:&&Catalog|c.kind==kind&&c.id==catalog;
    if let Some(a)=active.clone().find(|a|a.id==addon){
        let base=catalog.split_once(',').map(|x|x.0);
        if let Some(c)=a.catalogs.iter().find(matching).or_else(||a.catalogs.iter().find(|c|c.kind==kind&&Some(c.id.as_str())==base)){return Some((a,c))}
    }
    active.find_map(|a|a.catalogs.iter().find(matching).map(|c|(a,c)))
}
pub fn label(d:&Data,v:&V)->String{
    let name=if !title(v).is_empty(){title(v)}else if let Some((_,c))=resolve(d,v){&c.name}
        else if !text(v,"catalogId").is_empty(){text(v,"catalogId")}
        else if !text(v,"provider").is_empty(){text(v,"provider")}else{"Unavailable source"};
    // Opaque manifests and paths can contain credentials.
    let safe=if name.contains("://")||name.contains('?'){"Catalog"}else{name};
    genre(v).map_or_else(||safe.to_string(),|g|format!("{safe} · {g}"))
}
pub fn valid_name(name:&str)->Result<String>{
    let name=name.trim();
    if name.is_empty()||name.chars().count()>128||name.chars().any(char::is_control){return Err("Use a name between 1 and 128 characters.".into())}
    Ok(name.to_owned())
}
fn local_free(p:&Profile,new:&str,except:Option<&str>)->Result<()>{
    let target=valid_name(new)?.to_lowercase();
    if p.folders.keys().any(|s|Some(s.as_str())!=except&&s.to_lowercase()==target){return Err("This profile already has a folder with that name.".into())}
    Ok(())
}
pub fn local(p:&mut Profile,name:&str,item:Option<&str>,create:bool)->Result<()>{
    let name=if create{let n=valid_name(name)?;local_free(p,&n,None)?;n}else{name.to_owned()};
    if create{p.folders.insert(name.clone(),Vec::new());}
    let list=p.folders.get_mut(&name).ok_or("This folder has changed. Open it again.")?;
    if let Some(key)=item{
        if let Some(i)=list.iter().position(|k|k==key){list.remove(i);}
        else{list.push(key.into());sync::Replica::saved(p,key,true)}
    }
    Ok(())
}
pub fn rename(p:&mut Profile,old:&str,next:Option<&str>)->Result<()>{
    let next=next.map(valid_name).transpose()?;
    if let Some(name)=&next{local_free(p,name,Some(old))?}
    let items=p.folders.remove(old).ok_or("This folder has changed. Open it again.")?;
    if let Some(name)=next{p.folders.insert(name,items);}
    Ok(())
}
/// Refuse a stale editor if a background pull won the race.
pub fn save(d:&mut Data,original:Option<&V>,updated:Option<V>)->Result<()>{
    let r=&mut d.active_mut().replica;
    if r.collection_conflict.is_some(){return Err("Resolve the difference in Sync before changing collections.".into())}
    let mut all=r.collections.clone();
    let index=original.map(|old|all.iter().position(|x|x==old).ok_or("This collection changed. Reopen it before editing.")).transpose()?;
    match (index,updated){
        (Some(i),None)=>{all.remove(i);}
        (Some(i),Some(next)) if id(&next)==id(&all[i])=>all[i]=next,
        (None,Some(next))=>all.push(next),
        _=>return Err("Choose an existing collection.".into())
    }
    if all==r.collections{return Ok(())}
    r.edited_collections(sync::collections(V::Array(all))?);
    providers::order(d);
    Ok(())
}
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
pub struct Page{pub keys:Vec<String>,pub next:usize,pub more:bool,pub updated:u64}
pub fn query_id(a:&Addon,c:&Catalog,genre:Option<&str>)->String{
    // Tuple serialization avoids collisions when an id contains separators.
    serde_json::to_string(&(a.identity(),&c.kind,&c.id,genre)).expect("text tuple")
}
pub fn page(d:&Data,v:&V)->Option<Page>{
    let p=d.active();
    if !p.set_pages.is_empty()&&let Some(page)=p.set_pages.get(&source_key(d,v).ok()?){return Some(page.clone())}
    let(a,c)=resolve(d,v)?;
    if genre(v).is_none()&&let Some(s)=p.shelves.iter().find(|s|s.id==a.key(c)&&s.source==a.identity()&&!s.titles.is_empty()){
        return Some(Page{keys:s.titles.clone(),more:s.more,next:s.skip,updated:now()})
    }
    None
}
pub fn apply(p:&mut Profile,id:&str,mut page:Page,skip:usize,can_page:bool,batch:Batch)->Result<()>{
    if skip>0&&skip!=page.next{return Err("The catalog changed. Refresh the folder.".into())}
    if skip==0{page.keys.clear()}
    let before=page.keys.len();
    let mut seen=page.keys.iter().cloned().collect::<HashSet<_>>();
    for t in batch.titles{
        if seen.insert(t.key()){page.keys.push(t.key());}
        providers::update_title(p,t)
    }
    page.next=skip+batch.count;page.updated=now();
    page.more=can_page&&batch.count>0&&page.keys.len()>before&&page.keys.len()<2000;
    p.set_pages.insert(id.into(),page);
    Ok(())
}
pub fn retain(d:&mut Data){
    if d.active().set_pages.is_empty(){return}
    let allowed=d.active().replica.collections.iter().flat_map(folders).flat_map(sources).filter_map(|s|{
        source_key(d,s).ok()
    }).collect::<BTreeSet<_>>();
    d.active_mut().set_pages.retain(|key,_|allowed.contains(key));
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn imported_shortcuts_leave_home_but_stay_in_collections(){
        let mut d=Data::default();
        let ids=["arvio-service","arvio-genre","arvio-featured","arvio-franchise","arvio-decade","custom"];
        let sets=ids.map(|key|json!({"id":key,"title":"Services","folders":[{"id":"f"}]}));
        d.active_mut().replica.collections=sets.to_vec();
        providers::project_rows(&mut d);
        assert_eq!(d.active().shelves.iter().map(|s|s.catalog.as_str()).collect::<Vec<_>>(),["arvio-featured","custom"]);
        assert_eq!(d.active().replica.collections,sets);
    }
    fn setup()->Data{
        let mut d=Data::default();
        for name in ["aa","bb"]{
            d.active_mut().addons.push(Addon{
                enabled:true,id:name.into(),name:name.into(),manifest:format!("https://{name}.example/manifest.json"),
                catalogs:vec![Catalog{kind:"series".into(),id:"latest".into(),name:"New".into(),home:true,..Default::default()}],..Default::default()
            });
        }
        d
    }
    #[test]fn legacy_keys_and_conflicts(){
        let mut d=setup();
        let mut set=new_set().unwrap();
        set["title"]=json!("Friday");set["pinToTop"]=json!(true);
        set["untouched"]=json!({"source":"original"});
        set["folders"]=json!([{"id":"f","title":"A","catalogSources":[{"type":"series","addonId":"bb","catalogId":"latest,old","genre":"None","opaque":true}]}]);
        let src=&sources(&folders(&set)[0])[0];
        assert!(genre(src).is_none());
        assert_eq!(resolve(&d,src).unwrap().0.id,"bb");
        save(&mut d,None,Some(set.clone())).unwrap();
        assert!(d.active().shelves[0].exclude_hero);
        assert_eq!(d.active().shelves[0].id,key(&set));
        assert!(d.active().replica.collections_dirty);
        let mut changed=set.clone();changed["title"]=json!("Saturday");
        save(&mut d,Some(&set),Some(changed.clone())).unwrap();
        assert!(save(&mut d,Some(&set),None).is_err());
        assert_eq!(d.active().replica.collections[0]["untouched"]["source"],"original");
        set_sources(&mut changed["folders"][0],vec![]);
        assert!(sources(&changed["folders"][0]).is_empty());
        d.active_mut().replica.collection_conflict=Some(Vec::new());
        assert!(save(&mut d,None,Some(new_set().unwrap())).is_err());
    }
    #[test]fn local_folder_does_not_remove_library(){
        let mut d=Data::default();let p=d.active_mut();
        local(p," Today ",Some("movie:tt3"),true).unwrap();
        assert!(local(p,"TODAY",Some("movie:tt3"),true).is_err());
        assert_eq!(p.folders["Today"],["movie:tt3"]);
        rename(p,"Today",Some("tomorrow")).unwrap();rename(p,"tomorrow",None).unwrap();
        assert!(p.saved.contains("movie:tt3")&&p.folders.is_empty());
        assert!(!p.replica.collections_dirty)
    }
    #[test]fn catalog_cache_is_typed_and_uses_enabled_provider(){
        let mut d=setup();
        let src=json!({"type":"series","addonId":"bb","catalogId":"latest","genre":"Drama"});
        let (a,c)=resolve(&d,&src).unwrap();
        let q=query_id(a,c,genre(&src));
        assert_ne!(q,query_id(a,c,None));
        let batch=||Batch{count:3,titles:vec![Title{id:"42".into(),kind:"series".into(),..Default::default()},Title{id:"42".into(),kind:"movie".into(),..Default::default()}]};
        apply(d.active_mut(),&q,Page::default(),0,true,batch()).unwrap();
        let page1=page(&d,&src).unwrap();assert!(page1.more);assert_eq!(page1.next,3);
        apply(d.active_mut(),&q,page1,3,true,batch()).unwrap();
        let page2=page(&d,&src).unwrap();assert!(!page2.more);assert_eq!(page2.keys.len(),2);
        d.active_mut().addons[1].enabled=false;
        assert_eq!(resolve(&d,&src).unwrap().0.id,"aa");assert!(page(&d,&src).is_none());
        retain(&mut d);assert!(d.active().set_pages.is_empty())
    }
}

