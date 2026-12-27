use eframe::egui::{self,*};
use kinno_windows::{integrations::{posters,ratings},tasks::Pool,focus,labels::{GENRES,NETWORKS,SHELVES},model::*,prefs::Key,theme::*};
use crate::{connections::Status,art::Art,nav::{Act,Explore,Page},widgets::*};
use kinno_windows::tmdb::{self,Section};
pub(crate) mod selector;
pub(crate) mod card_style;
pub(crate) use card_style::grid_metrics;
use kinno_windows::{customization::{Depth,Style as CardStyle,Surface},translation::label as tr};
mod details;
mod explore_controls;
mod explore_titles;
pub(crate) mod catalog;
pub(crate) mod navigation;
mod comments;
mod tracking;
mod personal;
mod related;
pub use details::handoff;
mod sources;
pub(crate) use sources::source_surface;
mod shuffle;
use kinno_windows::shuffle::Deck;
#[derive(Default)]
pub struct Browse{
    synopsis:details::Synopsis,
    reader:comments::Reader,tracker:tracking::Sheet,
    personal:personal::Rating,related:related::Related,
    pub badges:crate::badges::Cache,
    pub discovery:crate::metadata::Discovery,pub scores:crate::enrichment::Scores,
    pub shuffle:shuffle::Panel,pub player_deck:Deck,pub home_deck:Deck,pub detail_deck:Deck,
    pub restart:bool,had_auto:bool,source_order:std::collections::BTreeMap<String,usize>,source_key:Option<(String,usize)>,
    pub episode_filter:String,pub finding_episode:bool,pub release_filter:String,waiting_libraries:bool,pub finding_release:bool,
    pub hero:usize,pub network:usize,pub genre:usize,pub query:String,pub season:Option<u32>,
    pub filter:String,pub order:usize,pub library_media:usize,pub library_page:usize,
}
pub fn find<'a>(d:&'a Data,key:&str)->Option<&'a Title>{
    // Match Title::key without allocating for every title on each paint.
    let (kind,id)=key.split_once(':')?;
    d.active().titles.iter().find(|t|t.kind==kind&&t.id==id)
}
fn available(d:&Data,t:&Title)->bool{
    if let Some(item)=&t.server{return item.active(d.active()).is_some()}
    !t.id.starts_with("srv1:")||kinno_windows::servers::Item::parse(&t.id).is_some_and(|s|s.active(d.active()).is_some())
}
pub(crate) fn visible(d:&Data,t:&Title)->bool{
    available(d,t)&&(!Key::Upcoming.on(d)||!kinno_windows::providers::future(&t.released)&&(t.episodes.is_empty()||!t.episodes.iter().all(|e|e.unavailable)))
}
// A sparse catalog can omit already watched episodes. Check saved history
// independently of the available videos, including a verified IMDb alias.
pub(crate) fn unstarted(d:&Data,t:&Title)->bool{
    let p=d.active();
    if !matches!(t.kind.as_str(),"series"|"show"|"anime")||!Key::Premieres.on(d)||p.saved.is_empty(){return false}
    let key=t.key();
    let alias=t.linked_series().map(|id|format!("series:{id}"));
    if !p.saved.contains(&key)&&!alias.as_ref().is_some_and(|s|p.saved.contains(s)){return false}
    let started=|id:&str|{
        let prefix=format!("{id}|");
        p.progress.range(prefix.clone()..).take_while(|(k,_)|k.starts_with(&prefix))
            .any(|(_,v)|v.completed||v.position_ms>0)
    };
    !started(&key)&&!alias.as_deref().is_some_and(started)
}
// Never manufacture an episode ID or a progress record for a date-only card.
fn premiere(d:&Data,t:&Title,at:u64)->Option<(u64,&'static str)>{
    const DAY:u64=86_400_000;
    if !unstarted(d,t){return None}
    let first=t.episodes.iter().find(|e|e.season==1&&e.number==1);
    if !t.episodes.is_empty()&&first.is_none(){return None}
    let date=first.and_then(|e|kinno_windows::providers::release_time(&e.released))
        .or_else(||kinno_windows::providers::release_time(&t.released))?;
    if date>at.saturating_add(7*DAY)||at.saturating_sub(date)>60*DAY
        ||date>at&&(!Key::ShowUnaired.on(d)||Key::Upcoming.on(d)){return None}
    Some((date,if date>at{"Premieres soon"}else{"Premiere"}))
}
pub(crate) fn recent<'a>(d:&'a Data,upcoming:bool)->Vec<&'a Title>{
    let p=d.active();
    let at=now();
    let cutoff=kinno_windows::integrations::choices::cutoff(p,at);
    let split=Key::WatchingSort.value(d)=="SPLIT_UPCOMING";
    if upcoming&&!split{return vec![]}
    // Resolve aliases before sorting, splitting Upcoming or removing finished
    // series. Otherwise an older alias can resurrect a completed show.
    let mut linked=std::collections::BTreeMap::new();
    for t in &p.titles{
        if let Some(id)=t.linked_series(){
            linked.insert(id,t);
        }
    }
    let older=catalog::older_videos(p,true);
    let mut items=p.titles.iter().filter_map(|t|{
        if !available(d,t)||p.hidden.contains(&t.id){return None}
        if t.kind=="movie"&&t.episodes.len()==1&&older.contains(&(t.kind.as_str(),t.id.as_str(),t.episodes[0].id.as_str())){return None}
        if t.kind=="series"&&t.server.is_none()&&let Some(other)=linked.get(t.id.as_str()){
            // A partial catalog must not hide a newer episode it cannot play.
            if (!other.episodes.is_empty()||premiere(d,other,at).is_some())
                &&t.episodes.iter().filter(|e|p.progress.contains_key(&t.episode_key(e)))
                .all(|e|other.linked_episode(e).is_some()&&other.episodes.iter()
                    .any(|v|v.id==e.id&&v.season==e.season&&v.number==e.number)){
                return None
            }
        }
        if t.linked_series().is_some_and(|id|p.hidden.contains(id)){return None}
        let last=t.episodes.iter().filter_map(|e|t.episode_progress(p,e)).filter(|v|v.completed||v.position_ms>0).max_by_key(|v|v.updated_ms);
        let Some(last)=last else{
            let (date,_)=premiere(d,t,at)?;
            // Sort near premieres behind today's active viewing. A sparse
            // catalog can supply a first-air date before a full episode list.
            return (upcoming==(split&&date>at)).then_some((if date>at{0}else{date},t,date>at,date));
        };
        let ep=t.episodes.get(t.watching_index(p))?;
        if cutoff.is_some_and(|start|last.updated_ms<start){return None}
        if upcoming!= (split&&ep.unavailable)||ep.unavailable&&!Key::ShowUnaired.on(d)||t.episode_progress(p,ep).is_some_and(|v|v.completed){return None}
        Some((last.updated_ms,t,ep.unavailable,kinno_windows::providers::release_time(&ep.released).unwrap_or(0)))
    }).collect::<Vec<_>>();
    items.sort_by_key(|v|std::cmp::Reverse(v.0));
    if Key::WatchingSort.value(d)=="STREAMING_STYLE"||upcoming{
        items.sort_by(|a,b|a.2.cmp(&b.2).then_with(||if a.2{a.3.cmp(&b.3)}else{std::cmp::Ordering::Equal}))
    }
    items.into_iter().map(|(_,t,_,_)|t).collect()
}
#[cfg(test)]
mod watching_alias_tests {
    use super::*;

    #[test]
    fn premieres_are_saved_unstarted_series_in_a_bounded_window(){
        let mut d=Data::default();
        let t=Title{kind:"series".into(),id:"tt600".into(),released:"2026-12-25".into(),..Default::default()};
        let day=|s:&str|kinno_windows::providers::release_time(s).unwrap();
        assert!(premiere(&d,&t,day("2026-12-25")).is_none());
        d.active_mut().saved.insert(t.key());
        assert!(premiere(&d,&t,day("2026-12-17")).is_none());
        assert_eq!(premiere(&d,&t,day("2026-12-18")).unwrap().1,"Premieres soon");
        assert_eq!(premiere(&d,&t,day("2026-12-25")).unwrap().1,"Premiere");
        assert!(premiere(&d,&t,day("2027-02-24")).is_none());
        Key::ShowUnaired.set(&mut d,Some("false")).unwrap();
        assert!(premiere(&d,&t,day("2026-12-24")).is_none());
        Key::Premieres.set(&mut d,Some("false")).unwrap();
        assert!(premiere(&d,&t,day("2026-12-25")).is_none());
        Key::Premieres.set(&mut d,None).unwrap();
        let t=Title{episodes:vec![Episode{id:"tt600:1:1".into(),season:1,number:1,..Default::default()}],..t};
        d.active_mut().progress.insert(t.episode_key(&t.episodes[0]),Progress{position_ms:80_000,..Default::default()});
        assert!(premiere(&d,&t,day("2026-12-25")).is_none());
    }

    fn linked() -> Data {
        let mut d=Data::default();
        let addon=Title{kind:"series".into(),id:"tt1234567".into(),name:"Alternate".into(),
            episodes:(1..=8).map(|n|Episode{id:format!("tt1234567:1:{n}"),season:1,number:n,..Default::default()}).collect(),
            ..Default::default()};
        let primary=Title{id:"tmdb:99".into(),external_ids:vec![addon.id.clone()],name:"Canonical".into(),..addon.clone()};
        let p=d.active_mut();
        for (t,index) in [(&primary,2),(&addon,6)] {
            p.progress.insert(t.episode_key(&t.episodes[index]),Progress{completed:true,updated_ms:now()+index as u64,..Default::default()});
        }
        p.titles=vec![addon,primary];
        d
    }

    #[test]
    fn sparse_premiere_cannot_revive_progress_or_duplicate_a_saved_alias(){
        let mut d=linked();
        let date=::time::OffsetDateTime::from_unix_timestamp((now()/1000) as i64).unwrap().date().to_string();
        let p=d.active_mut();
        for t in &mut p.titles{
            t.released=date.clone();
            p.saved.insert(t.key());
            t.episodes.clear();
        }
        assert!(recent(&d,false).is_empty());
        d.active_mut().progress.clear();
        assert_eq!(recent(&d,false).len(),1);
    }

