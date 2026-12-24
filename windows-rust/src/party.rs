//! Watch Party wire types and time model. A room has one playback identity
//! independent of source, language, local cache and provider order.
use crate::{model::{Title,Episode,now},service::Account,storage::Result,tasks::{Pool,Ticket},websocket::Channel};
use serde::{Serialize,Deserialize};
use serde_json::{Value as V,json};
use std::{collections::{BTreeMap,BTreeSet,VecDeque},time::{Duration,Instant}};
use eframe::egui::Context;
pub fn code(raw:&str)->String{
    raw.to_ascii_uppercase().chars().filter(|c|"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(*c)).collect()
}
pub fn formatted(raw:&str)->String{
    let c=code(raw);if c.len()==6{format!("{} {}",&c[..3],&c[3..])}else{c}
}
#[derive(Clone,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Media{
    #[serde(rename="type")]pub kind:String,pub meta_id:String,pub meta_type:String,pub video_id:Option<String>,
    pub season:Option<u32>,pub episode:Option<u32>,pub title:String,pub episode_title:Option<String>,
}
impl Media{
    pub fn of(t:&Title,ep:&Episode)->Self{
        let series=ep.number>0;
        let mut id=t.id.clone();
        let mut video=ep.id.clone();
        if id.starts_with("srv1:")||video.starts_with("srv1:"){
            if let Some(imdb)=t.server.as_ref().and_then(crate::servers::Item::imdb){
                id=imdb.into();
                video=if series{format!("{id}:{}:{}",ep.season,ep.number)}else{id.clone()};
            }else{
                // A server connection id and native item ids belong to this PC.
                use sha2::{Digest,Sha256};
                id=format!("private-{:x}",Sha256::digest(format!("{}\0{}\0{}",t.kind,t.name,t.year)));
                video=if series{format!("{id}:{}:{}",ep.season,ep.number)}else{id.clone()};
            }
        }
        Self{kind:t.kind.clone(),meta_id:id,meta_type:t.kind.clone(),title:t.name.clone(),
            video_id:Some(video),season:series.then_some(ep.season),episode:series.then_some(ep.number),episode_title:series.then(||ep.title.clone())}
    }
    pub fn key(&self)->String{
        let num=|n:Option<u32>|n.map(|v|v.to_string()).unwrap_or_default();
        format!("{}|{}|{}|{}",self.meta_type.to_lowercase(),self.meta_id,num(self.season),num(self.episode))
    }
    pub fn matches(&self,other:&Self)->bool{
        self.key()==other.key()&&(self.video_id.is_none()||other.video_id.is_none()||self.video_id==other.video_id)
    }
}
#[derive(Clone,Default,Serialize,Deserialize,PartialEq)]
#[serde(default)]
pub struct Playback{
    pub seq:u64,pub member_id:Option<String>,pub paused:bool,pub position_ms:i64,
    #[serde(default="one")]pub rate:f64,pub at:i64,pub media_key:Option<String>,pub waiting:bool
}
fn one()->f64{1.}
#[derive(Clone,Copy,PartialEq,Debug)]
pub enum Correction{Ok,Seek(i64),Rate(f64)}
#[derive(Clone,Copy,PartialEq,Debug)]
pub enum Jump{Behind,CatchUp,Block}
pub fn own_seek(target:i64,room:i64,behind:bool)->Jump{
    if target<room.saturating_sub(2000){Jump::Behind}else if behind{Jump::CatchUp}else{Jump::Block}
}
pub fn reported_gap(ms:i64)->i64{(ms.max(0).saturating_add(2500)/5000*5000).max(5000)}
impl Playback{
    pub fn expected(&self,at:i64,duration:i64)->i64{
        let elapsed=if self.paused{0}else{at.saturating_sub(self.at).max(0)};
        let target=self.position_ms.saturating_add((elapsed as f64*self.rate)as i64).max(0);
        if duration>0{target.min(duration)}else{target}
    }
    pub fn newer(&self,current:Option<&Self>)->bool{
        current.is_none_or(|old|(self.seq,self.member_id.as_deref().unwrap_or(""))>(old.seq,old.member_id.as_deref().unwrap_or("")))
    }
    pub fn correction(&self,position:i64,expected:i64,nudging:bool)->Correction{
        let d=position.saturating_sub(expected);
        if d.unsigned_abs()>if self.paused{500}else{1500}{Correction::Seek(expected)}
        else if !self.paused&&d.unsigned_abs()>if nudging{80}else{250}{Correction::Rate(self.rate*if d>0{0.95}else{1.05})}
        else{Correction::Ok}
    }
    pub fn action(&self,previous:Option<&Self>)->Option<&'static str>{
        let old=previous?;
        if self.waiting||old.waiting||self.media_key!=old.media_key{return None}
        if self.paused!=old.paused{return Some(if self.paused{"paused"}else{"resumed"})}
        if (self.rate-old.rate).abs()>0.01{return Some("changed speed")}
        if self.position_ms.abs_diff(old.expected(self.at,0))>2000{return Some("jumped ahead or back")}
        None
    }
}
#[derive(Default)]
pub struct Clock{best:Option<(u64,i64)>}
impl Clock{
    pub fn sample(&mut self,sent:u64,received:u64,server:i64){
        let rtt=received.saturating_sub(sent);
        if sent<=received&&self.best.is_none_or(|v|rtt<v.0){self.best=Some((rtt,server.saturating_sub(sent.saturating_add(rtt/2)as i64)))}
    }
    pub fn time(&self,local:u64)->i64{(local as i64).saturating_add(self.best.map_or(0,|v|v.1))}
}
#[derive(Clone,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Member{pub id:String,pub display_name:String}
#[derive(Clone,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Info{pub id:String,pub code:String,pub host_member_id:Option<String>,pub host_only:bool,pub media:Media,pub playback:Option<Playback>,pub max_members:usize}
#[derive(Clone,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Snapshot{pub party:Option<Info>,pub members:Vec<Member>,pub member_id:Option<String>,pub server_time_ms:Option<i64>}
#[derive(Clone,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Preview{pub media:Option<Media>,pub host:Option<Member>,pub members:usize,pub max_members:usize}
#[derive(Clone,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Presence{pub member_id:String,pub status:String,pub media_key:Option<String>,pub behind_ms:Option<i64>}
#[derive(Clone,Default,Serialize,Deserialize)]
#[serde(default)]
pub struct Message{pub id:u64,pub member_id:String,pub name:String,pub body:String,pub client_id:Option<String>,pub sent_at:u64,pub mine:bool}
pub fn coordinator(host:Option<&str>,host_only:bool,me:&str,members:&[Member],presence:&BTreeMap<String,Presence>)->Option<String>{
    let online=|id:&str|me==id||presence.contains_key(id);
    if host_only||host.is_some_and(online){return host.map(str::to_string)}
    Some(members.iter().find(|m|online(&m.id)).map_or(me,|m|&m.id).to_string())
}
pub fn waiting(presence:&BTreeMap<String,Presence>,media:&str,ignored:&BTreeSet<String>)->Vec<String>{
    presence.values().filter(|p|p.media_key.as_deref()==Some(media)&&matches!(p.status.as_str(),"loading"|"buffering")&&!ignored.contains(&p.member_id)).map(|p|p.member_id.clone()).collect()
}
fn problem(code:&str)->String{
    match code{
        "party_not_found"=>"Check the six-character code and try again.",
        "party_full"=>"This party is full.",
        "removed"|"not_member"=>"You are no longer a member of this party.",
        "party_ended"=>"The host ended this party.",
        "rate_limited"=>"Too many requests. Try again in a moment.",
        "unavailable"=>"Watch Party is unavailable on this server.",
        _=>"The party request could not be completed."
    }.into()
}
pub fn call(agent:&ureq::Agent,a:&Account,method:&str,params:V)->Result<V>{
    let reply=a.rpc(agent,&format!("watch_party_{method}"),params)?;
    if let Some(code)=reply["error"].as_str(){return Err(problem(code))}
    Ok(reply)
}
fn decode<T:serde::de::DeserializeOwned>(v:V)->Result<T>{
    serde_json::from_value(v).map_err(|_|"This party reply is incomplete.".into())
}
pub fn start(agent:&ureq::Agent,a:&Account,name:&str,slot:u8,join:Option<&str>,media:&Media,state:&Playback)->Result<Snapshot>{
    let mut payload=json!({"p_device_id":a.device,"p_display_name":name,"p_avatar_color":null,"p_avatar_url":null,"p_profile_index":slot});
    let method=if let Some(c)=join{
        payload["p_code"]=json!(c);"join"
    }else{
        payload["p_media"]=json!(media);payload["p_playback"]=json!(state);"create"
    };
    decode(call(agent,a,method,payload)?)
}
pub fn preview(agent:&ureq::Agent,a:&Account,code:&str)->Result<Preview>{
    decode(call(agent,a,"preview",json!({"p_code":code}))?)
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Operation{Update,Heartbeat,Restrict,Remove,Leave,End,Send,History}
impl Operation{
    fn method(self)->&'static str{
        use Operation::*;
        match self{Update=>"update",Heartbeat=>"heartbeat",Restrict=>"set_host_only",Remove=>"remove_member",Leave=>"leave",End=>"end",Send=>"send_message",History=>"list_messages"}
    }
}
struct Pending{kind:Operation,sent:u64,reply:Option<Ticket<V>>}
pub struct Room{
    pub me:String,pub info:Info,pub members:Vec<Member>,pub presence:BTreeMap<String,Presence>,
    pub connected:bool,pub messages:VecDeque<Message>,pub unread:usize,pub failed:Option<(String,String)>,
    pub error:Option<String>,pub notice:Option<String>,pub closed:bool,pub clock:Clock,pub behind:bool,
    pub received:u64,pub reconnects:usize,pub sharing:bool,pub stream:Option<V>,
    account:Account,pool:Pool,channel:Option<Channel>,signal:Context,
    jobs:Vec<Pending>,presence_sent:Presence,retry_at:Instant,last_seen:Instant,
    refresh:Instant,persist_at:Option<Instant>,sending:Option<(String,String)>,
    waited:Option<Instant>,resumed:Instant,ignored:BTreeSet<String>,synced_once:bool,
}
impl Room{
    pub fn new(ctx:&Context,pool:Pool,a:Account,snapshot:Snapshot,sent:u64)->Result<Self>{
        let incomplete="No active party was returned.";
        let info=snapshot.party.ok_or(incomplete)?;
        let me=snapshot.member_id.ok_or(incomplete)?;
        if info.id.is_empty()||info.id.len()>180||me.is_empty()||code(&info.code).len()!=6||!snapshot.members.iter().any(|m|m.id==me){return Err(incomplete.into())}
        let mut clock=Clock::default();
        if let Some(ms)=snapshot.server_time_ms{clock.sample(sent,now(),ms)}
        let t=Instant::now();
        let mut room=Self{me,info,members:snapshot.members,presence:Default::default(),connected:false,
            messages:Default::default(),unread:0,failed:None,error:None,notice:None,closed:false,clock,behind:false,received:0,
            reconnects:0,sharing:false,stream:None,account:a,pool,channel:None,signal:ctx.clone(),jobs:vec![],presence_sent:Default::default(),
            retry_at:t,last_seen:t,refresh:t,persist_at:None,sending:None,waited:None,resumed:t,ignored:BTreeSet::new(),synced_once:false};
        room.connect();Ok(room)
    }
    pub fn host(&self)->bool{self.info.host_member_id.as_deref()==Some(&self.me)}
    pub fn controls(&self)->bool{self.host()||!self.info.host_only}
    pub fn busy(&self,kind:Operation)->bool{self.jobs.iter().any(|p|p.kind==kind)}
    pub fn time(&self)->i64{self.clock.time(now())}
    fn connect(&mut self){
        self.connected=false;self.last_seen=Instant::now();
        self.channel=Some(self.account.channel(&self.signal,&self.info.id,&self.me));
    }
    fn disconnect(&mut self){
        self.connected=false;self.channel=None;
        self.reconnects+=1;self.retry_at=Instant::now()+Duration::from_secs((self.reconnects as u64).min(6));
        self.presence.clear();self.error=Some("Connection interrupted. Reconnecting…".into());
    }
    pub fn reconnect(&mut self){self.channel=None;self.reconnects=0;self.connect()}
    pub fn update_account(&mut self,account:&Account){
        if self.account==*account{return}
        if account.user!=self.account.user||account.base!=self.account.base||account.device!=self.account.device{self.closed=true;self.channel=None;return}
        self.account=account.clone();self.reconnect()
    }
    fn broadcast(&mut self,event:&str,value:V){
        if self.connected&&self.channel.as_ref().is_some_and(|c|c.broadcast(event,value).is_err()){self.disconnect()}
    }
    pub fn request(&mut self,kind:Operation,mut params:V){
        if self.busy(kind)||self.closed{return}
        if matches!(kind,Operation::End|Operation::Remove|Operation::Restrict)&&!self.host(){return}
        params["p_device_id"]=json!(self.account.device);params["p_party_id"]=json!(self.info.id);
        let a=self.account.clone();
        let ticket=self.pool.submit(&self.signal,move|agent,_|call(agent,&a,kind.method(),params));
        self.jobs.push(Pending{kind,sent:now(),reply:Some(ticket)})
    }
    pub fn send(&mut self,body:String,client:String){
        if !self.connected||self.busy(Operation::Send)||body.trim().is_empty()||body.chars().count()>500{return}
        self.failed=None;self.sending=Some((body.clone(),client.clone()));self.error=None;
        self.request(Operation::Send,json!({"p_body":body,"p_client_id":client}))
    }
    pub fn set_sharing(&mut self,value:Option<V>){
        if self.host(){self.sharing=value.is_some();self.stream=value;self.broadcast("stream",json!({"member_id":self.me,"stream":self.stream}))}
    }
    pub fn publish(&mut self,paused:bool,position:i64,rate:f64,wait:bool){
        if !self.controls()||!self.connected||self.closed{return}
        let prev=self.info.playback.as_ref();
        let seq=prev.map_or(1,|p|p.seq.saturating_add(1));
        if !paused{
            self.resumed=Instant::now();
            if prev.is_some_and(|p|p.waiting){self.ignored.extend(waiting(&self.presence,&self.info.media.key(),&self.ignored))}
        }
        let state=Playback{seq,member_id:Some(self.me.clone()),paused,position_ms:position.max(0),rate:rate.clamp(0.25,4.),at:self.time(),media_key:Some(self.info.media.key()),waiting:wait};
        self.broadcast("state",json!(state));self.info.playback=Some(state);self.persist_at=Some(Instant::now()+Duration::from_millis(1500));
    }
    pub fn status(&mut self,kind:&str,gap:Option<i64>){
        let current=Presence{member_id:self.me.clone(),media_key:Some(self.info.media.key()),status:kind.to_owned(),behind_ms:gap.map(reported_gap)};
        if self.presence_sent.status==kind&&self.presence_sent.behind_ms==current.behind_ms&&self.presence_sent.media_key==current.media_key{return}
        self.presence_sent=current;self.announce()
    }
    fn announce(&mut self){
        if !self.connected||self.presence_sent.member_id.is_empty(){return}
        if let Some(c)=&self.channel{let _=c.presence(json!(self.presence_sent));}
        self.broadcast("status",json!(self.presence_sent))
    }
    fn presence(&mut self,p:Presence){
        if p.member_id==self.me||!self.members.iter().any(|m|m.id==p.member_id){return}
        if !matches!(p.status.as_str(),"loading"|"buffering"){self.ignored.remove(&p.member_id);}
        self.presence.insert(p.member_id.clone(),p);
    }
    fn accept(&mut self,state:Playback){
        if state.media_key.as_ref().is_some_and(|m|m!=&self.info.media.key())||self.info.host_only&&state.member_id!=self.info.host_member_id||
            !state.newer(self.info.playback.as_ref())||!(0.25..=4.).contains(&state.rate)||state.position_ms<0{return}
        if let Some(id)=&state.member_id&&!self.members.iter().any(|m|&m.id==id){return}
        if let Some(action)=state.action(self.info.playback.as_ref())&&state.member_id.as_ref()!=Some(&self.me){
            let who=self.members.iter().find(|m|Some(&m.id)==state.member_id.as_ref()).map_or("Someone",|m|m.display_name.as_str());
            self.notice=Some(format!("{who} {action}"))
        }
        if !state.paused&&self.info.playback.as_ref().is_some_and(|v|v.paused){self.resumed=Instant::now()}
        self.info.playback=Some(state);self.received+=1
    }
    fn message(&mut self,mut item:Message,notify:bool){
        if item.id==0||item.body.is_empty()||item.body.chars().count()>500||self.messages.iter().any(|m|m.id==item.id||item.client_id.is_some()&&m.client_id==item.client_id&&m.member_id==item.member_id){return}
        item.mine=item.member_id==self.me;
        if notify&&!item.mine{self.unread=(self.unread+1).min(200)}
        let pos=self.messages.partition_point(|m|m.id<item.id);self.messages.insert(pos,item);
        if self.messages.len()>200{self.messages.pop_front();}
    }
    fn snapshot(&mut self,snap:Snapshot,sent:u64){
        if let Some(ms)=snap.server_time_ms{self.clock.sample(sent,now(),ms)}
        if let Some(info)=snap.party{
            if info.id!=self.info.id||snap.member_id.as_ref().is_some_and(|s|s!=&self.me){return}
            self.info.host_only=info.host_only;self.info.host_member_id=info.host_member_id;
            if !snap.members.is_empty(){
                self.members=snap.members;
                if !self.members.iter().any(|m|m.id==self.me){self.closed=true;return}
            }
            if !info.media.matches(&self.info.media){
                self.info.media=info.media;self.info.playback=None;self.stream=None;self.sharing=false;self.received+=1
            }
            if let Some(p)=info.playback{self.accept(p)}
        }
    }
    fn finish(&mut self,kind:Operation,result:Result<V>,sent:u64){
        let reply=match result{
            Ok(v)=>v,Err(e)=>{
                if kind==Operation::Send{self.failed=self.sending.take()}
                if e==problem("removed")||e==problem("party_ended"){self.closed=true}
                self.error=Some(e);return
            }
        };
        match kind{
            Operation::Send=>{
                if let Ok(m)=decode::<Message>(reply["message"].clone()){self.message(m,false);self.sending=None}
                else{self.failed=self.sending.take();self.error=Some("Message could not be sent.".into())}
            }
            Operation::History=>if let Ok(messages)=decode::<Vec<Message>>(reply["messages"].clone()){for m in messages{self.message(m,self.synced_once)}self.synced_once=true},
            Operation::End|Operation::Leave=>{self.closed=true;self.connected=false;self.channel=None}
            _=>{
                if let Ok(snap)=decode::<Snapshot>(reply){self.snapshot(snap,sent)}
                if kind==Operation::Restrict{self.broadcast("control",json!({"host_only":self.info.host_only}))}
            }
        }
    }
}

