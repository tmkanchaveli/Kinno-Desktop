//! Peer preferences and isolated cache management. Neither probing the
//! installation nor enabling the source list can initialize a peer stream.
use super::*;
use kinno_windows::peer::{self,Settings as Options,CacheState};
#[derive(Clone,Copy,Default,PartialEq)]
enum Screen{#[default]Main,Enable,Share,Storage,Location,Performance,Clear,Reset}
struct Report{engine:bool,cache:Result<CacheState>}
#[derive(Default)]
pub struct Peers{
    checking:Option<Ticket<Report>>,
    report:Option<Report>,
    clearing:Option<Ticket<u64>>,
    screen:Screen,
    message:String,
    error:String,
}
fn capacity(options:&Options)->&'static str{
    match options.cache{
        peer::Cache::None=>"No disk cache",peer::Cache::Gb2=>"2 GB",peer::Cache::Gb5=>"5 GB",peer::Cache::Gb10=>"10 GB"
    }
}
fn performance(options:&Options)->&'static str{
    match options.profile{peer::Profile::Soft=>"Light",peer::Profile::Balanced=>"Balanced",peer::Profile::Fast=>"Fast"}
}
impl Peers{
    fn inspect(&mut self,ctx:&Context,pool:&Pool,store:&Store){
        let scope=store.data().active().peer_scope();let root=store.root().to_owned();
        self.checking=Some(pool.submit(ctx,move |_,_|Ok(Report{engine:peer::verify_installation().is_ok(),cache:scope.and_then(|s|s.map_or_else(||Ok(CacheState::default()),|s|peer::cache_state_for(&root,s)))})))
    }
    fn change(&mut self,screen:Screen,focus:&str){
        self.screen=screen;self.message.clear();self.error.clear();focus::request(focus)
    }
    pub fn back(&mut self)->bool{
        let id=match self.screen{
            Screen::Main=>return false,Screen::Enable=>"peer-visible",Screen::Share=>"peer-share",
            Screen::Storage=>"peer-storage",Screen::Location=>"peer-location",Screen::Performance=>"peer-mode",Screen::Clear=>"peer-clear",Screen::Reset=>"peer-reset",
        };
        self.change(Screen::Main,id);true
    }
    fn save(&mut self,store:&mut Store,key:&str,value:&str){
        let result=store.edit(|d|{
            let p=d.active_mut();
            if p.needs_pin(){return Err("Unlock this profile first.".into())}
            if key=="reset"{for k in peer::KEYS{peer::set(&mut p.settings,k,None)?}}
            else{peer::set(&mut p.settings,key,Some(value))?}
            if key=="p2p_enabled"&&value=="true"{p.ensure_peer_scope()?;}
            p.fetched.clear();
            Ok(())
        });
        match result{
            Ok(())=>{
                if key=="p2p_enabled"{self.checking=None;self.report=None}
                self.error.clear();self.message.clear();self.back();
            }
            Err(e)=>self.error=e
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        let p=store.data().active();
        let config=Options::from(&p.settings);
        let name=p.name.clone();
        let scope=p.peer_scope();
        if let Some(result)=Ticket::take(&mut self.clearing){
            match result{
                Ok(n)=>{self.message=format!("Cleared {} from this profile.",crate::offline::amount(n));}
                Err(e)=>self.error=e,
            }
            self.report=None;focus::request("peer-clear")
        }
        if let Some(answer)=Ticket::take(&mut self.checking){
            self.report=Some(answer.unwrap_or_else(|e|Report{engine:false,cache:Err(e)}))
        }
        if self.checking.is_none()&&self.report.is_none()&&self.clearing.is_none(){self.inspect(ui.ctx(),pool,store)}
        let b=Bounds::get(ui);let w=b.inner().min(690.);
        let title=match self.screen{
            Screen::Enable=>"Show peer sources?",Screen::Share=>"Allow uploads?",Screen::Storage=>"Cache limit",Screen::Location=>"Cache location",
            Screen::Performance=>"Peer connections",Screen::Clear=>"Clear peer cache?",Screen::Reset=>"Reset peer settings?",Screen::Main=>"Peer playback"
        };
        if head(ui,title,(b.w>680.).then_some(&name)){return Act::Back}
        let mut act=Act::Idle;
        vertical(ui,&format!("peer-{}",self.screen as u8),rect((b.w-w)/2.-4.,81.,w+8.,b.h-85.),|ui|{
            if b.w<=680.{caption(ui,&format!("For {name}"))}
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}else if !self.message.is_empty(){note(ui,&self.message,FOCUS)}
            match self.screen{
                Screen::Main=>{
                    caption(ui,"Playback");
                    for (id,title,description,enabled,key,next) in [
                        ("peer-visible","Show peer sources","Review each file before connecting",config.enabled,"p2p_enabled",Screen::Enable),
                        ("peer-share","Allow uploads","Requires approval each time you play",config.upload,"enable_upload",Screen::Share),
                        ("peer-stats","Hide peer statistics","Remove transfer rates from playback controls",config.hide_stats,"hide_torrent_stats",Screen::Main)
                    ]{
                        let r=slot(ui,72.);
                        if toggle_row(ui,id,r,title,description,enabled).clicked(){
                            if !enabled&&next!=Screen::Main{self.change(next,"peer-cancel")}
                            else{self.save(store,key,if enabled{"false"}else{"true"});focus::request(id)}
                            return
                        }
                    }
                    let r=slot(ui,71.);
                    if row(ui,"peer-mode",r,"Peer connections",performance(&config),Some(Icon::Sliders),None).clicked(){
                        self.change(Screen::Performance,&format!("peer-{}",config.profile.key()));return
                    }
                    ui.add_space(14.);caption(ui,"Local storage");
                    let r=slot(ui,71.);
                    if row(ui,"peer-storage",r,"Cache limit",capacity(&config),Some(Icon::Folder),None).clicked(){
                        self.change(Screen::Storage,&format!("peer-{}",config.cache.key()));return
                    }
                    let r=slot(ui,65.);
                    if row(ui,"peer-location",r,"Cache location","Private to this profile",Some(Icon::Lock),None).clicked(){
                        self.change(Screen::Location,"peer-location-done");return
                    }
                    let status=match &self.report{
                        Some(r)=>match &r.cache{
                            Ok(state) if state.busy=>"Wait for playback to stop".into(),
                            Ok(state) if state.bytes==0=>"Empty".into(),
                            Ok(state)=>crate::offline::amount(state.bytes),
                            Err(_)=>"Check this profile’s cache folder".into(),
                        }
                        None if self.clearing.is_some()=>"Clearing…".into(),_=>"Checking…".into(),
                    };
                    let r=slot(ui,71.);
                    if row(ui,"peer-clear",r,"Clear peer cache",&status,Some(Icon::Retry),None).clicked(){
                        match self.report.as_ref().map(|r|&r.cache){
                            Some(Ok(s)) if !s.busy&&s.bytes>0=>self.change(Screen::Clear,"peer-cancel"),
                            Some(Ok(s)) if s.busy=>self.error="Wait for playback to stop.".into(),
                            Some(Err(e))=>self.error=e.clone(),
                            Some(Ok(_))=>self.message="The cache is empty.".into(),None=>{}
                        }
                        return
                    }
                    ui.add_space(12.);
                    let r=slot(ui,55.);
                    if text_button(ui,"peer-recheck",rect(r.left(),r.top(),118.,46.),"Check again",Tone::Neutral){
                        self.message.clear();self.error.clear();
                        if self.clearing.is_none(){self.inspect(ui.ctx(),pool,store)}
                    }
                    if text_button(ui,"peer-reset",rect(r.left()+131.,r.top(),142.,46.),"Reset settings",Tone::Quiet){
                        self.change(Screen::Reset,"peer-cancel")
                    }
                    if let Some(report)=&self.report{
                        note(ui,if report.engine{"The peer playback component passed its file check."}else{kinno_windows::device_text!("The optional playback component is unavailable. You can review peer sources, but they cannot play on this ", ".")},DIM)
                    }
                }
                Screen::Location=>{
                    note(ui,"Kinno keeps temporary video files in a separate folder for each profile. Clearing this folder in Settings leaves your downloads intact.",FG);
                    match &scope{
                        Ok(Some(owner))=>{
                            caption(ui,kinno_windows::device_text!("Folder on this "));
                            let file=store.root().join(owner.folder()).join("cache");
                            let raw=file.to_string_lossy();
                            let path=raw.strip_prefix(r"\\?\").unwrap_or(&raw);
                            note(ui,path,FOCUS);
                            note(ui,"This folder is created on first use. Choosing No disk cache stops new video files from being stored.",DIM);
                        }
                        Ok(None) if config.enabled=>note(ui,"When you review your first peer source, Kinno will assign this profile a private folder.",DIM),
                        Ok(None)=>note(ui,"Turn on peer sources to assign this profile a folder.",DIM),
                        Err(e)=>note(ui,e,ERROR)
                    }
                    let r=slot(ui,62.);
                    if text_button(ui,"peer-location-done",rect(r.left(),r.top()+6.,115.,47.),"Done",Tone::Neutral){act=Act::Back}
                }
                Screen::Performance=>{
                    note(ui,"Applies the next time you connect. Use Light to reduce network activity.",DIM);
                    for profile in peer::Profile::ALL{
                        let r=slot(ui,66.);
                        let key=profile.key();
                        if row(ui,&format!("peer-{key}"),r,performance(&Options{profile,..config}),"",None,Some(config.profile==profile)).clicked(){
                            self.save(store,"torrent_profile",key);return
                        }
                    }
                }
                Screen::Storage=>{
                    note(ui,"This profile has a separate cache. Reducing the limit takes effect next time you play. Existing downloads are unaffected.",DIM);
                    for cache in peer::Cache::ALL{
                        let r=slot(ui,66.);
                        let key=cache.key();
                        if row(ui,&format!("peer-{key}"),r,capacity(&Options{cache,..config}),"",None,Some(config.cache==cache)).clicked(){
                            self.save(store,"cache_size",key);return
                        }
                    }
                }
                action=>{
                    let (text,label)=match action{
                        Screen::Enable=>("When you play a peer source, other peers can see your IP address. Choose only content you have permission to use. Kinno will ask before each connection.","Show sources"),
                        Screen::Share=>(kinno_windows::device_text!("Other peers can download parts of the video from this ", ". This uses your connection and can increase data charges. You still need to approve each stream."),"Allow uploads"),
                        Screen::Clear=>("This clears idle peer data for this profile only. Your offline downloads, saved progress and other profiles stay in place.","Clear cache"),
                        _=>("Hide peer sources, turn off uploads, restore connection and cache defaults and show statistics. Cached files stay in place.","Reset settings"),
                    };
                    note(ui,text,FG);
                    let r=slot(ui,66.);
                    if text_button(ui,"peer-cancel",rect(r.left(),r.top()+8.,107.,46.),"Cancel",Tone::Neutral){act=Act::Back}
                    if text_button(ui,"peer-confirm",rect(r.left()+119.,r.top()+8.,155.,46.),label,if action==Screen::Clear{Tone::Danger}else{Tone::Primary}){
                        match action{
                            Screen::Enable=>self.save(store,"p2p_enabled","true"),
                            Screen::Share=>self.save(store,"enable_upload","true"),
                            Screen::Clear=>{
                                let root=store.root().to_owned();
                                self.back();self.report=None;self.checking=None;
                                self.clearing=Some(pool.submit(ui.ctx(),move |_,alive|{
                                    kinno_windows::tasks::check(alive)?;
                                    peer::clear_cache_for(&root,scope?.ok_or("This profile has no cache.")?)
                                }))
                            }
                            _=>self.save(store,"reset","")
                        }
                    }
                }
            }
        });
        act
    }
}
