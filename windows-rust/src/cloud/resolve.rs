//! A source remains inert until reviewed. Availability never creates a file
//! or a private link. Only the active picker can consume the reply.
use super::*;
use kinno_windows::{providers,selection,peer};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Resolve {
    episode:String,
    checked:bool,
    check:Option<Check>,
    status:String,
    refocus:Option<String>,
    prompt:Option<Prompt>,
}
struct Check {
    provider:String,
    explicit:bool,
    before:Vec<String>,
    task:Option<Ticket<Reply>>,
}
struct Prompt{
    source:Source,
    return_id:String,
    files:Vec<FileChoice>,
    message:String,
    preparing:Option<Ticket<Reply>>,
    connecting:Option<Ticket<peer::Stream>>,
    peer:Option<peer::Review>,
    scope:Option<peer::Scope>,
}
fn pending_source(s:&Source)->bool{
    s.debrid.as_ref().is_some_and(|c|c.cached.is_none()&&c.provider().is_none())
}
fn group(rows:&[Source],provider:&str)->Vec<Source>{
    rows.iter().filter(|s|s.provider==provider&&s.debrid.is_some()).cloned().collect()
}
fn keys(group:&[Source])->Vec<String>{group.iter().map(selection::identity).collect()}

impl Resolve{
    pub fn prompt(&mut self,store:&mut Store,episode:String,source:Source,anchor:String)->Result<()>{
        let p=store.data().active();
        if !providers::eligible(p,&source){return Err("This source changed. Pick another source.".into())}
        let (peer,scope)=if let Some(candidate)=source.peer.clone(){
            let settings=peer::Settings::from(&p.settings);
            let scope=match p.peer_scope()?{
                Some(s)=>s,
                None=>store.edit(|d|d.active_mut().ensure_peer_scope())?,
            };
            (Some(peer::Review::new_for(scope,&settings,candidate)?),Some(scope))
        }else{(None,None)};
        self.episode=episode;
        self.check=None;
        self.checked=true;
        self.status.clear();
        self.prompt=Some(Prompt{source,peer,scope,return_id:anchor,files:vec![],message:String::new(),preparing:None,connecting:None});
        focus::request("resolve-back");
        Ok(())
    }
    pub fn back(&mut self)->bool{
        if let Some(prompt)=self.prompt.take(){focus::request(prompt.return_id);return true}
        false
    }
    pub fn refocus(&mut self)->Option<String>{self.refocus.take()}
    pub fn checking(&self)->bool{self.check.is_some()}
    pub fn status(&self)->&str{&self.status}
    pub fn can_check(&self,choices:&[Source])->bool{choices.iter().any(pending_source)}
    pub fn check(&mut self,ctx:&Context,p:&Profile,pool:&Pool,explicit:bool){
        if self.check.is_some()||self.prompt.is_some(){return}
        let Some(rows)=p.fetched.get(&self.episode)else{return};
        let Some(s)=rows.iter().find(|s|pending_source(s))else{return};
        let items=group(rows,&s.provider);
        let result=if explicit{Job::availability(p,&items)}else{Job::preflight(p,&items)};
        self.status.clear();
        match result{
            Ok(Some(job))=>{
                self.check=Some(Check{explicit,provider:s.provider.clone(),before:keys(&items),task:Some(run(ctx,pool,job))});
            }
            Ok(None)=>{}
            Err(e)=>self.status=e,
        }
    }
    fn reviewed(&mut self,store:&mut Store){
        let Some(check)=&mut self.check else{return};
        let Some(answer)=commit(&mut check.task,store)else{return};
        let check=self.check.take().unwrap();
        if check.explicit{focus::request("source-check")}
        let p=store.data().active();
        let Some(rows)=p.fetched.get(&self.episode)else{return};
        let mut batch=group(rows,&check.provider);
        if keys(&batch)!=check.before{return}
        let checked=match answer{
            Ok(Outcome::Availability(rows))=>rows,
            Ok(_)=>return,
            Err(e)=>{self.status=e;return}
        };
        providers::merge_availability(p,&mut batch,checked);
        let pending=batch.iter().any(pending_source);
        self.status=if batch.is_empty(){"No cached files in this group.".into()}
            else if pending{"Some files still need checking.".into()}else{"Availability updated.".into()};
        let ids=check.before.into_iter().collect::<BTreeSet<_>>();
        let mut items=rows.clone();
        let first=items.iter().position(|s|s.debrid.is_some()&&ids.contains(&selection::identity(s))).unwrap_or(items.len());
        items.retain(|s|s.debrid.is_none()||!ids.contains(&selection::identity(s)));
        items.splice(first..first,batch);
        if check.explicit&&!items.iter().any(pending_source){
            if let Some(s)=items.first(){
                self.refocus=Some(selection::identity(s));
            }else{focus::request("configure")}
        }
        store.streams(self.episode.clone(),items);
    }
    pub fn show(&mut self,ui:&mut Ui,art:&mut crate::art::Art,store:&mut Store,pool:&Pool,key:&str,i:usize,busy:bool)->Option<Act>{
        let t=crate::browse::find(store.data(),key)?;
        let ep=t.episodes.get(i)?;
        let episode=t.episode_key(ep);
        if self.episode!=episode{*self=Self{episode,..Default::default()}}
        if busy{self.check=None;self.checked=false;self.status.clear()}
        if let Some(prompt)=self.prompt.as_mut(){
            let title=t.clone();
            let result=prompt.show(ui,art,store,pool,title,i);
            if matches!(result,Act::Cloud(_)){self.prompt=None}
            return Some(result)
        }
        if !busy&&!self.checked{
            self.checked=true;
            self.check(ui.ctx(),store.data().active(),pool,false)
        }
        self.reviewed(store);
        None
    }
}