    #[test]
    fn one_card_uses_both_histories_without_rewriting_either() {
        let mut d=linked();
        let original=d.active().progress.clone();
        for _ in 0..2 {
            let cards=recent(&d,false);
            assert_eq!(cards.len(),1);
            let t=cards[0];
            assert_eq!(t.name,"Canonical");
            assert_eq!(t.watching_index(d.active()),7);
            assert_eq!(t.resume_index(d.active()),7);
            assert!(d.active().progress==original);
            d.active_mut().titles.reverse();
        }
        let other=d.add("Other").unwrap();
        d.switch(other).unwrap();
        assert!(recent(&d,false).is_empty());
    }

    #[test]
    fn partial_resume_completion_and_reset_use_latest_exact_video() {
        let mut d=linked();
        let keys=d.active().titles.iter().map(|t|t.episode_key(&t.episodes[7])).collect::<Vec<_>>();
        let at=now()+100;
        d.active_mut().progress.insert(keys[0].clone(),Progress{position_ms:45000,updated_ms:at,..Default::default()});
        let cards=recent(&d,false);
        assert_eq!(cards.len(),1);
        assert_eq!(cards[0].episode_progress(d.active(),&cards[0].episodes[7]).unwrap().resume(),45.);
        d.active_mut().progress.insert(keys[1].clone(),Progress{completed:true,updated_ms:at+1,..Default::default()});
        assert!(recent(&d,false).is_empty());
        d.active_mut().progress.insert(keys[1].clone(),Progress{updated_ms:at+2,..Default::default()});
        let t=recent(&d,false)[0];
        assert_eq!(t.episode_progress(d.active(),&t.episodes[7]).unwrap().resume(),0.);
    }

