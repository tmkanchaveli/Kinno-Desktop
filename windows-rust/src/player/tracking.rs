//! A playback permission belongs to one profile, service and account. Stage
//! only measured playback events, independently for each opted-in destination.
use super::*;
use kinno_windows::integrations::{Phase,actions::{self,Playback}};

#[derive(Default)]
pub(super) struct Recorder {
    grants:Vec<Playback>,
    last:Option<Phase>,
    departed:Option<f64>,
}
impl Recorder {
    pub(super) fn new(p:&Profile,t:&Title)->Self {
        if !matches!(t.kind.as_str(),"movie"|"series"|"show"|"anime"){return Self::default()}
        Self{grants:actions::playbacks(p),..Self::default()}
    }
    // A drag can commit several positions before another frame is presented.
    // Preserve only the last genuinely played point. A paused seek is silent.
    pub(super) fn leaving(&mut self,from:f64,to:f64) {
        if self.last==Some(Phase::Start)&&(from-to).abs()>1.5&&self.grants.iter().any(Playback::restart_on_seek){
            self.departed.get_or_insert(from);
        }
    }
}
impl Player {
    fn stage(&mut self,store:&mut Store,phase:Phase){
        let restart=(phase==Phase::Start).then_some(self.recorder.departed).flatten();
        if self.recorder.grants.is_empty()||self.recorder.last==Some(phase)&&restart.is_none()
            ||self.recorder.last.is_none()&&phase!=Phase::Start{return}
        let Some(duration)=self.last_duration.filter(|d|d.is_finite()&&*d>0.)else{return};
        if !self.intent.start.is_finite()||store.data().active_slot!=self.slot{return}
        let measured=|time:f64|Progress{
            position_ms:(time.clamp(0.,duration)*1000.).round()as u64,
            duration_ms:(duration*1000.).round()as u64,
            ..Default::default()
        };
        let current=measured(self.intent.start);
        let mut failed=Vec::new();
        let result=store.edit(|d|{
            for grant in &self.recorder.grants{
                let push=|phase,progress:&Progress,p:&mut Profile|
                    grant.queue(p,&self.title,Some(self.episode()),phase,progress);
                if let Some(from)=restart{
                    if !grant.restart_on_seek()||(from-self.intent.start).abs()<=1.5{continue}
                    if let Err(e)=push(Phase::Stop,&measured(from),d.active_mut()){
                        failed.push((grant.provider,e));continue
                    }
                }
                if let Err(e)=push(phase,&current,d.active_mut()){
                    failed.push((grant.provider,e))
                }
            }
            Ok(())
        });
        if let Err(e)=result{
            // A failed transaction staged nothing. Do not retry each frame.
            self.recorder.grants.clear();
            self.warning=Some(format!("Tracker update skipped. {e}"));
            return
        }
        if let Some((provider,reason))=failed.first(){
            self.recorder.grants.retain(|g|!failed.iter().any(|(p,_)|*p==g.provider));
            self.warning=Some(format!("{} update skipped. {reason}",provider.label()));
        }
        self.recorder.last=Some(phase);
        self.recorder.departed=None;
    }
    pub fn finish_tracking(&mut self,store:&mut Store){
        if self.recorder.last.is_none()||self.recorder.last==Some(Phase::Stop){return}
        self.stage(store,if self.error.is_some()||self.recovery.pending(){Phase::Pause}else{Phase::Stop})
    }
    pub(super) fn observe_tracking(&mut self,store:&mut Store){
        if self.recorder.grants.is_empty()||!self.snap.loaded||self.snap.eof||
            self.snap.seeking||self.snap.buffering||self.defer_seek.is_some()||
            self.session.as_ref().is_none_or(|s|s.frame_count()==0){return}
        if self.snap.paused&&self.intent.paused{
            self.stage(store,Phase::Pause)
        }else if self.snap.playing&&!self.snap.paused&&!self.intent.paused{
            self.stage(store,Phase::Start)
        }
    }
}
