//! Preloading resolves metadata only. Opening the next URL waits for
//! activation or EOF. One set of requests follows the picker on handoff.
use super::*;
use crate::sourcing::Lookup;
impl Player {
    pub(super) fn exit_prompt(&mut self,ctx:&Context,store:&mut Store)->Exit{
        self.watch_prompt=None;
        self.next_dismissed=true;
        self.close(ctx,store)
    }
    // Only committed EOF can initiate an unattended switch. Waiting for a
    // source retries advance(), never this method, so it counts just once.
    pub(super) fn autoplay(&mut self,ui:&Ui,b:Bounds,store:&mut Store,i:usize)->Exit{
        let ctx=ui.ctx();
        if self.unattended<3||!Pref::StillWatching.on(store.data()){
            self.unattended=self.unattended.saturating_add(1);
            return self.advance(ctx,store,i,true)
        }
        let start=self.watch_prompt.get_or_insert_with(||{
            focus::request("watch-continue");
            Instant::now()
        });
        let left=60u64.saturating_sub(start.elapsed().as_secs());
        if left==0{return self.exit_prompt(ctx,store)}
        let compact=b.h<215.||b.w<440.;
        let r=Rect::from_center_size(ui.max_rect().center(),vec2(b.inner().min(510.),if compact{158.}else{193.}));
        let p=ui.painter();
        p.rect_filled(r,20,SIDE);
        p.rect_stroke(r,20,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
        let a=r.shrink(if compact{12.}else{20.});
        let top=rect(a.left(),a.top(),a.width(),30.);
        let title="Are you still watching?";
        describe(ui,top,title,true);
        line(p,top,title,bold(if compact{20.}else{23.}),FG);
        let label=format!("Up next · {}",self.title.episodes[i].label());
        let detail=rect(a.left(),a.top()+32.,a.width(),22.);
        describe(ui,detail,&label,false);line(p,detail,&label,medium(16.),FG);
        let timer=format!("Player closes in {left} s");
        let time=detail.translate(vec2(0.,23.));
        describe(ui,time,&timer,false);line(p,time,&timer,body(15.),DIM);
        let width=(a.width()-10.)*0.5;
        if text_button(ui,"watch-continue",rect(a.left(),a.bottom()-47.,width,46.),"Continue",Tone::Primary){
            self.watch_prompt=None;
            self.unattended=0;
            return self.advance(ctx,store,i,true)
        }
        if text_button(ui,"watch-exit",rect(a.right()-width,a.bottom()-47.,width,46.),"Exit player",Tone::Neutral){
            return self.exit_prompt(ctx,store)
        }
        Exit::Stay
    }
    pub fn take_lookup(&mut self,i:usize)->Option<Lookup>{
        self.upcoming.take().filter(|(n,_)|*n==i).map(|v|v.1)
    }
    fn search(&mut self,ctx:&Context,d:&Data,i:usize){
        if self.upcoming.as_ref().is_none_or(|(n,_)|i!=*n){
            self.upcoming=Some((i,Lookup::begin(ctx,&self.pool,d,&self.title,i)));
        }
        if let Some((_,lookup))=&mut self.upcoming{lookup.poll(ctx,&self.pool,d);}
    }
    pub(super) fn preload(&mut self,ctx:&Context,d:&Data){
        if self.waiting||self.next_dismissed||self.party.active()||!self.opened
            ||self.ended||self.error.is_some()||self.seek.active()||self.slot!=d.active_slot{return}
        let Some(i)=self.next_ep else{return};
        let duration=self.snap.duration.unwrap_or_default();
        if !selection::preload(d,self.intent.start,duration){return}
        if self.upcoming.is_none()&&selection::choices(d,&self.title,i).iter().any(|s|s.provider=="offline"&&s.available()){
            self.upcoming=Some((i,Lookup::default()));
            return
        }
        self.search(ctx,d,i);
    }
    pub(super) fn advance(&mut self,ctx:&Context,store:&mut Store,i:usize,auto:bool)->Exit{
        if self.party.active(){self.next_dismissed=true;self.confirm_party_exit(false);return Exit::Stay}
        let Some(ep)=self.title.episodes.get(i).filter(|e|!e.unavailable)else{return Exit::Stay};
        let d=store.data();
        if d.active_slot!=self.slot{return Exit::Stay}
        let key=self.title.episode_key(ep);
        let direct=ep.sources.iter().any(|s|!s.uri.is_empty())
            ||d.active().downloads.iter().any(|item|item.matches(&self.title,ep)&&item.local().is_some());
        if auto&&!direct{
            self.search(ctx,d,i);
            if let Some((_,lookup))=&self.upcoming{
                let group=self.sources[self.index].group.as_str();
                let ep=&self.title.episodes[i];
                let matched=selection::automatic_for(d,&self.title,ep,&lookup.items,Some(group)).first().copied();
                let preferred=selection::preferred(d,&self.title,ep,&lookup.items,Some(group));
                if lookup.busy()&&(!lookup.ready(ctx,d)||matched.is_none())&&!preferred{
                    if !self.waiting{
                        self.waiting=true;self.wake();focus::request("cancel-switch");
                        ctx.request_repaint();
                    }
                    return Exit::Stay
                }
                store.streams(key,lookup.items.clone());
            }
        }else if let Some((n,lookup))=&self.upcoming&&*n==i&&!lookup.items.is_empty(){
            store.streams(key,lookup.items.clone());
        }
        self.waiting=false;
        self.open_episode(store,i,auto)
    }
    pub(super) fn cancel_upcoming(&mut self){
        self.next_dismissed=true;self.upcoming=None;self.waiting=false;
        self.wake();focus::request(if self.ended{"replay"}else{"pause"})
    }
    pub(super) fn wait_for_next(&mut self,ui:&Ui,b:Bounds,store:&mut Store)->Exit{
        let Some((i,_))=&self.upcoming else{self.cancel_upcoming();return Exit::Stay};
        let i=*i;
        let p=ui.painter();
        let w=b.inner().min(510.);
        let r=Rect::from_center_size(ui.max_rect().center(),vec2(w,175.));
        p.rect_filled(ui.max_rect(),0,Color32::from_black_alpha(115));
        p.rect_filled(r,20,SIDE);
        p.rect_stroke(r,20,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
        let a=r.shrink(20.);
        let top=rect(a.left(),a.top(),a.width(),32.);
        let title=format!("Finding sources for {}",self.title.episodes[i].code());
        describe(ui,top,&title,true);line(p,top,&title,bold(21.),FG);
        let name=&self.title.episodes[i].title;
        describe(ui,top.translate(vec2(0.,33.)),name,false);
        line(p,top.translate(vec2(0.,33.)),name,body(16.),DIM);
        let bw=(a.width()-10.)*0.5;
        if text_button(ui,"cancel-switch",rect(a.left(),a.bottom()-49.,bw,48.),"Stay here",Tone::Neutral){
            self.cancel_upcoming();return Exit::Stay
        }
        if text_button(ui,"pick-next-source",rect(a.right()-bw,a.bottom()-49.,bw,48.),"Choose source",Tone::Primary){
            if let Err(e)=self.save(store,false){self.failed_save(e);return Exit::Stay}
            if let Some((_,lookup))=&self.upcoming{
                store.streams(self.title.episode_key(&self.title.episodes[i]),lookup.items.clone());
            }
            return Exit::Choose(self.title.key(),i)
        }
        self.advance(ui.ctx(),store,i,true)
    }
}