    #[test]
    fn same_names_or_different_video_ids_do_not_merge() {
        let mut d=linked();
        d.active_mut().titles[0].name="Canonical".into();
        d.active_mut().titles[1].external_ids.push("tt7654321".into());
        assert_eq!(recent(&d,false).len(),2);
        d.active_mut().titles[1].external_ids.pop();
        d.active_mut().titles[1].episodes[6].id="different".into();
        assert_eq!(recent(&d,false).len(),2);
    }
}
// Provider aliases describe presentation only. Retain the original IDs and
// kind strings in routes, Watch Progress, and all provider requests.
fn media_type(t:&Title)->usize{
    match t.kind.as_str(){
        "movie"|"movies"=>1,
        "series"|"show"|"shows"|"anime"=>2,
        "tv" if t.episodes.iter().any(|e|e.number>0)=>2,
        _=>0,
    }
}
fn type_name(t:&Title)->&'static str{match media_type(t){1=>"Movie",2=>"Series",_ if t.kind=="tv"=>"Live TV",_=>"Video"}}
fn runtime(t:&Title)->std::borrow::Cow<'_,str>{
    match t.runtime.trim().parse::<u32>(){
        Ok(0)=>"".into(),Ok(n)=>format!("{n} min").into(),_=>t.runtime.as_str().into(),
    }
}
fn subtitle(t:&Title)->String{
    [type_name(t),t.genres.first().map_or("",String::as_str),&t.year,&runtime(t),&t.rating].into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>().join("    ·    ")
}
fn kind_matches(t:&Title,media:usize)->bool{media==0||media_type(t)==media}
#[test]
fn browse_filters_preserve_provider_keys_and_separate_broadcast_tv(){
    for (kind,media) in [("show",2),("shows",2),("anime",2),("series",2),("movie",1),("movies",1),("tv",0)]{
        let mut t=Title{kind:kind.into(),id:"sample".into(),..Default::default()};
        assert!(kind_matches(&t,0));
        assert_eq!(kind_matches(&t,1),media==1);
        assert_eq!(kind_matches(&t,2),media==2);
        if kind=="tv"{
            t.episodes.push(Episode{number:4,..Default::default()});
            assert!(kind_matches(&t,2));
        }
        assert_eq!(t.key(),format!("{kind}:sample"));
    }
}
pub(crate) fn title_list<'a>(d:&'a Data,page:&Page,media:usize)->Vec<&'a Title>{
    let p=d.active();
    if tmdb::home_enabled(d)&&let Some(s)=crate::metadata::section(page)&&!s.replaced(p){
        return p.discovery.row(s).into_iter().flat_map(|row|row.keys.iter())
            .filter_map(|k|find(d,k)).filter(|t|kind_matches(t,media)&&(matches!(s,Section::Shelf(8))||visible(d,t))).collect();
    }
    match page{
        Page::WatchList=>recent(d,false),Page::Upcoming=>recent(d,true),
        Page::Explore(Explore{source:None,..})=>explore_titles::all(d,media),
        Page::BoxSet(key)=>p.boxes.get(key).map(|s|s.keys.iter().filter_map(|k|find(d,k)).filter(|t|visible(d,t)).collect()).unwrap_or_default(),
        Page::Catalog(id)=>p.shelves.iter().find(|s|s.id==*id).map(|s|s.titles.iter().filter_map(|k|find(d,k)).filter(|t|visible(d,t)&&kind_matches(t,media)).collect()).unwrap_or_default(),
        Page::Shelf(i)|Page::Explore(Explore{source:Some(i),..})=>{
            if let Some(shelf)=p.shelves.iter().find(|s|!s.hidden&&!s.duplicate&&s.discovery==Some(*i)){
                return shelf.titles.iter().filter_map(|k|find(d,k)).filter(|t|(*i==8||visible(d,t))&&kind_matches(t,media)).take(if matches!(i,3|4){10}else{usize::MAX}).collect()
            }
            let kind=SHELVES[*i].3;
            let mut v:Vec<_>=p.titles.iter().filter(|t|t.provider=="fixture"&&t.kind==kind&&visible(d,t)&&kind_matches(t,media)).collect();
            let len=v.len();if len>0{v.rotate_left(*i%len)}
            if matches!(*i,3|4){v.truncate(10)}v
        }
        Page::Folder(name)=>p.folders.get(name).map(|ids|ids.iter().filter_map(|k|find(d,k)).collect()).unwrap_or_default(),
        _=>p.titles.iter().filter(|t|kind_matches(t,media)&&match page{
            Page::Network(n)=>visible(d,t)&&t.networks.iter().any(|s|s.eq_ignore_ascii_case(NETWORKS[*n].1)),
            Page::Genre(n)=>visible(d,t)&&t.genres.iter().any(|s|s.eq_ignore_ascii_case(GENRES[*n].1)),
            Page::Library=>p.saved.contains(&t.key()),
            Page::Home=>t.provider=="local"&&visible(d,t),
            _=>visible(d,t),
        }).collect()
    }
}
pub use navigation::top;
impl Browse{
    #[allow(clippy::too_many_arguments)]
    fn selector_row(&mut self,ui:&mut Ui,art:&mut Art,brand:&Brand,b:Bounds,d:&Data,network:bool,ranked:bool,linked:bool,out:&mut Act){
        let top=ui.cursor().top();
        let (section,route,hint,id,status)=if network{
            if header(ui,b,"Networks",true){*out=Act::Go(Page::Network(self.network))}
            let names=NETWORKS.iter().map(|(_,v)|*v).collect::<Vec<_>>();
            let hint=tabs(ui,b,"network",Some(brand),&names,&mut self.network);
            (Section::Network(self.network),Page::Network(self.network),hint,format!("net-{}",self.network),"status-network")
        }else{
            if header(ui,b,"Genres",true){*out=Act::Go(Page::Genre(self.genre))}
            let names=GENRES.iter().map(|(_,v,_,_)|*v).collect::<Vec<_>>();
            let hint=tabs(ui,b,"genre",Some(brand),&names,&mut self.genre);
            (Section::Genre(self.genre),Page::Genre(self.genre),hint,format!("genre-items-{}",self.genre),"status-genre")
        };
        let items=if ranked&&let Some(batch)=self.discovery.prepared(section){
            batch.iter().filter(|t|visible(d,t)).collect()
        }else{
            let items=title_list(d,&route,0);
            if ranked{self.discovery.reserved(ui,b,d,section,items.is_empty(),status)}
            items
        };
        if linked&&!ranked&&items.is_empty(){selector::empty(ui,b,network,out)}
        else if !ranked||!items.is_empty(){rail(ui,art,b,d,&id,&items,false,out)}
        if ranked&&ui.clip_rect().expand(160.).intersects(rect(b.side,top,b.inner(),ui.cursor().top()-top)){
            let count=((b.inner()/selector::size(b).x).ceil() as usize).min(10);
            self.discovery.prepare_tabs(ui,d,section,hint,art,count);
        }
    }
    pub fn home(&mut self,ui:&mut Ui,art:&mut Art,brand:&Brand,d:&Data,status:&Status,pool:&Pool)->Act{
        let b=Bounds::media(ui);let p=d.active();let mut result=Act::Idle;
        let mut featured=Vec::new();
        for shelf in p.shelves.iter().filter(|s|!s.hidden&&!s.exclude_hero){
            if shelf.duplicate{continue}
            for key in &shelf.titles{
                if let Some(t)=find(d,key)&&t.kind!="collection"&&visible(d,t)&&!featured.iter().any(|s:&&Title|s.id==t.id&&s.kind==t.kind){featured.push(t)}
                if featured.len()>=8{break}
            }
            if featured.len()>=8{break}
        }
        if featured.is_empty(){featured.extend(p.titles.iter().filter(|t|visible(d,t)&&(t.provider=="local"||t.provider=="fixture"||p.shelves.is_empty()&&p.saved.contains(&t.key()))).take(8))}
        let ranked=tmdb::home_enabled(d);
        if ranked&&featured.is_empty(){
            for n in 0..3{
                for t in title_list(d,&Page::Shelf(n),0){
                    if featured.len()<8&&featured.iter().all(|other|other.key()!=t.key()){featured.push(t)}
                }
            }
        }
        let linked=p.admitted&&p.identity.remote_index.is_some()&&p.account.as_ref().is_some_and(|a|p.identity.accepts(a));
        if ranked&&featured.is_empty()&&Key::Hero.on(d){
            self.discovery.prepare_hero(ui,p);
            if linked{
                featured.extend(title_list(d,&Page::Network(self.network),0).into_iter().take(8));
            }
        }
        if linked&&featured.is_empty(){
            featured.extend(p.titles.iter().filter(|t|p.saved.contains(&t.key())&&t.kind!="collection"&&visible(d,t)&&!p.shelves.iter().any(|s|(s.hidden||s.exclude_hero)&&s.titles.contains(&t.key()))).take(8))
        }
        let featured=catalog::distinct(ui.ctx(),d,featured,catalog::Keep::Best);
        let pages=featured.len();
        let no_titles=!linked&&!ranked&&!p.titles.iter().any(|t|available(d,t));
        self.hero=self.hero.min(pages.saturating_sub(1));
        let current=featured.get(self.hero).copied();
        let has_feature=Key::Hero.on(d)&&current.is_some();
        let top_h=navigation::HEIGHT;
        let height=hero_height(b);
        if let Some(t)=current.filter(|_|has_feature){
            self.scores.visible(ui.ctx(),pool,p,t,true);
        }else{self.scores=Default::default()}
        if no_titles{
            setup_backdrop(&ui.painter().with_clip_rect(rect(0.,0.,b.w,top_h)),art,rect(0.,0.,b.w,(b.h-top_h).clamp(385.,660.)+top_h));
        }
        let nav=navigation::overlay(ui,brand,art,d,Page::Home,"home-feed");
        focus::home_body();
        if !matches!(nav,Act::Idle){return nav}
        if no_titles&&!p.shelves.iter().any(|s|!s.hidden&&s.source=="collection"){
            return empty(ui,art,b,d)
        }
        navigation::feed(ui,"home-feed",b,|ui|{
            if let Some(t)=current&&has_feature{
                let r=slot(ui,height-top_h);
                let whole=rect(0.,r.top()-top_h,b.w,height);
                paint_header(ui.painter(),art,whole,t);
                self.hero_actions(ui,art,b,whole,t,d,pages,&mut result);
            }else{ui.add_space(12.);}
            if Key::Watching.on(d){
                if Key::Premieres.on(d)&&!p.saved.is_empty(){
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(60_100-now()%60_000));
                }
                for upcoming in [false,true]{
                    if upcoming&&!Key::ShowUnaired.on(d){continue}
                    let list=recent(d,upcoming);
                    if list.is_empty(){continue}
                    let name=if upcoming{"Upcoming"}else{"Continue Watching"};
                    if header(ui,b,name,list.len()>5){result=Act::Go(if upcoming{Page::Upcoming}else{Page::WatchList})}
                    rail(ui,art,b,d,if upcoming{"upcoming"}else{"watching"},&list,true,&mut result);
                }
            }
            let discovery=ranked||p.titles.iter().any(|t|t.provider=="fixture")||p.shelves.iter().any(|s|s.discovery.is_some());
            if linked||ranked||p.titles.iter().any(|t|!t.networks.is_empty()&&visible(d,t)){
                self.selector_row(ui,art,brand,b,d,true,ranked,linked,&mut result);
            }
            for (n,(_,name,_,_)) in SHELVES.iter().enumerate(){
                if n==3&&(linked||ranked||p.titles.iter().any(|t|!t.genres.is_empty()&&visible(d,t))){
                    self.selector_row(ui,art,brand,b,d,false,ranked,linked,&mut result);
                }
                if !discovery{continue}
                let items=title_list(d,&Page::Shelf(n),0);
                let section=Section::Shelf(n);
                let source=ranked&&!section.replaced(p);
                if items.is_empty()&&(!source||p.discovery.row(section).is_some_and(|row|
                    row.keys.is_empty()&&!row.partial&&row.next.is_none()&&row.fresh(now()))){continue}
                if row_heading(ui,b,tr(name),true,&format!("browse-discovery-{n}")){result=Act::Go(Page::Shelf(n))}
                if source{self.discovery.reserved(ui,b,d,section,items.is_empty(),&format!("status-shelf-{n}"))}
                if !items.is_empty(){
                    let chart=if matches!(n,3|4){
                        if source{p.discovery.row(section).map(|s|s.keys.as_slice())}
                        else{p.shelves.iter().find(|s|!s.hidden&&!s.duplicate&&s.discovery==Some(n)).map(|s|s.titles.as_slice())}
                    }else{None};
                    media_rail(ui,art,b,d,&format!("discovery-{n}"),&items,false,chart,&mut result);
                }
            }
            let mut entered=0;
            for shelf in p.shelves.iter().filter(|s|!s.hidden&&!s.duplicate&&s.discovery.is_none()){
                if crate::connections::catalog_source(shelf){
                    entered+=1;
                    if entered>status.catalog_limit(){
                        if entered==status.catalog_limit()+1{
                            let area=slot(ui,64.);
                            let r=rect(b.side,area.top()+6.,208.,49.);
                            if click(ui,"more-catalogs",r,"Show more catalogs",Icon::Down,true,Tone::Neutral){result=Act::MoreCatalogs}
                        }
                        continue
                    }
                }
                if shelf.source=="collection"{
                    if let Some(set)=kinno_windows::sets::find(p,&shelf.catalog){
                        crate::collections::home(ui,art,b,d,set,&shelf.title,&mut result)
                    }
                    continue
                }
                let page=Page::Catalog(shelf.id.clone());
                let items=shelf.titles.iter().filter_map(|k|find(d,k)).filter(|t|visible(d,t)).take(20).collect::<Vec<_>>();
                let label=if Key::CatalogType.on(d)&&!shelf.kind.is_empty(){format!("{}   ·   {}",shelf.title,tr(match shelf.kind.as_str(){"series"=>"Series","movie"=>"Movies","collection"=>"Collections",_=>"Library"}))}else{shelf.title.clone()};
                if row_heading(ui,b,&label,true,&format!("browse-catalog-{:x}",Id::new(&shelf.id).value())){result=Act::Go(page)}
                let chart=matches!(shelf.catalog.as_str(),"top10_movies_today-0"|"top10_shows_today-0"|"top10_movies"|"top10_shows")
                    .then_some(shelf.titles.as_slice());
                media_rail(ui,art,b,d,&format!("user-{:x}",Id::new(&shelf.id).value()),&items,false,chart,&mut result);
            }
            let local=title_list(d,&Page::Home,0);
            if !local.is_empty(){
                if header(ui,b,"On this PC",true){result=Act::Go(Page::Open)}
                rail(ui,art,b,d,"local",&local,false,&mut result);
            }
            if !has_feature&&!Key::Watching.on(d)&&p.shelves.is_empty()&&local.is_empty()&&!discovery{
                let list=title_list(d,&Page::Library,0);
                if header(ui,b,"Library",true){result=Act::Go(Page::Library)}
                rail(ui,art,b,d,"saved",&list,false,&mut result);
            }
            if status.error.is_some()||status.busy{
                let mut body=ui.new_child(UiBuilder::new().max_rect(rect(b.side,ui.cursor().top(),b.inner(),135.)));
                status.set(&mut result,&mut body,"Refreshing catalogs…");ui.advance_cursor_after_rect(body.min_rect());
            }
            ui.add_space(30.);
            let area=slot(ui,50.);let x=b.side;
            if click(ui,"pick-file",rect(x,area.top(),144.,46.),"Open file",Icon::Folder,true,Tone::Neutral){result=Act::File}
            if click(ui,"configure",rect(x+150.,area.top(),151.,46.),"Add-ons",Icon::Plus,true,Tone::Quiet){result=Act::Go(Page::Addons)}
            ui.add_space(32.);
        });
        result
    }
}
pub(crate) fn setup_backdrop(p:&Painter,art:&mut Art,area:Rect){
    art.paint(p,area,"fixture:studio","",0);
    fade(p,area,BG,Color32::from_black_alpha(30),false);
    fade(p,area,CLEAR,BG,true);
    fade(p,rect(area.left(),area.top(),area.width(),128.),Color32::from_black_alpha(182),CLEAR,true);
}
fn empty(ui:&mut Ui,art:&mut Art,b:Bounds,d:&Data)->Act{
    let start=74.;let mut action=Act::Idle;
    vertical(ui,"setup",rect(0.,start,b.w,b.h-start),|ui|{
        let short=b.h<455.;
        let signed_out=d.active().account.is_none()&&d.active().identity.remote_index.is_none();
        let wrap=signed_out&&b.inner()<474.;
        let height=(b.h-start).clamp((if short{264.}else{380.})+if wrap{64.}else{0.},660.);
        let r=slot(ui,height);
        let cover_rect=rect(0.,r.top()-start,b.w,height+start);
        setup_backdrop(ui.painter(),art,cover_rect);
        let x=b.side;let y=r.top()-(if wrap&&b.h>600.{18.}else{0.})+if short{(height-224.).max(8.)*0.44}else{((height-306.)*0.46).max(19.)};
        let offline=d.addons().is_empty()&&!d.active().servers.is_empty()&&d.active().servers.iter().all(|s|!s.enabled);
        let heading=if offline{"Media servers are off"}else if short{"Ready to watch?"}else if d.addons().is_empty()&&d.active().servers.is_empty(){"What would you like to watch?"}else{"Find something to watch"};
        let heading=tr(heading);
        let font=bold(if short{29.}else if b.w>760.{52.}else{34.});
        let w=b.inner().min(536.);
        let size=text_size(ui.painter(),heading,font.clone(),w,2);
        let text_y=y+size.y+if short{9.}else{17.};
        describe(ui,Rect::from_min_size(pos2(x,y),size),heading,true);
        paragraph(ui.painter(),rect(x-1.,y,w,size.y+2.),heading,font,FG,2);
        let msg=if offline{"Turn on a server to see your libraries or open a local video."}else if short{"Drop a video here, open a file or connect your library."}else if !d.active().servers.is_empty(){"Check your media server and library selection, or open a file from this PC."}else if d.addons().is_empty(){if signed_out{"Sign in for your library and progress, open a video on this PC or connect a catalog."}else{"Open a video from this PC or connect a catalog. You can also drop a file anywhere on Home."}}else{"Open Add-ons to refresh your catalogs or play a local file."};
        let msg=tr(msg);
        describe(ui,rect(x,text_y,b.inner().min(462.),83.),msg,false);
        paragraph(ui.painter(),rect(x,text_y,b.inner().min(462.),83.),msg,body(17.),FG,3);
        let buttons=text_y+if short{58.}else if b.w<520.{91.}else{78.};
        if signed_out&&click(ui,"home-sign-in",rect(x-2.,buttons,146.,54.),"Sign in",Icon::Profile,true,Tone::Primary){action=Act::Go(Page::Account)}
        let start=x+if signed_out{154.}else{-2.};
        if click(ui,"open",rect(start,buttons,151.,54.),"Open file",Icon::Folder,true,if signed_out{Tone::Neutral}else{Tone::Primary}){action=Act::File}
        let add=if wrap{rect(x-2.,buttons+62.,144.,48.)}else{rect(start+161.,buttons,147.,54.)};
        if click(ui,"addons",add,"Add-ons",Icon::Plus,true,Tone::Neutral){action=Act::Go(Page::Addons)}
        let second=buttons+if wrap{117.}else if short{59.}else{70.};
        if click(ui,"import",rect(x-6.,second,163.,44.),"Import settings",Icon::Download,true,Tone::Quiet){action=Act::Go(Page::Import)}
        if click(ui,"servers",rect(x+161.,second,166.,44.),"Media servers",Icon::Grid,true,Tone::Quiet){action=Act::Go(Page::Servers)}
    });
    action
}

