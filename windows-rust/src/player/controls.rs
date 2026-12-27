use super::*;

/// Give Windows range clients the same bounds and actions as the pointer.
fn adjustment(ui:&Ui,resp:&Response,current:f64,limit:f64,step:f64,page:f64)->Option<f64>{
    use accesskit::{Action,ActionData};
    ui.ctx().accesskit_node_builder(resp.id,|node|{
        node.set_min_numeric_value(0.);
        node.set_max_numeric_value(limit);
        node.set_numeric_value_step(step);
        node.set_numeric_value_jump(page);
        node.add_action(Action::SetValue);
        node.remove_action(Action::Click);
        if current>0.{node.add_action(Action::Decrement)}
        if current<limit{node.add_action(Action::Increment)}
    });
    ui.input(|input|{
        let delta=input.num_accesskit_action_requests(resp.id,Action::Increment)as f64
                 -input.num_accesskit_action_requests(resp.id,Action::Decrement)as f64;
        input.accesskit_action_requests(resp.id,Action::SetValue).filter_map(|request|match request.data{
            Some(ActionData::NumericValue(v)) if v.is_finite()=>Some(v),
            _=>None,
        }).last().or_else(||(delta!=0.).then_some(current+step*delta)).map(|n|n.clamp(0.,limit))
    })
}

