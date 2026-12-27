//! Tracker sign-in and synchronization are explicit per profile. A data
//! refresh only stages a private snapshot. Applying it is a separate action.
use crate::{nav::{Act,Page},widgets::*};
use eframe::egui::*;
use kinno_windows::{
    focus,integrations::{self,Device,Job,Outcome,Provider,Reply,Tracking,lists},
    model::{Data,now},net,storage::{Store,Result},tasks::{Pool,Ticket},theme::*
};
use std::time::Duration;
use Provider::*;
pub(crate) mod queue;
pub(crate) mod delivery;
mod browser;

pub(crate) fn fixture()->Result<String>{
    if !net::isolated(){return Err("Use the service directly.".into())}
    let port=std::env::var("KINNO_TRACKER_FIXTURE").ok().and_then(|s|s.parse::<u16>().ok())
        .filter(|n|*n>0).ok_or("The review service is unavailable.")?;
    Ok(format!("http://127.0.0.1:{port}"))
}
fn key(p:Provider)->&'static str{match p{Trakt=>"trakt",Simkl=>"simkl",MdbList=>"mdblist",AniList=>"anilist",WeTrakr=>"wetrakr",PublicMetaDb=>"publicmetadb"}}
fn use_case(p:Provider)->&'static str{match p{
    Trakt=>"Watchlist, lists and playback history",Simkl=>"Movies, series and anime",
    MdbList=>"Film lists, ratings and history",AniList=>"Anime lists and watched episodes",
    WeTrakr=>"Personal lists and viewing activity",PublicMetaDb=>"Watchlist and playback progress",
}}
fn id(p:Provider)->String{format!("tracker-{}",key(p))}
fn request(p:Provider,t:&Tracking)->&'static str{if t.connected(p){"tracker-read"}else{"tracker-id"}}
#[derive(Default,Clone,Copy,PartialEq)]
enum Screen{#[default] Main,Restore,Remove,Discard,Apply,Reconnect,Automatic,Additional}
#[derive(Default)]
pub struct Setup{
    browser:browser::Browser,
    review:Option<queue::Review>,
    selected:Option<Provider>,wide:bool,direct:bool,
    managing:bool,return_list:Option<String>,browsing:bool,list:Option<usize>,filter:String,displayed:usize,
    entry:String,secret:String,
    device:Option<Device>,busy:Option<Ticket<Reply>>,screen:Screen,
    phase:Option<integrations::SyncProgress>,
    after:Option<Provider>,error:String,notice:String,previous:Screen,busy_focus:Option<&'static str>,
}
impl Setup{
    pub fn open(&mut self,query:&str){
        *self=Self::default();
        let query=query.trim().to_ascii_lowercase();
        self.selected=Provider::ALL.into_iter().find(|p|query.split_whitespace().any(|w|w.len()>=3&&key(*p).starts_with(w)));
        if self.selected.is_none()&&query.split_whitespace().any(|word|word.starts_with("comment")){self.selected=Some(Trakt)}
        self.direct=self.selected.is_some();
    }
    pub fn suspend(&mut self){if !self.browsing{*self=Self::default()}}
    pub fn back(&mut self)->bool{
        let Some(p)=self.selected else{return false};
        if let Some(review)=&mut self.review{
            if !review.back(){
                self.review=None;
                focus::request("tracker-read")
            }
            return true
        }
        if self.browsing{
            if let Some(i)=self.list.take(){
                self.filter.clear();focus::request(format!("tracker-list-{i}"))
            }else{self.browsing=false;focus::request("tracker-preview")}
            return true
        }
        if self.busy.is_some()||self.device.is_some(){
            self.device=None;self.busy=None;self.browser.exchange=false;self.notice.clear();focus::request(self.return_list.take().unwrap_or_else(||self.busy_focus.take().unwrap_or("tracker-id").into()));self.busy_focus=None;return true
        }
        if self.managing{self.managing=false;self.error.clear();self.notice.clear();focus::request("tracker-visibility");return true}
        if self.screen!=Screen::Main{
            let from=self.screen;
            self.screen=if from==Screen::Reconnect{Screen::Main}else{self.previous};self.after=None;self.error.clear();
            focus::request(match from{
                Screen::Additional=>"tracker-additional",Screen::Automatic=>"tracker-automatic",Screen::Apply=>"tracker-apply",Screen::Remove=>"tracker-disconnect",
                Screen::Restore=>"tracker-restore",Screen::Reconnect=>"tracker-reconnect",_=>"tracker-id"
            });
            if from==Screen::Reconnect{self.entry.clear();self.secret.clear()}
            return true
        }
        if !self.entry.is_empty()||!self.secret.is_empty(){
            self.confirm(Screen::Discard);return true
        }
        if !self.direct&&!self.wide{*self=Self::default();focus::request(id(p));return true}
        false
    }
    fn confirm(&mut self,screen:Screen){
        if matches!(self.screen,Screen::Main|Screen::Reconnect){self.previous=self.screen}
        self.screen=screen;self.notice.clear();self.error.clear();focus::request("tracker-keep")
    }
    fn pick(&mut self,p:Provider,t:&Tracking){
        if self.selected==Some(p)&&self.busy.is_none()&&self.device.is_none(){
            if self.managing||self.browsing{ self.managing=false;self.browsing=false;self.filter.clear();self.list=None;self.error.clear();self.notice.clear() }
            if self.screen==Screen::Main{focus::request(request(p,t))}
            return
        }
        if self.busy.is_some()||self.device.is_some()||!matches!(self.screen,Screen::Main|Screen::Reconnect){return}
        if !self.entry.is_empty()||!self.secret.is_empty(){
            self.after=Some(p);self.confirm(Screen::Discard);return
        }
        let wide=self.wide;
        *self=Self{selected:Some(p),wide,..Default::default()};
        focus::request(request(p,t))
    }
    fn run(&mut self,ctx:&Context,pool:&Pool,job:Result<Job>){
        match job{
            Ok(job)=>{
                self.error.clear();self.notice.clear();
                self.phase=job.progress();
                self.busy=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive)));
                if self.device.is_none(){self.busy_focus.get_or_insert("tracker-read");focus::request("tracker-cancel")}
            }
            Err(e)=>{self.device=None;self.error=e;focus::request(self.return_list.take().unwrap_or_else(||self.busy_focus.take().unwrap_or("tracker-id").into()))}
        }
    }
    fn start(&mut self,ctx:&Context,pool:&Pool,d:&Data,p:Provider,restore:bool){
        let job=if restore{
            Job::restore(d.active(),p,&d.legacy,&self.entry,&self.secret)
        }else{
            Job::connect(d.active(),p,&self.entry,&self.secret).and_then(|j|if net::isolated(){j.fixture(&fixture()?)}else{Ok(j)})
        };
        if restore{self.screen=Screen::Main}
        self.busy_focus=Some(if restore{"tracker-restore"}else{"tracker-id"});
        self.run(ctx,pool,job)
    }
    fn tick(&mut self,ctx:&Context,store:&mut Store,pool:&Pool){
        let Some(p)=self.selected else{return};
        self.browser_tick(ctx,store,p);
        if let Some(reply)=Ticket::take(&mut self.busy){
            self.phase=None;
            let was_browser=std::mem::take(&mut self.browser.exchange);
            let outcome=reply.and_then(|answer|store.edit(|d|answer.apply(d.active_mut())));
            self.error.clear();self.notice.clear();
            let polling=self.device.take().is_some();
            if !matches!(&outcome,Ok(Outcome::Device(_))){self.busy_focus=None}
            match outcome{
                Ok(Outcome::Device(device))=>{
                    self.device=Some(device);
                    if !polling{focus::request("tracker-open")}
                }
                Ok(Outcome::Connected)=>{
                    self.screen=Screen::Main;
                    self.browser=Default::default();
                    self.entry.clear();self.secret.clear();
                    self.notice="Connected. You can review your lists before adding anything.".into();
                    focus::request("tracker-read")
                }
                Ok(Outcome::Synced{titles,progress})=>{
                    if let Some(id)=self.return_list.take(){self.notice="List restored with the latest titles.".into();focus::request(id)}
                    else{self.notice=format!("Updated · {titles} titles and {progress} viewing records.");focus::request("tracker-read")}
                }
                Ok(Outcome::Sent)=>{
                    self.notice="Change sent. Refresh for the latest lists.".into();focus::request("tracker-read");
                }
                Ok(Outcome::Failed(e))|Err(e)=>{
                    if was_browser{self.browser.enabled=true}
                    self.error=e;focus::request(self.return_list.take().unwrap_or_else(||if self.screen==Screen::Reconnect{"tracker-id".into()}else{request(p,&store.data().active().tracking).into()}))
                }
            }
        }
        if let Some(device)=&self.device{
            let now=now();
            if now>=device.expires_ms{
                self.busy=None;self.device=None;self.error="The code expired. Get a new one to continue.".into();focus::request("tracker-start");
            }else if self.busy.is_none()&&device.next_ms<=now{
                self.run(ctx,pool,Job::poll(store.data().active(),device))
            }else{
                let wake=if self.busy.is_some(){500}else{device.next_ms.saturating_sub(now).clamp(10,1000)};
                ctx.request_repaint_after(Duration::from_millis(wake));
            }
        }
    }
    fn directory(&mut self,ui:&mut Ui,t:&Tracking,brand:&Brand){
        for p in Provider::ALL{
            let r=slot(ui,74.).shrink2(vec2(1.,2.));
            let connected=t.connected(p);
            let sub=if connected{t.name(p).unwrap_or("Connected")}else if t.imported(p){"Imported · Review access"}else{use_case(p)};
            let active=self.selected==Some(p);
            let resp=hit(ui,&id(p),r,&format!("{}, {sub}",p.label()),Some(active));
            if ui.is_rect_visible(r){
                let paint=ui.painter();
                if active{selected(paint,r,12)}
                else if resp.hovered()||resp.has_focus(){paint.rect_filled(r,12,HOVER);}
                if resp.has_focus(){outline(paint,r,12)}
                brand.paint_key(paint,Rect::from_center_size(r.left_center()+vec2(33.,0.),vec2(39.,39.)),key(p));
                let title=rect(r.left()+67.,r.top()+10.,r.width()-103.,26.);
                line(paint,title,p.label(),medium(17.),if active{FOCUS}else{FG});
                line(paint,title.translate(vec2(0.,23.)),sub,body(14.),if active{FOCUS}else{DIM});
                if connected{
                    paint.circle_filled(r.right_center()-vec2(21.,0.),9.,ACCENT);
                    icon(paint,r.right_center()-vec2(21.,0.),13.,BG,Icon::Check)
                }else if self.wide&&active||!self.wide{
                    icon(paint,r.right_center()-vec2(20.,0.),17.,if active{ACCENT}else{DIM},Icon::Next)
                }
            }
            if resp.clicked(){self.pick(p,t)}
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,brand:&Brand)->Act{
        let b=Bounds::get(ui);
        if let Some(review)=&mut self.review{return review.show(ui,store,pool)}
        self.tick(ui.ctx(),store,pool);
        self.wide=b.w>=945.;
        let p=store.data().active();
        let profile=p.name.clone();
        if self.wide&&self.selected.is_none(){self.selected=Some(Trakt);focus::request("tracker-trakt")}
        let title=self.selected.filter(|_|!self.wide&&b.h<=459.).map_or("Watch trackers",Provider::label);
        if head(ui,title,(b.w>=610.).then_some(profile.as_str())){return Act::Back}
        let top=82.;
        let w=b.inner().min(if self.wide{1070.}else{643.});
        let x=(b.w-w)*0.5;
        let aside=if self.wide{(w*0.356).min(359.)}else{0.};
        if self.wide||self.selected.is_none(){
            let region=rect(x-4.,top,if self.wide{aside}else{w+8.},b.h-top-8.);
            vertical(ui,"tracker-services",region,|ui|{
                if !self.wide&&b.w<610.{caption(ui,&format!("For {profile}"))}
                self.directory(ui,&p.tracking,brand)
            });
        }
        let Some(provider)=self.selected else{return Act::Idle};
        let left=if self.wide{x+aside+59.}else{x};
        if self.wide{ui.painter().vline(left-31.,top..=(b.h-28.).min(top+454.),Stroke::new(1.,LINE));}
        let mut action=Act::Idle;
        let section=if self.browsing&&self.list.is_some(){"titles"}else if self.browsing{"lists"}else if self.device.is_some(){"device"}else if self.busy.is_some(){"busy"}else if self.browser.waiting{"browser"}else if self.managing{"visibility"}else if !matches!(self.screen,Screen::Main|Screen::Reconnect){"confirm"}
            else if self.screen==Screen::Main&&p.tracking.connected(provider){"connected"}else{"form"};
        vertical(ui,&format!("tracker-{section}-{}",key(provider)),rect(left-4.,top,x+w-left+9.,b.h-top-6.),|ui|{
            if self.browsing{action=self.preview(ui,store,provider);return}
            if b.h>459.{
            let title=slot(ui,77.);
            brand.paint_key(ui.painter(),rect(title.left()+2.,title.center().y-23.,46.,46.),key(provider));
            let connected=store.data().active().tracking.connected(provider);
            let name=if connected{store.data().active().tracking.name(provider).unwrap_or("Connected")}else{provider.label()};
            let detail=if connected{format!("{}   ·   {profile}",provider.label())}else{format!("Connect for {profile}")};
            let line1=rect(title.left()+66.,title.top()+9.,title.width()-70.,33.);
            describe(ui,title,&format!("{name}, {detail}"),true);
            line(ui.painter(),line1,name,bold(23.),FG);
            line(ui.painter(),line1.translate(vec2(0.,26.)),&detail,medium(15.),DIM);
            ui.painter().hline(title.x_range(),title.bottom(),Stroke::new(1.,LINE));
            ui.add_space(10.);
            }else if b.w<610.{
                let name=store.data().active().tracking.name(provider).map_or_else(||format!("For {profile}"),|n|format!("{n}   ·   {profile}"));
                let r=slot(ui,31.);line(ui.painter(),r,&name,medium(15.),DIM);describe(ui,r,&name,false)
            }
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            else if !self.notice.is_empty(){note(ui,&self.notice,FOCUS)}
            match section{
                "browser"=>self.waiting(ui,store,provider),
                "device"=>self.verification(ui),
                "visibility"=>self.visibility(ui,store,pool),
                "busy"=>{
                    let status=self.phase.as_ref().map(|phase|{
                        ui.ctx().request_repaint_after(Duration::from_millis(300));
                        phase.label()
                    });
                    note(ui,status.as_deref().filter(|s|!s.is_empty()).unwrap_or("Contacting the service…"),DIM);
                    let r=slot(ui,54.);
                    if text_button(ui,"tracker-cancel",r,"Cancel",Tone::Neutral){if self.browser.exchange{self.stop_browser(store,provider)}else{action=Act::Back}}
                }
                "confirm"=>action=self.confirmation(ui,store,pool,provider),
                "connected"=>self.ready(ui,store,pool,provider),
                _=>self.form(ui,store,pool,provider)
            }
        });
        action
    }


    fn form(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,p:Provider){
        let d=store.data();let browser=self.browser.enabled;
        let label=if p.device()||browser{"Client ID"}else if p==AniList{"Access token"}else{"API key"};
        let tracking=&d.active().tracking;
        if !tracking.connected(p)&&(tracking.library==Some(p)||tracking.progress==Some(p)){
            note(ui,"This tracker is paused. Reconnect the same account to use your saved choices.",FOCUS)
        }
        let copied=tracking.imported(p);
        if copied{
            note(ui,"A connection was found in the imported copy. Review it before using it here.",FG);
            let r=slot(ui,54.);
            if text_button(ui,"tracker-restore",r,"Review imported access",Tone::Neutral){self.confirm(Screen::Restore)}
        }
        let help=if browser{"Use a registered client ID. Approve access in your browser for this profile."}else if p.device(){"Use your app’s client ID to get a one-time sign-in code."}else{"Use a personal token for this profile only."};
        note(ui,help,DIM);
        caption(ui,label);
        let r=slot(ui,53.);
        let field=edit_line(ui,"tracker-id",rect(r.left(),r.top(),r.width(),47.),&mut self.entry,label,false,true);
        name_field(&field,label);
        let mut submit=field.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter));
        if p==Trakt{
            caption(ui,if browser{"Client secret"}else{"Client secret  ·  Optional"});
            let r=slot(ui,53.);
            let field=edit_line(ui,"tracker-secret",rect(r.left(),r.top(),r.width(),47.),&mut self.secret,if browser{"Required for browser sign-in"}else{"For registered clients that require it"},false,true);
            name_field(&field,if browser{"Client secret, required"}else{"Client secret, optional"});
            submit|=field.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter));
        }
        ui.add_space(10.);
        let r=slot(ui,58.);
        if click(ui,"tracker-start",rect(r.left()+1.,r.top(),r.width().min(199.),48.),if browser{"Open browser"}else if p.device(){"Get sign-in code"}else{"Connect"},Icon::Lock,true,Tone::Primary)||submit{
            if browser{self.start_browser(ui.ctx(),pool,store,p)}else{self.start(ui.ctx(),pool,d,p,false)}
            return
        }
        self.switch_method(ui,p);
        note(ui,if cfg!(windows) { "Kinno saves access for this Windows user. You can choose what to sync after connecting." } else { "Kinno saves access for this Mac user. You can choose what to sync after connecting." },DIM);
        let tracking=&d.active().tracking;
        if !tracking.connected(p)&&(tracking.name(p).is_some()||tracking.snapshot(p).is_some()){
            let r=slot(ui,55.);
            if text_button(ui,"tracker-disconnect",rect(r.left(),r.top(),149.,46.),"Disconnect",Tone::Neutral){self.confirm(Screen::Remove)}
        }
    }
    fn verification(&mut self,ui:&mut Ui){
        let Some(d)=&self.device else{return};
        let remaining=d.expires_ms.saturating_sub(now()).div_ceil(1000);
        let host=url::Url::parse(&d.url).ok().and_then(|u|u.host_str().map(str::to_owned)).unwrap_or_default();
        note(ui,&format!("Enter this code on {host} to allow access."),FG);
        let r=slot(ui,76.);
        ui.painter().rect_filled(r,11,PANEL);
        describe(ui,r,&format!("Sign-in code {}",d.code),false);
        if d.code.len()<=14{
            ui.painter().text(r.center(),Align2::CENTER_CENTER,&d.code,bold(if d.code.len()<=10{32.}else{24.}),FOCUS);
        }else{paragraph(ui.painter(),r.shrink(8.),&d.code,medium(16.),FOCUS,3)}
        note(ui,&format!("Waiting for approval   ·   {}:{:02} left",remaining/60,remaining%60),DIM);
        let r=slot(ui,55.);
        if text_button(ui,"tracker-open",rect(r.left(),r.top(),181.,47.),"Open in browser",Tone::Primary)
            &&let Err(e)=crate::platform::open_https(&d.url){self.error=e}
        if text_button(ui,"tracker-cancel",rect(r.left()+191.,r.top(),109.,47.),"Cancel",Tone::Neutral){self.back();}
    }
    fn confirmation(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,p:Provider)->Act{
        let profile=store.data().active();
        let account=profile.tracking.name(p).unwrap_or("Connected");
        let automatic=format!("Share titles, episodes and playback progress from {} with {} ({account}) as you watch. This may update your watch history. Only new playback events are sent. Changes already waiting still need your review.",profile.name,p.label());
        let extra=format!("Queue {}’s playback for {} ({account}) on {device}. Your viewing progress source stays the same. You can review each update or allow automatic sending separately.",profile.name,p.label(),device=kinno_windows::device_text!("this "));
        let (label,detail,ok,destructive)=match self.screen{
            Screen::Additional=>("Track here too?",extra.as_str(),"Queue updates",false),
            Screen::Automatic=>("Send automatically?",automatic.as_str(),"Allow sending",false),
            Screen::Remove=>("Disconnect this account?","The connection and service lists will be removed from this profile. Titles and progress already copied to Kinno will stay.","Disconnect",true),
            Screen::Restore=>("Use imported access?","This will contact the service using the original registration and may refresh access for the other app. You can sign in separately instead.","Use access",false),
            Screen::Apply=>("Add to this profile?","Kinno will add titles and newer viewing activity from the selected categories. Unsynced local changes are kept for review. Nothing is sent to the tracker.","Add to Kinno",false),
            _=>("Discard this sign-in?","The details you entered haven’t been saved.","Discard",true),
        };
        let r=slot(ui,48.);
        line(ui.painter(),r,label,bold(21.),FG);describe(ui,r,label,true);note(ui,detail,DIM);
        let r=slot(ui,57.);
        let width=(r.width()*0.48).min(155.);
        if text_button(ui,"tracker-keep",rect(r.left(),r.top(),width,47.),if self.screen==Screen::Discard{"Keep editing"}else{"Cancel"},Tone::Neutral){return Act::Back}
        if text_button(ui,"tracker-confirm",rect(r.left()+width+10.,r.top(),width,47.),ok,if destructive{Tone::Danger}else{Tone::Primary}){
            self.error.clear();
            match self.screen{
                Screen::Discard=>{
                    self.entry.clear();self.secret.clear();self.screen=Screen::Main;
                    if let Some(to)=self.after.take(){self.pick(to,&store.data().active().tracking)}
                    else{return Act::Back}
                }
                Screen::Restore=>self.start(ui.ctx(),pool,store.data(),p,true),
                choice=>{
                    let status=store.edit(|d|{
                        let profile=d.active_mut();
                        match choice{
                            Screen::Additional=>integrations::actions::set_additional(profile,p,true)?,
                            Screen::Automatic=>integrations::actions::set_automatic(profile,p,true)?,
                            Screen::Remove=>profile.tracking.disconnect(p)?,
                            Screen::Apply=>integrations::project(profile,p)?,
                            _=>return Err("Select a tracker action.".into())
                        }
                        Ok(())
                    });
                    match status{
                        Ok(())=>{
                            self.screen=Screen::Main;
                            if choice==Screen::Remove{self.entry.clear();self.secret.clear()}
                            self.notice=match choice{
                                Screen::Additional=>kinno_windows::device_text!("Playback updates will wait for your review on this ", "."),
                                Screen::Automatic=>"Automatic playback updates are on for this account.",
                                Screen::Remove=>"Disconnected.",
                                _=>"Import complete. Your local edits are preserved."
                            }.into();
                            focus::request(match choice{Screen::Additional=>"tracker-additional",Screen::Automatic=>"tracker-automatic",_=>request(p,&store.data().active().tracking)})
                        }
                        Err(e)=>self.error=e,
                    }
                }
            }
        }
        Act::Idle
    }



    fn ready(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,p:Provider){
        let t=&store.data().active().tracking;
        let has=t.snapshot(p).is_some();
        let waiting=t.pending(p);
        let uncertain=t.uncertain(p);
        let selected=t.effective_library()==Some(p)||t.effective_progress()==Some(p);
        let r=slot(ui,57.);
        if click(ui,"tracker-read",rect(r.left()+1.,r.top()+3.,r.width().min(if has{136.}else{185.}),48.),if has{"Refresh"}else{"Review lists"},Icon::Retry,true,if has{Tone::Neutral}else{Tone::Primary}){
            self.run(ui.ctx(),pool,Job::sync(store.data().active(),p));return
        }
        if has&&click(ui,"tracker-preview",rect(r.left()+147.,r.top()+3.,(r.width()-149.).min(183.),48.),"View lists",Icon::Library,true,if selected{Tone::Neutral}else{Tone::Primary}){
            self.notice.clear();self.error.clear();self.browsing=true;self.list=None;self.filter.clear();focus::request("tracker-list-0");return
        }
        if waiting>0{
            let r=slot(ui,73.);
            let detail=if uncertain{"Check delivery before retrying".into()}else{format!("{waiting} waiting · Review before sending")};
            if row(ui,"tracker-review",r,"Review changes",&detail,Some(Icon::Clock),None).clicked(){
                self.review=Some(queue::Review::new(store,p));return
            }
        }
        if let Some(snap)=store.data().active().tracking.snapshot(p){
            caption(ui,&format!("{} lists    ·    {} titles    ·    {} watching",snap.lists.len(),snap.titles.len(),snap.progress.len()));
        }else{note(ui,"Review your lists and viewing activity before adding them to this profile.",DIM)}
        if p==MdbList&&has{
            let snap=store.data().active().tracking.snapshot(p).unwrap();
            let hidden=lists::options(store.data().active()).iter().filter(|row|!row.visible).count();
            let desc=if snap.lists_incomplete{"Some lists are missing. Refresh to check again.".into()}else if hidden>0{format!("{hidden} hidden on this profile")}else{"Show or hide individual lists".into()};
            let r=slot(ui,69.);
            if row(ui,"tracker-visibility",r,"Manage lists",&desc,Some(Icon::Sliders),None).clicked(){
                self.managing=true;self.error.clear();self.notice.clear();focus::request("tracker-visibility-done");return
            }
        }
        for (library,label,control) in [(true,"Library","tracker-library"),(false,"Viewing progress","tracker-progress")]{
            let t=&store.data().active().tracking;
            let current=if library{t.effective_library()}else{t.effective_progress()};
            let stored=if library{t.library}else{t.progress};
            let detail=if current==Some(p){format!("Use {} on this profile",p.label())}
                else if stored==Some(p){"Paused · Select to use this account".into()}
                else if let Some(other)=current{format!("Currently using {}",other.label())}
                else{"Keep in Kinno".into()};
            let r=slot(ui,70.);
            if toggle_row(ui,control,r,label,&detail,current==Some(p)).clicked(){
                if let Err(e)=store.edit(|d|{
                    let t=&mut d.active_mut().tracking;
                    let to=(current!=Some(p)).then_some(p);
                    if library{t.select_library(to)}else{t.select_progress(to)}
                }){self.error=e}else{self.error.clear();self.notice.clear()}
                return
            }
        }
        let primary=store.data().active().tracking.effective_progress()==Some(p);
        if primary||store.data().active().tracking.progress!=Some(p){
            let enabled=if primary{integrations::actions::reporting(store.data().active(),p)}
                else{integrations::actions::additional(store.data().active(),p)};
            let r=slot(ui,72.);
            let automatic=integrations::actions::automatic(store.data().active(),p);
            let control=if primary{"tracker-report"}else{"tracker-additional"};
            let label=if primary{"Record playback"}else{"Also track playback here"};
            let detail=if p==AniList{"Completed anime only"}else if automatic{"Record titles and progress"}else{kinno_windows::device_text!("Queue for review on this ")};
            if toggle_row(ui,control,r,label,detail,enabled).clicked(){
                if !primary&&!enabled{self.confirm(Screen::Additional);return}
                match store.edit(|d|if primary{integrations::actions::set_reporting(d.active_mut(),p,!enabled)}
                    else{integrations::actions::set_additional(d.active_mut(),p,false)}){
                    Ok(())=>{
                        self.error.clear();
                        self.notice=if enabled{"Stopped recording new events. Discard earlier events from Review changes."}else{"Eligible videos will queue local playback updates. Send each one from Review changes."}.into()
                    }
                    Err(e)=>self.error=e
                }
                focus::request(control);return
            }
            if enabled{
                let r=slot(ui,72.);
                let detail=if automatic&&waiting>0{"Review waiting changes first"}else if automatic{"New playback events only"}else{"Off · Review each update"};
                if toggle_row(ui,"tracker-automatic",r,"Send automatically",detail,automatic).clicked(){
                    if automatic{
                        match store.edit(|d|integrations::actions::set_automatic(d.active_mut(),p,false)){
                            Ok(())=>{self.notice="Automatic sending is off. New playback updates wait for review.".into();self.error.clear()}
                            Err(e)=>self.error=e
                        }
                        focus::request("tracker-automatic")
                    }else{self.confirm(Screen::Automatic)}
                    return
                }
            }
        }
        if has&&selected{
            let r=slot(ui,60.);
            if text_button(ui,"tracker-apply",rect(r.left(),r.top()+5.,198.,48.),"Add to this profile",Tone::Primary){self.confirm(Screen::Apply)}
        }
        note(ui,"Adding titles copies the selected lists and viewing progress to this profile.",DIM);
        ui.add_space(10.);
        let r=slot(ui,56.);
        if text_button(ui,"tracker-reconnect",rect(r.left(),r.top(),136.,46.),"Reconnect",Tone::Quiet){
            self.screen=Screen::Reconnect;self.notice.clear();self.error.clear();focus::request("tracker-id")
        }
        if text_button(ui,"tracker-disconnect",rect(r.left()+142.,r.top(),149.,46.),"Disconnect",Tone::Neutral){self.confirm(Screen::Remove)}
    }
}



