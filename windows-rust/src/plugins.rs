//! Repositories install into one profile. Running a scraper, granting it
//! access to the network and applying its form are separate decisions.
use crate::{nav::Act, sourcing::{dispatch,ScriptResult}, widgets::*};
use eframe::egui::*;
use kinno_windows::{
    focus, integrations::plugins::{self as api, Job, Outcome, Plugins, Repository, Review, Scraper},
    model::Data, storage::{Result,Store}, tasks::{Pool,Ticket}, theme::*,
};
use serde_json::{Value,json};

#[derive(Default)]
enum Panel {
    #[default] Directory,
    Add,
    Inspect(Review),
    Repo,
    Remove,
    Edit(Editor),
    Test{ id:String, result:Option<Result<api::TestSummary>> },
}
struct Editor {
    id:String, values:Value, before:Value,
    field:Option<usize>, discard:bool, confirm_reset:bool,
}
#[derive(Default)]
pub struct Manager {
    panel:Panel,
    selected:Option<usize>,
    scraper:usize,
    address:String,
    task:Option<Ticket<api::Reply>>,
    form:Option<Ticket<ScriptResult>>,
    probe:Option<Ticket<api::TestReply>>,
    message:String, error:String,
    wide:bool, unavailable:bool,
}

fn change<T>(store:&mut Store, f:impl FnOnce(&mut Data)->Result<T>)->Result<T>{
    store.edit(|d|{
        let out=f(d)?;
        // Results can contain signed URLs. On any package, permission or field
        // change, on-screen sources must be obtained again, including shares.
        for p in &mut d.profiles {
            for list in p.fetched.values_mut(){
                list.retain(|s|!s.provider.starts_with("plugin-"));
            }
        }
        Ok(out)
    })
}
fn action(ui:&mut Ui,id:&str,label:&str,symbol:Icon,tone:Tone)->bool{
    let r=slot(ui,55.);
    let w=(ui.painter().layout_no_wrap(label.to_owned(),medium(16.),FG).size().x+80.).max(150.).min(r.width());
    click(ui,id,rect(r.left(),r.top()+4.,w,46.),label,symbol,true,tone)
}
fn title(ui:&mut Ui,name:&str,detail:&str){
    let r=slot(ui,75.);
    describe(ui,r,&format!("{name}, {detail}"),true);
    line(ui.painter(),rect(r.left(),r.top()+3.,r.width(),32.),name,bold(23.),FG);
    line(ui.painter(),rect(r.left(),r.top()+33.,r.width(),28.),detail,medium(15.),DIM);
    ui.painter().hline(r.x_range(),r.bottom()-1.,Stroke::new(1.,LINE));
    ui.add_space(9.);
}
fn control(ui:&mut Ui,id:&str,label:&str,sub:&str,on:bool)->bool{
    let r=slot(ui,67.);
    toggle_row(ui,id,r,label,sub,on).clicked()
}
fn status(s:&Scraper)->&'static str{
    if !s.manifest_enabled{"Disabled by the author"}
    else if !s.compatible{if cfg!(windows) { "Unavailable on Windows" } else { "Unavailable on macOS" }}
    else if !s.installed(){"Review to install"}
    else if !s.enabled{"Off"}
    else if s.network{"Network access granted"}
    else{"No network access"}
}

