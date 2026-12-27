//! Setup, review and removal share one draft. Nothing reaches the profile
//! until the connection and its library selection can be written together.
use eframe::egui::*;
use kinno_windows::{focus,servers::{self,Connection},storage::{Store,Result},tasks::{Pool,Ticket},theme::*};
use crate::{nav::Act,widgets::*};

#[derive(Default,Clone,Copy,PartialEq)]
enum Step{#[default]List,SignIn,Review,Discard,Remove}
enum Reply{Ready(Connection),Removed}
#[derive(Default)]
pub struct Manager{
    step:Step,old:Option<Connection>,draft:Option<Connection>,provider:String,address:String,user:String,pass:String,
    pending:Option<Ticket<Reply>>,error:String,focus:String,reauth:bool,forgot:bool
}
fn heading(ui:&mut Ui,title:&str){
    let r=slot(ui,48.);describe(ui,r,title,true);
    line(ui.painter(),r,title,bold(20.),FG);
}
fn host(c:&Connection)->String{
    kinno_windows::net::endpoint(&c.address).ok().and_then(|u|u.host_str().map(str::to_owned)).unwrap_or_default()
}
fn logo(ui:&Ui,brand:&Brand,mat:Rect,provider:&str){
    if matches!(provider,"jellyfin"|"emby"){brand.paint_key(ui.painter(),mat,provider)}
    else{icon(ui.painter(),mat.center(),28.,DIM,Icon::Servers)}
}
fn provider_choice(ui:&mut Ui,brand:&Brand,provider:&str,name:&str,hint:&str)->bool{
    let r=slot(ui,88.).shrink2(vec2(0.,4.));
    let resp=hit(ui,&format!("add-{provider}"),r,&format!("Connect {name}, {hint}"),None);
    let p=ui.painter();let mat=r.shrink(2.);
    button_face(p,mat,&resp,Tone::Neutral,9);
    if resp.has_focus(){outline(p,r,11)}
    logo(ui,brand,Rect::from_center_size(mat.left_center()+vec2(39.,0.),Vec2::splat(39.)),provider);
    line(p,rect(mat.left()+79.,mat.center().y-27.,mat.width()-142.,30.),name,medium(15.),FG);
    line(p,rect(mat.left()+79.,mat.center().y+2.,mat.width()-142.,24.),hint,body(14.),DIM);
    icon(p,mat.right_center()-vec2(29.,0.),18.,FG,Icon::Plus);
    resp.clicked()
}
fn summary(ui:&mut Ui,brand:&Brand,c:&Connection,index:Option<usize>)->bool{
    let r=slot(ui,90.).shrink2(vec2(0.,2.));let p=ui.painter();
    let status=if !c.usable(){"Reconnect".to_owned()}else if !c.enabled{"Off".to_owned()}else{format!("{} of {} libraries",c.selected(),c.libraries.len())};
    let sub=format!("{}   ·   {}   ·   {}",c.provider(),c.user_name,host(c));
    let mut clicked=false;
    if let Some(i)=index{
        let resp=hit(ui,&format!("media-server-{i}"),r,&format!("{}, {sub}, {status}",c.name),None);
        if resp.hovered()||resp.has_focus(){p.rect_filled(r,10,HOVER);}
        if resp.has_focus(){outline(p,r,10)}
        clicked=resp.clicked();
        icon(p,r.right_center()-vec2(21.,0.),20.,DIM,Icon::Next);
    }else{describe(ui,r,&format!("{}, {sub}, {status}",c.name),false)}
    let wide=r.width()>550.;
    logo(ui,brand,rect(r.left()+11.,r.center().y-21.,42.,42.),&c.provider_id);
    let x=r.left()+70.;let w=r.right()-x-if index.is_some(){43.}else{5.};
    let mat=rect(x,r.center().y-if wide{27.}else{38.},w,29.);
    line(p,rect(x,mat.top(),w-if wide{171.}else{0.},mat.height()),&c.name,medium(15.),FG);
    line(p,mat.translate(vec2(0.,25.)),&sub,body(14.),DIM);
    let status_area=if wide{rect(mat.right()-160.,mat.top(),158.,28.)}else{mat.translate(vec2(0.,48.))};
    line(p,status_area,&status,medium(14.),if c.enabled&&c.usable(){ACCENT}else{DIM});
    p.hline(r.left()+6.0..=r.right()-6.,r.bottom(),Stroke::new(1.,LINE));clicked
}
impl Manager{
    fn reset(&mut self){
        let target=std::mem::take(&mut self.focus);
        *self=Self::default();focus::request(if target.is_empty(){"back".into()}else{target})
    }
    pub fn suspend(&mut self){
        self.pending=None;self.pass.clear()
    }
    pub fn back(&mut self)->bool{
        self.error.clear();
        if self.step==Step::Remove&&self.pending.is_some(){return true}
        if self.pending.take().is_some(){
            self.pass.clear();focus::request(if self.step==Step::SignIn{"server-pass"}else{"back"});return true
        }
        match self.step{
            Step::List=>return false,
            Step::SignIn if self.old.is_some()=>{self.pass.clear();self.step=Step::Review;focus::request("reauth")}
            Step::SignIn=>self.reset(),
            Step::Review if self.draft!=self.old=>{self.step=Step::Discard;focus::request("keep-server")}
            Step::Review=>self.reset(),
            Step::Discard|Step::Remove=>{self.step=Step::Review;focus::request("save-server")}
        }
        true
    }
    fn begin(&mut self,provider:&str){
        self.error.clear();self.provider=provider.into();self.pass.clear();
        self.step=Step::SignIn;
        if let Some(c)=&self.old{self.address.clone_from(&c.address);self.user.clone_from(&c.user_name);focus::request("server-pass")}
        else{self.focus=format!("add-{provider}");focus::request("server-address")}
    }
    fn sign_in(&mut self,ui:&mut Ui,pool:&Pool){
        let (name,min)=if self.provider=="emby"{("Emby","4.7")}else{("Jellyfin","10.9")};
        note(ui,&format!("Use your {name} account. Requires server version {min} or later."),DIM);
        if field(ui,"server-address","Server address","https://media.example.org",&mut self.address,false){focus::request("server-user")}
        if field(ui,"server-user","Username","Server username",&mut self.user,false){focus::request("server-pass")}
        let enter=field(ui,"server-pass","Password","Server password",&mut self.pass,true);
        if servers::normalize(&self.address,&self.provider).is_ok_and(|s|s.starts_with("http://")){
            note(ui,"HTTP is unencrypted. Use it only on a trusted local network.",ERROR)
        }
        let r=slot(ui,69.);
        if click(ui,"server-login",rect(r.left(),r.top()+8.,159.,49.),"Sign in",Icon::Next,true,Tone::Primary)||enter{
            let (provider,address,user,pass,old)=(self.provider.clone(),self.address.clone(),self.user.clone(),std::mem::take(&mut self.pass),self.old.clone());
            self.error.clear();
            self.pending=Some(pool.submit(ui.ctx(),move|agent,active|Connection::sign_in(agent,active,&provider,&address,&user,&pass,old.as_ref()).map(Reply::Ready)));
            focus::request("cancel-server")
        }
    }
    fn commit(&mut self,store:&mut Store,remove:bool)->Result<bool>{
        let next=if remove{None}else{self.draft.clone()};
        if !remove&&next.as_ref().is_none_or(|s|s.enabled&&s.selected()==0){return Err("Select at least one library or turn off this server.".into())}
        let owner=next.as_ref().map(|v|v.id.clone());
        store.edit(|d|servers::set(d,self.old.as_ref(),next))?;
        self.focus=owner.as_ref().and_then(|key|store.data().active().servers.iter().position(|c|&c.id==key)).map_or("back".into(),|i|format!("media-server-{i}"));
        self.reset();Ok(true)
    }


