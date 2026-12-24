//! Suggestions keep the series collection independent from the chosen feed.
use super::*;
use kinno_windows::customization::Section as DetailSection;
use kinno_windows::{integrations::{choices::{self,More},related as service},storage::Store,tasks::Ticket};

#[derive(Default)]
pub(super) struct Related{
    identity:Option<(u8,String,More)>,
    busy:Option<Ticket<service::Reply>>,
    error:String,
    keys:Vec<String>,
    eligible:bool,
    retry:bool,
    local:Option<Id>,
}
impl Related{
    pub fn tick(&mut self,ctx:&Context,store:&mut Store,key:&str,pool:&Pool){
        let d=store.data();
        let p=d.active();
        let source=choices::effective_recommendations(p);
        if !kinno_windows::customization::Details::read(p)
            .enabled(kinno_windows::customization::Section::MoreLikeThis){
            *self=Self::default();
            return
        }
        if source==More::Tmdb{
            let Some(t)=find(d,key)else{*self=Self::default();return};
            let extra=p.discovery.extras.get(key);
            let fallback=(!Key::Tmdb.on(d)||Key::TmdbRelated.on(d))
                &&extra.is_none_or(|e|e.similar.is_empty());
            let id=Id::new((p.slot,&p.identity.remote_id,&p.identity.owner,&p.identity.server,key,
                p.titles.len(),&t.genres,&t.director,&t.cast,fallback,p.hidden.len()));
            if self.local!=Some(id){
                *self=Self{local:Some(id),..Default::default()};
                if fallback{
                    self.keys=kinno_windows::providers::related_titles(p,t).iter().map(|v|v.key()).collect();
                }
            }
            return
        }
        if self.retry||!self.identity.as_ref().is_some_and(|(slot,title,choice)|*slot==p.slot&&title==key&&*choice==source){
            *self=Self{identity:Some((p.slot,key.to_owned(),source)),..Default::default()};
            let Some(t)=find(d,key)else{return};
            match service::Request::new(p,t){
                Ok(Some(job))=>{
                    self.eligible=true;
                    self.busy=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive)))
                },
                Ok(None)=>{self.identity=None;return}
                Err(e)=>{self.eligible=true;self.error=e}
            }
        }
        if let Some(res)=Ticket::take(&mut self.busy){
            match res.and_then(|r|store.edit(|d|r.apply(d.active_mut()))){
                Ok(keys)=>self.keys=keys,
                Err(e)=>self.error=e,
            }
        }
    }
    pub fn available(&self,d:&Data,key:&str,section:DetailSection)->bool{
        let p=d.active();
        let extra=p.discovery.extras.get(key);
        let has_titles=|keys:&[String]|keys.iter().any(|k|find(d,k).is_some_and(|v|visible(d,v)&&!p.hidden.contains(&v.id)));
        match section{
            DetailSection::Collection=>extra.is_some_and(|x|has_titles(&x.parts)),
            DetailSection::MoreLikeThis if choices::effective_recommendations(p)==More::Tmdb=>
                extra.is_some_and(|x|has_titles(&x.similar))||has_titles(&self.keys),
            DetailSection::MoreLikeThis=>self.eligible,
            _=>false,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self,ui:&mut Ui,art:&mut Art,b:Bounds,d:&Data,key:&str,section:DetailSection,result:&mut Act){
        let p=d.active();
        let extra=p.discovery.extras.get(key);
        if let Some(extra)=extra&&section==DetailSection::Collection{
            let items=extra.parts.iter().filter_map(|k|find(d,k)).filter(|v|visible(d,v)).collect::<Vec<_>>();
            if !items.is_empty(){
                row_heading(ui,b,if extra.collection.is_empty(){"In this series"}else{&extra.collection},false,"set");
                rail(ui,art,b,d,"set",&items,false,result)
            }
        }
        if section!=DetailSection::MoreLikeThis{return}
        let source=choices::effective_recommendations(p);
        let local=source==More::Tmdb&&!self.keys.is_empty();
        let keys=if local{&self.keys}else if source==More::Tmdb{
            let Some(extra)=extra else{return};
            &extra.similar
        }else if self.eligible{&self.keys}else{return};
        let items=keys.iter().filter_map(|k|find(d,k)).filter(|v|visible(d,v)&&!p.hidden.contains(&v.id)).collect::<Vec<_>>();
        if items.is_empty()&&source==More::Tmdb{return}
        let title=format!("{}   ·   {}",tr("More like this"),if local{"Your catalog"}else{source.label()});
        row_heading(ui,b,&title,false,"similar");
        if !items.is_empty(){
            rail(ui,art,b,d,"similar",&items,false,result)
        }else{
            let loading=self.busy.is_some();
            let message=if loading{"Finding suggestions…"}else if self.error.is_empty(){"No similar titles here yet."}else{&self.error};
            let w=if loading{0.}else{96.};
            let galley=ui.painter().layout(message.to_owned(),body(15.),DIM,(b.inner()-w-14.).max(90.));
            let r=slot(ui,(galley.size().y+16.).max(61.));
            ui.painter().galley(pos2(b.side,r.center().y-galley.size().y/2.),galley,DIM);
            describe(ui,rect(b.side,r.top(),b.inner()-w-12.,r.height()),message,false);
            if !loading&&text_button(ui,"similar-retry",rect(b.end-w,r.center().y-23.,w,46.),"Retry",Tone::Neutral){
                self.retry=true;
                ui.ctx().request_repaint()
            }
        }
    }
}
