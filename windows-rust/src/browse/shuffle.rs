use super::*;
use crate::nav::Pick;
use kinno_windows::shuffle::{self as random,Deck};

#[derive(Default)]
pub struct Panel{
    previews:Deck,pub choice:Option<usize>,
    include:bool,
}
impl Panel{
    pub fn open(&mut self,d:&Data,key:&str){
        self.previews.clear_pick();
        self.include=find(d,key).and_then(|t|random::mode(d,t)).unwrap_or(false);
    }
    pub fn show(&mut self,ui:&mut Ui,art:&mut Art,d:&Data,key:&str)->Act{
        let Some(t)=find(d,key)else{return missing(ui)};
        if !Key::Shuffle.on(d){return Act::Back}
        let mut out=Act::Idle;
        let b=Bounds::get(ui);
        let profile=d.active();
        let enabled=random::mode(d,t).is_some();
        let index=self.previews.select(profile,t,self.include,None);
        self.choice=index;
        let episode=index.and_then(|i|t.episodes.get(i));
        let progress=episode.and_then(|e|t.episode_progress(profile,e));
        let watched=progress.is_some_and(|v|v.completed);
        let hidden=Key::Blur.on(d)&&!watched;
        let art_id=episode.map(|e|&e.art).filter(|a|!a.is_empty()&&!hidden).unwrap_or(&t.art);
        let p=ui.painter();
        let full=rect(0.,0.,b.w,b.h);
        art.paint(p,full,art_id,&t.name,0);
        fade(p,full,Color32::from_black_alpha(40),Color32::from_black_alpha(178),true);
        if b.w>=860.{
            let cover=rect(0.,0.,b.w*0.27,b.h);
            p.rect_filled(cover,0,BG);
            fade(p,rect(cover.right(),0.,b.w-cover.right(),b.h),BG,CLEAR,false)
        }
        else{p.rect_filled(full,0,Color32::from_black_alpha(135));}
        let w=b.inner().min(540.);
        let shift=if b.w<860.{(b.w-w)*0.5}else{b.side};
        if click(ui,"back",rect(shift,15.,96.,44.),"Back",Icon::Back,true,Tone::Glass){return Act::Back}
        let header=rect(shift+112.,15.,w-112.,44.);
        describe(ui,header,&t.name,true);
        line(p,header,&t.name,medium(17.),FG);
        let mut pin_again=false;
        let total=random::candidates(profile,t,true,None).len();
        let unseen=random::candidates(profile,t,false,None).len();
        let can_repeat=if self.include{total}else{unseen}>1;
        let short=b.h<600.;
        let top=if short{70.}else{(b.h*0.5-226.).max(85.)};
        vertical(ui,"shuffle-panel",rect(shift-4.,top,w+13.,b.h-top-5.),|ui|{
            let r=slot(ui,if short{42.}else{67.});
            line(ui.painter(),r,"Shuffle episodes",bold(if short{25.}else if w>=440.{37.}else{30.}),FG);
            describe(ui,r,"Shuffle episodes",true);
            let r=slot(ui,64.);
            let half=(r.width()-8.)*0.5;
            for (x,mode,id,text) in [
                (r.left(),false,"unwatched",format!("Unwatched  ·  {unseen}")),
                (r.left()+half+8.,true,"all-episodes",format!("All episodes  ·  {total}"))
            ]{
                let a=rect(x,r.top()+6.,half,48.);
                let active=mode==self.include;
                let icon=(active&&half>192.).then_some(Icon::Check);
                if button(ui,id,a,&text,icon,true,if active{Tone::Selected}else{Tone::Glass}).clicked()&&!active{
                    self.include=mode;
                    self.previews.clear_pick();
                    ui.ctx().request_repaint();
                }
            }
            if let Some(i)=index&&let Some(e)=episode{
                let at=progress.map_or(0.,Progress::resume);
                let status=if watched{"Watched".to_owned()}else if at>0.{format!("Paused at {}",time(at))}else{"Unwatched".to_owned()};
                let tag=format!("{}    ·    {status}",e.code());
                let r=slot(ui,if short{34.}else{58.});
                let label=rect(r.left(),r.bottom()-29.,r.width(),25.);
                line(ui.painter(),label,&tag,medium(16.),ACCENT);describe(ui,label,&tag,false);
                let r=slot(ui,if short{40.}else{52.});
                let title=if e.title.is_empty(){&t.name}else{&e.title};
                line(ui.painter(),r,title,bold(if w<430.{24.}else{30.}),FG);describe(ui,r,title,true);
                if hidden{note(ui,"Episode artwork hidden to avoid spoilers.",DIM)}
                else if !short&&!e.overview.is_empty(){
                    let r=slot(ui,52.);
                    paragraph(ui.painter(),r,&e.overview,body(16.),FG,2);
                    describe(ui,r,&e.overview,false);
                }
                ui.add_space(if short{6.}else{14.});
                let r=slot(ui,62.);
                let inline=r.width()>=480.&&can_repeat&&at<=0.;
                let w1=if !can_repeat{r.width().min(233.)}else if inline{r.width()-332.}else{(r.width()-10.)/2.};
                let title=if at>0.{"Resume"}else if watched{"Replay"}else{"Play"};
                if click(ui,"shuffle-play",rect(r.left(),r.top(),w1,52.),title,Icon::Play,true,Tone::Primary){
                    out=Act::Shuffle(t.key(),Some((self.include,i,Pick::Play)))
                }
                if can_repeat&&click(ui,"pick-again",rect(r.left()+w1+8.,r.top(),if inline{168.}else{w1},52.),"Pick again",Icon::Shuffle,true,Tone::Neutral){
                    self.previews.clear_pick();pin_again=true;
                }
                let r=if inline{rect(r.right()-148.,r.top(),148.,52.)}else{slot(ui,58.)};
                let w2=if inline{148.}else if at>0.||can_repeat{(r.width()-10.)/2.}else{w1};
                if click(ui,"shuffle-sources",rect(r.left(),r.top(),w2,if inline{52.}else{46.}),"Sources",Icon::Sources,true,Tone::Glass){
                    out=Act::Shuffle(t.key(),Some((self.include,i,Pick::Sources)))
                }
                if at>0.&&click(ui,"shuffle-start",rect(r.left()+w2+10.,r.top(),w2,46.),"Start over",Icon::Retry,true,Tone::Glass){
                    out=Act::Shuffle(t.key(),Some((self.include,i,Pick::Beginning)))
                }
                note(ui,if enabled{"Your next episode will follow this selection."}else{"Play or choose a source to turn on shuffle for this series."},DIM);
            }else{
                if focus::waiting_for("shuffle-play"){focus::request(if total>0{"all-episodes"}else{"back"})}
                note(ui,if total>0{"You’re all caught up. Choose All episodes to watch again."}else{"There are no released episodes to shuffle."},FG);
            }
            if enabled{
                let r=slot(ui,64.);
                if text_button(ui,"shuffle-stop",rect(r.left(),r.top()+9.,168.,46.),"Stop shuffling",Tone::Neutral){
                    out=Act::Shuffle(t.key(),None)
                }
            }
        });
        if pin_again{focus::request("pick-again");ui.ctx().request_repaint()}
        out
    }
}
