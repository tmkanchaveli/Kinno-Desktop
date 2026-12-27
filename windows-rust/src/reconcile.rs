use eframe::egui::*;
use kinno_windows::{model::{Profile,Progress,now,time},focus,storage::{Store,Result},sync::{Remote,Replica,Session},tasks::{Pool,Ticket},theme::*};
use crate::{nav::{Act,Page},widgets::*};
use std::time::{Duration,Instant};

#[derive(Default)]
pub struct Reconcile{
    prefer_server:Option<bool>,
    job:Option<Ticket<Remote>>,sending:bool,confirm:bool,last_start:Option<Instant>,
    failed:bool,message:String,scheduled:Option<Instant>,dirty_at:Option<Instant>,
}
fn label(v:&Progress)->String{
    if v.completed{"watched".into()}else if v.position_ms==0{"unwatched".into()}else{time(v.resume())}
}
fn age(stamp:u64)->String{
    if stamp==0{return "No completed sync yet".into()}
    let secs=now().saturating_sub(stamp)/1000;
    if secs<60{"Checked just now".into()}
    else if secs<3600{format!("Checked {} min ago",secs/60)}
    else{format!("Checked {}",kinno_windows::guide::dated((stamp/1000)as i64))}
}
impl Reconcile{
    pub fn busy(&self)->bool{self.job.is_some()}
    pub fn back(&mut self)->bool{
        if let Some(remote)=self.prefer_server.take(){focus::request(if remote{"collections-1"}else{"collections-0"});true}
        else if self.confirm{self.confirm=false;focus::request("connect-sync");true}else{false}
    }
    fn error(&mut self,message:String){
        self.failed=true;self.job=None;self.sending=false;self.message=message;
        self.scheduled=Some(Instant::now()+Duration::from_secs(60))
    }
    fn start(&mut self,ctx:&Context,p:&Profile,pool:&Pool){
        if self.busy(){return}
        match Session::start(p){
            Err(e)=>self.error(e),
            Ok(session)=>{
                self.failed=false;self.message.clear();self.sending=false;
                self.job=Some(pool.submit(ctx,move|agent,active|session.pull(agent,active)));
                self.last_start=Some(Instant::now());self.dirty_at=None;self.scheduled=None;
            }
        }
    }
    pub fn tick(&mut self,ctx:&Context,store:&mut Store,pool:&Pool,page:&Page,playing:bool){
        let p=store.data().active();
        if *page!=Page::Sync{self.confirm=false;self.prefer_server=None}
        if !p.replica.enabled||p.account.is_none()||p.needs_pin(){
            self.job=None;self.sending=false;self.last_start=None;return
        }
        if playing||matches!(page,Page::Profiles|Page::Account){return}
        if self.prefer_server.is_some()&&p.replica.collection_conflict.is_some(){return}
        self.prefer_server=None;
        if let Some(response)=Ticket::take(&mut self.job){
            let sent=self.sending;
            self.sending=false;
            let mut owner_current=true;
            let result=response.and_then(|remote|{
                owner_current=remote.session.current(store.data().active());
                if !owner_current{return Err("This profile has changed.".into())}
                store.edit(|d|{
                    let before=d.active().replica.collections.clone();
                    let plan=remote.reconcile(d.active_mut())?;
                    if before!=d.active().replica.collections{kinno_windows::providers::order(d)}
                    Ok(plan)
                })
            });
            if !owner_current{*self=Self::default();return}
            match result{
                Err(e)=>self.error(e),
                Ok(plan)if plan.is_empty()=>{
                    let p=store.data().active();let r=&p.replica;
                    let count=p.conflicts.len()+usize::from(r.collection_conflict.is_some());
                    self.failed=false;
                    self.message=if count>0{"Choose which changes to keep below."}
                        else if r.outstanding(p)>0{"Some changes need their original source before they can sync."}
                        else{"Library and watch progress are up to date."}.into();
                    self.scheduled=Some(Instant::now()+Duration::from_secs(300));
                    if *page==Page::Sync{focus::request(if p.conflicts.is_empty(){"run-sync"}else{"resolve-0-0"})}
                }
                Ok(_)if sent=>self.error("Some changes are still waiting for confirmation. Check your connection and try again.".into()),
                Ok(plan)=>{
                    self.sending=true;
                    self.job=Some(pool.submit(ctx,move|agent,active|plan.execute(agent,active)))
                }
            }
            if self.failed&&page==&Page::Sync{focus::request("run-sync")}
        }
        let p=store.data().active();let r=&p.replica;
        if !r.automatic||self.busy()||p.account.as_ref().is_none_or(|a|a.expires_soon()){return}
        if let Some(at)=self.scheduled{ctx.request_repaint_after(at.saturating_duration_since(Instant::now())+Duration::from_millis(40))}
        let due=self.scheduled.is_some_and(|at|Instant::now()>=at);
        let edits=r.outstanding(p)>p.conflicts.len()&&r.collection_conflict.is_none();
        let changed=edits&&self.dirty_at.get_or_insert_with(Instant::now).elapsed()>Duration::from_secs(4);
        if !edits{self.dirty_at=None}
        else if !self.failed{
            let dirty=self.dirty_at.map_or(Duration::ZERO,|t|Duration::from_millis(4050).saturating_sub(t.elapsed()));
            let cooldown=self.last_start.map_or(Duration::ZERO,|t|Duration::from_millis(5050).saturating_sub(t.elapsed()));
            ctx.request_repaint_after(dirty.max(cooldown))
        }
        if self.last_start.is_none()||due||!self.failed&&changed&&self.last_start.is_none_or(|at|at.elapsed()>=Duration::from_secs(5)){self.start(ctx,p,pool)}
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        let b=Bounds::get(ui);
        if head(ui,"Library & progress",None){return Act::Back}
        let p=store.data().active();let r=&p.replica;let width=b.inner().min(795.);
        let mut action=Act::Idle;let mut start=false;let mut disable=false;let mut auto=false;let mut sets=None;
        vertical(ui,"sync-body",rect((b.w-width)*0.5-4.,85.,width+8.,b.h-93.),|ui|{
            let host=p.account.as_ref().and_then(|a|url::Url::parse(&a.base).ok()).and_then(|u|u.host_str().map(str::to_owned));
            let source=host.as_deref().unwrap_or(kinno_windows::device_text!("This "));
            caption(ui,&format!("{}    ·    {source}",p.name));
            if !r.incomplete.clear()&&p.account.is_some(){
                note(ui,&r.incomplete.message(),FOCUS);
                let a=slot(ui,64.);
                if click(ui,"retry-viewer",rect(a.left(),a.top()+5.,214.,48.),"Reopen profile",Icon::Retry,true,Tone::Primary){action=Act::OpenAccount(p.slot)}
                return
            }
            if !r.enabled||p.account.is_none(){
                if !self.message.is_empty()&&self.failed{note(ui,&self.message,ERROR)}
                note(ui,kinno_windows::device_text!("Keep your saved titles, viewing history, catalog collections and resume positions together for this profile. Files and personal folders stay on this ", "."),FG);
                if self.confirm&&p.account.is_some(){
                    note(ui,"Kinno will compare both copies, send local changes and bring back server changes. You choose between conflicting positions.",DIM);
                    let a=slot(ui,61.);
                    if text_button(ui,"cancel-sync",rect(a.left(),a.top(),116.,46.),"Cancel",Tone::Neutral){self.back();}
                    if text_button(ui,"confirm-sync",rect(a.left()+124.,a.top(),178.,46.),"Sync this profile",Tone::Primary){self.confirm=false;start=true}
                }else{
                    let a=slot(ui,64.);
                    let login=p.account.is_none();
                    if click(ui,"connect-sync",rect(a.left(),a.top()+5.,207.,48.),if login{"Connect account"}else{"Set up sync"},Icon::Profile,true,Tone::Primary){
                        if login{action=Act::Go(Page::Account)}
                        else{self.confirm=true;focus::request("cancel-sync")}
                    }
                }
                return
            }
            if let (Some(remote),Some(_))=(self.prefer_server,&r.collection_conflict){
                caption(ui,"Catalog collections");
                note(ui,if remote{kinno_windows::device_text!("Use the server copy? This will replace the catalog collections on this ", ".")}else{kinno_windows::device_text!("Keep this ", "’s copy? The next sync will replace the catalog collections on the server.")},FG);
                note(ui,"Personal folders and saved titles stay in place.",DIM);
                let a=slot(ui,64.);let w=((a.width()-8.)/2.).min(215.);
                if text_button(ui,"keep-comparing",rect(a.left(),a.top()+8.,w,47.),"Go back",Tone::Neutral){self.back();}
                if text_button(ui,"confirm-copy",rect(a.left()+w+8.,a.top()+8.,w,47.),if remote{"Use server copy"}else{"Keep PC copy"},Tone::Primary){self.prefer_server=None;sets=Some(remote)}
                return
            }
            let waiting=r.outstanding(p);let conflicts=p.conflicts.len()+usize::from(r.collection_conflict.is_some());
            note(ui,&format!("{}    ·    {waiting} pending    ·    {conflicts} to review",age(r.last)),DIM);
            let row1=slot(ui,59.);
            if self.busy(){
                if self.sending{line(ui.painter(),row1,"Sending changes and verifying…",medium(16.),FG)}
                else{
                    line(ui.painter(),rect(row1.left(),row1.top(),row1.width()-118.,46.),"Comparing copies…",medium(16.),FG);
                    if text_button(ui,"cancel-sync",rect(row1.right()-113.,row1.top(),108.,46.),"Cancel",Tone::Neutral){self.job=None;self.message="Check cancelled. Your local changes are saved.".into();self.scheduled=Some(Instant::now()+Duration::from_secs(300));focus::request("run-sync")}
                }
            }else{
                if click(ui,"run-sync",rect(row1.left(),row1.top(),155.,46.),if self.failed{"Retry"}else{"Sync now"},Icon::Retry,true,Tone::Primary){start=true}
                if text_button(ui,"pause-sync",rect(row1.left()+165.,row1.top(),141.,46.),"Turn off",Tone::Neutral){disable=true}
                if !self.message.is_empty(){note(ui,&self.message,if self.failed{ERROR}else{FG})}
                let a=slot(ui,78.);
                if toggle_row(ui,"automatic",a,"Automatic sync",if r.automatic{"On · At launch and after watching"}else{"Off · Check with Sync now"},r.automatic).clicked(){auto=true}
                
            }
            if self.busy(){return}
            if let Some(other)=&r.collection_conflict{
                caption(ui,"Catalog collections");
                note(ui,"Both copies changed. Compare the differences before choosing which version to keep.",DIM);
                for (i,(name,rows,other)) in [(kinno_windows::device_text!("This "),&r.collections,other),("Server",other,&r.collections)].into_iter().enumerate(){
                    let detail=collection_diff(rows,other);
                    let a=slot(ui,74.);
                    if row(ui,&format!("collections-{i}"),a,&format!("{name}   ·   {}",rows.len()),&detail,Some(Icon::Folder),None).clicked(){
                        self.prefer_server=Some(i==1);focus::request("keep-comparing")
                    }
                }
            }
            if !p.conflicts.is_empty(){
                caption(ui,"Choose a position");
                for (i,(key,remote)) in p.conflicts.iter().enumerate(){
                    let Some(local)=p.progress.get(key)else{continue};
                    let title=p.titles.iter().find_map(|t|t.episodes.iter().find(|e|t.episode_key(e)==*key).map(|e|format!("{}   {}",t.name,e.code()))).unwrap_or_else(||"Video".into());
                    let a=slot(ui,43.);
                    line(ui.painter(),a,&title,medium(18.),FG);
                    let wide=a.width()>580.;let mut r=slot(ui,71.);
                    let w=if wide{(r.width()-10.)*0.5}else{r.width()};
                    for (n,(name,v)) in [(kinno_windows::device_text!("This "),local),("Server",remote)].into_iter().enumerate(){
                        if n==1&&!wide{r=slot(ui,71.)}
                        let x=if wide{r.left()+n as f32*(w+10.)}else{r.left()};
                        let date=if v.updated_ms==0{"Removed on the server".into()}else{kinno_windows::guide::dated((v.updated_ms/1000)as i64)};
                        if row(ui,&format!("resolve-{i}-{n}"),rect(x,r.top(),w,68.),&format!("{name}    ·    {}",label(v)),&date,Some(Icon::Clock),None).clicked(){action=Act::Resolve(key.clone(),n==1)}
                    }
                    ui.add_space(13.);
                }
            }
        });
        let result=(||->Result<()>{
            if disable{
                store.edit(|d|{d.active_mut().replica.enabled=false;Ok(())})?;
                *self=Self::default();focus::request("connect-sync")
            }else if auto{
                store.edit(|d|{let r=&mut d.active_mut().replica;r.automatic=!r.automatic;Ok(())})?;
            }else if let Some(remote)=sets{
                store.edit(|d|{d.active_mut().replica.resolve_sets(remote)?;if remote{kinno_windows::providers::order(d)} Ok(())})?;self.message="Collection choice saved. Sync again to compare.".into();focus::request("run-sync")
            }else if start{
                if !store.data().active().replica.enabled{store.edit(|d|Replica::enable(d.active_mut()))?}
                self.start(ui.ctx(),store.data().active(),pool)
            }
            Ok(())
        })();
        if let Err(e)=result{self.error(e)}
        action
    }
    pub fn resolved(&mut self,use_remote:bool){
        self.message=if use_remote{kinno_windows::device_text!("Server position saved on this ", ".")}else{"Kept your position. Sync again to send it."}.into();
        self.failed=false;focus::request("run-sync")
    }
}


