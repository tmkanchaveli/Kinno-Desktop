//! Foreground requests are owned by a single page and active profile. Home
//! refresh is independent, but changes to add-ons invalidate both sets.
use eframe::egui::*;
use kinno_windows::{focus,model::*,servers,tmdb,providers::{self as api,Batch},tasks::{self,Pool,Ticket},storage::{Store,Result},theme::*};
use crate::{nav::{Page,Act},widgets::*};
use std::{collections::{BTreeMap,BTreeSet,VecDeque},time::{Duration,Instant}};
mod manage;
mod watching;
pub(crate) mod successor;
use manage::Manage;
#[derive(Default)]
pub struct Status{catalogs:usize,pub libraries:crate::sourcing::LibrarySearch,pub automatic:Option<String>,pub query:String,pub busy:bool,pub error:Option<String>}
const CATALOG_PAGE:usize=12;
impl Status{
    pub fn catalog_limit(&self)->usize{self.catalogs.max(CATALOG_PAGE)}
    pub fn strip(&self,ui:&mut Ui,label:&str)->Act{
        if self.busy{note(ui,label,DIM)}
        if let Some(error)=&self.error{
            note(ui,error,FG);
            let r=slot(ui,55.);
            if click(ui,"retry-service",rect(r.left(),r.top(),137.,46.),"Try again",Icon::Retry,true,Tone::Neutral){return Act::Retry}
        }
        Act::Idle
    }
    pub fn set(&self,act:&mut Act,ui:&mut Ui,label:&str){
        if matches!(self.strip(ui,label),Act::Retry){*act=Act::Retry}
    }
}
pub(super) fn catalog_source(s:&Shelf)->bool{s.source.starts_with("addon-")||s.source.starts_with("server-")}
enum BatchReply{Addon(Batch,bool),Server(servers::Page)}
struct CatalogJob{
    id:String,name:String,skip:usize,task:Option<Ticket<BatchReply>>
}
#[derive(Default)]
struct Feed{
    checked:bool,requested:BTreeSet<String>,queue:VecDeque<CatalogJob>,running:Vec<CatalogJob>,pub status:Status,errors:BTreeMap<String,String>,
}
impl Feed{
    fn load(&mut self,d:&Data,only:Option<(&str,usize)>){
        if only.is_none(){
            let keep=self.status.catalog_limit();
            *self=Self::default();
            self.status.catalogs=keep;
        }
        self.enqueue(d,only);
    }
    fn enqueue(&mut self,d:&Data,only:Option<(&str,usize)>){
        self.checked=true;
        let mut rows=0;
        for shelf in d.active().shelves.iter().filter(|s|!s.hidden&&!s.duplicate&&catalog_source(s)){
            if only.is_some_and(|(key,_)|key!=shelf.id){continue}
            if only.is_none()&&shelf.discovery.is_none(){
                rows+=1;
                if rows>self.status.catalog_limit(){continue}
            }
            if !self.requested.insert(shelf.id.clone())&&(only.is_none()||self.queue.iter().chain(self.running.iter()).any(|t|t.id==shelf.id)){continue}
            self.errors.remove(&shelf.id);
            self.queue.push_back(CatalogJob{id:shelf.id.clone(),name:shelf.title.clone(),skip:only.map_or(0,|v|v.1),task:None});
        }
        self.status.busy=!self.queue.is_empty()||!self.running.is_empty();
    }
    fn tick(&mut self,ctx:&Context,pool:&Pool,store:&mut Store)->Result<()>{
        if !self.checked{self.load(store.data(),None)}
        let mut completed=vec![];
        self.running.retain_mut(|job|{
            let Some(r)=Ticket::take(&mut job.task)else{return true};
            match r{
                Ok(batch)=>completed.push((job.id.clone(),job.skip,batch)),
                Err(e)=>{self.errors.insert(job.id.clone(),format!("{} · {e}",job.name));}
            }
            false
        });
        if !completed.is_empty(){
            store.edit(|d|{
                let p=d.active_mut();
                for(id,skip,batch) in completed{
                    match batch{
                        BatchReply::Addon(batch,paging)=>api::apply_batch(p,&id,skip,paging,batch),
                        BatchReply::Server(page)=>servers::apply(p,&id,skip,page)
                    }
                }
                Ok(())
            })?;
        }
        while self.running.len()<3{
            let Some(mut job)=self.queue.pop_front()else{break};
            let d=store.data();let skip=job.skip;
            let Some(s)=d.active().shelves.iter().find(|s|s.id==job.id)else{continue};
            job.task=if let Some(id)=s.source.strip_prefix("server-"){
                let Some(server)=servers::connected(d.active()).find(|c|c.id==id).cloned()else{continue};
                let lib=s.catalog.clone();
                Some(pool.submit(ctx,move|agent,_|server.library(agent,&lib,skip).map(BatchReply::Server)))
            }else{
                let Some(a)=d.addons().iter().find(|a|a.enabled&&a.identity()==s.source).cloned()else{continue};
                let Some(c)=a.catalogs.iter().find(|c|c.kind==s.kind&&c.id==s.catalog).cloned()else{continue};
                Some(pool.submit(ctx,move|agent,_|api::catalog(agent,&a,&c,"",skip,None).map(|b|BatchReply::Addon(b,c.paging))))
            };
            self.running.push(job)
        }
        self.status.busy=!self.queue.is_empty()||!self.running.is_empty();
        self.status.error=self.errors.values().next().cloned();
        Ok(())
    }
}
enum Reply{
    BoxPage(usize,servers::Page),Dossier(Box<tmdb::Details>),ServerDetail(Box<Title>,Vec<servers::Projection>),Detail(Box<Title>),Hits(Vec<Title>),
}
#[derive(Default)]
struct Route{
    lookup:Option<crate::sourcing::Lookup>,
    page:Page,query:String,due:Option<Instant>,jobs:Vec<Option<Ticket<Reply>>>,answers:BTreeMap<usize,Reply>,failures:Vec<String>,pub status:Status,
}
impl Route{
    fn box_request(&mut self,ctx:&Context,pool:&Pool,d:&Data,skip:usize){
        let Page::BoxSet(key)=&self.page else{return};
        let Some(t)=crate::browse::find(d,key)else{return};
        if let Some(item)=t.server.clone().or_else(||servers::Item::parse(&t.id))&&let Some(c)=item.active(d.active()).cloned(){
            self.jobs=vec![Some(pool.submit(ctx,move|agent,_|c.collection(agent,&item,skip).map(|page|Reply::BoxPage(skip,page))))];
            self.status.busy=true;self.status.error=None;self.failures.clear();
        }else{self.status.error=Some("Check this library in Media servers.".into())}
    }
    fn begin(&mut self,ctx:&Context,pool:&Pool,d:&Data){
        let mut jobs=vec![];
        if matches!(self.page,Page::BoxSet(_)){self.box_request(ctx,pool,d,0);return}
        match &self.page{
            Page::Search if self.query.chars().count()>=2=>{
                if let Ok(client)=tmdb::Client::from_data(d){
                    let q=self.query.clone();
                    jobs.push(Some(pool.submit(ctx,move|agent,_|client.search(agent,&q).map(Reply::Hits))));
                }
                for server in servers::connected(d.active()).take(12).cloned(){
                    let q=self.query.clone();
                    jobs.push(Some(pool.submit(ctx,move|agent,token|server.search(agent,&q,token).map(Reply::Hits))));
                }
                for a in d.addons().iter().filter(|a|a.enabled&&!a.needs_setup){
                    for c in a.catalogs.iter().filter(|c|c.search){
                        let (q,a,c)=(self.query.clone(),a.clone(),c.clone());
                        jobs.push(Some(pool.submit(ctx,move|agent,_|api::catalog(agent,&a,&c,&q,0,None).map(|r|Reply::Hits(r.titles)))));
                        if jobs.len()==24{break}
                    }
                    if jobs.len()==24{break}
                }
            }
            Page::Detail(key)=>{
                if let Some(t)=crate::browse::find(d,key)&&let Some(item)=t.server.clone().or_else(||servers::Item::parse(&t.id)){
                    if let Some(server)=item.active(d.active()).cloned(){
                        let metadata=if server.use_catalog_metadata{d.addons().to_vec()}else{vec![]};
                        jobs.push(Some(pool.submit(ctx,move|agent,token|{
                            let (title,states)=server.detail(agent,&item,&metadata,token)?;
                            Ok(Reply::ServerDetail(Box::new(title),states))
                        })));
                    }else{self.status.error=Some("Reconnect this server or enable the library in Settings.".into())}
                }else if let Some(t)=crate::browse::find(d,key)&&t.provider!="local"&&t.provider!="fixture"
                    &&let Some(prefs)=tmdb::Choices::for_title(d,t)
                    &&d.active().discovery.extras.get(key).is_none_or(|x|x.partial||!x.fresh_for(d.active())){
                    let saved=d.active().discovery.extras.get(key).and_then(|v|v.original.as_deref()).unwrap_or(t);
                    let mut title=saved.clone();
                    if title.provider=="tmdb"{title.episodes.clear()}
                    let public=title.needs_metadata()&&title.provider=="starter"&&tmdb::starter::active(d);
                    let client=tmdb::Client::from_data(d);
                    let addons=if title.needs_metadata()&&title.provider!="tmdb"{api::metadata_routes(d,&title)}else{vec![]};
                    jobs.push(Some(pool.submit(ctx,move|agent,token|{
                        for (a,lookup) in addons{
                            tasks::check(token)?;
                            if let Ok(source)=api::metadata_at(agent,&a,&title.kind,&lookup,&title.id){title=source;break}
                        }
                        if public&&title.needs_metadata(){
                            tasks::check(token)?;
                            if let Ok(source)=tmdb::starter::details(agent,&title.kind,&title.id){title=source}
                        }
                        tasks::check(token)?;
                        match client.and_then(|c|c.details(agent,token,title.clone(),prefs)){
                            Ok(all)=>Ok(Reply::Dossier(Box::new(all))),
                            Err(_)if !title.episodes.is_empty()=>Ok(Reply::Detail(Box::new(title))),
                            Err(e)=>Err(e)
                        }
                    })));
                }else if let Some(t)=crate::browse::find(d,key)&&t.needs_metadata()&&t.provider!="local"&&t.provider!="fixture"{
                    let addons=api::metadata_routes(d,t);
                    let public=t.provider=="starter"&&tmdb::starter::active(d);
                    if !addons.is_empty()||public{
                        let (kind,id)=(t.kind.clone(),t.id.clone());
                        jobs.push(Some(pool.submit(ctx,move|agent,token|{
                            let mut last=None;
                            for (a,lookup) in addons{
                                tasks::check(token)?;
                                match api::metadata_at(agent,&a,&kind,&lookup,&id){Ok(t)=>return Ok(Reply::Detail(Box::new(t))),Err(e)=>last=Some(e)}
                            }
                            if public{
                                tasks::check(token)?;
                                return tmdb::starter::details(agent,&kind,&id).map(|t|Reply::Detail(Box::new(t)))
                            }
                            Err(last.unwrap_or_else(||"No metadata source found.".into()))
                        })))
                    }
                }
            }
            Page::Sources(key,i)=>{
                if let Some(t)=crate::browse::find(d,key){
                    let lookup=crate::sourcing::Lookup::begin(ctx,pool,d,t,*i);
                    self.status.busy=lookup.busy();
                    self.status.error=lookup.error.clone();
                    self.lookup=Some(lookup);
                }
                return
            }
            _=>{}
        }
        self.status.busy=!jobs.is_empty();self.jobs=jobs;
    }
    fn tick(&mut self,ctx:&Context,pool:&Pool,store:&mut Store,page:&Page,query:&str,automatic:bool)->Result<bool>{
        let q=if *page==Page::Search{query.trim()}else{""};
        if &self.page!=page||self.query!=q{
            *self=Self{page:page.clone(),query:q.into(),..Default::default()};
            self.status.query=q.to_owned();
            if page==&Page::Search{
                store.results(vec![]);
                if q.chars().count()>=2&&(tmdb::configured(store.data())||servers::connected(store.data().active()).next().is_some()||store.data().addons().iter().any(|a|a.enabled&&a.catalogs.iter().any(|c|c.search))){
                    self.due=Some(Instant::now()+Duration::from_millis(280));self.status.busy=true;
                }
            }else{
                self.begin(ctx,pool,store.data())
            }
        }
        if let Some(t)=self.due{
            if Instant::now()>=t{self.due=None;self.begin(ctx,pool,store.data())}
            else{ctx.request_repaint_after(t.saturating_duration_since(Instant::now())+Duration::from_millis(24))}
        }
        let mut changed=false;
        if let Page::Sources(key,idx)=page&&let Some(lookup)=&mut self.lookup{
            let updated=lookup.poll(ctx,pool,store.data());
            self.status.busy=lookup.busy();
            self.status.libraries=lookup.libraries;
            if updated{
                self.status.error=lookup.error.clone();
                let d=store.data();let Some(t)=crate::browse::find(d,key)else{return Ok(false)};
                let Some(ep)=t.episodes.get(*idx)else{return Ok(false)};
                let k=t.episode_key(ep);
                let mut list=lookup.items.clone();
                let had=d.active().fetched.get(&k).is_some_and(|s|!s.is_empty());
                // Do not pull a previously visible choice out from under a
                // user during an intermediate refresh.
                if self.status.busy&&had&&let Some(prior)=d.active().fetched.get(&k){
                    let mut seen=list.iter().map(kinno_windows::selection::identity).collect::<BTreeSet<_>>();
                    for s in prior{
                        if list.len()>=500{break}
                        if seen.insert(kinno_windows::selection::identity(s)){list.push(s.clone())}
                    }
                }
                if !list.is_empty()||!self.status.busy&&self.status.error.is_none(){store.streams(k.clone(),list)}
                if !had&&store.data().active().fetched.get(&k).is_some_and(|v|!v.is_empty())&&focus::current().is_none(){focus::request("source-0")}
            }
            let d=store.data();
            self.status.automatic=(automatic&&lookup.busy()).then(||lookup.waiting_for(ctx,d));
            if !automatic{return Ok(false)}
            let Some(t)=crate::browse::find(d,key)else{return Ok(false)};
            let Some(ep)=t.episodes.get(*idx)else{return Ok(false)};
            if kinno_windows::selection::preferred(d,t,ep,&lookup.items,None){return Ok(true)}
            if !lookup.ready(ctx,d){return Ok(false)}
            return Ok(!lookup.busy()||!kinno_windows::selection::automatic_for(d,t,ep,&lookup.items,None).is_empty())
        }
        for (i,j) in self.jobs.iter_mut().enumerate(){
            if let Some(result)=Ticket::take(j){
                changed=true;
                match result{Ok(reply)=>{self.answers.insert(i,reply);},Err(e)=>self.failures.push(e)}
            }
        }
        if !changed{return Ok(false)}
        self.status.busy=self.jobs.iter().any(Option::is_some);
        self.status.error=self.failures.first().cloned();
        match page{
            Page::BoxSet(key)=>{
                if let Some(Reply::BoxPage(skip,page))=self.answers.remove(&0){
                    store.edit(|d|{
                        let p=d.active_mut();
                        let mut before=p.boxes.get(key).cloned().unwrap_or_default();
                        if skip==0{before.keys.clear()}else if before.next!=skip{return Ok(())}
                        let count=before.keys.len();
                        for t in page.titles{
                            if !before.keys.contains(&t.key())&&t.key()!=*key{before.keys.push(t.key());}
                            api::update_title(p,t);
                        }
                        before.more=before.keys.len()>count&&before.keys.len()<2000&&page.more;
                        before.next=skip+page.count;before.updated=now();
                        p.boxes.insert(key.clone(),before);
                        Ok(())
                    })?
                }
            }
            Page::Detail(key)=>{
                match self.answers.remove(&0){
                    Some(Reply::Dossier(value))if value.title.key()==*key=>{
                        if value.extra.partial{self.status.error=Some("Some title details couldn’t load.".into())}
                        store.edit(|d|{tmdb::apply_details(d.active_mut(),*value);Ok(())})?;
                        return Ok(true)
                    }
                    Some(Reply::Detail(t))if t.key()==*key=>{store.edit(|d|{api::update_title(d.active_mut(),*t);Ok(())})?;return Ok(true)}
                    Some(Reply::ServerDetail(t,states))if t.key()==*key=>{store.edit(|d|{servers::apply_detail(d.active_mut(),*t,states);Ok(())})?;return Ok(true)}
                    _=>{}
                }
            }
            Page::Search=>{
                let mut seen=BTreeSet::new();let mut all=Vec::new();
                for r in self.answers.values(){
                    if let Reply::Hits(titles)=r{
                        // A later provider may be the only one linking the ID
                        // to another catalog. Preserve that evidence for display
                        // without copying its IDs into the first provider's data.
                        all.extend(titles.iter().filter(|t|seen.insert((&t.kind,&t.id,&t.external_ids)))
                            .take(300usize.saturating_sub(all.len())).cloned())
                    }
                }
                store.results(all)
            }
            _=>{}
        }
        Ok(false)
    }
}
#[derive(Default)]
pub struct Connections{
    watching:watching::Watching,
    pub marks:Marks,manage:Manage,feed:Feed,route:Route,pub play_after:Option<String>,pub auto:Option<(String,usize)>
}
impl Connections{
    pub fn tick(&mut self,ctx:&Context,pool:&Pool,store:&mut Store,page:&Page,query:&str)->Result<Act>{
        if store.data().active().needs_pin()||page==&Page::Profiles{
            self.watching=Default::default();
            return Ok(Act::Idle)
        }
        if *page!=Page::Addons{self.manage=Manage::default()}
        if !matches!(page,Page::Detail(id) if Some(id)==self.play_after.as_ref()){self.play_after=None}
        if !matches!(page,Page::Sources(id,i) if self.auto.as_ref().is_some_and(|(k,j)|k==id&&j==i)){self.auto=None}
        if !self.feed.checked{
            store.edit(|d|{api::reconcile(d);Ok(())})?;
        }
        if let Page::Catalog(id)=page&&self.feed.checked&&!self.feed.requested.contains(id){
            self.feed.load(store.data(),Some((id,0)))
        }
        self.feed.tick(ctx,pool,store)?;
        self.watching.tick(ctx,pool,store,page)?;
        self.marks.tick(ctx,pool,store)?;
        if self.auto.is_some()&&ctx.input(|i|i.key_pressed(Key::Tab)||i.key_pressed(Key::ArrowDown)||i.key_pressed(Key::ArrowUp)||i.raw_scroll_delta!=Vec2::ZERO){
            self.auto=None;
        }
        if self.route.tick(ctx,pool,store,page,query,self.auto.is_some())?{
            if let Some(id)=self.play_after.take()&&let Some(t)=crate::browse::find(store.data(),&id){
                return Ok(Act::Choose(id,t.resume_index(store.data().active())))
            }
            if let Some((key,i))=self.auto.take(){return Ok(Act::Choose(key,i))}
        }
        Ok(Act::Idle)
    }
    pub fn status(&self,page:&Page)->&Status{
        if matches!(page,Page::Home|Page::Addons|Page::Shelf(_)|Page::Explore(crate::nav::Explore{source:Some(_),..})|Page::Catalog(_)){&self.feed.status}else{&self.route.status}
    }
    pub fn adopt(&mut self,key:&str,i:usize,lookup:crate::sourcing::Lookup){
        self.auto=None;
        let status=Status{busy:lookup.busy(),error:lookup.error.clone(),..Status::default()};
        self.route=Route{page:Page::Sources(key.into(),i),status,lookup:Some(lookup),..Route::default()};
    }
    pub fn scan_libraries(&mut self,ctx:&Context,pool:&Pool,d:&Data,page:&Page){
        if let Page::Sources(key,i)=page&&self.route.page==*page&&let Some(search)=&mut self.route.lookup&&let Some(t)=crate::browse::find(d,key){
            self.auto=None;
            search.scan_libraries(ctx,pool,d,t,*i);
            self.route.status.libraries=search.libraries;
            self.route.status.busy=search.busy();
        }
    }
    pub fn refresh(&mut self,page:&Page,d:&Data){
        self.watching=Default::default();
        if matches!(page,Page::Home|Page::Addons|Page::Shelf(_)|Page::Explore(crate::nav::Explore{source:Some(_),..})|Page::Catalog(_)){self.feed.load(d,None)}
        else{self.route=Route::default()}
    }
    pub fn box_page(&mut self,ctx:&Context,pool:&Pool,d:&Data,skip:usize){self.route.box_request(ctx,pool,d,skip)}
    pub fn more_catalogs(&mut self,d:&Data){
        let next=self.feed.status.catalog_limit();
        self.feed.status.catalogs=next.saturating_add(CATALOG_PAGE);
        self.feed.enqueue(d,None);
        if let Some(shelf)=d.active().shelves.iter().filter(|s|!s.hidden&&!s.duplicate&&s.discovery.is_none()&&catalog_source(s)).nth(next){
            focus::request(format!("browse-catalog-{:x}",Id::new(&shelf.id).value()))
        }
    }
    pub fn page(&mut self,d:&Data,id:&str,skip:usize){self.feed.load(d,Some((id,skip)))}
    pub fn back(&mut self)->bool{self.manage.back()}
    pub fn offer(&mut self,address:&str){self.manage=Manage::default();self.manage.offer(address)}
    pub fn show(&mut self,ui:&mut Ui,pool:&Pool,store:&mut Store)->Act{
        let (act,changed)=self.manage.show(ui,pool,store,&self.feed.status);
        if changed{self.feed=Feed::default();self.route=Route::default()}
        act
    }
}

#[derive(Default)]
pub struct Marks{
    pending:Option<Ticket<(String,bool)>>,
    failed:bool
}
impl Marks{
    pub fn retry(&mut self){self.failed=false}
    pub fn busy(&self)->bool{self.pending.is_some()}
    fn tick(&mut self,ctx:&Context,pool:&Pool,store:&mut Store)->Result<()>{
        if let Some(answer)=Ticket::take(&mut self.pending){
            self.failed=true;
            let (key,desired)=answer.map_err(|_|"Saved here. Retry watched changes in Media servers.")?;
            store.edit(|d|{
                let marks=&mut d.active_mut().server_marks;
                if marks.get(&key)==Some(&desired){marks.remove(&key);}
                Ok(())
            })?;
            self.failed=false
        }
        if self.failed||self.busy(){return Ok(())}
        let p=store.data().active();
        for (k,&desired) in &p.server_marks{
            let Some(item)=servers::Item::parse(k)else{continue};
            let Some(c)=item.active(p).cloned()else{continue};
            let key=k.clone();
            self.pending=Some(pool.submit(ctx,move|agent,_|{c.played(agent,&item.id,desired)?;Ok((key,desired))}));
            break
        }
        Ok(())
    }
}