impl Player{
    pub(super) fn pause(&mut self){
        self.cancel_hold();
        if self.party_blocked(){return}
        self.intent.paused=!self.intent.paused;self.party_publish();
        if let Some(s)=&self.session{s.pause(self.intent.paused)}
        self.last_motion=Instant::now();self.wake()
    }
    pub(super) fn commit(&mut self){
        self.cancel_hold();
        if let Some(t)=self.seek.commit()&&let Some(t)=self.party_seek(t)&&let Some(s)=&self.session{
            if self.snap.playing&&!self.intent.paused{self.recorder.leaving(self.intent.start,t)}
            self.chapters.user_seek(self.intent.start,t);
            self.intent.start=t;self.defer_seek=Some((t,Instant::now()));s.seek(t);self.party_publish();
            self.last_motion=Instant::now();self.wake()
        }
    }
    pub(super)fn step(&mut self,amount:f64,now:bool){
        let Some(end)=self.snap.duration else{return};
        let position=self.seek.position(self.intent.start);
        self.seek.preview(position+amount,end);
        if now{self.commit()}self.wake()
    }
    pub(super) fn toggle_pip(&mut self,ctx:&Context){
        self.cancel_hold();
        if let Some((size,pos))=self.pip.take(){
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(true));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(390.,320.)));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            if let Some(p)=pos{ctx.send_viewport_cmd(ViewportCommand::OuterPosition(p));}
            focus::request(if size.x>=600.{"pip-direct"}else{"more"});
        }else{
            if self.fullscreen{self.fullscreen=false;ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));}
            self.pip=Some((ctx.viewport_rect().size(),ctx.input(|i|i.viewport().outer_rect.map(|r|r.min))));
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(320.,180.)));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(448.,252.)));
            self.menu=None;focus::request("restore");
        }
        self.wake()
    }
    fn full(&mut self,ctx:&Context){
        if self.pip.is_some(){self.toggle_pip(ctx)}
        self.fullscreen=!self.fullscreen;ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));self.wake()
    }
    pub(super)fn open_menu(&mut self,menu:Menu){
        if self.is_trailer()&&matches!(menu,Menu::Party|Menu::Sources|Menu::Episodes){return}
        self.cancel_hold();
        if menu==Menu::Captions{
            self.show_all_tracks=false;
            self.embedded_tab=self.online.selected.as_ref().is_some_and(|t|t.local);
        }
        self.menu=Some(menu);self.wake();
        let provider=menu==Menu::Captions&&!self.transport.burned()&&!self.embedded_tab&&!self.online.items.is_empty();
        focus::request(if provider{"provider-entry"}else{"close-menu"})
    }
    pub(super)fn dismiss(&mut self){
        if self.menu==Some(Menu::Party)&&self.party.back(){return}
        if let Some(menu)=self.menu.take(){
            if menu==Menu::Timing{
                if self.online.sync.escape(){self.menu=Some(Menu::Timing);focus::request("capture-line")}
                else{self.menu=Some(Menu::Captions);focus::request("sync-captions")}
            }
            else if menu==Menu::Share{self.close_share();self.menu=Some(Menu::More);focus::request("share-times")}
            else if menu==Menu::Style{self.menu=Some(Menu::Captions);focus::request("style")}
            else if menu==Menu::Chapters{
                if self.chapters.to_more(){self.menu=Some(Menu::More);focus::request("chapters")}
                else{focus::request("timeline")}
            }
            else if menu==Menu::Speed{self.menu=Some(Menu::More);focus::request("speed")}
            else{focus::request(menu.id())}
        }
        self.wake()
    }
    fn shortcuts(&mut self,ui:&Ui,store:&mut Store)->Exit{
        let ctx=ui.ctx();
        let press=|key|ctx.input_mut(|i|i.consume_key(Modifiers::NONE,key));
        let cancel=press(Key::Escape)||ui.input(|i|i.pointer.button_pressed(PointerButton::Extra1));
        if self.watch_prompt.is_some(){
            return if cancel{self.exit_prompt(ctx,store)}else{Exit::Stay}
        }
        if self.waiting{
            if cancel{self.cancel_upcoming()}
            return Exit::Stay
        }
        if cancel{
            if self.seek.cancel(){self.wake()}
            else if self.menu.is_some(){self.dismiss()}
            else if self.pip.is_some(){self.toggle_pip(ctx)}
            else if self.fullscreen{self.full(ctx)}
            else{return self.close(ctx,store)}
            return Exit::Stay
        }
        if self.title.kind=="tv"&&self.menu.is_none()&&!self.party.active(){
            if press(Key::PageDown){self.channel_step=Some(1);return Exit::Stay}
            if press(Key::PageUp){self.channel_step=Some(-1);return Exit::Stay}
        }
        if self.error.is_some()||self.ended||self.save_error.is_some(){return Exit::Stay}
        if self.menu==Some(Menu::Party){return Exit::Stay}
        if matches!(self.menu,None|Some(Menu::Timing|Menu::Captions))&&self.has_text()&&!self.online.busy()&&self.online.sync.captured.is_none()
            &&(press(Key::Y)||ctx.input_mut(|i|i.consume_key(Modifiers::SHIFT,Key::S))){
            self.start_mark();return Exit::Stay
        }
        if matches!(self.menu,Some(Menu::Timing|Menu::Share)){return Exit::Stay}
        if self.pip.is_none()&&self.chapters.visible()&&press(Key::D){
            if self.menu==Some(Menu::Chapters){self.dismiss()}
            else{self.open_chapters(self.menu==Some(Menu::More))}
            return Exit::Stay
        }
        for (key,menu) in [(Key::A,Menu::Audio),(Key::T,Menu::Audio),(Key::S,Menu::Captions),(Key::Q,Menu::Sources),(Key::C,Menu::Sources),(Key::E,Menu::Episodes),(Key::Backtick,Menu::Speed)]{
            if press(key){
                if self.menu==Some(menu){self.dismiss()}else{self.open_menu(menu)}
                return Exit::Stay
            }
        }
        if self.menu.is_some(){return Exit::Stay}
        if self.pip.is_none()&&self.chapters.visible(){
            if press(Key::OpenBracket){self.jump_chapter(false)}
            if press(Key::CloseBracket){self.jump_chapter(true)}
        }
        if press(Key::K){self.pause()}
        if press(Key::F)||press(Key::F11){self.full(ctx)}
        if press(Key::M){self.mute()}
        // egui resolves spatial navigation after layout, even when a key
        // was consumed for transport. A slider arrow cannot also move focus.
        if ctx.input(|i|[Key::ArrowLeft,Key::ArrowRight,Key::ArrowUp,Key::ArrowDown].into_iter().any(|key|i.key_pressed(key))){
            ctx.memory_mut(|m|m.move_focus(FocusDirection::None));
        }
        let shift=|key|ctx.input_mut(|i|i.consume_key(Modifiers::SHIFT,key));
        if shift(Key::N){self.request_episode=self.next_ep.map(|i|(i,true))}
        if shift(Key::J)||shift(Key::ArrowLeft){self.step(-1.,true)}
        if shift(Key::L)||shift(Key::ArrowRight){self.step(1.,true)}
        if press(Key::B){self.cycle_audio()}
        if press(Key::V){self.toggle_subs()}
        let delta=if press(Key::G){-0.1}else if press(Key::H){0.1}else{0.};
        if delta!=0.{
            self.change_delay(self.intent.delay+delta)
        }
        let speed=if shift(Key::Comma){Some(self.intent.speed-0.25)}else if shift(Key::Period){Some(self.intent.speed+0.25)}else if press(Key::Slash){Some(1.)}else{None};
        if let Some(n)=speed&&!self.party_blocked(){
            self.intent.speed=n.clamp(0.25,4.);self.party_publish();
            if let Some(s)=&self.session{s.property("speed",self.intent.speed)}
        }
        if press(Key::I)||press(Key::O){
            self.opacity=if ctx.input(|i|i.key_down(Key::I)){self.opacity.saturating_sub(10)}else if self.opacity>50{50}else{100};
            let argb=kinno_windows::appearance::argb(Pref::CaptionColor.value(store.data())).unwrap_or(0xffffffff);
            let alpha=(((argb>>24)*self.opacity as u32)+50)/100;
            if let Some(s)=&self.session{s.property("sub-color",format!("#{alpha:02X}{:06X}",argb&0xffffff))}
        }
        if press(Key::P){self.toggle_pip(ctx)}
        if press(Key::J){self.step(-10.,true)}
        if press(Key::L){self.step(10.,true)}
        let sound=ctx.memory(|m|m.has_focus(ui.make_persistent_id("volume-range")));
        if press(Key::ArrowLeft){if sound{self.volume(-1.)}else{self.step(-10.,false)}}
        if press(Key::ArrowRight){if sound{self.volume_normal(1.)}else{self.step(10.,false)}}
        if press(Key::ArrowUp){self.volume_normal(5.)}
        if press(Key::ArrowDown){self.volume(-5.)}
        let line=ui.max_rect().bottom()-90.;
        // PointerGone can follow a wheel event in the same frame. Use the
        // last position at the event, before it leaves the client area.
        let (sound,seek)=ui.input(|i|{
            let mut point=i.pointer.hover_pos();
            let mut volume=0.;let mut seek=0.;
            for event in &i.events{
                match event{
                    Event::PointerMoved(pt)=>point=Some(*pt),
                    Event::PointerGone=>point=None,
                    Event::MouseWheel{delta,modifiers,..}=>{
                        let v=if delta.y!=0.{delta.y}else{-delta.x};
                        if v==0.||modifiers.ctrl||modifiers.command{continue}
                        if modifiers.shift||point.is_some_and(|pt|(pt.y-line).abs()<=22.){
                            seek+=v.signum()as f64
                        }else{volume+=v.signum()as f64}
                    }
                    _=>{}
                }
            }
            (volume,seek)
        });
        if seek!=0.&&!self.seek.active(){self.step(seek,true)}
        if sound!=0.{self.volume_normal(sound*5.)}
        if press(Key::PageUp){self.step(60.,false)}
        if press(Key::PageDown){self.step(-60.,false)}
        if press(Key::Home){self.step(-self.snap.duration.unwrap_or(0.),false)}
        if press(Key::End){self.step(self.snap.duration.unwrap_or(0.),false)}
        if self.seek.active()&&press(Key::Enter){
            // Keep the same Enter from clicking a focused button.
            ctx.memory_mut(|m|m.request_focus(ui.make_persistent_id("seek")));
            self.commit()
        }
        Exit::Stay
    }
    fn cycle_audio(&mut self){
        if self.cycle_server_audio(){return}
        let tracks=self.snap.tracks.iter().filter(|t|t.kind=="audio").collect::<Vec<_>>();
        if tracks.is_empty(){return}
        let next=tracks.iter().position(|t|Some(t.id)==self.snap.audio).map_or(0,|n|(n+1)%tracks.len());
        let t=tracks[next];
        self.tracks.pick(true,Some(t));
        self.intent.audio=Some(t.language.clone());self.intent.audio_track=Some(t.clone());
        if let Some(s)=&self.session{s.property("aid",t.id)}
    }
    // Switching sid on a paused frame doesn't reliably re-read the preceding
    // embedded cue. Decode this same frame again without moving the playhead,
    // publishing a party seek or changing the saved subtitle preference.
    pub(super) fn select_subtitle(&self,id:Option<i64>){
        let Some(s)=&self.session else{return};
        s.property("sid",id.map_or_else(||"no".into(),|n|n.to_string()));
        if let Some(n)=id&&self.snap.sub!=id&&self.snap.paused&&self.intent.paused
            &&self.opened&&!self.ended&&self.snap.seekable&&!self.snap.seeking
            &&self.defer_seek.is_none()&&!self.seek.active()
            &&self.snap.tracks.iter().any(|t|t.kind=="sub"&&t.id==n&&!t.external){
            s.seek(self.snap.position)
        }
    }
    fn toggle_subs(&mut self){
        if self.stop_burn_in(){return}
        if let Some(id)=self.snap.sub{
            self.tracks.pick(false,None);
            self.online.suspend();self.last_sub=Some(id);self.intent.sub=Some("none".into());self.intent.sub_track=None;
            self.select_subtitle(None)
        }else if !self.restore_provider()&&let Some(t)=self.snap.tracks.iter().find(|t|t.kind=="sub"&&Some(t.id)==self.last_sub)
            .or_else(||self.snap.tracks.iter().find(|t|t.kind=="sub")){
            if t.external{self.tracks.clear(false)}else{self.tracks.pick(false,Some(t));}
            self.intent.sub=Some(t.language.clone());self.intent.sub_track=Some(t.clone());
            self.select_subtitle(Some(t.id))
        }
    }
    pub(super)fn mute(&mut self){
        self.intent.muted=!self.intent.muted;
        if let Some(s)=&self.session{s.property("mute",if self.intent.muted{"yes"}else{"no"})}
        self.wake()
    }
    fn volume_normal(&mut self,amount:f64){
        if amount>0.{
            if self.intent.volume>=100.{return}
            self.volume(amount.min(100.-self.intent.volume))
        }else{self.volume(amount)}
    }
    pub(super)fn volume(&mut self,amount:f64){
        self.intent.volume=(self.intent.volume+amount).clamp(0.,200.);
        if let Some(s)=&self.session{s.property("volume",self.intent.volume)}
        self.wake()
    }
    fn level(&mut self,ui:&Ui,r:Rect){
        let p=ui.painter();
        let v=self.intent.volume;
        let max=if v>100.{200.}else{100.};
        let resp=ui.interact(r,ui.make_persistent_id("volume-range"),Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        resp.widget_info(||WidgetInfo::slider(true,v,"Volume in percent"));
        focus::register("volume-level",&resp);
        if let Some(to)=adjustment(ui,&resp,v,max,1.,5.){self.volume(to-v)}
        let rail=r.shrink2(vec2(9.,20.));
        if (resp.is_pointer_button_down_on()||resp.clicked()||resp.dragged())&&let Some(pt)=resp.interact_pointer_pos(){
            let target=(((pt.x-rail.left())/rail.width()).clamp(0.,1.)as f64*max).round();
            if target!=v{self.volume(target-v)}
        }
        let x=rail.left()+rail.width()*(self.intent.volume/max)as f32;
        p.rect_filled(rail,2,Color32::from_white_alpha(86));
        let hot=resp.hovered()||resp.has_focus()||resp.dragged();
        let colour=if hot||self.intent.volume>100.{ACCENT}else if self.intent.muted{MUTED}else{FG};
        p.rect_filled(Rect::from_min_max(rail.min,pos2(x,rail.bottom())),2,colour);
        p.circle_filled(pos2(x,rail.center().y),if hot{6.}else{4.},colour);
        if resp.has_focus(){outline(p,r.shrink2(vec2(0.,6.)),14)}
        p.text(r.right_center()+vec2(4.,0.),Align2::LEFT_CENTER,format!("{}%",self.intent.volume.round()as u16),medium(14.),if self.intent.muted{DIM}else{FG});
        if hot{resp.on_hover_text(if self.intent.muted{"Volume is muted"}else{"Volume"});}
    }
    fn timeline(&mut self,ui:&Ui,b:Bounds,y:f32){
        if !self.opened{return}
        let p=ui.painter();
        let dur=self.snap.duration.unwrap_or(0.);let pos=self.seek.position(self.intent.start);
        let margin=if dur>=3600.{86.}else{71.};
        let r=rect(margin,y-22.,b.w-2.*margin,44.);
        let label=if dur>0.{time(dur)}else if self.title.kind=="tv"{"Live".into()}else{"--:--".into()};
        p.text(pos2(19.,y),Align2::LEFT_CENTER,time(pos),medium(14.),if self.seek.active(){ACCENT}else{FG});
        p.text(pos2(b.w-19.,y),Align2::RIGHT_CENTER,label,medium(14.),FG);
        if dur<=0.{p.rect_filled(rect(r.left(),y-1.,r.width(),2.),1,ACCENT);return}
        let resp=ui.interact(r,ui.make_persistent_id("seek"),Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        resp.widget_info(||WidgetInfo::slider(true,pos,"Playback position in seconds"));
        let target=adjustment(ui,&resp,pos,dur,10.,60.);
        if let Some(t)=target{self.seek.preview(t,dur);self.commit()}
        focus::register("timeline",&resp);
        let x_for=|t:f64|r.left()+r.width()*(t/dur).clamp(0.,1.)as f32;
        let t_for=|x:f32|((x-r.left())/r.width()).clamp(0.,1.)as f64*dur;
        let pointer=resp.interact_pointer_pos().map(|pt|t_for(pt.x));
        if (resp.is_pointer_button_down_on()||resp.dragged()||resp.clicked())&&let Some(t)=pointer{
            self.seek.preview(t,dur);self.wake()
        }
        if resp.clicked()||resp.drag_stopped(){self.commit()}
        if resp.has_focus(){outline(p,r.expand2(vec2(6.,-9.)),12)}
        let thickness=if resp.hovered()||self.seek.active(){7.}else{4.};
        let track=rect(r.left(),y-0.5*thickness,r.width(),thickness);
        p.rect_filled(track,3,Color32::from_white_alpha(82));
        if self.snap.cache_end>pos{
            p.rect_filled(rect(track.left(),track.top(),x_for(self.snap.cache_end)-r.left(),thickness),3,Color32::from_white_alpha(115));
        }
        let x=x_for(pos);
        p.rect_filled(rect(track.left(),track.top(),x-r.left(),thickness),3,ACCENT);
        let mut last=track.left()-2.;
        for c in self.chapters.marks(){
            let notch=x_for(c.start_ms as f64/1000.);
            if notch-last<7.||track.right()-notch<5.{continue}
            last=notch;
            p.rect_filled(rect(notch-2.,track.top()-1.,4.,thickness+2.),1,Color32::from_black_alpha(200));
            p.rect_filled(rect(notch-0.7,track.top()-1.,1.4,thickness+2.),1,Color32::from_white_alpha(210));
        }
        p.circle_filled(pos2(x,y),if resp.hovered(){8.}else{6.},ACCENT);
        let preview=if self.seek.active(){Some(pos)}else{resp.hover_pos().map(|pt|t_for(pt.x))};
        if let Some(v)=preview{
            let mut text=time(v);
            if self.seek.active()&&b.w>520.{text.push_str("    Enter to seek    ·    Esc to cancel")}
            if let Some(chapter)=self.chapters.label(v){text.push_str("    ·    ");text.push_str(chapter)}
            let width=(p.layout_no_wrap(text.clone(),medium(14.),FG).size().x+24.).min((b.w-16.).max(1.));
            let x=x_for(v).clamp(width*0.5+6.,b.w-width*0.5-6.);
            let tag=Rect::from_center_size(pos2(x,y-36.),vec2(width,34.));
            p.rect_filled(tag,8,PANEL);line(p,tag.shrink2(vec2(12.,0.)),&text,medium(14.),FG);
        }
    }
    fn episode_button(&self,ui:&Ui,area:Rect,previous:bool)->Option<usize>{
        let (id,name,symbol,target)=if previous{
            ("player-previous","Previous episode",Icon::SkipPrevious,self.prev_ep)
        }else{
            ("player-next","Next episode",Icon::SkipNext,self.next_ep)
        };
        let Some(i)=target else{
            // Keep Play in place at both ends. Unavailable actions are not tab stops.
            icon(ui.painter(),area.center(),19.,Color32::from_white_alpha(88),symbol);
            return None
        };
        let name=kinno_windows::translation::label(name);
        let label=format!("{name} · {}",self.title.episodes[i].label());
        click(ui,id,area,&label,symbol,false,Tone::Quiet).then_some(i)
    }
    fn toolbar(&mut self,ui:&Ui,b:Bounds,store:&mut Store)->Exit{
        let p=ui.painter();let w=b.w;let h=b.h;let pip=self.pip.is_some();
        if !pip{
            if click(ui,"back",rect(12.,12.,44.,44.),"Back",Icon::Back,false,Tone::Glass){return self.close(ui.ctx(),store)}
            let extra=if w>=600.{52.}else{0.};
            if extra>0.&&click(ui,"pip-direct",rect(w-110.,12.,44.,44.),"Picture in picture",Icon::Pip,false,Tone::Glass){
                self.toggle_pip(ui.ctx());return Exit::Stay
            }
            if !self.intent.paused||Pref::PauseCard.on(store.data()){
                line(p,rect(69.,12.,w-143.-extra,25.),&self.title.name,bold(19.),FG);
                let ep=self.episode();
                let second=if let Some(stream)=self.peer.as_ref().filter(|_|!kinno_windows::peer::Settings::from(&store.data().active().settings).hide_stats){
                    let transfer=stream.stats();
                    format!("{} peers   ·   ↓ {}/s   ·   ↑ {}/s",transfer.peers,crate::offline::amount(transfer.download_rate),crate::offline::amount(transfer.upload_rate))
                }else if let Some(label)=self.chapters.subtitle(self.intent.start){
                    if ep.number>0{format!("{}   ·   {label}",ep.code())}else{label.into()}
                }else if ep.number>0{ep.label()}else{self.sources[self.index].name.clone()};
                let meta=rect(69.,37.,w-143.-extra,22.);
                describe(ui,meta,&second,false);
                line(p,meta,&second,medium(14.),FG);
                if Pref::BadgePlayer.on(store.data())&&h>=350.&&self.snap.loaded{
                    let (width,height)=self.snap.video_size;
                    let facts=format!("{width}x{height} {height}p {}",self.snap.codec);
                    let tags=self.badges.playing(self.index,&self.sources[self.index],facts);
                    if !tags.is_empty(){
                        let area=rect(69.,66.,w-92.,24.);
                        crate::badges::strip(p,area,tags,true);
                        describe(ui,area,&tags.join(", "),false);
                    }
                }
            }
            if click(ui,"full",rect(w-58.,12.,44.,44.),if self.fullscreen{"Exit full screen"}else{"Full screen"},if self.fullscreen{Icon::Small}else{Icon::Full},false,Tone::Glass){self.full(ui.ctx())}
        }else{
            let r=rect(0.,0.,w-64.,44.);
            if ui.interact(r,ui.make_persistent_id("move"),Sense::drag()).drag_started(){ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag)}
            if click(ui,"restore",rect(w-53.,6.,44.,44.),"Restore window",Icon::Full,false,Tone::Glass){self.toggle_pip(ui.ctx());return Exit::Stay}
        }
        // libmpv paints cues into the video texture. Keep the transport
        // scrim below them, including while a paused frame is on screen.
        let shade=if self.snap.sub.is_some(){32.}else if pip{48.}else{104.};
        let (rail,edge)=if focus::contrast(){(210,234)}else{(150,176)};
        let rail=Color32::from_black_alpha(rail);
        fade(p,rect(0.,h-98.-shade,w,shade),CLEAR,rail,true);
        fade(p,rect(0.,h-98.,w,98.),rail,Color32::from_black_alpha(edge),true);
        self.timeline(ui,b,h-90.);
        let episodes=matches!(self.title.kind.as_str(),"series"|"show"|"tvshow")&&!self.party.active();
        let offset=if episodes{88.}else{0.};
        let wide=w>=834.+offset;
        let bw=if wide{110.}else if w<360.||episodes&&w<520.{44.}else{49.};
        let n=if self.title.kind=="tv"||self.is_trailer(){3.}else{5.};
        let left=w-13.-n*bw;
        if episodes&&let Some(i)=self.episode_button(ui,rect(13.,h-61.,44.,44.),true){
            return self.advance(ui.ctx(),store,i,true)
        }
        let r=rect(13.+offset*0.5,h-65.,52.,52.);let paused=self.intent.paused;
        let play=hit(ui,"pause",r,if paused{"Play"}else{"Pause"},None);
        button_face(p,r.shrink(5.),&play,Tone::Primary,21);
        icon(p,r.center(),21.,INK,if paused{Icon::Play}else{Icon::Pause});
        if play.has_focus(){outline(p,r.shrink(3.),23)}
        if play.clicked(){self.pause()}
        if episodes&&let Some(i)=self.episode_button(ui,rect(r.right(),h-61.,44.,44.),false){
            return self.advance(ui.ctx(),store,i,true)
        }
        if self.title.kind=="tv"&&!self.party.active(){
            for (i,(id,label,dir,ico)) in [("channel-prev","Previous channel",-1,Icon::Back),("channel-next","Next channel",1,Icon::Next)].into_iter().enumerate(){
                if click(ui,id,rect(70.+i as f32*48.,h-61.,47.,44.),label,ico,false,Tone::Quiet){self.channel_step=Some(dir)}
            }
        }else if pip||w>=466.&&left>=168.+offset{
            for (i,(id,label,amount)) in [("minus-ten","Back 10 seconds",-10.),("plus-ten","Forward 10 seconds",10.)].into_iter().enumerate(){
                if click(ui,id,rect(70.+offset+i as f32*49.,h-61.,49.,44.),label,if i==0{Icon::Rewind}else{Icon::Forward},false,Tone::Quiet){self.step(amount,true)}
            }
        }
        if pip{
            if click(ui,"mute",rect(w-64.,h-61.,46.,44.),if self.intent.muted{"Unmute"}else{"Mute"},if self.intent.muted{Icon::Muted}else{Icon::Volume},false,Tone::Quiet){self.mute()}
            return Exit::Stay
        }
        if left>238.+offset{
            let label=if self.intent.muted{"Unmute"}else{"Mute"};
            if click(ui,"mute",rect(177.+offset,h-61.,44.,44.),label,if self.intent.muted{Icon::Muted}else{Icon::Volume},false,Tone::Quiet){self.mute()}
            if left>361.+offset{self.level(ui,rect(223.+offset,h-61.,(left-296.-offset).min(121.),44.))}
        }
        for (n,(menu,sym)) in [(Menu::More,Icon::More),(Menu::Audio,Icon::Audio),(Menu::Captions,Icon::Cc),(Menu::Sources,Icon::Sources),(Menu::Party,Icon::Party)].into_iter().enumerate(){
            if (self.title.kind=="tv"||self.is_trailer())&&matches!(menu,Menu::Sources|Menu::Party){continue}
            let label=if menu==Menu::Party{"Party"}else{menu.title()};
            if menu==Menu::Party&&self.party.room.as_ref().is_some_and(|r|r.unread>0||!r.connected){
                p.circle_filled(pos2(w-26.-n as f32*bw,h-53.),4.,FOCUS);
            }
            if click(ui,menu.id(),rect(w-13.-(n+1)as f32*bw,h-61.,bw,44.),label,sym,wide,Tone::Quiet){self.open_menu(menu)}
        }
        Exit::Stay
    }
}


