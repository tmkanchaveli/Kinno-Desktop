//! Optional title data is requested for one visible title at a time. Never put
//! service keys into a Title, the public artwork metadata or a displayed URL.
use crate::{art::Art,nav::Act,trackers,widgets::*};
use eframe::egui::*;
use kinno_windows::{focus, integrations::{posters,ratings},model::*,net,prefs::Key as Pref,
    storage::{Result,Store},tasks::{Pool,Ticket},theme::*};

fn request(job:ratings::Request)->Result<ratings::Request>{
    if net::isolated(){job.fixture(&trackers::fixture()?)}else{Ok(job)}
}
#[derive(Default)]
pub struct Scores{
    current:Option<(String,bool)>,
    task:Option<Ticket<ratings::Reply>>,
    error:Option<String>,
    tried:bool,
}
impl Scores{
    pub fn visible(&mut self,ctx:&Context,pool:&Pool,p:&Profile,title:&Title,hero:bool){
        if !ratings::configured(p){*self=Self::default();return}
        let key=title.key();
        if self.current.as_ref().is_none_or(|(last,home)|last!=&key||*home!=hero){
            *self=Self{current:Some((key,hero)),..Default::default()}
        }
        if let Some(answer)=Ticket::take(&mut self.task){
            self.error=answer.and_then(|reply|reply.apply(p)).err();
        }
        if self.tried{return}
        self.tried=true;
        let job=ratings::Request::new(p,title,hero).and_then(|job|job.map(request).transpose());
        match job{
            Ok(Some(job))=>self.task=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive))),
            Err(err)=>self.error=Some(err),
            Ok(None)=>{}
        }
    }
    pub fn facts(&self,d:&Data)->serde_json::Value{
        let mut scores=Vec::new();
        if let Some((key,hero))=&self.current&&let Some(t)=crate::browse::find(d,key){
            for r in ratings::get(d.active(),t,*hero){
                scores.push(serde_json::json!([r.source,r.formatted()]));
            }
        }
        serde_json::json!({"scores":scores,"loaded":self.tried&&self.task.is_none(),"failed":self.failed()})
    }
    pub fn failed(&self)->bool{self.error.is_some()}
    pub fn details(&self,ui:&mut Ui,scores:&[ratings::Rating]){
        if self.error.is_some(){
            note(ui,"Ratings unavailable. Check MDBList access in Settings.",DIM)
        }
        if scores.is_empty(){return}
        let heading=slot(ui,60.);
        line(ui.painter(),heading,"Ratings",bold(22.),FG);describe(ui,heading,"Ratings",true);
        for rating in scores{
            let r=slot(ui,39.);
            let name=rating.label();
            let value=rating.formatted();
            let scale=if value.ends_with('%'){String::new()}else{format!(" / {}",rating.maximum as u16)};
            let p=ui.painter();
            let area=rect(r.left(),r.top(),r.width()-98.,r.height());
            line(p,area,name,medium(15.),DIM);
            let suffix=p.layout_no_wrap(scale.clone(),body(14.),DIM);
            let first=p.layout_no_wrap(value.clone(),medium(16.),FG);
            let edge=r.right()-suffix.size().x;
            p.galley(pos2(edge-first.size().x-if scale.is_empty(){0.}else{3.},r.center().y-first.size().y*0.5),first,FG);
            p.galley(pos2(edge,r.center().y-suffix.size().y*0.5),suffix,DIM);
            p.hline(r.x_range(),r.bottom(),Stroke::new(1.,LINE));
            describe(ui,r,&format!("{name}, {value}{scale}"),false);
        }
        ui.add_space(9.);
        note(ui,"Title scores from MDBList",DIM)
    }
}
#[derive(Default)]
pub struct Setup{
    value:String,changing:bool,remove:bool,discard:bool,
    error:String,checking:Option<Ticket<()>>,verified:bool
}
impl Setup{
    pub fn back(&mut self)->bool{
        self.error.clear();
        if self.checking.take().is_some(){focus::request("service-value");return true}
        if self.remove||self.discard{
            focus::request(if self.remove{"service-forget"}else{"service-value"});
            self.remove=false;self.discard=false;return true
        }
        if !self.value.is_empty(){self.discard=true;focus::request("service-keep");return true}
        if self.changing{self.changing=false;focus::request("service-change");return true}
        false
    }
    fn submit(&mut self,store:&mut Store,art:&mut Art,ui:&Ui,pool:&Pool,poster:bool)->Result<()>{
        self.error.clear();
        if self.value.trim().is_empty(){return Err("Enter a value before saving.".into())}
        if poster{
            store.edit(|d|posters::set_pattern(d.active_mut(),&self.value))?;
            *art=Art::new(ui.ctx(),store);
            *self=Self::default();
            focus::request("service-settings");
        }else{
            // Validate using the fixed sample advertised beside the field. This
            // temporary profile and its response never enter the user's store.
            let mut p=Profile::default();
            ratings::set_key(&mut p,&self.value)?;
            p.settings.insert(Pref::Ratings.spec().id.into(),"true".into());
            let sample=Title{id:"tt0133093".into(),kind:"movie".into(),..Default::default()};
            let job=request(ratings::Request::new(&p,&sample,false)?.ok_or("Couldn’t prepare a test request.")?)?;
            self.checking=Some(pool.submit(ui.ctx(),move|agent,alive|job.run(agent,alive)?.apply(&p)));
            focus::request("service-cancel");
        }
        Ok(())
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,art:&mut Art,brand:&Brand,poster:bool)->Act{
        if let Some(result)=Ticket::take(&mut self.checking){
            match result.and_then(|()|store.edit(|d|ratings::set_key(d.active_mut(),&self.value))){
                Ok(())=>{*self=Self{verified:true,..Default::default()};focus::request("service-settings")}
                Err(error)=>{self.error=error;focus::request("service-value")}
            }
        }
        let b=Bounds::get(ui);
        let width=b.inner().min(668.);
        let x=(b.w-width)*0.5;
        let p=store.data().active();
        let name=p.name.clone();
        let key=if poster{posters::PATTERN}else{"mdblist_api_key"};
        let custom=p.settings.get(key).is_some_and(|v|!v.trim().is_empty());
        let ready=custom||!poster&&ratings::configured(p);
        let active=if poster{"Custom posters"}else{"MDBList ratings"};
        let title=if self.remove{"Remove access?"}else if self.discard{"Discard changes?"}else{active};
        let top=rect(x+56.,13.,width-56.,52.);
        if click(ui,"back",rect(x,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return Act::Back}
        line(ui.painter(),top,title,bold(if b.w<580.{25.}else{30.}),FG);describe(ui,top,title,true);
        let mut act=Act::Idle;
        let form=!ready||self.changing;
        let page=if self.discard||self.remove{"confirm"}else if self.checking.is_some(){"checking"}else if form{"input"}else{"saved"};
        vertical(ui,&format!("{active}-{page}"),rect(x-4.,78.,width+12.,b.h-84.),|ui|{
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if self.discard||self.remove{
                note(ui,if self.discard{"Leave without saving this change?"}else if poster{"Remove the saved address? Your original artwork and screen choices are kept."}else{"Remove the ratings key? If MDBList is also connected as a tracker, that account can still supply scores."},FG);
                let r=slot(ui,60.);
                let w=(r.width()*0.48).min(170.);
                if text_button(ui,"service-keep",rect(r.left(),r.top()+5.,w,46.),if self.discard{"Keep editing"}else{"Cancel"},Tone::Neutral){act=Act::Back}
                if text_button(ui,"service-confirm",rect(r.left()+w+10.,r.top()+5.,w,46.),if self.discard{"Discard"}else{"Remove"},Tone::Danger){
                    if self.discard{*self=Self::default();if !ready{act=Act::Back}else{focus::request("service-change")}}
                    else{
                        match store.edit(|d|if poster{posters::set_pattern(d.active_mut(),"")}else{ratings::set_key(d.active_mut(),"")}){
                            Ok(())=>{if poster{*art=Art::new(ui.ctx(),store)}*self=Self::default();focus::request("service-value")}
                            Err(e)=>self.error=e
                        }
                    }
                }
                return
            }
            if self.checking.is_some(){
                note(ui,"Checking the key with MDBList…",FG);
                let r=slot(ui,60.);
                if text_button(ui,"service-cancel",rect(r.left(),r.top()+5.,130.,46.),"Cancel",Tone::Neutral){act=Act::Back}
                return
            }
            if b.h>=478.||!form{
                let r=slot(ui,77.);
                if poster{
                    let area=Rect::from_center_size(r.left_center()+vec2(25.,0.),vec2(40.,51.));
                    raised(ui.painter(),area,9);icon(ui.painter(),area.center(),25.,ACCENT,Icon::Film);
                }else{brand.paint_key(ui.painter(),rect(r.left()+2.,r.center().y-23.,46.,46.),"mdblist")}
                let label=if form{if self.changing{"Replace saved access"}else if poster{"Artwork service"}else{"Title ratings"}}else if poster{"Address saved"}else if !custom{"Using your tracker account"}else if self.verified{"Key verified"}else{"Key saved"};
                let first=rect(r.left()+65.,r.top()+6.,r.width()-66.,33.);
                line(ui.painter(),first,label,bold(20.),FG);
                line(ui.painter(),first.translate(vec2(0.,27.)),&name,medium(15.),DIM);
                describe(ui,r,&format!("{label}, {name}"),false);
                ui.painter().hline(r.x_range(),r.bottom(),Stroke::new(1.,LINE));ui.add_space(12.);
            }
            if form{
                let privacy=if poster{"Your service receives title IDs for your chosen screens. Keep a key in the URL private."}else{"Kinno checks your key with a sample film ID. This does not connect a watch tracker."};
                if b.h>=478.{note(ui,privacy,DIM)}
                let enter=field(ui,"service-value",if poster{"Poster URL template"}else{"MDBList API key"},if poster{"https://…/{imdb_id}.jpg"}else{"Paste your key"},&mut self.value,true);
                let r=slot(ui,56.);
                let w=(r.width()-112.).min(198.);
                if click(ui,"service-save",rect(r.left(),r.top()+4.,w,46.),if poster{"Save address"}else{"Check and save"},Icon::Check,true,Tone::Primary)||enter{
                    if let Err(e)=self.submit(store,art,ui,pool,poster){self.error=e;focus::request("service-value")}
                }
                if text_button(ui,"service-cancel",rect(r.left()+w+9.,r.top()+4.,102.,46.),"Cancel",Tone::Quiet){act=Act::Back}
                if b.h<478.{note(ui,privacy,DIM)}
                if poster{note(ui,"Use {imdb_id}, {tmdb_id} or {id} for the title. Add {type} for movie or series and {shape} for the artwork format.",DIM)}
            }else{
                if focus::waiting_for("service-value"){focus::request("service-settings")}
                note(ui,if poster{"Custom images replace artwork only when they load. Choose which screens use this service."}else{"Choose which scores to display. Kinno sends the title ID when it requests ratings."},FG);
                let r=slot(ui,62.);
                if click(ui,"service-settings",rect(r.left(),r.top()+6.,213.,48.),if poster{"Choose screens"}else{"Rating preferences"},Icon::Sliders,true,Tone::Primary){act=Act::TitleSettings}
                let r=slot(ui,64.);
                let w=(r.width()*0.55).min(187.);
                if text_button(ui,"service-change",rect(r.left(),r.top()+8.,w,46.),if poster{"Change address"}else if custom{"Replace key"}else{"Use an API key"},Tone::Neutral){
                    self.changing=true;focus::request("service-value");
                }
                if custom&&text_button(ui,"service-forget",rect(r.left()+w+8.,r.top()+8.,(r.width()-w-8.).min(134.),46.),"Remove",Tone::Quiet){
                    self.remove=true;focus::request("service-keep");
                }
            }
        });
        act
    }
}
