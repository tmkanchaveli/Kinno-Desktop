//! Stremio HTTP transports for configured providers. Manifests and resources
//! are data, never commands, HTML, local paths or an implicit setup action.
use crate::{model::*,net,storage::Result,labels::SHELVES};
pub use crate::integrations::debrid::projection::{eligible,merge_availability,project};
use serde::{Deserialize,Serialize};
use serde_json::Value as V;
use std::collections::{BTreeMap,BTreeSet};
use url::Url;
use sha2::{Digest,Sha256};
use time::{OffsetDateTime,format_description::well_known::Rfc3339};
mod facts;
pub use facts::related_titles;
pub(crate) use facts::detail_fields;

#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Resource{pub name:String,pub types:Vec<String>,pub prefixes:Vec<String>}
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Catalog{pub kind:String,pub id:String,pub name:String,pub search:bool,pub home:bool,pub paging:bool,pub genres:Vec<String>}
impl Addon{
    pub fn allows(&self,name:&str,kind:&str,id:&str)->bool{
        self.enabled&&!self.needs_setup&&self.resources.iter().any(|r|r.name==name&&(r.types.is_empty()||r.types.iter().any(|t|t==kind))&&(r.prefixes.is_empty()||r.prefixes.iter().any(|p|id.starts_with(p))))
    }
    pub fn display(&self)->&str{if self.alias.is_empty(){&self.name}else{&self.alias}}
    pub fn identity(&self)->String{format!("addon-{:x}",Sha256::digest(self.manifest.as_bytes()))}
    pub fn key(&self,c:&Catalog)->String{format!("{}:{}:{}",self.id,c.kind,c.id)}
}
fn text(v:&V)->&str{v.as_str().unwrap_or("").trim()}
fn visible(v:&V,max:usize)->String{
    let raw=text(v);
    if raw.contains("://")||raw.starts_with("magnet:"){return String::new()}
    raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c|!c.is_control()&&!matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(max).collect()
}
fn number(v:&V)->u64{v.as_u64().or_else(||text(v).parse().ok()).unwrap_or(0)}
fn array(v:&V)->&[V]{v.as_array().map_or(&[],Vec::as_slice)}
fn names(v:&V)->Vec<String>{
    let mut names=array(v).iter().map(|x|visible(if x.is_object(){&x["name"]}else{x},100)).filter(|s|!s.is_empty()).take(80).collect::<Vec<_>>();
    if names.is_empty()&&v.is_string(){names=visible(v,1024).split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_string).collect()}
    names
}
fn valid(s:&str)->bool{!s.is_empty()&&s.len()<=1024&&!matches!(s,"."|"..")&&!s.chars().any(char::is_control)}
fn asset(addon:&Addon,raw:&str)->String{
    let Ok(url)=net::endpoint(raw)else{return String::new()};
    if net::local(&url)&&!net::endpoint(&addon.manifest).is_ok_and(|m|net::local(&m)){return String::new()}
    url.to_string()
}
pub fn normalize(raw:&str)->Result<Url>{
    let raw=raw.trim().split('#').next().unwrap_or("");
    if raw.is_empty()||raw.contains('\\')||raw.chars().any(char::is_control){return Err("Paste a manifest address to continue.".into())}
    let raw=if let Some(value)=raw.strip_prefix("stremio://"){format!("https://{value}")}else if raw.contains("://"){raw.to_owned()}else{format!("https://{raw}")};
    let mut url=net::endpoint(&raw)?;
    let path=url.path().trim_end_matches('/');
    let path=if path.ends_with("/manifest.json"){path.to_owned()}else{format!("{path}/manifest.json")};
    url.set_path(&path);
    Ok(url)
}
pub fn segment(value:&str)->String{
    let mut out=String::new();
    for b in value.bytes(){
        if b.is_ascii_alphanumeric()||matches!(b,b'.'|b'_'|b'-'|b'~'){out.push(b as char)}
        else{use std::fmt::Write;let _=write!(out,"%{b:02X}");}
    }
    out
}
fn resource(a:&Addon,resource:&str,kind:&str,id:&str,extras:&[(&str,String)])->Result<Url>{
    if !valid(id)||!valid(kind){return Err("This item has an invalid identifier.".into())}
    let mut url=normalize(&a.manifest)?;
    let suffix=if extras.is_empty(){String::new()}else{format!("/{}",extras.iter().map(|(k,v)|format!("{k}={}",segment(v))).collect::<Vec<_>>().join("&"))};
    let path=format!("{}/{resource}/{}/{}{suffix}.json",url.path().trim_end_matches("/manifest.json"),segment(kind),segment(id));
    url.set_path(&path);
    net::endpoint(url.as_str())
}
pub fn inspect(agent:&ureq::Agent,address:&str)->Result<Addon>{
    let url=normalize(address)?;
    let v=net::json(agent,&url)?;
    parse_manifest(&v,url.to_string())
}
// The transport also limits the complete JSON response to 8 MiB. Bound
// expansion into per-profile rows and option vectors independently.
const MAX_CATALOGS:usize=1024;
const MAX_GENRES:usize=2048;
const MAX_MANIFEST_GENRES:usize=262144;
fn catalog_genres(options:&V,budget:&mut usize)->Result<Vec<String>>{
    let mut values=Vec::new();
    let mut push=|raw:&str|->Result<()>{
        let raw=raw.trim();
        if raw.is_empty()||raw.contains("://")||raw.starts_with("magnet:")||
            raw.chars().any(|c|c.is_control()||matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){return Ok(())}
        if raw.len()>1024||values.len()>=MAX_GENRES||*budget==0{
            return Err("This manifest exceeds the supported catalog option limits.".into())
        }
        *budget-=1;
        values.push(raw.to_owned());
        Ok(())
    };
    if let Some(raw)=options.as_str(){
        for entry in raw.split(','){push(entry)?}
    }else{
        for entry in array(options){
            push(text(if entry.is_object(){&entry["name"]}else{entry}))?
        }
    }
    Ok(values)
}
fn parse_manifest(root:&V,manifest:String)->Result<Addon>{
    let id=text(&root["id"]);let name=visible(&root["name"],90);
    let version=visible(&root["version"],30);
    if !valid(id)||name.is_empty()||!root["resources"].is_array(){return Err("This address did not return a supported add-on manifest.".into())}
    if array(&root["catalogs"]).len()>MAX_CATALOGS{
        return Err(format!("This add-on has more than {MAX_CATALOGS} catalogs. Choose a smaller configuration."))
    }
    let mut genre_budget=MAX_MANIFEST_GENRES;
    let mut resources=Vec::new();
    for e in array(&root["resources"]).iter().take(64){
        let name=if e.is_string(){text(e)}else{text(&e["name"])};
        let inherited=|key:&str|{let mut list=names(&e[key]);if list.is_empty(){list=names(&root[key]);}list};
        if valid(name){resources.push(Resource{name:name.into(),types:inherited("types"),prefixes:inherited("idPrefixes")})}
    }
    let mut catalogs=vec![];let mut seen=BTreeSet::new();
    for c in array(&root["catalogs"]){
        let kind=text(&c["type"]);let id=text(&c["id"]);
        if !valid(kind)||!valid(id)||!seen.insert((kind,id)){continue}
        let mut name=visible(&c["name"],100);if name.is_empty(){name=visible(&c["id"],100)}
        let mut catalog=Catalog{id:id.into(),kind:kind.into(),name,home:true,..Default::default()};
        if let Some(genre)=array(&c["extra"]).iter().find(|extra|text(&extra["name"])=="genre"){
            catalog.genres=catalog_genres(&genre["options"],&mut genre_budget)?;
        }
        crate::integrations::addons::constrain(&mut catalog,c)?;
        catalogs.push(catalog)
    }
    let hints=&root["behaviorHints"];
    let mut addon=Addon{id:id.into(),manifest,name,version,resources,catalogs,enabled:true,configurable:hints["configurable"]==true,needs_setup:hints["configurationRequired"]==true,..Default::default()};
    addon.logo=asset(&addon,text(&root["logo"]));
    Ok(addon)
}
pub fn future(s:&str)->bool{
    release_time(s).is_some_and(|ts|ts>now())
}
pub fn release_time(s:&str)->Option<u64>{
    let day;
    let s=if s.len()==10{day=format!("{s}T00:00:00Z");day.as_str()}else{s};
    u64::try_from(OffsetDateTime::parse(s,&Rfc3339).ok()?.unix_timestamp_nanos()/1_000_000).ok()
}
pub fn clipped_summary(text:&str)->bool{
    let text=text.trim_end();
    text.ends_with("...")||text.ends_with('…')
}
fn summary(m:&V)->String{
    let text=visible(&m["description"],4096);
    if text.is_empty()||clipped_summary(&text){
        for field in ["overview","longDescription","plot"]{
            let candidate=visible(&m[field],4096);
            if !candidate.is_empty()&&!clipped_summary(&candidate){return candidate}
        }
    }
    text
}
#[test]
fn complete_provider_summary_wins_over_an_excerpt(){
    use serde_json::json;
    assert_eq!(summary(&json!({"description":"The journey…","overview":"The journey continues."})),"The journey continues.");
    assert_eq!(summary(&json!({"description":"Complete.","overview":"Other."})),"Complete.");
    assert_eq!(summary(&json!({"description":"The journey...","plot":"https://invalid.test/"})),"The journey...");
}
pub(crate) fn parse_title(a:&Addon,m:&V,kind:&str,full:bool)->Option<Title>{
    let id=text(&m["id"]);let name=visible(&m["name"],240);
    if !valid(id)||id.starts_with("srv1:")||id.contains('|')||name.is_empty()||!text(&m["type"]).is_empty()&&text(&m["type"])!=kind{return None}
    let mut t=Title{
        id:id.into(),kind:kind.into(),name,description:summary(m),
        year:visible(&m["releaseInfo"],48),poster:asset(a,text(&m["poster"])),
        home_art:crate::home_preferences::Artwork::from_json(m,|s|asset(a,s)),
        art:["banner","background","landscapePoster"].iter().filter_map(|k|m[*k].as_str()).map(|s|asset(a,s)).find(|s|!s.is_empty()).unwrap_or_default(),
        genres:names(&m["genres"]),networks:names(&m["networks"]),released:visible(&m["released"],60),
        rating:visible(&m["imdbRating"],10),runtime:visible(&m["runtime"],24),
        provider:a.identity(),original_language:visible(&m["originalLanguage"],50),metadata:full,..Default::default()
    };
    for (k,prefix) in [("imdb_id",""),("imdbId",""),("tmdb_id","tmdb:"),("tvdb_id","tvdb:")]{
        let raw=&m[k];let alt=raw.as_u64().map_or_else(||text(raw).to_owned(),|n|n.to_string());
        if !alt.is_empty()&&alt.len()<26{t.external_ids.push(format!("{prefix}{alt}"))}
    }
    if t.art.is_empty(){t.art=asset(a,text(&m["banner"]))}
    if t.original_language.is_empty(){t.original_language=visible(&m["language"],50)}
    if t.networks.is_empty(){t.networks=names(&m["network"])}
    if t.genres.is_empty(){t.genres=names(&m["genre"])}
    if t.year.is_empty(){t.year=t.released.chars().take(4).collect()}
    if full{detail_fields(&mut t,m,Some(a))}
    else{
        t.cast=names(&m["cast"]);t.director=names(&m["director"]);
        t.trailer=facts::trailer(m,Some(a)).unwrap_or_default()
    }
    let mut seen=BTreeSet::new();
    for e in array(&m["videos"]).iter().take(10000){
        let id=text(&e["id"]);if !valid(id)||id.starts_with("srv1:")||id.contains('|')||!seen.insert(id){continue}
        let air_date=visible(&e["released"],60);
        let mut ep=Episode{
            rating:["imdbRating","rating","vote_average"].iter().find_map(|key|Episode::score(&e[*key])).unwrap_or_default(),
            id:id.into(),season:number(&e["season"]).min(100_000)as u32,number:number(&e["episode"]).min(100_000)as u32,
            title:visible(&e["title"],256),overview:visible(&e["overview"],2048),art:asset(a,text(&e["thumbnail"])),
            unavailable:future(&air_date),released:air_date,sources:streams(a,&e["streams"]),..Default::default()
        };
        if ep.number==0{ep.number=number(&e["number"]).min(100_000)as u32}
        if ep.title.is_empty(){ep.title=visible(&e["name"],256)}
        if ep.overview.is_empty(){ep.overview=visible(&e["description"],2048)}
        if ep.title.is_empty(){ep.title=if ep.number==0{t.name.clone()}else{format!("Episode {}",ep.number)}}
        t.episodes.push(ep);
    }
    t.episodes.sort_by_key(|e|(e.season==0,e.season,e.number));
    if t.episodes.is_empty()&&!matches!(kind,"series"|"anime"|"show"){
        let video=text(&m["behaviorHints"]["defaultVideoId"]);
        t.episodes.push(Episode{id:if valid(video)&&!video.starts_with("srv1:")&&!video.contains('|'){video.into()}else{t.id.clone()},title:t.name.clone(),released:t.released.clone(),unavailable:future(&t.released),sources:streams(a,&m["streams"]),..Default::default()});
    }
    Some(t)
}
pub struct Batch{pub titles:Vec<Title>,pub count:usize}
pub fn catalog(agent:&ureq::Agent,a:&Addon,c:&Catalog,query:&str,skip:usize,genre:Option<&str>)->Result<Batch>{
    crate::integrations::addons::validate(a,c,query,skip,genre)?;
    let mut extra=vec![];
    if !query.is_empty(){extra.push(("search",query.to_string()))}
    if let Some(genre)=genre{extra.push(("genre",genre.to_owned()))}
    if skip>0{extra.push(("skip",skip.to_string()))}
    let url=resource(a,"catalog",&c.kind,&c.id,&extra)?;
    let v=net::json(agent,&url)?;
    let items=v["metas"].as_array().ok_or("This catalog has an invalid response.")?;
    let mut seen=BTreeSet::new();
    let count=items.len().min(300);
    let titles=items.iter().take(count).filter_map(|m|parse_title(a,m,&c.kind,false)).filter(|t|seen.insert(t.key())).collect();
    Ok(Batch{titles,count})
}
pub fn metadata(agent:&ureq::Agent,a:&Addon,kind:&str,id:&str)->Result<Title>{
    let url=resource(a,"meta",kind,id,&[])?;
    let v=net::json(agent,&url)?;
    let t=parse_title(a,&v["meta"],kind,true).filter(|t|t.id==id).ok_or("The provider returned a different or incomplete title.")?;
    if t.episodes.is_empty(){return Err("This service did not provide episodes.".into())}
    Ok(t)
}
pub(crate) fn headers(value:&V)->Option<Vec<(String,String)>>{
    let mut out=vec![];
    if value.is_null(){return Some(out)}
    let props=value.as_object()?;
    if props.len()>32{return None}
    for(k,v)in props{
        let v=v.as_str()?;
        if k.is_empty()||k.len()>128||v.len()>8192||!k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')||
            v.chars().any(char::is_control)||matches!(k.to_ascii_lowercase().as_str(),"host"|"connection"|"content-length"|"transfer-encoding"|"proxy-authorization"){return None}
        out.push((k.clone(),v.to_string()));
    }
    Some(out)
}
fn streams(a:&Addon,v:&V)->Vec<Source>{
    array(v).iter().take(300).filter_map(|s|{
        let uri=asset(a,text(&s["url"]));
        if uri.is_empty(){return crate::integrations::debrid::projection::parse(a,s)}
        let hints=&s["behaviorHints"];
        let headers=headers(&hints["proxyHeaders"]["request"])?;
        let mut name=visible(&s["name"],110);
        let mut detail=visible(&s["description"],256);if detail.is_empty(){detail=visible(&s["title"],256)}
        if name.is_empty(){name=a.display().to_string()}else if name!=a.display(){name=format!("{}   ·   {name}",a.display())}
        let mut source=Source{badge_inputs:crate::integrations::badges::inputs(a.display(),s),info_hash:visible(&s["infoHash"],64),name,detail,uri,headers,group:visible(&hints["bingeGroup"],150),provider:a.identity(),
            video_hash:visible(&hints["videoHash"],100),filename:visible(&hints["filename"],260),video_size:number(&hints["videoSize"]),..Default::default()};
        if source.filename.is_empty()&&let Ok(url)=net::endpoint(&source.uri)&&let Some(part)=url.path_segments().and_then(|mut s|s.next_back())&&part.contains('.')&&part.len()<260{source.filename=part.to_string()}
        let facts=crate::release::describe(a.display(),&source.filename,&[text(&s["name"]),text(&s["title"]),text(&s["description"])]);
        if !facts.facts.is_empty(){
            source.name=format!("{}   ·   {}",facts.provider,facts.facts.join("   ·   "));
            if source.detail.is_empty(){source.detail=facts.file}
            // Human labels distinguish different cameras and cuts even when
            // resolution, language and provider are otherwise identical.
            let raw=visible(&s["name"],110);
            if !raw.is_empty()&&!source.name.split('·').any(|p|p.trim().eq_ignore_ascii_case(&raw))
                &&!source.detail.to_lowercase().contains(&raw.to_lowercase()){
                source.detail=if source.detail.is_empty(){raw}else{format!("{raw} · {}",source.detail)}
            }
        }
        for sub in array(&s["subtitles"]).iter().take(20){
            if !crate::subtitles::matches_release(&source,sub){continue}
            let target=asset(a,text(&sub["url"]));
            if !target.is_empty(){
                source.remote.push(crate::subtitles::Caption{uri:target,lang:visible(&sub["lang"],36),name:a.display().to_string()});
            }
        }
        Some(source)
    }).collect()
}
pub fn links(agent:&ureq::Agent,a:&Addon,kind:&str,id:&str)->Result<Vec<Source>>{
    if !a.enabled||a.needs_setup{return Err("Enable and configure this add-on first.".into())}
    let v=net::json(agent,&resource(a,"stream",kind,id,&[])?)?;
    if !v["streams"].is_array(){return Err("This add-on returned invalid sources.".into())}
    Ok(streams(a,&v["streams"]))
}
pub fn captions(agent:&ureq::Agent,a:&Addon,kind:&str,id:&str,source:&Source)->Result<Vec<(String,String)>>{
    let mut extra=vec![];
    if !source.video_hash.is_empty(){extra.push(("videoHash",source.video_hash.clone()))}
    if source.video_size>0{extra.push(("videoSize",source.video_size.to_string()))}
    if !source.filename.is_empty(){extra.push(("filename",source.filename.clone()))}
    let v=net::json(agent,&resource(a,"subtitles",kind,id,&extra)?)?;
    let mut urls=vec![];
    for sub in array(&v["subtitles"]).iter().take(300){
        if !crate::subtitles::matches_release(source,sub){continue}
        let url=asset(a,text(&sub["url"]));let lang=visible(&sub["lang"],40);
        if !url.is_empty()&&!lang.is_empty(){urls.push((lang,url))}
    }
    Ok(urls)
}
pub fn add_caption(s:&mut Source,target:&str){
    if target.is_empty()||s.subtitles.iter().any(|t|t==target){return}
    // libmpv applies http-header-fields to external tracks as well.
    if !s.headers.is_empty()&&(!matches!((net::endpoint(&s.uri),net::endpoint(target)),(Ok(a),Ok(b))if a.origin()==b.origin())){return}
    s.subtitles.push(target.to_string())
}
fn discovery_match(manifest:&str,c:&Catalog)->Option<usize>{
    let kind=match c.kind.as_str(){"movies"=>"movie","tv"|"show"|"shows"|"anime"=>"series",other=>other};
    fn plain(s:&str)->String{s.to_lowercase().chars().filter(|c|c.is_alphanumeric()).collect()}
    let name=if let Some((s,suffix))=c.name.rsplit_once('(')&&matches!(suffix.to_ascii_lowercase().as_str(),"movie)"|"movies)"|"tv)"|"tv show)"|"tv shows)"|"shows)"|"show)"|"series)"|"anime)"){plain(s)}else{plain(&c.name)};
    SHELVES.iter().position(|(id,title,url,ty)|{
        if kind!=*ty{return false}
        let alias:&[&str]=match *id{
            "trending_movies"=>&["trendingmovies","trending"],
            "trending_shows"=>&["trendingshows","trendingseries","traktstrendingshows","trending"],
            "trending_anime"=>&["trendinganime","trendinganimeshows"],
            "top10_movies"=>&["top10moviesoftheday"],"top10_shows"=>&["top10showsoftheday"],
            "just_added"=>&["latestmoviesdigitalrelease"],"top_movies_week"=>&["topwatchedmoviesoftheweek"],
            "kdramas"=>&["latestkdramashows"],"coming_soon"=>&["upcomingmovies"],_=>&[]
        };
        name==plain(title)||alias.contains(&name.as_str())||manifest.contains(url.trim_end_matches("/json"))
    })
}
/// Keys match HomeCatalogDefinitions. Duplicate discovery rows are consumed
/// for presentation only. Saved visibility, identity and original order survive.
pub fn reconcile(data:&mut Data){
    order(data);
    let p=data.active_mut();
    p.fetched.clear();p.hits.clear();
}
/// Rebuild visible Home rows without invalidating an unrelated playback or search request.
pub fn order(data:&mut Data){
    crate::sets::retain(data);
    project_rows(data);
    prune(data.active_mut())
}
/// Reapply catalog layout while preserving cached pages and return paths.
pub(crate) fn project_rows(data:&mut Data){
    let mut available=vec![];
    let mut seen=BTreeSet::new();
    // Index prior pages once. Reusing a catalog key from a new configured
    // endpoint must never carry the previous provider's cached titles.
    let prior=data.active().shelves.iter().rev().map(|s|((s.id.as_str(),s.source.as_str()),s)).collect::<BTreeMap<_,_>>();
    for a in data.addons().iter().filter(|a|a.enabled&&!a.needs_setup){
        let source=a.identity();
        let manifest=a.manifest.to_ascii_lowercase();
        for c in a.catalogs.iter().filter(|c|c.home){
            let id=a.key(c);
            if !seen.insert(id.clone()){continue}
            let mut shelf=prior.get(&(id.as_str(),source.as_str())).copied().cloned().unwrap_or_default();
            shelf.id=id;shelf.catalog=c.id.clone();shelf.default_title=c.name.clone();shelf.title=c.name.clone();
            shelf.kind=c.kind.clone();shelf.source=source.clone();shelf.discovery=discovery_match(&manifest,c);shelf.duplicate=false;
            available.push(shelf)
        }
    }
    crate::servers::order(data,&mut available);
    let p=data.active_mut();
    let mut pinned=BTreeSet::new();
    for set in &p.replica.collections{
        if !crate::sets::on_home(crate::sets::id(set)){continue}
        let id=crate::sets::key(set);
        if crate::sets::folders(set).is_empty()||!seen.insert(id.clone()){continue}
        if set["pinToTop"]==true{pinned.insert(id.clone());}
        let title=crate::sets::title(set).to_owned();
        available.push(Shelf{id,catalog:crate::sets::id(set).into(),kind:"Collection".into(),source:"collection".into(),default_title:title.clone(),title,exclude_hero:true,..Default::default()});
    }
    let prefs=p.settings.get("items").and_then(|s|serde_json::from_str::<Vec<V>>(s).ok()).unwrap_or_default();
    let by_id=prefs.iter().map(|v|(text(&v["key"]),v)).collect::<BTreeMap<_,_>>();
    available.sort_by_key(|s|{
        let pref=by_id.get(s.id.as_str()).filter(|v|!crate::home_preferences::reset_placeholder(v));
        (!pinned.contains(&s.id),pref.map_or(i64::MAX,|v|v["order"].as_i64().unwrap_or(0)))
    });
    let mut hero=0;
    let mut consumed=BTreeSet::new();
    for s in &mut available{
        let opt=by_id.get(s.id.as_str());
        let title=opt.map_or("",|v|text(&v["customTitle"]));
        if !title.is_empty(){s.title=title.to_owned()}
        s.hidden=opt.is_some_and(|v|v["enabled"]==false);
        s.exclude_hero=s.source=="collection"||s.hidden||opt.is_some_and(|v|v["heroSourceEnabled"]==false)||hero>=2;
        if !s.exclude_hero{hero+=1}
        if !s.hidden&&let Some(index)=s.discovery{s.duplicate=!consumed.insert(index)}
    }
    available.extend(p.shelves.iter().filter(|s|!s.source.starts_with("addon-")&&!s.source.starts_with("server-")&&s.source!="collection").cloned());
    p.shelves=available;
}
pub fn prune(p:&mut Profile){
    // A late catalog result may arrive while a search-only title, recommendation
    // or return page is open. Pin just this viewer's bounded navigation stack.
    let mut keys=p.open_titles.iter().cloned().collect::<BTreeSet<_>>();
    for s in &p.shelves{keys.extend(s.titles.iter().cloned())}
    for row in p.discovery.rows.values(){keys.extend(row.keys.iter().cloned())}
    for page in p.set_pages.values(){keys.extend(page.keys.iter().cloned())}
    for list in p.folders.values(){keys.extend(list.iter().cloned())}
    for t in &p.titles{
        if p.saved.contains(&t.key())||t.episodes.iter().any(|e|p.progress.contains_key(&t.episode_key(e))){keys.insert(t.key());}
    }
    // Keep reachable nested server collections. A removed parent must
    // not retain an orphaned subtree or an old server indefinitely.
    let mut stack=keys.iter().filter(|k|p.boxes.contains_key(*k)).cloned().collect::<Vec<_>>();
    while let Some(key)=stack.pop(){
        if let Some(group)=p.boxes.get(&key){
            for child in &group.keys{if keys.insert(child.clone())&&p.boxes.contains_key(child){stack.push(child.clone())}}
        }
    }
    p.boxes.retain(|k,_|keys.contains(k));
    // Keep a bounded set of opened metadata pages, including related
    // title identifiers. An orphaned recommendation never owns a parent.
    for t in &p.titles{if !matches!(t.provider.as_str(),"tmdb"|"starter")&&!t.provider.starts_with("addon-")&&!t.provider.starts_with("server-"){keys.insert(t.key());}}
    p.discovery.extras.retain(|k,_|keys.contains(k));
    for extra in p.discovery.extras.values(){keys.extend(extra.similar.iter().cloned());keys.extend(extra.parts.iter().cloned());}
    p.titles.retain(|t|!matches!(t.provider.as_str(),"tmdb"|"starter")||keys.contains(&t.key()));
    crate::servers::prune(p,&keys);
    p.titles.retain(|t|!t.provider.starts_with("addon-")||keys.contains(&t.key()))
}
pub fn update_title(p:&mut Profile,mut new:Title){
    if let Some(old)=p.titles.iter_mut().find(|t|t.kind==new.kind&&t.id==new.id){
        if new.provider=="starter"&&old.provider!="starter"{
            // Preserve local episode IDs, saved choices and provider ownership.
            if old.provider.is_empty(){
                if old.name==old.id||old.name.is_empty(){old.name.clone_from(&new.name)}
                if old.art.is_empty(){old.art.clone_from(&new.art)}
                if old.poster.is_empty(){old.poster.clone_from(&new.poster)}
            }
            return
        }
        if old.provider=="local"{return}
        if old.metadata&&!new.metadata{
            // A catalogue may have art that was missing when Details was
            // opened. Keep the resolved episodes, credits and source IDs.
            if old.poster.is_empty(){old.poster.clone_from(&new.poster)}
            if old.art.is_empty(){old.art.clone_from(&new.art)}
            old.home_art.fill_missing(&new.home_art);
            return
        }
        new.home_art.fill_missing(&old.home_art);
        if new.art.is_empty(){new.art.clone_from(&old.art)}
        if new.poster.is_empty(){new.poster.clone_from(&old.poster)}
        if new.description.is_empty()||clipped_summary(&new.description)&&!old.description.is_empty()&&!clipped_summary(&old.description){
            new.description.clone_from(&old.description)
        }
        if let Some(origin)=old.tracker_origin{
            new.tracker_origin=Some(origin);
            // Retain the verified aliases when artwork and episode metadata
            // arrive separately. Do not let a conflicting origin replace them.
            let mut ids=old.external_ids.clone();
            for id in &new.external_ids{
                let family=|value:&str|value.split_once(':').map_or("imdb".to_string(),|v|v.0.to_owned());
                if !std::iter::once(&old.id).chain(ids.iter()).any(|v|family(v)==family(id)){ids.push(id.clone())}
            }
            new.external_ids=ids;
        }else if new.external_ids.is_empty(){new.external_ids.clone_from(&old.external_ids)}
        if new.genres.is_empty(){new.genres.clone_from(&old.genres)}
        facts::preserve_credits(&mut new,old);
        if new.trailer.is_empty(){new.trailer.clone_from(&old.trailer)}
        if new.networks.is_empty(){new.networks.clone_from(&old.networks)}
        if new.episodes.is_empty(){new.episodes.clone_from(&old.episodes)}
        *old=new
    }else{p.titles.push(new)}
}
pub fn apply_batch(p:&mut Profile,id:&str,skip:usize,pageable:bool,batch:Batch){
    let Some(index)=p.shelves.iter().position(|s|s.id==id)else{return};
    if skip>0&&p.shelves[index].skip!=skip{return}
    let mut keys=if skip>0{p.shelves[index].titles.clone()}else{vec![]};
    let before=keys.len();
    for title in batch.titles{
        let key=title.key();if !keys.contains(&key){keys.push(key)}
        update_title(p,title)
    }
    let shelf=&mut p.shelves[index];
    shelf.more=pageable&&batch.count>0&&keys.len()>before&&keys.len()<2000;
    shelf.skip=skip+batch.count;shelf.titles=keys;
}
pub fn save_shelves(p:&mut Profile)->Result<()>{
    let mut old=p.settings.get("items").map(|v|serde_json::from_str::<Vec<V>>(v)).transpose().map_err(|_|"Saved Home preferences need repair.")?.unwrap_or_default();
    for (index,s) in p.shelves.iter().enumerate(){
        let pos=old.iter().position(|v|v["key"]==s.id);
        let mut opt=pos.map(|i|old.remove(i)).unwrap_or_else(||serde_json::json!({"key":s.id}));
        if !opt.is_object(){return Err("Saved Home preferences need repair.".into())}
        if let Some(server)=s.source.strip_prefix("server-"){opt["serverConnectionId"]=V::from(server)}
        if s.source=="collection"{opt["isCollection"]=V::Bool(true);opt["collectionId"]=V::from(s.catalog.as_str());}
        opt["order"]=V::from(index);opt["heroSourceEnabled"]=V::from(crate::home_preferences::saved_hero(s,&opt));opt["enabled"]=V::from(!s.hidden);
        opt["customTitle"]=V::from(if s.default_title==s.title{""}else{&s.title});
        old.push(opt)
    }
    p.settings.insert("items".into(),V::Array(old).to_string());Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    fn addon()->Addon{
        parse_manifest(&json!({"id":"library","name":"Cinema","types":["movie","series"],"idPrefixes":["tt"],
        "resources":["stream","catalog",{"name":"meta","types":["series"],"idPrefixes":["kk"]}],
        "catalogs":[{"type":"movie","id":"a","name":"Trending Movies"},{"type":"movie","id":"b","name":"Trending (Movies)"},{"type":"movie","id":"c","name":"Featured"},{"type":"movie","id":"d","name":"Search","extra":[{"name":"search","isRequired":true}]}]}),"http://127.0.0.1:9876/abc/manifest.json?format=one%2Ftwo".into()).unwrap()
    }
    #[test]fn transport_preserves_configuration(){
        let a=addon();
        assert_eq!(normalize("stremio://example.org/dir%2Fone/?a=1#page").unwrap().as_str(),"https://example.org/dir%2Fone/manifest.json?a=1");
        let u=resource(&a,"stream","series","tt1:2:3",&[("search","a b/1&?".to_owned())]).unwrap();
        assert_eq!(u.as_str(),"http://127.0.0.1:9876/abc/stream/series/tt1%3A2%3A3/search=a%20b%2F1%26%3F.json?format=one%2Ftwo");
        assert!(a.allows("meta","series","kk123"));assert!(!a.allows("meta","movie","kk1"));assert!(a.allows("stream","movie","tt123"));
        assert!(a.catalogs[3].search&&!a.catalogs[3].home);
        for bad in ["file:///C:/private","http://public.example","https://user@a","stremio://x\n/foo",""]{assert!(normalize(bad).is_err())}
    }
    #[test]fn refresh_keeps_open_search_and_nested_relations_until_back(){
        let mut p=Profile::default();
        p.titles=(1..=4).map(|i|Title{id:i.to_string(),kind:"movie".into(),provider:"tmdb".into(),..Default::default()}).collect();
        let keys=p.titles.iter().map(Title::key).collect::<Vec<_>>();
        p.open_titles=keys[..2].to_vec();
        for i in 0..2{
            let entry=p.discovery.extras.entry(keys[i].clone()).or_default();
            entry.similar=vec![keys[i+1].clone()];
        }
        prune(&mut p);
        assert_eq!(p.titles.len(),3);
        assert_eq!(p.discovery.extras.len(),2);
        let saved=serde_json::to_value(&p).unwrap();
        assert!(saved.get("open_titles").is_none());
        p.open_titles.clear();
        prune(&mut p);
        assert!(p.titles.is_empty()&&p.discovery.extras.is_empty())
    }
    #[test]fn a_shelf_may_supply_missing_art_without_replacing_details(){
        let mut p=Profile::new(1,"Fixture");
        let mut old=Title{kind:"series".into(),id:"tt12345".into(),metadata:true,provider:"addon-fixture".into(),
            name:"Resolved".into(),art:"kept".into(),writer:vec!["Pat".into()],
            episodes:vec![Episode{id:"episode".into(),..Default::default()}],..Default::default()};
        p.titles.push(old.clone());
        let new=Title{kind:"series".into(),id:"tt12345".into(),name:"Short".into(),
            poster:"poster".into(),art:"other".into(),..Default::default()};
        update_title(&mut p,new);
        old.poster="poster".into();
        assert!(p.titles==[old]);
    }
    #[test]fn duplicate_home_keys_and_hero_limit(){
        let mut d=Data::default();let a=addon();
        d.active_mut().addons=vec![a.clone(),a];
        reconcile(&mut d);
        let shelves=&d.active().shelves;assert_eq!(shelves.len(),3);assert!(shelves[1].duplicate);assert_eq!(shelves[0].discovery,Some(0));
        assert!(!shelves[0].exclude_hero&&!shelves[1].exclude_hero&&shelves[2].exclude_hero);
        let p=d.active_mut();p.shelves[0].hidden=true;p.shelves[2].title="For us".into();p.shelves.swap(2,0);
        save_shelves(p).unwrap();reconcile(&mut d);let shelves=&d.active().shelves;
        assert!(shelves[2].hidden);assert_eq!(shelves[0].title,"For us");assert!(!shelves[1].duplicate);
        let old=d.active().settings.clone();d.active_mut().addons.clear();reconcile(&mut d);assert!(d.active().shelves.is_empty());assert_eq!(d.active().settings,old);
    }
    #[test]fn typed_episodes_and_untrusted_assets(){
        let t=parse_title(&addon(),&json!({"name":"Season","id":"tt10","type":"series","poster":"C:\\private\\example.png",
        "videos":[{"id":"tt10:2:1","season":2,"episode":1,"released":"2100-12-01"},{"id":"tt10:1:2","season":1,"episode":2,"released":"2020-08-03T20:30:00-04:00"},{"id":"tt10:1:2","season":1,"episode":2}]}),"series",true).unwrap();
        assert!(t.poster.is_empty());assert_eq!(t.episodes.len(),2);assert_eq!(t.episodes[0].number,2);
        assert!(!t.episodes[0].unavailable&&t.episodes[1].unavailable);
        let a=addon();let mut list=streams(&a,&json!([{"url":"file:///C:/foo"},{"url":"https://example.org/x","behaviorHints":{"proxyHeaders":{"request":{"Host":"other"}}}},{"url":"https://example.org/y","behaviorHints":{"proxyHeaders":{"request":{"X-Example":"test"}},"bingeGroup":"show"}}]));
        assert_eq!(list.len(),1);let s=&mut list[0];assert_eq!(s.group,"show");
        add_caption(s,"https://other.example/caption");assert!(s.subtitles.is_empty());
        add_caption(s,"https://example.org/caption");assert_eq!(s.subtitles.len(),1)
    }
}


 
/// Pick the viewer’s tracker namespace only when the add-on accepts it.
/// The lookup ID never becomes a replacement Library or bookmark key.
pub fn metadata_routes(d:&Data,t:&Title)->Vec<(Addon,String)>{
    let alias=crate::integrations::choices::title_lookup(d.active(),t);
    let mut routes=d.addons().iter().filter_map(|a|{
        alias.iter().chain([&t.id]).find(|id|a.allows("meta",&t.kind,id))
            .map(|id|(a.clone(),id.clone()))
    }).collect::<Vec<_>>();
    routes.sort_by_key(|(a,_)|a.identity()!=t.provider);
    routes
}
pub fn metadata_at(agent:&ureq::Agent,a:&Addon,kind:&str,lookup:&str,stable:&str)->Result<Title>{
    let mut item=metadata(agent,a,kind,lookup)?;
    if lookup!=stable{
        for e in &mut item.episodes{
            if e.id==lookup&&kind=="movie"{
                e.id=stable.to_owned()
            }else if e.number>0&&e.id==format!("{}:{}:{}",lookup,e.season,e.number){
                e.id=format!("{}:{}:{}",stable,e.season,e.number)
            }
        }
        item.id=stable.to_owned()
    }
    Ok(item)
}