impl Setup{
    fn visibility(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool){
        let choices=lists::options(store.data().active());
        let r=slot(ui,59.);
        let name=rect(r.left(),r.top(),r.width()-116.,46.);
        describe(ui,name,"List visibility",true);
        line(ui.painter(),name,"List visibility",bold(21.),FG);
        if text_button(ui,"tracker-visibility-done",rect(r.right()-102.,r.top(),102.,46.),"Done",Tone::Neutral){self.back();return}
        note(ui,"Hide a list from this profile’s tracker view. Showing it again fetches the latest titles. Saved titles stay in your library.",DIM);
        if choices.is_empty(){note(ui,"There are no optional lists to show yet.",FG)}
        for (i,choice) in choices.into_iter().enumerate(){
            let id=format!("tracker-visible-{i}");
            let r=slot(ui,71.);
            if toggle_row(ui,&id,r,&choice.name,if choice.visible{"Shown in tracker lists"}else{"Hidden · Show and refresh"},choice.visible).clicked(){
                self.notice.clear();self.error.clear();
                if choice.visible{
                    match store.edit(|d|lists::hide(d.active_mut(),&choice.key)){
                        Ok(())=>focus::request(id),Err(e)=>{self.error=e;focus::request(id)}
                    }
                }else{
                    self.return_list=Some(id);
                    self.run(ui.ctx(),pool,Job::show_list(store.data().active(),&choice.key));
                }
                return
            }
        }
    }
    fn preview(&mut self,ui:&mut Ui,store:&mut Store,p:Provider)->Act{
        let active=store.data().active();
        let Some(feed)=active.tracking.snapshot(p)else{
            self.browsing=false;self.list=None;focus::request("tracker-read");return Act::Idle
        };
        let Some(n)=self.list else{
            let r=slot(ui,47.);
            let heading=format!("{} lists",p.label());
            line(ui.painter(),r,&heading,bold(22.),FG);describe(ui,r,&heading,true);
            for (i,list)in feed.lists.iter().enumerate(){
                let r=slot(ui,69.);
                let count=list.titles.len();
                let sub=match count{0=>"Empty".into(),1=>"1 title".into(),n=>format!("{n} titles")};
                if row(ui,&format!("tracker-list-{i}"),r,&list.name,&sub,Some(Icon::Library),None).clicked(){
                    self.list=Some(i);self.displayed=24;self.filter.clear();focus::request("tracker-filter")
                }
            }
            let r=slot(ui,68.);
            if row(ui,&format!("tracker-list-{}",feed.lists.len()),r,"All titles","Includes watch history",Some(Icon::Clock),None).clicked(){
                self.list=Some(feed.lists.len());self.displayed=24;self.filter.clear();focus::request("tracker-filter")
            }
            note(ui,"Open a title for details. Your Library stays the same until you save it.",DIM);
            return Act::Idle
        };
        let list=feed.lists.get(n);
        let name=list.map_or("All titles",|l|l.name.as_str());
        let title=slot(ui,48.);
        line(ui.painter(),title,name,bold(22.),FG);describe(ui,title,name,true);
        let r=slot(ui,56.);
        let (changed,enter)=search(ui,"tracker-filter",rect(r.left(),r.top(),r.width(),46.),&mut self.filter,"Find a title");
        if changed{self.displayed=24}
        let query=self.filter.trim().to_lowercase();
        let mut open=None;
        if !self.error.is_empty(){note(ui,&self.error,ERROR)}
        let mut count=0usize;
        let order=if let Some(l)=list{
            let by_id=feed.titles.iter().enumerate().map(|(i,t)|(t.key(),i)).collect::<std::collections::HashMap<_,_>>();
            l.titles.iter().filter_map(|k|by_id.get(k).copied()).collect::<Vec<_>>()
        }else{(0..feed.titles.len()).collect()};
        let cards=order.into_iter().map(|i|&feed.titles[i])
            .filter(|t|query.is_empty()||t.name.to_lowercase().contains(&query)).collect();
        use crate::browse::catalog::{distinct,Keep};
        for t in distinct(ui.ctx(),store.data(),cards,Keep::First){
            let i=crate::browse::token(t);
            if count>=self.displayed{
                let r=slot(ui,55.);
                if text_button(ui,"more-tracker-titles",r,"Show more",Tone::Neutral){
                    self.displayed+=24;focus::request(format!("tracked-title-{i}"))
                }
                break
            }
            let mut info=if t.kind=="movie"{"Movie"}else{"Series"}.to_owned();
            if !t.year.is_empty(){info.push_str("   ·   ");info.push_str(&t.year)}
            if let Some(pos)=t.episodes.iter().filter_map(|e|feed.progress.get(&t.episode_key(e))).max_by_key(|p|p.updated_ms){
                if pos.completed{info.push_str("   ·   Watched")}
                else if pos.position_ms>0{info.push_str(&format!("   ·   {}",kinno_windows::model::time(pos.position_ms as f64/1000.)))}
            }
            let r=slot(ui,69.);
            if row(ui,&format!("tracked-title-{i}"),r,&t.name,&info,Some(Icon::Film),None).clicked()||enter&&count==0{open=Some(t.clone())}
            count+=1;
        }
        if count==0{note(ui,if query.is_empty(){"This list is empty."}else{"No matching titles."},DIM)}
        if let Some(t)=open{
            match store.edit(|d|{
                let profile=d.active_mut();
                if let Some(k)=integrations::preview_key(profile,&t,p)?{
                    integrations::choices::remember_origin(profile,&k,&t,p);
                    return Ok(k)
                }
                let k=t.key();
                if profile.titles.iter().any(|s|s.key()==k){return Err("That title is already in a different catalog.".into())}
                profile.add_title(t);Ok(k)
            }){
                Ok(key)=>return Act::Go(Page::Detail(key)),
                Err(e)=>self.error=e,
            }
        }
        Act::Idle
    }
}