impl Player{
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,runtime:Option<&Result<Engine>>,brand:&Brand,art:&mut crate::art::Art)->Exit{
        let b=Bounds::get(ui);let ctx=ui.ctx();
        let input=ctx.input(|i|i.events.iter().any(|e|matches!(e,Event::PointerMoved(_)|Event::PointerButton{..}|Event::Key{..}|Event::MouseWheel{..}|Event::Text(_)|Event::AccessKitActionRequest(_))));
        if input{
            // Incidental mouse motion, key repeats and accessibility focus
            // changes are not proof someone is still watching.
            if self.watch_prompt.is_none()&&ctx.input(|i|i.events.iter().any(|e|matches!(e,
                Event::PointerButton{pressed:true,..}|Event::Key{pressed:true,repeat:false,..}|
                Event::MouseWheel{..}|Event::AccessKitActionRequest(accesskit::ActionRequest{action:accesskit::Action::Click,..})
            ))){self.unattended=0}
            if self.hidden&&ctx.input(|i|i.events.iter().any(|e|matches!(e,Event::Key{pressed:true,..}))){focus::request("pause")}
            self.wake()
        }
        let block_click=self.hold_input(ctx,store.data());
        let event=self.shortcuts(ui,store);
        if !matches!(event,Exit::Stay){return event}
        self.tick(store,runtime,b,ctx);
        if let Some(Err(message))=runtime{return self.engine_error(ui,b,store,message)}
        self.caption_tick(ctx,store.data());
        self.party_tick(ctx,store.data());
        self.chapter_tick(ctx,store.data());
        self.guide_tick(ctx,store.data());
        if Pref::BadgePlayer.on(store.data()){self.badges.refresh(ctx,store.data().active(),&self.pool)}
        if self.party.account{self.party.account=false;if let Exit::Back=self.close(ctx,store){return Exit::Account}}
        if self.party.exit&&!self.party.active(){
            self.party.exit=false;
            let exit=self.close(ctx,store);
            if self.party.close_app&&matches!(exit,Exit::Back){ctx.send_viewport_cmd(ViewportCommand::Close)}
            return exit
        }
        let p=ui.painter();
        p.rect_filled(ui.max_rect(),0,Color32::BLACK);
        ctx.request_repaint_after(Duration::from_millis(if self.opened{170}else{70}));
        let idle=self.last_input.elapsed()>Duration::from_secs_f32(3.5)&&self.menu.is_none()&&!self.seek.active()&&!self.intent.paused;
        self.hidden=idle&&self.opened&&self.error.is_none()&&!self.ended&&self.save_error.is_none();
        if let Some(session)=&self.session{
            let pos=self.caption_position(b);
            if pos!=self.last_pos{session.property("sub-pos",pos);self.last_pos=pos;}
            if self.menu==Some(Menu::Party){
                let panel=self.menu_bounds(Menu::Party,b);
                let size=if b.w>=800.{vec2(panel.left()-10.,b.h)}else{vec2(b.w,b.h-panel.bottom()-10.)};
                session.paint_region(ui,size)
            }else{session.paint(ui)}
        }
        if let Some(msg)=&self.save_error{
            let mut exit=Exit::Stay;
            ui.painter().rect_filled(ui.max_rect(),0,BG);
            let width=b.inner().min(546.);
            let top=((b.h-174.)*0.44).max(12.);
            vertical(ui,"save-error",rect((b.w-width)*0.5,top,width,b.h-top-8.),|ui|{
                let title=slot(ui,44.);
                describe(ui,title,"Changes couldn’t be saved",true);
                line(ui.painter(),title,"Changes couldn’t be saved",bold(23.),FG);
                note(ui,msg,ERROR);
                ui.add_space(10.);
                let r=slot(ui,58.);
                if text_button(ui,"retry-save",rect(r.left(),r.top(),98.,46.),"Retry",Tone::Primary){exit=Exit::Choose(self.title.key(),self.ep)}
                if text_button(ui,"leave",rect(r.left()+110.,r.top(),188.,46.),"Leave without saving",Tone::Neutral){exit=Exit::Back}
            });
            if matches!(exit,Exit::Choose(..)){
                self.retry_save(store);
                return Exit::Stay
            }
            return exit
        }
        if self.menu==Some(Menu::Party){self.menu_panel(ui,b,store);return Exit::Stay}
        if !self.checked_next&&self.opened&&self.next_ep.is_none()&&!self.shuffled&&!self.party.active(){
            self.checked_next=true;
            self.successor=crate::connections::successor::Query::start(ctx,&self.pool,store.data(),&self.title);
        }
        // A partial history listing can gain a playable neighbour before the credits.
        if self.successor.is_some()&&!self.party.active()&&self.owns_playback(store.data()){
            match crate::connections::successor::Query::poll(&mut self.successor,store){
                Ok(true)=>{
                    let d=store.data();
                    if let Some(title)=crate::browse::find(d,&self.title.key())
                        &&title.episodes.get(self.ep).is_some_and(|e|e.id==self.episode().id){
                        self.title=title.clone();
                        let deck=self.take_deck().unwrap_or_default();
                        self.plan_next(d,deck);
                        if self.ended&&self.next_ep.is_some(){focus::request("next-episode")}
                    }
                }
                Err(message)=>self.warning=Some(message),
                _=>{}
            }
        }
        self.preload(ctx,store.data());
        if self.waiting{return self.wait_for_next(ui,b,store)}
        if let Some((next,auto))=self.request_episode.take(){return self.advance(ctx,store,next,auto)}
        if self.ended&&!self.next_dismissed&&!self.party.active()&&Pref::Next.on(store.data())
            &&self.slot==store.data().active_slot&&let Some(next)=self.next_ep{
            return self.autoplay(ui,b,store,next)
        }
        if self.error.is_some()||self.ended{return self.recovery(ui,b,store)}
        let opening=!self.opened&&Pref::Loading.on(store.data())&&self.menu.is_none()&&self.pip.is_none();
        if opening{
            let screen=ui.max_rect();
            art.hero(p,screen,&self.title);
            fade(p,screen,Color32::from_black_alpha(126),Color32::from_black_alpha(230),true);
        }
        // Register the background first. Hit testing follows widget order,
        // so the episode actions and their close button must come after it.
        if self.menu.is_none(){
            let area=if self.hidden{ui.max_rect()}else{rect(0.,65.,b.w,b.h-184.)};
            let surf=ui.interact(area,ui.make_persistent_id("surface"),Sense::click());
            surf.widget_info(||WidgetInfo::labeled(WidgetType::Button,true,format!("{}, {}",if self.intent.paused{"Play"}else{"Pause"},self.title.name)));
            self.hold_surface(ui,&surf,store.data());
            if !block_click{
                if surf.double_clicked(){self.full(ctx)}else if surf.clicked(){self.pause()}
            }
        }
        if !self.hidden&&self.pip.is_none()&&self.menu.is_none(){
            fade(p,rect(0.,0.,b.w,52.),Color32::from_black_alpha(228),Color32::from_black_alpha(154),true);
            fade(p,rect(0.,52.,b.w,66.),Color32::from_black_alpha(154),CLEAR,true);
        }
        let segment=self.skip_controls(ui,b);
        if !segment&&self.opened&&!self.next_dismissed&&!self.seek.active()&&self.menu.is_none()&&self.pip.is_none()
            &&self.next_prompt(store.data())
            &&let Some(next)=self.next_ep{
            let btn=rect(b.w-235.,72.,160.,48.);
            let label=if self.shuffled{format!("Next {}",self.title.episodes[next].code())}else{"Next episode".into()};
            if click(ui,"next-episode",btn,&label,if self.shuffled{Icon::Shuffle}else{Icon::Next},true,Tone::Primary){
                return self.advance(ctx,store,next,true)
            }
            if click(ui,"cancel-next",rect(btn.right()+7.,btn.top(),46.,46.),"Stay on this video",Icon::Close,false,Tone::Glass){
                self.next_dismissed=true;self.upcoming=None;
            }
        }
        if opening{
            let text=if !Pref::LoadingDetail.on(store.data()){"Loading…"}else if runtime.is_none(){"Preparing player…"}else if self.recovery.pending(){"Reconnecting…"}else if self.attempt>0{"Trying the next source…"}else{"Opening video…"};
            let center=ui.max_rect().center();
            let scale=((b.h-136.)/230.).clamp(0.53,1.);
            brand.loading(p,center,scale);
            describe(ui,Rect::from_center_size(center,vec2(244.,36.)),text,false);
            p.text(center,Align2::CENTER_CENTER,text,medium(18.),FG);
        }
        if self.opened&&self.snap.buffering&&Pref::LoadingDetail.on(store.data()){
            let r=Rect::from_center_size(ui.max_rect().center(),vec2(164.,50.));p.rect_filled(r,23,EDGE);p.text(r.center(),Align2::CENTER_CENTER,"Buffering…",medium(16.),FG);
        }
        if self.menu.is_none(){
            self.guide_card(ui,b,store.data());
            self.hold_indicator(ui,b);
            if self.hidden{ctx.set_cursor_icon(CursorIcon::None);return Exit::Stay}
            if let Some(warning)=&self.warning{
                let next=segment||self.next_ep.is_some()&&!self.next_dismissed&&self.next_prompt(store.data());
                line(p,rect(20.,72.,b.w-if next{265.}else{40.},28.),warning,medium(15.),ERROR)
            }
            self.toolbar(ui,b,store)
        }else{
            self.menu_panel(ui,b,store);Exit::Stay
        }
    }
    pub(super) fn open_episode(&mut self,store:&mut Store,i:usize,auto:bool)->Exit{
        if self.party.active(){self.next_dismissed=true;self.confirm_party_exit(false);return Exit::Stay}
        if self.title.episodes.get(i).is_none_or(|e|e.unavailable){return Exit::Stay}
        if let Err(e)=self.save(store,false){self.failed_save(e);return Exit::Stay}
        let d=store.data();
        let sources=selection::choices(d,&self.title,i);
        let group=self.sources[self.index].group.as_str();
        let order=selection::automatic_for(d,&self.title,&self.title.episodes[i],&sources,auto.then_some(group));
        if order.is_empty(){return Exit::Choose(self.title.key(),i)}
        match Self::new(d,&self.title,i,sources,order,self.intent.muted,self.pool.clone()){
            Ok(mut next)=>{
                next.unattended=self.unattended;
                next.guide.cache=self.guide.cache.clone();
                next.plan_next(d,self.take_deck().unwrap_or_default());
                next.fullscreen=self.fullscreen;next.pip=self.pip;next.intent.volume=self.intent.volume;
                // Only explicit choices carry to another episode. Its own timing wins.
                self.finish_tracking(store);
                self.session.take();*self=next;focus::request("pause");
                Exit::Stay
            }
            Err(e)=>{self.error=Some(e);Exit::Stay}
        }
    }
    fn engine_error(&mut self,ui:&mut Ui,b:Bounds,store:&mut Store,message:&str)->Exit{
        ui.painter().rect_filled(ui.max_rect(),0,BG);
        let width=b.inner().min(546.);
        let top=((b.h-242.)*0.42).max(12.);
        let mut exit=Exit::Stay;
        vertical(ui,"runtime-error",rect((b.w-width)*0.5,top,width,b.h-top-8.),|ui|{
            let title=slot(ui,44.);
            let label=if self.engine_checks>0{"Still unavailable"}else{"Player unavailable"};
            describe(ui,title,label,true);
            line(ui.painter(),title,label,bold(28.),FG);
            let key=slot(ui,36.);
            let ep=self.episode().label();
            let name=if self.title.kind=="series"{format!("{}   ·   {ep}",self.title.name)}else{self.title.name.clone()};
            let at=time(self.intent.start);
            describe(ui,key,&format!("{name}, {at}"),false);
            line(ui.painter(),rect(key.left(),key.top(),key.width()-80.,key.height()),&name,medium(16.),DIM);
            ui.painter().text(key.right_center()-vec2(6.,0.),Align2::RIGHT_CENTER,at,medium(16.),FG);
            let problem=message.strip_suffix(" Restore the bundled version.").unwrap_or(message);
            #[cfg(windows)]
            if problem.contains("libmpv-2.dll"){note(ui,problem,FG)}
            else{note(ui,&format!("{problem} Restore libmpv-2.dll from the original Kinno package."),FG)}
            #[cfg(target_os = "macos")]
            if problem.contains("Restore the complete app"){note(ui,problem,FG)}
            else{note(ui,&format!("{problem} Restore the complete Kinno app from the disk image."),FG)}
            let r=slot(ui,70.);
            if click(ui,"check-engine",rect(r.left()+2.,r.top()+10.,158.,48.),"Check again",Icon::Retry,true,Tone::Primary){
                self.engine_checks=self.engine_checks.saturating_add(1);
                self.error=None;self.started=Instant::now();self.wake();
                exit=Exit::ReloadEngine;
            }
            if click(ui,"back",rect(r.left()+172.,r.top()+10.,102.,48.),"Back",Icon::Back,true,Tone::Neutral){exit=self.close(ui.ctx(),store)}
        });
        exit
    }
    fn recovery(&mut self,ui:&mut Ui,b:Bounds,store:&mut Store)->Exit{
        if click(ui,"back",rect(b.side,16.,94.,45.),"Back",Icon::Back,true,Tone::Neutral){return self.close(ui.ctx(),store)}
        let mut exit=Exit::Stay;let w=b.inner().min(585.);
        vertical(ui,"recovery",rect((b.w-w)/2.,74.,w,b.h-86.),|ui|{
            let r=slot(ui,52.);
            line(ui.painter(),r,if self.ended{"Finished"}else{"Playback stopped"},bold(26.),FG);
            note(ui,&format!("{}    ·    {}",self.episode().label(),time(self.intent.start)),DIM);
            if let Some(error)=&self.error{note(ui,error,ERROR)}
            let next=self.next_ep.filter(|_|self.ended);
            if let Some(i)=next{
                let label=self.title.episodes[i].label();
                let r=slot(ui,60.);
                if click(ui,"next-episode",rect(r.left(),r.top()+4.,194.,49.),"Next episode",
                    if self.shuffled{Icon::Shuffle}else{Icon::Next},true,Tone::Primary){
                    exit=self.advance(ui.ctx(),store,i,true);
                    return
                }
                if r.width()>=420.{
                    let info=rect(r.left()+210.,r.top(),r.width()-210.,58.);
                    describe(ui,info,&label,false);
                    line(ui.painter(),info,&label,medium(16.),FG);
                }else{note(ui,&label,FG)}
            }else if self.ended&&self.successor.is_some(){note(ui,"Checking for the next episode…",DIM)}
            let r=slot(ui,66.);
            let reselect=self.peer.as_ref().is_some_and(|p|self.ended||p.terminal_error().is_some());
            if !reselect&&click(ui,if self.ended{"replay"}else{"retry-source"},rect(r.left(),r.top()+7.,116.,47.),if self.ended{"Replay"}else{"Retry"},Icon::Retry,true,if next.is_some(){Tone::Neutral}else{Tone::Primary}){
                if let Err(e)=self.transport.explicit_retry(store.data().active()){self.error=Some(e);return}
                if self.ended{self.chapters.restart();self.intent.start=0.;self.intent.paused=false;}
                self.select(self.index);
                self.refresh_trailer(ui.ctx(),store.root());
            }
            let label=match self.title.kind.as_str(){"tv"=>"Channels","trailer" if self.ended=>"Back to details","trailer"=>"More options",_=>"Choose source"};
            if text_button(ui,"choose",rect(r.left()+if reselect{0.}else{126.},r.top()+7.,166.,47.),label,if reselect&&next.is_none(){Tone::Primary}else{Tone::Neutral}){
                if self.title.kind=="tv"||self.is_trailer()&&self.ended{exit=Exit::Back}
                else{match self.save(store,false){
                    Ok(())=>exit=Exit::Choose(self.title.key(),self.ep),
                    Err(e)=>self.failed_save(e),
                }}
            }
            if next.is_none()&&self.sources.len()>1{
                caption(ui,"Try another source");
                let mut select=None;
                for (n,item) in self.sources.iter().enumerate().filter(|(i,_)|*i!=self.index){
                    let r=slot(ui,72.);
                    if row(ui,&format!("backup-{n}"),r,&item.name,&item.detail,Some(Icon::Play),None).clicked(){select=Some(n)}
                }
                if let Some(n)=select{self.select(n)}
            }
        });
        exit
    }
}

