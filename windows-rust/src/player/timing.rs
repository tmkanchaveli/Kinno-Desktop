//! Caption timing owns no player or filesystem state. Reads and matching
//! run on the shared pool, and a new selection drops the old reply.
use super::*;
use kinno_windows::{
    subtitles::{self,Cue,Timeline,Alignment},
    tasks::{self,Ticket},
};

#[derive(Default)]
pub(super) struct Sync{
    comparing:Option<Ticket<Comparison>>,
    listening:Option<mpv::dialogue::Probe>,
    audio:Option<i64>,
    automatic:bool,
    pub status:String,
    pub captured:Option<i64>,
    query:String,
    // Distinguish replacing the first mark from anchoring a later line.
    second:bool,
    pages:usize,
}
enum Comparison{Fit(Alignment),Within,Uncertain,Missing}
impl Sync{
    pub fn busy(&self)->bool{self.comparing.is_some()||self.listening.is_some()}
    pub fn escape(&mut self)->bool{
        let was=self.captured.take().is_some();
        self.query.clear();self.second=false;self.pages=1;
        was
    }
    pub fn interrupt(&mut self){
        self.comparing=None;self.listening=None;self.audio=None;self.automatic=false;
        self.escape();self.status.clear()
    }
}
fn stamp(ms:i64)->String{
    let cs=(ms.max(0)+5)/10;
    format!("{}.{:02}",time((cs/100)as f64),cs%100)
}
fn evaluate(cues:&[Cue],reference:&[Cue],flexible:bool,tolerance:i32)->Comparison{
    let Some(fit)=subtitles::align(cues,reference) else{return Comparison::Uncertain};
    if !flexible&&(fit.coverage<0.85||fit.matched<12){return Comparison::Uncertain}
    // Evaluate both ends. A file can start correctly and drift out later.
    let peak=cues.iter().map(|t|(fit.offset_ms+(fit.scale-1.)*t.start as f64).abs()).fold(0.,f64::max);
    if peak<=tolerance as f64+0.5{Comparison::Within}else{Comparison::Fit(fit)}
}
fn dialogue_fit(cues:&[Cue],voice:&[Cue],flexible:bool,tolerance:i32)->Comparison{
    match subtitles::align_dialogue(cues,voice,flexible){
        None=>Comparison::Uncertain,
        Some(fit) if fit.offset_ms.abs()<=tolerance as f64=>Comparison::Within,
        Some(fit)=>Comparison::Fit(fit),
    }
}

