//! One visible owner, one libmpv generation and one progress identity. Commands
//! always go to the current mailbox. A closing generation cannot write the next one.
mod controls;
mod captions;
mod boost;
mod server;
mod guidance;
mod face;
mod chapters;
mod online;
mod timing;
mod tracking;
mod upcoming;
mod agent;
mod party;
mod menus;
use eframe::egui::*;
use kinno_windows::{focus,model::*,mpv::{self,Session,Snapshot,Decoder,Engine},prefs::{Key as Pref,system_language},selection::{self,Seek},storage::{Save,Store,Result},theme::*};
use crate::widgets::*;
use std::sync::Arc;
use std::time::{Duration,Instant};

#[derive(PartialEq,Clone,Copy,Debug)]
enum Menu{Audio,Captions,Timing,Share,Style,Sources,More,Party,Speed,Episodes,Chapters}
impl Menu{
    fn id(self)->&'static str{match self{Self::Audio=>"audio",Self::Captions=>"captions",Self::Timing=>"timing",Self::Style=>"style",Self::Sources=>"sources",Self::More=>"more",Self::Party=>"party",Self::Speed=>"speed",Self::Episodes=>"episodes",Self::Share=>"share-times",Self::Chapters=>"chapters"}}
    fn title(self)->&'static str{match self{Self::Audio=>"Audio",Self::Captions=>"Captions",Self::Timing=>"Sync captions",Self::Style=>"Caption style",Self::Sources=>"Sources",Self::More=>"More",Self::Party=>"Watch Party",Self::Speed=>"Playback speed",Self::Episodes=>"Episodes",Self::Share=>"Share timings",Self::Chapters=>"Chapters"}}
}
pub enum Exit{Stay,ReloadEngine,Back,Account,Choose(String,usize)}
struct Intent{
    paused:bool,muted:bool,start:f64,speed:f64,volume:f64,audio_delay:f64,delay:f64,
    sub:Option<String>,audio:Option<String>,external:Vec<String>,size:u16,height:i32,sub_track:Option<mpv::Track>,audio_track:Option<mpv::Track>,
}
pub struct Player{
    pub(crate) trailer_id:Option<String>,
    pub(crate) trailer_audio:Option<String>,
    trailer_refresh:Option<kinno_windows::tasks::Ticket<crate::trailer::Stream>>,
    opening:Option<Save<()>>,
    track_save:Option<Save<kinno_windows::tracks::Book>>,
    hold:kinno_windows::hold::Hold,
    pub(crate) guide:guidance::Guide,
    badges:crate::badges::Cache,
    transport:server::Transport,
    negotiating:Option<kinno_windows::tasks::Ticket<kinno_windows::servers::Prepared>>,
    reporting:Option<kinno_windows::servers::Reporter>,recorder:tracking::Recorder,
    upcoming:Option<(usize,crate::sourcing::Lookup)>,waiting:bool,
    unattended:u8,watch_prompt:Option<Instant>,
    open_retry:agent::Retry,
    viewer:std::sync::Weak<()>,
    successor:Option<crate::connections::successor::Query>,checked_next:bool,
    deck:Option<kinno_windows::shuffle::Deck>,prev_ep:Option<usize>,next_ep:Option<usize>,shuffled:bool,
    channel_step:Option<isize>,
    pub(super) peer:Option<kinno_windows::peer::Stream>,
    title:Title,ep:usize,slot:u8,sources:Vec<Source>,order:Vec<usize>,index:usize,attempt:usize,
    session:Option<Session>,snap:Arc<Snapshot>,intent:Intent,tracks:kinno_windows::tracks::Book,
    started:Instant,last_motion:Instant,last_input:Instant,last_write:Instant,
    face:face::CaptionFace,
    engine_checks:u32,opened:bool,recovery:selection::Recovery,reopens:usize,ended:bool,error:Option<String>,save_error:Option<String>,warning:Option<String>,
    menu:Option<Menu>,seek:Seek,hidden:bool,fullscreen:bool,pip:Option<(Vec2,Option<Pos2>)>,last_pos:u8,
    defer_seek:Option<(f64,Instant)>,loaded_once:bool,
    last_identity:String,last_duration:Option<f64>,source_seekable:bool,request_episode:Option<(usize,bool)>,next_dismissed:bool,
    last_sub:Option<i64>,opacity:u8,show_all_tracks:bool,embedded_tab:bool,
    chapters:chapters::Timeline,
    party:party::Party,online:online::Online,pool:kinno_windows::tasks::Pool,
}
impl Player{
    pub fn new(d:&Data,t:&Title,i:usize,sources:Vec<Source>,order:Vec<usize>,muted:bool,pool:kinno_windows::tasks::Pool)->Result<Self>{
        let ep=t.episodes.get(i).ok_or("Episode unavailable.")?;
        let (sources,order)=playable_sources(sources,order)?;
        let index=order[0];
        let pos=t.episode_progress(d.active(),ep).map_or(0.,Progress::resume);
        let tracks=kinno_windows::tracks::Book::open(d.active(),t,ep,Pref::RememberDelay.on(d));
        let intent=Intent{paused:false,muted,start:pos,speed:1.,volume:Pref::Volume.number(d)as f64,audio_delay:0.,delay:tracks.delay,sub:tracks.disabled().then(||"none".into()),audio:None,external:vec![],sub_track:None,audio_track:None,size:Pref::Size.number(d)as u16,height:Pref::Offset.number(d)};
        let time=Instant::now();
        Ok(Self{opening:None,track_save:None,hold:Default::default(),peer:None,face:Default::default(),chapters:chapters::Timeline::new(d,pos),upcoming:None,waiting:false,successor:None,checked_next:false,deck:None,prev_ep:None,next_ep:None,shuffled:false,transport:Default::default(),negotiating:None,reporting:None,recorder:tracking::Recorder::new(d.active(),t),channel_step:None,guide:Default::default(),badges:Default::default(),party:Default::default(),online:Default::default(),pool,title:t.clone(),ep:i,slot:d.active_slot,sources,order,index,attempt:0,
            trailer_id:None,trailer_audio:None,trailer_refresh:None,unattended:0,watch_prompt:None,open_retry:Default::default(),viewer:Arc::downgrade(&d.active().viewer_lifetime),session:None,snap:Arc::new(Snapshot{position:pos,..Default::default()}),intent,tracks,
            started:time,last_motion:time,last_input:time,last_write:time,engine_checks:0,opened:false,recovery:selection::Recovery::default(),reopens:0,ended:false,error:None,save_error:None,warning:None,
            menu:None,seek:Seek::default(),hidden:false,fullscreen:false,pip:None,last_pos:u8::MAX,defer_seek:None,loaded_once:false,last_identity:String::new(),last_duration:None,source_seekable:false,request_episode:None,next_dismissed:false,last_sub:None,opacity:100,show_all_tracks:false,embedded_tab:false})
    }
    /// Override this launch only. A failed open never clears the profile bookmark.
    pub fn from_beginning(&mut self){
        debug_assert!(self.session.is_none()&&!self.loaded_once);
        self.chapters.restart();self.intent.start=0.;
        Arc::make_mut(&mut self.snap).position=0.;
    }
    pub fn plan_next(&mut self,d:&Data,mut deck:kinno_windows::shuffle::Deck){
        self.shuffled=kinno_windows::shuffle::mode(d,&self.title).is_some();
        self.prev_ep=kinno_windows::shuffle::previous(&self.title,self.ep);
        self.next_ep=deck.next(d,&self.title,self.ep);
        self.deck=Some(deck)
    }
    pub fn take_deck(&mut self)->Option<kinno_windows::shuffle::Deck>{self.deck.take()}
    pub fn take_channel(&mut self)->Option<isize>{self.channel_step.take()}
    pub fn retain_window(&mut self,current:&mut Self){
        self.fullscreen=current.fullscreen;self.pip=current.pip.take();
        self.intent.volume=current.intent.volume;self.intent.muted=current.intent.muted;
    }
    fn episode(&self)->&Episode{&self.title.episodes[self.ep]}
    fn options(&self,d:&Data,b:Bounds)->mpv::Options{
        let src=&self.sources[self.index];let want=&self.intent;
        let language=|pref:Pref|match pref.value(d){"device"=>system_language(),"original" if !self.title.original_language.is_empty()=>self.title.original_language.clone(),s=>s.to_string()};
        let sub=want.sub.clone().unwrap_or_else(||language(Pref::Subtitles));
        let mut external=src.subtitles.clone();external.extend(want.external.clone());
        mpv::Options{
            network_vod:false,trailer_audio:self.trailer_audio.clone(),style:kinno_windows::appearance::new_video(d),font_dir:None,
            start:want.start,paused:want.paused,muted:want.muted,speed:want.speed,volume:Some(want.volume),audio_delay:want.audio_delay,delay:want.delay,
            decoder:match Pref::Decode.value(d){"2"=>Decoder::Software,"0"=>Decoder::Hardware,_=>Decoder::Automatic},
            audio:want.audio.clone().unwrap_or_else(||language(Pref::Audio)),
            secondary_audio:language(Pref::AudioFallback),subtitles:sub,secondary_subtitles:language(Pref::SubFallback),
            forced:Pref::Forced.on(d)&&want.sub.is_none(),strip_sdh:Pref::Sdh.on(d),bold:Pref::Bold.on(d),
            border:Some(if Pref::Outline.on(d){Pref::Border.number(d)as f64}else{0.}),resize:Pref::Resize.value(d).into(),
            subtitle_size:(want.size*3).clamp(18,96),subtitle_pos:self.caption_position(b),
            output_delays:(Pref::RememberDelay.on(d)&&self.tracks.enabled()).then(||self.tracks.outputs.clone()),
            headers:src.headers.clone(),external_subs:external,external_labels:Default::default(),
            restore_audio:want.audio_track.clone().or_else(||self.tracks.embedded(true)),
            restore_sub:want.sub_track.clone().or_else(||self.tracks.embedded(false)),
        }
    }
    fn playback_error(&mut self,snap:&Snapshot,e:String,ctx:&Context,root:&std::path::Path){
        // Respect a provider rate limit even if more fallback URLs exist.
        if snap.http_status==Some(429){self.stop_with_error(e);return}
        if self.retry_open(snap,ctx,root){return}
        if self.trailer_id.is_some()&&matches!(snap.http_status,Some(403|428)){
            self.failure("The trailer service refused playback. Retry or use More options to open it in your browser.".into());
        }else if !self.retry_transport(){self.failure(e)}
    }
    fn retry_open(&mut self,snap:&Snapshot,ctx:&Context,root:&std::path::Path)->bool{
        let Some(retry)=self.startup_retry(snap) else{return false};
        self.open_retry=retry;
        self.reopen(self.index);
        // A rejected trailer can have two expired URLs. Renew them together.
        self.refresh_trailer(ctx,root);
        true
    }
    fn refresh_trailer(&mut self,ctx:&Context,root:&std::path::Path){
        if let Some(id)=self.trailer_id.clone(){
            let root=root.to_owned();
            self.trailer_refresh=Some(self.pool.submit(ctx,move|_,alive|crate::trailer::resolve(&root,&id,false,alive)));
        }
    }
    fn trailer_ready(&mut self)->bool{
        if self.trailer_refresh.is_none(){return true}
        let Some(result)=kinno_windows::tasks::Ticket::take(&mut self.trailer_refresh) else{return false};
        match result{
            Ok(stream)=>{
                self.sources[self.index].uri=stream.video;
                self.trailer_audio=stream.audio;
                self.started=Instant::now();
                true
            }
            Err(error)=>{self.failure(error);false}
        }
    }
    fn reopen(&mut self,source:usize){
        self.cancel_hold();
        self.session.take();self.negotiating=None;self.reporting=None;
        self.chapters.reopen();
        self.transport.info=None;
        if source!=self.index{self.open_retry=Default::default();self.transport=Default::default();self.online=Default::default()}else{self.online.reopen()}
        self.reopens+=1;self.index=source;self.started=Instant::now();self.last_motion=self.started;
        self.snap=Arc::new(Snapshot{position:self.intent.start,paused:self.intent.paused,muted:self.intent.muted,..Default::default()});
        self.opened=false;self.source_seekable=false;self.error=None;self.ended=false;self.warning=None;self.last_pos=u8::MAX;
        self.menu=None;self.seek.cancel();self.defer_seek=None;self.wake();focus::request("pause");
    }
    fn wake(&mut self){self.hidden=false;self.last_input=Instant::now();}
    fn failure(&mut self,reason:String){
        let revoked=self.transport.revoked();
        if !revoked&&self.opened&&(self.sources[self.index].uri.starts_with("http")||self.sources[self.index].server.is_some())&&
            self.recovery.arm(self.intent.start,self.last_duration,self.source_seekable){
            self.remember_tracks();self.reopen(self.index);return
        }
        if !revoked&&!self.opened&&!self.recovery.pending()&&self.attempt+1<self.order.len(){
            self.attempt+=1;self.reopen(self.order[self.attempt]);return
        }
        self.stop_with_error(reason);
    }
    fn stop_with_error(&mut self,reason:String){
        self.cancel_hold();
        self.session.take();self.negotiating=None;self.reporting=None;
        self.chapters.reopen();self.menu=None;self.error=Some(reason);self.wake();focus::request("retry-source");
    }
    fn remember_tracks(&mut self){
        for t in self.snap.tracks.iter(){
            if self.intent.audio.is_none()&&t.kind=="audio"&&Some(t.id)==self.snap.audio{self.intent.audio_track=Some(t.clone());}
            if self.intent.sub.is_none()&&t.kind=="sub"&&Some(t.id)==self.snap.sub&&Some(t.id)!=self.snap.provider_sub{self.intent.sub_track=Some(t.clone());}
        }
    }
    fn select(&mut self,i:usize){
        if i>=self.sources.len(){return}
        if !self.open_retry.alternate(){self.open_retry=Default::default()}
        self.recovery=selection::Recovery::default();self.attempt=0;self.order=vec![i];self.reopen(i);
    }
    fn owns_playback(&self,d:&Data)->bool{
        let p=d.active();
        p.slot==self.slot&&!p.needs_pin()&&self.viewer.ptr_eq(&Arc::downgrade(&p.viewer_lifetime))
    }
    fn failed_save(&mut self,error:String){
        self.save_error=Some(error);
        self.intent.paused=true;
        if let Some(s)=&self.session{s.pause(true)}
        self.wake();
        focus::request("retry-save");
    }
    fn at_end(&self)->bool{
        self.snap.eof&&self.opened&&self.error.is_none()&&self.title.kind!="tv"
            &&self.snap.duration.is_none_or(|d|d-self.snap.position<=5.)
    }
    fn retry_save(&mut self,store:&mut Store){
        if self.at_end(){self.end_stream(store);return}
        match self.save(store,false){
            Ok(())=>{self.wake();focus::request("pause")}
            Err(e)=>self.failed_save(e),
        }
    }
    pub fn save(&mut self,store:&mut Store,finished:bool)->Result<()>{
        // A synchronous save supersedes even a failed older checkpoint. Retry
        // the newest position here before Back, close or an episode transition.
        let prior=store.finish_checkpoint();
        if !self.loaded_once||self.ended||matches!(self.title.kind.as_str(),"tv"|"trailer"){return prior}
        self.save_playback(store,finished,false)
    }
    fn save_playback(&mut self,store:&mut Store,finished:bool,periodic:bool)->Result<()>{
        if !self.loaded_once||self.ended||matches!(self.title.kind.as_str(),"tv"|"trailer"){return Ok(())}
        if !self.owns_playback(store.data()){return Err("The active profile changed. Progress was kept separate.".into())}
        let pos=if finished{self.last_duration.unwrap_or(self.intent.start)}else{self.intent.start};
        let position=Progress::from_playback(pos,self.last_duration,finished,self.last_identity.clone()).map(|mut p|{
            if self.error.is_some()||self.recovery.pending(){p.completed=false;}
            (self.title.episode_key(self.episode()),p)
        });
        let playing=&self.sources[self.index];
        let release=if self.snap.loaded&&self.last_identity==selection::identity(playing)&&self.error.is_none(){
            selection::playback_release(&self.title,playing)
        }else{None};
        let volume=self.intent.volume.round() as i32;
        if release.is_some()||self.tracks.pending()||position.is_some()||Pref::Volume.number(store.data())!=volume{
            let change=kinno_windows::storage::PlaybackSave{slot:self.slot,position,release,volume};
            if periodic&&self.tracks.pending(){
                let tracks=self.tracks.clone();
                self.track_save=Some(store.save_later(move|d|{
                    change.apply(d)?;
                    tracks.apply(d.active_mut());
                    Ok(tracks)
                }));
            }else if periodic{
                store.checkpoint(change)?;
            }else{
                store.edit(|d|{
                    change.apply(d)?;
                    self.tracks.apply(d.active_mut());
                    Ok(())
                })?;
                self.track_save=None;
                self.tracks.committed();
            }
        }
        self.last_write=Instant::now();self.save_error=None;
        Ok(())
    }
    fn tick(&mut self,store:&mut Store,runtime:Option<&Result<Engine>>,b:Bounds,ctx:&Context){
        let ready=match store.poll_checkpoint(){
            Ok(ready)=>ready,
            Err(e)=>{self.failed_save(e);false}
        };
        if let Some(Err(e))=Save::take(&mut self.opening){self.warning=Some(e)}
        if let Some(result)=Save::take(&mut self.track_save){
            match result{
                Ok(saved)=>self.tracks.acknowledge(&saved),
                Err(e)=>self.failed_save(e),
            }
        }
        if self.ended{return}
        if let Some(e)=self.peer.as_ref().and_then(|s|s.terminal_error()){
            if self.error.as_deref()!=Some(e){
                self.cancel_hold();self.session.take();self.menu=None;self.error=Some(e.into());
                self.wake();focus::request("choose");
            }
            return
        }
        if self.error.is_some(){return}
        if !self.owns_playback(store.data()){
            self.stop_with_error("The active profile changed. Reopen the video from your profile.".into());return
        }
        if self.session.is_none(){
            if self.open_retry.waiting(Instant::now()){return}
            if !self.trailer_ready(){return}
            let Some(runtime)=runtime else{return};
            let engine=match runtime{Err(e)=>{self.error=Some(e.clone());self.menu=None;focus::request("check-engine");return},Ok(engine)=>engine};
            if !self.face.ready(store,ctx,&self.pool){return}
            let mut options=self.options(store.data(),b);
            if let Some(font)=self.face.loaded.clone(){
                options.style.font.clone_from(&font.family);
                options.font_dir=Some(font);
            }else if self.face.missing{self.warning=Some("Font unavailable. Using the player default.".into())}
            let uri=if self.sources[self.index].server.is_some(){
                match self.prepare_server(ctx,store.data(),&mut options){
                    Ok(Some(uri))=>uri,
                    Ok(None)=>return,
                    Err(e)=>{self.failure(e);return}
                }
            }else{self.sources[self.index].uri.clone()};
            self.started=Instant::now();
            options.network_vod=self.title.kind!="tv"&&self.peer.is_none()&&
                uri.split_once("://").is_some_and(|(scheme,_)|scheme.eq_ignore_ascii_case("http")||scheme.eq_ignore_ascii_case("https"));
            if options.network_vod&&self.agent_compatible(){
                agent::apply(&mut options.headers,self.open_retry.alternate())
            }
            match Session::open(ctx,engine,uri,options){
                Ok(s)=>{self.session=Some(s);self.last_motion=self.started;}
                Err(e)=>{self.failure(e);return}
            }
        }
        let session=self.session.as_ref().unwrap();
        let snap=session.snapshot();
        if let Some(e)=snap.error.clone(){
            self.playback_error(&snap,e,ctx,store.root());
            return
        }
        if snap.warning.is_some()&&self.warning!=snap.warning{self.warning.clone_from(&snap.warning)}
        if snap.loaded&&(snap.playing||snap.paused){
            let was_open=self.opened;
            // WASAPI can bind before PLAYBACK_RESTART. Synchronize the editor
            // on the first playable snapshot even if the earlier ID matched.
            if !was_open||snap.output!=self.snap.output{self.intent.audio_delay=snap.audio_delay}
            if !was_open&&!matches!(self.title.kind.as_str(),"tv"|"trailer"|"cloud"){
                let key=Pref::ResumeAfter.on(store.data()).then(||self.title.episode_key(self.episode()));
                if store.data().active().interrupted!=key{
                    self.opening=Some(store.save_later(move|d|{
                        d.active_mut().interrupted=key;
                        Ok(())
                    }));
                }
            }
            if !was_open&&self.title.kind=="tv"&&store.data().active().recent.first()!=Some(&self.title.id){
                let channel=self.title.id.clone();
                self.opening=Some(store.save_later(move|d|{
                    let recent=&mut d.active_mut().recent;recent.retain(|s|s!=&channel);
                    recent.insert(0,channel);recent.truncate(30);Ok(())
                }));
            }
            if !was_open&&self.engine_checks>0&&self.menu.is_none(){focus::request("pause");}
            self.opened=true;self.loaded_once=true;
            if let Some(reporter)=&mut self.reporting&&!snap.seeking&&!reporter.position(snap.position,snap.paused){
                self.warning=Some(kinno_windows::device_text!("Server progress is unavailable. Your place stays on this ", ".").into())
            }
            if !was_open{self.last_identity=selection::identity(&self.sources[self.index]);self.last_duration=snap.duration;}
            if snap.duration.is_some(){self.last_duration=snap.duration;}
            // mpv clears the demuxer's seekable flag as it reports end-file.
            // Retain last known capability for this VOD generation only.
            if snap.duration.is_some()&&!snap.eof&&snap.seekable{self.source_seekable=true;}
            if !snap.eof{self.recovery.observe(snap.position,snap.seeking||self.defer_seek.is_some());}
            if self.defer_seek.is_some_and(|(target,at)|(snap.position-target).abs()<1.5||at.elapsed().as_secs()>4){self.defer_seek=None;}
            if !was_open||snap.paused||self.intent.paused||snap.seeking||(snap.position-self.snap.position).abs()>0.015{self.last_motion=Instant::now()}
            if !snap.seeking&&self.defer_seek.is_none()&&(was_open||self.intent.start==0.||snap.position+1.>=self.intent.start){
                self.intent.start=snap.position;
            }
            if self.last_motion.elapsed()>Duration::from_secs(14)&&!snap.eof{
                self.failure("The video stopped responding.".into());return
            }
        }else if self.started.elapsed()>Duration::from_secs(if self.order.len()>1{Pref::Timeout.number(store.data()) as u64}else{30}){
            if !self.retry_transport(){self.failure("The video took too long to start.".into())}return
        }
        self.snap=snap;
        self.observe_tracking(store);
        if self.snap.eof{
            if self.save_error.is_none(){self.end_stream(store)}
        }else if ready&&!store.saving()&&self.opened&&self.save_error.is_none()
            &&(self.last_write.elapsed()>Duration::from_secs(8)
                ||self.tracks.pending()&&self.last_input.elapsed()>Duration::from_millis(180))
            &&let Err(e)=self.save_playback(store,false,true){self.failed_save(e);}
    }
    fn end_stream(&mut self,store:&mut Store){
        if !self.opened&&self.retry_transport(){return}
        if !self.at_end(){
            self.failure("The stream ended early. Your place is saved for retry.".into());
            return
        }
        // A successful reconnect may have fewer than ten seconds left to
        // play. The retry cooldown must not suppress completion or Stop.
        self.recovery=selection::Recovery::default();
        if let Err(e)=self.save(store,true){self.failed_save(e);return}
        if let Some(duration)=self.last_duration{self.intent.start=duration}
        self.finish_tracking(store);
        self.cancel_hold();self.ended=true;self.session.take();self.reporting=None;self.menu=None;self.wake();
        if let Some(stream)=&self.peer{stream.stop()}
        focus::request(if self.next_ep.is_some(){"next-episode"}else if self.peer.is_some(){"choose"}else{"replay"})
    }
    fn close(&mut self,ctx:&Context,store:&mut Store)->Exit{
        self.cancel_hold();
        if self.party.active(){self.confirm_party_exit(false);return Exit::Stay}
        if self.pip.is_some(){self.toggle_pip(ctx)}
        if self.fullscreen{self.fullscreen=false;ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false))}
        if let Err(e)=self.save(store,false){self.failed_save(e);return Exit::Stay}
        self.session.take();Exit::Back
    }
    pub fn is_trailer(&self)->bool{self.title.kind=="trailer"}
    pub fn activity(&self)->kinno_windows::integrations::discord::Snapshot{
        use kinno_windows::integrations::discord::Snapshot as Activity;
        let s=&self.snap;
        if self.is_trailer()||!s.loaded||self.error.is_some()||self.ended{return Activity::idle()}
        Activity::player(&self.title,self.ep,s.playing&&!s.paused&&!s.buffering,
            (s.position*1000.)as u64,(s.duration.unwrap_or_default()*1000.)as u64)
    }
    pub(crate) fn is_hold_fixture(&self,media:&std::path::Path)->bool{
        self.intent.muted&&self.title.provider=="fixture"&&self.title.id=="test-0"&&self.ep==1&&self.index==0&&
            self.sources.first().is_some_and(|s|s.provider=="local"&&std::path::Path::new(&s.uri)==media)
    }
    pub fn metrics(&self)->serde_json::Value{
        let s=&self.snap;
        let mut result=serde_json::json!({"source":self.index,"attempt":self.attempt,"reopens":self.reopens,"time":s.position,"duration":s.duration,
            "paused":s.paused,"pause_intent":self.intent.paused,"loaded":s.loaded,"playing":s.playing,"eof":self.ended,
            "decoder":s.decoder,"size":s.video_size,"codec":s.codec,"drops":s.drops,"ao":s.ao,"mute":s.muted,"volume":s.volume,
            "audio":s.audio,"sub":s.sub,"sub_pos":self.last_pos,"online":self.online.items.len(),"provider_caption":s.sub.is_some()&&s.sub==s.provider_sub,"retimed":self.online.corrected(),"delay":s.delay,"cue":s.cue,"buffering":s.buffering,
            "frames":self.session.as_ref().map_or(0,Session::frame_count),"commits":self.seek.commits,"preview":self.seek.active(),
            "hidden":self.hidden,"fullscreen":self.fullscreen,"pip":self.pip.is_some(),"menu":self.menu.map(Menu::id),
            "load_error":self.error.is_some(),"save_error":self.save_error.is_some(),"warning":self.warning.is_some(),"ep":self.ep,"seekable":s.seekable,"established_seek":self.source_seekable,"recovering":self.recovery.pending(),"speed":s.speed});
        result["hold_active"]=self.hold.active().into();
        result["unattended"]=self.unattended.into();
        result["watch_prompt"]=self.watch_prompt.is_some().into();
        result["alternate_agent"]=self.open_retry.alternate().into();
        result["hold_pending"]=self.hold.pending().into();
        result["transport"]=self.transport.metrics();
        result["engine_checks"]=self.engine_checks.into();result["sub_codec"]=s.sub_codec.clone().into();
        result["caption_changes"]=s.caption_changes.into();
        result["caption_failure"]=s.caption_error.is_some().into();
        result["timing"]=self.online.metrics();
        result["guide"]=self.guide.facts();
        result["chapters"]=self.chapters.metrics(self.intent.start);
        result["waiting"]=self.waiting.into();
        result["preload"]=self.upcoming.as_ref().map(|v|v.1.items.len()).into();
        result["shuffle"]=self.shuffled.into();result["next"]=self.next_ep.into();
        result["cache_end"]=s.cache_end.into();result["server"]=self.sources[self.index].server.is_some().into();
        result["cue_ms"]=serde_json::json!(s.cue_range.map(|c|[c.start,c.end]));
        result["render_updates"]=self.session.as_ref().map_or(0,Session::render_updates).into();
        result["style"]=serde_json::json!(&*s.style);
        result["audio_delay"]=s.audio_delay.into();
        result["shown_audio_delay"]=self.intent.audio_delay.into();
        result["output_bound"]=s.output.is_some().into();
        result["audio_override"]=self.tracks.saved(true).into();
        result["caption_override"]=self.tracks.saved(false).into();
        result["audio_tracks"]=serde_json::json!(s.tracks.iter().filter(|t|t.kind=="audio").map(|t|(t.id,mpv::language(&t.language))).collect::<Vec<_>>());
        result["subtitle_tracks"]=serde_json::json!(s.tracks.iter().filter(|t|t.kind=="sub").map(|t|(t.id,t.external,mpv::language(&t.language))).collect::<Vec<_>>());
        result["party"]=self.party.metrics();result
    }
}


    
// Remap automatic fallback indices once, before creating a session. Menus,
// retry and party actions then have access only to permitted playback URLs.
fn playable_sources(mut sources:Vec<Source>,mut order:Vec<usize>)->Result<(Vec<Source>,Vec<usize>)>{
    if order.first().and_then(|&i|sources.get(i)).is_none_or(selection::unresolved){
        return Err("Review this source before playing it.".into())
    }
    if sources.iter().any(selection::unresolved){
        let mut indices=Vec::with_capacity(sources.len());let mut i=0;
        sources.retain(|s|{
            let keep=!selection::unresolved(s);
            indices.push(keep.then_some(i));
            if keep{i+=1}
            keep
        });
        order=order.into_iter().filter_map(|i|indices.get(i).copied().flatten()).collect();
    }else{
        order.retain(|&i|i<sources.len())
    }
    Ok((sources,order))
}