fn hero_height(b:Bounds)->f32{
    if b.h<452.{return (b.h-4.).max(316.)}
    (b.h*if b.w<650.{0.64}else{0.715}).clamp(403.,1020.)
}
fn paint_header(p:&Painter,art:&mut Art,r:Rect,t:&Title){
    art.hero(p,r,t);
    // Keep the image clear above the copy. Only the bottom and toolbar need a scrim.
    let bottom=if r.width()<690.||r.height()<565.{0.19}else{0.40};
    fade(p,rect(r.left(),r.top(),r.width(),125.),Color32::from_black_alpha(177),CLEAR,true);
    fade(p,rect(r.left(),r.top()+r.height()*bottom,r.width(),r.height()*(1.-bottom)),CLEAR,BG,true);
    let corner=rect(r.left(),r.top()+r.height()*0.13,(r.width()*0.86).min(1150.),r.height()*0.87);
    let mut shadow=Mesh::default();
    for (v,alpha) in [(0.,0),(0.48,168),(0.85,128),(1.,0)]{
        for (u,a) in [(0.,alpha),(0.63,alpha*3/4),(1.,0)]{
            shadow.colored_vertex(corner.lerp_inside(vec2(u,v)),Color32::from_black_alpha(a as u8));
        }
    }
    for j in [0,1,3,4,6,7]{shadow.add_triangle(j,j+1,j+3);shadow.add_triangle(j+3,j+1,j+4);}
    p.add(shadow);
}
pub(crate) fn feature_title(t:&Title,art:&mut Art)->Option<TextureHandle>{
    if t.home_art.logo.is_empty(){return None}
    art.title_logo(&t.home_art.logo).filter(|v|v.aspect_ratio()>=1.45)
}
impl Browse{
    #[allow(clippy::too_many_arguments)]
    fn hero_actions(&mut self,ui:&Ui,art:&mut Art,b:Bounds,r:Rect,t:&Title,d:&Data,pages:usize,out:&mut Act){
        let wide=b.w>=790.;let x=if wide{(b.w*0.027).clamp(32.,54.)}else{b.side+4.};let p=ui.painter();let prof=d.active();
        let index=self.home_deck.primary(d,t);
        let ep=t.episodes.get(index);
        let state=ep.and_then(|e|t.episode_progress(prof,e));
        let progress=state.map_or(0.,Progress::resume);
        let name=tr(if progress>0.{"Resume"}else if state.is_some_and(|v|v.completed){"Replay"}else{"Play"});
        let label=if let Some(ep)=ep&&ep.number>0{format!("{name} {}",ep.code())}else{name.to_owned()};
        let upcoming=ep.is_some_and(|e|e.unavailable)||ep.is_none()&&kinno_windows::providers::future(&t.released);
        let short=r.height()<418.;
        let h=44.;
        let buttons=r.bottom()-h-if pages>1{if short{28.}else{40.}}else{18.};
        let limit=(b.w-2.*x).min(if wide{728.}else{596.});
        let mut description=if t.description.is_empty()&&t.provider=="local"{tr("On this PC").into()}else{t.description.clone()};
        if short&&b.h<360.{description.clear()}
        let rows=if short{1}else if wide&&r.height()>550.{3}else{2};
        let copy=body(if wide{15.}else{14.});
        let story=if description.is_empty(){0.}else{text_size(p,&description,copy.clone(),limit,rows).y};
        let desc=buttons-story-if short{8.}else{14.};
        let meta_y=desc-33.;
        let font=bold(if short{32.}else if wide{(b.w*0.039).clamp(39.,64.)}else{(b.w*0.08).clamp(26.,38.)});
        let max_lines=if r.height()<485.{1}else{2};
        let logo=feature_title(t,art);
        let title_h=logo.as_ref().map_or_else(||text_size(p,&t.name,font.clone(),limit,max_lines).y,|v|
            (limit.min(410.)/v.aspect_ratio()).min(if short{49.}else if wide{93.}else{68.}));
        let title=rect(x,meta_y-title_h-10.,limit,title_h+2.);
        describe(ui,title,&t.name,true);
        if let Some(logo)=logo{
            p.image(logo.id(),rect(x,title.top(),title_h*logo.aspect_ratio(),title_h),rect(0.,0.,1.,1.),Color32::WHITE);
        }else{paragraph(p,title,&t.name,font,FG,max_lines)}
        let scores=ratings::get(prof,t,true);
        let score=scores.first().map(|v|format!("{}  {}",v.label(),v.formatted())).unwrap_or_else(||t.rating.clone());
        let meta=rect(x,meta_y,limit,24.);
        let genres=t.genres.iter().take(if wide{3}else{1}).cloned().collect::<Vec<_>>().join(" • ");
        let duration=runtime(t);
        let caption=[t.year.as_str(),&genres,&duration,&t.certification,tr(type_name(t))].into_iter()
            .filter(|s|!s.is_empty()).collect::<Vec<_>>().join("   ·   ");
        let small=medium(if wide{14.}else{13.});
        let score_w=if !score.is_empty(){text_width(p,&score,small.clone())+32.}else{0.};
        let width=(text_width(p,&caption,small.clone())+2.).min(limit-score_w);
        line(p,rect(x,meta_y,width,24.),&caption,small.clone(),FG);
        if !score.is_empty(){
            let gold=rgb(0xffcd54);
            icon(p,pos2(x+width+17.,meta.center().y),15.,gold,Icon::Star);
            line(p,rect(x+width+30.,meta_y,score_w,24.),&score,small,gold);
        }
        describe(ui,meta,&format!("{caption}   {score}"),false);
        if story>0.{
            let plot=rect(x,desc,limit,story+2.);
            describe(ui,plot,&description,false);
            paragraph(p,plot,&description,copy,FG,rows);
        }
        let main=(text_width(p,&label,bold(15.))+58.).clamp(116.,203.).min(limit-119.);
        let sec=112.;
        let second=x+main+6.;
        if wide&&!t.cast.is_empty(){
            let mut left=second+sec+15.;
            let start=left;
            for url in t.cast.iter().take(3).filter_map(|name|t.cast_photos.get(name)){
                if let Some(photo)=art.frame(p.ctx(),url,false){
                    let face=rect(left,buttons+8.,28.,28.);
                    p.circle_filled(face.center(),15.5,BG);
                    cover(p,&photo,face,14);
                    left+=21.;
                }
            }
            if left>start{left+=14.;}
            let actors=t.cast.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            let area=rect(left,buttons,x+limit-left,44.);
            line(p,area,&actors,body(13.5),rgb(0xd1d1d1));
            describe(ui,area,&actors,false);
        }
        // The large gap between Details and the arrows makes spatial
        // navigation pick an unrelated poster below the feature. Treat
        // the actions in the hero as a single keyboard row at both widths.
        if pages>1{
            let row: &[&str]=if upcoming{&["details","previous","next-feature"]}else{&["play","details","previous","next-feature"]};
            let focused=ui.memory(|m|m.focused());
            if let Some(i)=row.iter().position(|&name|focused==Some(ui.make_persistent_id(name))){
                let next=ui.input_mut(|input|{
                    if input.consume_key(Modifiers::NONE,eframe::egui::Key::ArrowLeft){Some(i.saturating_sub(1))}
                    else if input.consume_key(Modifiers::NONE,eframe::egui::Key::ArrowRight){Some((i+1).min(row.len()-1))}
                    else{None}
                });
                if let Some(n)=next{
                    ui.memory_mut(|m|m.move_focus(FocusDirection::None));
                    focus::request(row[n]);
                }
            }
        }
        if !upcoming{
            let symbol=if progress==0.&&kinno_windows::shuffle::mode(d,t).is_some(){Icon::Shuffle}else{Icon::Play};
            if click(ui,"play",rect(x-2.,buttons,main,h),&label,symbol,true,Tone::Primary){*out=Act::Choose(t.key(),index)}
            if click(ui,"details",rect(second,buttons,sec,h),"Details",Icon::Info,true,Tone::Neutral){
                *out=Act::Go(Page::Detail(t.key()))
            }
        }else if click(ui,"details",rect(x-2.,buttons,main,h),"Details",Icon::Info,true,Tone::Primary){
            *out=Act::Go(Page::Detail(t.key()))
        }
        if pages>1{
            let y=(r.top()+r.height()*0.44-22.).min(title.top()-51.).max(r.top()+navigation::HEIGHT+3.);
            let center=pos2(b.w*0.5,r.bottom()-if short{13.}else{18.});
            let count=format!("{} of {}",self.hero+1,pages);
            for (left,id,name,glyph,step) in [(true,"previous","Previous feature",Icon::Previous,pages-1),(false,"next-feature","Next feature",Icon::Next,1)]{
                let a=rect(if left{8.}else{b.w-52.},y,44.,44.);
                let response=hit(ui,id,a,&format!("{name}, {count}"),None);
                p.circle_filled(a.center(),19.,Color32::from_black_alpha(if response.hovered(){205}else{128}));
                icon(p,a.center(),19.,FG,glyph);
                if response.has_focus(){outline(p,a,22)}
                if response.clicked(){self.hero=(self.hero+step)%pages}
            }
            let mut left=center.x-(pages as f32*13.+10.)*0.5;
            for i in 0..pages{
                let active=i==self.hero;let width=if active{24.}else{7.};
                p.rect_filled(rect(left,center.y-3.5,width,7.),4,if active{FG}else{Color32::from_white_alpha(112)});
                left+=width+6.;
            }
        }
    }
}
fn missing(ui:&Ui)->Act{
    if head(ui,"Unavailable",None){return Act::Back}
    hint(ui,Bounds::get(ui).body(100.),"Title unavailable","Return and refresh the catalog.");
    Act::Idle
}
fn header(ui:&mut Ui,b:Bounds,label:&str,browse:bool)->bool{
    let target=match label{"Networks"=>"browse-networks".into(),"Genres"=>"browse-genres".into(),_=>format!("browse-{:?}",ui.next_auto_id())};
    if matches!(label,"Networks"|"Genres"){
        return selector::entry(ui,b,&target,tr(if label=="Networks"{"Browse Networks"}else{"Browse Genres"}))
    }
    row_heading(ui,b,tr(label),browse,&target)
}
pub(crate) fn row_heading(ui:&mut Ui,b:Bounds,label:&str,browse:bool,id:&str)->bool{
    let r=slot(ui,44.);
    let font=bold(if b.w<520.{16.}else{18.});
    let text=(text_width(ui.painter(),label,font.clone())+3.).min(b.inner()-32.);
    let area=rect(b.side,r.top(),text,44.);
    describe(ui,area,label,true);
    let hitbox=rect(b.side-3.,r.top()+1.,text+33.,42.);
    let resp=browse.then(||hit(ui,id,hitbox,&format!("{} {label}",tr("Browse")),None));
    let hot=resp.as_ref().is_some_and(|s|s.hovered()||s.has_focus());
    line(ui.painter(),area,label,font,if hot{FOCUS}else{FG});
    if let Some(resp)=resp{
        icon(ui.painter(),area.right_center()+vec2(13.,0.),15.,if hot{FOCUS}else{DIM},Icon::Next);
        if resp.has_focus(){outline(ui.painter(),hitbox,8)}
        resp.clicked()
    }else{false}
}
pub(crate) fn tabs(ui:&mut Ui,b:Bounds,id:&str,brand:Option<&Brand>,labels:&[&str],choice:&mut usize)->Option<usize>{
    let (mut activated,mut hint)=(false,None);
    let row=slot(ui,if brand.is_some(){54.}else{62.});
    horizontal(ui,id,rect(b.side-2.,row.top(),b.inner()+3.,row.height()-1.),|ui|{
        let mut faces=Vec::new();
        for (i,&name) in labels.iter().enumerate(){
            let name=if id=="genre"{tr(name)}else{name};
            let width=if brand.is_some(){143.}else{(text_width(ui.painter(),name,medium(15.))+39.).max(96.)};
            let (r,_)=ui.allocate_exact_size(vec2(width,46.),Sense::hover());
            let active=i==*choice;let resp=hit(ui,&format!("{id}-{i}"),r,name,Some(active));let p=ui.painter();
            if ui.is_rect_visible(r){
                if let Some(brand)=brand&&matches!(id,"network"|"genre"){
                    faces.push((i,r,resp.clone(),brand));
                    if resp.hovered()||hint.is_none()&&resp.has_focus(){hint=Some(i)}
                }else if id.starts_with("detail-tabs-"){
                    let hot=resp.hovered()||resp.has_focus();
                    if hot{p.rect_filled(r.shrink(2.),9,HOVER);}
                    center_line(p,r,name,medium(14.),if hot||active{FG}else{DIM});
                    if active{
                        p.rect_filled(rect(r.left()+12.,r.bottom()-2.,r.width()-24.,2.),1,FG);
                    }
                    if resp.has_focus(){outline(p,r,9)}
                }else{
                    let face=r.shrink2(vec2(2.,((r.height()-34.)*0.5).max(2.)));
                    button_face(p,face,&resp,if active{Tone::Selected}else{Tone::Neutral},8);
                    center_line(p,r,name,medium(13.5),if active||resp.hovered(){FG}else{rgb(0xd8d8d8)});
                    if resp.has_focus(){outline(p,face.expand(2.),10)}
                }
            }
            if resp.clicked(){*choice=i;activated=true;}
            if id=="network"{resp.on_hover_text(name);}
            ui.add_space(if brand.is_some(){4.}else{8.});
        }
        // Resolve the input first so exactly the newly selected brand lights up
        // on this frame, even when the previous tab occurs earlier in the strip.
        for (i,r,resp,brand) in faces{selector::tab(ui.painter(),r,&resp,brand,id=="network",i,i==*choice)}
    });
    if activated&&matches!(id,"network"|"genre"){
        ui.ctx().request_repaint();
        let height=68.+selector::size(b).y;
        let reveal=rect(b.side,row.top()-6.,b.inner(),height.min((ui.clip_rect().height()-12.).max(58.)));
        ui.scroll_to_rect(reveal,None);
    }
    hint
}
fn progress_bar(p:&Painter,r:Rect,pr:&Progress){
    if pr.duration_ms==0{return}
    let n=if pr.completed{1.}else{(pr.position_ms as f32/pr.duration_ms as f32).min(1.)};
    let margin=if r.height()<120.{9.}else{14.};let w=r.width()-2.*margin;let y=r.bottom()-if r.height()<120.{9.}else{14.};
    p.rect_filled(rect(r.left()+margin,y,w,3.),2,Color32::from_white_alpha(72));
    p.rect_filled(rect(r.left()+margin,y,w*n,3.),2,ACCENT);
}



