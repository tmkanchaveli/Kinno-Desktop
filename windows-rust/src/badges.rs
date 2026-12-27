//! Choose list and playback labels independently. No regular expressions are
//! compiled on the render thread and no configured URL enters a visible label.
use crate::{nav::Act,widgets::*};
use eframe::egui::*;
use kinno_windows::{focus,integrations::badges::{self as api,Engine,Job,Plan,Review,Settings},
    model::*,storage::{Result,Store},tasks::{Pool,Ticket},theme::*};
use std::{collections::HashMap,hash::{DefaultHasher,Hash,Hasher}};

#[derive(Default)]
pub struct Cache{
    requested:Option<Plan>,
    work:Option<Ticket<Engine>>,
    ready:Option<Engine>,
    rows:HashMap<u64,Vec<String>>,
    player:Option<(usize,String,Vec<String>)>,
}

impl Cache{
    pub fn refresh(&mut self,ctx:&Context,p:&Profile,pool:&Pool){
        if p.needs_pin()||!p.settings.contains_key(api::RULES){
            if self.requested.is_some(){*self=Self::default()}
            return
        }
        if self.requested.as_ref().is_none_or(|v|!v.current(p)){
            let plan=Plan::new(p);
            *self=Self{requested:Some(plan.clone()),work:Some(pool.submit(ctx,move|_,alive|plan.compile(alive))),..Default::default()};
        }
        if let Some(result)=Ticket::take(&mut self.work){
            self.ready=result.ok().filter(|e|e.current(p));
            self.player=None;
            self.rows.clear();
        }
    }
    pub fn list(&mut self,s:&Source)->&[String]{
        let Some(engine)=self.ready.as_ref()else{return &[]};
        let mut h=DefaultHasher::new();
        (&s.badge_inputs,&s.name,&s.detail,&s.filename,&s.uri,s.video_size).hash(&mut h);
        if self.rows.len()>=640{self.rows.clear()}
        self.rows.entry(h.finish()).or_insert_with(||engine.list(s).labels)
    }
    pub fn playing(&mut self,index:usize,s:&Source,decoder:String)->&[String]{
        let Some(engine)=self.ready.as_ref()else{return &[]};
        if self.player.as_ref().is_none_or(|(i,f,_)|*i!=index||f!=&decoder){
            let projected=engine.player(s,&decoder);
            let mut labels=projected.labels;
            if !labels.is_empty(){
                for fact in projected.facts{
                    if !labels.iter().any(|v|v.eq_ignore_ascii_case(&fact)){labels.push(fact)}
                }
            }
            self.player=Some((index,decoder,labels));
        }
        &self.player.as_ref().unwrap().2
    }
}