#[test]
#[ignore="public studio trailer, private helper and no user profile"]
fn rejected_public_trailer_renews_both_streams_once(){
    let root=tempfile::tempdir().unwrap();
    let alive=std::sync::atomic::AtomicBool::new(true);
    kinno_windows::updates::trailer_helper(root.path(),true,&alive).unwrap();
    let store=Store::open(root.path()).unwrap();
    let ctx=Context::default();
    let src=Source{uri:"https://stale.invalid/expired-video".into(),provider:"trailer".into(),..Default::default()};
    let t=Title{id:"example".into(),kind:"trailer".into(),episodes:vec![Episode::default()],..Default::default()};
    let mut p=Player::new(store.data(),&t,0,vec![src],vec![0],true,kinno_windows::tasks::Pool::start()).unwrap();
    p.trailer_id=Some("Way9Dexny3w".into());
    p.trailer_audio=Some("https://stale.invalid/expired-audio".into());
    let snap=Snapshot{http_status:Some(403),..Default::default()};
    assert!(p.retry_open(&snap,&ctx,root.path()));
    let deadline=Instant::now()+Duration::from_secs(30);
    while !p.trailer_ready(){
        assert!(p.error.is_none()&&Instant::now()<deadline);
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(p.sources[0].uri.contains(".googlevideo.com/"));
    assert!(p.trailer_audio.as_deref().is_some_and(|s|s.contains(".googlevideo.com/")));
    assert!(!p.retry_open(&snap,&ctx,root.path()));
    assert_eq!(p.reopens,1);
}

#[test]
fn approval_required_even_for_remembered_or_backup_source(){
    let source=Source{uri:"https://example.invalid/movie".into(),..Default::default()};
    let other=Source{peer:kinno_windows::peer::Candidate::parse(&serde_json::json!({"infoHash":"af".repeat(20)})),..Default::default()};
    let batch=vec![other.clone(),source.clone(),other,source];
    assert!(playable_sources(batch.clone(),vec![0,1]).is_err());
    let (usable,order)=playable_sources(batch,vec![3,0,1,2,20]).unwrap();
    assert_eq!(usable.len(),2);
    assert_eq!(order,vec![1,0]);
}

#[test]
fn late_reconnect_preserves_cutoff_or_completes_before_autoplay(){
    let pool=kinno_windows::tasks::Pool::start();
    let source=Source{uri:"https://example.invalid/episode".into(),provider:"fixture".into(),..Default::default()};
    let title=Title{kind:"series".into(),id:"sample".into(),episodes:(1..=2).map(|number|Episode{
        id:format!("sample:1:{number}"),season:1,number,sources:vec![source.clone()],..Default::default()
    }).collect(),..Default::default()};
    let key=title.episode_key(&title.episodes[0]);
    for position in [233.,239.9]{
        let root=tempfile::tempdir().unwrap();
        let mut store=Store::open(root.path()).unwrap();
        store.edit(|d|{
            Pref::Selection.set(d,Some("FIRST_STREAM"))?;
            Pref::Scope.set(d,Some("ALL_SOURCES"))
        }).unwrap();
        let mut player=Player::new(store.data(),&title,0,vec![source.clone()],vec![0],true,pool.clone()).unwrap();
        player.opened=true;player.loaded_once=true;player.source_seekable=true;
        player.last_duration=Some(240.);player.intent.start=210.;
        player.save_playback(&mut store,false,true).unwrap();
        player.intent.start=232.;
        player.failure("Disconnect".into());
        assert!(player.recovery.pending());
        player.opened=true;player.intent.start=position;
        player.snap=Arc::new(Snapshot{loaded:true,eof:true,position,duration:Some(240.),..Default::default()});
        player.end_stream(&mut store);
        if position==233.{
            assert!(player.error.is_some()&&!player.ended);
            player.failed_save("File busy".into());
            player.retry_save(&mut store);
            assert!(player.save_error.is_none());
        }else{
            assert!(player.ended&&!player.recovery.pending());
            assert!(matches!(player.open_episode(&mut store,1,true),Exit::Stay));
            assert_eq!(player.ep,1);
        }
        drop(store);
        let read=Store::open(root.path()).unwrap();
        let profile=read.data().active();
        let progress=&profile.progress[&key];
        assert_eq!(progress.completed,position>235.);
        assert_eq!(progress.position_ms,if position==233.{233_000}else{240_000});
        assert!(!profile.progress.contains_key(&title.episode_key(&title.episodes[1])));
    }
}

