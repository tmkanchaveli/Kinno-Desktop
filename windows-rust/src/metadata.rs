//! TMDB access and the Home requests that belong to this profile.
use crate::{nav::{Act,Page},widgets::*};
use eframe::egui::*;
use kinno_windows::{focus,model::*,prefs::Key as Pref,storage::{Store,Result},tasks::{Pool,Ticket},theme::*,tmdb::{self,Cache,Client,Section}};
use std::collections::{BTreeMap};

#[derive(Default)]
pub struct Setup{
    replacing:bool,remove:bool,enhance:Option<bool>,entry:String,error:String,checking:Option<Ticket<()>>,discard:bool,
}
impl Setup{
    pub fn back(&mut self)->bool{
        if self.checking.take().is_some(){focus::request("tmdb-key");return true}
        if self.discard||self.remove{self.discard=false;self.remove=false;focus::request(if self.replacing||!self.entry.is_empty(){"tmdb-key"}else{"forget-key"});return true}
        if !self.entry.is_empty(){self.discard=true;focus::request("keep-key");return true}
        if self.replacing{*self=Self::default();focus::request("replace-key");return true}
        false
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,brand:&Brand)->Act{
        if let Some(r)=Ticket::take(&mut self.checking){
            self.error.clear();
            match r.and_then(|()|store.edit(|d|{
                tmdb::set_private_key(d,self.entry.trim());
                if let Some(enhance)=self.enhance{Pref::Tmdb.set(d,Some(if enhance{"true"}else{"false"}))?;}
                tmdb::update_scope(d,false);
                Ok(())
            })){
                Ok(())=>{*self=Self::default();focus::request("tmdb-settings")}
                Err(e)=>{self.error=e;focus::request("tmdb-key")}
            }
        }
        let b=Bounds::get(ui);let mut act=Act::Idle;
        let width=b.inner().min(646.);
        let x=(b.w-width)*0.5;
        if click(ui,"back",rect(x,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return Act::Back}
        let h=rect(x+56.,14.,width-56.,48.);
        let title=if self.remove{"Disconnect TMDB"}else if self.discard{"Discard changes?"}else{"TMDB access"};
        line(ui.painter(),h,title,bold(if width<425.{25.}else{30.}),FG);describe(ui,h,title,true);
        let public=tmdb::starter::active(store.data());
        let active=tmdb::home_enabled(store.data());
        let key=if self.discard||self.remove{"tmdb-confirm"}else if self.checking.is_some(){"tmdb-connecting"}else if self.replacing||!active{"tmdb-form"}else{"tmdb-ready"};
        vertical(ui,key,rect(x-4.,76.,width+12.,b.h-82.),|ui|{
            if self.remove||self.discard{
                note(ui,if self.remove&&(public||tmdb::using_default(store.data())){"Disconnect discovery for this profile only? Other profiles will keep their access."}else if self.remove{kinno_windows::device_text!("Remove this profile’s key and clear its discovery rows? Saved titles and viewing progress will stay on this ", ".")}else{"The new key hasn’t been saved. Do you want to stop editing?"},FG);
                if !self.error.is_empty(){note(ui,&self.error,ERROR)}
                let r=slot(ui,60.);let w=(r.width()*0.47).min(160.);
                if text_button(ui,"keep-key",rect(r.left(),r.top()+4.,w,48.),if self.remove{"Stay connected"}else{"Keep editing"},Tone::Neutral){act=Act::Back}
                if text_button(ui,"confirm-key",rect(r.left()+w+9.,r.top()+4.,w,48.),if self.remove{"Disconnect"}else{"Discard"},Tone::Danger){
                    if self.remove{
                        match store.edit(|d|{
                            tmdb::disconnect(d);Ok(())
                        }){
                            Ok(())=>{*self=Self::default();focus::request("tmdb-key")}
                            Err(e)=>self.error=e
                        }
                    }else{
                        *self=Self::default();if active{focus::request("replace-key")}else{act=Act::Back}
                    }
                }
                return
            }
            let d=store.data();
            let short=b.h<510.;
            if !short||active&&!self.replacing{
            let r=slot(ui,86.);
            brand.paint_key(ui.painter(),rect(r.left()+4.,r.center().y-22.,61.,44.),"tmdb");
            let info=rect(r.left()+86.,r.top()+10.,r.width()-90.,32.);
            let title=if public{"Public catalogs"}else if tmdb::using_default(d){"Home default"}else if active{"Connected"}else{"The Movie Database"};
            let lang=Pref::TmdbLanguage.display(tmdb::language(d));
            let sub=format!("{}    ·    {lang}",d.active().name);
            describe(ui,r,&format!("TMDB, {title}, {sub}"),false);
            line(ui.painter(),info,title,bold(20.),FG);
            line(ui.painter(),info.translate(vec2(0.,27.)),&sub,body(15.),DIM);
            ui.painter().hline(r.x_range(),r.bottom(),Stroke::new(1.,LINE));
            ui.add_space(16.);
            }
            if self.checking.is_some(){
                note(ui,"Checking access with TMDB…",FG);
                let r=slot(ui,60.);
                if text_button(ui,"cancel-check",rect(r.left(),r.top()+4.,124.,48.),"Cancel",Tone::Neutral){act=Act::Back}
                return
            }
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            if !active||self.replacing{
                if !active&&tmdb::can_restore_default(d){
                    let r=slot(ui,58.);
                    if text_button(ui,"restore-discovery",rect(r.left(),r.top(),207.,48.),"Use Home default",Tone::Primary){
                        match store.edit(tmdb::use_home_default){
                            Ok(())=>{*self=Self::default();focus::request(if tmdb::starter::active(store.data()){"replace-key"}else{"tmdb-settings"})}
                            Err(e)=>self.error=e
                        }
                        return
                    }
                }
                if !short{
                if self.replacing&&public{note(ui,"Enter a TMDB key to switch from public catalogs.",FG)}else if self.replacing{note(ui,"The current key stays active until the new one is verified.",FG)}
                else{note(ui,"Browse Networks, Genres and trending titles. Choose which details and images to add to your catalogs.",FG)}
                ui.add_space(8.);
                }
                let r=slot(ui,93.);
                let caption=rect(r.left(),r.top(),r.width(),29.);
                let label="API key or read access token";
                describe(ui,caption,label,false);
                line(ui.painter(),caption,label,medium(15.),FG);
                let input=rect(r.left(),r.top()+33.,r.width()-if self.entry.is_empty(){0.}else{55.},48.);
                let resp=edit_line(ui,"tmdb-key",input,&mut self.entry,"Paste your key",false,true);
                name_field(&resp,label);
                if resp.changed(){self.error.clear()}
                let enter=resp.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter));
                if input.width()<r.width()&&click(ui,"clear-key",rect(r.right()-46.,input.top(),46.,48.),"Clear key",Icon::Close,false,Tone::Neutral){
                    self.entry.clear();self.error.clear();focus::request("tmdb-key")
                }
                let tip=if cfg!(windows) { "Find it in your TMDB account under Settings → API. It’s saved for this Windows user and this Kinno profile." } else { "Find it in your TMDB account under Settings → API. It’s saved for this Mac user and this Kinno profile." };
                if !short{note(ui,tip,DIM)}
                if !active{
                    let setting=self.enhance.unwrap_or_else(||Pref::Tmdb.on(d));
                    let r=slot(ui,66.);
                    if toggle_row(ui,"connect-enhance",r,"Enhance catalog titles","Add TMDB details to your add-ons",setting).clicked(){self.enhance=Some(!setting)}
                }
                let r=slot(ui,72.);
                let primary=if active{"Verify and save"}else{"Connect"};
                if click(ui,"check-key",rect(r.left(),r.top()+9.,178.,50.),primary,Icon::Check,true,Tone::Primary)||enter{
                    self.error.clear();
                    match Client::new(&self.entry,tmdb::language(d)){
                        Ok(client)=>{self.checking=Some(pool.submit(ui.ctx(),move|agent,_|client.validate(agent)));focus::request("cancel-check");}
                        Err(e)=>{self.error=e;focus::request("tmdb-key")}
                    }
                }
                if text_button(ui,"cancel-key",rect(r.left()+189.,r.top()+9.,105.,50.),"Cancel",Tone::Neutral){act=Act::Back}
                if short{note(ui,tip,DIM)}
            }else{
                note(ui,if public{"Home uses public lists from MDBList, Cinemeta and MetaHub, with curated network picks. Connect TMDB for live network rankings and catalog search."}else if tmdb::using_default(d){kinno_windows::device_text!("Discovery uses this Kinno account’s setup on this ", ". You can use your own key or disconnect just this profile.")}else{"Networks, Genres and trending titles are available on Home. You can also search the TMDB catalog."},FG);
                let r=slot(ui,72.);
                if public{
                    if text_button(ui,"replace-key",rect(r.left(),r.top()+8.,162.,48.),"Connect TMDB",Tone::Primary){self.replacing=true;focus::request("tmdb-key")}
                    if text_button(ui,"forget-key",rect(r.left()+169.,r.top()+8.,132.,48.),"Disconnect",Tone::Quiet){self.remove=true;focus::request("keep-key")}
                }else{
                if click(ui,"tmdb-settings",rect(r.left(),r.top()+8.,206.,50.),"Title information",Icon::Sliders,true,Tone::Primary){act=Act::TitleSettings}
                let r=slot(ui,66.);
                if text_button(ui,"replace-key",rect(r.left(),r.top()+6.,137.,46.),if tmdb::using_default(d){"Use my key"}else{"Replace key"},Tone::Neutral){self.replacing=true;focus::request("tmdb-key")}
                if text_button(ui,"forget-key",rect(r.left()+145.,r.top()+6.,136.,46.),"Disconnect",Tone::Quiet){self.remove=true;focus::request("keep-key")}
                }
            }
            ui.add_space(18.);
            note(ui,tmdb::NOTICE,DIM);
        });
        act
    }
}