    fn review(&mut self,ui:&mut Ui,pool:&Pool,brand:&Brand){
        let c=self.draft.as_mut().expect("review draft");
        summary(ui,brand,c,None);
        if self.old.is_some(){
            let r=slot(ui,66.);
            if toggle_row(ui,"server-enabled",r,"Use this server",if c.enabled{"On · Show selected libraries"}else{kinno_windows::device_text!("Off · Keep settings on this ")},c.enabled).clicked(){c.enabled=!c.enabled}
        }
        heading(ui,"Libraries");
        if c.libraries.is_empty(){note(ui,"This account has no supported video libraries. Check access and refresh.",DIM)}
        for (i,lib) in c.libraries.iter_mut().enumerate(){
            let r=slot(ui,66.);
            let kind=match lib.kind.as_str(){"MOVIE"=>"Movies","SERIES"=>"Series","COLLECTION"=>"Collections",_=>"Movies and series"};
            if row(ui,&format!("lib-{i}"),r,&lib.name,kind,Some(if lib.kind=="MOVIE"{Icon::Film}else{Icon::Grid}),Some(lib.selected)).clicked(){
                lib.selected=!lib.selected;self.error.clear()
            }
        }
        let r=slot(ui,65.);
        if click(ui,"refresh-libraries",rect(r.left(),r.top()+8.,195.,46.),"Refresh libraries",Icon::Retry,true,Tone::Neutral){
            let mut preview=c.clone();
            self.error.clear();
            self.pending=Some(pool.submit(ui.ctx(),move|agent,_|{preview.refresh(agent)?;Ok(Reply::Ready(preview))}));
            focus::request("cancel-server")
        }
        heading(ui,"Title information");
        let r=slot(ui,72.);
        if toggle_row(ui,"import-state",r,"Server watch history",kinno_windows::device_text!("Keep newer positions on this "),c.import_watch_state).clicked(){c.import_watch_state=!c.import_watch_state}
        let r=slot(ui,72.);
        if toggle_row(ui,"catalog-meta",r,"Use catalog metadata","Match by IMDb ID in your add-ons",c.use_catalog_metadata).clicked(){c.use_catalog_metadata=!c.use_catalog_metadata}
        note(ui,"Playback reports go to this server. Private video links stay out of Watch Party.",DIM);
        if self.old.is_some(){
            let r=slot(ui,68.);
            if text_button(ui,"reauth",rect(r.left(),r.top()+8.,148.,46.),"Sign in again",Tone::Neutral){self.reauth=true}
            if text_button(ui,"remove-server",rect(r.left()+156.,r.top()+8.,149.,46.),"Disconnect",Tone::Danger){
                self.error.clear();self.forgot=false;self.step=Step::Remove;focus::request("keep-server")
            }
        }
        if self.reauth{self.reauth=false;self.begin(&self.old.as_ref().unwrap().provider_id.clone())}
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,brand:&Brand,marks:&mut crate::connections::Marks)->(Act,bool){
        let mut refresh=false;
        if let Some(answer)=Ticket::take(&mut self.pending){
            match answer{
                Ok(Reply::Ready(server))=>{
                    self.step=Step::Review;self.draft=Some(server);self.error.clear();
                    focus::request(if self.draft.as_ref().unwrap().libraries.is_empty(){"refresh-libraries"}else{"lib-0"})
                }
                Ok(Reply::Removed)=>match self.commit(store,true){Ok(updated)=>refresh=updated,Err(e)=>{self.error=e;self.forgot=true}},
                Err(e)=>{
                    self.error=e;
                    if self.step==Step::Remove{self.forgot=true}
                    focus::request("back")
                }
            }
        }
        let b=Bounds::get(ui);
        let p=store.data().active();let width=b.inner().min(if self.step==Step::SignIn{590.}else{770.});
        let x=(b.w-width)/2.;let mut action=Act::Idle;
        let form=self.step==Step::Review&&self.pending.is_none();
        if click(ui,"back",rect(x,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return (Act::Back,refresh)}
        let title=match self.step{
            Step::List=>"Media servers",Step::SignIn if self.provider=="emby"=>"Emby",Step::SignIn=>"Jellyfin",
            Step::Review if b.inner()<430.=>"Server",Step::Review=>"Server settings",Step::Discard=>"Unsaved changes",Step::Remove=>"Disconnect server"
        };
        let heading_area=rect(x+56.,12.,width-60.-if form{117.}else{0.},52.);
        describe(ui,heading_area,title,true);
        line(ui.painter(),heading_area,title,bold(if b.w>580.{30.}else{24.}),FG);
        let mut save=form&&click(ui,"save-server",rect(x+width-114.,15.,114.,46.),"Save",Icon::Check,true,Tone::Primary);
        let mut remove=false;
        let area=rect(x-4.,79.,width+8.,b.h-86.);
        let key=if self.pending.is_some(){"pending".into()}else{format!("servers-{}",self.step as usize)};
        vertical(ui,&key,area,|ui|{
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if self.pending.is_some(){
                note(ui,match self.step{Step::SignIn=>"Checking your sign-in and libraries…",Step::Remove=>"Signing out of the server…",_=>"Refreshing libraries…"},FG);
                let r=slot(ui,58.);
                if self.step!=Step::Remove&&text_button(ui,"cancel-server",rect(r.left(),r.top()+5.,136.,46.),"Cancel",Tone::Neutral){self.back();}
                return
            }
            match self.step{
                Step::List=>{
                    if !p.server_marks.is_empty(){
                        note(ui,&format!("{} watched changes waiting for a server.",p.server_marks.len()),DIM);
                        if !marks.busy(){
                            let r=slot(ui,54.);
                            if click(ui,"retry-marks",rect(r.left(),r.top()+3.,149.,46.),"Try again",Icon::Retry,true,Tone::Neutral){marks.retry();ui.ctx().request_repaint()}
                        }
                    }
                    if p.servers.is_empty(){
                        note(ui,&format!("Choose a server for {}. You can review its libraries before adding them to Home.",p.name),DIM);
                    }else{
                        heading(ui,&format!("Connected to {}",p.name));
                        for(i,c)in p.servers.iter().enumerate(){
                            if summary(ui,brand,c,Some(i)){
                                self.focus=format!("media-server-{i}");self.step=Step::Review;
                                self.old=Some(c.clone());self.draft=self.old.clone();self.error.clear();focus::request("server-enabled")
                            }
                        }
                        ui.add_space(11.);heading(ui,"Add a server")
                    }
                    for (provider,name,release) in [("jellyfin","Jellyfin","Version 10.9 and later"),("emby","Emby","Version 4.7 and later")]{
                        if provider_choice(ui,brand,provider,name,release){self.begin(provider)}
                    }
                }
                Step::SignIn=>self.sign_in(ui,pool),
                Step::Review=>self.review(ui,pool,brand),
                Step::Discard|Step::Remove=>{
                    let deleting=self.step==Step::Remove;
                    let c=self.old.as_ref().or(self.draft.as_ref()).unwrap();
                    summary(ui,brand,c,None);
                    let msg=if deleting{
                        if self.forgot{kinno_windows::device_text!("Kinno couldn’t finish signing out. Forget the connection on this ", "? The session may still be active on the server.")}
                        else{"Sign out and remove this server from the current profile? Your media stays on the server."}
                    }else{"Discard these changes to the connection and library selection?"};
                    note(ui,msg,FG);
                    let r=slot(ui,62.);let w=((r.width()-8.)*0.5).min(176.);
                    if text_button(ui,"keep-server",rect(r.left(),r.top()+5.,w,48.),if deleting{"Keep server"}else{"Keep editing"},Tone::Neutral){action=Act::Back}
                    if text_button(ui,"confirm-server",rect(r.left()+w+8.,r.top()+5.,w,48.),if !deleting{"Discard"}else if self.forgot{"Forget locally"}else{"Disconnect"},Tone::Danger){
                        if !deleting{self.reset()}
                        else if self.forgot{remove=true}
                        else{
                            let c=c.clone();
                            self.pending=Some(pool.submit(ui.ctx(),move|agent,_|{c.logout(agent)?;Ok(Reply::Removed)}))
                        }
                    }
                }
            }
        });
        if self.step!=Step::Review{save=false}
        if save||remove{
            match self.commit(store,remove){Ok(updated)=>refresh=updated,Err(e)=>{self.error=e;focus::request("back")}}
        }
        (action,refresh)
    }
}

