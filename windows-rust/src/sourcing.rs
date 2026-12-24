//! A visit owns its in-flight source lookups. Manual presentation can stay
//! stable while automatic selection retains the configured provider order.
use eframe::egui::Context;
use kinno_windows::{integrations::plugins::{self,Invocation}, model::*,prefs::Key,providers,servers,tasks::{Pool,Ticket}};
use std::{collections::{BTreeMap,VecDeque},time::{Duration,Instant}};

mod identifiers;

pub(crate) type ScriptResult = (Box<Invocation>, String);
pub(crate) fn dispatch(ctx:&Context,pool:&Pool,d:&Data,job:Invocation)->kinno_windows::storage::Result<Ticket<ScriptResult>>{
    job.check_data(d)?;
    Ok(pool.submit(ctx,move|agent,alive|{
        let result=job.execute(agent,alive)?;
        Ok((Box::new(job), result))
    }))
}
pub(crate) fn has_plugins(d:&Data,t:&Title)->bool{
    let plugins=plugins::effective(d);
    plugins.enabled&&plugins.repositories.iter().any(|r|r.enabled&&r.network&&
        r.scrapers.iter().any(|s|s.enabled&&s.network&&s.installed()&&s.supports(&t.kind)))
}
#[derive(Clone,Copy,Default,PartialEq)]
pub enum LibrarySearch{
    #[default]Hidden,Available,Running,Complete(usize),Incomplete
}
#[derive(Default)]
pub struct Lookup{
    pub libraries:LibrarySearch,
    scan_start:usize,
    scan_error:bool,
    pending:VecDeque<Invocation>,
    scripts:Vec<Option<Ticket<ScriptResult>>>,
    jobs:Vec<Option<Ticket<Vec<Source>>>>,
    replies:BTreeMap<usize,Vec<Source>>,
    pub items:Vec<Source>,
    pub error:Option<String>,
    start:Option<Instant>,
}
impl Lookup{
    pub fn begin(ctx:&Context,pool:&Pool,d:&Data,t:&Title,i:usize)->Self{
        let mut search=Self{start:Some(Instant::now()),..Default::default()};
        let Some(ep)=t.episodes.get(i).filter(|e|!e.unavailable)else{return search};
        if t.provider=="local"||t.provider=="fixture"{return search}
        let jobs=&mut search.jobs;
        if t.id.starts_with("srv1:"){
            if let Some(mut item)=servers::Item::parse(&ep.id){
                if let Some(parent)=&t.server{item.library.clone_from(&parent.library)}
                if let Some(c)=item.active(d.active()).cloned(){
                    jobs.push(Some(pool.submit(ctx,move|agent,_|c.versions(agent,&item))));
                }else{search.error=Some("This server is disconnected. Check Media servers in Settings.".into())}
            }
        }else{
            let mut other=vec![];
            if let Some(lookup)=servers::Lookup::for_profile(d.active(),t,ep){
                for server in servers::connected(d.active()).filter(|s|lookup.supports(s)).take(12).cloned(){
                    search.libraries=LibrarySearch::Available;
                    let query=lookup.clone();let preferred=server.use_catalog_metadata;
                    let task=pool.submit(ctx,move|agent,token|server.matching(agent,&query,token));
                    if preferred{jobs.push(Some(task))}else{other.push(Some(task))}
                }
            }
            for (a,id) in identifiers::routes(d,t,ep){
                let (kind,a)=(t.kind.clone(),a.clone());
                jobs.push(Some(pool.submit(ctx,move|agent,_|providers::links(agent,&a,&kind,&id))));
            }
            jobs.extend(other);
            let plugins=plugins::effective(d);
            for r in plugins.repositories.iter().filter(|r|plugins.enabled&&r.enabled&&r.network){
                for s in r.scrapers.iter().filter(|s|s.enabled&&s.network&&s.installed()&&s.supports(&t.kind)){
                    match plugins::prepare_data(d,&s.id,t,ep,Key::TmdbLanguage.value(d)){
                        Ok(task)=>search.pending.push_back(task),
                        Err(e)=>{search.error.get_or_insert(e);}
                    }
                }
            }
            search.dispatch(ctx,pool,d);
        }
        search
    }
    // An explicit, deeper search touches only selected media servers. Do
    // not resend add-on or plugin queries when the user requests a scan.
    pub fn scan_libraries(&mut self,ctx:&Context,pool:&Pool,d:&Data,t:&Title,i:usize){
        if self.busy()||matches!(self.libraries,LibrarySearch::Hidden|LibrarySearch::Running){return}
        let Some(lookup)=t.episodes.get(i).and_then(|ep|servers::Lookup::for_profile(d.active(),t,ep))else{return};
        if self.libraries==LibrarySearch::Available{
            // Completed plugin replies have keys after the normal jobs.
            self.scan_start=self.jobs.len()+self.scripts.len();
        }
        self.start=Some(Instant::now());
        self.scan_error=false;
        self.jobs.resize_with(self.scan_start,||None);
        for server in servers::connected(d.active()).filter(|c|lookup.supports(c)).take(12).cloned(){
            let query=lookup.clone();
            self.jobs.push(Some(pool.submit(ctx,move|agent,alive|server.matching_full(agent,&query,alive))));
        }
        self.libraries=if self.busy(){LibrarySearch::Running}else{LibrarySearch::Hidden};
    }
    // Reserve capacity for navigation and the player. Keep manifest order in
    // replies even when a later scraper answers first.
    fn dispatch(&mut self,ctx:&Context,pool:&Pool,d:&Data){
        while self.scripts.iter().flatten().count()<3 {
            let Some(invocation)=self.pending.pop_front()else{break};
            match dispatch(ctx,pool,d,invocation){
                Ok(ticket)=>self.scripts.push(Some(ticket)),
                Err(e)=>{self.error.get_or_insert(e);}
            }
        }
    }
    pub fn busy(&self)->bool{
        !self.pending.is_empty()||self.scripts.iter().any(Option::is_some)||self.jobs.iter().any(Option::is_some)
    }
    pub fn poll(&mut self,ctx:&Context,pool:&Pool,d:&Data)->bool{
        let mut changed=false;
        for (i,job) in self.jobs.iter_mut().enumerate(){
            if let Some(result)=Ticket::take(job){
                changed=true;
                match result{
                    Ok(items)=>{self.replies.insert(i,providers::project(d.active(),items));},
                    Err(_) if self.libraries==LibrarySearch::Running=>self.scan_error=true,
                    Err(e)=>{self.error.get_or_insert(e);}
                }
            }
        }
        for (i,job) in self.scripts.iter_mut().enumerate(){
            if let Some(result)=Ticket::take(job){
                changed=true;
                match result.and_then(|(call,raw)|{
                    let mut sources=call.sources_data(d,&raw)?;
                    for item in &mut sources{
                        let label=if item.provider==call.scraper_id{&call.name}else{&call.repository_name};
                        if !label.eq_ignore_ascii_case(&item.name){
                            item.name=format!("{label}  ·  {}",item.name);
                        }
                    }
                    Ok(sources)
                }){
                    Ok(items)=>{self.replies.insert(self.jobs.len()+i,providers::project(d.active(),items));},
                    Err(e)=>{self.error.get_or_insert(e);}
                }
            }
        }
        if self.start.is_some_and(|s|s.elapsed()>=Duration::from_secs(120))&&self.busy(){
            self.jobs.clear();self.scripts.clear();self.pending.clear();
            self.error=Some("A provider took too long. Try again.".into());changed=true;
        }
        if changed{
            self.dispatch(ctx,pool,d);
            if self.libraries==LibrarySearch::Running&&!self.busy(){
                self.libraries=if self.scan_error{LibrarySearch::Incomplete}else{
                    LibrarySearch::Complete(self.replies.range(self.scan_start..).map(|(_,s)|s.len()).sum())
                }
            }
            self.items.clear();
            // Extra transports must never displace a playable result at the cap.
            for optional in [false,true]{
                for batch in self.replies.values(){
                    self.items.extend(batch.iter().filter(|s|kinno_windows::selection::unresolved(s)==optional)
                        .take(500usize.saturating_sub(self.items.len())).cloned());
                }
            }
        }
        changed
    }
    pub fn waiting_for(&self,ctx:&Context,d:&Data)->String{
        let limit=Key::Deadline.number(d);
        if limit>30{return "Waiting for all replies".into()}
        let elapsed=self.start.map_or(Duration::ZERO,|s|s.elapsed());
        let remaining=Duration::from_secs(limit.max(0)as u64).saturating_sub(elapsed);
        if remaining.is_zero(){return "Finding a match…".into()}
        ctx.request_repaint_after(Duration::from_millis(remaining.subsec_millis()as u64+15));
        format!("Searching  ·  {}s left",remaining.as_secs_f32().ceil()as u32)
    }
    pub fn ready(&self,ctx:&Context,d:&Data)->bool{
        if !self.busy(){return true}
        let elapsed=self.start.map_or(Duration::ZERO,|s|s.elapsed());
        let wait=Duration::from_secs(Key::Deadline.number(d).clamp(0,120)as u64);
        let remaining=wait.saturating_sub(elapsed);
        ctx.request_repaint_after(if remaining.is_zero(){Duration::from_secs(120).saturating_sub(elapsed)}else{remaining});
        remaining.is_zero()&&!self.items.is_empty()
    }

}