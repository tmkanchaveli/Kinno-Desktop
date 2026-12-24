//! Per-episode content warnings. Playback never waits for the guide.
use super::*;
use kinno_windows::{integrations::parental::{self,Reply,Warning},tasks::Ticket};

#[derive(Default)]
pub(crate) struct Guide{
    pub cache:parental::Cache,
    started:bool,
    job:Option<Ticket<Reply>>,
    warnings:Vec<Warning>,
    displayed:Option<Instant>,
    pub showing:bool,
}
impl Guide{
    fn clear(&mut self){
        self.job=None;self.showing=false;self.warnings.clear();self.displayed=None;
    }
    pub fn facts(&self)->serde_json::Value{
        serde_json::json!({"requested":self.started,"pending":self.job.is_some(),"visible":self.showing,
            "warnings":self.warnings.iter().map(|w|(w.category.label(),w.severity.label())).collect::<Vec<_>>()})
    }
    pub fn available(&self)->bool{!self.warnings.is_empty()}
    pub fn repeat(&mut self){self.displayed=None}
}
impl Player{
    pub(super) fn guide_tick(&mut self,ctx:&Context,d:&Data){
        self.guide.showing=false;
        let viewer=d.active();
        let source=&self.sources[self.index];
        if !Pref::Guide.on(d)||self.slot!=viewer.slot||self.error.is_some()||self.ended||
            viewer.needs_pin()||source.server.is_some()||!source.uri.starts_with("http://")&&!source.uri.starts_with("https://"){
            self.guide.clear();return
        }
        if !self.guide.started&&self.opened&&self.snap.playing&&!self.snap.buffering{
            self.guide.started=true;
            if let Some(job)=self.guide.cache.job(viewer,&self.title,self.episode()){
                self.guide.job=Some(self.pool.submit(ctx,move|client,alive|job.run(client,alive)))
            }
        }
        if let Some(Ok(reply))=Ticket::take(&mut self.guide.job)
            &&let Some(rows)=reply.warnings(viewer,&self.title,self.episode()){
            self.guide.warnings=rows.to_vec();
        }
    }
    pub(super) fn guide_card(&mut self,ui:&Ui,b:Bounds,d:&Data){
        if !self.guide.available()||self.menu.is_some()||self.pip.is_some()||self.snap.buffering||
            self.warning.is_some()||self.error.is_some()||self.ended{return}
        let small=b.w<560.||b.h<470.;
        let width=if small{227.}else{266.};
        let row=if small{20.}else{24.};
        let height=if small{42.}else{49.}+row*self.guide.warnings.len()as f32;
        let x=if small{14.}else{30.};
        let anchor=if Pref::BadgePlayer.on(d){101.}else{72.};
        // Avoid covering a short window's transport or its opening subtitles.
        let safe=if self.hidden{b.h*0.72}else{(b.h-110.).min(b.h*0.69)};
        let y=if self.hidden&&anchor+height>safe{20.}else{anchor};
        if y+height>safe{return}
        let start=*self.guide.displayed.get_or_insert_with(Instant::now);
        let elapsed=start.elapsed().as_secs_f32();
        if elapsed>=5.{return}
        self.guide.showing=true;
        let mut p=ui.painter().clone();
        if !Pref::Motion.on(d)&&p.ctx().style().animation_time>0.{
            p.multiply_opacity(((5.-elapsed)*5.).clamp(0.,1.));
        }
        let r=rect(x,y,width,height);
        p.rect_filled(r,12,Color32::from_rgba_unmultiplied(11,15,22,241));
        p.rect_stroke(r,12,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
        let head=rect(x+14.,y+6.,width-28.,row+4.);
        line(&p,head,"Content guide",bold(if small{15.}else{17.}),FG);
        describe(ui,head,"Content guide",true);
        for (i,warning) in self.guide.warnings.iter().enumerate(){
            let r=rect(x+14.,head.bottom()+3.+i as f32*row,width-28.,row);
            let category=warning.category.label();let level=warning.severity.label();
            let font=medium(if small{13.}else{14.});
            let color=match warning.severity{
                parental::Severity::Severe=>ERROR,parental::Severity::Moderate=>FOCUS,parental::Severity::Mild=>DIM,
            };
            line(&p,r,category,font.clone(),FG);
            p.text(r.right_center(),Align2::RIGHT_CENTER,level,font,color);
            describe(ui,r,&format!("{category}, {level}"),false);
        }
    }
}