impl Manager {
    fn busy(&self)->bool{self.task.is_some()||self.form.is_some()||self.probe.is_some()}
    fn clear_status(&mut self){self.message.clear();self.error.clear()}
    fn directory_focus(&self)->String{self.selected.map_or_else(||"plugin-add".into(),|n|format!("plugin-repo-{n}"))}
    fn return_target(&self)->String{
        match &self.panel{
            Panel::Inspect(_)=>"plugin-install".into(),
            Panel::Repo if self.form.is_some()=>format!("plugin-fields-{}",self.scraper),
            Panel::Repo=>"plugin-refresh".into(),
            _=>"plugin-address".into()
        }
    }
    pub fn back(&mut self)->bool{
        self.clear_status();
        if self.probe.take().is_some(){self.panel=Panel::Repo;focus::request(format!("plugin-test-{}",self.scraper));return true}
        if self.busy(){
            focus::request(self.return_target());self.task=None;self.form=None;return true
        }
        match &mut self.panel {
            Panel::Inspect(info)=>{
                self.panel=if info.is_update(){Panel::Repo}else{Panel::Add};
                focus::request(self.return_target())
            }
            Panel::Remove=>{self.panel=Panel::Repo;focus::request("plugin-remove")}
            Panel::Test{..}=>{self.panel=Panel::Repo;focus::request(format!("plugin-test-{}",self.scraper))}
            Panel::Edit(e)=>{
                if let Some(i)=e.field.take(){
                    focus::request(format!("plugin-value-{i}"))
                }else if e.discard||e.confirm_reset{
                    e.discard=false;e.confirm_reset=false;focus::request("plugin-save")
                }else if e.values!=e.before{
                    e.discard=true;focus::request("plugin-keep")
                }else{
                    self.panel=Panel::Repo;focus::request(format!("plugin-fields-{}",self.scraper))
                }
            }
            Panel::Add|Panel::Repo=>{
                self.address.clear();
                if self.wide{
                    if matches!(self.panel,Panel::Add)&&self.selected.is_some(){
                        self.panel=Panel::Repo;focus::request("plugin-add");return true
                    }
                    return false
                }
                let target=if matches!(self.panel,Panel::Add){"plugin-add".to_owned()}else{self.directory_focus()};
                self.panel=Panel::Directory;
                focus::request(target)
            }
            Panel::Directory=>return false,
        }
        true
    }
    fn job(&mut self,ctx:&Context,pool:&Pool,job:Result<Job>){
        self.clear_status();
        match job{
            Err(e)=>{self.error=e;focus::request(self.return_target())},
            Ok(job)=>{
                self.task=Some(pool.submit(ctx,move|agent,alive|job.run(agent,alive)));
                focus::request("plugin-cancel")
            }
        }
    }
    fn test(&mut self,ctx:&Context,pool:&Pool,d:&Data,id:String){
        self.clear_status();
        let request=api::test_data(d,&id).and_then(|job|{job.check_data(d)?;Ok(job)});
        self.panel=Panel::Test{id,result:match request {
            Ok(job)=>{
                self.probe=Some(pool.submit(ctx,move|agent,alive|Ok(job.run(agent,alive))));
                focus::request("plugin-cancel");
                None
            }
            Err(e)=>{focus::request("plugin-tested");Some(Err(e))}
        }};
    }
    fn tick(&mut self,store:&mut Store){
        if let Some(reply)=Ticket::take(&mut self.probe)
            &&let Panel::Test{result,..}=&mut self.panel{
            *result=Some(reply.and_then(|answer|answer.finish(store.data())));
            focus::request("plugin-tested");
        }
        if let Some(reply)=Ticket::take(&mut self.task){
            let review=!matches!(self.panel,Panel::Inspect(_));
            match reply.and_then(|reply|if review{store.edit(|d|reply.apply(d.active_mut()))}else{change(store,|d|reply.apply(d.active_mut()))}){
                Ok(Outcome::Review(info))=>{self.panel=Panel::Inspect(info);focus::request("plugin-install")}
                Ok(Outcome::Installed(id))=>{
                    self.selected=store.data().active().plugins.repositories.iter().position(|r|r.id==id);
                    self.address.clear();self.unavailable=false;self.panel=Panel::Repo;
                    self.message="Installed. Check access before using a new scraper.".into();
                    focus::request("plugin-repo-enabled")
                }
                Err(e)=>{self.error=e;focus::request(self.return_target())}
            }
        }
        if let Some(reply)=Ticket::take(&mut self.form){
            match reply.and_then(|(task,body)|{
                change(store,|d|task.apply_layout_data(d,&body))?;
                let all=api::effective(store.data());
                let s=all.scraper(&task.scraper_id).ok_or("Select this scraper again.")?;
                Ok(Editor::open(s))
            }){
                Ok(editor)=>{self.panel=Panel::Edit(editor);focus::request("plugin-value-0")}
                Err(e)=>{self.error=e;focus::request(format!("plugin-fields-{}",self.scraper))}
            }
        }
    }
    fn apply(&mut self,result:Result<()>){
        self.clear_status();
        if let Err(e)=result{self.error=e}
    }
    fn directory(&mut self,ui:&mut Ui,store:&mut Store,all:&Plugins,shared:bool){
        if control(ui,"plugins-enabled","Use plugins","Turning off clears network access",all.enabled){
            self.apply(change(store,|d|api::set_enabled(d.active_mut(),!all.enabled)));
        }
        if control(ui,"plugins-group","Group by repository","Show a publisher’s sources together",all.group_by_repository){
            self.apply(change(store,|d|api::set_grouped(d.active_mut(),!all.group_by_repository)));
        }
        ui.add_space(12.);
        if !shared&&(!self.wide||!all.repositories.is_empty())&&action(ui,"plugin-add","Add repository",Icon::Plus,Tone::Neutral){
            self.clear_status();self.panel=Panel::Add;focus::request("plugin-address");
        }
        if shared{
            note(ui,"Shared by the main profile. Access and settings are yours alone.",DIM);
        }
        if !all.repositories.is_empty(){
            caption(ui,"Repositories");
        }else if shared{
            note(ui,"No shared plugins. Check that the main profile is unlocked and has an active scraper.",DIM)
        }else if !self.wide{
            note(ui,"Add a repository to find more ways to watch. You choose which scrapers may run.",DIM)
        }
        for (n,r) in all.repositories.iter().enumerate(){
            let item=slot(ui,70.);
            let count=r.scrapers.iter().filter(|s|s.enabled&&s.network&&s.installed()).count();
            let summary=if !all.enabled||!r.enabled{"Off".into()}else if !r.network||count==0{"No network access".into()}else{format!("{count} active")};
            if row(ui,&format!("plugin-repo-{n}"),item,&r.name,&summary,Some(Icon::Orbit),self.wide.then_some(matches!(self.panel,Panel::Repo)&&self.selected==Some(n))).clicked(){
                self.address.clear();self.unavailable=false;self.selected=Some(n);self.panel=Panel::Repo;self.clear_status();
                focus::request("plugin-repo-enabled");
            }
        }
    }

