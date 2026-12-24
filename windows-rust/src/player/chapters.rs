//! Navigation belongs to the current file. Skip intent belongs to the episode,
//! so reconnecting does not re-arm a dismissed or rewound intro.
use super::*;
mod sharing;
use kinno_windows::{mpv::chapters::{self,Action,Chapter,Interval,Kind,Lookup,Policy,Services,SkipState},tasks::Ticket};
use std::sync::Arc;
fn ms(seconds:f64)->u64{(seconds*1000.).round() as u64}
pub(super) struct Timeline{
    policy:Policy,
    file:Arc<[Chapter]>,
    duration:u64,
    segments:Vec<Interval>,
    api:Vec<Interval>,
    fetched:bool,
    pending:Option<Ticket<Vec<Interval>>>,
    skip:SkipState,
    prompt:Option<Action>,
    automatic:u32,
    in_flight:Option<(Action,&'static str,Instant)>,
    notified:Option<(&'static str,Instant)>,
    via_more:bool,
    share:sharing::Draft,
}
impl Timeline{
    pub fn new(d:&Data,pos:f64)->Self{
        Self{policy:Policy::from(&d.active().settings),file:Arc::default(),duration:0,
            segments:Vec::new(),api:Vec::new(),fetched:false,pending:None,
            skip:SkipState::new(ms(pos)),prompt:None,automatic:0,in_flight:None,notified:None,via_more:false,share:Default::default()}
    }
    pub fn restart(&mut self){self.skip=SkipState::new(0);self.prompt=None;self.in_flight=None;self.notified=None}
    pub fn reopen(&mut self){
        self.share=Default::default();
        self.file=Arc::default();self.duration=0;self.segments.clear();self.prompt=None;self.in_flight=None;self.notified=None;
    }
    pub fn visible(&self)->bool{self.policy.show_chapters&&!self.file.is_empty()}
    fn current(&self,at:f64)->Option<usize>{
        chapters::index_at(&self.file,ms(at)).filter(|_|self.visible())
    }
    pub fn label(&self,time:f64)->Option<&str>{
        self.file.get(self.current(time)?)?.title.as_deref()
    }
    pub fn subtitle(&self,time:f64)->Option<&str>{
        self.label(time).filter(|_|self.policy.show_title)
    }
    pub fn marks(&self)->&[Chapter]{if self.visible(){&self.file}else{&[]}}
    pub fn user_seek(&mut self,from:f64,to:f64){
        self.skip.user_seek(ms(from),ms(to));self.prompt=None;self.in_flight=None;self.notified=None;
    }
    pub fn to_more(&self)->bool{self.via_more}
    pub fn metrics(&self,time:f64)->serde_json::Value{
        serde_json::json!({"count":self.file.len(),"visible":self.marks().len(),
            "current":self.current(time),"title":self.subtitle(time).is_some(),"api":self.api.len(),
            "segments":self.segments.len(),"prompt":self.prompt.map(|v|v.kind.key()),
            "skip_to":self.prompt.map(|v|v.target_ms),"seeking":self.in_flight.is_some(),"automatic":self.automatic,
            "scene":self.prompt.is_some_and(|a|a.post_credits)})
    }
}
impl Player{
    pub(super) fn chapter_tick(&mut self,ctx:&Context,d:&Data){
        let state=&mut self.chapters;
        state.prompt=None;
        if !self.opened||self.title.kind=="tv"||self.error.is_some()||self.ended{return}
        let movie=self.title.kind=="movie";
        if state.policy.enabled&&!state.fetched{
            state.fetched=true;
            let services=Services::for_profile(d.active());
            let ep=&self.title.episodes[self.ep];
            if services.capabilities().lookup_ready
                &&let Some(query)=Lookup::new(&self.title.id,&ep.id,(ep.season>0).then_some(ep.season),(ep.number>0).then_some(ep.number),movie){
                let query=query.with_external(&self.title.external_ids);
                state.pending=Some(self.pool.submit(ctx,move|agent,alive|Ok(services.fetch(agent,alive,&query))));
            }
        }
        let duration=ms(self.snap.duration.unwrap_or(0.));
        let update=Ticket::take(&mut state.pending).and_then(Result::ok);
        if duration!=state.duration||!Arc::ptr_eq(&state.file,&self.snap.chapters)||update.is_some(){
            state.file=self.snap.chapters.clone();
            state.duration=duration;
            if let Some(times)=update{state.api=times}
            state.segments=chapters::intervals(&state.file,duration,&state.api,movie);
            if movie{
                for segment in &mut state.segments{
                    if segment.kind==Kind::Outro&&segment.provider=="chapters"{segment.kind=Kind::MovieCredits}
                }
            }
        }
        if let Some((action,done,at))=state.in_flight{
            let reached=ms(self.snap.position).saturating_add(45)>=action.target_ms;
            if self.defer_seek.is_none()&&!self.snap.seeking&&reached{
                state.in_flight=None;
                state.skip.accepted(action);
                if action.automatic{
                    state.automatic+=1;
                    state.notified=Some((done,Instant::now()+Duration::from_millis(1400)));
                }
            }else if at.elapsed()>Duration::from_secs(5)&&!self.snap.buffering{
                state.in_flight=None;
                state.skip.user_seek(action.start_ms,ms(self.snap.position));
                self.warning=Some("The skip did not finish. Try again or choose another source.".into());
                self.last_input=Instant::now();
            }else{return}
        }
        if self.menu.is_some()||self.pip.is_some()||self.save_error.is_some()||self.waiting
            ||self.defer_seek.is_some()||self.seek.active()||self.snap.seeking||!self.snap.seekable
            ||self.party.room.as_ref().is_some_and(|r|!r.connected||!r.controls()){return}
        let auto=!self.intent.paused&&!self.snap.paused&&self.snap.playing&&!self.snap.buffering
            &&!self.party.active()&&self.session.is_some()&&(self.intent.start-self.snap.position).abs()<0.15;
        let proposed=state.skip.update(&state.segments,ms(self.intent.start),duration,&state.policy,auto);
        state.prompt=proposed;
    }
    pub(super) fn next_prompt(&self,d:&Data)->bool{
        let duration=self.snap.duration.unwrap_or(0.);
        if self.chapters.in_flight.is_some(){return false}
        if self.chapters.segments.is_empty(){return selection::next_prompt(d,self.intent.start,duration)}
        self.intent.start>0.&&chapters::next_prompt(&self.chapters.segments,ms(self.intent.start),ms(duration),
            ms(selection::next_threshold(d,duration)))
    }
    pub(super) fn open_chapters(&mut self,via_more:bool){
        if !self.chapters.visible(){return}
        self.chapters.via_more=via_more;
        self.open_menu(Menu::Chapters);
        focus::request(format!("chapter-{}",self.chapters.current(self.intent.start).unwrap_or(0)))
    }
    pub(super) fn jump_chapter(&mut self,forward:bool){
        let marks=self.chapters.marks();
        let pos=ms(self.intent.start);
        let target=if forward{chapters::next(marks,pos)}else{chapters::previous(marks,pos)};
        if let Some(target)=target{self.go_to_chapter(target)}
    }
    fn go_to_chapter(&mut self,start:u64){
        if !self.opened||!self.snap.seekable||self.chapters.duration==0||start>=self.chapters.duration{
            self.warning=Some("This source does not allow chapter jumps.".into());return
        }
        self.seek.preview(start as f64/1000.,self.chapters.duration as f64/1000.);
        self.commit();
        self.menu=None;focus::request("timeline")
    }
    pub(super) fn chapter_menu(&mut self,ui:&mut Ui){
        let current=self.chapters.current(self.intent.start);
        let mut goto=None;
        for (i,c) in self.chapters.file.iter().enumerate(){
            let r=slot(ui,61.);
            let label=c.title.clone().unwrap_or_else(||format!("Chapter {}",i+1));
            let detail=format!("{}    ·    Chapter {}",time(c.start_ms as f64/1000.),i+1);
            if row(ui,&format!("chapter-{i}"),r,&label,&detail,None,Some(current==Some(i))).clicked(){
                goto=Some(c.start_ms)
            }
        }
        if let Some(target)=goto{self.go_to_chapter(target)}
    }
    pub(super) fn skip_controls(&mut self,ui:&Ui,b:Bounds)->bool{
        if self.menu.is_some()||self.pip.is_some(){return false}
        let Some(action)=self.chapters.prompt else{
            if let Some((message,until))=self.chapters.notified{
                if until>Instant::now(){
                    let r=rect(b.w-205.,74.,187.,44.);
                    ui.painter().rect_filled(r,22,Color32::from_black_alpha(205));
                    ui.painter().text(r.center(),Align2::CENTER_CENTER,message,medium(15.),FG);
                    return true
                }
                self.chapters.notified=None;
            }
            return false
        };
        let (title,done)=match (action.kind,action.post_credits){
            (Kind::Intro,_)=>("Skip intro","Intro skipped"),
            (Kind::Recap,_)=>("Skip recap","Recap skipped"),
            (Kind::MovieCredits|Kind::Outro,true)=>("Skip to scene","Credits skipped"),
            (Kind::MovieCredits,false)=>("Skip credits","Credits skipped"),
            (Kind::Outro,false)=>("Skip outro","Outro skipped"),
            (Kind::PostCredits,_)=>return false,
        };
        let key=ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::N));
        let x=b.w-238.;
        let accept=action.automatic||key||click(ui,"skip-segment",rect(x,72.,165.,48.),title,Icon::Next,true,Tone::Primary);
        if accept{
            let target=action.target_ms as f64/1000.;
            if let Some(to)=self.party_seek(target)&&let Some(s)=self.session.as_ref(){
                self.seek.preview(to,self.chapters.duration as f64/1000.);
                if let Some(t)=self.seek.commit(){
                    self.intent.start=t;
                    self.defer_seek=Some((t,Instant::now()));
                    s.seek(t);
                    self.last_motion=Instant::now();
                    self.chapters.in_flight=Some((action,done,Instant::now()));
                    self.chapters.prompt=None;
                    if !action.automatic{
                        self.wake();focus::request("timeline")
                    }
                    self.party_publish();
                }
            }
        }else if click(ui,"keep-segment",rect(x+172.,73.,46.,46.),"Keep watching",Icon::Close,false,Tone::Glass){
            self.chapters.skip.dismiss();self.chapters.prompt=None;focus::request("timeline");
        }
        true
    }
}
