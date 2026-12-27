//! Live TV and Sports share one profile-owned guide. The screen keeps only
//! the filtered row indices, input drafts and cancellable background jobs.
use std::sync::Arc;
use eframe::egui::*;
use kinno_windows::{focus,guide::{self,Channel,Feed,Kind,Snapshot},sports::{self,Interests,Matches},model::Data,prefs::Key as Pref,storage::{Store,Result},tasks::{Pool,Ticket},theme::*};
use crate::{nav::{Act,Page},widgets::*,art::Art};
mod setup;
mod stations;
mod events;
#[derive(Copy,Clone,Default,PartialEq,Eq)]
enum View{#[default]Stations,Filters,Management,Form,Add,Remove(usize),Clear,Guide,Programme(usize,usize),Events,Preferences}
impl View{
    fn start(self)->&'static str{
        match self{
            Self::Stations=>"channel-search",Self::Filters=>"group-all",Self::Management=>"add-feed",
            Self::Add=>"feed-0",Self::Form=>"feed-name",Self::Remove(_)|Self::Clear=>"keep",
            Self::Guide=>"now",Self::Programme(..)=>"watch-channel",Self::Events=>"interests",Self::Preferences=>"interest-Soccer"
        }
    }
}
#[derive(Clone,PartialEq,Default)]
enum Filter{#[default]All,Favorites,Recent,Group(String)}
impl Filter{fn label(&self)->&str{match self{Self::All=>"All channels",Self::Favorites=>"Favourites",Self::Recent=>"Recent",Self::Group(g)=>g}}}
enum Change{
    No,Back,Open(View),Edit(Option<usize>,Kind),Toggle(usize),Remove(usize),Star(usize),Refresh,
    Filter(Filter),Submit,Play(usize),Cancel,SaveInterests,Clear,Layout,File,Auto
}
#[derive(Default)]
pub struct Live{
    view:View,route:Option<Page>,stack:Vec<(View,Option<String>)>,snapshot:Arc<Snapshot>,
    loaded_key:String,loading:Option<Ticket<Snapshot>>,verifying:Option<Ticket<guide::Verified>>,tuning:Option<Ticket<Channel>>,
    matching:Option<Ticket<Matches>>,matches:Matches,sports_key:String,
    draft:Feed,edit:Option<usize>,error:String,choice:Interests,area:u8,team:String,query:String,filter:Filter,
    visible:Vec<usize>,favourite_count:usize,recent_count:usize,last_recent:Vec<String>,last_minute:i64,
    groups:std::collections::BTreeMap<String,usize>,terms:Vec<String>,
    current:Option<usize>,offset:i64,screen:usize,event_search:String,
}
impl Live{
    fn open(&mut self,view:View,d:&Data){
        if view==self.view{return}
        if view==View::Preferences{self.choice=d.active().sports.clone();self.team.clear();self.area=0}
        if view==View::Guide{self.offset=0}
        self.stack.push((self.view,focus::anchor()));
        self.view=view;self.error.clear();focus::request(view.start())
    }
    fn cancel(&mut self){self.verifying=None;self.tuning=None;self.error.clear()}
    pub fn back(&mut self)->bool{
        if self.verifying.is_some()||self.tuning.is_some(){self.cancel();focus::request(self.view.start());return true}
        self.error.clear();
        if let Some((page,id))=self.stack.pop(){
            self.view=page;focus::request(id.unwrap_or_else(||page.start().into()));return true
        }
        if self.view==View::Stations&&!self.query.is_empty(){self.query.clear();self.visible.clear();focus::request("channel-search");return true}
        false
    }
    pub fn return_target(&self)->Option<String>{
        self.current.and_then(|n|match self.view{
            View::Stations=>Some(format!("channel-{n}")),View::Guide=>Some(format!("tune-{n}")),_=>None
        })
    }
    pub fn deactivate(&mut self){if self.route.take().is_none(){return}self.loading=None;self.tuning=None;self.verifying=None;self.matching=None;self.sports_key.clear();self.draft=Feed::default()}
    fn refresh(&mut self,ctx:&Context,store:&Store,pool:&Pool,force:bool){
        self.start_load(ctx,store,pool,force,None)
    }
    fn start_load(&mut self,ctx:&Context,store:&Store,pool:&Pool,force:bool,verified:Option<guide::Verified>){
        let d=store.data();let s=d.active();let detect=Pref::Epg.on(d);
        self.loaded_key=guide::signature(&s.feeds,detect);
        let feeds=s.feeds.clone();let slot=s.slot;let root=store.root().to_owned();
        self.error.clear();self.loading=Some(pool.submit(ctx,move|_,active|guide::load(&root,slot,&feeds,detect,force,active,verified)));
    }
    fn refresh_matches(&mut self,ctx:&Context,pool:&Pool,d:&Data){
        let p=&d.active().sports;
        if !p.completed{return}
        let now=guide::seconds();let key=format!("{}-{}",now/60,serde_json::to_string(p).unwrap_or_default());
        if key!=self.sports_key{
            self.sports_key=key;
            let g=self.snapshot.clone();let pref=p.clone();
            self.matching=Some(pool.submit(ctx,move|_,token|sports::select(&g,&pref,now,token)));
        }
    }
    fn install(&mut self,g:Snapshot,store:&mut Store)->Result<()>{
        let a=g.aliases(store.data().active());
        if !a.is_empty(){
            store.edit(|d|{
                let p=d.active_mut();
                for (from,to) in a{
                    if p.favourites.remove(&from){p.favourites.insert(to.clone());}
                    for s in &mut p.recent{if *s==from{*s=to.clone()}}
                }
                let mut seen=std::collections::HashSet::new();p.recent.retain(|v|seen.insert(v.clone()));Ok(())
            })?;
        }
        self.matches=Matches::default();self.matching=None;self.sports_key.clear();
        let target=self.current.and_then(|i|self.snapshot.channels.get(i));
        self.current=target.and_then(|t|g.channels.iter().position(|c|c.id==t.id));
        if let View::Programme(i,j)=self.view{
            let original=self.snapshot.channels.get(i).and_then(|ch|self.snapshot.schedule(&ch.id).get(j).map(|s|(&ch.id,s.start)));
            let found=original.and_then(|(id,start)|{
                let station=g.channels.iter().position(|c|c.id==*id)?;
                Some(View::Programme(station,g.schedule(id).iter().position(|s|s.start==start)?))
            });
            if let Some(view)=found{self.view=view}else{self.back();}
        }
        self.snapshot=Arc::new(g);self.groups.clear();self.terms.clear();
        self.favourite_count=0;
        let profile=store.data().active();
        for ch in &self.snapshot.channels{
            if !ch.group.is_empty(){*self.groups.entry(ch.group.clone()).or_default()+=1}
            if profile.favourites.contains(&ch.id){self.favourite_count+=1}
            self.terms.push(ch.searchable())
        }
        if let Filter::Group(group)=&self.filter&&!self.groups.contains_key(group){self.filter=Filter::All}
        self.refresh_recent(store.data());
        self.rebuild(store.data());Ok(())
    }
    fn refresh_recent(&mut self,d:&Data){
        self.last_recent.clone_from(&d.active().recent);
        let ids=self.last_recent.iter().collect::<std::collections::HashSet<_>>();
        self.recent_count=if ids.is_empty(){0}else{self.snapshot.channels.iter().filter(|c|ids.contains(&c.id)).count()};
    }
    fn rebuild(&mut self,d:&Data){
        let tokens=self.query.trim().to_lowercase();
        let p=d.active();let g=&self.snapshot;let now=guide::seconds();
        self.last_minute=now/60;
        self.visible=g.channels.iter().enumerate().filter(|(i,ch)|{
            let included=match &self.filter{
                Filter::All=>true,Filter::Favorites=>p.favourites.contains(&ch.id),
                Filter::Recent=>p.recent.contains(&ch.id),Filter::Group(group)=>ch.group==*group
            };
            if !included{return false}
            tokens.split_whitespace().all(|word|self.terms[*i].contains(word)||g.on(&ch.id,now).0.is_some_and(|show|show.title.to_lowercase().contains(word)))
        }).map(|(i,_)|i).collect();
        if self.filter==Filter::Recent{self.visible.sort_by_key(|&i|p.recent.iter().position(|s|s==&g.channels[i].id))}
        self.screen=0
    }
    fn update(&mut self,ui:&Ui,store:&mut Store,pool:&Pool,page:&Page)->Result<Option<Channel>>{
        let d=store.data();
        if self.route.as_ref()!=Some(page){
            self.route=Some(page.clone());self.stack.clear();self.error.clear();self.cancel();
            self.view=match page{
                Page::Sports=>View::Events,Page::TvSettings=>View::Management,_=>View::Stations
            };
            let first=if self.view==View::Stations&&d.active().feeds.is_empty(){"add-feed"}else{self.view.start()};
            if !["menu","search","library","settings","profiles","home"].iter().any(|id|focus::waiting_for(id)){focus::request(first)}
            let detect=Pref::Epg.on(d);let key=guide::signature(&d.active().feeds,detect);
            if key!=self.loaded_key||self.snapshot.at==0||guide::seconds()-self.snapshot.schedule_at>=43200{self.refresh(ui.ctx(),store,pool,false)}
            else{self.rebuild(store.data())}
        }
        if let Some(result)=Ticket::take(&mut self.loading){self.install(result?,store)?}
        if let Some(result)=Ticket::take(&mut self.verifying){
            let verified=result?;
            let feed=verified.feed.clone();
            store.edit(|d|{
                let items=&mut d.active_mut().feeds;
                if let Some(i)=self.edit{*items.get_mut(i).ok_or("This source is no longer available.")?=feed}else{items.push(feed)}
                Ok(())
            })?;
            self.draft=Feed::default();
            if self.view==View::Form{self.back();}
            if self.view==View::Add{self.back();}
            focus::request(self.view.start());
            self.install(Snapshot::default(),store)?;
            self.start_load(ui.ctx(),store,pool,true,Some(verified));
        }
        if self.last_recent!=store.data().active().recent{
            self.refresh_recent(store.data());
            if self.filter==Filter::Recent{self.rebuild(store.data());self.show_current();}
        }
        if self.view==View::Stations&&!self.query.is_empty()&&guide::seconds()/60!=self.last_minute{
            self.rebuild(store.data());self.show_current();
        }
        if self.route==Some(Page::Sports)&&self.loading.is_none(){self.refresh_matches(ui.ctx(),pool,store.data())}
        if let Some(result)=Ticket::take(&mut self.matching){self.matches=result?}
        if ui.is_enabled()&&let Some(result)=Ticket::take(&mut self.tuning){return Ok(Some(result?))}
        Ok(None)
    }
    fn show_current(&mut self){
        if let Some(i)=self.visible.iter().position(|v|Some(*v)==self.current){self.screen=i/48}
    }
    fn tune(&mut self,ctx:&Context,store:&Store,pool:&Pool,n:usize)->Result<Act>{
        let ch=self.snapshot.channels.get(n).ok_or("Refresh the guide and choose a channel.")?.clone();
        let feed=store.data().active().feeds.iter().find(|f|f.enabled&&f.id==ch.owner).ok_or("This channel source is disabled.")?.clone();
        self.current=Some(n);self.tuning=None;self.error.clear();
        if feed.kind!=Kind::Stalker{guide::validate_media(&ch)?;return Ok(Act::Tune(Box::new(ch)))}
        self.tuning=Some(pool.submit(ctx,move|agent,_|guide::portal::resolve(agent,&feed,&ch)));
        Ok(Act::Idle)
    }
    pub fn adjacent(&mut self,ctx:&Context,store:&Store,pool:&Pool,delta:isize)->Result<Act>{
        let at=self.visible.iter().position(|i|Some(*i)==self.current).ok_or("Choose a channel from the guide.")?;
        let target=(at as isize+delta).rem_euclid(self.visible.len() as isize)as usize;
        self.screen=target/48;
        self.tune(ctx,store,pool,self.visible[target])
    }
    pub fn take_tune(&mut self)->Option<Result<Channel>>{Ticket::take(&mut self.tuning)}
    pub fn stop_tuning(&mut self){self.tuning=None}
    pub fn metrics(&self)->serde_json::Value{
        serde_json::json!({"channels":self.snapshot.channels.len(),"found":self.visible.len(),"cached":self.snapshot.cached,"groups":self.groups.len(),
            "stations":self.snapshot.shows.len(),"events":self.matches.events.len(),"candidates":self.matches.candidates.len(),
            "loading":self.loading.is_some()||self.matching.is_some()||self.tuning.is_some()||self.verifying.is_some(),
            "favourites":self.favourite_count,"recent":self.recent_count,
            "warning":!self.error.is_empty()||!self.snapshot.warnings.is_empty(),"index":self.current})
    }
}

impl Live{
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,art:&mut Art,brand:&Brand,page:&Page)->Act{
        match self.update(ui,store,pool,page){
            Ok(Some(ch))=>return Act::Tune(Box::new(ch)),
            Err(e)=>{self.error=e;focus::request(if self.view==View::Form{"save-feed"}else{"refresh-live"})}
            _=>{}
        }
        let d=store.data();let mut top=Act::Idle;
        if matches!(self.view,View::Stations|View::Events){
            let b=Bounds::get(ui);
            let backdrop=match self.view{
                View::Stations if d.active().feeds.is_empty()&&b.w>=780.&&b.h>400.=>Some((0.26,b.h,"fixture:studio")),
                View::Events if b.w>840.&&b.h>=560.=>Some((0.33,b.h.min(805.),if d.active().sports.sports.contains("F1"){"fixture:arena"}else{"fixture:field"})),
                _=>None,
            };
            if let Some((left,h,key))=backdrop{
                let p=ui.painter();
                let a=rect(b.w*left,0.,b.w*(1.-left),h);
                art.paint(p,a,key,"",0);
                fade(p,a,BG,CLEAR,false);
                fade(p,rect(a.left(),h*0.5,a.width(),h*0.5),CLEAR,BG,true);
                fade(p,rect(a.left(),0.,a.width(),138.),Color32::from_black_alpha(194),CLEAR,true);
            }
            top=crate::browse::top(ui,brand,art,d,page.clone())
        }
        let change=match self.view{
            View::Stations=>self.stations(ui,d,art),
            View::Programme(i,j)=>self.programme(ui,i,j,art),
            View::Guide=>self.guide(ui),
            View::Filters=>self.filters(ui),
            View::Events=>self.events(ui,d),
            View::Preferences=>self.preferences(ui),
            _=>self.setup(ui,d)
        };
        if !matches!(top,Act::Idle){return top}
        match self.apply(ui.ctx(),store,pool,change){Ok(a)=>a,Err(e)=>{self.error=e;Act::Idle}}
    }
    fn apply(&mut self,ctx:&Context,store:&mut Store,pool:&Pool,change:Change)->Result<Act>{
        match change{
            Change::No=>{}
            Change::Cancel=>{self.cancel();focus::request(self.view.start())}
            Change::Back=>return Ok(Act::Back),
            Change::Open(v)=>self.open(v,store.data()),
            Change::Refresh=>self.refresh(ctx,store,pool,true),
            Change::Play(n)=>return self.tune(ctx,store,pool,n),
            Change::Star(i)=>{
                let channel=&self.snapshot.channels[i];
                store.edit(|d|{let fav=&mut d.active_mut().favourites;if !fav.remove(&channel.id){fav.insert(channel.id.clone());}Ok(())})?;
                if store.data().active().favourites.contains(&channel.id){self.favourite_count+=1}
                else{self.favourite_count=self.favourite_count.saturating_sub(1)}
                if self.filter==Filter::Favorites{
                    let old=self.visible.iter().position(|v|*v==i).unwrap_or_default();
                    self.rebuild(store.data());
                    let next=old.min(self.visible.len().saturating_sub(1));self.screen=next/48;
                    focus::request(self.visible.get(next).map(|v|format!("star-{v}")).unwrap_or_else(||"channel-search".into()))
                }
            }
            Change::Filter(f)=>{
                self.filter=f;self.rebuild(store.data());
                if self.view==View::Filters{self.back();}
            }
            Change::Clear=>{
                store.edit(|d|{d.active_mut().recent.clear();Ok(())})?;
                self.rebuild(store.data());self.back();
            }
            Change::Layout=>{
                store.edit(|d|Pref::Grid.set(d,Some(if Pref::Grid.value(d)=="list"{"grid"}else{"list"})))?;
            }
            Change::SaveInterests=>{
                let mut choice=self.choice.clone();choice.completed=true;choice.normalize();
                if !choice.completed{return Err("Choose at least one sport to follow.".into())}
                store.edit(|d|{d.active_mut().sports=choice;Ok(())})?;
                self.matches=Matches::default();self.sports_key.clear();self.back();
            }
            Change::Toggle(i)|Change::Remove(i)=>{
                let del=matches!(change,Change::Remove(_));
                let feed=store.data().active().feeds.get(i).ok_or("Source no longer available.")?.clone();
                self.loading=None;
                store.edit(|d|{
                    let p=d.active_mut();
                    if del{p.feeds.remove(i);}else{p.feeds[i].enabled=!feed.enabled}
                    Ok(())
                })?;
                if del{self.back();focus::request("add-feed")}
                self.install(Snapshot::default(),store)?;
                let reset=guide::forget(store.root(),store.data().active_slot);
                self.refresh(ctx,store,pool,true);reset?;
            }
            Change::Auto=>{
                store.edit(|d|Pref::Epg.set(d,Some(if Pref::Epg.on(d){"false"}else{"true"})))?;
                self.refresh(ctx,store,pool,true)
            }
            Change::Edit(id,kind)=>{
                self.edit=id;self.draft=id.and_then(|n|store.data().active().feeds.get(n).cloned()).unwrap_or(Feed{kind,enabled:true,..Default::default()});
                self.open(View::Form,store.data())
            }
            Change::File=>{
                if let Some(path)=crate::platform::pick_playlist()?{
                    if !path.symlink_metadata().is_ok_and(|m|m.is_file()&&m.len()<=32*1024*1024){
                        return Err("Choose a playlist file up to 32 MB.".into())
                    }
                    let text=std::fs::read_to_string(&path).map_err(|_|"Choose a readable UTF-8 playlist.")?;
                    self.draft.address=text;
                    if self.draft.name.trim().is_empty(){self.draft.name=path.file_stem().unwrap_or_default().to_string_lossy().into_owned()}
                }
            }
            Change::Submit=>{
                let mut feed=self.draft.clone();feed.prepare()?;
                let p=store.data().active();
                if p.feeds.iter().enumerate().any(|(i,f)|Some(i)!=self.edit&&(f.id==feed.id||feed.address==f.address&&feed.kind==f.kind)){
                    return Err("Already connected. Edit that source instead.".into())
                }
                self.error.clear();
                let g=self.snapshot.clone();
                self.verifying=Some(pool.submit(ctx,move|agent,active|{
                    guide::test_feed(agent,feed,active,&g.channels)
                }));
                focus::request("cancel-feed")
            }
        }
        Ok(Act::Idle)
    }
    fn status(&self,ui:&mut Ui)->Change{
        let mut change=Change::No;
        if self.verifying.is_some()||self.tuning.is_some(){
            let r=slot(ui,54.);
            line(ui.painter(),rect(r.left(),r.top(),r.width()-110.,46.),if self.tuning.is_some(){"Opening channel…"}else{"Checking source…"},medium(15.),FG);
            if text_button(ui,"cancel-feed",rect(r.right()-103.,r.top(),103.,44.),"Cancel",Tone::Neutral){change=Change::Cancel}
        }else if self.loading.is_some(){note(ui,"Refreshing channels and programme guide…",DIM)}
        else if !self.error.is_empty(){note(ui,&self.error,ERROR)}
        else if let Some(message)=self.snapshot.warnings.first(){
            let label=if self.snapshot.cached{"Showing your saved guide. "}else{""};
            note(ui,&format!("{label}{message}"),FOCUS)
        }
        change
    }
}