impl Player{
    fn reference_track(&self)->Option<i64>{
        let source=&self.sources[self.index];
        if source.server.is_some()||self.title.kind=="tv"{return None}
        let lang=mpv::language(self.online.selected.as_ref()?.track.lang.as_str());
        self.snap.tracks.iter().filter(|t|t.kind=="sub"&&!t.external&&!t.forced&&self.snap.text_subs.contains(&t.id))
            .min_by_key(|t|(mpv::language(&t.language)!=lang,t.id)).map(|t|t.id)
    }
    fn dialogue_track(&self)->Option<i64>{
        if self.title.kind=="tv"{None}else{self.snap.audio}
    }
    fn begin_dialogue(&mut self,d:&Data){
        let audio=self.dialogue_track();
        let state=&mut self.online.sync;
        let (Some(session),Some(id))=(&self.session,audio)else{
            state.status="No timing reference. Try matching a line.".into();return
        };
        state.audio=Some(id);
        state.listening=Some(session.dialogue(id,Pref::FlexibleSync.on(d)));
        state.status="Matching dialogue during playback…".into();
    }
    pub(super)fn begin_comparison(&mut self,ctx:&Context,d:&Data,automatic:bool){
        if !self.has_text()||self.online.busy(){return}
        let Some(track)=&self.online.selected else{return};
        if track.lines.len()<8{return}
        self.online.sync.interrupt();
        self.online.sync.automatic=automatic;
        let Some(reference)=self.reference_track()else{self.begin_dialogue(d);return};
        let lines=track.lines.clone();
        let mut source=self.sources[self.index].clone();
        source.remote.clear();source.subtitles.clear();
        let flexible=Pref::FlexibleSync.on(d);
        let tolerance=Pref::SyncTolerance.number(d);
        let state=&mut self.online.sync;
        state.comparing=Some(self.pool.submit(ctx,move|agent,alive|{
            let Some(times)=subtitles::reference(agent,&source,alive,reference)else{return Ok(Comparison::Missing)};
            tasks::check(alive)?;
            let cues=lines.iter().map(|v|v.0).collect::<Vec<_>>();
            let outcome=evaluate(&cues,&times,flexible,tolerance);
            tasks::check(alive)?;
            Ok(outcome)
        }));
    }
    pub(super)fn compare_tick(&mut self,ctx:&Context,d:&Data){
        if !self.online.sync.busy(){return}
        if !self.has_text()||self.online.busy()||self.online.sync.automatic&&(!Pref::AutoSync.on(d)||self.intent.delay.abs()>=0.0005){
            self.online.sync.interrupt();return
        }
        let state=&mut self.online.sync;
        if state.audio.is_some()&&state.audio!=self.snap.audio{
            state.interrupt();state.status="Audio changed. Try matching again.".into();return
        }
        if let Some(probe)=&state.listening{
            let Some(answer)=probe.take()else{return};
            state.listening=None;
            let voice=match answer{Ok(v)=>v,Err(e)=>{state.status=e.into();return}};
            let Some(track)=self.online.selected.as_ref()else{return};
            let lines=track.lines.clone();
            let flexible=Pref::FlexibleSync.on(d);
            let tolerance=Pref::SyncTolerance.number(d);
            state.comparing=Some(self.pool.submit(ctx,move|_,alive|{
                let cues=lines.iter().map(|v|v.0).collect::<Vec<_>>();
                tasks::check(alive)?;
                Ok(dialogue_fit(&cues,&voice,flexible,tolerance))
            }));
            return
        }
        let Some(answer)=Ticket::take(&mut self.online.sync.comparing)else{return};
        let dialogue=self.online.sync.audio.take().is_some();
        self.online.sync.status=match answer{
            Ok(Comparison::Missing)=>{self.begin_dialogue(d);return}
            Err(e)=>e,
            Ok(Comparison::Uncertain) if dialogue=>"No clear dialogue match. Timing unchanged.".into(),
            Ok(Comparison::Uncertain)=>"No reliable match. Timing unchanged.".into(),
            Ok(Comparison::Within)=>"Original timing is within your tolerance.".into(),
            Ok(Comparison::Fit(fit))=>{
                let Some(mut next)=self.online.selected.as_ref().map(online::TrackText::original)else{return};
                next.map=Some(fit.timeline);
                let label=if dialogue{"Dialogue"}else{"Auto"};
                next.label=format!("{label} · {} lines · {:+.2} s",fit.matched,fit.offset_ms/1000.);
                self.queue_caption(next,false,false);
                String::new()
            }
        };
    }
    fn mark(&mut self,line:usize){
        let Some(mut next)=self.online.selected.clone()else{return};
        let state=&mut self.online.sync;
        let Some(at)=state.captured else{return};
        let Some(&(cue,_))=next.lines.get(line)else{return};
        let desired=at-(self.intent.delay*1000.).round()as i64;
        if desired<0{
            state.status="Reduce the saved delay before using this moment.".into();return
        }
        let target=Cue{start:desired,end:desired+cue.end-cue.start};
        if !state.second{next.anchors.clear()}
        if let Some((previous,last))=next.anchors.first()
            &&(cue.start<previous.start+5000||target.start<last.start+5000){
            state.status="Choose a line at least five seconds after the first.".into();return
        }
        next.anchors.push((cue,target));
        let Some(map)=Timeline::aligned(&next.anchors)else{
            state.status="These points are too far apart in timing. Try another line.".into();return
        };
        next.step=0;next.map=Some(map);
        next.label=if state.second{"Two lines matched".into()}else{format!("Matched at {}  ·  {:+.2} s",stamp(at),(target.start-cue.start)as f64/1000.)};
        state.interrupt();self.queue_caption(next,false,false);
        self.menu=None;self.wake();focus::request("captions")
    }
    pub(super)fn start_mark(&mut self){
        let Some(track)=self.online.selected.as_ref().filter(|t|!t.lines.is_empty())else{return};
        let s=&mut self.online.sync;
        s.interrupt();s.captured=Some((self.intent.start*1000.).round()as i64);s.second=track.anchors.len()==1;
        self.menu=Some(Menu::Timing);self.wake();focus::request("line-search")
    }
    pub(super)fn timing_menu(&mut self,ui:&mut Ui,r:Rect,d:&Data){
        if self.online.sync.captured.is_some(){self.line_picker(ui,r);return}
        let reference=self.reference_track();
        vertical(ui,"timing-controls",r,|ui|{
            if self.online.busy(){
                note(ui,"Applying subtitle timing…",DIM);return
            }
            self.delay_control(ui);
            if !self.has_text(){return}
            let Some(track)=self.online.selected.as_ref()else{return};
            if track.lines.is_empty(){return}
            let second=track.anchors.len()==1;
            let reset=track.map.is_some();
            let can_compare=(reference.is_some()||self.dialogue_track().is_some())&&track.lines.len()>=8;
            if !track.label.is_empty(){note(ui,&track.label,ACCENT)}
            if self.online.sync.listening.is_some()&&self.snap.paused{
                let r=slot(ui,53.);
                if click(ui,"resume-for-dialogue",r,"Resume to match dialogue",Icon::Play,self.intent.paused,Tone::Neutral){
                    self.pause();focus::request("cancel-fit")
                }
            }
            else if !self.online.sync.status.is_empty(){note(ui,&self.online.sync.status,DIM)}
            let r=slot(ui,54.);
            if click(ui,"capture-line",r,if second{"Match a later line"}else{"Match a line now"},Icon::Clock,true,Tone::Primary){
                self.start_mark();return
            }
            note(ui,if second{"Mark a later phrase to fix drift across the video."}else{"Press Y as the words are spoken, then find the line. The time stays fixed while you search."},DIM);
            if self.online.sync.busy(){
                let r=slot(ui,53.);
                if text_button(ui,"cancel-fit",r,"Cancel comparison",Tone::Neutral){self.online.sync.interrupt();focus::request("compare-lines")}
            }else if can_compare{
                let r=slot(ui,63.);
                let detail=if reference.is_some(){"Compare with the video’s text track"}else{"Match dialogue during playback"};
                if row(ui,"compare-lines",r,"Match automatically",detail,Some(Icon::Sliders),None).clicked(){
                    self.begin_comparison(ui.ctx(),d,false);focus::request("capture-line")
                }
            }
            if reset{
                let r=slot(ui,54.);
                if click(ui,"restore-timing",r,"Use original timing",Icon::Retry,true,Tone::Neutral){
                    self.online.sync.interrupt();
                    if let Some(next)=self.online.selected.as_ref().map(online::TrackText::original){self.queue_caption(next,false,false)}
                    focus::request("capture-line")
                }
            }
            self.correct_drift(ui);
            note(ui,"Line matching and drift reset when you leave the video.",DIM);
        })
    }