    fn repository(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,repo:&Repository,active:bool,shared:bool){
        let owner=if shared{store.data().profiles.iter().find(|p|p.slot==1&&!p.needs_pin()).and_then(|p|p.plugins.repository(&repo.id))}else{Some(repo)};
        let origin=owner.map_or("",|r|r.origin.as_str());
        title(ui,&repo.name,&format!("Version {}   ·   {}",repo.version,if shared{"Shared"}else{"This profile"}));
        if !origin.is_empty(){note(ui,origin,DIM)}
        if control(ui,"plugin-repo-enabled","Use repository","Turning off also revokes access",repo.enabled){
            self.apply(change(store,|d|api::configure_shared(d,&repo.id,None,!repo.enabled,false)));
            return
        }
        if !active{
            note(ui,"Turn on Use plugins to run scrapers.",DIM)
        }else if repo.enabled{
            if control(ui,"plugin-repo-network","Allow network access","Each scraper still needs permission",repo.network){
                self.apply(change(store,|d|api::configure_shared(d,&repo.id,None,true,!repo.network)));
                return
            }
            caption(ui,"Scrapers");
            for (i,s) in repo.scrapers.iter().enumerate(){
                if !s.installed(){continue}
                if control(ui,&format!("plugin-enabled-{i}"),&s.name,status(s),s.enabled){
                    self.apply(change(store,|d|api::configure_shared(d,&repo.id,Some(&s.id),!s.enabled,false)));
                    return
                }
                if s.enabled{
                    ui.indent(("scraper",i),|ui|{
                        if repo.network{
                            if control(ui,&format!("plugin-network-{i}"),"Find videos","Search this host for titles",s.network){
                                self.apply(change(store,|d|api::configure_shared(d,&repo.id,Some(&s.id),true,!s.network)));
                            }
                        }else{note(ui,"Allow network access above to find videos.",DIM)}
                        if s.has_settings{
                            let r=slot(ui,60.);
                            if row(ui,&format!("plugin-fields-{i}"),r,"Scraper settings",&s.name,Some(Icon::Sliders),None).clicked(){
                                self.clear_status();
                                self.scraper=i;
                                let d=store.data();
                                match api::layout_data(d,&s.id).and_then(|job|dispatch(ui.ctx(),pool,d,job)){
                                    Ok(form)=>{self.form=Some(form);focus::request("plugin-cancel")}
                                    Err(e)=>self.error=e,
                                }
                            }
                        }
                        if repo.network&&s.network{
                            let r=slot(ui,63.);
                            if row(ui,&format!("plugin-test-{i}"),r,"Test scraper","Look up a sample on this host",Some(Icon::Pulse),None).clicked(){
                                self.scraper=i;
                                self.test(ui.ctx(),pool,store.data(),s.id.clone())
                            }
                        }
                    });
                }
            }
            let count=repo.scrapers.iter().filter(|s|!s.installed()).count();
            if count>0{
                let r=slot(ui,53.);
                let face=rect(r.left(),r.top()+4.,r.width().min(263.),44.);
                let label=if self.unavailable{"Hide unavailable".into()}else{format!("Unavailable scrapers ({count})")};
                if click(ui,"plugin-unavailable",face,&label,if self.unavailable{Icon::Up}else{Icon::Down},true,Tone::Quiet){
                    self.unavailable=!self.unavailable;
                }
                if self.unavailable{
                    for s in repo.scrapers.iter().filter(|s|!s.installed()){
                        note(ui,&format!("{}   ·   {}",s.name,status(s)),DIM);
                    }
                }
            }
        }
        if !shared{
            let r=slot(ui,64.);let w=(r.width()-115.).min(208.);
            if click(ui,"plugin-refresh",rect(r.left(),r.top()+8.,w,45.),"Check updates",Icon::Retry,true,Tone::Neutral){
                self.job(ui.ctx(),pool,Job::refresh(store.data().active(),&repo.id))
            }
            if text_button(ui,"plugin-remove",rect(r.left()+w+9.,r.top()+8.,104.,45.),"Remove",Tone::Quiet){
                self.clear_status();self.panel=Panel::Remove;focus::request("plugin-keep")
            }
        }
    }
    fn inspect(ui:&mut Ui,review:&Review)->bool{
        let r=review.repository();
        let detail=if r.author.is_empty(){format!("Version {}",r.version)}else{format!("{}   ·   {}",r.author,r.version)};
        title(ui,&r.name,&detail);
        note(ui,&r.origin,FG);
        if !r.description.is_empty(){note(ui,&r.description,DIM)}
        let mut count=0;
        for s in &r.scrapers{
            let summary=if s.compatible&&s.manifest_enabled{
                count+=1;
                let digest=if s.expected_digest().is_some(){"Checksum supplied"}else{"No checksum"};
                format!("{}   ·   {digest}",s.types.iter().map(|t|match t.as_str(){"tv"|"series"=>"Series","movie"=>"Movies",_=>t}).collect::<Vec<_>>().join(", "))
            }else{status(s).to_owned()};
            let row=slot(ui,60.);
            describe(ui,row,&format!("{}, {summary}",s.name),false);
            line(ui.painter(),rect(row.left(),row.top()+2.,row.width(),26.),&s.name,medium(16.),FG);
            line(ui.painter(),rect(row.left(),row.top()+28.,row.width(),25.),&summary,body(14.),DIM);
        }
        if count==0{
            note(ui,"No compatible scrapers. Nothing was installed.",ERROR);return false
        }
        note(ui,if review.is_update(){"Changed scrapers start off. Review their permissions again after updating."}else{"Install only from a source you trust. Scripts start off and need permission to use the network."},DIM);
        action(ui,"plugin-install",if review.is_update(){"Install update"}else{"Install for profile"},Icon::Download,Tone::Primary)
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool)->Act{
        self.tick(store);
        let b=Bounds::get(ui);
        self.wide=b.w>=925.;
        let view=api::effective(store.data());
        let p=store.data().active();
        let profile=p.name.clone();let shared=p.slot!=1&&p.inherited_plugins;
        if self.wide&&matches!(self.panel,Panel::Directory){
            if !view.repositories.is_empty(){
                self.selected=Some(self.selected.unwrap_or(0).min(view.repositories.len()-1));self.panel=Panel::Repo
            }else if !shared{self.panel=Panel::Add}
        }
        let page=match self.panel{
            Panel::Inspect(_)=>"Review repository",Panel::Remove=>"Remove repository",
            Panel::Test{..}=>"Scraper test",Panel::Edit(_)=>"Scraper settings",Panel::Add if !self.wide=>"Add repository",_=>"Plugins"
        };
        if head(ui,page,(b.w>=610.).then_some(profile.as_str())){return Act::Back}
        let width=b.inner().min(if self.wide{1070.}else{645.});
        let x=(b.w-width)*0.5; let top=82.;
        let aside=if self.wide{(width*0.36).min(355.)}else{0.};
        if self.wide||matches!(self.panel,Panel::Directory){
            let area=rect(x-4.,top,if self.wide{aside}else{width+9.},b.h-top-8.);
            vertical(ui,"plugin-directory",area,|ui|{
                if b.w<610.{caption(ui,&format!("For {profile}"))}
                if !self.wide&&!self.error.is_empty(){note(ui,&self.error,ERROR)}
                if self.busy()||matches!(self.panel,Panel::Edit(_)|Panel::Remove|Panel::Inspect(_)|Panel::Test{..})||!self.address.is_empty(){ui.disable()}
                self.directory(ui,store,&view,shared)
            });
        }
        if matches!(self.panel,Panel::Directory){return Act::Idle}
        let left=if self.wide{x+aside+58.}else{x};
        if self.wide{ui.painter().vline(left-30.,top..=(b.h-28.).min(top+544.),Stroke::new(1.,LINE));}
        let repo=self.selected.and_then(|n|view.repositories.get(n));
        let section=if self.busy(){"pending"}else{match &self.panel{
            Panel::Add=>"add",Panel::Inspect(_)=>"review",Panel::Remove=>"remove",
            Panel::Edit(e) if e.discard||e.confirm_reset=>"confirm",Panel::Edit(e) if e.field.is_some()=>"choices",
            Panel::Edit(_)=>"fields",Panel::Test{..}=>"tested",_=>"permissions"
        }};
        let mut cancel=false;
        vertical(ui,&format!("plugin-{section}-{}",self.selected.unwrap_or(32)),rect(left-4.,top,x+width-left+9.,b.h-top-8.),|ui|{
            if b.w<610.{caption(ui,&format!("For {profile}"))}
            if self.busy(){
                caption(ui,if self.probe.is_some(){"Looking up a sample…"}else if self.form.is_some(){"Reading settings…"}else if matches!(self.panel,Panel::Inspect(_)){"Checking files…"}else{"Reading repository…"});
                cancel=action(ui,"plugin-cancel","Cancel",Icon::Close,Tone::Neutral);return
            }
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if !self.message.is_empty(){note(ui,&self.message,ACCENT)}
            match &mut self.panel{
                Panel::Directory=>{}
                Panel::Add=>{
                    if self.wide{title(ui,"Find more video sources",&format!("Add a repository for {profile}"))}
                    let enter=field(ui,"plugin-address","Repository address","Paste a manifest URL",&mut self.address,true);
                    if action(ui,"plugin-review","Review repository",Icon::Search,Tone::Primary)||enter{
                        self.job(ui.ctx(),pool,Job::inspect(store.data().active(),&self.address));
                    }
                    note(ui,"Check the publisher and available scrapers before installing. No scripts run during review.",DIM);
                }
                Panel::Inspect(review)=>{
                    if Self::inspect(ui,review){
                        let job=Job::install(store.data().active(),review);
                        self.job(ui.ctx(),pool,job)
                    }
                    if action(ui,"plugin-decline","Cancel",Icon::Back,Tone::Quiet){cancel=true}
                }
                Panel::Repo=>if let Some(repo)=repo{
                    self.repository(ui,store,pool,repo,view.enabled,shared)
                },
                Panel::Remove=>if let Some(repo)=repo{
                    title(ui,&repo.name,"This also removes saved scraper settings.");
                    if action(ui,"plugin-keep","Keep repository",Icon::Back,Tone::Neutral){cancel=true}
                    if action(ui,"plugin-confirm","Remove",Icon::Close,Tone::Danger){
                        match change(store,|d|api::remove(d.active_mut(),&repo.id)){
                            Ok(())=>{*self=Self::default();focus::request("plugin-add")}
                            Err(e)=>self.error=e,
                        }
                    }
                },
                Panel::Test{id,result}=>{
                    let s=repo.and_then(|r|r.scrapers.get(self.scraper)).filter(|s|s.id==*id);
                    if let (Some(s),Some(reply))=(s,result){
                        let (done,again)=test_result(ui,s,reply);
                        cancel=done;
                        if again{let id=id.clone();self.test(ui.ctx(),pool,store.data(),id)}
                    }else{cancel=true}
                }
                Panel::Edit(e)=>if let Some(s)=view.scraper(&e.id){
                    match e.show(ui,store,s){
                        Ok(true)=>{self.panel=Panel::Repo;self.clear_status();focus::request(format!("plugin-fields-{}",self.scraper))}
                        Err(e)=>{self.error=e;ui.scroll_to_cursor(Some(Align::TOP));}
                        _=>{}
                    }
                }
            }
        });
        if cancel{Act::Back}else{Act::Idle}
    }
}
mod editor;


