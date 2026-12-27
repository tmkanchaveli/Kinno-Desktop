use eframe::egui::*;
use kinno_windows::{focus,model::*,guide,theme::*,integrations::history as refresh,storage::Store,tasks::{Pool,Ticket}};
use crate::{nav::{Act,Page},widgets::*,art::Art};

pub fn resume(d:&Data)->Option<(&Title,usize)>{
    let p=d.active();let key=p.interrupted.as_ref()?;
    let v=p.progress.get(key)?;
    p.titles.iter().find_map(|t|{
        let idx=t.episodes.iter().position(|e|t.episode_key(e)==*key)?;
        if v.completed{
            let i=t.watching_index(p);
            (i>idx&&!t.episodes[i].unavailable).then_some((t,i))
        }else{(v.position_ms>0&&!t.episodes[idx].unavailable).then_some((t,idx))}
    })
}
fn position(v:&Progress)->String{if v.completed{"Watched".into()}else{format!("Resume at {}",time(v.resume()))}}
fn title(t:&Title,e:&Episode)->String{format!("{}    {}",t.name,e.code()).trim().to_owned()}
pub fn interrupted(ui:&mut Ui,d:&Data,art:&mut Art)->Act{
    let Some((t,i))=resume(d)else{return Act::Interrupted(false)};
    let e=&t.episodes[i];
    let b=Bounds::get(ui);let wide=b.w>839.;let mut act=Act::Idle;
    if wide{
        let p=ui.painter();let r=rect(b.w*0.25,0.,b.w*0.75,b.h);
        art.paint(p,r,&t.art,&t.name,0);fade(p,r,BG,CLEAR,false);
        fade(p,rect(0.,b.h*0.55,b.w,b.h*0.45),CLEAR,BG,true)
    }
    let w=if wide{(b.w*0.55).min(630.)}else{b.inner()};
    let y=((b.h-236.)*0.44).max(8.);
    vertical(ui,"resume",rect(b.side-4.,y,w+8.,b.h-y-5.),|ui|{
        caption(ui,"Your last session was interrupted");
        let mut job=eframe::egui::text::LayoutJob::simple(t.name.clone(),bold(if b.w<520.{27.}else{35.}),FG,(ui.available_width()-8.).max(1.));
        job.wrap.max_rows=2;
        let galley=ui.painter().layout_job(job);
        let r=slot(ui,galley.size().y+4.);
        ui.painter().galley(r.min,galley,FG);
        if e.number>0{caption(ui,&e.label())}
        let label=d.active().progress.get(&t.episode_key(e)).map_or("Play next".to_owned(),position);
        let r=slot(ui,64.);
        if click(ui,"resume-now",rect(r.left(),r.top()+3.,212.,49.),&label,Icon::Play,true,Tone::Primary){act=Act::Interrupted(true)}
        if text_button(ui,"later",rect(r.left()+218.,r.top()+3.,123.,49.),"Go Home",Tone::Neutral){act=Act::Interrupted(false)}
    });act
}
#[derive(Default)]
pub struct History{filter:String,mode:usize,page:usize,remove:bool,refresh:Option<Ticket<refresh::Reply>>,phase:Option<kinno_windows::integrations::SyncProgress>,notice:String,error:String}
impl History{
    pub fn suspend(&mut self){self.refresh=None;self.phase=None;self.error.clear();self.notice.clear()}
    pub fn back(&mut self)->bool{
        if self.refresh.take().is_some(){self.phase=None;self.notice="Refresh canceled.".into();focus::request("history-refresh");return true}
        if self.remove{self.remove=false;focus::request("forget-item");return true}
        false
    }
    pub fn open_item(&mut self){self.remove=false}
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,art:&mut Art,pool:&Pool)->Act{
        if let Some(answer)=Ticket::take(&mut self.refresh){
            self.phase=None;
            self.notice.clear();self.error.clear();
            // A valid credential rotation can accompany a later read error.
            match answer.and_then(|reply|store.edit(|d|Ok(reply.apply_summary(d.active_mut()))).and_then(|v|v)){
                Ok((n,skipped))=>{
                    self.page=0;
                    self.notice=match n{
                        _ if skipped>0=>format!("Updated {n} {}. Couldn’t match {skipped} {}. Refresh details and try again.",if n==1{"video"}else{"videos"},if skipped==1{"title"}else{"titles"}),
                        0=>"Viewing progress is up to date.".into(),
                        1=>"Updated progress for one video.".into(),
                        n=>format!("Updated progress for {n} videos.")
                    };
                }
                Err(e)=>self.error=e
            }
            focus::request("history-refresh")
        }
        let d=store.data();
        let b=Bounds::get(ui);let p=d.active();let mut result=Act::Idle;
        if head(ui,"History",None){return Act::Back}
        let can_read=p.tracking.effective_progress().is_some()||p.replica.enabled&&p.account.is_some();
        if !can_read&&focus::waiting_for("history-refresh"){focus::request("history-sync")}
        let small=can_read&&b.inner()<494.;
        let sync=if small{46.}else{105.};
        if can_read{
            let provider=p.tracking.effective_progress().map_or("Kinno",|p|p.label());
            let busy=self.refresh.is_some();
            if let Some(phase)=&self.phase{
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                let label=phase.label();
                if !label.is_empty(){self.notice=label}
            }
            let (label,symbol)=if busy{("Cancel",Icon::Close)}else{("Refresh",Icon::Retry)};
            let full=b.inner()>=622.;
            let action=if busy{"Cancel refresh".into()}else{format!("Refresh from {provider}")};
            let width=if small{46.}else if full{274.}else{139.};
            let r=rect(b.end-sync-10.-width,17.,width,46.);
            let visible=if full||small{action.as_str()}else{label};
            let resp=button(ui,"history-refresh",r,visible,Some(symbol),!small,Tone::Neutral);
            if resp.clicked(){
                if busy{self.back();return Act::Idle}
                self.notice.clear();self.error.clear();
                match refresh::Job::new(p){
                    Ok(job)=>{
                        self.notice=format!("Reading viewing progress from {provider}…");
                        self.phase=job.progress();
                        self.refresh=Some(pool.submit(ui.ctx(),move|agent,alive|job.run(agent,alive)));
                        focus::request("history-refresh")
                    }
                    Err(e)=>self.error=e
                }
            }
            resp.on_hover_text(format!("Read progress from {provider}. No changes will be sent."));
        }
        if click(ui,"history-sync",rect(b.end-sync,17.,sync,46.),"Sync",Icon::Sliders,!small,Tone::Neutral){return Act::Go(Page::Sync)}
        let (changed,enter)=search(ui,"history-search",rect(b.side,78.,b.inner(),47.),&mut self.filter,"Find a title or episode");
        if changed{self.page=0}
        let mut x=b.side;
        for (n,(name,width)) in [("All",56.),("Watching",100.),("Watched",93.),("Hidden",87.)].into_iter().enumerate(){
            if text_button(ui,&format!("history-mode-{n}"),rect(x,137.,width,44.),name,if n==self.mode{Tone::Selected}else{Tone::Quiet}){
                self.mode=n;self.page=0
            }
            x+=width+3.;
        }
        let mut rows=Vec::new();
        let search=self.filter.to_lowercase();
        // Leave each hidden entry reachable for the user's explicit unhide action.
        let older=if self.mode==3{Default::default()}else{crate::browse::catalog::older_videos(p,false)};
        for t in &p.titles{
            let hidden=p.hidden.contains(&t.id);
            if self.mode==3&&!hidden{continue}
            let title_match=search.is_empty()||t.name.to_lowercase().contains(&search);
            for (n,e) in t.episodes.iter().enumerate(){
                if !title_match&&!e.label().to_lowercase().contains(&search){continue}
                let Some(v)=p.progress.get(&t.episode_key(e))else{continue};
                if older.contains(&(t.kind.as_str(),t.id.as_str(),e.id.as_str())){continue}
                if !v.completed&&v.position_ms==0||self.mode==1&&v.completed||self.mode==2&&!v.completed{continue}
                rows.push((t,n,e,v))
            }
        }
        rows.sort_by_key(|v|std::cmp::Reverse(v.3.updated_ms));
        if enter&&let Some((t,n,..))=rows.first(){return Act::Choose(t.key(),*n)}
        self.page=self.page.min(rows.len().saturating_sub(1)/40);
        let skip=self.page*40;let limit=b.inner().min(1010.);
        vertical(ui,&format!("history-list-{}-{}-{}",self.mode,self.page,self.filter),rect(b.side-4.,187.,limit+8.,b.h-194.),|ui|{
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}else if !self.notice.is_empty(){note(ui,&self.notice,FOCUS)}
            if rows.is_empty(){note(ui,if self.mode==3{"No titles hidden from Continue Watching."}else{"No matching history for this viewer."},DIM)}
            if skip>0{let r=slot(ui,58.);if text_button(ui,"newer",rect(r.left(),r.top()+5.,153.,45.),"More recent",Tone::Neutral){self.page-=1;focus::request("history-search")}}
            for (index,(t,n,e,v))in rows.iter().enumerate().skip(skip).take(40){
                let r=slot(ui,86.).shrink2(vec2(0.,3.));
                let wide=r.width()>615.;let card=rect(r.left(),r.top(),r.width()-54.,r.height());
                let label=title(t,e);let meta=position(v);
                let resp=hit(ui,&format!("history-play-{index}"),card,&format!("{label}, {meta}"),None);
                let painter=ui.painter();
                if resp.hovered()||resp.has_focus(){painter.rect_filled(card,10,HOVER);}
                if resp.has_focus(){outline(painter,card,10)}
                let x=if wide{
                    let a=rect(r.left()+8.,r.top()+9.,108.,61.);
                    if t.art.is_empty(){painter.rect_filled(a,8,PANEL);icon(painter,a.center(),23.,DIM,Icon::Play)}
                    else{art.paint(painter,a,&t.art,"",8)}
                    a.right()+16.
                }else{r.left()+7.};
                let unix=(v.updated_ms/1000) as i64;
                let date=format!("{}   {}",guide::calendar_day(unix),guide::clock(unix));
                let area=card.right()-x-5.;
                line(painter,rect(x,r.top()+11.,area,28.),&label,medium(17.),FG);
                let hidden=if p.hidden.contains(&t.id){"   ·   Hidden"}else{""};
                line(painter,rect(x,r.top()+41.,area,24.),&format!("{meta}{hidden}   ·   {date}"),body(14.),DIM);
                if resp.clicked(){result=Act::Choose(t.key(),*n)}
                if click(ui,&format!("history-options-{index}"),rect(r.right()-46.,r.top()+17.,46.,46.),&format!("Manage {label}"),Icon::More,false,Tone::Neutral){result=Act::Go(Page::HistoryItem(t.key(),*n))}
            }
            if rows.len()>skip+40{
                let r=slot(ui,62.);
                if text_button(ui,"older",rect(r.left(),r.top()+8.,160.,46.),"Older entries",Tone::Neutral){self.page+=1;focus::request(format!("history-play-{}",skip+40))}
            }
        });
        result
    }
    pub fn item(&mut self,ui:&mut Ui,d:&Data,key:&str,i:usize)->Act{
        let b=Bounds::get(ui);let p=d.active();
        let Some(t)=crate::browse::find(d,key)else{return Act::Back};
        let Some(e)=t.episodes.get(i)else{return Act::Back};
        if head(ui,"Manage history",None){return Act::Back}
        let width=b.inner().min(655.);
        vertical(ui,"history-item",rect(b.side-4.,84.,width+8.,b.h-92.),|ui|{
            caption(ui,&title(t,e));
            if self.remove{
                note(ui,"Remove the watched status and playback position for this entry? Your saved title and downloads stay here.",FG);
                if p.replica.enabled{note(ui,"This will also remove the entry on the next sync.",FOCUS)}
                let r=slot(ui,59.);
                if text_button(ui,"keep-item",rect(r.left(),r.top()+4.,116.,46.),"Cancel",Tone::Neutral){self.back();}
                if text_button(ui,"remove-item",rect(r.left()+130.,r.top()+4.,130.,46.),"Remove",Tone::Danger){
                    self.remove=false;return Act::HistoryEdit(key.into(),i,true)
                }
                return Act::Idle
            }
            let hidden=p.hidden.contains(&t.id);let r=slot(ui,80.);
            if row(ui,"toggle-hidden",r,if hidden{"Show in Continue Watching"}else{"Hide from Continue Watching"},"Keep progress for this title",Some(Icon::Home),None).clicked(){return Act::HistoryEdit(key.into(),i,false)}
            let r=slot(ui,80.);
            if row(ui,"item-details",r,"Open Details","View episodes and sources",Some(Icon::Info),None).clicked(){return Act::Go(Page::Detail(t.key()))}
            let r=slot(ui,80.);
            if row(ui,"forget-item",r,"Remove from history","Clear this entry’s progress",Some(Icon::Close),None).clicked(){self.remove=true;focus::request("keep-item")}
            Act::Idle
        })
    }
}