    fn line_picker(&mut self,ui:&mut Ui,r:Rect){
        let Some(track)=&self.online.selected else{self.dismiss();return};
        let lines=track.lines.clone();
        let state=&mut self.online.sync;
        let Some(at)=state.captured else{return};
        let head=rect(r.left()+5.,r.top(),r.width()-10.,44.);
        let time_label=format!("At {}",stamp(at));
        describe(ui,head,&time_label,false);
        line(ui.painter(),rect(head.left()+5.,head.top(),head.width()-121.,44.),&time_label,medium(16.),ACCENT);
        if text_button(ui,"recapture",rect(head.right()-111.,head.top(),111.,44.),"Use now",Tone::Neutral){
            state.captured=Some((self.intent.start*1000.).round()as i64);state.status.clear();focus::request("line-search")
        }
        let (changed,enter)=search(ui,"line-search",head.translate(vec2(0.,51.)),&mut state.query,"Find the words");
        if changed{state.pages=1;state.status.clear()}
        let area=rect(r.left(),r.top()+103.,r.width(),r.height()-103.);
        let mut selected=None;
        vertical(ui,"timing-search",area,|ui|{
            if changed{ui.scroll_to_cursor(Some(Align::TOP))}
            if !state.status.is_empty(){note(ui,&state.status,ERROR)}
            let query=state.query.trim().to_lowercase();
            let mut choices=lines.iter().enumerate().filter(|(_,(_,label))|query.is_empty()||label.to_lowercase().contains(&query)).collect::<Vec<_>>();
            choices.sort_by_key(|(_, (cue,_))|cue.start.abs_diff(at));
            if choices.is_empty(){note(ui,"No matching lines. Try a shorter phrase.",DIM);return}
            let limit=state.pages.max(1)*24;
            let mut count=0;
            for &(i,(cue,label)) in choices.iter().take(limit){
                let r=slot(ui,62.);
                let delta=(at-cue.start)as f64/1000.;
                let detail=format!("{}   ·   {delta:+.2} s",stamp(cue.start));
                if row(ui,&format!("match-line-{i}"),r,label,&detail,None,None).clicked()||enter&&count==0{selected=Some(i)}
                count+=1;
            }
            if count<choices.len(){
                let r=slot(ui,51.);
                if text_button(ui,"more-lines",r,"Show more lines",Tone::Neutral){
                    state.pages+=1;focus::request(format!("match-line-{}",choices[count].0))
                }
            }
        });
        if let Some(i)=selected{self.mark(i)}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn dialogue()->Vec<Cue>{
        (0..48).map(|i|{let start=3200+i*4500+i*i*71%3400;Cue{start,end:start+1500}}).collect()
    }
    #[test]fn tolerance_checks_the_end_and_partial_match_is_explicit(){
        let target=dialogue();
        let small=target.iter().map(|t|Cue{start:t.start+200,end:t.end+200}).collect::<Vec<_>>();
        assert!(matches!(evaluate(&target,&small,true,200),Comparison::Within));
        assert!(matches!(evaluate(&target,&small,false,100),Comparison::Fit(_)));
        let stretching=target.iter().map(|t|Cue{start:t.start+t.start/100,end:t.end+t.end/100}).collect::<Vec<_>>();
        assert!(matches!(evaluate(&target,&stretching,true,500),Comparison::Fit(_)));
        let partial=small.iter().enumerate().filter(|(i,_)|i%4!=0).map(|(_,v)|*v).collect::<Vec<_>>();
        assert!(matches!(evaluate(&target,&partial,false,100),Comparison::Uncertain));
        assert!(matches!(evaluate(&target,&partial,true,100),Comparison::Fit(_)));
    }
    #[test]fn human_time_rounds_carry(){assert_eq!(stamp(59_998),"1:00.00")}
    #[test]fn dialogue_honors_tolerance_and_partial_match_policy(){
        let target=dialogue();
        let voice=target[2..12].iter().map(|t|Cue{start:t.start+200,end:t.end+200}).collect::<Vec<_>>();
        assert!(matches!(dialogue_fit(&target,&voice,true,200),Comparison::Within));
        assert!(matches!(dialogue_fit(&target,&voice,true,100),Comparison::Fit(_)));
        assert!(matches!(dialogue_fit(&target,&voice,false,100),Comparison::Uncertain));
        assert!(matches!(dialogue_fit(&target,&[],true,0),Comparison::Uncertain));
    }
}