pub(crate) fn token(t:&Title)->u64{
    use std::hash::{Hash,Hasher};
    let mut hash=std::hash::DefaultHasher::new();t.kind.hash(&mut hash);t.id.hash(&mut hash);hash.finish()
}
// Keep the next shelf fixed while a network or genre swaps placeholders for cards.
pub(crate) fn rail_height(card_height:f32)->f32 { card_height+21. }

#[allow(clippy::too_many_arguments)]
pub(crate) fn rail(ui:&mut Ui,art:&mut Art,b:Bounds,d:&Data,id:&str,items:&[&Title],landscape:bool,out:&mut Act){
    media_rail(ui,art,b,d,id,items,landscape,None,out)
}
#[allow(clippy::too_many_arguments)]
fn media_rail(ui:&mut Ui,art:&mut Art,b:Bounds,d:&Data,id:&str,items:&[&Title],landscape:bool,chart:Option<&[String]>,out:&mut Act){
    if items.is_empty(){
        let r=slot(ui,72.);
        line(ui.painter(),rect(b.side,r.top(),b.inner(),44.),"No titles here yet.",body(16.),DIM);
        return
    }
    // Continue Watching already resolves aliases using actual episode progress.
    // Charts keep their first ranked key, even if a later alias has better art.
    let unique;
    let items=if landscape{items}else{
        unique=catalog::distinct(ui.ctx(),d,items.to_vec(),if chart.is_some(){catalog::Keep::First}else{catalog::Keep::Best});
        &unique
    };
    let poster=landscape&&Key::WatchingStyle.value(d)=="Poster";
    let wide=landscape&&Key::WatchingStyle.value(d)=="Wide";
    let discovery=id.starts_with("net-")||id.starts_with("genre-items-");
    let style=CardStyle::read(d.active());
    let size=if discovery{selector::size(b)}else if landscape&&!poster{
        let w=if wide{(b.inner()*0.39).clamp(262.,415.)}else{(b.inner()*0.25).clamp(213.,286.)};
        vec2(w,w*if wide{0.446}else{0.558})
    }else{card_style::rail_size(b,style,poster)};
    let (width,height)=(size.x,size.y);
    let area=slot(ui,rail_height(height));
    // Use the outer clip (the horizontal scroll area's inner clip can be
    // empty just below the fold). Queue only one speculative card at a time.
    let view=ui.clip_rect();
    let warm=!landscape&&area.bottom()>=view.top()-64.&&area.top()<=view.bottom()+440.;
    if discovery{describe(ui,rect(b.side,area.top()+2.,b.inner(),22.),tr(if id.starts_with("net-"){"Network titles"}else{"Genre titles"}),true);}
    horizontal(ui,id,rect(b.side-4.,area.top(),b.inner()+4.,height+16.),|ui|{
        ui.add_space(4.);
        for &t in items.iter().take(if tmdb::home_enabled(d)&&!landscape{20}else{16}){
            // Resolve against the original positions. A missing or filtered
            // entry must not promote another show, or give rank 10 to #11.
            let number=if let Some(keys)=chart{
                let key=t.key();
                let Some(i)=keys.iter().take(10).position(|k|*k==key) else{continue};
                let space=width.min(height*0.70)*if i==9{0.88}else{0.55};
                Some((i+1,space))
            }else{None};
            let (raw,_)=ui.allocate_exact_size(vec2(width+number.map_or(0.,|(_,w)|w),height+8.),Sense::hover());
            let r=raw.shrink2(vec2(0.,4.));
            let screen=if landscape{"continue_watching"}else if id.starts_with("catalog-"){"collections"}else if matches!(id,"set"|"similar"){"details"}else{"home"};
            if warm&&art.can_prepare(1)&&!ui.is_rect_visible(r)
                &&r.right()>=b.side-4.&&r.left()<b.side+b.inner()+2.*width{
                let wide=discovery||style.landscape;
                let custom=posters::resolve(d.active(),t,screen,if wide{"landscape"}else{"poster"});
                let selected=kinno_windows::home_preferences::card(t,wide,style.clearlogo);
                art.prepare(custom.as_deref().or(selected.image).unwrap_or(&t.art),1);
            }
            let resp=media_card(ui,art,d,&format!("{id}-{:x}",token(t)),r,t,landscape,screen,number);
            if resp.secondary_clicked(){*out=Act::Save(t.key())}
            if resp.clicked(){
                let i=t.watching_index(d.active());
                let action=Key::WatchingAction.value(d);
                *out=if landscape&&action!="DETAILS"&&t.episodes.get(i).is_some_and(|ep|!ep.unavailable)
                    &&premiere(d,t,now()).is_none_or(|(date,_)|date<=now()){Act::Choose(t.key(),i)}
                    else{Act::Go(Page::Detail(t.key()))};
            }
            ui.add_space(if discovery{10.}else{14.});
        }
    });
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn card(ui:&Ui,art:&mut Art,d:&Data,id:&str,r:Rect,t:&Title,landscape:bool,screen:&str)->Response{
    media_card(ui,art,d,id,r,t,landscape,screen,None)
}
#[allow(clippy::too_many_arguments)]
fn media_card(ui:&Ui,art:&mut Art,d:&Data,id:&str,target:Rect,t:&Title,landscape:bool,screen:&str,number:Option<(usize,f32)>)->Response{
    let mut r=target;
    if let Some((_,space))=number{r.min.x+=space}
    let p=ui.painter();let profile=d.active();let watch=landscape;
    let landscape=watch&&Key::WatchingStyle.value(d)!="Poster";
    let continuing=watch||screen=="continue_watching";
    // Offscreen cards still participate in keyboard navigation and accessibility.
    // Only Continue Watching needs an episode lookup for its accessible name.
    let ep=continuing.then(||t.episodes.get(t.watching_index(profile))).flatten();
    let progress=ep.and_then(|e|t.episode_progress(profile,e));
    let compact=[tr(type_name(t)),&t.year].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join("  ·  ");
    let mut detail=compact.clone();
    if let Some(genre)=t.genres.first(){
        let complete=format!("{compact}  ·  {genre}");
        if text_width(p,&complete,body(13.))<=r.width(){detail=complete}
    }
    let mut status=String::new();
    let mut episode=None;
    let at=now();
    let debut=if continuing{premiere(d,t,at)}else{None};
    if continuing&&let Some(e)=ep{
        status=if e.unavailable{tr("Upcoming").into()}
            else if let Some(v)=progress&&v.duration_ms>0&&v.position_ms>0{format!("{} min left",v.duration_ms.saturating_sub(v.position_ms).div_ceil(60000))}
            else{tr("Up next").into()};
        let title=e.title.trim();
        if e.number>0&&!title.is_empty()&&!title.eq_ignore_ascii_case(t.name.trim())
            &&title!=e.id&&title!=e.code()&&title!=format!("Episode {}",e.number){
            episode=Some(title);
            detail=format!("{}  ·  {title}  ·  {status}",e.code());
        }else{
            detail=if e.number>0{format!("{}   ·   {status}",e.code())}else{status.clone()}
        }
    }
    if let Some((date,label))=debut{
        status=tr(label).into();
        let raw=t.episodes.iter().find(|v|v.season==1&&v.number==1)
            .map(|v|v.released.as_str()).filter(|s|kinno_windows::providers::release_time(s)==Some(date))
            .unwrap_or(&t.released);
        let day=if raw.len()==10{details::release_date(raw)}
            else{details::release_date(&kinno_windows::guide::calendar_day((date/1000) as i64))};
        episode=None;
        detail=format!("{}  ·  {day}",status);
    }
    let name=if watch&&t.name==t.id&&t.id.starts_with("tt"){tr(type_name(t))}else{t.name.as_str()};
    let label=if let Some((rank,_))=number{format!("#{rank}, {name}, {detail}")}else{format!("{name}, {detail}")};
    let resp=hit(ui,id,target,&label,None);
    if !ui.is_rect_visible(target){return resp}
    let ep=if continuing{ep}else{t.episodes.get(t.resume_index(profile))};
    let progress=if continuing{progress}else{ep.and_then(|e|t.episode_progress(profile,e))};
    let discovery=id.starts_with("net-")||id.starts_with("genre-items-");
    let mut style=CardStyle::read(profile);
    let wide_title=style.landscape;
    style.landscape=if watch{landscape}else{discovery||style.landscape};
    style.hide_labels&=!watch;
    let labels=if landscape||style.hide_labels&&!discovery{0.}else if style.landscape{30.}else{61.};
    // At minimum window height the whole result has to fit between the
    // fixed filters and the bottom edge. Keep its title next to the art.
    let compact_result=id.starts_with("card-")&&r.height()==RESULT_LINE;
    let art_r=if compact_result{
        if resp.hovered()||resp.has_focus(){p.rect_filled(r,8,HOVER);}
        rect(r.left()+5.,r.top()+3.,if style.landscape{106.}else{44.},r.height()-6.)
    }else{rect(r.left(),r.top(),r.width(),r.height()-labels)};
    if let Some((rank,space))=number{
        card_style::rank(p,art_r,rank,space,resp.has_focus()||resp.hovered());
    }
    let radius=style.corners.min(art_r.width().min(art_r.height()) as i32/2).min(240) as u8;
    let custom=posters::resolve(profile,t,screen,if style.landscape{"landscape"}else{"poster"});
    if landscape{
        let still=ep.filter(|ep|ep.number>0&&!ep.art.is_empty()&&Key::EpisodeArt.on(d));
        let key=still.map_or(t.art.as_str(),|e|e.art.as_str());
        let blur=still.is_some()&&Key::Blur.on(d)&&progress.is_none_or(|v|v.position_ms==0);
        let concealed;
        let key=if blur&&!key.is_empty(){concealed=format!("spoiler:{key}");concealed.as_str()}else{key};
        let animate=card_style::motion(style,&resp);
        let custom=custom.map(|url|if blur{format!("spoiler:{url}")}else{url})
            .and_then(|url|art.frame(p.ctx(),&url,animate));
        let image=custom.or_else(||art.frame(p.ctx(),key,animate)).or_else(||{
            if !key.is_empty()&&!art.card_failed(key){return None}
            let fallback=if still.is_some()&&!t.art.is_empty(){&t.art}else{&t.poster};
            if fallback.is_empty(){return None}
            if blur{art.frame(p.ctx(),&format!("spoiler:{fallback}"),false)}
            else{art.frame(p.ctx(),fallback,animate)}
        });
        if let Some(texture)=image{
            cover(p,&texture,art_r,radius);
        }else{Art::placeholder(p,art_r,"",radius)}
    }else{
        card_style::artwork(art,p,art_r,radius,t,style,&resp,custom.as_deref(),wide_title);
    }
    let surface=if watch||screen=="continue_watching"{Surface::ContinueWatching}else{Surface::Posters};
    let depth=Depth::read(profile);
    card_style::depth(p,art_r,radius,depth,surface);
    if compact_result{
        let left=art_r.right()+12.;
        let width=r.right()-left-14.;
        line(p,rect(left,r.center().y-21.,width,22.),name,medium(14.5),FG);
        line(p,rect(left,r.center().y+2.,width,20.),&detail,body(13.),DIM);
    }else if landscape{
        let top=r.top()+r.height()*0.17;
        finish(p,rect(r.left(),top,r.width(),r.bottom()-top),radius,CLEAR,Color32::from_black_alpha(249),CLEAR);
        let c=art_r.left_top()+vec2(26.,26.);
        let upcoming=ep.is_some_and(|e|e.unavailable)||debut.is_some_and(|(date,_)|date>at);
        let action=if upcoming{Icon::Clock}else if Key::WatchingAction.value(d)=="DETAILS"{Icon::Info}else{Icon::Play};
        if episode.is_some()||debut.is_some(){
            let width=(text_width(p,&status,medium(12.))+41.).min(r.width()-22.);
            let badge=rect(c.x-15.,c.y-15.,width,30.);
            p.rect_filled(badge,15,Color32::from_black_alpha(190));
            line(p,rect(c.x+9.,badge.top(),width-34.,30.),&status,medium(12.),FG);
        }else{
            p.circle_filled(c,15.,if resp.hovered(){ACCENT}else{Color32::from_black_alpha(156)});
            p.circle_stroke(c,14.5,Stroke::new(1.,Color32::from_white_alpha(50)));
        }
        if (episode.is_some()||debut.is_some())&&resp.hovered(){p.circle_filled(c,10.,ACCENT);}
        icon(p,c,if action==Icon::Play{15.}else{17.},if resp.hovered(){INK}else{FG},action);
        line(p,rect(r.left()+14.,r.bottom()-73.,r.width()-28.,26.),name,medium(if r.width()>=246.{17.}else{16.}),FG);
        let meta=rect(r.left()+14.,r.bottom()-46.,r.width()-28.,21.);
        if let Some((date,_))=debut{
            line(p,meta,&details::release_date(&kinno_windows::guide::calendar_day((date/1000) as i64)),body(14.),FOCUS);
        }else if let (Some(title),Some(e))=(episode,ep){
            let code=e.code();
            let offset=text_width(p,&code,medium(13.))+9.;
            line(p,meta,&code,medium(13.),FOCUS);
            line(p,rect(meta.left()+offset,meta.top(),meta.width()-offset,meta.height()),title,body(14.),FG);
        }else{line(p,meta,&detail,body(14.),FG)}
    }else if !style.hide_labels&&let (Some(title),Some(e))=(episode,ep){
        if style.landscape{
            finish(p,rect(art_r.left(),art_r.center().y,art_r.width(),art_r.height()/2.),radius,CLEAR,Color32::from_black_alpha(245),CLEAR);
            line(p,rect(r.left()+10.,art_r.bottom()-40.,r.width()-20.,21.),&format!("{}  ·  {status}",e.code()),body(13.),FG);
            line(p,rect(r.left(),art_r.bottom()+4.,r.width(),22.),&format!("{name}  ·  {title}"),medium(15.),FG);
        }else{
            line(p,rect(r.left(),art_r.bottom()+3.,r.width(),21.),name,medium(16.),FG);
            line(p,rect(r.left(),art_r.bottom()+24.,r.width(),18.),title,body(14.),FG);
            line(p,rect(r.left(),art_r.bottom()+43.,r.width(),18.),&format!("{}  ·  {status}",e.code()),body(13.),DIM);
        }
    }else if style.landscape&&!style.hide_labels{
        line(p,rect(r.left(),art_r.bottom()+4.,r.width(),22.),name,body(15.5),if resp.hovered(){Color32::WHITE}else{rgb(0xf5f0e6)});
    }else if !style.hide_labels{
        line(p,rect(r.left(),art_r.bottom()+7.,r.width(),24.),name,medium(14.),FG);
        let caption=if !continuing&&media_type(t)>0{
            card_style::type_badge(p,art_r,radius,tr(type_name(t)));
            [t.year.as_str(),t.genres.first().map_or("",String::as_str)].into_iter()
                .filter(|s|!s.is_empty()).collect::<Vec<_>>().join("  ·  ")
        }else{detail.clone()};
        if !caption.is_empty(){line(p,rect(r.left(),art_r.bottom()+29.,r.width(),19.),&caption,body(12.5),DIM);}
    }
    if let Some(v)=progress{
        if discovery&&v.completed{
            let at=art_r.right_top()+vec2(-16.,16.);
            p.circle_filled(at,10.,rgb(0x794128));
            icon(p,at,11.,FG,Icon::Check);
        }else{progress_bar(p,art_r,v)}
    }
    if resp.hovered()||!discovery&&!depth.applies(surface){
        p.rect_stroke(art_r,radius,if resp.hovered(){Stroke::new(1.7,FG)}else{Stroke::new(1.,HAIRLINE)},StrokeKind::Inside);
    }
    if resp.has_focus(){
        if compact_result { outline(p,r,8) }
        else if number.is_some() && !p.clip_rect().contains_rect(art_r.expand(3.)) { outline(p,art_r,radius) }
        else { outline(p,art_r.expand(3.),radius+3) }
    }
    if resp.hovered()||resp.has_focus(){card_style::preview(&resp,style,t,&detail,profile.saved.contains(&t.key()))}
    resp
}
const RESULT_LINE:f32=68.;

fn small_results(b:Bounds,y:f32,style:CardStyle)->bool{
    b.body(y).height()<240.&&!style.hide_labels
}
// Keep the highest ranked match first, including Enter from the text field.
// Every result is reachable, including non-film catalogs and local files.
fn search_results(ui:&mut Ui,art:&mut Art,d:&Data,b:Bounds,y:f32,items:&[&Title],query:&str)->Act{
    let mut action=Act::Idle;
    let group=|t:&Title|match media_type(t){1=>0,2=>1,_=>2};
    let mut groups=[0,1,2];
    groups.swap(0,group(items[0]));
    let style=CardStyle::read(d.active());
    let size=if small_results(b,y,style){vec2((b.inner()-12.).min(324.),RESULT_LINE)}else{card_style::rail_size(b,style,false)};
    let key=Id::new(("results",d.active_slot,query));
    vertical(ui,&format!("{key:?}"),b.body(y),|ui|{
        for g in groups{
            let mut titles=items.iter().copied().filter(|t|group(t)==g).peekable();
            if titles.peek().is_none(){continue}
            let label=tr(["Movies","Series","Other"][g]);
            let title=slot(ui,40.);
            describe(ui,title,label,true);
            line(ui.painter(),title,label,bold(18.),FG);
            let row=slot(ui,size.y+23.);
            horizontal(ui,&format!("results-{g}"),rect(b.side-4.,row.top(),b.inner()+4.,size.y+14.),|ui|{
                ui.add_space(4.);
                for t in titles{
                    let (r,_)=ui.allocate_exact_size(size+vec2(0.,8.),Sense::hover());
                    let response=card(ui,art,d,&format!("card-{:x}",token(t)),r.shrink2(vec2(0.,4.)),t,false,"search");
                    if response.clicked(){action=Act::Remember(t.key())}
                    if response.secondary_clicked(){action=Act::Save(t.key())}
                    ui.add_space(14.);
                }
            });
        }
    });
    focus::fallback_missing_card(ui.ctx(),"find");
    action
}
impl Browse{
    fn explore(ui:&mut Ui,b:Bounds,d:&Data,choice:Explore,list:&mut Vec<&Title>,y:&mut f32)->Act{
        let Explore{source,media,order,..}=choice;
        // Use Kinno's existing discovery sheets so the filter, paging, age
        // policy and provider replacements are identical to the Home routes.
        let mut action=Act::Idle;
        let available=|i:usize|tmdb::home_enabled(d)||d.active().shelves.iter().any(|s|!s.hidden&&!s.duplicate&&s.discovery==Some(i));
        if source.is_some_and(|n|!available(n)){
            return Act::Go(Page::Explore(Explore{source:None,page:0,..choice}))
        }
        if let Some(i)=explore_controls::types(ui,b,*y,media){
            let source=source.filter(|&n|i==0||SHELVES[n].3==["","movie","series"][i]);
            action=Act::Go(Page::Explore(Explore{media:i,source,page:0,..choice}));
        }
        if explore_controls::sort(ui,b,*y,order){
            action=Act::Go(Page::Explore(Explore{order:(order+1)%3,page:0,..choice}));
        }
        *y+=42.;
        if (0..SHELVES.len()).any(|n|available(n)&&(media==0||SHELVES[n].3==["","movie","series"][media])){
            horizontal(ui,"discovery-sheets",rect(b.side-4.,*y,b.inner()+4.,42.),|ui|{
                ui.add_space(4.);
                for i in std::iter::once(None).chain((0..SHELVES.len()).map(Some)){
                    let label=if let Some(n)=i{
                        if !available(n)||media!=0&&SHELVES[n].3!=["","movie","series"][media]{continue}
                        tr(SHELVES[n].1)
                    }else{tr("All titles")};
                    if explore_controls::category(ui,i,label,source==i)&&source!=i{
                        action=Act::Go(Page::Explore(Explore{source:i,page:0,..choice}))
                    }
                    ui.add_space(7.);
                }
            });
            *y+=48.;
        }
        list.retain(|t|kind_matches(t,media));
        match order{
            1=>list.sort_by_cached_key(|t|t.name.to_lowercase()),
            2=>list.sort_by_key(|t|std::cmp::Reverse(&t.year)),
            _=>{}
        }
        action
    }
    fn discovery_footer(&mut self,ui:&mut Ui,d:&Data,page:&Page,status:&Status,shown:usize,action:&mut Act){
        if let Some(section)=crate::metadata::section(page){self.discovery.more(ui,d,section)}
        if status.busy||status.error.is_some(){return}
        let more=|ui:&mut Ui,id:&str|{
            let r=slot(ui,66.);
            text_button(ui,id,rect(r.center().x-80.,r.top(),160.,46.),"Show more",Tone::Neutral)
        };
        if let Page::BoxSet(key)=page&&let Some(set)=d.active().boxes.get(key)&&set.more&&more(ui,"more-box"){
            *action=Act::BoxMore(set.next)
        }
        let shelf=match page{
            Page::Catalog(id)=>d.active().shelves.iter().find(|s|&s.id==id),
            Page::Shelf(i)|Page::Explore(Explore{source:Some(i),..}) if !matches!(i,3|4)||shown<10=>
                d.active().shelves.iter().find(|s|!s.hidden&&!s.duplicate&&s.discovery==Some(*i)
                    &&(!matches!(i,3|4)||s.titles.len()<10)),
            _=>None
        };
        if let Some(s)=shelf&&s.more&&more(ui,"more-titles"){*action=Act::More(s.id.clone(),s.skip)}
    }
    pub fn grid(&mut self,ui:&mut Ui,brand:&Brand,art:&mut Art,d:&Data,page:&Page,status:&Status)->Act{
        let b=Bounds::media(ui);
        let mut action=top(ui,brand,art,d,page.clone());
        if !matches!(action,Act::Idle){return action}
        let heading=match page{
            Page::Network(i)=>NETWORKS[*i].1,Page::Genre(i)=>tr(GENRES[*i].1),
            Page::Shelf(i) if *i<SHELVES.len()=>tr(SHELVES[*i].1),
            Page::Catalog(id)=>d.active().shelves.iter().find(|s|&s.id==id).map_or("Catalog",|s|s.title.as_str()),
            Page::BoxSet(k)=>find(d,k).map_or("Collection",|t|&t.name),
            Page::WatchList=>tr("Continue Watching"),Page::Upcoming=>tr("Upcoming"),Page::Folder(name)=>name,Page::Open=>tr("On this PC"),
            Page::Library=>tr("Library"),Page::Explore(_)=>tr("Explore"),_=>tr("Search")
        };
        let search_mode=*page==Page::Search;let library=*page==Page::Library;
        let explore=matches!(page,Page::Explore(_));
        let inline=search_mode.then(||navigation::search_field(b)).flatten();
        let mut y=navigation::HEIGHT+5.;
        if explore{
            describe(ui,rect(b.side,y,b.inner(),42.),heading,true);
        }else if !search_mode{
            let reserve=if library{if b.w>775.{447.}else{161.}}else if matches!(page,Page::Folder(_)|Page::Open){165.}else{0.};
            let r=rect(b.side,y,(b.inner()-reserve).max(72.),46.);
            describe(ui,r,heading,true);
            line(ui.painter(),r,heading,bold(if b.w>=600.{24.}else{21.}),FG);
        }
        if let Page::Folder(name)=page&&d.active().folders.get(name).is_some_and(|items|!items.is_empty()){
            let wide=b.w>495.;
            let width=if wide{153.}else{48.};
            if click(ui,"edit-titles",rect(b.end-width,y,width,46.),"Edit titles",Icon::Plus,wide,Tone::Neutral){return Act::Go(Page::PickTitles(name.clone()))}
        }
        if library{
            let large=b.w>775.;let width=if large{143.}else{47.};
            for (i,(ico,id,label,go)) in [(Icon::Clock,"history-all","History",Page::History),(Icon::Download,"downloads","Downloads",Page::Downloads),(Icon::Folder,"collections","Collections",Page::Collections)].into_iter().enumerate(){
                if click(ui,id,rect(b.end-(3-i)as f32*(width+5.),y,width,46.),label,ico,large,Tone::Neutral){return Act::Go(go)}
            }
        }
        if *page==Page::Open&&click(ui,"open",rect(b.end-136.,y,136.,46.),"Open file",Icon::Folder,true,Tone::Primary){return Act::File}
        if !search_mode&&!explore{y+=53.}
        let mut list=if *page==Page::Open{title_list(d,&Page::Home,0)}else{title_list(d,page,0)};
        let mut enter=false;
        if search_mode||library{
            let value=if search_mode{&mut self.query}else{&mut self.filter};
            let changed;
            (changed,enter)=search(ui,"find",inline.unwrap_or_else(||rect(b.side,y,b.inner(),44.)),value,
                if library{"Filter library"}else if inline.is_some(){tr("Search")}else{tr("Search by title, genre or network")});
            if library&&changed{self.library_page=0}
            if inline.is_none(){y+=54.}
            let q=value.trim().to_lowercase();
            if search_mode&&q.is_empty(){
                vertical(ui,"history",b.body(y),|ui|{
                    if Key::History.on(d)&&!d.active().history.is_empty(){
                        let r=slot(ui,56.);
                        line(ui.painter(),r,tr("Recent searches"),medium(17.),FG);
                        if text_button(ui,"clear-all",rect(r.right()-101.,r.top()+4.,98.,46.),"Clear all",Tone::Quiet){action=Act::Go(Page::ClearHistory)}
                        let mut seen=std::collections::HashSet::new();
                        for (n,text) in d.active().history.iter().enumerate(){
                            if !seen.insert(catalog::search_key(text)){continue}
                            let r=slot(ui,54.);
                            if click(ui,&format!("forget-{n}"),rect(r.right()-44.,r.top()+5.,44.,44.),"Remove search",Icon::Close,false,Tone::Quiet){action=Act::Forget(n)}
                            if row(ui,&format!("history-{n}"),rect(r.left(),r.top(),r.width()-52.,r.height()),text,"",Some(Icon::Clock),None).clicked(){*value=text.clone();focus::request("find");}
                        }
                    }else{
                        note(ui,"Search your connected catalogs and files on this PC.",DIM);
                        let r=slot(ui,52.);
                        if click(ui,"add-catalog",rect(r.left(),r.top(),178.,46.),"Add a catalog",Icon::Plus,true,Tone::Neutral){action=Act::Go(Page::Addons)}
                    }
                });
                return action
            }
            if !q.is_empty(){
                list.retain(|t|{
                    let hay=format!("{} {} {}",t.name,t.genres.join(" "),t.networks.join(" ")).to_lowercase();
                    q.split_whitespace().all(|word|hay.contains(word))
                });
                list.sort_by_key(|t|!t.name.to_lowercase().starts_with(&q));
                if search_mode&&value.trim()==status.query{
                    // Include all current hit IDs before collapsing. A hit with
                    // an existing key can be the only evidence linking two cards.
                    list.extend(d.active().hits.iter().filter(|t|visible(d,t)));
                }
            }
        }
        if library{
            let filters=["All","Movies","Series"];
            let mut x=b.side;
            for (n,name) in filters.iter().enumerate(){
                let width=if n==0{56.}else{76.};
                if text_button(ui,&format!("filter-{n}"),rect(x,y,width,44.),name,if self.library_media==n{Tone::Selected}else{Tone::Quiet}){self.library_media=n;self.library_page=0}
                x+=width+4.;
            }
            let labels=["Latest","A–Z","Recent","Year"];
            if text_button(ui,"order",rect(b.end-94.,y,94.,44.),labels[self.order],Tone::Neutral){self.order=(self.order+1)%labels.len();self.library_page=0}
            list.retain(|t|kind_matches(t,self.library_media));
            match self.order{
                0=>list.sort_by_cached_key(|t|std::cmp::Reverse(d.active().replica.added.get(&t.key()).copied().unwrap_or_default())),
                3=>list.sort_by_key(|t|std::cmp::Reverse(&t.year)),
                1=>list.sort_by_key(|t|t.name.to_lowercase()),
                2=>list.sort_by_key(|t|std::cmp::Reverse(t.episodes.iter().filter_map(|e|t.episode_progress(d.active(),e).map(|pr|pr.updated_ms)).max())),
                _=>{}
            }
            y+=57.;
        }
        if let Page::Explore(source)=page{
            let next=Self::explore(ui,b,d,*source,&mut list,&mut y);
            if !matches!(next,Act::Idle){action=next}
            if source.source.is_none()&&list.is_empty()&&self.discovery.prepare_explore(ui,d,source.media){
                line(ui.painter(),rect(b.side,y,b.inner(),36.),tr("Loading titles…"),body(14.),DIM);
                return action
            }
        }
        if !matches!(page,Page::WatchList|Page::Upcoming){
            list=catalog::distinct(ui.ctx(),d,list,catalog::Keep::Best);
        }
        if let Some(section)=crate::metadata::section(page)&&tmdb::home_enabled(d)&&!section.replaced(d.active()){
            let mut area=ui.new_child(UiBuilder::new().max_rect(rect(b.side-4.,y,b.inner()+8.,0.)));
            self.discovery.status(&mut area,d,section);
            if area.min_rect().height()>0.{
                y=area.min_rect().bottom()+5.;
                if list.is_empty()||y>=b.h-55.{return action}
            }
        }
        if (search_mode||matches!(page,Page::Shelf(_)|Page::Explore(Explore{source:Some(_),..})|Page::Catalog(_)|Page::BoxSet(_)))&&(status.busy||status.error.is_some()){
            let mut area=ui.new_child(UiBuilder::new().max_rect(rect(b.side,y,b.inner(),110.)));
            status.set(&mut action,&mut area,if search_mode{"Searching providers…"}else{"Loading titles…"});
            y=area.min_rect().bottom()+6.;
            if y>=b.h-55.||list.is_empty(){return action}
        }
        if list.is_empty(){
            if library{
                focus::fallback_missing_card(ui.ctx(),"find");
                let empty=d.active().saved.is_empty();
                vertical(ui,"library-empty",b.body(y),|ui|{
                    let a=slot(ui,48.);
                    line(ui.painter(),a,if empty{"Save something for later"}else{"No matching titles"},bold(23.),FG);
                    note(ui,if empty{"Save a film or series from Details to keep it here."}else{"Clear the filter or check a different media type."},DIM);
                    let r=slot(ui,66.);
                    if empty{
                        if click(ui,"library-search",rect(r.left(),r.top()+5.,139.,46.),"Search",Icon::Search,true,Tone::Primary){action=Act::Go(Page::Search)}
                        if click(ui,"library-open",rect(r.left()+150.,r.top()+5.,154.,46.),"Open file",Icon::Folder,true,Tone::Neutral){action=Act::File}
                    }else if text_button(ui,"library-clear",rect(r.left(),r.top()+5.,155.,46.),"Clear filters",Tone::Neutral){
                        self.filter.clear();self.library_media=0;self.library_page=0;focus::request("find")
                    }
                });
            }else if let Page::Folder(name)=page{
                vertical(ui,"personal-empty",b.body(y),|ui|{
                    let r=slot(ui,51.);line(ui.painter(),r,"Choose your first title",bold(22.),FG);
                    note(ui,"Add several titles at once from Library and the catalogs you’ve loaded.",DIM);
                    let r=slot(ui,64.);
                    if click(ui,"choose-titles",rect(r.left(),r.top()+6.,170.,48.),"Pick titles",Icon::Plus,true,Tone::Primary){action=Act::Go(Page::PickTitles(name.clone()))}
                });
            }else if matches!(page,Page::Explore(_)|Page::Shelf(_)|Page::Network(_)|Page::Genre(_)|Page::Catalog(_)|Page::BoxSet(_)){
                vertical(ui,"empty-grid",b.body(y),|ui|{
                    note(ui,"No titles match this selection.",DIM);
                    self.discovery_footer(ui,d,page,status,0,&mut action)
                });
            }else{hint(ui,b.body(y),"No results","Try a shorter search or refresh your add-ons.");}
            return action
        }
        if search_mode{
            if enter{return Act::Remember(list[0].key())}
            return search_results(ui,art,d,b,y,&list,&self.query)
        }
        let compact=small_results(b,y,CardStyle::read(d.active()));
        let gutter=15.;
        let (cols,w,h)=if compact{
            let count=(b.inner()/374.).floor().max(1.);
            (count as usize,(b.inner()-9.-(count-1.)*gutter)/count,RESULT_LINE)
        }else{grid_metrics(b,d)};
        let mut previous=false;let mut more=false;
        let mut index=0;
        let seed=if library||explore{
            let wanted=if let Page::Explore(filter)=page{filter.page}else{self.library_page};
            index=wanted.min((list.len()-1)/60);
            let from=index*60;
            previous=from>0;more=list.len()>from+60;
            list=list.into_iter().skip(from).take(60).collect();
            if library{
                self.library_page=index;
                if enter{return Act::Go(Page::Detail(list[0].key()))}
                format!("grid-library-{}-{}-{}-{}",index,self.filter,self.library_media,self.order)
            }else{format!("grid-{:?}",page)}
        }else{format!("grid-{:?}",page)};
        let change_page=|n,library_page:&mut usize|{
            if let Page::Explore(filter)=page{Act::Go(Page::Explore(Explore{page:n,..*filter}))}
            else{*library_page=n;Act::Idle}
        };
        vertical(ui,&seed,b.body(y),|ui|{
            let style=CardStyle::read(d.active());
            if previous{
                let r=slot(ui,58.);if text_button(ui,"library-prev",rect(r.left(),r.top(),170.,46.),"Previous titles",Tone::Neutral){action=change_page(index-1,&mut self.library_page);focus::request(if explore{"explore-all"}else{"find"})}
            }
            for set in list.chunks(cols){
                let r=slot(ui,h+if compact||explore{10.}else{24.});
                // Warm only the next grid row after visible posters have queued.
                if explore&&r.top()>=ui.clip_rect().bottom()&&r.top()<ui.clip_rect().bottom()+r.height(){
                    for t in set{
                        if !art.can_prepare(2){break}
                        let image=kinno_windows::home_preferences::card(t,style.landscape,style.clearlogo);
                        art.prepare(image.image.unwrap_or(&t.art),2);
                    }
                }
                for (i,t) in set.iter().enumerate(){
                    let r=rect(r.left()+i as f32*(w+gutter),r.top()+5.,w,h);
                    let screen=match page{
                        Page::Library|Page::PickTitles(_)=>"library",
                        Page::WatchList|Page::Upcoming=>"continue_watching",Page::Folder(_)|Page::BoxSet(_)=>"collections",_=>"home"
                    };
                    let resp=card(ui,art,d,&format!("card-{:x}",token(t)),r,t,false,screen);
                    if resp.clicked(){action=Act::Go(Page::Detail(t.key()))}
                    if resp.secondary_clicked(){action=Act::Save(t.key())}
                }
            }
            if library{focus::fallback_missing_card(ui.ctx(),"find")}
            if more{
                let r=slot(ui,66.);if text_button(ui,"library-more",rect(r.left(),r.top(),168.,46.),"More titles",Tone::Neutral){action=change_page(index+1,&mut self.library_page);focus::request("library-prev")}
            }
            if !more{self.discovery_footer(ui,d,page,status,list.len(),&mut action)}
        });
        action
    }
}
