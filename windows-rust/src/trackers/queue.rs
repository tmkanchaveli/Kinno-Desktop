//! Per-account review. A local change can leave this PC only after a separate
//! confirmation of the action, destination and title on this screen.
use super::*;
use kinno_windows::integrations::actions::{pending,Pending};

pub(crate) struct Review{
    provider:Provider,
    rows:Vec<Pending>,
    confirm:Option<(usize,bool)>,
    busy:Option<Ticket<Reply>>,
    notice:String,error:String,offset:usize,
}
const PAGE:usize=20;
impl Review{
    pub fn new(store:&Store,provider:Provider)->Self{
        let rows=pending(store.data().active(),provider);
        focus::request(if rows.first().is_some_and(|r|r.can_send){"queue-send"}else{"back"});
        Self{provider,rows,busy:None,notice:String::new(),error:String::new(),confirm:None,offset:0}
    }
    fn reload(&mut self,store:&Store){
        self.rows=pending(store.data().active(),self.provider);
        self.offset=self.offset.min(self.rows.len().saturating_sub(1)/PAGE*PAGE);
        self.confirm=None;
        focus::request(match self.rows.get(self.offset){
            None=>"back",Some(item) if item.can_send=>"queue-send",Some(_) if self.offset==0=>"queue-check",Some(_)=>"queue-earlier",
        })
    }
    pub fn back(&mut self)->bool{
        if self.busy.is_some(){return true}
        if let Some((i,send))=self.confirm.take(){
            focus::request(if send{"queue-send".into()}else{format!("queue-discard-{i}")});
            self.error.clear();
            return true
        }
        false
    }
    fn tick(&mut self,store:&mut Store){
        if let Some(result)=Ticket::take(&mut self.busy){
            match result.and_then(|reply|store.edit(|d|reply.apply(d.active_mut()))){
                Ok(Outcome::Sent)=>self.notice="Sent. Refresh your tracker to update its lists.".into(),
                // The row now owns the delivery warning. Preserve separate
                // local errors (for example, a receipt that failed to save).
                Ok(Outcome::Failed(_)) if store.data().active().tracking.uncertain(self.provider)=>{},
                Ok(Outcome::Failed(e))|Err(e)=>self.error=e,
                _=>self.error="No receipt yet. Check the tracker before retrying.".into(),
            }
            self.reload(store);
        }
    }
    fn decide(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,i:usize,send:bool){
        let Some(item)=self.rows.get(i)else{self.reload(store);return};
        let title=match(send,item.uncertain){
            (true,true)=>"Send this change again?",
            (true,false)=>"Send this change?",
            (false,_)=>"Discard this change?",
        };
        let r=slot(ui,51.);
        line(ui.painter(),r,title,bold(23.),FG);
        describe(ui,r,title,true);
        note(ui,&item.title,FG);
        note(ui,&item.label,FOCUS);
        if item.uncertain{
            note(ui,"This change may already be on the service. Check the account before sending again. Discard only clears the local request.",ERROR);
        }else if !send{note(ui,"Your local titles and viewing progress stay here.",DIM)}
        let r=slot(ui,62.);
        if text_button(ui,"queue-cancel",rect(r.left(),r.top()+6.,117.,48.),"Cancel",Tone::Neutral){self.back();return}
        let label=if !send{"Discard"}else if item.uncertain{"Send again"}else{"Send now"};
        if text_button(ui,"queue-confirm",rect(r.left()+128.,r.top()+6.,151.,48.),label,if send{Tone::Primary}else{Tone::Danger}){
            self.error.clear();
            if send{
                match store.edit(|d|item.send(d.active_mut(),item.uncertain)){
                    Err(e)=>{self.error=e;self.reload(store)}
                    Ok(job)=>{
                        self.confirm=None;
                        self.busy=Some(pool.submit(ui.ctx(),move|agent,alive|job.run(agent,alive)));
                        focus::request("queue-wait")
                    }
                }
            }else{
                match store.edit(|d|item.discard(d.active_mut())){
                    Err(e)=>self.error=e,
                    Ok(())=>self.notice="Removed from waiting changes.".into(),
                }
                self.reload(store)
            }
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        self.tick(store);
        let b=Bounds::get(ui);
        if head(ui,"Review changes",None){return Act::Back}
        let profile=store.data().active();
        if !profile.tracking.connected(self.provider){return Act::Back}
        let account=profile.tracking.name(self.provider).unwrap_or("Connected");
        let subject=format!("{}    ·    {}    ·    {}",self.provider.label(),account,profile.name);
        let w=b.inner().min(694.);
        let id=format!("pending-{}-{}-{}",key(self.provider),self.offset,self.confirm.is_some());
        vertical(ui,&id,rect((b.w-w)/2.-4.,79.,w+8.,b.h-86.),|ui|{
            note(ui,&subject,DIM);
            if self.busy.is_some(){
                note(ui,"Sending one change. If the reply is interrupted, check your account before trying again.",FG);
                let r=slot(ui,60.);
                if text_button(ui,"queue-wait",rect(r.left(),r.top()+4.,186.,47.),"Stop waiting",Tone::Neutral){
                    self.busy=None;
                    self.error="The result is unknown. Check your account before retrying.".into();
                    self.reload(store)
                }
                return
            }
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if !self.notice.is_empty(){note(ui,&self.notice,FOCUS)}
            if let Some((i,send))=self.confirm{self.decide(ui,store,pool,i,send);return}
            if self.rows.is_empty(){note(ui,"No waiting changes for this account.",FG);return}
            let count=self.rows.len();
            caption(ui,&format!("{count} {} waiting",if count==1{"change"}else{"changes"}));
            if self.offset>0{
                let r=slot(ui,59.);
                if text_button(ui,"queue-earlier",rect(r.left(),r.top(),161.,46.),"Earlier changes",Tone::Neutral){
                    self.offset=self.offset.saturating_sub(PAGE);focus::request(format!("queue-discard-{}",self.offset));return
                }
            }
            for (i,item) in self.rows.iter().enumerate().skip(self.offset).take(PAGE){
                let r=slot(ui,42.);
                let clock=kinno_windows::guide::clock((item.queued_ms/1000)as i64);
                let glyph=if item.playback{Icon::Play}else{Icon::Library};
                icon(ui.painter(),r.left_center()+vec2(11.,0.),17.,ACCENT,glyph);
                line(ui.painter(),rect(r.left()+29.,r.top(),r.width()-94.,r.height()),&item.title,bold(18.),FG);
                line(ui.painter(),rect(r.right()-51.,r.top(),50.,r.height()),&clock,medium(14.),DIM);
                describe(ui,r,&format!("{} at {clock}",item.title),true);
                note(ui,&item.label,FG);
                if item.uncertain{note(ui,"Delivery uncertain. Check the account first.",ERROR)}
                if !item.can_send&&i==0{note(ui,&item.reason,DIM)}
                let r=slot(ui,65.);
                let mut x=r.left();
                if item.can_send{
                    if text_button(ui,"queue-send",rect(x,r.top()+4.,143.,46.),if item.uncertain{"Review again"}else{"Review"},Tone::Primary){
                        self.notice.clear();self.error.clear();self.confirm=Some((i,true));focus::request("queue-cancel");return
                    }
                    x+=154.;
                }else if i==0{
                    if text_button(ui,"queue-check",rect(x,r.top()+4.,143.,46.),"Check again",Tone::Neutral){
                        self.notice.clear();self.error.clear();self.reload(store);return
                    }
                    x+=154.;
                }
                let discard=button(ui,&format!("queue-discard-{i}"),rect(x,r.top()+4.,116.,46.),"Discard",None,true,Tone::Quiet);
                name_field(&discard,&format!("Discard {} for {}",item.label,item.title));
                if discard.clicked(){
                    self.notice.clear();self.error.clear();self.confirm=Some((i,false));focus::request("queue-cancel");return
                }
                ui.painter().hline(r.x_range(),r.bottom(),Stroke::new(1.,LINE));
                ui.add_space(13.);
            }
            if count>self.offset+PAGE{
                let r=slot(ui,60.);
                if text_button(ui,"queue-next",rect(r.left(),r.top(),170.,46.),"More changes",Tone::Neutral){
                    self.offset+=PAGE;focus::request(format!("queue-discard-{}",self.offset))
                }
            }
        });
        Act::Idle
    }
}
