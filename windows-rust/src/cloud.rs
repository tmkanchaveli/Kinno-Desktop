//! Connections and optional media. Signed links, device tokens and pending file
//! choices live for this route only. They never enter the library or the queue.
use crate::{widgets::*,nav::Act};
use eframe::egui::*;
use kinno_windows::{
    focus,integrations::debrid::{self as service,CloudItem,Device,FileChoice,Job,Outcome,Provider,Reply,Settings},
    model::{now,Profile,Source,Title,Episode},net,storage::{Store,Result},tasks::{Pool,Ticket},theme::*,
};
use std::time::Duration;
mod filters;
mod peers;
pub use peers::Peers;
mod resolve;
pub use resolve::Resolve;

pub struct Playback{
    pub title:Title,pub episode:usize,pub source:Source,pub return_id:String,pub cloud:bool,pub peer:Option<kinno_windows::peer::Stream>,
}
fn run(ctx:&Context,pool:&Pool,job:Job)->Ticket<Reply>{
    pool.submit(ctx,move|agent,alive|job.run(agent,alive))
}
fn connection(job:Result<Job>)->Result<Job>{
    let job=job?;
    if net::isolated(){job.fixture(&crate::trackers::fixture()?)}else{Ok(job)}
}
fn copy_code(ctx:&Context,code:&str,isolated:bool)->bool{
    // A detached output queue has no window integration or system clipboard.
    let review=isolated.then(Context::default);
    let target=review.as_ref().unwrap_or(ctx);
    target.copy_text(code.to_owned());
    !isolated||target.output(|o|matches!(o.commands.as_slice(),[OutputCommand::CopyText(value)] if value==code))
}
#[test]
fn copy_sends_only_the_displayed_code_and_isolates_review_output(){
    let ctx=Context::default();
    assert!(copy_code(&ctx,"review-21",true));
    assert!(ctx.output(|o|o.commands.is_empty()));
    assert!(copy_code(&ctx,"sample-43",false));
    assert!(ctx.output(|o|matches!(o.commands.as_slice(),[OutputCommand::CopyText(text)] if text=="sample-43")));
}
fn commit(ticket:&mut Option<Ticket<Reply>>,store:&mut Store)->Option<Result<Outcome>>{
    Ticket::take(ticket).map(|answer|answer.and_then(|reply|store.edit(|d|{
        let p=d.active_mut();let result=reply.apply(p)?;
        if matches!(result,Outcome::Connected(_)){p.fetched.clear()}
        Ok(result)
    })))
}
fn detail(folder:&str,size:u64)->String{
    let size=if size==0{String::new()}else{crate::offline::amount(size)};
    [folder,&size].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join("   ·   ")
}
#[derive(Default,PartialEq,Eq,Clone,Copy)]
enum View{#[default] Directory,Account,Login,Remove,Library,Filters}
#[derive(Default)]
pub struct Panel{
    view:View,selected:Option<Provider>,device:Option<Device>,
    task:Option<Ticket<Reply>>,error:String,notice:String,waiting:String,
    secret:String,device_login:bool,query:String,library:Vec<CloudItem>,opening:Option<usize>,
    filters:filters::Editor,
}
impl Panel{
    pub fn open(&mut self,q:&str){
        *self=Self::default();
        let query=q.trim().to_lowercase();
        if let Some(p)=Provider::ALL.into_iter().find(|p|query.contains(p.id())){
            self.selected=Some(p);self.view=View::Account;
        }else if query.split_whitespace().any(|w|matches!(w,"filters"|"codec"|"hdr"|"quality"|"template"|"sort"|"limit"|"limits"|"resolution"|"size"|"advanced"|"rules")){
            self.view=View::Filters
        }
    }
    fn provider(&self)->Provider{self.selected.unwrap_or(Provider::Torbox)}
    fn reset(&mut self){self.error.clear();self.notice.clear()}
    fn go(&mut self,view:View,id:impl Into<String>){
        self.reset();self.view=view;self.device=None;self.task=None;self.secret.clear();self.query.clear();
        self.library.clear();self.opening=None;self.device_login=false;
        focus::request(id)
    }
    fn enter(&mut self,p:Provider,settings:&Settings){
        self.selected=Some(p);
        if settings.connected(p){self.go(View::Account,"cloud-access")}
        else{self.go(View::Login,"cloud-secret")}
    }
    pub fn back(&mut self)->bool{
        if self.task.is_some()||self.device.is_some(){
            self.task=None;self.device=None;self.reset();
            let to=self.waiting.clone();self.opening=None;
            focus::request(to);return true
        }
        match self.view{
            View::Directory=>return false,
            View::Library=>self.go(View::Account,"cloud-library"),
            View::Remove=>self.go(View::Account,"cloud-disconnect"),
            View::Filters=>{
                if !self.filters.back(){self.go(View::Directory,"cloud-filters")}
            }
            View::Login|View::Account=>self.go(View::Directory,format!("cloud-{}",self.provider().id())),
        }
        true
    }
    fn start(&mut self,ctx:&Context,pool:&Pool,id:impl Into<String>,job:Result<Job>){
        self.reset();self.waiting=id.into();
        match job{
            Ok(j)=>{
                self.task=Some(run(ctx,pool,j));
                if self.device.is_none(){focus::request("cloud-cancel")}
            }
            Err(e)=>{self.error=e;self.device=None;focus::request(&self.waiting)}
        }
    }
    fn update(&mut self,ctx:&Context,store:&mut Store,pool:&Pool)->Act{
        if let Some(answer)=commit(&mut self.task,store){
            match answer{
                Ok(Outcome::Connected(p))=>{
                    self.selected=Some(p);
                    self.go(View::Account,"cloud-access");
                    self.notice=format!("Connected to {}.",p.label())
                }
                Ok(Outcome::Device(d))=>{
                    if self.device.is_none(){focus::request("cloud-open")}
                    self.device=Some(d);
                }
                Ok(Outcome::Cloud(items))=>{
                    let previous=self.query.clone();
                    self.go(View::Library,"cloud-search");self.query=previous;self.library=items;
                }
                Ok(Outcome::Playable(source))=>{
                    let Some(i)=self.opening.take()else{return Act::Idle};
                    if let Some(item)=self.library.get(i){
                        let key=item.identity();
                        let title=Title{id:format!("cloud-{key}"),kind:"cloud".into(),name:item.name.clone(),
                            provider:format!("debrid:{}",item.provider.id()),episodes:vec![Episode{id:"cloud".into(),..Default::default()}],
                            ..Default::default()};
                        return Act::Cloud(Box::new(Playback{title,episode:0,source:*source,return_id:format!("cloud-item-{i}"),cloud:true,peer:None}))
                    }
                }
                Err(e)=>{
                    self.error=e;self.device=None;self.opening=None;
                    focus::request(&self.waiting)
                }
                _=>self.error="This response belongs to another request.".into()
            }
        }
        if let Some(d)=&self.device{
            let time=now();
            if time>=d.expires_ms{
                self.device=None;self.task=None;self.error="This sign-in code expired. Get a new code.".into();focus::request("cloud-authorize")
            }else if time>=d.next_ms&&self.task.is_none(){
                let job=Job::poll(store.data().active(),d);
                self.start(ctx,pool,"cloud-authorize",job)
            }else{ctx.request_repaint_after(Duration::from_millis(d.next_ms.saturating_sub(time).clamp(250,1000)))}
        }
        Act::Idle
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        let result=self.update(ui.ctx(),store,pool);
        if !matches!(result,Act::Idle){return result}
        let b=Bounds::get(ui);let p=store.data().active();
        let settings=Settings::from_profile(p);
        if self.view==View::Account&&!settings.connected(self.provider()){self.enter(self.provider(),&settings)}
        let title=match self.view{
            View::Directory=>"Debrid services",View::Library=>"Cloud library",View::Filters=>"Source filters",_=>self.provider().label()
        };
        if head(ui,title,(b.w>=655.).then_some(p.name.as_str())){return Act::Back}
        let width=b.inner().min(694.);
        let name=p.name.clone();
        let id=format!("debrid-{:?}-{}-{}-{}",self.view as u8,self.task.is_some(),self.device.is_some(),self.filters.step());
        let mut act=Act::Idle;
        vertical(ui,&id,rect((b.w-width)/2.-4.,81.,width+8.,b.h-85.),|ui|{
            if b.w<655.{caption(ui,&format!("For {name}"))}
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            else if !self.notice.is_empty(){note(ui,&self.notice,FOCUS)}
            if let Some(d)=&self.device{
                let remaining=d.expires_ms.saturating_sub(now()).div_ceil(1000);
                let domain=url::Url::parse(&d.url).ok().and_then(|u|u.host_str().map(str::to_owned)).unwrap_or_default();
                note(ui,&format!("Enter the code on {domain}. Only approve the device you recognize."),FG);
                let r=slot(ui,78.);
                ui.painter().rect_filled(r,12,PANEL);
                let code_box=rect(r.left()+14.,r.top(),r.width()-135.,r.height());
                line(ui.painter(),code_box,&d.code,bold(if code_box.width()<186.{18.}else{25.}),FOCUS);
                if text_button(ui,"cloud-copy",rect(r.right()-112.,r.top()+15.,100.,48.),"Copy code",Tone::Neutral){
                    if copy_code(ui.ctx(),&d.code,net::isolated()){self.notice="Code copied.".into()}
                    else{self.error="Couldn’t copy the code.".into()}
                    focus::request("cloud-copy")
                }
                describe(ui,r,&format!("Sign-in code {}",d.code),false);
                caption(ui,&format!("Code expires in {}:{:02}",remaining/60,remaining%60));
                let r=slot(ui,60.);
                if text_button(ui,"cloud-open",rect(r.left(),r.top(),175.,47.),"Open sign-in page",Tone::Primary)
                    &&let Err(e)=crate::platform::open_https(&d.url){self.error=e}
                if text_button(ui,"cloud-cancel",rect(r.left()+185.,r.top(),110.,47.),"Cancel",Tone::Neutral){act=Act::Back}
                return
            }
            if self.task.is_some(){
                note(ui,if self.opening.is_some(){"Opening a private link…"}else{"Contacting the service…"},DIM);
                let r=slot(ui,55.);
                if text_button(ui,"cloud-cancel",rect(r.left(),r.top(),124.,47.),"Cancel",Tone::Neutral){act=Act::Back}
                return
            }
            match self.view{
                View::Directory=>self.directory(ui,store,&settings),
                View::Account=>self.account(ui,store,pool,&settings),
                View::Login=>self.login(ui,store.data().active(),pool),
                View::Library=>self.library(ui,store.data().active(),pool),
                View::Filters=>self.filters.show(ui,store),
                View::Remove=>self.disconnect(ui,store),
            }
        });
        act
    }
    fn save(&mut self,store:&mut Store,k:&str,v:&str)->bool{
        self.reset();
        match store.edit(|d|{
            let p=d.active_mut();
            if p.needs_pin(){return Err("Unlock this profile first.".into())}
            if k==service::PREFERRED&&Provider::parse(v).is_none_or(|pr|!Settings::from_profile(p).connected(pr)){
                return Err("Connect the service first.".into())
            }
            p.settings.insert(k.into(),v.into());p.fetched.clear();
            Ok(())
        }){
            Ok(())=>true,Err(e)=>{self.error=e;false}
        }
    }
}


impl Panel{
    fn directory(&mut self,ui:&mut Ui,store:&mut Store,s:&Settings){
        caption(ui,"Accounts");
        for p in Provider::ALL{
            let connected=s.connected(p);
            let detail=if s.provider==Some(p){"Connected   ·   Preferred"}else if connected{"Connected"}else{"Connect an account"};
            let r=slot(ui,76.);
            if row(ui,&format!("cloud-{}",p.id()),r,p.label(),detail,Some(if connected{Icon::Check}else{Icon::Plus}),None).clicked(){
                self.enter(p,s);return
            }
        }
        let Some(preferred)=s.provider else{
            note(ui,"Connect a service to browse private files or prepare supported add-on links. Each profile has its own accounts.",DIM);
            return
        };
        ui.add_space(20.);
        caption(ui,"Playback");
        let r=slot(ui,71.);
        if toggle_row(ui,"cloud-enabled",r,"Prepare debrid sources",&format!("Use {} for supported links",preferred.label()),s.enabled).clicked(){
            self.save(store,service::ENABLED,if s.enabled{"false"}else{"true"});
            focus::request("cloud-enabled");return
        }
        let r=slot(ui,71.);
        if toggle_row(ui,"cloud-browse",r,"Cloud library","Browse files inside each account",s.cloud_library_enabled).clicked(){
            self.save(store,service::CLOUD,if s.cloud_library_enabled{"false"}else{"true"});
            focus::request("cloud-browse");return
        }
        let r=slot(ui,76.);
        if row(ui,"cloud-filters",r,"Source filters","Quality, sorting, limits and labels",Some(Icon::Sliders),None).clicked(){
            self.go(View::Filters,"filter-0")
        }
        note(ui,if s.enabled{"Selecting a debrid source asks before preparing a link."}else{"Source filters are saved for when preparation is enabled."},DIM)
    }
    fn login(&mut self,ui:&mut Ui,p:&Profile,pool:&Pool){
        let provider=self.provider();
        caption(ui,"Connect with");
        let r=slot(ui,55.);
        let w=((r.width()-10.)/2.).min(185.);
        for (code,label,id,dx) in [(false,"API key","cloud-use-key",0.),(true,"Device code","cloud-use-device",w+10.)]{
            if text_button(ui,id,rect(r.left()+dx,r.top(),w,46.),label,if self.device_login==code{Tone::Selected}else{Tone::Neutral})&&self.device_login!=code{
                self.secret.clear();self.reset();self.device_login=code;
                focus::request(if code&&provider==Provider::Torbox{"cloud-authorize"}else{"cloud-secret"});
            }
        }
        let field=!self.device_login||provider==Provider::Premiumize;
        let mut submit=false;
        if field{
            let label=if self.device_login{"Premiumize client ID"}else{"Personal API key"};
            caption(ui,label);let r=slot(ui,56.);
            let input=edit_line(ui,"cloud-secret",rect(r.left(),r.top(),r.width(),48.),&mut self.secret,label,false,true);
            name_field(&input,label);submit=input.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter))
        }
        note(ui,if self.device_login{kinno_windows::device_text!("Get a temporary code, then approve this ", " on the service’s sign-in page.")}else{kinno_windows::device_text!("Kinno checks the key with the service before saving it for this profile on this ", ".")},DIM);
        let r=slot(ui,61.);
        if click(ui,"cloud-authorize",rect(r.left(),r.top()+5.,191.,48.),if self.device_login{"Get code"}else{"Check and save"},Icon::Lock,true,Tone::Primary)||submit{
            let request=if self.device_login{Job::connect(p,provider,&self.secret)}else{Job::validate(p,provider,&self.secret)};
            self.start(ui.ctx(),pool,"cloud-authorize",connection(request))
        }
    }
    fn account(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,s:&Settings){
        let provider=self.provider();let preferred=s.provider==Some(provider);
        let label=if preferred{"Preferred for new links"}else{"Make preferred"};
        let r=slot(ui,76.);
        if row(ui,"cloud-access",r,label,"Used when preparing a new debrid source",Some(Icon::Bolt),Some(preferred)).clicked(){
            if !preferred&&self.save(store,service::PREFERRED,provider.id()){
                self.notice=format!("{} is now preferred.",provider.label())
            }
            focus::request("cloud-access")
        }
        if s.cloud_library_enabled{
            let r=slot(ui,78.);
            if row(ui,"cloud-library",r,"Cloud library","Browse playable files on this account",Some(Icon::Folder),None).clicked(){
                self.start(ui.ctx(),pool,"cloud-library",Job::cloud(store.data().active(),provider))
            }
        }else{note(ui,"Cloud library is off for this profile. You can enable it in Debrid services.",DIM)}
        ui.add_space(18.);
        let r=slot(ui,62.);
        if text_button(ui,"cloud-change",rect(r.left(),r.top(),146.,46.),"Change access",Tone::Neutral){self.go(View::Login,"cloud-secret")}
        if text_button(ui,"cloud-disconnect",rect(r.left()+157.,r.top(),133.,46.),"Disconnect",Tone::Quiet){self.go(View::Remove,"cloud-keep")}
        note(ui,"Disconnecting removes access on this profile. Files stay in your account.",DIM);
    }
    fn disconnect(&mut self,ui:&mut Ui,store:&mut Store){
        let provider=self.provider();
        note(ui,&format!("Remove {} access for {}? To use this account again you will need to reconnect.",provider.label(),store.data().active().name),FG);
        let r=slot(ui,60.);
        if text_button(ui,"cloud-keep",rect(r.left(),r.top()+6.,118.,47.),"Cancel",Tone::Neutral){self.back();return}
        if text_button(ui,"cloud-remove",rect(r.left()+130.,r.top()+6.,143.,47.),"Disconnect",Tone::Danger){
            match store.edit(|d|{
                service::disconnect(d.active_mut(),provider)?;
                d.active_mut().fetched.clear();Ok(())
            }){
                Ok(())=>{self.go(View::Directory,format!("cloud-{}",provider.id()));self.notice="Disconnected.".into()}
                Err(e)=>self.error=e,
            }
        }
    }
    fn library(&mut self,ui:&mut Ui,p:&Profile,pool:&Pool){
        let provider=self.provider();
        let r=slot(ui,60.);
        let (_,enter)=search(ui,"cloud-search",rect(r.left(),r.top(),r.width()-58.,47.),&mut self.query,"Find a file or folder");
        if click(ui,"cloud-refresh",rect(r.right()-47.,r.top(),47.,47.),"Refresh files",Icon::Retry,false,Tone::Neutral){
            self.start(ui.ctx(),pool,"cloud-refresh",Job::cloud(p,provider));return
        }
        let filter=self.query.trim().to_lowercase();
        let mut request=None;
        let mut count=0;
        for (i,item) in self.library.iter().enumerate(){
            if !filter.is_empty()&&![&item.name,&item.folder].iter().any(|v|v.to_lowercase().contains(&filter)){continue}
            let r=slot(ui,71.);
            let label=detail(&item.folder,item.size);
            if row(ui,&format!("cloud-item-{i}"),r,&item.name,&label,Some(Icon::Play),None).clicked()||enter&&count==0{
                request=Some((i,Job::open(p,item)))
            }
            count+=1
        }
        if count==0{
            note(ui,if self.library.is_empty(){"No playable files in this account."}else{"No matching files. Try a shorter search."},DIM)
        }
        if let Some((index,job))=request{
            self.opening=Some(index);
            self.start(ui.ctx(),pool,format!("cloud-item-{index}"),job)
        }
    }
}