pub fn section(page:&Page)->Option<Section>{
    match *page{
        Page::Network(n)=>Some(Section::Network(n)),Page::Genre(i)=>Some(Section::Genre(i)),
        Page::Shelf(i)=>Some(Section::Shelf(i)),Page::Explore(choice)=>choice.source.map(Section::Shelf),_=>None
    }
}
#[derive(Default)]
pub struct Discovery{
    titles:crate::browse::catalog::Lookup,
    scope:String,cache:Cache,scope_error:Option<String>,
    wanted:BTreeMap<Section,usize>,
    pending:BTreeMap<Section,(usize,Option<Ticket<tmdb::Page>>)>,
    errors:BTreeMap<Section,(usize,String)>,
    network_used:bool,
    prefetch:Option<(usize,Section)>,
    warmed:BTreeMap<Section,(u64,tmdb::Page)>,
    attempted:BTreeMap<Section,u64>,
}
impl Discovery{
    pub fn tick(&mut self,ctx:&Context,store:&mut Store,pool:&Pool,page:&Page,network:usize,genre:usize)->Result<()>{
        let data=store.data();
        if data.active().needs_pin()||!tmdb::home_enabled(data)||page==&Page::Profiles{
            if !self.scope.is_empty(){*self=Self::default()}
            return Ok(())
        }
        let client=Client::from_data(data).ok();
        let scope=match &client{
            Some(c)=>c.scope(data),
            None if tmdb::starter::active(data)=>format!("starter-v1-{}-{}",data.active_slot,Pref::Upcoming.on(data)),
            None=>return Ok(()),
        };
        if scope==self.scope&&self.scope_error.is_some(){return Ok(())}
        if scope!=self.scope||data.active().discovery.scope!=scope{
            *self=Self{scope:scope.clone(),..Self::default()};
            if data.active().discovery.scope!=scope
                &&let Err(e)=store.edit(|d|{tmdb::refresh(d.active_mut(),&scope);Ok(())}){
                self.scope_error=Some(e.clone());
                return Err(e);
            }
        }
        if let Some(client)=&client{
            self.titles.tick(ctx,pool,store.data().active(),client);
        }
        let all=matches!(page,Page::Explore(filter) if filter.source.is_none());
        let active=|s:Section|!s.replaced(store.data().active())&&(section(page)==Some(s)||all&&matches!(s,Section::Shelf(_))||page==&Page::Home&&match s{
            Section::Genre(i)=>i==genre,Section::Network(n)=>n==network,_=>true
        });
        let mut completed=vec![];
        let mut background=false;
        self.pending.retain(|&s,(n,task)|{
            let idle=!active(s);
            if idle&&(page!=&Page::Home||*n!=1||matches!(s,Section::Shelf(_))){return false}
            if let Some(batch)=Ticket::take(task){completed.push((s,*n,batch));return false}
            // Keep one background job. Rapid clicks must never queue behind it.
            if idle{return !std::mem::replace(&mut background,true)}
            true
        });
        self.wanted.retain(|&s,_|active(s));
        let at=now();
        self.warmed.retain(|_,(t,_)|at.checked_sub(*t).is_some_and(|age|age<3_600_000));
        for s in [Section::Network(network),Section::Genre(genre)]{
            if active(s)&&let Some((_,batch))=self.warmed.remove(&s){
                self.wanted.remove(&s);
                completed.push((s,1,Ok(batch)));
            }
        }
        // Both selectors share one idle slot. Never put an explicit request
        // behind a preload, even if the pointer changed tabs since last paint.
        if let Some((_,s))=self.prefetch.take()&&page==&Page::Home&&!active(s)
            &&self.wanted.is_empty()&&self.pending.is_empty(){
            self.attempted.insert(s,at);
            self.wanted.insert(s,1);
        }
        let mut ready=vec![];
        let mut cache_only=vec![];
        for (s,n,result) in completed{
            if !active(s){
                // Speculation never edits the profile or surfaces an unrelated error.
                if let Ok(batch)=result&&!batch.partial{self.warmed.insert(s,(at,batch));}
                continue
            }
            match result{
                Ok(batch)=>{
                    if matches!(s,Section::Network(_))&&n==1&&!batch.partial{self.network_used=true}
                    if batch.partial{self.errors.insert(s,(n,"Some titles couldn’t load.".into()));}
                    else{self.errors.remove(&s);}
                    if page==&Page::Home&&n==1&&!batch.partial&&matches!(s,Section::Network(1..)|Section::Genre(1..)){
                        cache_only.push((s,batch));
                    }else{
                        ready.push((s,n,batch));
                    }
                }
                Err(e)=>{self.errors.insert(s,(n,e));}
            }
        }
        // A switch is a cache read. Do not clone, encrypt and replace the whole
        // library on the UI thread just to display another first page.
        for (s,batch) in cache_only{store.cache_home_row(s,batch)}
        if !ready.is_empty(){
            let ids=ready.iter().map(|(s,n,_)|(*s,*n)).collect::<Vec<_>>();
            if let Err(error)=store.edit(|d|{
                let p=d.active_mut();
                for (s,n,page) in ready{tmdb::apply(p,s,n,page)}
                kinno_windows::providers::prune(p);
                Ok(())
            }){
                for (s,n) in ids{self.errors.insert(s,(n,error.clone()));}
            }
        }
        let hide=Pref::Upcoming.on(store.data());
        while self.pending.len()<2+usize::from(background){
            let Some((s,n))=self.wanted.pop_first()else{break};
            if self.pending.contains_key(&s){continue}
            let cache=self.cache.clone();let client=client.clone();
            let task=pool.submit(ctx,move|agent,cancel|match client{
                Some(c)=>c.page(agent,cancel,&cache,s,n,hide),
                None=>tmdb::starter::page(agent,cancel,s,n,hide),
            });
            self.pending.insert(s,(n,Some(task)));
        }
        Ok(())
    }
    // Paint the staged batch on the click frame, before the next tick
    // promotes it to the active profile's normal directory.
    pub fn prepared(&self,s:Section)->Option<&[Title]>{
        self.warmed.get(&s).map(|(_,page)|page.titles.as_slice())
    }
    pub fn prepare_tabs(&mut self,ui:&Ui,d:&Data,current:Section,hint:Option<usize>,art:&mut crate::art::Art,count:usize){
        use kinno_windows::labels::{NETWORKS,GENRES};
        let p=d.active();
        if self.scope_error.is_some()||!p.discovery.row(current).is_some_and(|r|!r.partial){return}
        let (selected,len,tab,route):(usize,usize,fn(usize)->Section,fn(usize)->Page)=match current{
            Section::Network(i)=>{
                if tmdb::starter::active(d){return}
                if hint.is_some_and(|h|h!=i){self.network_used=true}
                (i,NETWORKS.len(),Section::Network,Page::Network)
            }
            Section::Genre(i)=>(i,GENRES.len(),Section::Genre,Page::Genre),
            Section::Shelf(_)=>return,
        };
        let at=now();
        let mut images=0;
        let logo=kinno_windows::customization::Style::read(p).clearlogo;
        let nearby=[selected+1,selected+2].into_iter().chain(selected.checked_sub(1));
        for i in hint.into_iter().chain(nearby.filter(|i|Some(*i)!=hint)){
            if i==selected||i>=len{continue}
            let s=tab(i);
            if images<2&&let Some((_,batch))=self.warmed.get(&s){
                for t in batch.titles.iter().take(count){art.prepare_card(t,logo);}
                images+=1;
            }else if images<2&&p.discovery.row(s).is_some(){
                for t in crate::browse::title_list(d,&route(i),0).into_iter().take(count){art.prepare_card(t,logo);}
                images+=1;
            }
        }
        // Preserve the saved weekly ranking on restart. Genres have their own
        // movie and series queries and never need that ranking.
        if matches!(current,Section::Network(_))&&!self.network_used||!self.pending.is_empty(){return}
        for i in hint.into_iter().chain([selected+1]).chain(selected.checked_sub(1)).chain(0..len){
            if i>=len||i==selected{continue}
            let s=tab(i);
            if self.warmed.contains_key(&s)||p.discovery.row(s).is_some()||self.errors.contains_key(&s)
                ||self.attempted.get(&s).is_some_and(|t|at.saturating_sub(*t)<60_000){continue}
            let priority=if hint==Some(i){0}else{i.abs_diff(selected)};
            if self.prefetch.is_none_or(|(rank,_)|priority<rank){
                self.prefetch=Some((priority,s));
                ui.ctx().request_repaint();
            }
            break
        }
    }
    // The first ranked rail can be below the fold, especially with resume cards.
    pub fn prepare_hero(&mut self,ui:&Ui,p:&Profile){
        if self.scope_error.is_some(){return}
        if let Some(s)=(0..3).map(Section::Shelf).find(|s|!s.replaced(p)&&p.discovery.row(*s).is_none()&&!self.errors.contains_key(s)){
            self.request(ui,s,1)
        }
    }
    pub fn prepare_explore(&mut self,ui:&Ui,d:&Data,media:usize)->bool{
        if self.scope_error.is_some()||!tmdb::home_enabled(d){return false}
        let p=d.active();
        let next=kinno_windows::labels::SHELVES.iter().enumerate()
            .filter(|(_,s)|media==0||s.3==["","movie","series"][media])
            .map(|(i,_)|Section::Shelf(i)).find(|s|!s.replaced(p)&&p.discovery.row(*s).is_none()&&!self.errors.contains_key(s));
        if let Some(s)=next{self.request(ui,s,1)}
        next.is_some()
    }
    fn request(&mut self,ui:&Ui,s:Section,n:usize){
        if self.pending.contains_key(&s)||self.wanted.contains_key(&s){return}
        self.errors.remove(&s);
        self.wanted.insert(s,n);ui.ctx().request_repaint()
    }
    pub fn status(&mut self,ui:&mut Ui,d:&Data,s:Section){
        if !tmdb::home_enabled(d)||s.replaced(d.active()){return}
        let p=d.active();
        let row=p.discovery.row(s);
        if !tmdb::starter::active(d)&&Client::from_data(d).is_err(){
            note(ui,"Check TMDB access in Settings.",DIM);return
        }
        if let Some(error)=&self.scope_error{
            note(ui,error,ERROR);
            let r=slot(ui,54.);
            if click(ui,&format!("retry-{}",s.key()),rect(r.left(),r.top(),121.,46.),"Retry",Icon::Retry,true,Tone::Neutral){
                self.scope_error=None;
                ui.ctx().request_repaint();
            }
            return
        }
        let stale=row.is_none_or(|r|!r.fresh(now()));
        if stale&&!self.errors.contains_key(&s)&&!self.pending.contains_key(&s){
            self.request(ui,s,1)
        }
        if self.pending.contains_key(&s)||self.wanted.contains_key(&s){
            let caption=if row.is_some(){"Refreshing…"}else if matches!(s,Section::Network(_))&&!tmdb::starter::active(d){"Finding this week’s shows…"}else{"Loading titles…"};
            if matches!(s,Section::Network(_)|Section::Genre(_)){
                describe(ui,rect(ui.max_rect().left(),ui.cursor().top(),ui.available_width(),24.),caption,false);
                return
            }
            let r=slot(ui,46.);
            line(ui.painter(),r,caption,body(15.),DIM);describe(ui,r,caption,false);
        }else if let Some((index,message))=self.errors.get(&s).cloned().or_else(||row.filter(|r|r.partial).map(|r|(r.last.max(1),"Some titles couldn’t load.".into()))){
            let r=slot(ui,57.);
            let label=rect(r.left(),r.top(),r.width()-105.,r.height());
            paragraph(ui.painter(),label,&message,body(15.),DIM,2);
            describe(ui,label,&message,false);
            if click(ui,&format!("retry-{}",s.key()),rect(r.right()-100.,r.top()+2.,100.,46.),"Retry",Icon::Retry,true,Tone::Neutral){
                self.request(ui,s,index)
            }
        }
    }
    pub fn reserved(&mut self,ui:&mut Ui,b:Bounds,d:&Data,s:Section,empty:bool,id:&str){
        let area=rect(b.side,ui.cursor().top(),b.inner(),395.);
        let near=area.intersects(ui.clip_rect().expand2(vec2(0.,440.)));
        if near{
            let mut body=ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect(b.side-4.,area.top(),b.inner()+8.,0.)));
            self.status(&mut body,d,s);
            ui.add_space(body.min_rect().height());
        }
        if empty{
            let wide=matches!(s,Section::Network(_)|Section::Genre(_));
            let size=crate::browse::selector::size(b);
            let r=slot(ui,if d.active().discovery.row(s).is_some_and(|r|!r.partial){114.}else if wide{crate::browse::rail_height(size.y)}else{270.});
            if !near{return}
            if d.active().discovery.row(s).is_some_and(|r|!r.partial){
                let msg=match s{Section::Network(_)=>"No released series here yet.",_=>"No titles are available yet."};
                let r=rect(b.side,r.top()+16.,b.inner(),44.);
                line(ui.painter(),r,msg,body(16.),DIM);
                describe(ui,r,msg,false);
            }else{
                let card=if wide{size.x}else{(b.inner()*0.16).clamp(134.,202.)};
                let mut x=b.side;
                while x<b.end-36.{
                    ui.painter().rect_filled(rect(x,r.top()+5.,card.min(b.end-x),if wide{size.y-30.}else{208.}),12,SECTION);
                    x+=card+if wide{10.}else{14.};
                }
            }
        }
    }
    pub fn more(&mut self,ui:&mut Ui,d:&Data,s:Section){
        if !tmdb::home_enabled(d)||s.replaced(d.active())||self.pending.contains_key(&s)||self.wanted.contains_key(&s)||self.errors.contains_key(&s){return}
        if let Some(row)=d.active().discovery.row(s)&&!row.partial&&let Some(n)=row.next{
            let r=slot(ui,65.);
            if text_button(ui,"more-discovery",rect(r.center().x-85.,r.top()+6.,170.,46.),"Show more",Tone::Neutral){self.request(ui,s,n)}
        }
    }
}