fn test_result(ui:&mut Ui,s:&Scraper,result:&Result<api::TestSummary>)->(bool,bool){
    let (label,kind,emblem,color)=match result{
        Ok(info)=>{
            let title=match info.count{
                0=>"No sources found".to_string(),1=>"1 source found".to_string(),n=>format!("{n} sources found")
            };
            (title,if info.episode{"Episode sample  ·  S1 E1"}else{"Movie sample"},
                if info.count==0{Icon::Search}else{Icon::Check},if info.count==0{DIM}else{ACCENT})
        }
        Err(_)=>("Test failed".to_string(),"Sample lookup",Icon::Info,ERROR)
    };
    title(ui,&s.name,kind);
    let r=slot(ui,60.);
    icon(ui.painter(),r.left_center()+vec2(14.,0.),25.,color,emblem);
    let heading=rect(r.left()+39.,r.top(),r.width()-39.,r.height());
    line(ui.painter(),heading,&label,bold(22.),FG);
    describe(ui,heading,&label,true);
    match result{
        Ok(info) if info.count>0=>{
            let mut qualities=info.qualities.clone();
            let mut seen=std::collections::HashSet::new();
            qualities.retain(|v|seen.insert(*v));
            note(ui,&qualities.join("   ·   "),FG);
            note(ui,if info.count>info.qualities.len(){"Showing quality for the first eight results. Playback hasn’t been checked."}
                else{"The scraper returned these results. Playback hasn’t been checked."},DIM)
        }
        Ok(_)=>note(ui,"The scraper responded. Check its settings or try another source.",DIM),
        Err(e)=>note(ui,e,ERROR),
    }
    ui.add_space(14.);
    let r=slot(ui,58.);
    let paired=r.width()>=308.;
    let w=if paired{(r.width()-12.).min(386.)*0.51}else{r.width()};
    let close=text_button(ui,"plugin-tested",rect(r.left(),r.top()+4.,w,47.),"Back to scraper",Tone::Neutral);
    let right=if paired{rect(r.left()+w+12.,r.top()+4.,(r.width()-w-12.).min(168.),47.)}
        else{let r=slot(ui,58.);rect(r.left(),r.top()+4.,r.width(),47.)};
    let retry=click(ui,"plugin-retest",right,"Test again",Icon::Retry,true,if result.is_err(){Tone::Primary}else{Tone::Quiet});
    (close,retry)
}

