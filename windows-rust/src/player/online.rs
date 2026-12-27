use super::*;
use kinno_windows::{providers,subtitles::{self,Caption,Cue,Timeline},tasks::{self,Ticket}};
use std::sync::Arc;
use super::timing::Sync;

#[derive(Clone)]
pub(super) struct TrackText{
    pub track:Caption,
    text:Arc<String>,
    pub lines:Arc<Vec<(Cue,String)>>,
    pub map:Option<Timeline>,
    pub label:String,
    pub anchors:Vec<(Cue,Cue)>,
    pub step:i32,
    pub local:bool,
}
impl TrackText{
    fn new(track:Caption,text:String,local:bool)->Self{
        let mut lines=subtitles::lines(&text);
        lines.sort_by_key(|v|v.0.start);
        Self{track,text:Arc::new(text),lines:Arc::new(lines),map:None,label:String::new(),anchors:vec![],step:0,local}
    }
    pub fn original(&self)->Self{
        let mut out=self.clone();
        out.map=None;out.anchors.clear();out.step=0;out.label.clear();out
    }
}
struct Applying{next:TrackText,serial:u64,manual:bool,automatic:bool}
#[derive(Default)]
pub(super) struct Online{
    checked:bool,attempted:bool,jobs:Vec<Option<Ticket<Vec<Caption>>>>,
    pub items:Vec<Caption>,transfer:Option<Ticket<TrackText>>,error:Option<String>,
    pub selected:Option<TrackText>,reattach:bool,
    applying:Option<Applying>,scale_step:i32,manual:bool,
    pub sync:Sync,local_fallback:Option<String>,
}
impl Online{
    pub(super) fn failed(&self)->bool{self.error.is_some()}
    pub(super) fn has_provider_choices(&self)->bool{
        !self.items.is_empty()||self.error.is_some()||self.transfer.is_some()||self.jobs.iter().any(Option::is_some)
    }
    pub fn corrected(&self)->bool{self.selected.as_ref().is_some_and(|t|t.map.is_some())}
    pub fn metrics(&self)->serde_json::Value{
        serde_json::json!({"applying":self.applying.is_some(),"searching":self.sync.busy(),
            "captured":self.sync.captured,"status":self.sync.status,
            "manual_points":self.selected.as_ref().map_or(0,|t|t.anchors.len()),
            "current":self.selected.as_ref().map(|t|t.label.as_str()),
            "lines":self.selected.as_ref().map_or(0,|t|t.lines.len())})
    }
    pub fn busy(&self)->bool{self.transfer.is_some()||self.applying.is_some()}
    pub fn reset_choice(&mut self){self.cancel();self.attempted=false;self.manual=false}
    pub fn suspend(&mut self){
        self.manual=false;self.transfer=None;self.local_fallback=None;self.attempted=true;self.reattach=false;
        self.applying=None;self.sync=Sync::default();
    }
    pub fn cancel(&mut self){self.suspend();self.selected=None;self.scale_step=0}
    pub fn reopen(&mut self){
        self.reattach=true;self.applying=None;self.sync=Sync::default();
    }
}
impl Player{
    pub(super) fn has_text(&self)->bool{
        self.snap.sub.is_some()&&self.snap.sub==self.snap.provider_sub&&self.online.selected.is_some()&&self.intent.sub.as_deref()!=Some("none")
    }
    pub(super) fn restore_provider(&mut self)->bool{
        let Some(track)=self.online.selected.clone() else{return false};
        let Some(session)=self.session.as_ref() else{return false};
        if let Some(id)=self.snap.provider_sub{
            self.intent.sub=Some(track.track.lang.clone());self.intent.sub_track=None;
            if track.local{self.tracks.clear(false)}else{self.tracks.pick_provider(&track.track)}
            session.property("sid",id);
        }else{
            self.queue_caption(track,true,false)
        }
        true
    }
    pub(super) fn queue_caption(&mut self,next:TrackText,manual:bool,automatic:bool){
        let Some(s)=&self.session else{return};
        if self.online.applying.is_some(){return}
        let text=next.text.as_ref().clone();
        if let Some(map)=&next.map{
            s.add_caption_aligned(text,format!("{} · Adjusted",next.track.name),next.track.lang.clone(),map.clone());
        }else{s.add_caption_text(text,next.track.name.clone(),next.track.lang.clone())}
        self.online.applying=Some(Applying{next,serial:self.snap.caption_changes,manual,automatic});
    }
    fn applied_caption(&mut self,ctx:&Context,d:&Data){
        let Some(pending)=self.online.applying.as_ref() else{return};
        if self.snap.caption_changes==pending.serial{return}
        let Some(pending)=self.online.applying.take()else{return};
        if self.snap.caption_error.is_some()||self.snap.provider_sub.is_none()||self.snap.sub!=self.snap.provider_sub{
            let msg=self.snap.caption_error.clone().unwrap_or_else(||"Couldn’t select this subtitle. Try another track.".into());
            self.online.error=Some(msg.clone());self.warning=Some(msg);
            self.online.sync.status="Couldn’t apply this change. Original timing kept.".into();
            return
        }
        if self.warning.is_some()&&self.warning==self.online.error{self.warning=None}
        self.online.error=None;
        let next=pending.next;
        if pending.manual{
            if next.local{self.tracks.clear(false)}else{self.tracks.pick_provider(&next.track)}
        }
        self.intent.sub=Some(next.track.lang.clone());self.intent.sub_track=None;
        self.last_sub=self.snap.provider_sub;
        self.online.scale_step=next.step;
        self.online.selected=Some(next);
        self.online.sync.status.clear();
        if pending.automatic&&Pref::AutoSync.on(d)&&self.intent.delay.abs()<0.0005{
            self.begin_comparison(ctx,d,true);
        }
    }
    pub(super) fn load_caption(&mut self,ctx:&Context,path:std::path::PathBuf){
        if self.online.busy(){return}
        self.online.sync=Sync::default();self.online.manual=true;self.online.attempted=true;
        self.online.local_fallback=Some(path.to_string_lossy().into_owned());
        self.online.transfer=Some(self.pool.submit(ctx,move|_,alive|{
            let text=subtitles::decode_file(&path)?;
            tasks::check(alive)?;
            Ok(TrackText::new(Caption{name:"Subtitle file".into(),lang:"und".into(),uri:String::new()},text,true))
        }));
        self.dismiss();
    }
    fn fetch_caption(&mut self,ctx:&Context,item:Caption,manual:bool){
        if self.online.applying.is_some(){return}
        self.online.manual=manual;self.online.local_fallback=None;self.online.sync=Sync::default();
        if self.online.error==self.warning{self.warning=None}
        self.online.error=None;self.online.attempted=true;
        let source=self.sources[self.index].clone();
        self.online.transfer=Some(self.pool.submit(ctx,move|agent,alive|{
            let body=subtitles::read(agent,&source,&item)?;
            tasks::check(alive)?;
            Ok(TrackText::new(item,body,false))
        }))
    }
    pub(super) fn caption_tick(&mut self,ctx:&Context,d:&Data){
        if !self.opened||self.session.is_none()||self.ended||self.error.is_some()||self.transport.burned(){return}
        self.applied_caption(ctx,d);
        self.compare_tick(ctx,d);
        let source=&self.sources[self.index];
        if !self.online.checked{
            self.online.checked=true;
            self.online.items=source.remote.clone();
            if !self.episode().id.starts_with("srv1:")&&source.provider!="offline"&&self.title.provider!="local"&&self.title.provider!="fixture"&&!matches!(self.title.kind.as_str(),"tv"|"trailer"){
                let id=&self.episode().id;
                let addons=d.addons().iter().filter(|a|a.allows("subtitles",&self.title.kind,id)).take(12).cloned().collect::<Vec<_>>();
                for a in addons{
                    let kind=self.title.kind.clone();let video=self.episode().id.clone();
                    let mut source=source.clone();
                    // Lookup needs only release hints.
                    if source.server.take().is_some(){
                        source.filename.clear();source.video_hash.clear();source.video_size=0;
                    }
                    source.headers.clear();source.uri.clear();source.remote.clear();source.subtitles.clear();
                    self.online.jobs.push(Some(self.pool.submit(ctx,move|agent,token|{
                        let tracks=providers::captions(agent,&a,&kind,&video,&source)?;
                        tasks::check(token)?;
                        Ok(tracks.into_iter().map(|(lang,uri)|Caption{lang,uri,name:a.display().into()}).collect())
                    })))
                }
            }
        }
        for job in &mut self.online.jobs{
            match Ticket::take(job){
                Some(Ok(items))=>self.online.items=subtitles::merge(&self.online.items,&items),
                Some(Err(e))=>self.online.error=Some(e),
                None=>{}
            }
        }
        if self.online.reattach{
            self.online.reattach=false;
            if self.intent.sub.as_deref()!=Some("none")&&let Some(track)=self.online.selected.clone(){
                self.queue_caption(track,false,false)
            }
        }
        if let Some(reply)=Ticket::take(&mut self.online.transfer){
            match reply{
                Ok(track)=>{self.online.local_fallback=None;self.queue_caption(track,self.online.manual,true)},
                Err(_) if self.online.local_fallback.is_some()=>{
                    // Keep bitmap, MicroDVD and system-codepage files playable.
                    if let Some(path)=self.online.local_fallback.take()&&let Some(s)=&self.session{
                        self.online.cancel();s.add_subtitle(path.clone());
                        self.intent.external.push(path);self.intent.sub=None;self.intent.sub_track=None;
                    }
                }
                Err(e)=>{self.warning=Some(e.clone());self.online.error=Some(e)}
            }
        }
        if self.online.attempted||self.online.transfer.is_some()||self.intent.sub.is_some(){return}
        if self.tracks.provider(){
            let complete=!self.online.jobs.iter().any(Option::is_some);
            if let Some(track)=self.tracks.match_provider(&self.online.items,complete).cloned(){
                self.fetch_caption(ctx,track,false);return
            }
            if !complete{return}
        }
        if self.tracks.embedded(false).is_some()&&self.snap.sub.is_some(){return}
        let language=|k:Pref|if k.value(d)=="device"{system_language()}else{k.value(d).into()};
        for code in [language(Pref::Subtitles),language(Pref::SubFallback)]{
            if matches!(code.as_str(),"none"|"forced"|""){break}
            if self.snap.tracks.iter().any(|t|t.kind=="sub"&&mpv::language(&t.language)==mpv::language(&code)){break}
            if let Some(item)=self.online.items.iter().find(|c|mpv::language(&c.lang)==mpv::language(&code)).cloned(){
                self.fetch_caption(ctx,item,false);break
            }
            if self.online.jobs.iter().any(Option::is_some){break}
        }
    }
    pub(super) fn caption_catalog(&mut self,ui:&mut Ui,d:&Data){
        if self.online.items.is_empty()&&self.online.jobs.iter().any(Option::is_some){note(ui,"Finding provider subtitles…",DIM)}
        if self.online.transfer.is_some(){
            let r=slot(ui,53.);
            if text_button(ui,"cancel-caption",r,"Cancel subtitle download",Tone::Neutral){self.online.transfer=None}
        }
        if self.online.items.is_empty()&&let Some(e)=&self.online.error{
            note(ui,e,FG);let r=slot(ui,53.);
            if text_button(ui,"retry-captions",r,"Search again",Tone::Neutral){
                self.online.jobs.clear();self.online.checked=false;self.online.error=None;self.online.attempted=false
            }
        }
        if self.online.items.is_empty(){return}

        let preferred=Pref::OnlyPreferred.available(d)&&Pref::OnlyPreferred.on(d);
        let filter=preferred&&!self.show_all_tracks;
        let mut picked=None;
        let preferred_languages=[Pref::Subtitles,Pref::SubFallback].map(|k|{
            let code=k.value(d);
            mpv::language(&if code=="device"{system_language()}else{code.into()})
        });
        let mut variants=std::collections::BTreeMap::<_,usize>::new();
        let mut choices=Vec::with_capacity(self.online.items.len());
        for (i,item) in self.online.items.iter().enumerate(){
            let lang=mpv::language(&item.lang);
            let selected=self.online.selected.as_ref().is_some_and(|v|v.track.uri==item.uri);
            let rank=preferred_languages.iter().position(|p|!p.is_empty()&&p==&lang).unwrap_or(2);
            if filter&&!selected&&rank==2{continue}
            let key=(lang,item.name.as_str());
            let ordinal=variants.entry(key.clone()).or_default();
            *ordinal+=1;
            choices.push((rank,i,selected,key,*ordinal));
        }
        choices.sort_by_key(|v|v.0);
        if focus::waiting_for("provider-entry"){
            if let Some((_,index,..))=choices.iter().find(|r|r.2).or_else(||choices.first()){
                focus::request(format!("provider-sub-{index}"))
            }else{focus::request("caption-providers")}
        }
        if choices.is_empty(){note(ui,"No provider tracks match your preferred languages.",DIM)}
        for (_,i,selected,key,ordinal) in choices{
            let item=&self.online.items[i];
            let label=super::menus::language_name(&item.lang);
            let title=if label.is_empty(){"Unknown language"}else{&label};
            let name=if item.name.is_empty(){"Provider"}else{&item.name};
            let detail=if variants[&key]>1{format!("Version {ordinal}   ·   {name}")}else{name.to_owned()};
            let r=slot(ui,60.);
            if row(ui,&format!("provider-sub-{i}"),r,title,&detail,None,Some(self.has_text()&&selected)).clicked(){picked=Some(item.clone())}
        }
        if preferred{
            let r=slot(ui,50.);
            if text_button(ui,"show-other-tracks",r,if filter{"Show all languages"}else{"Show preferred only"},Tone::Neutral){
                self.show_all_tracks=filter;
                focus::request("caption-providers")
            }
        }
        if self.online.jobs.iter().any(Option::is_some){note(ui,"Finding more subtitles…",DIM)}
        if let Some(e)=&self.online.error{
            note(ui,e,FG);
            let r=slot(ui,51.);
            if text_button(ui,"retry-captions",r,"Search again",Tone::Neutral){
                self.online.jobs.clear();self.online.checked=false;self.online.error=None;self.online.attempted=false
            }
        }
        if let Some(caption)=picked{
            if self.online.selected.as_ref().is_some_and(|s|s.track.uri==caption.uri){self.restore_provider();}
            else{self.fetch_caption(ui.ctx(),caption,true)}
            self.dismiss();
        }
    }
    pub(super) fn correct_drift(&mut self,ui:&mut Ui){
        if !self.has_text()||self.online.busy(){return}
        caption(ui,"Gradual drift");
        let step=super::menus::counter(ui,"drift","Drift",&format!("{:+.1} s/h",self.online.scale_step as f64*3.6));
        if step!=0{self.online.scale_step=(self.online.scale_step+step).clamp(-70,70)}
        let r=slot(ui,51.);
        if text_button(ui,"apply-drift",r,"Apply to this track",Tone::Neutral){
            let Some(mut track)=self.online.selected.as_ref().map(TrackText::original)else{return};
            self.online.sync.interrupt();
            track.step=self.online.scale_step;
            if track.step!=0{
                track.map=Timeline::new(1.+track.step as f64/1000.,0.,&[]);
                track.label=format!("Drift {:+.1} s/h",track.step as f64*3.6);
            }
            self.queue_caption(track,false,false);
            self.menu=None;self.wake();focus::request("captions");
        }
        note(ui,"Use drift when the timing difference grows. Positive values show later cues later.",DIM);
    }
}
