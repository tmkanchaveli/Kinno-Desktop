#![windows_subsystem = "windows"]
//! Native Kinno entry point. The installed app, portable and review roots
//! have independent process, artwork and profile state.
mod art;
mod windows_shell;
mod upgrade;
mod trailer;
mod import_copy;
use import_copy::CopyJob;
mod offline;
mod live;
mod account;
mod browse;
mod sourcing;
mod connections;
mod media_servers;
mod metadata;
mod enrichment;
mod activity;
mod badges;
mod trackers;
mod cloud;
mod plugins;
mod collections;
mod nav;
mod platform;
mod review;
mod reconcile;
mod history;
mod settings;
mod views;
mod viewers;
mod widgets;
mod activation;
mod player;
use std::{path::Path,time::{Duration,Instant},sync::mpsc::{self,Receiver}};
use eframe::egui::*;
use kinno_windows::{focus,instance::{Activation,Claim,Owner},model::*,mpv::Engine,prefs::Key as Pref,selection,storage::{Store,Result},theme::*};
use nav::{Act,Nav,Page};
use settings::{Settings,Destination};
use platform::Start;
use player::{Player,Exit};

fn main(){
    if let Err(msg)=run(){
        if std::env::args().any(|arg|arg=="--review"){eprintln!("{msg}");std::process::exit(1)}
        platform::message(&msg);
        std::process::exit(1);
    }
}
fn run()->Result<()>{
    let mut start=Start::parse()?;
    if start.review.is_some(){kinno_windows::net::isolate()}
    let Claim::Primary(owner)=Owner::with_media(&start.data,std::mem::take(&mut start.links),start.file.as_deref())?else{return Ok(())};
    let _crash_guard=windows_shell::install(&start.data,env!("CARGO_PKG_VERSION"));
    let mut store=Store::open(&start.data)?;
    if let Some(path)=&start.fixture{review::seed(&mut store,path)?}
    let viewport=ViewportBuilder::default().with_inner_size([start.width,start.height]).with_min_inner_size([390.,320.])
        .with_icon(eframe::icon_data::from_png_bytes(ICON).map_err(|_|"Can't read the Kinno icon.")?);
    let options=eframe::NativeOptions{viewport,renderer:eframe::Renderer::Glow,persist_window:false,..Default::default()};
    eframe::run_native("Kinno",options,Box::new(move|cc|{
        let ctx=&cc.egui_ctx;install(ctx);
        Ok(Box::new(App::new(ctx,owner,store,&start)))
    })).map_err(|_|"The native window could not start. Check graphics support and try again.".into())
}

