//! Keep the transient rate on the current player. A new video, menu or lost
//! capture restores the original transport and consumes the corresponding up.
use super::*;
use kinno_windows::hold::{Action,Input,Settings,State};

impl Player{
    fn hold_ready(&self)->bool{
        self.opened&&self.session.is_some()&&!self.ended&&self.error.is_none()&&self.save_error.is_none()
            &&self.pip.is_none()&&self.menu.is_none()&&!self.waiting&&!self.seek.active()
            &&!self.party.active()&&self.title.kind!="tv"
    }
    fn apply_hold(&mut self,action:Action){
        let (Action::Start(state)|Action::Restore(state))=action else{return};
        // Pause before restoring a non-default rate. Set the requested rate
        // before a temporary unpause so audio never bursts at the old speed.
        if let Some(session)=&self.session{
            if state.paused{session.pause(true)}
            session.property("speed",state.speed);
            if !state.paused&&self.intent.paused{session.pause(false)}
        }
        self.intent.speed=state.speed;
        self.intent.paused=state.paused;
        self.last_motion=Instant::now();
        self.wake()
    }
    pub(super) fn cancel_hold(&mut self){
        let action=self.hold.cancel();
        self.apply_hold(action);
    }
    fn press_hold(&mut self,d:&Data,now:Instant,input:Input,repeat:bool)->Action{
        let settings=Settings::parse(Pref::HoldSpeed.saved(d),Pref::HoldRate.saved(d))
            .unwrap_or(Settings{enabled:false,..Default::default()});
        let before=State{speed:self.intent.speed,paused:self.intent.paused};
        self.hold.press(now,input,repeat,before,settings,!self.hold_ready())
    }
    /// Reserve Space only on the video. Buttons inside menus keep normal
    /// keyboard activation. Keep the native release, including fast tap pairs.
    pub(super) fn hold_input(&mut self,ctx:&Context,d:&Data)->bool{
        let now=Instant::now();
        if !self.hold_ready(){self.cancel_hold()}
        let take_space=self.menu.is_none()&&self.error.is_none()&&self.save_error.is_none()&&!self.ended&&!self.waiting;
        let mut block_click=false;
        let mut pause=false;
        ctx.input_mut(|i|{
            i.events.retain(|event|{
                match *event{
                    Event::WindowFocused(false)=>self.cancel_hold(),
                    Event::PointerGone if self.hold.held_by_pointer()=>self.cancel_hold(),
                    Event::PointerMoved(p) if self.hold.held_by_pointer()=>{
                        let action=self.hold.moved(p.x,p.y);
                        self.apply_hold(action);
                    }
                    Event::PointerButton{button:PointerButton::Primary,pressed:false,pos,..}=>{
                        let action=self.hold.release(now,Input::Pointer(pos.x,pos.y));
                        block_click=matches!(action,Action::Consume|Action::Restore(_));
                        self.apply_hold(action);
                    }
                    Event::Key{key:Key::Space,pressed,repeat,modifiers,..} if take_space&&(!pressed||modifiers.is_none())=>{
                        let action=if pressed{
                            self.press_hold(d,now,Input::Space,repeat)
                        }else{self.hold.release(now,Input::Space)};
                        if matches!(action,Action::Tap)||action==Action::Pass&&pressed&&!repeat{pause=!pause}
                        self.apply_hold(action);
                        return false
                    }
                    Event::Key{pressed:true,..}|Event::MouseWheel{..}|Event::PointerButton{button:PointerButton::Extra1,pressed:true,..}=>self.cancel_hold(),
                    _=>{}
                }
                true
            });
            if self.hold.held_by_pointer()&&!i.pointer.primary_down()||self.hold.held_by_space()&&!i.key_down(Key::Space){
                self.cancel_hold()
            }
        });
        if pause{self.pause()}
        let action=self.hold.tick(now);
        self.apply_hold(action);
        if let Some(delay)=self.hold.remaining(now){ctx.request_repaint_after(delay)}
        block_click
    }
    pub(super) fn hold_surface(&mut self,ui:&Ui,surface:&Response,d:&Data){
        if !self.hold_ready()||!surface.is_pointer_button_down_on(){return}
        let start=ui.input(|i|i.pointer.primary_pressed().then(||i.pointer.press_origin()).flatten());
        if let Some(p)=start{
            let now=Instant::now();
            let action=self.press_hold(d,now,Input::Pointer(p.x,p.y),false);
            self.apply_hold(action);
            if let Some(delay)=self.hold.remaining(now){ui.ctx().request_repaint_after(delay)}
        }
    }
    pub(super) fn hold_indicator(&self,ui:&Ui,b:Bounds){
        if !self.hold.active(){return}
        let rate=format!("{}×",self.intent.speed);
        let label=format!("Temporary speed {rate}. Release to restore.");
        let width=(ui.painter().layout_no_wrap(rate.clone(),bold(18.),FG).size().x+65.).max(93.);
        let y=if self.hidden{37.}else if b.w<720.{b.h*0.46}else{96.};
        let r=Rect::from_center_size(pos2(b.w*0.5,y),vec2(width,42.));
        let p=ui.painter();
        p.rect_filled(r,21,Color32::from_black_alpha(218));
        p.rect_stroke(r,21,Stroke::new(1.,Color32::from_white_alpha(78)),StrokeKind::Inside);
        for x in [15.,23.]{
            let c=r.left_center()+vec2(x,0.);
            p.add(Shape::convex_polygon(vec![c+vec2(0.,-6.),c+vec2(8.,0.),c+vec2(0.,6.)],ACCENT,Stroke::NONE));
        }
        line(p,rect(r.left()+43.,r.top(),r.width()-46.,42.),&rate,bold(18.),FG);
        describe(ui,r,&label,false)
    }
}
