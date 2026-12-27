use super::*;
#[derive(Default,Serialize,Deserialize,PartialEq,Clone)]
#[serde(default)]
pub struct Extras{
    pub at:u64,pub seasons:BTreeMap<u32,String>,pub similar:Vec<String>,pub parts:Vec<String>,
    pub collection:String,pub original:Option<Box<Title>>,pub partial:bool,
    pub detail_version:u8,
    pub credits_only:bool,
    #[serde(skip_serializing_if="Option::is_none")]pub refresh_after:Option<u64>,
    #[serde(skip)] pub reviews:Vec<(String,String)>,
    #[serde(skip)] pub reviews_checked:bool,
}
impl Extras{
    pub fn fresh(&self)->bool{
        let time=now();
        time.checked_sub(self.at).is_some_and(|ms|ms<24*HOUR)&&self.refresh_after.is_none_or(|at|time<at)
    }
    pub fn fresh_for(&self,p:&Profile)->bool{
        self.detail_version==DETAIL_VERSION&&(self.credits_only||self.reviews_checked||!reviews_enabled(p))
            &&self.fresh()
    }
}
pub fn reviews_enabled(p:&Profile)->bool{
    !p.needs_pin()&&!p.tracking.connected(crate::integrations::Provider::Trakt)
        &&p.settings.get(crate::integrations::comments::ENABLED).is_none_or(|v|v=="true")
        &&crate::customization::Details::read(p).enabled(crate::customization::Section::Comments)
}
fn reviews(v:&V)->Vec<(String,String)>{
    let clean=|s:&str,max:usize|s.chars().take(4*max)
        .filter(|c|!matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .map(|c|if c.is_control(){' '}else{c}).collect::<String>()
        .split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect::<String>();
    list(v,"results").iter().take(30).filter_map(|r|{
        let author=clean(text(r,"author"),50);
        let body=clean(text(r,"content"),1000);
        (!author.is_empty()&&!body.is_empty()).then_some((author,body))
    }).take(6).collect()
}
pub struct Details{pub title:Title,pub extra:Extras,pub others:Vec<Title>}
pub fn apply_details(p:&mut Profile,value:Details){
    let Details{title,extra,others}=value;
    for other in others{crate::providers::update_title(p,other)}
    let key=title.key();
    p.discovery.extras.insert(key,extra);
    // This is a resolved title, not a shelf refresh. Respect choices that
    // explicitly leave a field empty on a refreshed title.
    if let Some(old)=p.titles.iter_mut().find(|t|t.key()==title.key()){*old=title}
    else{p.titles.push(title)}
}
#[derive(Clone,Copy,Default)]
pub struct Choices{art:bool,basic:bool,details:bool,cast:bool,studios:bool,networks:bool,episodes:bool,seasons:bool,related:bool,collections:bool,trailers:bool,reviews:bool,credits_only:bool}
impl Choices{
    /// A configured discovery provider can supply people for add-ons with
    /// bare names. An explicit opt-out always wins, including in old profiles.
    pub fn for_title(d:&Data,t:&Title)->Option<Self>{
        if eligible(d,t){return Some(Self::read(d))}
        (configured(d)&&Key::Tmdb.saved(d).is_none()&&Key::TmdbCast.on(d)&&
            (t.provider.starts_with("addon-")||t.provider=="starter")&&t.server.is_none()&&
            matches!(t.kind.as_str(),"movie"|"series")&&imdb(&t.id))
            .then(||Self{cast:true,art:Key::TmdbArt.on(d),credits_only:true,..Default::default()})
    }
    pub fn read(d:&Data)->Self{
        use Key::*;
        let active=Tmdb.on(d);
        let use_field=|key:Key|!active||key.on(d);
        Self{
            art:use_field(TmdbArt),basic:use_field(TmdbBasic),details:use_field(TmdbDetails),
            cast:use_field(TmdbCast),studios:use_field(TmdbStudios),networks:use_field(TmdbNetworks),
            episodes:use_field(TmdbEpisodes),seasons:use_field(TmdbSeasons),related:use_field(TmdbRelated),
            collections:use_field(TmdbCollection),trailers:use_field(TmdbTrailers),reviews:reviews_enabled(d.active()),credits_only:false
        }
    }
}
pub fn eligible(d:&Data,t:&Title)->bool{
    configured(d)&&matches!(t.kind.as_str(),"series"|"movie")&&t.server.is_none()&&
        (tmdb_id(&t.id).is_some()||Key::Tmdb.on(d)&&(imdb(&t.id)||t.external_ids.iter().any(|v|imdb(v)||tmdb_id(v).is_some())))
}
fn yt(v:&V)->Option<String>{
    list(v,"results").iter()
        .filter(|t|text(t,"site")=="YouTube"&&text(t,"type")=="Trailer")
        .filter_map(|t|{
            let id=text(t,"key");
            (id.len()==11&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_".contains(&b))).then_some((t["official"]==true,id))
        }).max_by_key(|(official,_)|*official).map(|(_,id)|format!("https://www.youtube.com/watch?v={id}"))
}
fn set(target:&mut String,value:String){if !value.is_empty(){*target=value}}
fn certification(v:&V,series:bool,lang:&str)->String{
    let preferred=lang.rsplit_once('-').map_or("US",|(_,region)|region);
    list(&v[if series{"content_ratings"}else{"release_dates"}],"results").iter().filter_map(|r|{
        let region=text(r,"iso_3166_1");
        let priority=if region.eq_ignore_ascii_case(preferred){0}else if region=="US"{1}else{2};
        let rating=if series{label(r,"rating")}else{
            list(r,"release_dates").iter().map(|e|label(e,"certification")).find(|s|!s.is_empty())?
        };
        (!rating.is_empty()&&rating.len()<=32).then_some((priority,rating))
    }).min_by_key(|(priority,_)|*priority).map(|(_,r)|r).unwrap_or_default()
}
fn subject(kind:&str,item:&V)->String{
    let mut value=label(item,if kind=="series"{"name"}else{"title"});
    if value.is_empty(){value=label(item,if kind=="series"{"original_name"}else{"original_title"})}
    value
}
impl Client{
    fn resolve(&self,a:&ureq::Agent,t:&Title)->Result<u32>{
        if let Some(n)=tmdb_id(&t.id).or_else(||t.external_ids.iter().find_map(|v|tmdb_id(v))){return Ok(n)}
        let external=std::iter::once(&t.id).chain(&t.external_ids).find(|v|imdb(v)).ok_or(INVALID)?;
        number(&self.by_imdb(a,&t.kind,external)?["id"]).ok_or(INVALID.into())
    }
    fn by_imdb(&self,a:&ureq::Agent,kind:&str,external:&str)->Result<V>{
        if !imdb(external)||!matches!(kind,"movie"|"series"){return Err(INVALID.into())}
        let result=self.get(a,&format!("find/{external}"),&[("external_source","imdb_id")])?.ok_or(INVALID)?;
        let [item]=list(&result,&format!("{}_results",api_kind(kind))) else{
            return Err("TMDB could not identify this title uniquely.".into())
        };
        for id in [text(item,"imdb_id"),text(&item["external_ids"],"imdb_id")]{
            if !id.is_empty()&&id!=external{return Err(INVALID.into())}
        }
        Ok(item.clone())
    }
    /// A history entry may carry only the episodes already watched. Resolve
    /// just its season (and, at a season boundary, the following one).
    pub fn following_episodes(&self,a:&ureq::Agent,alive:&AtomicBool,external:&str,season:u32,episode:u32,art:bool)->Result<Vec<Episode>>{
        let id=number(&self.by_imdb(a,"series",external)?["id"]).ok_or(INVALID)?;
        let day=today();
        for s in [season,season.saturating_add(1)]{
            tasks::check(alive)?;
            let Some(v)=self.get(a,&format!("tv/{id}/season/{s}"),&[])? else{break};
            if v["season_number"]!=s||!v["episodes"].is_array(){return Err(INVALID.into())}
            let mut episodes=Vec::new();
            let mut anchor=false;
            for raw in list(&v,"episodes"){
                let Some(n)=number(&raw["episode_number"])else{continue};
                if raw["season_number"]!=s{continue}
                if s==season&&n==episode{anchor=true}
                if s==season&&n<=episode{continue}
                let released=date(text(raw,"air_date"));
                episodes.push(Episode{id:format!("{external}:{s}:{n}"),season:s,number:n,
                    title:label(raw,"name"),released:released.into(),unavailable:released.is_empty()||released>day.as_str(),
                    art:if art{self.image(text(raw,"still_path"),"w500")}else{String::new()},..Default::default()});
            }
            if s==season&&!anchor{return Err(INVALID.into())}
            if !episodes.is_empty(){return Ok(episodes)}
        }
        Ok(vec![])
    }
    /// One lightweight lookup. Never load every season for a saved card.
    pub fn first_air(&self,a:&ureq::Agent,id:&str)->Result<String>{
        let row=if let Some(n)=tmdb_id(id){
            let v=self.get(a,&format!("tv/{n}"),&[])?.ok_or(INVALID)?;
            if number(&v["id"])!=Some(n){return Err(INVALID.into())}
            v
        }else{self.by_imdb(a,"series",id)?};
        Ok(date(text(&row,"first_air_date")).to_owned())
    }
    pub fn watching_preview(&self,a:&ureq::Agent,kind:&str,imdb_id:&str)->Result<Title>{
        let row=self.by_imdb(a,kind,imdb_id)?;
        let mut preview=self.preview_item(kind,&row,false).ok_or(INVALID)?;
        preview.external_ids.retain(|id|id!=imdb_id);
        preview.external_ids.push(std::mem::replace(&mut preview.id,imdb_id.into()));
        Ok(preview)
    }
    fn overlay(&self,t:&mut Title,v:&V,prefs:Choices){
        if prefs.art&&!prefs.credits_only{
            set(&mut t.poster,self.image(text(v,"poster_path"),"w500"));
            set(&mut t.art,self.image(text(v,"backdrop_path"),"w1280"));
        }
        if prefs.basic{
            set(&mut t.name,subject(&t.kind,v));
            set(&mut t.description,text(v,"overview").chars().take(4096).collect())
        }
        if prefs.details{
            let release=date(text(v,if t.kind=="series"{"first_air_date"}else{"release_date"}));
            set(&mut t.released,release.into());set(&mut t.year,release.chars().take(4).collect());
            set(&mut t.original_language,label(v,"original_language"));
            set(&mut t.certification,certification(v,t.kind=="series",&self.lang));
            let countries=names(v,"production_countries");
            let origins=list(v,"origin_country").iter().filter_map(V::as_str)
                .filter(|s|s.len()==2&&s.bytes().all(|b|b.is_ascii_uppercase())).take(5).collect::<Vec<_>>();
            set(&mut t.country,if origins.is_empty(){countries.join(", ")}else{origins.join(", ")});
            let genres=names(v,"genres");if !genres.is_empty(){t.genres=genres}
            if let Some(minutes)=number(&v["runtime"]).or_else(||list(v,"episode_run_time").iter().find_map(number)){
                t.runtime=format!("{minutes} min")
            }
        }
        if prefs.cast{
            let mut actors=names(&v["credits"],"cast");
            actors.truncate(12);
            if !actors.is_empty(){
                if !prefs.credits_only||t.cast.is_empty(){t.cast=actors}
                t.cast_roles.retain(|k,_|t.cast.contains(k));
                t.cast_photos.retain(|k,_|t.cast.contains(k));
                for person in list(&v["credits"],"cast").iter().take(32){
                    let name=label(person,"name");
                    let Some(name)=t.cast.iter().find(|n|n.eq_ignore_ascii_case(&name)).cloned()else{continue};
                    let role=label(person,"character");
                    if !role.is_empty(){t.cast_roles.insert(name.clone(),role);}
                    let photo=self.image(text(person,"profile_path"),"w185");
                    if prefs.art&&!photo.is_empty(){t.cast_photos.insert(name,photo);}
                }
            }
            let crew=|jobs:&[&str]|{
                let mut seen=BTreeSet::new();
                list(&v["credits"],"crew").iter().filter(|e|jobs.contains(&text(e,"job")))
                    .map(|e|label(e,"name")).filter(|s|!s.is_empty()&&seen.insert(s.to_lowercase()))
                    .take(12).collect::<Vec<_>>()
            };
            let directors=crew(&["Director","Co-Director"]);
            let writers=crew(&["Writer","Screenplay","Teleplay","Story","Screenstory"]);
            let creators=names(v,"created_by");
            if !directors.is_empty(){t.director=directors}
            if !writers.is_empty(){t.writer=writers}
            if !creators.is_empty(){t.creator=creators}
        }
        if prefs.studios{t.studios=names(v,"production_companies")}
        if prefs.networks{let names=names(v,"networks");if !names.is_empty(){t.networks=names}}
        if prefs.trailers&&let Some(url)=yt(&v["videos"]){t.trailer=url}
    }
    fn related(&self,data:&V,kind:&str,id:u32,extra:&mut Extras,others:&mut Vec<Title>){
        for entry in list(&data["recommendations"],"results").iter().chain(list(&data["similar"],"results")).take(60){
            if number(&entry["id"])==Some(id){continue}
            if let Some(other)=self.preview(kind,entry)&&!extra.similar.contains(&other.key())&&!extra.parts.contains(&other.key()){
                extra.similar.push(other.key());others.push(other);
                if extra.similar.len()==30{break}
            }
        }
    }
    pub fn details(&self,a:&ureq::Agent,alive:&AtomicBool,base:Title,prefs:Choices)->Result<Details>{
        let mut t=base.clone();
        let id=if prefs.credits_only{
            number(&self.by_imdb(a,&t.kind,&t.id)?["id"]).ok_or(INVALID)?
        }else{self.resolve(a,&t)?};
        let mut append=vec!["external_ids"];
        if prefs.cast{append.push("credits")}
        if prefs.related{append.extend(["recommendations","similar"])}
        if prefs.trailers{append.push("videos")}
        if prefs.details{append.push(if t.kind=="series"{"content_ratings"}else{"release_dates"})}
        if prefs.reviews{append.push("reviews")}
        let path=format!("{}/{id}",api_kind(&t.kind));
        tasks::check(alive)?;
        let data=self.get(a,&path,&[("append_to_response",&append.join(","))])?
            .ok_or("TMDB has no details for this title.")?;
        if number(&data["id"])!=Some(id)||data["adult"]==true{return Err(INVALID.into())}
        let raw=[text(&data,"imdb_id"),text(&data["external_ids"],"imdb_id")].into_iter().find(|s|imdb(s));
        let external=std::iter::once(&t.id).chain(&t.external_ids).find(|v|imdb(v)).cloned();
        if let (Some(p),Some(q))=(external.as_deref(),raw)&&p!=q{return Err("The external title identifiers disagree.".into())}
        if prefs.credits_only{
            if !base.metadata||base.external_ids.iter().filter_map(|e|tmdb_id(e)).any(|n|n!=id){return Err(INVALID.into())}
            self.overlay(&mut t,&data,prefs);
            let extra=Extras{at:now(),detail_version:DETAIL_VERSION,credits_only:true,original:Some(Box::new(base)),..Default::default()};
            return Ok(Details{title:t,extra,others:vec![]})
        }
        let key=format!("tmdb:{id}");
        for key in [Some(key.as_str()),raw].into_iter().flatten(){
            if key!=t.id&&!t.external_ids.iter().any(|s|s==key){t.external_ids.push(key.into())}
        }
        let video=raw.or(external.as_deref()).unwrap_or(&t.id).to_owned();
        self.overlay(&mut t,&data,prefs);
        let mut extra=Extras{at:now(),detail_version:DETAIL_VERSION,original:Some(Box::new(base)),reviews_checked:prefs.reviews,..Default::default()};
        if prefs.reviews{extra.reviews=reviews(&data["reviews"])}
        let mut others=vec![];
        let day=today();
        if t.kind=="movie"{
            if t.episodes.is_empty(){
                t.episodes.push(Episode{id:video,title:t.name.clone(),released:t.released.clone(),unavailable:t.released>day,..Default::default()})
            }
            if prefs.collections&&let Some(group)=number(&data["belongs_to_collection"]["id"]){
                tasks::check(alive)?;
                match self.get(a,&format!("collection/{group}"),&[]){
                    Ok(Some(v)) if number(&v["id"])==Some(group)=>{
                        extra.collection=label(&v,"name");
                        for part in list(&v,"parts").iter().take(250){
                            if number(&part["id"])==Some(id){continue}
                            if let Some(other)=self.preview("movie",part)&&!extra.parts.contains(&other.key()){
                                extra.parts.push(other.key());others.push(other)
                            }
                        }
                    }
                    _=>extra.partial=true,
                }
            }
        }else{
            let native=t.episodes.is_empty();
            let mut seen=BTreeSet::new();
            let mut seasons=Vec::new();
            for s in list(&data,"seasons").iter().take(250){
                let Some(n)=s["season_number"].as_u64().filter(|n|*n<=999).map(|n|n as u32)else{continue};
                if !seen.insert(n){continue}
                if prefs.seasons{
                    let url=self.image(text(s,"poster_path"),"w342");
                    if !url.is_empty(){extra.seasons.insert(n,url);}
                }
                if native||prefs.episodes&&t.episodes.iter().any(|ep|ep.season==n){seasons.push(n)}
            }
            seasons.sort_by_key(|&s|(s==0,s));
            for season in seasons{
                tasks::check(alive)?;
                let season_path=format!("tv/{id}/season/{season}");
                let v=match self.get(a,&season_path,&[]){
                    Ok(Some(v)) if v["season_number"]==season&&v["episodes"].is_array()=>v,
                    Err(e)if e==AUTH=>return Err(e),
                    _=>{extra.partial=true;continue}
                };
                let mut numbers=BTreeSet::new();
                for raw in list(&v,"episodes"){
                    let Some(n)=number(&raw["episode_number"])else{continue};
                    if !numbers.insert(n)||raw["season_number"].as_u64().is_some_and(|s|s!=season as u64){continue}
                    let released=date(text(raw,"air_date"));
                    let unavailable=!released.is_empty()&&released>day.as_str();
                    let ep=if native{
                        if t.episodes.len()>=10000{extra.partial=true;break}
                        t.episodes.push(Episode{id:format!("{video}:{season}:{n}"),season,number:n,title:format!("Episode {n}"),released:released.into(),unavailable,..Default::default()});
                        t.episodes.last_mut().unwrap()
                    }else if let Some(e)=t.episodes.iter_mut().find(|e|e.season==season&&e.number==n){e}else{continue};
                    if prefs.episodes{
                        set(&mut ep.title,label(raw,"name"));
                        if let Some(score)=Episode::score(&raw["vote_average"]){ep.rating=score}
                        set(&mut ep.overview,text(raw,"overview").chars().take(2048).collect());
                        if !released.is_empty(){ep.released=released.into();ep.unavailable=unavailable}
                        if prefs.art{set(&mut ep.art,self.image(text(raw,"still_path"),"w500"))}
                    }
                }
            }
            if native&&t.episodes.is_empty(){return Err("No episodes were returned. Try loading the series again.".into())}
            if prefs.episodes{
                tasks::check(alive)?;
                extra.refresh_after=stills::refresh(&mut t.episodes,raw,prefs.art,extra.at);
            }
            t.episodes.sort_by_key(|ep|(ep.season==0,ep.season,ep.number));
        }
        if prefs.related{self.related(&data,&t.kind,id,&mut extra,&mut others)}
        t.metadata=true;
        t.detail_version=Some(DETAIL_VERSION);
        Ok(Details{title:t,extra,others})
    }
}
#[cfg(test)]mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn supplemental_credits_preserve_billing_identity_and_opt_out(){
        let mut d=Data::default();
        let client=Client::new("fixture","en").unwrap();
        let mut t=Title{id:"tt7788".into(),provider:"addon-42".into(),kind:"series".into(),name:"My title".into(),
            cast:vec!["Lee".into(),"Kim".into()],poster:"saved".into(),..Default::default()};
        assert!(Choices::for_title(&d,&t).is_none());
        d.active_mut().settings.insert(CREDENTIAL.into(),"fixture".into());
        let prefs=Choices::for_title(&d,&t).unwrap();
        assert!(prefs.credits_only&&prefs.cast&&!prefs.episodes&&!prefs.details&&!prefs.related);
        let v=json!({"name":"Different","poster_path":"/new.jpg","created_by":[{"name":"Cam"}],
            "credits":{"cast":[{"name":"KIM","character":"Pilot","profile_path":"/kim.jpg"},{"name":"Other","profile_path":"/x.jpg"}],
            "crew":[{"name":"Reed","job":"Writer"},{"name":"Reed","job":"Screenplay"},{"name":"Jo","job":"Editor"}]}});
        client.overlay(&mut t,&v,prefs);
        assert_eq!(t.name,"My title");assert_eq!(t.poster,"saved");assert_eq!(t.cast,["Lee","Kim"]);
        assert_eq!(t.cast_photos.len(),1);assert!(t.cast_photos["Kim"].ends_with("/kim.jpg"));
        assert_eq!(t.cast_roles["Kim"],"Pilot");
        assert_eq!(t.writer,["Reed"]);assert_eq!(t.creator,["Cam"]);assert!(t.director.is_empty());
        let settings=&mut d.active_mut().settings;
        settings.insert(Key::TmdbArt.spec().id.into(),"false".into());
        assert!(!Choices::for_title(&d,&t).unwrap().art);
        d.active_mut().settings.insert(Key::TmdbCast.spec().id.into(),"false".into());
        assert!(Choices::for_title(&d,&t).is_none());
        d.active_mut().settings.remove(Key::TmdbCast.spec().id);
        d.active_mut().settings.insert(Key::Tmdb.spec().id.into(),"false".into());
        assert!(Choices::for_title(&d,&t).is_none());
        d.active_mut().settings.insert(Key::Tmdb.spec().id.into(),"true".into());
        assert!(!Choices::for_title(&d,&t).unwrap().credits_only);
        Key::Tmdb.set(&mut d,None).unwrap();
        assert!(!Key::Tmdb.on(&d));
        assert!(Choices::for_title(&d,&t).is_none());
    }
    #[test]fn similar_supplements_ranked_recommendations_without_self_or_collection_duplicates(){
        let client=Client::new("fixture","en").unwrap();
        let card=|id:u32|json!({"id":id,"title":"Film","poster_path":"/1.jpg"});
        let data=json!({"recommendations":{"results":[card(2),card(1)]},
            "similar":{"results":[card(2),card(3),card(4),{"id":5,"title":"Excluded","poster_path":"/1.jpg","adult":true}]}});
        let mut extra=Extras{parts:vec!["movie:tmdb:3".into()],..Default::default()};
        let mut others=vec![];
        client.related(&data,"movie",1,&mut extra,&mut others);
        assert_eq!(extra.similar,["movie:tmdb:2","movie:tmdb:4"]);
        assert_eq!(others.iter().map(Title::key).collect::<Vec<_>>(),extra.similar);
    }
    #[test]fn credits_and_regional_ratings_follow_field_choices(){
        let client=Client::new("fixture","en-GB").unwrap();
        let mut title=Title{kind:"movie".into(),..Default::default()};
        let mut prefs=Choices::read(&Data::default());
        let v=json!({"origin_country":["CA","US"],"credits":{"cast":[{"name":"Actor","profile_path":"/1.jpg","character":"Pilot"}]},
            "release_dates":{"results":[{"iso_3166_1":"US","release_dates":[{"certification":"PG-13"}]},
            {"iso_3166_1":"GB","release_dates":[{"certification":"12A"}]}]}});
        prefs.cast=false;prefs.details=false;
        client.overlay(&mut title,&v,prefs);
        assert!(title.cast.is_empty()&&title.country.is_empty()&&title.certification.is_empty());
        prefs.cast=true;prefs.details=true;prefs.art=true;
        client.overlay(&mut title,&v,prefs);
        assert_eq!(title.certification,"12A");
        assert_eq!(title.country,"CA, US");
        assert_eq!(title.cast_roles["Actor"],"Pilot");
        assert!(title.cast_photos["Actor"].ends_with("/w185/1.jpg"));
        assert_eq!(certification(&json!({"content_ratings":{"results":[{"iso_3166_1":"US","rating":"TV-MA"}]}}),true,"en"),"TV-MA");
    }
    #[test]fn public_reviews_are_bounded_and_only_live_in_the_active_session(){
        let mut p=Profile::new(1,"Viewer");
        assert!(reviews_enabled(&p));
        let row=json!({"author":"A\u{202e}B","content":"a".repeat(1800)});
        let value=Extras{detail_version:DETAIL_VERSION,at:now(),reviews_checked:true,reviews:reviews(&json!({"results":vec![row;9]})),..Default::default()};
        assert_eq!(value.reviews.len(),6);
        assert_eq!(value.reviews[0].0,"AB");
        assert_eq!(value.reviews[0].1.len(),1000);
        assert!(value.fresh_for(&p));
        let restored:Extras=serde_json::from_value(serde_json::to_value(value).unwrap()).unwrap();
        assert!(restored.reviews.is_empty()&&!restored.fresh_for(&p));
        p.settings.insert("trakt_comments_enabled".into(),"false".into());
        assert!(!reviews_enabled(&p)&&restored.fresh_for(&p));
        p.settings.clear();
        p.settings.insert("meta_screen_settings".into(),json!({"items":[{"key":"COMMENTS","enabled":false}]}).to_string());
        assert!(!reviews_enabled(&p));
    }
    #[test]fn approved_trailer_id_only(){
        let v=|key:&str|serde_json::json!({"results":[{"type":"Trailer","site":"YouTube","key":key}]});
        assert!(yt(&v("not/an/id!!")).is_none());
        assert_eq!(yt(&v("a0-xy_12345")).unwrap(),"https://www.youtube.com/watch?v=a0-xy_12345")
    }
}
