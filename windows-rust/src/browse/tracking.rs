//! Staging a change and sending it are separate decisions. A local watch mark
//! or library save never opens this sheet or modifies a remote account.
use super::*;
use crate::trackers::queue::Review;
use kinno_windows::{integrations::{Provider,actions::{self,Choice}},storage::Store};

#[derive(Default)]
pub(super) struct Sheet{
    key:String,episode:usize,picking:bool,filter:String,limit:usize,
    choices:Vec<Choice>,review:Option<Review>,provider:Option<Provider>,
    notice:String,error:String,
}
pub(super) fn available(p:&Profile,t:&Title)->bool{
    matches!(t.kind.as_str(),"movie"|"series"|"anime"|"show")
        &&(p.tracking.effective_library().is_some()||p.tracking.effective_progress().is_some())
}
impl Sheet{
    pub(super) fn active(&self)->bool{!self.key.is_empty()}
    fn populate(&mut self,d:&Data){
        let p=d.active();
        self.choices=find(d,&self.key).map(|t|actions::options(p,t,t.episodes.get(self.episode))).unwrap_or_default();
    }
    pub(super) fn link(&mut self,ui:&mut Ui,d:&Data,t:&Title){
        let p=d.active();
        if !available(p,t){return}
        let r=slot(ui,70.);
        let mut providers=Vec::new();
        for provider in [p.tracking.effective_library(),p.tracking.effective_progress()].into_iter().flatten(){
            if !providers.contains(&provider.label()){providers.push(provider.label())}
        }
        if row(ui,"title-tracking",r,"Tracker changes",&providers.join(" and "),Some(Icon::Pulse),None).clicked(){
            *self=Self{key:t.key(),episode:t.resume_index(p),..Default::default()};
            self.populate(d);focus::request("back")
        }
    }
    fn back(&mut self,d:&Data){
        if let Some(review)=&mut self.review{
            if !review.back(){
                self.review=None;self.populate(d);
                self.notice.clear();self.error.clear();
                if let Some(p)=self.provider.take(){
                    if let Some(i)=self.choices.iter().position(|c|c.provider==p){
                        focus::request(format!("change-{i}"));return
                    }
                }
                focus::request("back")
            }
        }else if self.picking{
            self.picking=false;self.filter.clear();focus::request("change-episode")
        }else{
            *self=Self::default();focus::request("title-tracking")
        }
    }
    fn episodes(&mut self,ui:&mut Ui,d:&Data,t:&Title){
        let r=slot(ui,62.);
        let (changed,enter)=search(ui,"change-filter",rect(r.left(),r.top()+2.,r.width(),48.),&mut self.filter,"Find an episode");
        if changed{self.limit=50}
        let filter=self.filter.to_lowercase();
        let mut matches=t.episodes.iter().enumerate().filter(|(_,e)|e.number>0&&!e.unavailable&&e.label().to_lowercase().contains(&filter)).peekable();
        if matches.peek().is_none(){note(ui,"No released episodes match this search.",DIM);return}
        for (i,e) in matches.by_ref().take(self.limit){
            let r=slot(ui,65.);
            if row(ui,&format!("change-ep-{i}"),r,&e.label(),"",None,Some(self.episode==i)).clicked()||enter{
                self.episode=i;
                self.populate(d);
                self.back(d);
                return
            }
        }
        if matches.next().is_some(){
            let r=slot(ui,58.);
            if text_button(ui,"change-load",rect(r.left(),r.top(),183.,46.),"More episodes",Tone::Neutral){self.limit+=50}
        }
    }
    pub(super) fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        if let Some(review)=&mut self.review{return review.show(ui,store,pool)}
        let d=store.data();
        let p=d.active();
        let Some(t)=find(d,&self.key)else{return Act::Back};
        let b=Bounds::get(ui);
        if head(ui,if self.picking{"Choose episode"}else{"Tracker changes"},None){return Act::Back}
        let w=b.inner().min(698.);
        let mut enqueue=None;let mut review=None;
        let scroll=format!("change-{}-{}",token(t),self.picking);
        vertical(ui,&scroll,rect((b.w-w)/2.-4.,79.,w+8.,b.h-86.),|ui|{
            let r=slot(ui,43.);
            line(ui.painter(),r,&t.name,bold(22.),FG);describe(ui,r,&t.name,true);
            if self.picking{self.episodes(ui,d,t);return}
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            else if !self.notice.is_empty(){note(ui,&self.notice,FOCUS)}
            else{note(ui,"Choose a change to review. Nothing is sent until you confirm it.",DIM)}
            if t.kind!="movie"&&p.tracking.effective_progress().is_some(){
                let r=slot(ui,72.);
                let episode=t.episodes.get(self.episode).map_or_else(||"Choose an episode".into(),Episode::label);
                if row(ui,"change-episode",r,"Viewing progress",&episode,Some(Icon::Film),None).clicked(){
                    self.picking=true;self.limit=50;self.notice.clear();self.error.clear();
                    focus::request("change-filter");return
                }
            }
            let mut shown=Vec::new();
            for (i,choice) in self.choices.iter().enumerate(){
                let provider=choice.provider;
                if !shown.contains(&provider){
                    shown.push(provider);
                    let name=p.tracking.name(provider).unwrap_or("Connected");
                    let header=format!("{}    ·    {name}",provider.label());
                    let r=slot(ui,51.);
                    describe(ui,r,&header,true);
                    line(ui.painter(),r,&header,bold(18.),FOCUS);
                    let waiting=p.tracking.pending(provider);
                    if waiting>0{
                        let r=slot(ui,68.);
                        let label=format!("{waiting} waiting for confirmation");
                        if row(ui,&format!("title-queue-{i}"),r,"Review changes",&label,Some(Icon::Clock),None).clicked(){
                            review=Some(provider);return
                        }
                    }
                }
                let r=slot(ui,73.).shrink2(vec2(0.,2.));
                let id=format!("change-{i}");
                if choice.enabled{
                    let desc=match (choice.watched,choice.present){
                        (true,Some(true))=>"Mark unwatched",
                        (true,_)=>"Mark watched",
                        (false,Some(true))=>"Remove from this list",
                        _=>"Add to this list",
                    };
                    if row(ui,&id,r,&choice.label,desc,Some(if choice.present==Some(true){Icon::Minus}else{Icon::Plus}),choice.present).clicked(){enqueue=Some(i);return}
                }else if choice.pending{
                    let state=if choice.present==Some(true){"On"}else{"Off"};
                    if row(ui,&id,r,&choice.label,&format!("{state}  ·  Review waiting change"),Some(Icon::Clock),None).clicked(){
                        review=Some(provider);return
                    }
                }else{
                    let label=rect(r.left()+10.,r.top(),r.width()-22.,30.);
                    line(ui.painter(),label,&choice.label,medium(16.),FG);
                    describe(ui,r,&format!("{}, {}",choice.label,choice.reason),false);
                    let hint=label.translate(vec2(0.,27.));
                    paragraph(ui.painter(),rect(hint.left(),hint.top(),hint.width(),40.),&choice.reason,body(14.),DIM,2);
                }
            }
            if self.choices.is_empty(){note(ui,"Select a tracker in Settings to use this feature.",DIM)}
        });
        if let Some(provider)=review{
            self.provider=Some(provider);
            self.review=Some(Review::new(store,provider));
        }else if let Some(i)=enqueue{
            self.notice.clear();self.error.clear();
            let title=t.clone();
            let item=&self.choices[i];
            let status=store.edit(|d|item.enqueue(d.active_mut(),&title,title.episodes.get(self.episode)));
            match status{
                Ok(true)=>self.notice=format!("Waiting for review on {}. Nothing has been sent.",item.provider.label()),
                Ok(false)=>self.notice="There is no additional change to send.".into(),
                Err(e)=>self.error=e,
            }
            self.populate(store.data());
            focus::request(format!("change-{i}"))
        }
        Act::Idle
    }
}
impl Browse{
    pub fn tracking_back(&mut self,d:&Data)->bool{
        if self.personal.active(){self.personal.back();return true}
        if !self.tracker.active(){return false}
        self.tracker.back(d);true
    }
    pub fn guard_tracking(&mut self,page:&Page,d:&Data){
        if self.personal.active()&&!self.personal.valid(d,page){self.personal=Default::default()}
        if !matches!(page,Page::Detail(_)){self.related=Default::default()}
        if self.tracker.active()&&(!matches!(page,Page::Detail(k) if *k==self.tracker.key)
            ||!find(d,&self.tracker.key).is_some_and(|t|available(d.active(),t))){
            self.tracker=Sheet::default()
        }
    }
}
