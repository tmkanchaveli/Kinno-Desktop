//! Explicit, viewer-bound personal scores. Opening the editor reads one
//! target. Only the existing change review can authorize a remote write.
use super::*;
use crate::trackers::queue::Review;
use kinno_windows::{integrations::{Provider,choices,personal as service},storage::{Result,Store},tasks::Ticket};

#[derive(Default)]
pub(super) struct Rating {
    key:String,
    provider:Option<Provider>,
    episode:Option<String>,
    picker:bool,filter:String,limit:usize,
    need_read:bool,busy:Option<Ticket<service::Reply>>,
    score:Option<f64>,loaded:bool,
    consent:Option<u8>,error:String,
    review:Option<Review>,
}
impl Rating {
    pub fn active(&self)->bool{self.provider.is_some()}
    pub fn valid(&self,d:&Data,page:&Page)->bool{
        matches!(page,Page::Detail(k) if *k==self.key)
            &&self.provider==choices::effective_rating(d.active())
            &&find(d,&self.key).is_some_and(|t|service::writable(d.active(),t))
    }
    pub fn link(&mut self,ui:&mut Ui,d:&Data,t:&Title){
        let p=d.active();
        let Some(provider)=choices::effective_rating(p).filter(|_|service::writable(p,t))else{return};
        let label=if service::pending(p,t).is_some(){format!("{}   ·   Waiting for review",provider.label())}else{provider.label().into()};
        let r=slot(ui,70.);
        if row(ui,"my-rating",r,"My rating",&label,Some(Icon::Star),None).clicked(){
            *self=Self{key:t.key(),provider:Some(provider),need_read:true,..Self::default()};
            focus::request("back")
        }
    }
    fn refresh(&mut self){
        self.need_read=true;
        self.loaded=false;
        self.score=None;
        self.error.clear();
        self.busy=None;
    }
    pub fn back(&mut self){
        if let Some(review)=&mut self.review{
            if !review.back(){
                self.review=None;self.refresh();focus::request("back")
            }
        }else if self.picker{
            self.picker=false;self.filter.clear();focus::request("score-episodes")
        }else if let Some(score)=self.consent.take(){
            self.error.clear();focus::request(format!("score-{score}"))
        }else{
            *self=Self::default();focus::request("my-rating")
        }
    }
    fn read(&mut self,ctx:&Context,store:&mut Store,pool:&Pool){
        if self.need_read{
            self.need_read=false;
            let d=store.data();let p=d.active();
            let Some(t)=find(d,&self.key)else{return};
            let lookup=if let Some(id)=&self.episode{
                let Some(ep)=t.episodes.iter().find(|e|e.id==*id)else{return};
                service::Read::episode(p,t,ep)
            }else{service::Read::new(p,t)};
            match lookup{
                Ok(Some(task))=>self.busy=Some(pool.submit(ctx,move|a,alive|task.run(a,alive))),
                Ok(None)=>self.error="This rating is unavailable.".into(),
                Err(e)=>self.error=e
            }
        }
        if let Some(result)=Ticket::take(&mut self.busy){
            // Commit renewed credentials even when the read itself failed.
            match result.and_then(|reply|store.edit(|d|Ok(reply.apply(d.active_mut())))?){
                Ok(value)=>{
                    self.score=value;self.loaded=true;
                    if self.provider==Some(Provider::PublicMetaDb)&&value.is_some(){focus::request("score-remove")}
                    else{focus::request(format!("score-{}",value.map(|n|n.round().clamp(1.,10.) as u8).unwrap_or(1)))}
                }
                Err(e)=>{self.error=e;focus::request("score-retry")}
            }
        }
    }
    fn stage(&mut self,store:&mut Store,provider:Provider,value:Option<u8>,complete:bool)->Result<()>{
        let d=store.data();
        if choices::effective_rating(d.active())!=Some(provider){return Err("Choose your rating account again.".into())}
        let t=find(d,&self.key).ok_or("Reopen this title.")?.clone();
        store.edit(|d|{
            let p=d.active_mut();
            if let Some(id)=&self.episode{
                let ep=t.episodes.iter().find(|e|e.id==*id).ok_or("Choose this episode again.")?;
                service::queue_episode(p,&t,ep,value)?
            }else if complete{
                service::queue_completed(p,&t,value.ok_or("Choose a score first.")?)?
            }else{service::queue(p,&t,value)?};
            Ok(())
        })?;
        self.error.clear();self.consent=None;
        self.review=Some(Review::new(store,provider));
        Ok(())
    }
    fn pick(&mut self,ui:&mut Ui,t:&Title){
        let r=slot(ui,62.);
        let (changed,enter)=search(ui,"score-search",rect(r.left(),r.top()+2.,r.width(),48.),&mut self.filter,"Find an episode");
        if changed{self.limit=60}
        let q=self.filter.trim().to_lowercase();
        let mut shown=0;
        for(i,e)in t.episodes.iter().enumerate(){
            if e.unavailable||e.number==0||!super::details::episode_matches(e,&q){continue}
            shown+=1;
            if shown>self.limit{
                let r=slot(ui,57.);
                if text_button(ui,"score-next",rect(r.left(),r.top(),188.,48.),"More episodes",Tone::Neutral){self.limit+=60}
                break
            }
            let r=slot(ui,60.).shrink(2.);
            if row(ui,&format!("score-ep-{i}"),r,&e.label(),"",None,Some(self.episode.as_ref()==Some(&e.id))).clicked()||enter{
                self.episode=Some(e.id.clone());self.picker=false;self.refresh();focus::request("back");return
            }
        }
        if shown==0{note(ui,"No released episodes match.",DIM)}
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        if let Some(review)=&mut self.review{return review.show(ui,store,pool)}
        self.read(ui.ctx(),store,pool);
        let Some(provider)=self.provider else{return Act::Back};
        let d=store.data();let p=d.active();
        let Some(t)=find(d,&self.key)else{return Act::Back};
        let b=Bounds::get(ui);
        if head(ui,"My rating",Some(provider.label())){return Act::Back}
        let mut action=None;
        let width=b.inner().min(750.);
        let ep=self.episode.as_ref().and_then(|id|t.episodes.iter().find(|e|e.id==*id));
        if self.episode.is_some()&&ep.is_none(){self.episode=None;self.refresh();return Act::Idle}
        let subject=format!("{}   ·   {}   ·   {}",p.name,provider.label(),p.tracking.name(provider).unwrap_or("Connected"));
        let mut close=false;
        let scroll=format!("score-{:?}-{}-{}-{}",self.episode,self.picker,self.consent.is_some(),self.error.is_empty());
        vertical(ui,&scroll,rect((b.w-width)*0.5-4.,78.,width+8.,b.h-86.),|ui|{
            note(ui,&subject,DIM);
            let r=slot(ui,48.);line(ui.painter(),r,&t.name,bold(24.),FG);describe(ui,r,&t.name,true);
            if self.picker{self.pick(ui,t);return}
            if let Some(ep)=ep{note(ui,&ep.label(),FOCUS)}
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if let Some(n)=self.consent{
                note(ui,&format!("If this title isn’t in your AniList, add it as completed and mark every known episode watched with your {n}/10 rating?"),FG);
                note(ui,"Choose Rate only to leave viewing progress unchanged. You’ll still review before sending.",DIM);
                let r=slot(ui,62.);
                if text_button(ui,"score-cancel",rect(r.left(),r.top()+5.,108.,48.),"Cancel",Tone::Neutral){close=true}
                if text_button(ui,"score-only",rect(r.left()+119.,r.top()+5.,147.,48.),"Rate only",Tone::Primary){action=Some((Some(n),false))}
                let r=slot(ui,57.);
                if text_button(ui,"score-complete",rect(r.left(),r.top(),239.,47.),"Add as completed if new",Tone::Neutral){action=Some((Some(n),true))}
                return
            }
            if matches!(provider,Provider::WeTrakr|Provider::MdbList|Provider::PublicMetaDb)&&t.kind!="movie"&&t.episodes.iter().any(|e|!e.unavailable&&e.number>0){
                let r=slot(ui,65.);
                if text_button(ui,"score-episodes",rect(r.left(),r.top()+3.,160.,48.),if ep.is_some(){"Change episode"}else{"Rate an episode"},Tone::Neutral){
                    self.picker=true;self.limit=60;self.filter.clear();focus::request("score-search");return
                }
                if ep.is_some()&&text_button(ui,"score-title",rect(r.left()+171.,r.top()+3.,142.,48.),"Whole series",Tone::Neutral){
                    self.episode=None;self.refresh();return
                }
            }
            let queued=match ep{Some(e)=>service::pending_episode(p,t,e),None=>service::pending(p,t)};
            if let Some(value)=queued{
                note(ui,&value.map_or("Removal waiting for review.".into(),|v|format!("{v}/10 waiting for review.")),FOCUS);
                let r=slot(ui,62.);
                if text_button(ui,"score-review",rect(r.left(),r.top()+6.,189.,48.),"Review changes",Tone::Primary){
                    self.review=Some(Review::new(store,provider))
                }
                return
            }
            if self.busy.is_some(){note(ui,"Reading your rating…",DIM);return}
            if !self.loaded{
                let r=slot(ui,60.);
                if text_button(ui,"score-retry",rect(r.left(),r.top()+4.,129.,48.),"Retry",Tone::Neutral){self.refresh()}
                return
            }
            let summary=self.score.map_or("Not rated yet".to_owned(),|v|format!("Your rating   {v}/10"));
            let r=slot(ui,54.);
            icon(ui.painter(),r.left_center()+vec2(12.,0.),22.,ACCENT,Icon::Star);
            line(ui.painter(),rect(r.left()+34.,r.top(),r.width()-35.,54.),&summary,bold(20.),FOCUS);
            describe(ui,r,&summary,false);
            if provider==Provider::PublicMetaDb&&self.score.is_some(){
                note(ui,"Remove your current rating before choosing a different score.",DIM)
            }else{
                note(ui,"Choose a score to review before sending.",DIM);
                let cols=if width<590.{5}else{10};
                for i in 0..10/cols{
                    let r=slot(ui,62.);
                    let cell=(r.width()+8.)/cols as f32;
                    for j in 0..cols{
                        let n=(i*cols+j+1)as u8;
                        let current=self.score==Some(f64::from(n));
                        let a=rect(r.left()+j as f32*cell,r.top()+4.,cell-8.,50.);
                        let selected=button(ui,&format!("score-{n}"),a,&n.to_string(),None,true,if current{Tone::Selected}else{Tone::Neutral});
                        name_field(&selected,&format!("Rate {n} out of 10{}",if current{", current rating"}else{""}));
                        if selected.clicked()&&!current{
                            self.error.clear();
                            if provider==Provider::AniList&&self.score.is_none(){self.consent=Some(n);focus::request("score-cancel")}
                            else{action=Some((Some(n),false))}
                        }
                    }
                }
            }
            if self.score.is_some(){
                let r=slot(ui,64.);
                if text_button(ui,"score-remove",rect(r.left(),r.top()+7.,174.,48.),"Remove rating",Tone::Quiet){action=Some((None,false))}
            }
        });
        if close{self.back()}
        if let Some((value,complete))=action&&let Err(e)=self.stage(store,provider,value,complete){
            self.error=e;focus::request("back")
        }
        Act::Idle
    }
}