impl Prompt{
    fn approve(&mut self,ctx:&Context,store:&Store,pool:&Pool,ep:&Episode,file:Option<&FileChoice>)->Result<()>{
        let p=store.data().active();
        if !providers::eligible(p,&self.source){return Err("The profile or account changed. Choose a source again.".into())}
        if self.source.peer.is_some(){
            let settings=peer::Settings::from(&p.settings);
            let consent=self.peer.take().ok_or("Review this source again.")?.confirm(settings.upload)?;
            let root=store.root().to_owned();
            let scope=p.peer_scope()?.filter(|s|Some(*s)==self.scope).ok_or("This profile changed. Select the source again.")?;
            self.connecting=Some(pool.submit(ctx,move |_,alive|peer::Stream::open_for(consent,scope,&settings,&root,alive)));
        }else{
            let job=if let Some(f)=file{Job::choose(p,f)?}else{Job::resolve(p,&self.source,ep)?};
            job.check_profile(p)?;
            self.preparing=Some(run(ctx,pool,job));
        }
        focus::request("resolve-back");
        Ok(())
    }
    fn show(&mut self,ui:&mut Ui,art:&mut crate::art::Art,store:&mut Store,pool:&Pool,title:Title,i:usize)->Act{
        let ready=if let Some(result)=Ticket::take(&mut self.connecting){
            match result{
                Ok(stream) if providers::eligible(store.data().active(),&self.source)&&store.data().active().peer_scope()==Ok(self.scope)=>{
                    let mut src=self.source.clone();
                    src.peer=None;src.info_hash.clear();src.uri=stream.url().to_owned();
                    Some((src,Some(stream)))
                }
                Ok(_)=>{self.message="This source changed. Start again.".into();None}
                Err(e)=>{self.message=e;None}
            }
        }else{
            match commit(&mut self.preparing,store){
                Some(Ok(Outcome::Playable(item)))=>Some((*item,None)),
                Some(Ok(Outcome::Choose(files))) if !files.is_empty()=>{
                    self.files=files;focus::request("resolve-file-0");None
                }
                Some(Err(e))=>{self.message=e;None}
                Some(Ok(_))=>{self.message="No playable files were returned.".into();None}
                None=>None
            }
        };
        if let Some((source,peer))=ready{
            return Act::Cloud(Box::new(Playback{title,episode:i,source,return_id:self.return_id.clone(),cloud:false,peer}))
        }
        let p=store.data().active();
        let peer=self.source.peer.is_some();
        let ep=&title.episodes[i];
        let pending=self.preparing.is_some()||self.connecting.is_some();
        let files=!self.files.is_empty();
        let heading=if files{"Choose a file"}else if peer{"Peer playback"}else{"Prepare source"};
        let b=Bounds::get(ui);
        let (x,w,pad)=crate::browse::source_surface(ui,art,store.data(),&title,ep);
        let h=rect(x+pad,16.,w-2.*pad-54.,46.);
        line(ui.painter(),h,heading,bold(if w<444.{23.}else{27.}),FG);
        describe(ui,h,heading,true);
        if click(ui,"back",rect(b.w-pad-44.,17.,44.,44.),"Back to sources",Icon::Close,false,Tone::Neutral){return Act::Back}
        let mut act=Act::Idle;
        let mut approve=false;
        let mut file=None;
        vertical(ui,if files{"resolve-files"}else{"resolve-review"},rect(x+pad-4.,72.,w-2.*pad+11.,b.h-78.),|ui|{
            let name=if ep.number>0{format!("{}   ·   {}",title.name,ep.label())}else{title.name.clone()};
            caption(ui,&name);
            ui.add_space(14.);
            let r=slot(ui,58.);
            let badge=Rect::from_min_size(r.left_top()+vec2(3.,3.),vec2(40.,40.));
            raised(ui.painter(),badge,20);
            icon(ui.painter(),badge.center(),21.,ACCENT,Icon::Bolt);
            let label=r.shrink2(vec2(3.,0.));
            let block=rect(label.left()+54.,label.top()+1.,label.width()-54.,49.);
            paragraph(ui.painter(),block,&self.source.name,bold(18.),FG,2);
            describe(ui,block,&self.source.name,false);
            if !self.source.detail.is_empty(){note(ui,&self.source.detail,DIM)}
            ui.add_space(9.);
            if pending{
                note(ui,if peer{"Connecting to peers…"}else{"Preparing a private link…"},FOCUS);
            }else if !self.message.is_empty(){
                note(ui,&self.message,ERROR);
                if !peer{note(ui,"If the request reached your service, the item may already be in your account.",DIM)}
            }else if files{
                note(ui,"More than one file matches. Select the one to play.",DIM);
                for (n,f) in self.files.iter().enumerate(){
                    let r=slot(ui,74.);
                    if row(ui,&format!("resolve-file-{n}"),r,&f.name,&detail(&f.folder,f.size),Some(Icon::Play),None).clicked(){
                        file=Some(f.clone());approve=true;
                    }
                }
            }else{
                let upload=peer&&peer::Settings::from(&p.settings).upload;
                if peer{
                    note(ui,"Other peers can see your IP address. Only stream files you have permission to use.",FG);
                    note(ui,if upload{"Uploading is enabled. You will share parts of this file with other peers."}else{"Uploading is off for this profile."},if upload{FOCUS}else{DIM})
                }else if let Some(provider)=Settings::from_profile(p).provider{
                    if provider==Provider::Torbox{
                        note(ui,"Torbox may add this cached item to your account. You can choose the file if several match.",FG);
                    }else{note(ui,"Ask Premiumize for a private playback link. You can choose the file if several match.",FG)}
                }
                ui.add_space(12.);
                let r=slot(ui,60.);
                let primary=if upload{"Play and share"}else if peer{"Connect and play"}else{"Prepare and play"};
                let paired=r.width()>=391.;
                let a=if paired{(r.width()-12.)*0.54}else{r.width()};
                if click(ui,"resolve-approve",rect(r.left(),r.top(),a,49.),primary,Icon::Play,true,Tone::Primary){approve=true}
                if paired{
                    if text_button(ui,"resolve-back",rect(r.left()+a+12.,r.top(),r.width()-a-12.,49.),"Back to sources",Tone::Neutral){act=Act::Back}
                    return
                }
            }
            let r=slot(ui,58.);
            if text_button(ui,"resolve-back",rect(r.left(),r.top(),r.width().min(390.),49.),if pending{"Cancel"}else{"Back to sources"},Tone::Neutral){act=Act::Back}
        });
        if approve&&let Err(e)=self.approve(ui.ctx(),store,pool,ep,file.as_ref()){
            self.message=e;focus::request("resolve-back")
        }
        act
    }
}