/// A straight row keeps labels visibly distinct from rounded interactive buttons.
pub fn strip(p:&Painter,r:Rect,labels:&[String],video:bool){
    let mut x=r.left();
    for (n,label) in labels.iter().enumerate(){
        let color=if n==0{FOCUS}else{FG};
        let ink=if n==0{ACTIVE}else if video{Color32::from_black_alpha(208)}else{PANEL};
        let width=(p.layout_no_wrap(label.clone(),medium(13.),color).size().x+16.).min(r.right()-x);
        if width<34.{break}
        let chip=rect(x,r.top(),width,23.);
        p.rect_filled(chip,5,ink);
        p.rect_stroke(chip,5,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
        line(p,chip.shrink2(vec2(8.,0.)),label,medium(13.),color);
        x+=width+6.;
    }
}

#[derive(Default)]
enum Stage{#[default]List,Input,Pending(Option<Ticket<Review>>),Inspect(Review),Remove(usize),Discard}
#[derive(Default)]
pub struct Manager{
    stage:Stage,
    address:String,
    updating:Option<usize>,
    error:String,
    saved:String,
}
impl Manager{
    fn list(&mut self){
        self.stage=Stage::List;self.updating=None;self.error.clear();self.address.clear();
        focus::request("badge-import");
    }
    pub fn back(&mut self)->bool{
        self.error.clear();
        match self.stage{
            Stage::List=>return false,
            Stage::Discard=>{self.stage=Stage::Input;focus::request("badge-url")}
            Stage::Input if !self.address.is_empty()=>{self.stage=Stage::Discard;focus::request("badge-keep")}
            Stage::Inspect(_)|Stage::Pending(_) if self.updating.is_none()=>{
                self.stage=Stage::Input;focus::request("badge-url")
            }
            Stage::Remove(i)=>{self.list();focus::request(format!("badge-remove-{i}"))}
            _=>self.list()
        }
        true
    }
    fn start(&mut self,ui:&Ui,pool:&Pool,job:Result<Job>,index:Option<usize>){
        self.error.clear();self.saved.clear();
        match job{
            Ok(job)=>{
                self.updating=index;
                self.stage=Stage::Pending(Some(pool.submit(ui.ctx(),move|agent,alive|job.run(agent,alive))));
                focus::request("badge-cancel")
            }
            Err(e)=>{self.error=e;if index.is_none(){focus::request("badge-url")}}
        }
    }
    fn commit(&mut self,result:Result<()>,target:String,notice:&str){
        self.saved.clear();self.error.clear();
        match result{
            Ok(())=>{self.list();self.saved=notice.into();focus::request(target)}
            Err(e)=>self.error=e,
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        if let Stage::Pending(ticket)=&mut self.stage&&let Some(result)=Ticket::take(ticket){
            match result{
                Ok(review)=>{self.stage=Stage::Inspect(review);focus::request("badge-save")}
                Err(e)=>{self.back();self.error=e}
            }
        }
        let b=Bounds::get(ui);
        let width=b.inner().min(760.);let x=(b.w-width)*0.5;
        if click(ui,"back",rect(x,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return Act::Back}
        let r=rect(x+56.,13.,width-56.,52.);
        let title=match self.stage{
            Stage::List=>"Stream badges",Stage::Input=>"Import badges",Stage::Pending(_)=>"Checking badges",
            Stage::Inspect(_)=>"Review badges",Stage::Remove(_)=>"Remove this set?",Stage::Discard=>"Discard address?",
        };
        line(ui.painter(),r,title,bold(if b.w<560.{25.}else{31.}),FG);describe(ui,r,title,true);
        let mut next=Act::Idle;
        let screen=std::mem::discriminant(&self.stage);
        vertical(ui,&format!("badges-{screen:?}"),rect(x-4.,78.,width+12.,b.h-84.),|ui|{
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            else if !self.saved.is_empty(){note(ui,&self.saved,ACCENT)}
            match &self.stage{
                Stage::List=>next=self.entries(ui,store,pool),
                Stage::Input=>{
                    note(ui,kinno_windows::device_text!("Kinno requests this file once for review. Matching happens on this ", ". Image links in the file are ignored."),DIM);
                    let enter=field(ui,"badge-url","Badge set address","https://…",&mut self.address,true);
                    let r=slot(ui,60.);
                    if click(ui,"badge-review",rect(r.left(),r.top()+6.,177.,46.),"Review set",Icon::Next,true,Tone::Primary)||enter{
                        self.start(ui,pool,Job::import(store.data().active(),&self.address),None)
                    }
                    if text_button(ui,"badge-cancel",rect(r.left()+189.,r.top()+6.,104.,46.),"Cancel",Tone::Quiet){next=Act::Back}
                }
                Stage::Pending(_)=>{
                    note(ui,"Checking the labels and matching rules…",DIM);
                    let r=slot(ui,58.);
                    if text_button(ui,"badge-cancel",rect(r.left(),r.top()+4.,120.,46.),"Cancel",Tone::Neutral){next=Act::Back}
                }
                Stage::Inspect(review)=>{
                    let result=&review.summary;
                    let count=result.enabled;
                    let label=format!("{}   ·   {count} supported {}",result.label,if count==1{"rule"}else{"rules"});
                    let r=slot(ui,48.);
                    line(ui.painter(),r,&label,bold(20.),FG);describe(ui,r,&label,true);
                    if !result.examples.is_empty(){
                        let strip_area=slot(ui,35.);
                        strip(ui.painter(),strip_area,&result.examples,false);
                        describe(ui,strip_area,&result.examples.join(", "),false);
                    }
                    if result.skipped>0{note(ui,&format!("{} unsupported or disabled rules will be skipped.",result.skipped),ACCENT)}
                    note(ui,if self.updating.is_some(){"Update this set on this profile. Existing choices for the list and the player are kept."}else{"Save these labels for this profile. You can choose separate sets for the source list and the player."},DIM);
                    let r=slot(ui,60.);
                    if click(ui,"badge-save",rect(r.left(),r.top()+5.,178.,46.),if self.updating.is_some(){"Update set"}else{"Save set"},Icon::Check,true,Tone::Primary){
                        let result=store.edit(|d|review.apply(d.active_mut()));
                        self.commit(result,"badge-import".into(),"Badge set saved.")
                    }
                    if text_button(ui,"badge-cancel",rect(r.left()+191.,r.top()+5.,103.,46.),"Cancel",Tone::Quiet){next=Act::Back}
                }
                Stage::Remove(_)|Stage::Discard=>{
                    let item=if let Stage::Remove(i)=self.stage{Some(i)}else{None};
                    note(ui,if item.is_some(){"This removes its labels from this profile. The original file stays where it is."}else{"The unsaved address will be cleared."},DIM);
                    let r=slot(ui,62.);
                    if text_button(ui,"badge-keep",rect(r.left(),r.top()+6.,134.,46.),"Cancel",Tone::Neutral){next=Act::Back}
                    if text_button(ui,"badge-confirm",rect(r.left()+146.,r.top()+6.,142.,46.),if item.is_some(){"Remove"}else{"Discard"},Tone::Danger){
                        if let Some(i)=item{
                            self.commit(store.edit(|d|api::remove(d.active_mut(),i)),"badge-import".into(),"Badge set removed.")
                        }else{self.list()}
                    }
                }
            }
        });
        next
    }

    fn entries(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        let settings=Settings::read(store.data().active());
        let has_space=settings.imports.len()<api::LIMIT;
        let name=&store.data().active().name;
        note(ui,&format!("{}   ·   {} of {} sets saved",name,settings.imports.len(),api::LIMIT),DIM);
        let r=slot(ui,66.);
        let mut x=r.left();
        if has_space{
            if click(ui,"badge-import",rect(x,r.top()+5.,164.,46.),"Import set",Icon::Plus,true,Tone::Primary){
                self.saved.clear();self.error.clear();self.stage=Stage::Input;focus::request("badge-url")
            }
            x+=172.;
        }
        if click(ui,if has_space{"badge-settings"}else{"badge-import"},rect(x,r.top()+5.,(r.right()-x).min(186.),46.),
                 if r.width()<385.{"Settings"}else{"Label settings"},Icon::Sliders,true,Tone::Neutral){return Act::TitleSettings}
        if settings.imports.is_empty(){
            note(ui,"Add a rule file to mark sources by quality, language or format. You can also show matching badges beside the player controls.",FG);
            note(ui,"The file stays available offline. Refresh a set when you want to check for changes.",DIM);
            return Act::Idle
        }
        for (i,current) in settings.imports.iter().enumerate(){
            let id=format!("badge-list-{i}");
            let r=slot(ui,75.);
            let count=current.enabled;
            let name=if current.examples.is_empty(){format!("{}  ·  {} {}",current.label,count,if count==1{"rule"}else{"rules"})}
                else{format!("{}   ·   {}",current.label,current.examples.join(", "))};
            if row(ui,&id,r,&name,if current.active{"In source list"}else{"Use in source list"},Some(Icon::Grid),Some(current.active)).clicked()&&!current.active{
                self.commit(store.edit(|d|api::activate(d.active_mut(),i)),id,"Source labels updated.")
            }
            let r=slot(ui,67.);
            let id=format!("badge-refresh-{i}");
            if click(ui,&id,rect(r.left()+6.,r.top()+7.,134.,44.),"Refresh",Icon::Retry,true,Tone::Neutral){
                self.start(ui,pool,Job::refresh(store.data().active(),i),Some(i))
            }
            if text_button(ui,&format!("badge-remove-{i}"),rect(r.left()+150.,r.top()+7.,118.,44.),"Remove",Tone::Quiet){
                self.stage=Stage::Remove(i);self.error.clear();self.saved.clear();focus::request("badge-keep")
            }
        }
        if !settings.player{
            note(ui,"To see labels during playback, turn on Show badges in player in Label settings.",DIM);
            return Act::Idle
        }
        let header=slot(ui,59.);
        line(ui.painter(),header,"During playback",bold(20.),FG);describe(ui,header,"During playback",true);
        for i in 0..=settings.imports.len(){
            let choice=i.checked_sub(1);
            let label=choice.map_or_else(||"Follow the source list".to_string(),|n|{
                let item=&settings.imports[n];
                if item.examples.is_empty(){item.label.clone()}else{format!("{}   ·   {}",item.label,item.examples.join(", "))}
            });
            let target=format!("badge-player-{i}");
            let r=slot(ui,57.);
            if row(ui,&target,r,&label,"",None,Some(choice==settings.player_source)).clicked(){
                self.commit(store.edit(|d|api::set_player_source(d.active_mut(),choice)),target,"Player labels updated.")
            }
        }
        Act::Idle
    }
}