struct App{
    tray:windows_shell::Tray,
    update:upgrade::Update,
    trailer:trailer::Trailer,
    delivery:trackers::delivery::Delivery,
    invitation:Option<(u8,String,Instant)>,
    store:Store,owner:Owner,peers:cloud::Peers,resolve:cloud::Resolve,cloud:cloud::Panel,guide_cache:kinno_windows::integrations::parental::Cache,activity:activity::Activity,badges:badges::Manager,enrich:enrichment::Setup,plugins:plugins::Manager,trackers:trackers::Setup,skipping:settings::skipping::Panel,metadata:metadata::Setup,servers:media_servers::Manager,collections:collections::Collections,offline:offline::Offline,live:live::Live,brand:Brand,nav:Nav,browse:browse::Browse,forms:views::Forms,viewers:viewers::Viewers,settings:Settings,art:art::Art,
    history:history::History,reconcile:reconcile::Reconcile,account:account::AccountPage,pool:kinno_windows::tasks::Pool,connections:connections::Connections,
    player:Option<Player>,return_to:Option<String>,
    runtime:Option<Result<Engine>>,loading:Receiver<Result<Engine>>,
    review:Option<review::Review>,scale:Option<f32>,muted:bool,
    notice:Option<(String,Instant)>,zoom:f32,motion:Option<bool>,system_reduced:bool,
}
impl App{
    fn engine(ctx:&Context)->Receiver<Result<Engine>>{
        let (tx,loading)=mpsc::channel();let signal=ctx.clone();
        std::thread::spawn(move||{let _=tx.send(Engine::bundled());signal.request_repaint();});
        loading
    }
    fn new(ctx:&Context,owner:Owner,store:Store,start:&Start)->Self{
        let loading=Self::engine(ctx);
        let art=art::Art::new(ctx,&store);
        owner.set_receiver(ctx);
        let mut nav=Nav::start(store.data());
        let mut account=account::AccountPage::default();
        let last=store.data().active();
        // Returning to the verified Kinno directory still requires a fresh
        // server check and an explicit viewer choice. Back offers local profiles.
        if nav.current==Page::Profiles&&last.identity.remote_index.is_some()&&last.account.as_ref().is_some_and(|a|a.official()&&last.identity.accepts(a)){
            account.resume(last.slot);
            nav.go(Page::Account);
        }
        focus::request(nav.current.first());
        Self{delivery:Default::default(),invitation:None,owner,store,peers:Default::default(),resolve:Default::default(),cloud:Default::default(),guide_cache:Default::default(),activity:activity::Activity::new(start.review.as_deref()),badges:Default::default(),enrich:Default::default(),plugins:Default::default(),trackers:Default::default(),skipping:Default::default(),metadata:Default::default(),servers:Default::default(),collections:Default::default(),offline:Default::default(),live:Default::default(),brand:Brand::new(ctx),nav,browse:Default::default(),forms:Default::default(),viewers:Default::default(),settings:Default::default(),
            art:art,history:Default::default(),reconcile:Default::default(),account,pool:kinno_windows::tasks::Pool::start(),connections:Default::default(),player:None,return_to:None,runtime:None,loading,review:start.review.clone().map(|dir|review::Review::new(dir,start)),
            tray:Default::default(),update:upgrade::Update::new(start),trailer:Default::default(),scale:start.scale,muted:start.muted,
            notice:windows_shell::report().map(|_|("Kinno closed unexpectedly. See About for the local report.".into(),Instant::now())),
            zoom:0.,motion:None,system_reduced:platform::reduced_motion()}
    }
    fn notify(&mut self,text:impl Into<String>){self.notice=Some((text.into(),Instant::now()))}
    fn open_file(&mut self,path:&Path)->Result<()>{
        if self.store.data().active().needs_pin()||self.nav.current==Page::Profiles&&self.nav.at_root(){return Err("Choose a profile before opening a file.".into())}
        let title=Title::local(path)?;
        let key=title.key();
        self.store.edit(|d|{d.active_mut().add_title(title);Ok(())})?;
        self.nav.go(Page::Detail(key));Ok(())
    }
    fn reset(&mut self,ctx:&Context){
        self.trailer=Default::default();
        self.invitation=None;
        self.delivery=Default::default();
        settings::clear_private_font(ctx);
        kinno_windows::theme::clear_shaped_text(ctx);
        ctx.data_mut(|d|{
            d.remove_by_type::<text_edit::TextEditState>();
            d.remove_by_type::<eframe::egui::scroll_area::State>();
        });
        self.peers=Default::default();self.resolve=Default::default();self.cloud=Default::default();self.guide_cache=Default::default();self.activity.clear();self.enrich=Default::default();self.plugins=Default::default();self.trackers=Default::default();self.live=Default::default();self.servers=Default::default();self.skipping=Default::default();self.metadata=Default::default();self.collections=Default::default();self.history=Default::default();self.reconcile=Default::default();self.offline.back();self.account=Default::default();self.connections=Default::default();self.settings=Settings::default();self.forms=views::Forms::default();self.viewers=Default::default();self.browse=browse::Browse::default();
        self.art=art::Art::new(ctx,&self.store);self.notice=None;self.return_to=None;focus::clear(ctx);
        self.nav.reset(Nav::home(self.store.data()));
    }
    fn back(&mut self){
        if matches!(self.nav.current,Page::Trailer(_)){self.trailer=Default::default()}
        if matches!(self.nav.current,Page::Live|Page::Sports|Page::TvSettings)&&self.live.back(){return}
        if self.nav.current==Page::Import&&self.forms.copying.take().is_some(){focus::request("read-copy");return}
        if self.nav.current==Page::About&&self.forms.back_about(){return}
        if self.nav.current==Page::Downloads&&self.offline.back(){return}
        if self.nav.current==Page::Profiles{
            if self.viewers.back(){return}
            if self.nav.at_root(){focus::request(format!("profile-{}",self.store.data().active_slot));return}
        }
        if self.nav.current==Page::Resume{
            if let Err(e)=self.store.edit(|d|{d.active_mut().interrupted=None;Ok(())}){self.notify(e)}
            self.nav.reset(Page::Home);return
        }
        if matches!(self.nav.current,Page::History|Page::HistoryItem(..))&&self.history.back(){return}
        if self.nav.current==Page::Sync&&self.reconcile.back(){return}
        if self.nav.current==Page::Account&&self.account.back(){return}
        if self.nav.current==Page::Addons&&self.connections.back(){return}
        if self.nav.current==Page::Badges&&self.badges.back(){return}
        if matches!(self.nav.current,Page::Posters|Page::Scores)&&self.enrich.back(){return}
        if self.nav.current==Page::Plugins&&self.plugins.back(){return}
        if self.nav.current==Page::Trackers&&self.trackers.back(){return}
        if matches!(self.nav.current,Page::Sources(..))&&self.resolve.back(){return}
        if self.nav.current==Page::Peers&&self.peers.back(){return}
        if self.nav.current==Page::Cloud&&self.cloud.back(){return}
        if self.nav.current==Page::SkipServices&&self.skipping.back(){return}
        if self.nav.current==Page::Metadata&&self.metadata.back(){return}
        if self.nav.current==Page::Servers&&self.servers.back(){return}
        if self.nav.current==Page::Settings&&self.settings.back(){return}
        if matches!(self.nav.current,Page::Detail(_))&&(self.browse.comments_back()||self.browse.tracking_back(self.store.data())){return}
        if self.browse.close_find(&self.nav.current){return}
        if self.nav.current==Page::Collections&&self.collections.back(){return}
        if matches!(self.nav.current,Page::PickTitles(_)){self.collections.clear_pick()}
        if matches!(self.nav.current,Page::Collection(..)){if self.collections.collapse(){return}self.collections.leave()}
        self.nav.back(self.store.data());
        if self.nav.current==Page::Home{self.browse.home_deck.clear_pick()}
    }
    fn go(&mut self,page:Page){
        self.notice=None;
        let page=if let Page::Detail(k)=&page&&browse::find(self.store.data(),k).is_some_and(|t|t.kind=="collection"){Page::BoxSet(k.clone())}else{page};
        if page==Page::Trackers&&self.nav.current==Page::Collections{self.trackers.open("trakt")}
        if page==Page::Settings&&self.nav.current!=Page::Settings{self.settings=Settings::default()}
        if let Page::Shuffle(key)=&page{self.browse.shuffle.open(self.store.data(),key)}
        if matches!(page,Page::Detail(_)){self.browse.detail_deck.clear_pick();self.browse.season=None;self.browse.finding_episode=false;self.browse.episode_filter.clear()}
        if matches!(page,Page::Sources(..))&&self.nav.current!=page{self.browse.reset_picker()}
        if matches!(page,Page::HistoryItem(..)){self.history.open_item()}
        if page.enabled(self.store.data()){self.nav.go(page)}
    }
    fn settings_action(&mut self,ui:&mut Ui)->Act{
        use Destination::*;
        if self.settings.toolbar(){
            let nav=browse::top(ui,&self.brand,&mut self.art,self.store.data(),Page::Settings);
            if !matches!(nav,Act::Idle){return nav}
        }
        match self.settings.show(ui,&mut self.store,&mut self.art,&self.pool){
            None=>Act::Idle,
            Some(Display)=>{self.settings.open_display();Act::Idle},
            Some(page)=>Act::Go(match page{
                Account=>Page::Account,Profiles=>Page::Profiles,Addons=>Page::Addons,Import=>Page::Import,ClearHistory=>Page::ClearHistory,
                OpenFile=>Page::Open,About=>Page::About,Live=>Page::TvSettings,Downloads=>Page::Downloads,Sync=>Page::Sync,
                Peers=>Page::Peers,Cloud=>{self.cloud.open(self.settings.search_text());Page::Cloud},Collections=>Page::Collections,Plugins=>Page::Plugins,Scores=>Page::Scores,Posters=>Page::Posters,Activity=>Page::Activity,Badges=>Page::Badges,Trackers=>{self.trackers.open(self.settings.search_text());Page::Trackers},SkipServices=>Page::SkipServices,Metadata=>Page::Metadata,Servers=>Page::Servers,Display=>unreachable!()
            })
        }
    }
    fn start(&mut self,key:&str,index:usize,manual:Option<usize>)->Result<()>{
        let d=self.store.data();
        let t=browse::find(d,key).ok_or("This title isn't available.")?;
        let Some(ep)=t.episodes.get(index)else{
            if self.nav.current!=Page::Detail(key.into()){self.connections.play_after=Some(key.into());self.go(Page::Detail(key.into()))}
            else if self.connections.status(&self.nav.current).busy{self.connections.play_after=Some(key.into())}
            else{return Err("Check this title’s episode provider and try again.".into())}
            return Ok(())
        };
        if ep.unavailable{return Err("This episode hasn't been released yet.".into())}
        let sources=selection::choices(d,t,index);
        let list=manual.map(|i|vec![i]).unwrap_or_else(||selection::automatic_for(d,t,ep,&sources,None));
        let page=Page::Sources(key.into(),index);
        let refresh=manual.is_none()&&self.nav.current!=page&&selection::wants_auto(d,t)
            &&(!d.addons().is_empty()||sourcing::has_plugins(d,t)||!d.active().servers.is_empty());
        // Results retained for returning to the picker belong to that search.
        // A new Play request must evaluate current releases and credentials.
        let prior=refresh&&d.active().fetched.get(&t.episode_key(ep)).is_some_and(|v|!v.is_empty());
        if list.is_empty()||prior{
            if refresh{self.connections.auto=Some((key.into(),index))}
            if prior{self.store.streams(t.episode_key(ep),Vec::new())}
            self.go(page);return Ok(())
        }
        self.connections.auto=None;
        self.return_to=focus::anchor();self.notice=None;
        if let Some(n)=manual&&let Some(s)=sources.get(n)&&selection::unresolved(s){
            if self.nav.current!=page{return Err("Open this title’s sources to review it first.".into())}
            let anchor=self.browse.source_anchor(s).unwrap_or_else(||format!("source-{n}"));
            let episode=t.episode_key(ep);
            return self.resolve.prompt(&mut self.store,episode,s.clone(),anchor)
        }
        let mut player=Player::new(d,t,index,sources,list,self.muted,self.pool.clone())?;
        if manual.is_some()&&self.browse.restart&&matches!(&self.nav.current,Page::Sources(k,i) if k==key&&*i==index){
            player.from_beginning();
            self.browse.restart=false;
        }
        player.guide.cache=self.guide_cache.clone();
        player.plan_next(d,std::mem::take(&mut self.browse.player_deck));
        focus::request("pause");
        self.offer_invitation(&mut player);
        self.player=Some(player);Ok(())
    }
    fn preview_video(&mut self,id:String,name:String,uri:String)->Result<()>{
        let source=Source{name:"Trailer".into(),uri,provider:"trailer".into(),..Default::default()};
        let video=Title{id,kind:"trailer".into(),name,provider:"trailer".into(),
            episodes:vec![Episode{title:"Trailer".into(),id:"preview".into(),..Default::default()}],..Default::default()};
        self.player=Some(Player::new(self.store.data(),&video,0,vec![source],vec![0],self.muted,self.pool.clone())?);
        self.return_to=focus::anchor();focus::request("pause");Ok(())
    }
    fn act(&mut self,ctx:&Context,act:Act)->Result<()>{
        let unavailable="This title isn't available.";
        match act{
            Act::Idle=>{}
            Act::Shuffle(key,selection)=>{
                self.store.edit(|d|kinno_windows::shuffle::update(d,&key,selection.map(|s|s.0)))?;
                self.browse.home_deck.clear_pick();self.browse.detail_deck.clear_pick();
                self.back();
                focus::return_to("shuffle");focus::request("shuffle");
                if let Some((_,i,pick))=selection{
                    match pick{
                        nav::Pick::Play=>self.start(&key,i,None)?,
                        nav::Pick::Sources|nav::Pick::Beginning=>{
                            self.go(Page::Sources(key.clone(),i));
                            if matches!(pick,nav::Pick::Beginning){self.browse.beginning(&key,i)}
                        }
                    }
                }
            }
            Act::FolderPreview=>{
                let Page::Collection(set,folder)=&self.nav.current else{return Err(unavailable.into())};
                let (name,url)=collections::folder_preview(self.store.data(),set,folder).ok_or(unavailable)?;
                self.preview_video(format!("folder-{set}-{folder}"),name,url)?;
            }
            Act::Trailer(key)=>{
                let data=self.store.data();
                let t=browse::find(data,&key).ok_or(unavailable)?;
                if platform::direct_video(&t.trailer){
                    self.preview_video(t.id.clone(),t.name.clone(),t.trailer.clone())?;
                }else{
                    platform::external(&t.trailer)?;
                    let confirmed=self.nav.current==Page::Trailer(key.clone());
                    self.trailer.open(ctx,&self.pool,self.store.root(),&t.trailer,confirmed);
                    if !confirmed{self.go(Page::Trailer(key))}
                    focus::request(if self.trailer.enable{"play-trailer"}else{"cancel-handoff"})
                }
            }
            Act::Handoff(url)=>{platform::open_https(&url)?;self.back()}
            Act::Manual=>{
                self.connections.auto=None;
                focus::request("source-0");
            }
            Act::TitleSettings=>{
                let focus=match self.nav.current{Page::Posters=>Pref::PosterScreens,Page::Scores=>Pref::Ratings,Page::Activity=>Pref::Activity,Page::Badges=>if Pref::BadgePlayer.available(self.store.data()){Pref::BadgePlayer}else{Pref::BadgeSize},_=>Pref::Tmdb};
                self.back();if self.nav.current!=Page::Settings{self.go(Page::Settings)}
                self.settings.title_settings(focus);
            }
            Act::Cloud(item)=>{
                let cloud::Playback{title,episode,source,return_id,cloud,peer}=*item;
                if source.uri.is_empty()||source.peer.is_some()||source.debrid.is_some(){return Err("This link is not ready to play.".into())}
                if cloud&&self.nav.current!=Page::Cloud||!cloud&&self.nav.current!=Page::Sources(title.key(),episode){
                    return Err("Choose this video again.".into())
                }
                let mut player=Player::new(self.store.data(),&title,episode,vec![source],vec![0],self.muted,self.pool.clone())?;
                player.peer=peer;
                if !cloud{
                    if self.browse.restart{player.from_beginning();self.browse.restart=false}
                    player.guide.cache=self.guide_cache.clone();
                    player.plan_next(self.store.data(),std::mem::take(&mut self.browse.player_deck));
                }
                self.return_to=Some(return_id);self.player=Some(player);focus::request("pause")
            }
            Act::Tune(ch)=>{
                let source=ch.source();
                if self.player.is_none(){self.return_to=focus::anchor()}
                if let Some(id)=self.live.return_target(){self.return_to=Some(id)}
                let t=Title{id:ch.id,name:ch.name,kind:"tv".into(),provider:ch.owner,
                    episodes:vec![Episode{id:"live".into(),..Default::default()}],..Default::default()};
                let mut player=Player::new(self.store.data(),&t,0,vec![source],vec![0],self.muted,self.pool.clone())?;
                if let Some(current)=self.player.as_mut(){player.retain_window(current)}
                self.player=Some(player);focus::request("pause")
            }
            Act::Queue(key,i,n)=>{
                let d=self.store.data();
                let t=browse::find(d,&key).ok_or(unavailable)?;
                let s=selection::choices(d,t,i).into_iter().nth(n).ok_or(unavailable)?;
                if selection::unresolved(&s){return Err("This source is only available for playback.".into())}
                let t=t.clone();kinno_windows::downloads::queue(&mut self.store,&t,i,s)?;
                self.go(Page::Downloads);focus::request("transfer-0");
            }
            Act::Offline(key,i)=>{
                let d=self.store.data();let t=browse::find(d,&key).ok_or(unavailable)?;
                let list=selection::choices(d,t,i);
                if list.first().is_none_or(|s|s.provider!="offline"||!s.available()){return Err("Check the download folder and try again.".into())}
                self.start(&key,i,Some(0))?
            }
            Act::Transfer(id,state)=>self.offline.jobs.change(&mut self.store,&id,state)?,
            Act::ScanLibraries=>self.connections.scan_libraries(ctx,&self.pool,self.store.data(),&self.nav.current),
            Act::Availability=>{
                if matches!(self.nav.current,Page::Sources(..)){
                    self.resolve.check(ctx,self.store.data().active(),&self.pool,true)
                }
            }
            Act::Retry=>{self.resolve=Default::default();self.connections.refresh(&self.nav.current,self.store.data())}
            Act::BoxMore(skip)=>self.connections.box_page(ctx,&self.pool,self.store.data(),skip),
            Act::MoreCatalogs=>self.connections.more_catalogs(self.store.data()),
            Act::More(id,skip)=>self.connections.page(self.store.data(),&id,skip),
            Act::Back=>self.back(),Act::Go(page)=>self.go(page),
            Act::File=>if let Some(path)=platform::pick(false)?{self.open_file(&path)?},
            Act::OpenAccount(slot)=>{self.account.resume(slot);self.go(Page::Account);}
            Act::OpenViewer(slot)=>{self.account.open_viewer(self.store.data(),slot)?;self.go(Page::Account);}
            Act::Switch(slot)=>{self.store.edit(|d|d.switch(slot))?;self.reset(ctx);}
            Act::ViewerReady=>{
                self.reset(ctx);
                let issues=self.store.data().active().replica.incomplete;
                if !issues.clear()&&!issues.only_recovered(){
                    self.notify(format!("Check {} in Account. Sync is off.",issues.summary()))
                }
            },
            Act::Lock=>{self.store.edit(|d|{d.active_mut().admitted=false;Ok(())})?;self.reset(ctx)}
            Act::AddProfile(name)=>{
                match self.store.edit(|d|{let slot=d.add(&name)?;d.switch(slot)}){
                    Ok(())=>self.reset(ctx),Err(e)=>self.viewers.add_failed(e),
                }
            }
            Act::Import=>{
                let source=Path::new(self.forms.copy.trim()).to_owned();
                if !source.is_absolute(){return Err("Choose the full path to a copied data folder.".into())}
                let importer=self.store.importer();
                self.forms.copying=Some(CopyJob::start(ctx,importer,source)?);
                focus::request("cancel-import");
            }
            Act::Save(key)=>{
                let saved=self.store.edit(|d|{
                    let p=d.active_mut();
                    if let Some(t)=p.hits.iter().find(|t|t.key()==key).cloned(){kinno_windows::providers::update_title(p,t)}
                    let save=!p.saved.contains(&key);
                    kinno_windows::sync::Replica::saved(p,&key,save);Ok(save)
                })?;self.notify(if saved{"Saved to Library"}else{"Removed from Library"});
            }
            Act::Remember(key)=>{
                let q=self.browse.query.trim().to_owned();
                if let Some(t)=self.store.data().active().hits.iter().find(|t|t.key()==key).cloned(){
                    self.store.edit(|d|{kinno_windows::providers::update_title(d.active_mut(),t);Ok(())})?;
                }
                if q.chars().count()>=2&&Pref::History.on(self.store.data()){
                    self.store.edit(|d|{
                        let items=&mut d.active_mut().history;
                        let key=browse::catalog::search_key(&q);
                        items.retain(|h|browse::catalog::search_key(h)!=key);items.insert(0,q);items.truncate(10);Ok(())
                    })?;
                }
                self.go(Page::Detail(key))
            }
            Act::Forget(n)=>{self.store.edit(|d|{
                let items=&mut d.active_mut().history;
                if let Some(text)=items.get(n){
                    let key=browse::catalog::search_key(text);
                    items.retain(|h|browse::catalog::search_key(h)!=key);
                }
                Ok(())
            })?;focus::request("find");}
            Act::Clear=>{self.store.edit(|d|{d.active_mut().history.clear();Ok(())})?;self.back();}
            Act::AddTo(key)=>{self.collections.add_to(key);self.go(Page::Collections)}
            Act::Interrupted(play)=>{
                let item=history::resume(self.store.data()).map(|(t,i)|(t.key(),i));
                self.store.edit(|d|{d.active_mut().interrupted=None;Ok(())})?;
                self.nav.reset(Page::Home);
                if play&&let Some((key,i))=item{self.start(&key,i,None)?}
            }
            Act::HistoryEdit(key,i,remove)=>{
                self.store.edit(|d|{
                    let t=browse::find(d,&key).ok_or(unavailable)?;
                    let k=t.episode_key(t.episodes.get(i).ok_or(unavailable)?);
                    let id=t.id.clone();
                    let p=d.active_mut();
                    if remove{
                        if !p.replica.external.contains(&k){
                            p.progress.insert(k.clone(),Progress{updated_ms:now(),..Default::default()});
                            p.pending.insert(k.clone());p.conflicts.remove(&k);
                        }else{p.progress.remove(&k);}
                        if p.interrupted.as_ref()==Some(&k){p.interrupted=None}
                    }else if !p.hidden.remove(&id){p.hidden.insert(id);}
                    Ok(())
                })?;
                self.back();focus::request("history-search")
            }
            Act::Watched(key,i)=>{
                self.store.edit(|d|{
                    let t=browse::find(d,&key).ok_or(unavailable)?;
                    let ep=t.episodes.get(i).ok_or(unavailable)?;
                    let k=t.episode_key(ep);
                    let server=kinno_windows::servers::Item::parse(&ep.id).map(|_|ep.id.clone());
                    let mut item=t.episode_progress(d.active(),ep).cloned().unwrap_or_default();
                    let p=d.active_mut();
                    item.completed=!item.completed;item.position_ms=if item.completed{item.duration_ms}else{0};
                    item.updated_ms=now();let marked=item.completed;
                    if p.record(&k,item)&&let Some(id)=server{p.server_marks.insert(id,marked);}
                    Ok(())
                })?;
            }
            Act::Resolve(k,use_remote)=>{self.store.edit(|d|d.active_mut().resolve(&k,use_remote))?;self.reconcile.resolved(use_remote)}
            Act::Choose(key,i)=>self.start(&key,i,None)?,
            Act::Start(key,i,n)=>self.start(&key,i,Some(n))?,

        }
        Ok(())
    }
    fn normal(&mut self,ui:&mut Ui)->Act{
        let p=&self.nav.current;
        let d=self.store.data();
        let status=self.connections.status(p);
        if let Page::Sources(key,i)=p{
            if let Some(act)=self.resolve.show(ui,&mut self.art,&mut self.store,&self.pool,key,*i,status.busy){return act}
            if let Some(id)=self.resolve.refocus(){focus::request(self.browse.source_target(&id))}
            let d=self.store.data();
            self.browse.badges.refresh(ui.ctx(),d.active(),&self.pool);
            let act=self.browse.sources(ui,&mut self.art,&self.brand,d,key,*i,status,&self.resolve);
            if self.browse.finding_release||self.browse.restart{self.connections.auto=None}
            return act
        }
        match p{
            Page::Live|Page::Sports|Page::TvSettings=>self.live.show(ui,&mut self.store,&self.pool,&mut self.art,&self.brand,p),
            Page::PickTitles(name)=>self.collections.pick(ui,&mut self.store,&mut self.art,name),
            Page::Badges=>self.badges.show(ui,&mut self.store,&self.pool),
            Page::Activity=>self.activity.show(ui,&mut self.store),
            Page::Scores|Page::Posters=>self.enrich.show(ui,&mut self.store,&self.pool,&mut self.art,&self.brand,p==&Page::Posters),
            Page::Plugins=>self.plugins.show(ui,&mut self.store,&self.pool),
            Page::Peers=>self.peers.show(ui,&mut self.store,&self.pool),
            Page::Cloud=>self.cloud.show(ui,&mut self.store,&self.pool),
            Page::Trackers=>self.trackers.show(ui,&mut self.store,&self.pool,&self.brand),
            Page::SkipServices=>self.skipping.show(ui,&mut self.store,&self.pool),
            Page::Metadata=>self.metadata.show(ui,&mut self.store,&self.pool,&self.brand),
            Page::Servers=>{
                let (act,refresh)=self.servers.show(ui,&mut self.store,&self.pool,&self.brand,&mut self.connections.marks);
                if refresh{self.connections=Default::default()}
                act
            }
            Page::Collections=>self.collections.show(ui,&mut self.store,&mut self.art,&self.pool),
            Page::Collection(set,folder)=>self.collections.open(ui,&mut self.store,&self.pool,&mut self.art,set,folder),
            Page::Downloads=>self.offline.show(ui,d),
            Page::Home=>self.browse.home(ui,&mut self.art,&self.brand,d,status,&self.pool),
            Page::History=>self.history.show(ui,&mut self.store,&mut self.art,&self.pool),
            Page::HistoryItem(key,i)=>self.history.item(ui,d,key,*i),
            Page::Resume=>history::interrupted(ui,d,&mut self.art),
            Page::Sync=>self.reconcile.show(ui,&mut self.store,&self.pool),
            Page::Account=>self.account.show(ui,&mut self.store,&self.pool,&mut self.art,&self.brand),
            Page::Addons=>self.connections.show(ui,&self.pool,&mut self.store),
            Page::Profiles=>self.viewers.show(ui,&mut self.store,&mut self.art,&self.pool,self.nav.at_root()),
            Page::Settings=>self.settings_action(ui),
            Page::Search|Page::Explore(_)|Page::Library|Page::Network(_)|Page::Genre(_)|Page::Shelf(_)|Page::Catalog(_)|Page::BoxSet(_)|Page::WatchList|Page::Upcoming|Page::Folder(_)|Page::Open=>self.browse.grid(ui,&self.brand,&mut self.art,d,p,status),
            Page::Shuffle(key)=>self.browse.shuffle.show(ui,&mut self.art,d,key),
            Page::Trailer(key)=>browse::handoff(ui,&mut self.art,d,key,&self.trailer),
            Page::Detail(key)=>self.browse.details(ui,&mut self.art,&self.brand,&mut self.store,key,status,&self.pool),
            Page::About=>self.forms.about.show(ui,self.runtime.as_ref().map(|s|match s{Ok(_)=>"libmpv 2.5   ·   Playback engine ready",Err(e)=>e}),&self.brand,&self.pool,&mut self.update),
            _=>self.forms.show(ui,d,p),
        }
    }
}