impl Room{
    fn receive(&mut self,v:V){
        self.last_seen=Instant::now();
        let payload=&v["payload"];
        if v["topic"]=="phoenix"{return}
        if v["topic"]!=format!("realtime:watch-party:{}",self.info.id){return}
        match v["event"].as_str().unwrap_or(""){
            "phx_reply" if v["ref"]=="1"=>{
                if payload["status"]!="ok"{self.disconnect();return}
                self.connected=true;self.error=None;
                self.announce();
                self.broadcast("state_request",json!({"member_id":self.me}));
                let mut params=json!({});
                if let Some(last)=self.messages.back(){params["p_after"]=json!(last.id)}
                self.request(Operation::History,params);
                self.request(Operation::Heartbeat,json!({}))
            }
            "phx_close"|"phx_error"=>self.disconnect(),
            "presence_state"|"presence_diff"=>{
                let entries=if v["event"]=="presence_state"{self.presence.clear();payload}else{
                    if let Some(leaves)=payload["leaves"].as_object(){for id in leaves.keys(){self.presence.remove(id);}}
                    &payload["joins"]
                };
                if let Some(members)=entries.as_object(){
                    for row in members.values(){
                        if let Some(meta)=row["metas"].as_array().and_then(|arr|arr.last())&&let Ok(p)=decode::<Presence>(meta.clone()){self.presence(p)}
                    }
                }
            }
            "broadcast" if self.connected=>{
                let p=&payload["payload"];
                match payload["event"].as_str().unwrap_or(""){
                    "state"=>if let Ok(state)=decode::<Playback>(p.clone()){self.accept(state)},
                    "state_request" if p["member_id"]!=self.me=>{
                        self.announce();
                        if self.host()&&self.sharing{self.broadcast("stream",json!({"member_id":self.me,"stream":self.stream}))}
                        if let Some(state)=&self.info.playback{self.broadcast("state",json!(state))}
                    }
                    "chat"=>if let Ok(item)=decode::<Message>(p.clone()){self.message(item,true)},
                    "status"=>if let Ok(status)=decode::<Presence>(p.clone()){self.presence(status)},
                    "member_joined"|"control"|"media"=>self.request(Operation::Heartbeat,json!({})),
                    "member_left"=>{
                        if p["member_id"]==self.me{self.closed=true;self.notice=Some("You left the party.".into())}
                        else{self.request(Operation::Heartbeat,json!({}))}
                    }
                    "ended"=>{self.closed=true;self.notice=Some("This party has ended.".into())}
                    "stream" if !self.host()&&p["member_id"].as_str()==self.info.host_member_id.as_deref()=>{
                        let stream=&p["stream"];
                        self.stream=if stream["media_key"]==self.info.media.key()&&stream["url"].as_str().is_some_and(shareable){Some(stream.clone())}else{None}
                    }
                    _=>{}
                }
            }
            _=>{}
        }
    }
    pub fn tick(&mut self){
        if self.closed{return}
        let mut ready=vec![];
        self.jobs.retain_mut(|item|{
            if let Some(reply)=Ticket::take(&mut item.reply){ready.push((item.kind,reply,item.sent));false}else{true}
        });
        for (kind,reply,sent) in ready{self.finish(kind,reply,sent)}
        if self.closed{return}
        for _ in 0..48{
            let Some(ch)=&self.channel else{break};
            match ch.incoming.try_recv(){
                Ok(v)=>self.receive(v),
                Err(std::sync::mpsc::TryRecvError::Empty)=>break,
                Err(_)=>{self.disconnect();break}
            }
        }
        if self.closed{return}
        if self.channel.is_some()&&self.last_seen.elapsed()>Duration::from_secs(if self.connected{40}else{15}){self.disconnect()}
        if !self.connected{
            if self.channel.is_none()&&self.retry_at<=Instant::now()&&self.reconnects<=6{self.connect()}
            return
        }
        if self.refresh.elapsed()>Duration::from_secs(120){
            self.request(Operation::Heartbeat,json!({}));self.refresh=Instant::now()
        }
        if self.persist_at.is_some_and(|t|t<=Instant::now())&&!self.busy(Operation::Update){
            self.persist_at=None;
            if self.controls()&&self.info.playback.as_ref().is_some_and(|s|s.member_id.as_ref()==Some(&self.me)){
                self.request(Operation::Update,json!({"p_playback":self.info.playback}))
            }
        }
        if coordinator(self.info.host_member_id.as_deref(),self.info.host_only,&self.me,&self.members,&self.presence).as_ref()!=Some(&self.me){return}
        let Some(play)=self.info.playback.as_ref()else{return};
        let blocked=waiting(&self.presence,&self.info.media.key(),&self.ignored);
        if !play.paused&&!blocked.is_empty()&&self.resumed.elapsed()>Duration::from_secs(3){
            self.publish(true,play.expected(self.time(),0),play.rate,true);
            self.waited=Some(Instant::now());self.received+=1
        }else if play.waiting&&(blocked.is_empty()||self.waited.get_or_insert_with(Instant::now).elapsed()>Duration::from_secs(15)){
            let (pos,rate)=(play.position_ms,play.rate);
            self.ignored.extend(blocked);self.waited=None;
            self.publish(false,pos,rate,false);self.received+=1
        }
    }
}
pub fn shareable(raw:&str)->bool{
    crate::net::endpoint(raw).is_ok_and(|url|!crate::net::local(&url)&&url.scheme()=="https"&&url.host_str()!=Some("0.0.0.0"))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn sample()->Playback{Playback{seq:2,member_id:Some("g".into()),rate:1.,position_ms:2000,at:1000,..Default::default()}}
    #[test]fn room_clock(){
        let mut p=sample();p.rate=1.5;
        assert_eq!(p.expected(3000,0),5000);assert_eq!(p.expected(3000,4000),4000);
        assert_eq!(p.expected(800,0),2000);p.paused=true;assert_eq!(p.expected(4000,0),2000);
        let mut clock=Clock::default();assert_eq!(clock.time(400),400);
        clock.sample(1000,1500,1500);clock.sample(1600,1620,1710);clock.sample(1800,1860,2010);
        assert_eq!(clock.time(2000),2100);
    }
    #[test]fn ordering_and_notices(){
        let mut p=sample();let old=p.clone();
        assert!(!p.newer(Some(&old)));p.member_id=Some("h".into());assert!(p.newer(Some(&old)));
        p.seq=1;assert!(!p.newer(Some(&old)));p.seq=5;assert!(p.newer(Some(&old)));
        p.paused=true;assert_eq!(p.action(Some(&old)),Some("paused"));assert_eq!(old.action(Some(&p)),Some("resumed"));
        p.paused=false;p.rate=2.;assert_eq!(p.action(Some(&old)),Some("changed speed"));
        p.rate=1.;p.position_ms=2300;assert!(p.action(Some(&old)).is_none());p.position_ms=7900;
        assert!(p.action(Some(&old)).is_some());assert!(p.action(None).is_none());p.waiting=true;assert!(p.action(Some(&old)).is_none())
    }
    #[test]fn playback_correction(){
        let mut p=sample();
        assert_eq!(p.correction(2200,2000,false),Correction::Ok);assert_eq!(p.correction(2300,2000,false),Correction::Rate(0.95));
        assert_eq!(p.correction(1700,2000,false),Correction::Rate(1.05));assert_eq!(p.correction(2210,2000,true),Correction::Rate(0.95));
        assert_eq!(p.correction(2010,2000,true),Correction::Ok);assert_eq!(p.correction(4000,2000,true),Correction::Seek(2000));
        p.paused=true;assert_eq!(p.correction(2500,2000,false),Correction::Ok);assert_eq!(p.correction(2600,2000,false),Correction::Seek(2000));
    }
    #[test]fn members_and_presence(){
        let members=["a","b","c"].map(|id|Member{id:id.into(),..Default::default()});
        let mut presence=BTreeMap::new();
        for (id,status,key)in[("a","behind","film"),("b","loading","film"),("c","buffering","other")]{
            presence.insert(id.into(),Presence{member_id:id.into(),status:status.into(),media_key:Some(key.into()),behind_ms:Some(5000)});
        }
        assert_eq!(coordinator(Some("a"),false,"c",&members,&presence).as_deref(),Some("a"));
        let p=decode::<Presence>(json!(presence["a"])).unwrap();assert_eq!(p.behind_ms,Some(5000));
        assert_eq!(waiting(&presence,"film",&BTreeSet::new()),["b"]);assert!(waiting(&presence,"film",&BTreeSet::from(["b".to_string()])).is_empty());
        presence.remove("a");
        assert_eq!(coordinator(Some("a"),false,"c",&members,&presence).as_deref(),Some("b"));
        assert_eq!(coordinator(Some("a"),true,"c",&members,&presence).as_deref(),Some("a"))
    }
    #[test]fn behind_and_keys(){
        assert_eq!(own_seek(3000,7000,false),Jump::Behind);assert_eq!(own_seek(6700,7000,true),Jump::CatchUp);assert_eq!(own_seek(8800,7000,false),Jump::Block);
        assert_eq!(reported_gap(10300),10000);assert_eq!(reported_gap(100),5000);
        assert_eq!(formatted(" abc-d23! 01"),"ABC D23");
        let reply:Preview=decode(json!({"media":{"meta_type":"Series","meta_id":"movie","season":1,"episode":2},"members":2,"max_members":3})).unwrap();
        assert_eq!(reply.media.unwrap().key(),"series|movie|1|2");
    }
}
