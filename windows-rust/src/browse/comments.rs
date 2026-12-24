//! Comments are opened deliberately. Spoiler text stays outside both paint
//! and accessibility data until the viewer chooses to see it.
use super::*;
use kinno_windows::{integrations::comments as service,storage::Store,tasks::Ticket};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Reader{
    key:String,
    pending:Option<Ticket<service::Reply>>,
    error:String,
    requested:usize,
    items:Vec<service::Comment>,
    revealed:BTreeSet<u64>,
    first:usize,
    page:usize,
    pages:usize,
    total:usize,
}
impl Reader{
    fn request(&mut self,ctx:&Context,pool:&Pool,p:&Profile,t:&Title,page:usize,refresh:bool){
        self.requested=page;
        self.error.clear();
        match service::Job::new(p,t,page,refresh){
            Ok(job)=>{
                self.pending=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive)));
                focus::request("comments-stop")
            }
            Err(e)=>{self.error=e;focus::request("comments-retry")}
        }
    }
    pub(super) fn link(&mut self,ui:&mut Ui,p:&Profile,t:&Title,pool:&Pool){
        if !service::eligible(p,t){return}
        let r=slot(ui,70.);
        if row(ui,"comments",r,"Trakt comments","Spoilers are hidden",Some(Icon::Users),None).clicked(){
            *self=Self{key:t.key(),..Default::default()};
            self.request(ui.ctx(),pool,p,t,1,false);
        }
    }
    pub(super) fn active(&self)->bool{!self.key.is_empty()}
    fn this_title(&self,d:&Data)->bool{
        find(d,&self.key).is_some_and(|t|service::eligible(d.active(),t))
    }
    fn apply(&mut self,store:&mut Store)->kinno_windows::storage::Result<()>{
        let Some(reply)=Ticket::take(&mut self.pending)else{return Ok(())};
        let reply=reply?;
        let page=store.edit(|d|{
            let t=find(d,&self.key).ok_or("This title is no longer available.")?.clone();
            Ok(reply.apply(d.active_mut(),&t))
        })??;
        // Keep at most two service pages in the layout. The next pair can
        // be opened directly and the previous pair revisited from its start.
        let append=page.page==self.first+1&&self.first!=0&&self.page==self.first;
        if !append{
            self.items.clear();
            self.revealed.clear();
            self.first=page.page;
        }
        self.page=page.page;self.pages=page.pages;self.total=page.total;
        let mut seen=self.items.iter().map(|item|item.id).collect::<BTreeSet<_>>();
        self.items.extend(page.items.into_iter().filter(|item|seen.insert(item.id)));
        self.error.clear();
        focus::request(if append{"comments-top"}else{"comments-refresh"});
        Ok(())
    }
    pub(super) fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        if let Err(e)=self.apply(store){self.error=e;focus::request("comments-retry")}
        let d=store.data();
        let Some(t)=find(d,&self.key)else{return Act::Back};
        let b=Bounds::get(ui);
        if head(ui,"Trakt comments",None){return Act::Back}
        let short=b.inner()<494.;
        let w=if short{46.}else{135.};
        let r=rect(b.end-w,17.,w,46.);
        if self.pending.is_some(){
            if click(ui,"comments-stop",r,"Cancel",Icon::Close,!short,Tone::Neutral){
                if self.page==0{return Act::Back}
                self.pending=None;focus::request("comments-refresh")
            }
        }else if click(ui,"comments-refresh",r,"Refresh",Icon::Retry,!short,Tone::Neutral){
            self.request(ui.ctx(),pool,d.active(),t,1,true);
        }
        let width=b.inner().min(752.);
        let area=rect((b.w-width)/2.-4.,80.,width+8.,b.h-86.);
        vertical(ui,&format!("read-{}-{}",token(t),self.first),area,|ui|{
            let header=slot(ui,46.);
            let count=if self.page>0{format!("{} {}",self.total,if self.total==1{"comment"}else{"comments"})}else{String::new()};
            let reserve=if count.is_empty(){0.}else{127.};
            line(ui.painter(),rect(header.left(),header.top(),header.width()-reserve,46.),&t.name,bold(20.),FG);
            line(ui.painter(),rect(header.right()-reserve+6.,header.top(),reserve.max(7.)-6.,46.),&count,medium(14.),DIM);
            describe(ui,header,&format!("{}  {count}",t.name),true);
            ui.painter().hline(header.x_range(),header.bottom(),Stroke::new(1.,LINE));
            if !self.error.is_empty(){
                note(ui,&self.error,ERROR);
                let r=slot(ui,56.);
                if click(ui,"comments-retry",rect(r.left(),r.top(),144.,46.),"Try again",Icon::Retry,true,Tone::Neutral){
                    self.request(ui.ctx(),pool,d.active(),t,self.requested,true);
                }
            }
            if self.pending.is_some(){note(ui,"Reading comments…",DIM)}
            if self.first>1&&self.pending.is_none(){
                let r=slot(ui,59.);
                if click(ui,"comments-previous",rect(r.left(),r.top()+6.,213.,46.),"Previous comments",Icon::Previous,true,Tone::Neutral){
                    self.request(ui.ctx(),pool,d.active(),t,self.first.saturating_sub(2).max(1),false)
                }
            }
            if self.items.is_empty()&&self.page>0{
                note(ui,"No comments here yet.",DIM)
            }
            for entry in &self.items{
                ui.add_space(14.);
                let r=slot(ui,32.);
                let likes=format!("{} {}",entry.likes,if entry.likes==1{"like"}else{"likes"});
                let label=if let Some(n)=entry.rating{format!("{n}/10   ·   {likes}")}else{likes};
                let meta=ui.painter().layout_no_wrap(label.clone(),medium(14.),DIM).size().x.ceil()+1.;
                let author=if entry.review{format!("{}   ·   Review",entry.author)}else{entry.author.clone()};
                line(ui.painter(),rect(r.left()+2.,r.top(),(r.width()-meta-14.).max(10.),32.),&author,bold(17.),FG);
                line(ui.painter(),rect(r.right()-meta,r.top(),meta,32.),&label,medium(14.),DIM);
                describe(ui,r,&format!("{author}, {label}"),false);
                let mut open=self.revealed.contains(&entry.id);
                if entry.spoiler{
                    let r=slot(ui,56.);
                    let id=format!("spoiler-{}",entry.id);
                    if text_button(ui,&id,rect(r.left(),r.top()+5.,154.,46.),if open{"Hide spoiler"}else{"Show spoiler"},Tone::Neutral){
                        open=!open;
                        if open{self.revealed.insert(entry.id);}else{self.revealed.remove(&entry.id);}
                        focus::request(id);
                    }
                }
                if !entry.spoiler||open{note(ui,&entry.text,FG)}
                let tail=slot(ui,12.);
                ui.painter().hline(tail.x_range(),tail.bottom(),Stroke::new(1.,LINE));
            }
            if self.page>0&&self.pending.is_none()&&self.error.is_empty(){
                let r=slot(ui,78.);
                if self.page<self.pages&&click(ui,"comments-more",rect(r.left(),r.top()+13.,190.,47.),"More comments",Icon::Down,true,Tone::Neutral){
                    self.request(ui.ctx(),pool,d.active(),t,self.page+1,false)
                }
                if self.page>self.first&&click(ui,"comments-top",rect(r.right()-111.,r.top()+13.,111.,47.),"Top",Icon::Up,true,Tone::Quiet){
                    focus::request("comments-refresh");
                    ui.scroll_to_rect(header,Some(Align::Min))
                }
            }
        });
        Act::Idle
    }
}
impl Browse{
    pub fn comments_back(&mut self)->bool{
        if !self.reader.active(){return false}
        self.reader=Reader::default();focus::request("comments");true
    }
    pub fn guard_comments(&mut self,page:&Page,d:&Data){
        if self.reader.active()&&(!matches!(page,Page::Detail(k) if *k==self.reader.key)||!self.reader.this_title(d)){
            self.reader=Reader::default();
        }
    }
}
