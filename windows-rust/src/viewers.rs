pub(crate) mod portraits;
use eframe::egui::*;
use kinno_windows::{focus,model::{Data,Profile},profiles::{self,COLOURS,Check,Decision,Intent},service::Account,storage::{Result,Store},tasks::{Pool,Ticket},theme::*};
use crate::{art::Art,nav::Act,widgets::*};

#[derive(Default,Clone,Copy,PartialEq,Eq)]
enum View{#[default]List,Edit,Sharing,Pin(Intent)}
#[derive(Default)]
pub struct Viewers{
    view:View,slot:u8,name:String,new_profile:String,colour:String,initials:bool,addons:bool,plugins:bool,
    pin:String,new_pin:String,confirm:String,connect:bool,email:String,password:String,
    request:Option<Ticket<Decision>>,error:String,offline:bool,
}
pub(crate) fn colour(code:&str)->Color32{
    let n=u32::from_str_radix(code.trim_start_matches('#'),16).unwrap_or(0x1e88e5);
    Color32::from_rgb((n>>16)as u8,(n>>8)as u8,n as u8)
}
pub(crate) fn ink(c:Color32)->Color32{
    let rgb=Rgba::from(c);
    if rgb.r()*0.2126+rgb.g()*0.7152+rgb.b()*0.0722>0.179{Color32::BLACK}else{Color32::WHITE}
}
pub(crate) fn avatar(ui:&Ui,r:Rect,person:&Profile,art:&mut Art){
    let identity=&person.identity;
    if !identity.avatar_url.is_empty()&&kinno_windows::net::endpoint(&identity.avatar_url).is_ok(){
        art.paint(ui.painter(),r,&identity.avatar_url,&person.name,24);
    }else{
        let c=colour(&identity.colour);
        ui.painter().circle_filled(r.center(),r.width()*0.5,c);
        let first=person.name.trim().chars().next().unwrap_or('?').to_uppercase().to_string();
        ui.painter().text(r.center(),Align2::CENTER_CENTER,first,bold((r.height()*0.44).clamp(13.,21.)),ink(c));
    }
}
fn entry(ui:&mut Ui,id:&str,label:&str,hint:&str,v:&mut String,secret:bool)->bool{
    caption(ui,label);
    let r=slot(ui,61.);
    let response=edit_line(ui,id,rect(r.left(),r.top(),r.width(),46.),v,hint,false,secret);crate::widgets::name_field(&response,label);
    response.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter))
}
impl Viewers{
    pub fn add_failed(&mut self,msg:String){self.error=msg;focus::request("profile-name")}
    pub fn back(&mut self)->bool{
        if self.view==View::List{return false}
        if self.request.is_some()&&self.view!=View::Pin(Intent::Unlock){return true}
        let id=match self.view{
            View::Sharing=>format!("share-{}",self.slot),View::Edit=>"edit-profile".into(),
            _=>format!("profile-{}",self.slot),
        };
        *self=Self::default();focus::request(id);true
    }
    fn open(&mut self,p:&Profile,view:View){
        *self=Self{view,slot:p.slot,name:p.name.clone(),colour:p.identity.colour.clone(),addons:p.inherited_addons,plugins:p.inherited_plugins,..Default::default()};
        focus::request(match view{
            View::Edit=>"edit-name",View::Sharing=>"share-addons",View::Pin(Intent::Save)if !p.locked=>"new-pin",
            _=>"pin"
        })
    }
    fn list(&mut self,ui:&mut Ui,d:&Data,art:&mut Art,root:bool)->Act{
        let mut act=Act::Idle;
        use portraits::{Grid,Face};
        let mut grid=Grid::new(ui);
        for (i,p) in d.profiles.iter().enumerate(){
            let current=d.active_slot==p.slot&&!root;
            let linked=p.identity.remote_index.is_some();
            let info=if linked&&p.account.is_none(){"Sign in again"}else if linked&&!current{"Kinno"}else if p.inherited_addons{"Shared add-ons"}else{""};
            let same=d.profiles.iter().filter(|v|v.name.eq_ignore_ascii_case(&p.name)).count()>1;
            let label=if linked{p.identity.remote_id.chars().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<String>()}else{format!("PC {}",p.slot)};
            let avatar=if kinno_windows::net::endpoint(&p.identity.avatar_url).is_ok(){p.identity.avatar_url.as_str()}else{""};
            let clicked=grid.face(ui,art,i,&format!("profile-{}",p.slot),Face{
                name:&p.name,image:avatar,colour:colour(&p.identity.colour),primary:p.slot==1&&!linked,
                current,locked:p.locked,status:info,identifier:same.then_some(label.as_str()),reference:None,discovery:false,
            });
            if clicked{
                if linked&&!current{act=Act::OpenViewer(p.slot)}
                else if p.needs_pin(){self.open(p,View::Pin(Intent::Unlock))}else{act=Act::Switch(p.slot)}
            }
        }
        grid.end(ui);
        if !root&&!d.active().needs_pin(){
            if d.active().identity.remote_index.is_none(){
                let r=slot(ui,52.);
                if click(ui,"edit-profile",rect(r.left(),r.top(),163.,46.),"Edit profile",Icon::Profile,true,Tone::Neutral){self.open(d.active(),View::Edit)}
                if d.active_slot==1{
                    for p in d.profiles.iter().filter(|p|p.slot!=1&&p.identity.remote_index.is_none()){
                        let r=slot(ui,50.);
                        if text_button(ui,&format!("share-{}",p.slot),rect(r.left(),r.top(),r.width().min(296.),45.),&format!("Share sources with {}",p.name),Tone::Neutral){self.open(p,View::Sharing)}
                    }
                }
            }else if d.active().account.is_some(){
                let r=slot(ui,55.);
                if click(ui,"open-viewers",rect(r.left(),r.top(),219.,48.),"Switch Kinno profile",Icon::Users,true,Tone::Neutral){act=Act::OpenAccount(d.active_slot)}
            }
        }
        if !d.active().needs_pin(){
            ui.add_space(8.);
            let r=slot(ui,60.);
            if click(ui,"profile-sign-in",rect(r.left(),r.top(),195.,48.),if d.active().account.is_some(){"Kinno account"}else{"Sign in to Kinno"},Icon::Profile,true,Tone::Neutral){act=Act::Go(crate::nav::Page::Account)}
        }
        if d.profiles.len()<6{
            ui.add_space(18.);caption(ui,kinno_windows::device_text!("Add a profile on this "));
            let r=slot(ui,58.);
            let resp=edit_line(ui,"profile-name",rect(r.left(),r.top()+5.,r.width()-100.,48.),&mut self.new_profile,"Name",false,false);
            if resp.changed(){self.error.clear()}
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if click(ui,"create",rect(r.right()-91.,r.top()+6.,91.,46.),"Add",Icon::Plus,true,Tone::Primary)||resp.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter)){act=Act::AddProfile(self.new_profile.clone())}
            note(ui,"Each viewer has separate history, preferences and saved titles.",DIM);
        }
        if !root&&d.active().locked{
            let r=slot(ui,60.);
            if click(ui,"lock-now",rect(r.left(),r.top(),183.,46.),"Lock profile",Icon::Lock,true,Tone::Neutral){act=Act::Lock}
        }
        act
    }
    fn edit(&mut self,ui:&mut Ui,p:&Profile)->bool{
        let mut save=entry(ui,"edit-name","Profile name","Name",&mut self.name,false);
        caption(ui,"Profile colour");
        let cols=if ui.available_width()>=420.{8}else{6};
        for (n,selection) in COLOURS.chunks(cols).enumerate(){
            let r=slot(ui,50.);
            for (i,(label,code)) in selection.iter().enumerate(){
                let col=colour(code);
                let a=rect(r.left()+i as f32*49.,r.top(),46.,46.);
                let active=self.colour==*code;
                let resp=hit(ui,&format!("colour-{}",n*cols+i),a,label,Some(active));
                if resp.has_focus(){outline(ui.painter(),a,22)}
                ui.painter().circle_filled(a.center(),if resp.hovered(){20.}else{18.},col);
                if active{icon(ui.painter(),a.center(),21.,ink(col),Icon::Check)}
                if resp.clicked(){self.colour=code.to_string()}
            }
        }
        if !p.identity.avatar_url.is_empty()||!p.identity.avatar_id.is_empty(){
            let r=slot(ui,70.);
            if row(ui,"initials",r,"Use my initial",kinno_windows::device_text!("Remove the saved portrait on this "),None,Some(self.initials)).clicked(){self.initials=!self.initials}
        }
        ui.add_space(15.);
        let r=slot(ui,63.);
        save|=text_button(ui,"save-profile",rect(r.left(),r.top(),160.,48.),"Save on PC",Tone::Primary);
        if self.name.trim()!=p.name||self.colour!=p.identity.colour||self.initials{
            note(ui,"Save your profile changes or go back to discard them before editing the lock.",DIM);
            return save
        }
        caption(ui,"Profile lock");
        note(ui,if p.identity.managed{"This profile belongs to a Kinno account. PIN changes apply to that account."}
            else{kinno_windows::device_text!("Ask for four digits when switching to this viewer or restarting Kinno. This PIN is for this ", ".")},DIM);
        let r=slot(ui,63.);
        if text_button(ui,"profile-pin",rect(r.left(),r.top(),159.,46.),if p.locked{"Change PIN"}else{"Set PIN"},Tone::Neutral){self.open(p,View::Pin(Intent::Save))}
        if p.locked&&text_button(ui,"remove-pin",rect(r.left()+166.,r.top(),147.,46.),"Remove PIN",Tone::Danger){self.open(p,View::Pin(Intent::Remove))}
        save
    }
    fn sharing(&mut self,ui:&mut Ui)->bool{
        note(ui,&format!("Let {} use sources connected to the primary profile. Access to paid services may be included.",self.name),FG);
        note(ui,"The primary viewer keeps control of these connections. Turning sharing off restores the viewer’s own sources.",DIM);
        let r=slot(ui,78.);
        if toggle_row(ui,"share-addons",r,"Share add-ons","Catalogs, streams and subtitles",self.addons).clicked(){self.addons=!self.addons}
        let r=slot(ui,78.);
        if toggle_row(ui,"share-plugins",r,"Share plug-ins","Provider scripts",self.plugins).clicked(){self.plugins=!self.plugins}
        ui.add_space(10.);
        let r=slot(ui,60.);text_button(ui,"apply-sharing",rect(r.left(),r.top(),165.,46.),"Save sharing",Tone::Primary)
    }


    fn gate(&mut self,ui:&mut Ui,p:&Profile,intent:Intent)->bool{
        let ident=&p.identity;
        if self.request.is_some(){
            note(ui,if intent==Intent::Unlock{"Checking PIN…"}else{"Updating your lock…"},FG);
            if intent==Intent::Unlock{
                let r=slot(ui,56.);
                if text_button(ui,"cancel-unlock",rect(r.left(),r.top(),118.,44.),"Cancel",Tone::Neutral){self.back();}
            }
            return false
        }
        let wait=ident.wait();
        if wait>0{note(ui,&format!("Try again in {wait} seconds."),FOCUS);return false}
        let online=p.account.as_ref().is_some_and(|a|ident.accepts(a));
        if ident.managed&&!online{
            let required=!ident.has_cache()||intent!=Intent::Unlock;
            let can_link=!ident.server.is_empty()&&!ident.owner.is_empty();
            if required&&!can_link{note(ui,"This profile needs its original account. Check that the copied data includes the server settings and a recently verified profile.",FG);return false}
            if !required{
                note(ui,kinno_windows::device_text!("Use the PIN last verified on this ", "."),DIM);
                if can_link{
                    let r=slot(ui,56.);
                    if text_button(ui,"use-account",rect(r.left(),r.top(),198.,44.),if self.connect{"Use saved PIN"}else{"Sign in to verify"},Tone::Neutral){self.connect=!self.connect;self.pin.clear();self.password.clear()}
                }
            }else{self.connect=true}
            if self.connect{
                let host=url::Url::parse(&ident.server).ok().and_then(|u|u.host_str().map(str::to_owned)).unwrap_or_default();
                note(ui,&format!("Verify with the original account on {host}."),DIM);
                entry(ui,"viewer-email","Email","Account email",&mut self.email,false);
                entry(ui,"viewer-password","Password","Account password",&mut self.password,true);
            }
        }
        let mut submit=false;
        if intent==Intent::Recover{
            note(ui,"Remove the PIN from this profile using your Kinno account password.",DIM);
            submit=entry(ui,"pin","Account password","Password",&mut self.pin,true)
        }else if p.locked{
            let enter=entry(ui,"pin",if intent==Intent::Unlock{"Profile PIN"}else{"Current PIN"},"Four digits",&mut self.pin,true);
            if enter&&intent==Intent::Save{focus::request("new-pin")}else{submit=enter}
        }
        if intent==Intent::Save{
            if entry(ui,"new-pin","New PIN","Four digits",&mut self.new_pin,true){focus::request("repeat-pin")}
            submit=entry(ui,"repeat-pin","Confirm PIN","Enter again",&mut self.confirm,true)
        }
        let r=slot(ui,62.);
        let label=match intent{Intent::Unlock=>"Unlock",Intent::Save=>"Save PIN",_=>"Remove PIN"};
        if text_button(ui,"apply-pin",rect(r.left(),r.top()+5.,162.,48.),label,Tone::Primary){submit=true}
        if intent==Intent::Unlock&&online{
            if text_button(ui,"forgot-pin",rect(r.left()+172.,r.top()+5.,151.,48.),"Forgot PIN",Tone::Quiet){self.open(p,View::Pin(Intent::Recover));return false}
            if self.offline&&ident.has_cache(){
                let r=slot(ui,56.);
                if text_button(ui,"check-offline",rect(r.left(),r.top(),222.,44.),"Use last verified PIN",Tone::Neutral){submit=true;self.connect=true}
            }
        }
        submit
    }
    fn begin(&mut self,ui:&Ui,d:&Data,intent:Intent,pool:&Pool)->Result<()>{
        if intent==Intent::Save&&self.new_pin!=self.confirm{self.confirm.clear();focus::request("repeat-pin");return Err("The PINs don’t match. Try again.".into())}
        let p=d.profiles.iter().find(|p|p.slot==self.slot).ok_or("Unknown profile.")?;
        let offline=self.offline&&self.connect&&p.account.as_ref().is_some_and(|a|p.identity.accepts(a));
        let mut check=Check{slot:p.slot,identity:p.identity.clone(),intent,locked:p.locked,
            pin:std::mem::take(&mut self.pin),new_pin:std::mem::take(&mut self.new_pin),
            account:if offline{None}else{p.account.clone()}};
        let login=self.connect&&!offline;
        let mail=std::mem::take(&mut self.email);let password=std::mem::take(&mut self.password);
        let client=d.legacy.get("server_configuration").and_then(|s|s.get("publishable_key")).cloned().unwrap_or_default();
        self.confirm.clear();self.error.clear();self.offline=false;self.connect=false;
        self.request=Some(pool.submit(ui.ctx(),move|agent,_|{
            if login{
                let account=Account::login(agent,&check.identity.server,&client,&mail,&password)?;
                if !check.identity.accepts(&account){return Err("That account doesn’t own this profile.".into())}
                check.account=Some(account);
            }
            check.run(agent)
        }));
        Ok(())
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,art:&mut Art,pool:&Pool,root:bool)->Act{
        if let Some(result)=Ticket::take(&mut self.request){
            match result.and_then(|decision|store.edit(|d|decision.apply(d))){
                Ok(true)=>{
                    let switched=matches!(self.view,View::Pin(Intent::Unlock|Intent::Recover));
                    self.back();
                    if switched{return Act::ViewerReady}
                }
                Ok(false)=>{self.error="Incorrect PIN. Try again.".into();focus::request("pin")}
                Err(e)=>{
                    self.offline=e.contains("took too long")||e.contains("reach the service");
                    self.error=e;focus::request("pin")
                }
            }
        }
        let b=Bounds::get(ui);let d=store.data();
        let title=match self.view{
            View::List if root=>"Who’s watching?",View::List=>"Profiles",View::Edit=>"Edit profile",
            View::Sharing=>"Share sources",View::Pin(Intent::Unlock)=>"Unlock profile",View::Pin(Intent::Save)=>"Set profile PIN",
            View::Pin(_)=>"Remove PIN",
        };
        let picker=root&&self.view==View::List;
        if !picker&&head(ui,title,None){return Act::Back}
        let width=b.inner().min(if matches!(self.view,View::Pin(_)){460.}else{630.});
        let mut act=Act::Idle;
        let mut submit=false;
        let tab=match self.view{View::List=>"profiles",View::Edit=>"edit-viewer",View::Sharing=>"viewer-sharing",_=>"viewer-lock"};
        let y=if picker{22.}else{86.};
        vertical(ui,tab,rect(if self.view==View::List{b.side}else{(b.w-width)*0.5},y,width,b.h-y-9.),|ui|{
            if matches!(self.view,View::Pin(_)){caption(ui,&self.name)}
            if self.view!=View::List&&!self.error.is_empty(){note(ui,&self.error,ERROR)}
            match self.view{
                View::List=>act=self.list(ui,d,art,root),
                View::Sharing=>submit=self.sharing(ui),
                View::Edit=>submit=self.edit(ui,d.active()),
                View::Pin(intent)=>if let Some(p)=d.profiles.iter().find(|p|p.slot==self.slot){submit=self.gate(ui,p,intent)}
            }
        });
        if submit{
            let result=match self.view{
                View::Sharing=>store.edit(|d|profiles::share(d,self.slot,self.addons,self.plugins)),
                View::Edit=>store.edit(|d|profiles::rename(d,&self.name,&self.colour,self.initials)),
                View::Pin(intent)=>self.begin(ui,d,intent,pool),
                _=>Ok(())
            };
            if let Err(e)=result{self.error=e}
            else if self.request.is_none(){self.back();}
        }
        act
    }
}