impl eframe::App for App{
    fn raw_input_hook(&mut self,_ctx:&Context,input:&mut RawInput){
        if let Some(review)=self.review.as_mut(){
            if self.nav.current==Page::Settings&&self.settings.mode()=="settings"{
                for event in &input.events{if let Event::Text(text)=event{review.typed_chars+=text.chars().count()}}
            }else{review.typed_chars=0}
            review.hold_input(input,_ctx,self.player.as_ref());
            review.paste(input)
        }
    }
    fn update(&mut self,ctx:&Context,frame:&mut eframe::Frame){
        kinno_windows::translation::set_language(kinno_windows::customization::effective_language(self.store.data()));
        kinno_windows::mpv::reap(false);
        if let Err(e)=self.offline.jobs.update(&mut self.store){self.notify(e)}
        if self.runtime.is_none(){
            match self.loading.try_recv(){
                Ok(r)=>self.runtime=Some(r),Err(mpsc::TryRecvError::Disconnected)=>self.runtime=Some(Err("Can't start the playback engine.".into())),_=>{}
            }
        }
        // A static page has no periodic redraw. Async jobs and the instance
        // listener signal completion, and clocks wake only their own views.
        if self.offline.jobs.working()||kinno_windows::mpv::retiring(){ctx.request_repaint_after(Duration::from_millis(300));}
        if matches!(self.nav.current,Page::Live|Page::Sports){
            ctx.request_repaint_after(Duration::from_millis(60_100-now()%60_000));
        }
        let d=self.store.data();
        let zoom=self.scale.unwrap_or(1.)*Pref::Scale.number(d) as f32/100.;
        if ctx.input(|i|i.events.iter().any(|e|matches!(e,eframe::egui::Event::WindowFocused(true)))){
            self.system_reduced=platform::reduced_motion();
        }
        let motion=kinno_windows::home_preferences::motion_ms(d,self.system_reduced)==0;
        if zoom!=self.zoom{
            self.zoom=zoom;ctx.set_zoom_factor(zoom);
            if self.scale.is_none(){ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(390.,320.)*zoom));}
        }
        if self.motion!=Some(motion){
            self.motion=Some(motion);ctx.style_mut(|s|{
                s.animation_time=if motion{0.}else{0.1};
                s.scroll_animation=if motion{style::ScrollAnimation::none()}else{style::ScrollAnimation::default()};
            });
        }
        if self.player.is_none()&&self.nav.current==Page::Home&&!browse::navigation::open(ctx){focus::home_arrows(ctx)}
        focus::begin(ctx,self.review.is_some(),Pref::Contrast.on(d));
        self.art.drain(ctx);
        let ready_for_files=self.player.is_none()&&!self.store.data().active().needs_pin()&&self.nav.current!=Page::Profiles;
        // An activation during video, profile choice or import is delivered
        // when that workflow releases the window. The bounded inbox remains
        // owned by the same process, including across a profile unlock.
        let mut activated=false;
        if ready_for_files&&self.forms.copying.is_none(){
        for message in self.owner.messages().collect::<Vec<_>>(){
            activated=true;
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            let batch=match message{
                Activation::Media(path)=>{
                    match Activation::new(Vec::new(),Some(&path)).and_then(|_|self.open_file(&path)){
                        Ok(())=>focus::request("play"),
                        Err(e)=>self.notify(e)
                    }
                    continue
                }
                Activation::Links(batch)=>batch,
            };
            for raw in batch{
                if let Err(e)=self.activate(ctx,&raw){self.notify(e)}
            }
        }}
        let can_hide=Pref::Tray.on(self.store.data())&&ready_for_files&&self.forms.copying.is_none()
            &&!matches!(self.nav.current,Page::Import|Page::Account|Page::Sync|Page::Resume);
        self.tray.handle(ctx,frame,can_hide,self.offline.jobs.working(),activated);
        if self.tray.hidden(){return}
        let busy=self.player.is_some()||self.offline.jobs.working()||self.forms.copying.is_some()||activated;
        if let Some(message)=self.update.tick(ctx,&self.pool,&self.store,&self.nav.current,busy){
            self.notify(message)
        }
        if !matches!(self.nav.current,Page::Live|Page::Sports|Page::TvSettings){self.live.deactivate()}
        if self.nav.current!=Page::Import{self.forms.copying=None}
        if self.nav.current!=Page::Servers{self.servers.suspend()}
        if self.nav.current!=Page::SkipServices{self.skipping=Default::default()}
        if self.nav.current!=Page::Metadata{self.metadata=Default::default()}
        if !matches!(self.nav.current,Page::Posters|Page::Scores){self.enrich=Default::default()}
        if self.nav.current!=Page::Badges{self.badges=Default::default()}
        if self.nav.current!=Page::Plugins{self.plugins=Default::default()}
        if self.nav.current!=Page::Trackers{self.trackers.suspend()}
        if self.nav.current!=Page::Cloud{self.cloud=Default::default()}
        if self.nav.current!=Page::Peers{self.peers=Default::default()}
        if self.player.is_some()||!matches!(self.nav.current,Page::Sources(..)){self.resolve=Default::default()}
        if self.nav.current!=Page::History{self.history.suspend()}
        CopyJob::finish(false);
        if let Some(answer)=CopyJob::take(&mut self.forms.copying){
            let repair=answer.as_ref().ok().and_then(Option::as_ref).and_then(|p|p.repair_count());
            let unchanged=matches!(&answer,Ok(None));
            match answer.and_then(|next|self.store.commit(next)){
                Ok(count)=>{
                    self.reset(ctx);self.nav=Nav::start(self.store.data());focus::request(self.nav.current.first());
                    self.notify(if unchanged{"This copy is already imported. No missing files to restore.".into()}
                    else if let Some(n)=repair{format!("Restored {n} missing {}. Your settings and progress are unchanged.",if n==1{"file"}else{"files"})}
                    else{format!("Imported {count} {}. The originals are unchanged.",if count==1{"profile"}else{"profiles"})});
                }
                Err(e)=>{self.notify(e);focus::request("read-copy")}
            }
        }
        self.account.tick(ctx,&mut self.store,&self.pool,&self.nav.current);
        self.reconcile.tick(ctx,&mut self.store,&self.pool,&self.nav.current,self.player.is_some());
        let mut action=Act::Idle;
        if self.player.is_none(){
            let esc=ctx.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Escape));
            if (esc||ctx.input(|i|i.pointer.button_pressed(PointerButton::Extra1)))&&!browse::navigation::dismiss(ctx)
                &&!browse::card_style::dismiss_preview(ctx){self.notice=None;self.back();}
            if !self.store.data().active().needs_pin()&&self.nav.current!=Page::Profiles&&!browse::navigation::open(ctx){
                if ctx.input_mut(|i|i.consume_key(Modifiers::CTRL,Key::O)){action=Act::File}
                else if ctx.input_mut(|i|i.consume_key(Modifiers::CTRL,Key::Comma)){self.go(Page::Settings)}
                else if ctx.input_mut(|i|i.consume_key(Modifiers::CTRL,Key::K)){self.go(Page::Search);focus::request("find")}
                if let Some(path)=ctx.input(|i|i.raw.dropped_files.first().and_then(|f|f.path.clone()))
                    &&!(self.nav.current==Page::Settings&&self.settings.drop_font(&path))
                    &&let Err(e)=self.open_file(&path){self.notify(e)}
            }
        }
        if self.player.is_none()&&let Page::Trailer(key)=&self.nav.current{
            if let Some(stream)=self.trailer.take()
                &&let Some(t)=browse::find(self.store.data(),key){
                let (id,name)=(t.id.clone(),t.name.clone());
                self.nav.back(self.store.data());
                let anchor=if focus::waiting_for("trailer-watch"){"trailer-watch"}else{"trailer"};
                match self.preview_video(id,name,stream.video){
                    Ok(())=>{
                        self.return_to=Some(anchor.into());
                        if let Some(player)=&mut self.player{player.trailer_id=Some(stream.id);player.trailer_audio=stream.audio}
                    }
                    Err(error)=>self.notify(error),
                }
            }
        }else{self.trailer=Default::default()}
        self.store.retain_routes(self.nav.titles());
        self.browse.guard_comments(&self.nav.current,self.store.data());
        self.browse.guard_tracking(&self.nav.current,self.store.data());
        if self.player.is_some()||!matches!(self.nav.current,Page::Home|Page::Detail(_)){
            self.browse.scores=Default::default()
        }
        if self.player.is_none()&&matches!(action,Act::Idle){
            if let Err(e)=self.browse.discovery.tick(ctx,&mut self.store,&self.pool,&self.nav.current,self.browse.network,self.browse.genre){
                self.notify(e);
            }
            match self.connections.tick(ctx,&self.pool,&mut self.store,&self.nav.current,&self.browse.query){
                Ok(a)=>action=a,Err(e)=>self.notify(e)
            }
        }
        let mut exit=Exit::Stay;
        CentralPanel::default().frame(Frame::NONE.fill(BG)).show(ctx,|ui|{
            // Prevent the player and browser from inheriting each other's
            // scroll offsets, cursor state and AccessKit identifiers.
            let surface=if self.player.is_some(){"player"}else{self.nav.current.label()};
            let mut surface_ui=ui.new_child(UiBuilder::new().id_salt((surface,self.store.data().active_slot)).max_rect(ui.max_rect()));
            if let Some(player)=self.player.as_mut(){
                player.guard_close(ctx,&mut self.store);
                exit=player.show(&mut surface_ui,&mut self.store,self.runtime.as_ref(),&self.brand,&mut self.art);
            }else{
                let menu=browse::navigation::active(ctx,&self.nav.current,self.store.data());
                if menu{
                    surface_ui.disable();surface_ui.set_opacity(1.);
                    ctx.accesskit_node_builder(surface_ui.unique_id(),|node|node.set_hidden());
                }
                let mut clicked=self.normal(&mut surface_ui);
                if menu{clicked=browse::navigation::panel(ui,&self.nav.current,self.store.data())}
                if !matches!(clicked,Act::Idle){action=clicked}
            }
            if let Some((text,since))=&self.notice{
                if since.elapsed()>Duration::from_secs(5){self.notice=None}
                else{
                    ctx.request_repaint_after(Duration::from_millis(5050).saturating_sub(since.elapsed()));
                    let b=widgets::Bounds::get(ui);
                    let p=ctx.layer_painter(LayerId::new(Order::Foreground,Id::new("notification")));
                    let mut job=eframe::egui::text::LayoutJob::simple(text.clone(),medium(15.),FG,(b.inner()-32.).clamp(32.,548.));
                    job.wrap.max_rows=3;
                    let galley=p.layout_job(job);let w=galley.size().x+32.;let h=galley.size().y+26.;
                    let a=rect((b.w-w)*0.5,b.h-h-19.,w,h);
                    p.rect_filled(a,11,HOVER);p.galley(a.min+vec2(16.,13.),galley,FG);
                    widgets::describe(ui,a,text,false);
                }
            }
        });
        if matches!(exit,Exit::ReloadEngine){
            self.runtime=None;
            self.loading=Self::engine(ctx);
            ctx.request_repaint();
            exit=Exit::Stay;
        }else if matches!(exit,Exit::Stay)&&self.player.is_some(){
            let delta=self.player.as_mut().and_then(Player::take_channel);
            let tune=if let Some(delta)=delta{Some(self.live.adjacent(ctx,&self.store,&self.pool,delta))}
                else{self.live.take_tune().map(|r|r.map(|ch|Act::Tune(Box::new(ch))))};
            if let Some(result)=tune{match result{Ok(a)=>action=a,Err(e)=>self.notify(e)}}
        }
        if !matches!(exit,Exit::Stay){
            ctx.request_repaint();
            self.live.stop_tuning();
            let trailer=self.player.as_ref().is_some_and(Player::is_trailer);
            if let Some(mut player)=self.player.take(){
                player.finish_tracking(&mut self.store);
                if let Exit::Choose(key,i)=&exit&&let Some(lookup)=player.take_lookup(*i){
                    self.connections.adopt(key,*i,lookup);
                }
                if let Some(deck)=player.take_deck(){self.browse.player_deck=deck}
                self.browse.home_deck.clear_pick();self.browse.detail_deck.clear_pick();
            }
            if !trailer&&self.store.data().active().interrupted.is_some()&&let Err(e)=self.store.edit(|d|{d.active_mut().interrupted=None;Ok(())}){self.notify(e)}
            if let Some(id)=self.return_to.take(){focus::request(id)}
            if matches!(exit,Exit::Account){action=Act::Go(Page::Account)}
            if let Exit::Choose(key,i)=exit{
                if trailer {
                    if let Page::Detail(key)=&self.nav.current{
                        self.go(Page::Trailer(key.clone()));
                        self.trailer.error=Some("This trailer couldn't play here.".into());
                        focus::request("cancel-handoff");
                    }
                }else{action=Act::Go(Page::Sources(key,i))}
            }
        }
        if !matches!(action,Act::Idle){ctx.request_repaint()}
        if let Err(e)=self.act(ctx,action){self.notify(e)}
        if let Err(e)=self.delivery.tick(ctx,&mut self.store,&self.pool){self.notify(e)}
        self.activity.tick(ctx,self.store.data(),&self.nav.current,self.player.as_ref(),self.settings.failed_activity_stop());
        if let Some(review)=self.review.as_mut(){
            let route=if self.player.is_some(){"player"}else if self.nav.current==Page::Settings{self.settings.mode()}else{self.nav.current.label()};
            review.query_chars=self.settings.search_text().chars().count();
            review.choice=self.browse.shuffle.choice.filter(|_|route=="shuffle");
            review.live=self.live.metrics();review.art=self.art.stats();
            review.scores=self.browse.scores.facts(self.store.data());
            review.tick(ctx,route,&self.store,self.player.as_ref().map(Player::metrics),self.runtime.is_some());
        }
    }
    fn on_exit(&mut self,_gl:Option<&eframe::glow::Context>){
        self.activity.shutdown();
        if let Some(mut player)=self.player.take()&&player.save(&mut self.store,false).is_ok(){
            player.finish_tracking(&mut self.store);
            if !player.is_trailer(){let _=self.store.edit(|d|{d.active_mut().interrupted=None;Ok(())});}
        }
        self.delivery.finish(&mut self.store,&self.pool);
        kinno_windows::integrations::actions::suspend_automatic(self.store.data().active());
        self.forms.copying=None;
        CopyJob::finish(true);
        self.offline.jobs.close(&mut self.store);
        kinno_windows::mpv::reap(true);
        kinno_windows::servers::finish_reports(true);
    }
}

