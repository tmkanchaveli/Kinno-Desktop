use super::*;
use kinno_windows::{party::{self as wire,Media,Operation,Playback,Preview,Room,Snapshot as Joined,Correction},service::Account,tasks::Ticket};
use serde_json::json;
use std::collections::BTreeMap;
#[derive(PartialEq,Default)]
enum View{#[default]People,Chat,Confirm,Remove(String),Share,Preview}
#[derive(Default)]
pub(super) struct Party{
    pub room:Option<Room>,view:View,code:String,draft:String,error:Option<String>,
    joining:Option<Ticket<Joined>>,checking:Option<Ticket<Preview>>,preview:Option<Preview>,sent:u64,
    sync_at:Option<Instant>,nudging:bool,observed:u64,created:bool,
    pub exit:bool,pub account:bool,pub close_app:bool,
}
impl Party{
    pub fn metrics(&self)->serde_json::Value{
        let r=self.room.as_ref();
        json!({"joined":r.is_some(),"host":r.is_some_and(Room::host),"live":r.is_some_and(|v|v.connected),
            "host_only":r.is_some_and(|v|v.info.host_only),"behind":r.is_some_and(|v|v.behind),"chat":self.view==View::Chat,
            "unread":r.map_or(0,|v|v.unread),"messages":r.map_or(0,|v|v.messages.len()),"failed":r.is_some_and(|v|v.failed.is_some()),
            "members":r.map_or(0,|v|v.members.len()),"corrections":self.observed,"reconnects":r.map_or(0,|v|v.reconnects),
            "seq":r.and_then(|v|v.info.playback.as_ref()).map(|p|p.seq),"pending":self.joining.is_some()||self.checking.is_some(),
            "error":self.error.is_some()||r.is_some_and(|v|v.error.is_some()),"confirm":matches!(self.view,View::Confirm|View::Remove(_))})
    }
    pub fn active(&self)->bool{self.room.is_some()||self.joining.is_some()}
    pub fn back(&mut self)->bool{
        self.checking=None;self.preview=None;self.error=None;
        if self.joining.is_some(){return true}
        match &self.view{
            View::People=>return false,
            View::Chat=>focus::request("show-chat"),
            View::Preview=>focus::request("party-code"),
            View::Confirm=>{self.exit=false;self.close_app=false;focus::request("party-leave")}
            _=>focus::request("close-menu")
        }
        self.view=View::People;true
    }
}
impl Player{
    pub(super)fn party_blocked(&mut self)->bool{
        if let Some(r)=&self.party.room{
            if !r.connected{self.warning=Some("Reconnect to control the party.".into());return true}
            if !r.controls()&&!r.behind{self.warning=Some("Only the host can control playback.".into());return true}
        }
        false
    }
    pub(super)fn party_publish(&mut self){
        if let Some(r)=&mut self.party.room&&r.controls()&&!r.behind{
            r.publish(self.intent.paused,(self.intent.start*1000.)as i64,self.intent.speed,false);
            self.party.sync_at=Some(Instant::now()+Duration::from_millis(600))
        }
    }
    pub(super)fn party_seek(&mut self,requested:f64)->Option<f64>{
        let Some(room)=&mut self.party.room else{return Some(requested)};
        if !room.connected{return None}
        if room.controls(){return Some(requested)}
        let state=room.info.playback.as_ref()?;
        let center=state.expected(room.time(),0);
        match wire::own_seek((requested*1000.)as i64,center,room.behind){
            wire::Jump::Behind=>{room.behind=true;self.warning=Some("Watching behind the party. Open Party to catch up.".into());Some(requested)}
            wire::Jump::Block=>{self.warning=Some("The host controls this party.".into());None}
            wire::Jump::CatchUp=>{room.behind=false;self.warning=None;Some(center as f64/1000.)}
        }
    }
    fn party_media(&self)->Media{Media::of(&self.title,self.episode())}
    fn party_start(&mut self,ctx:&Context,d:&Data,a:&Account,join:bool){
        if self.party.active(){return}
        let code=join.then(||wire::code(&self.party.code));
        let media=self.party_media();let party=&mut self.party;
        let (a,name,slot)=(a.clone(),d.active().name.clone(),d.active().identity.remote_index.unwrap_or(d.active_slot));
        party.sent=now();party.created=!join;party.error=None;
        let state=Playback{seq:0,paused:self.intent.paused,position_ms:(self.intent.start*1000.)as i64,rate:self.intent.speed,at:party.sent as i64,media_key:Some(media.key()),..Default::default()};
        party.joining=Some(self.pool.submit(ctx,move|agent,_|wire::start(agent,&a,&name,slot,code.as_deref(),&media,&state)));
        party.preview=None;party.view=View::People;
    }
    pub(super)fn party_tick(&mut self,ctx:&Context,d:&Data){
        let Some(account)=d.active().account.as_ref()else{return};
        if let Some(result)=Ticket::take(&mut self.party.checking){
            match result{
                Ok(preview)=>{self.party.preview=Some(preview);self.party.view=View::Preview;focus::request("accept-party")}
                Err(e)=>{self.party.error=Some(e);focus::request("party-code")}
            }
        }
        if let Some(result)=Ticket::take(&mut self.party.joining){
            match result.and_then(|s|Room::new(ctx,self.pool.clone(),account.clone(),s,self.party.sent)){
                Ok(room)=>{
                    self.party.room=Some(room);self.party.observed=0;self.party.sync_at=None;
                    self.party.view=if self.party.exit{View::Confirm}else{View::People};
                    self.party.code.clear();focus::request("show-chat")
                }
                Err(e)=>{self.party.error=Some(e);self.party.exit=false;self.party.close_app=false;focus::request("party-code")}
            }
        }
        if self.party.room.is_none(){return}
        let media=self.party_media();
        let party=&mut self.party;
        let r=party.room.as_mut().unwrap();
        let live=r.connected;
        r.update_account(account);r.tick();
        if !live&&r.connected&&self.menu==Some(Menu::Party)&&party.view==View::Chat{focus::request("chat-input")}
        if r.closed{
            let exit=party.exit;let close_app=party.close_app;
            self.warning=Some(r.notice.take().or_else(||r.error.take()).unwrap_or_else(||"You left the party.".into()));
            *party=Party{exit,close_app,..Default::default()};
            if self.menu==Some(Menu::Party){self.menu=None;focus::request("party")}
            if self.intent.speed!=self.snap.speed&&let Some(s)=&self.session{s.property("speed",self.intent.speed)}
            self.wake();return
        }
        if !r.connected{return}
        if !media.matches(&r.info.media){r.status("browsing",None);return}
        if party.created{
            party.created=false;
            r.publish(self.intent.paused,(self.intent.start*1000.)as i64,self.intent.speed,false)
        }
        if !self.opened||self.ended||self.error.is_some(){r.status("loading",None);return}
        if self.snap.buffering{r.status("buffering",None);return}
        if self.defer_seek.is_some()||self.seek.active()||self.snap.seeking{return}
        let Some(play)=r.info.playback.clone()else{r.status("ready",None);return};
        let target=play.expected(r.time(),(self.snap.duration.unwrap_or(0.)*1000.)as i64);
        let local=(self.snap.position*1000.)as i64;
        if r.behind{
            if self.snap.paused||target-local>2000{r.status("behind",Some(target-local));return}
            r.behind=false;self.warning=None
        }
        r.status("ready",None);
        let Some(s)=&self.session else{return};
        let issued=party.observed!=r.received;
        if !issued&&party.sync_at.is_some_and(|next|Instant::now()<next){return}
        party.observed=r.received;party.sync_at=Some(Instant::now()+Duration::from_millis(400));
        if play.member_id.as_ref()==Some(&r.me)&&!issued&&!play.waiting{return}
        if self.intent.paused!=play.paused{
            self.intent.paused=play.paused;s.pause(play.paused);
            self.last_motion=Instant::now();
        }
        self.intent.speed=play.rate;
        let rate=match play.correction(local,target,party.nudging){
            Correction::Ok=>play.rate,
            Correction::Rate(speed)=>speed.clamp(0.25,4.),
            Correction::Seek(ms)=>{
                if self.snap.seekable{
                    self.intent.start=ms as f64/1000.;self.defer_seek=Some((self.intent.start,Instant::now()));
                    s.seek(self.intent.start);self.last_motion=Instant::now();
                }
                play.rate
            }
        };
        if (rate-self.snap.speed).abs()>0.001{s.property("speed",rate)}
        party.nudging=rate!=play.rate;
    }
    pub fn confirm_party_exit(&mut self,app:bool){
        self.party.view=View::Confirm;self.party.exit=true;self.party.close_app=app;
        self.menu=Some(Menu::Party);self.wake();focus::request("keep-party");
    }
    pub fn guard_close(&mut self,ctx:&Context,store:&mut Store){
        if !ctx.input(|i|i.viewport().close_requested()){return}
        if self.party.active(){
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);self.confirm_party_exit(true)
        }else if let Err(e)=self.save(store,false){
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.failed_save(e);
        }
    }
    pub(super) fn party_ui(&mut self,ui:&mut Ui,r:Rect,d:&Data){
        let ctx=ui.ctx().clone();
        let title=if self.party.view==View::Chat{"Party chat"}else{"Watch Party"};
        let x=r.left();let y=r.top();let w=r.width();
        line(ui.painter(),rect(x+18.,y+8.,w-81.,44.),title,bold(21.),FG);
        if click(ui,"close-menu",rect(r.right()-52.,y+8.,44.,44.),"Close",Icon::Close,false,Tone::Quiet){self.dismiss();return}
        let area=rect(x+8.,y+59.,w-16.,r.height()-70.);
        if self.party.view==View::Chat&&self.party.room.is_some(){self.party.chat(ui,area);return}
        let mut start=None;let media=self.party_media();
        let id=match self.party.view{View::Confirm=>"leave",View::Share=>"share",View::Remove(_)=>"remove",View::Preview=>"preview",_=>if self.party.room.is_some(){"people"}else{"setup"}};
        vertical(ui,&format!("party-{id}"),area,|ui|{
            let Some(a)=&d.active().account else{
                note(ui,"Connect your Kinno account to start or join a party. This video will be saved at your current position.",FG);
                let r=slot(ui,57.);
                if text_button(ui,"connect-party",r,"Connect account",Tone::Primary){self.party.account=true}
                return
            };
            if let Some(e)=&self.party.error{note(ui,e,ERROR)}
            if self.party.joining.is_some(){note(ui,"Opening the party…",DIM);return}
            if self.party.checking.is_some(){note(ui,"Checking the code…",DIM);return}
            if self.party.view==View::Preview&&let Some(preview)=&self.party.preview{
                let host=preview.host.as_ref().map_or("Host",|m|&m.display_name);
                caption(ui,&format!("Hosted by {host}"));
                if let Some(t)=&preview.media{note(ui,&format!("{}   ·   {} watching",t.title,preview.members),FG)}
                if preview.max_members>0&&preview.members>=preview.max_members{note(ui,"This party is full.",DIM)}
                else if !preview.media.as_ref().is_some_and(|t|t.matches(&media)){note(ui,"This party is watching another title or episode. Open that video to join.",DIM)}
                else{
                    let r=slot(ui,55.);
                    if text_button(ui,"accept-party",r,"Join and sync",Tone::Primary){start=Some(true)}
                }
                let r=slot(ui,54.);
                if text_button(ui,"cancel-join",r,"Cancel",Tone::Quiet){self.party.back();}
                return
            }
            if self.party.room.is_some(){
                let source=&self.sources[self.index];
                if self.party.members(ui,source)&&let Some(room)=self.party.room.as_mut(){
                    room.behind=false;self.party.sync_at=None;self.warning=None;self.dismiss()
                }
                return
            }
            let r=slot(ui,57.);
            if click(ui,"create-party",r,"Start a party",Icon::Party,true,Tone::Primary){start=Some(false)}
            note(ui,"Share the code with people you trust. Everyone uses their own source by default.",DIM);
            caption(ui,"Join with a code");
            let r=slot(ui,54.);
            let edit=edit_line(ui,"party-code",rect(r.left(),r.top(),r.width()-109.,46.),&mut self.party.code,"6 characters",false,false);
            if edit.changed(){self.party.code=wire::code(&self.party.code).chars().take(6).collect();self.party.error=None}
            if text_button(ui,"preview-party",rect(r.right()-100.,r.top(),100.,46.),"Check",Tone::Neutral)||edit.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter)){
                let code=wire::code(&self.party.code);
                if code.len()!=6{self.party.error=Some("Enter all six characters.".into());focus::request("party-code")}
                else{
                    let a=a.clone();self.party.error=None;
                    self.party.checking=Some(self.pool.submit(&ctx,move|agent,_|wire::preview(agent,&a,&code)))
                }
            }
        });
        if let Some(join)=start&&let Some(a)=&d.active().account{self.party_start(&ctx,d,a,join)}
    }
}
impl Party{
    fn members(&mut self,ui:&mut Ui,source:&Source)->bool{
        let Some(r)=self.room.as_mut()else{return false};
        if matches!(self.view,View::Confirm){
            let host=r.host();
            caption(ui,if host{"End or leave?"}else{"Leave this party?"});
            note(ui,if host{"Leaving keeps the party open for others. Ending stops the party for everyone."}else{"You can keep watching on your own."},DIM);
            if let Some(e)=&r.error{note(ui,e,ERROR)}
            if r.busy(Operation::End)||r.busy(Operation::Leave){note(ui,"Waiting for confirmation…",DIM);return false}
            let a=slot(ui,52.);
            if text_button(ui,"keep-party",a,"Keep watching together",Tone::Neutral){self.back();return false}
            let a=slot(ui,52.);
            if text_button(ui,"confirm-leave",a,"Leave party",Tone::Quiet){r.request(Operation::Leave,json!({}))}
            if host{
                let a=slot(ui,52.);
                if text_button(ui,"confirm-end",a,"End for everyone",Tone::Quiet){r.request(Operation::End,json!({}))}
            }
            return false
        }
        if let View::Remove(id)=&self.view{
            if let Some(m)=r.members.iter().find(|m|m.id==*id){
                note(ui,&format!("Remove {} from this party?",m.display_name),FG);
                let a=slot(ui,53.);
                if text_button(ui,"keep-person",a,"Keep in party",Tone::Neutral){self.view=View::People;return false}
                let a=slot(ui,53.);
                if text_button(ui,"confirm-remove",a,"Remove",Tone::Quiet){r.request(Operation::Remove,json!({"p_member_id":id}));self.view=View::People}
            }else{self.view=View::People}
            return false
        }
        if self.view==View::Share{
            note(ui,"Sharing lets other members use this source URL and its request headers. These may include private access details. Only share with people you trust.",FG);
            let a=slot(ui,54.);
            if text_button(ui,"cancel-sharing",a,"Keep private",Tone::Neutral){self.view=View::People}
            let a=slot(ui,54.);
            if text_button(ui,"confirm-sharing",a,"Share with this party",Tone::Quiet)&&source.server.is_none()&&wire::shareable(&source.uri){
                let headers: BTreeMap<_,_>=source.headers.iter().cloned().collect();
                r.set_sharing(Some(json!({"media_key":r.info.media.key(),"url":source.uri,"name":source.name,"headers":headers,"filename":source.filename,"binge_group":source.group})));
                self.view=View::People
            }
            return false
        }
        let top=slot(ui,52.);
        line(ui.painter(),rect(top.left()+5.,top.top(),top.width()-128.,48.),&wire::formatted(&r.info.code),bold(22.),FG);
        let label=if r.unread>0{format!("Chat ({})",r.unread)}else{"Chat".into()};
        if text_button(ui,"show-chat",rect(top.right()-122.,top.top(),122.,45.),&label,Tone::Neutral){self.view=View::Chat;r.unread=0;focus::request("chat-input")}
        if !r.connected{
            note(ui,r.error.as_deref().unwrap_or("Connecting to the party…"),DIM);
            if r.reconnects>0{
                let a=slot(ui,53.);if text_button(ui,"reconnect",a,"Reconnect now",Tone::Neutral){r.reconnect()}
            }
        }else{
            if let Some(e)=&r.error{note(ui,e,ERROR)}
            if r.behind{
                let a=slot(ui,54.);
                if text_button(ui,"catch-up",a,"Catch up to the party",Tone::Primary){return true}
            }
            if r.info.playback.as_ref().is_some_and(|p|p.waiting){note(ui,"Waiting for another viewer to buffer…",DIM)}
            if r.host(){
                let a=slot(ui,66.);
                if row(ui,"restrict",a,"Host controls only",if r.info.host_only{"On · Guests can rewind locally"}else{"Off · Everyone can control playback"},None,Some(r.info.host_only)).clicked(){r.request(Operation::Restrict,json!({"p_host_only":!r.info.host_only}))}
            }else if !r.controls(){note(ui,"Only the host controls the party. You can rewind on your own.",DIM)}
            let ids=r.members.clone();
            for(i,m) in ids.iter().enumerate(){
                let host=r.info.host_member_id.as_ref()==Some(&m.id);let me=m.id==r.me;let remove=r.host()&&!me;
                let role=if host{"Host"}else{"Guest"};
                let state=if me{"You"}else{r.presence.get(&m.id).map_or("Connected",|p|match p.status.as_str(){
                    "behind"=>"Watching behind","buffering"=>"Buffering","loading"=>"Loading","browsing"=>"Browsing",_=>"Ready"})};
                let a=slot(ui,59.);
                let p=ui.painter();
                line(p,rect(a.left()+6.,a.top()+3.,a.width()-if remove{66.}else{14.},26.),&m.display_name,medium(16.),FG);
                line(p,rect(a.left()+6.,a.top()+30.,a.width()-65.,22.),&format!("{role}   ·   {state}"),body(14.),DIM);
                if remove&&click(ui,&format!("remove-member-{i}"),rect(a.right()-46.,a.top()+6.,44.,44.),"Remove member",Icon::Close,false,Tone::Quiet){
                    self.view=View::Remove(m.id.clone());focus::request("keep-person")
                }
            }
            if r.host()&&source.server.is_none()&&wire::shareable(&source.uri){
                let a=slot(ui,58.);
                if row(ui,"share-source",a,"Share this source","",None,Some(r.sharing)).clicked(){
                    if r.sharing{r.set_sharing(None)}else{self.view=View::Share;focus::request("cancel-sharing")}
                }
            }
        }
        let a=slot(ui,52.);
        if text_button(ui,"party-leave",a,if r.host(){"End or leave…"}else{"Leave party…"},Tone::Quiet){self.view=View::Confirm;focus::request("keep-party")}
        false
    }
    fn chat(&mut self,ui:&mut Ui,area:Rect){
        let Some(r)=self.room.as_mut()else{return};
        r.unread=0;
        let footer=if r.failed.is_some(){117.}else{61.};
        let history=rect(area.left()+6.,area.top(),area.width()-12.,(area.height()-footer).max(12.));
        let mut child=ui.new_child(UiBuilder::new().id_salt("chat-scroll").max_rect(history));
        child.set_clip_rect(history.intersect(ui.clip_rect()));
        let out=ScrollArea::vertical().id_salt("thread").stick_to_bottom(true).max_height(history.height()).min_scrolled_height(1.).auto_shrink([false,false]).show(&mut child,|ui|{
            ui.set_width((history.width()-12.).max(1.));
            if r.messages.is_empty(){note(ui,"Messages stay in this party.",DIM)}
            for m in &r.messages{
                let a=slot(ui,24.);
                describe(ui,a,if m.mine{"You"}else{&m.name},false);
                line(ui.painter(),a,if m.mine{"You"}else{&m.name},medium(14.),if m.mine{FOCUS}else{DIM});
                note(ui,&m.body,FG)
            }
            if r.busy(Operation::Send){note(ui,"Sending…",DIM)}
        });
        scroll_access(&child,out,1);
        if let Some((body,client))=r.failed.clone(){
            let y=area.bottom()-112.;
            line(ui.painter(),rect(history.left(),y,history.width()-118.,44.),"Message failed",medium(15.),ERROR);
            if text_button(ui,"retry-chat",rect(history.right()-105.,y,105.,44.),"Retry",Tone::Neutral){r.send(body,client);focus::request("chat-input")}
        }
        let y=area.bottom()-52.;
        if !r.connected{line(ui.painter(),rect(history.left(),y,history.width(),44.),"Reconnecting…",medium(15.),DIM);return}
        let input=edit_line(ui,"chat-input",rect(history.left(),y,(history.width()-86.).max(100.),46.),&mut self.draft,"Message",false,false);
        if self.draft.chars().count()>500{self.draft=self.draft.chars().take(500).collect()}
        let enter=(input.has_focus()||input.lost_focus())&&ui.input(|i|i.key_pressed(Key::Enter));
        if !r.busy(Operation::Send)&&r.failed.is_none()&&!self.draft.trim().is_empty(){
            if text_button(ui,"send-chat",rect(history.right()-78.,y,78.,46.),"Send",Tone::Primary)||enter{
                if let Ok(nonce)=kinno_windows::instance::nonce(){
                    let client=nonce.chars().filter(char::is_ascii_alphanumeric).take(20).collect();
                    r.send(self.draft.trim().to_owned(),client);self.draft.clear()
                }
                focus::request("chat-input")
            }
        }else{line(ui.painter(),rect(history.right()-68.,y,68.,46.),"Send",medium(15.),DIM)}
    }
}

impl Player{
    pub fn offer_invitation(&mut self,code:String){
        if !self.party.active(){
            self.party.code=code;
            self.open_menu(Menu::Party)
        }
    }
}