fn collection_diff(here:&[serde_json::Value],other:&[serde_json::Value])->String{
    use kinno_windows::sets::{folders,title,id,text,sources};
    if here.is_empty(){return "No collections".into()}
    let mut differences=Vec::new();
    for (n,v) in here.iter().enumerate(){
        if other.get(n)==Some(v){continue}
        let mut info=title(v).to_string();
        if let Some(old)=other.iter().find(|t|id(t)==id(v))&&title(old)==title(v){
            let fields=if v==old{
                format!("position {}",n+1)
            }else if old["viewMode"]!=v["viewMode"]{
                if text(v,"viewMode")=="TABBED_GRID"{"tabs".into()}else{"rows".into()}
            }else if old["pinToTop"]!=v["pinToTop"]{
                if v["pinToTop"]==true{"pinned".into()}else{"unpinned".into()}
            }else if let Some(f)=folders(v).iter().find(|f|!folders(old).contains(f)){
                let n=sources(f).len();format!("{} · {n} source{}",title(f),if n==1{""}else{"s"})
            }else{format!("{} folders",folders(v).len())};
            info.push_str("  ·  ");info.push_str(&fields);
        }
        differences.push(info)
    }
    if differences.is_empty(){return "No additional entries".into()}
    let first=&differences[0];
    if differences.len()>1{format!("{first}   + {}",differences.len()-1)}else{first.clone()}
}

