use super::*;
mod account_providers;
use account_providers::AccountProviders;
#[derive(Default,Clone,Copy,PartialEq)]
enum Mode{#[default]List,Account,Inspect,Review,Edit(usize),Remove(usize),Rows,ResetRows,Row(usize)}
#[derive(Default)]
pub(super) struct Manage{
    from_account:AccountProviders,confirm_setup:bool,
    mode:Mode,address:String,inspect:Option<Ticket<Addon>>,preview:Option<Addon>,error:Option<String>,name:String,replace:Option<usize>,
}
enum Change{Reset,Save,Toggle(usize),Remove(usize),Move(usize,usize),Name(usize),Shelf(usize,ShelfEdit)}
enum ShelfEdit{Title,Hero,Visible,Move(usize)}
fn pinned_count(p:&kinno_windows::model::Profile)->usize{
    p.shelves.iter().take_while(|s|s.source=="collection"&&kinno_windows::sets::find(p,&s.catalog).is_some_and(|c|c["pinToTop"]==true)).count()
}
impl Manage{
    pub fn offer(&mut self,address:&str){self.address=address.into();self.mode=Mode::Inspect;focus::request("inspect")}
    fn setup_opened(&mut self){
        if let Mode::Edit(i)=self.mode{self.replace=Some(i)}
        self.confirm_setup=false;
        self.error=None;
        self.inspect=None;
        self.preview=None;
        self.address.clear();
        self.mode=Mode::Inspect;
        focus::request("provider-url");
    }
    pub fn back(&mut self)->bool{
        if self.confirm_setup{self.confirm_setup=false;self.error=None;focus::request("configure-addon");return true}
        self.error=None;self.inspect=None;self.preview=None;
        match self.mode{
            Mode::List=>return false,
            Mode::Account=>{
                if !self.from_account.back(){self.from_account=Default::default();self.mode=Mode::List;focus::request("account-addons")}
            }
            Mode::Review if self.from_account.active()=>{
                self.from_account.review_back();self.mode=Mode::Account
            }
            Mode::Review=>{self.mode=Mode::Inspect;focus::request("inspect")}
            Mode::Inspect if self.from_account.active()=>{
                self.address.clear();self.from_account.review_back();self.mode=Mode::Account
            }
            Mode::Inspect=>{self.address.clear();if let Some(i)=self.replace.take(){self.mode=Mode::Edit(i);focus::request("replace")}else{self.mode=Mode::List;focus::request("add-addon")}}
            Mode::Edit(i)=>{self.mode=Mode::List;focus::request(format!("addon-{i}"))}
            Mode::Remove(i)=>{self.mode=Mode::Edit(i);focus::request("remove")}
            Mode::Row(i)=>{self.mode=Mode::Rows;focus::request(format!("home-row-{i}"))}
            Mode::ResetRows=>{self.mode=Mode::Rows;focus::request("reset-home-rows")}
            Mode::Rows=>{self.mode=Mode::List;focus::request("home-order")}
        }
        true
    }
    fn apply(&mut self,store:&mut Store,change:Change)->Result<()>{
        let mut target=Mode::List;
        let mut focus_id="add-addon".to_string();
        store.edit(|d|{
            if matches!(change,Change::Reset){
                kinno_windows::home_preferences::reset(d)?;
                target=Mode::Rows;
                focus_id=if d.active().shelves.is_empty(){"reset-home-rows"}else{"home-row-0"}.into();
                return Ok(())
            }
            if let Change::Shelf(i,edit)=change{
                let p=d.active_mut();
                let pins=pinned_count(p);
                let count=p.shelves.iter().filter(|s|!s.hidden&&!s.exclude_hero).count();
                let s=p.shelves.get_mut(i).ok_or("This row is no longer available.")?;
                let mut to=i;
                match edit{
                    ShelfEdit::Hero=>{
                        if s.hidden{return Err("Show this row before using it in Featured.".into())}
                        if s.source=="collection"{return Err("Collections use their own folder artwork.".into())}
                        if count>=2&&s.exclude_hero{return Err("Featured uses up to two rows. Uncheck another row first.".into())}
                        s.exclude_hero=!s.exclude_hero
                    }
                    ShelfEdit::Title=>s.title=if self.name.trim().is_empty(){s.default_title.clone()}else{self.name.trim().chars().take(80).collect()},
                    ShelfEdit::Visible=>{s.hidden=!s.hidden;if s.hidden{s.exclude_hero=true}},
                    ShelfEdit::Move(n)=>{
                        if i<pins||n<pins||n>=p.shelves.len(){return Err("Unpin the collection before changing its position.".into())}
                        p.shelves.swap(i,n);to=n
                    },
                }
                api::save_shelves(p)?;
                target=Mode::Rows;focus_id=format!("home-row-{to}");
            }else{
                let mut list=d.addons().to_vec();
                let missing="This provider has changed. Open it again.";
                match change{
                    Change::Save=>{
                        let mut entry=self.preview.clone().ok_or("Check the provider first.")?;
                        if entry.needs_setup{return Err("Finish configuring this provider and paste its configured address.".into())}
                        if list.iter().enumerate().any(|(i,a)|a.manifest==entry.manifest&&Some(i)!=self.replace){return Err("This add-on is already connected.".into())}
                        let n=if let Some(i)=self.replace{
                            let a=list.get_mut(i).ok_or(missing)?;
                            if !a.id.is_empty()&&a.id!=entry.id{return Err("The address belongs to another add-on. Add it separately.".into())}
                            entry.enabled=a.enabled;entry.alias=a.alias.clone();*a=entry;i
                        }else{list.push(entry);list.len()-1};
                        focus_id=format!("addon-{n}");
                    }
                    Change::Name(i)=>{list.get_mut(i).ok_or(missing)?.alias=self.name.trim().chars().take(60).collect();focus_id=format!("addon-{i}")}
                    Change::Move(i,n)=>{
                        if i>=list.len()||n>=list.len(){return Err(missing.into())}
                        list.swap(i,n);focus_id=format!("addon-{n}");
                    }
                    Change::Toggle(i)=>{let a=list.get_mut(i).ok_or(missing)?;
                        if !a.enabled&&(a.needs_setup||a.id.is_empty()){return Err("Check this provider before turning it on.".into())}
                        a.enabled=!a.enabled;focus_id=format!("addon-{i}")}
                    Change::Remove(i)=>{if i>=list.len(){return Err(missing.into())}list.remove(i);if !list.is_empty(){focus_id=format!("addon-{}",i.min(list.len()-1))}}
                    Change::Reset|Change::Shelf(..)=>unreachable!()
                }
                d.active_mut().update_addons(list)?;
            }
            api::reconcile(d);
            Ok(())
        })?;
        *self=Self{mode:target,..Default::default()};focus::request(focus_id);
        Ok(())
    }
    pub fn show(&mut self,ui:&mut Ui,pool:&Pool,store:&mut Store,feed:&Status)->(Act,bool){
        if self.mode==Mode::Inspect&&self.from_account.active()&&!self.from_account.current(store.data()){
            self.back();
        }
        if let Some(result)=Ticket::take(&mut self.inspect){
            match result{
                Ok(a)=>{focus::request(if a.needs_setup{"configure-addon"}else{"confirm-addon"});self.preview=Some(a);self.mode=Mode::Review;}
                Err(e)=>{self.error=Some(e);focus::request("inspect")}
            }
        }
        let d=store.data();let p=d.active();
        let inherited=p.inherited_addons&&p.slot!=1;
        let b=Bounds::get(ui);
        let label=match self.mode{Mode::Account=>"Account add-ons",Mode::List=>"Add-ons",Mode::Inspect=>"Check add-on",Mode::Review=>"Review add-on",Mode::Rows=>"Home rows",Mode::ResetRows=>"Reset Home rows?",Mode::Row(_)=>"Edit Home row",Mode::Remove(_)=>"Remove add-on?",Mode::Edit(_)=>"Manage add-on"};
        let show_profile=b.w>=620.||!matches!(self.mode,Mode::Account|Mode::Review|Mode::Inspect);
        let label=if self.confirm_setup{"Open setup?"}else{label};
        if head(ui,label,(show_profile&&!self.confirm_setup&&self.mode!=Mode::ResetRows).then_some(&p.name)){return (Act::Back,false)}
        let mut change=None;let mut act=Act::Idle;
        let width=(b.inner()+6.).min(820.);let left=(b.w-width)*0.5;
        let id=match self.mode{Mode::Account=>"account",Mode::Inspect=>"check",Mode::Edit(_)=>"edit",Mode::Review=>"confirm",Mode::Rows=>"rows",Mode::ResetRows=>"reset-rows",Mode::Row(_)=>"row",Mode::List=>"list",Mode::Remove(_)=>"remove"};
        let id=if self.confirm_setup{"provider-setup"}else{id};
        vertical(ui,&format!("addon-{id}"),rect(left,80.,width,b.h-88.),|ui|{
            if let Some(e)=&self.error{note(ui,e,FG)}
            if self.confirm_setup{
                let candidate=match self.mode{
                    Mode::Edit(i)=>d.addons().get(i),
                    Mode::Review if !self.from_account.active()||self.from_account.current(d)=>self.preview.as_ref(),
                    _=>None
                };
                let Some(a)=candidate else{act=Act::Back;return};
                match kinno_windows::integrations::addons::configuration(a){
                    Ok(url)=>{
                        caption(ui,a.display());
                        note(ui,&format!("Open {} in your browser? This setup link may contain private settings and appear in browser history.",url.host_str().unwrap_or("this provider")),FG);
                        note(ui,"Return here and paste the configured address to review it.",DIM);
                        let r=slot(ui,64.);
                        if text_button(ui,"setup-cancel",rect(r.left(),r.top()+8.,104.,47.),"Cancel",Tone::Neutral){act=Act::Back}
                        if text_button(ui,"setup-open",rect(r.left()+116.,r.top()+8.,164.,47.),"Open browser",Tone::Primary){
                            match crate::platform::open_https(url.as_str()){
                                Ok(())=>self.setup_opened(),
                                Err(e)=>self.error=Some(e)
                            }
                        }
                    }
                    Err(e)=>note(ui,&e,ERROR)
                }
                return
            }
            match self.mode{
                Mode::List=>{
                    if inherited{note(ui,"The primary profile manages these add-ons. Choose which rows appear on your own Home.",DIM)}
                    else{
                        let r=slot(ui,60.);
                        if click(ui,"add-addon",rect(r.left(),r.top()+2.,160.,47.),"Add provider",Icon::Plus,true,Tone::Primary){
                            self.mode=Mode::Inspect;focus::request("provider-url")
                        }
                        if !d.addons().is_empty()&&click(ui,"refresh",rect(r.left()+169.,r.top()+2.,136.,47.),"Refresh",Icon::Retry,true,Tone::Neutral){act=Act::Retry}
                    }
                    if !inherited&&p.identity.remote_index.is_some()&&p.admitted&&p.account.is_some(){
                        let r=slot(ui,82.);
                        if row(ui,"account-addons",r,"Account add-ons",kinno_windows::device_text!("Choose providers for this "),Some(Icon::Profile),None).clicked(){
                            self.from_account.load(ui,pool,d);self.mode=Mode::Account;
                        }
                    }
                    if !p.shelves.is_empty()||p.settings.contains_key("items"){
                        let r=slot(ui,73.);
                        if row(ui,"home-order",r,"Home rows","Order, visibility and Featured",Some(Icon::Home),None).clicked(){self.mode=Mode::Rows;focus::request(if p.shelves.is_empty(){"reset-home-rows"}else{"home-row-0"})}
                    }
                    feed.set(&mut act,ui,"Updating your catalogs…");
                    if d.addons().is_empty(){note(ui,"Add a catalog to discover titles, a stream provider to play them, or a subtitle provider for more languages.",DIM)}
                    else{caption(ui,"Provider order")}
                    for(i,a)in d.addons().iter().enumerate(){
                        let r=slot(ui,77.);
                        let detail=if a.id.is_empty(){if a.enabled{"Imported · Check this address to finish setup".to_owned()}else{"Off · Check before turning on".to_owned()}}else{format!("{}    ·    {} catalogs    ·    {}",if a.enabled{"On"}else{"Off"},a.catalogs.len(),summary(a))};
                        if inherited{
                            line(ui.painter(),rect(r.left(),r.top(),r.width(),30.),a.display(),medium(17.),FG);
                            line(ui.painter(),rect(r.left(),r.top()+33.,r.width(),26.),&detail,body(14.),DIM);
                        }else if row(ui,&format!("addon-{i}"),r,&format!("{}.   {}",i+1,a.display()),&detail,None,None).clicked(){
                            self.name=a.alias.clone();self.mode=Mode::Edit(i);focus::request("toggle")
                        }
                    }
                }
                Mode::Account=>{
                    if let Some(addon)=self.from_account.show(ui,pool,d){
                        self.preview=Some(addon);self.mode=Mode::Review;focus::request("confirm-addon")
                    }
                }
                Mode::Inspect=>{
                    caption(ui,"Manifest address");
                    let r=slot(ui,57.);
                    let field=edit_line(ui,"provider-url",r.shrink2(vec2(0.,4.)),&mut self.address,"https://…/manifest.json",false,true);
                    if field.changed(){self.inspect=None;self.error=None}
                    if let Ok(url)=api::normalize(&self.address){note(ui,&format!("Connect to {}",url.host_str().unwrap_or("this provider")),FG)}
                    note(ui,"Only use providers you trust. Checking contacts this address. A connected provider can receive your searches and viewing requests.",DIM);
                    let r=slot(ui,56.);
                    if self.inspect.is_some(){
                        if text_button(ui,"cancel-check",rect(r.left(),r.top(),182.,46.),"Cancel check",Tone::Neutral){self.inspect=None;focus::request("provider-url")}
                    }else if text_button(ui,"inspect",rect(r.left(),r.top(),166.,46.),if self.error.is_some(){"Try again"}else{"Check provider"},Tone::Primary)||(field.lost_focus()||field.has_focus())&&ui.input(|i|i.key_pressed(Key::Enter)){
                        let address=self.address.clone();self.error=None;self.inspect=Some(pool.submit(ui.ctx(),move|agent,_|api::inspect(agent,&address)));focus::request("cancel-check")
                    }
                }
                Mode::Review=>{
                    if self.from_account.active()&&!self.from_account.current(d){
                        self.preview=None;self.mode=Mode::Account;return
                    }
                    if let Some(a)=&self.preview{
                        caption(ui,&format!("{}   {}",a.display(),a.version));
                        note(ui,&summary(a),FG);
                        if self.from_account.active(){note(ui,kinno_windows::device_text!("This adds the provider to this ", " only. It can receive your searches and playback requests."),DIM)}
                        if a.needs_setup{note(ui,"This add-on needs configuration. Return and paste the configured address.",DIM)}
                        else{
                            let r=slot(ui,62.);
                            if text_button(ui,"confirm-addon",rect(r.left(),r.top()+4.,166.,48.),if self.replace.is_some(){"Update provider"}else{"Add to profile"},Tone::Primary){change=Some(Change::Save)}
                            if text_button(ui,"cancel-addon",rect(r.left()+176.,r.top()+4.,110.,48.),"Cancel",Tone::Quiet){act=Act::Back}
                        }
                        if setup_row(ui,a){self.confirm_setup=true;focus::request("setup-cancel")}
                        if !a.catalogs.is_empty(){caption(ui,"Catalogs")}
                        for c in &a.catalogs{note(ui,&format!("{}   ·   {}{}",c.name,c.kind,if c.home{""}else{"   ·   Filtered"}),DIM)}
                    }
                }
                Mode::Edit(i)=>if let Some(a)=d.addons().get(i){
                    caption(ui,a.display());
                    let r=slot(ui,70.);
                    if !a.enabled&&(a.needs_setup||a.id.is_empty()){
                        if row(ui,"toggle",r,"Provider is off","Check before enabling",Some(Icon::Retry),None).clicked(){
                            self.replace=Some(i);self.offer(&a.manifest)
                        }
                    }else if row(ui,"toggle",r,"Use this provider",if a.enabled{"On"}else{"Off"},None,Some(a.enabled)).clicked(){change=Some(Change::Toggle(i))}
                    if setup_row(ui,a){self.confirm_setup=true;focus::request("setup-cancel")}
                    if let Some(n)=move_row(ui,i,d.addons().len()){change=Some(Change::Move(i,n))}
                    let r=slot(ui,70.);
                    if row(ui,"replace",r,"Check or change address","Review before replacing",Some(Icon::Retry),None).clicked(){
                        self.replace=Some(i);self.offer(&a.manifest)
                    }
                    if rename(ui,&mut self.name,&a.name){change=Some(Change::Name(i))}
                    let r=slot(ui,60.);
                    if text_button(ui,"remove",rect(r.left(),r.top()+6.,165.,46.),"Remove add-on",Tone::Quiet){self.mode=Mode::Remove(i);focus::request("retain")}
                }
                Mode::Remove(i)=>if let Some(a)=d.addons().get(i){
                    note(ui,&format!("Remove {} from this profile? Saved titles and progress will remain.",a.display()),FG);
                    let r=slot(ui,58.);
                    if text_button(ui,"retain",rect(r.left(),r.top(),118.,46.),"Keep",Tone::Neutral){act=Act::Back}
                    if text_button(ui,"delete",rect(r.left()+130.,r.top(),129.,46.),"Remove",Tone::Primary){change=Some(Change::Remove(i))}
                }
                Mode::Rows=>{
                    note(ui,"Choose a row to move it, rename it or add it to Featured. Up to two rows can supply the hero.",DIM);
                    for(i,s)in p.shelves.iter().enumerate(){
                        let r=slot(ui,74.);
                        let detail=format!("{}    ·    {}{}",if s.kind=="series"{"Series"}else if s.kind=="movie"{"Movies"}else{&s.kind},if s.hidden{"Hidden"}else if s.exclude_hero{"Shown"}else{"Shown in Featured"},if s.duplicate{"    ·    Combined with Discovery"}else if s.discovery.is_some(){"    ·    Discovery"}else{""});
                        if row(ui,&format!("home-row-{i}"),r,&s.title,&detail,None,None).clicked(){self.name=if s.title!=s.default_title{s.title.clone()}else{String::new()};self.mode=Mode::Row(i);focus::request("visible")}
                    }
                    let r=slot(ui,63.);
                    if click(ui,"reset-home-rows",rect(r.left(),r.top()+8.,206.,47.),"Reset Home rows",Icon::Retry,true,Tone::Neutral){
                        self.mode=Mode::ResetRows;focus::request("keep-rows")
                    }
                }
                Mode::ResetRows=>{
                    note(ui,&format!("Restore the original row order, titles, visibility and Featured choices for {}? This also resets catalog types and unreleased titles.",p.name),FG);
                    note(ui,"Your providers, collections and viewing history stay in place.",DIM);
                    let r=slot(ui,65.);
                    if text_button(ui,"keep-rows",rect(r.left(),r.top()+8.,112.,47.),"Cancel",Tone::Neutral){act=Act::Back}
                    if text_button(ui,"confirm-rows",rect(r.left()+124.,r.top()+8.,144.,47.),"Reset rows",Tone::Primary){change=Some(Change::Reset)}
                }
                Mode::Row(i)=>if let Some(s)=p.shelves.get(i){
                    caption(ui,&s.title);
                    for (id,name,on,edit) in [("visible","Show on Home",!s.hidden,ShelfEdit::Visible),("hero-row","Use in Featured",!s.exclude_hero&&!s.hidden,ShelfEdit::Hero)]{
                        if id=="hero-row"&&s.source=="collection"{continue}
                        let r=slot(ui,70.);
                        if row(ui,id,r,name,if on{"On"}else{"Off"},None,Some(on)).clicked(){change=Some(Change::Shelf(i,edit))}
                    }
                    let pins=pinned_count(p);
                    if i<pins{note(ui,"Pinned to the top in Collections.",DIM)}
                    else if let Some(n)=move_row(ui,i-pins,p.shelves.len()-pins){change=Some(Change::Shelf(i,ShelfEdit::Move(n+pins)))}
                    if rename(ui,&mut self.name,&s.default_title){change=Some(Change::Shelf(i,ShelfEdit::Title))}
                }
            }
        });
        if let Some(change)=change{
            match self.apply(store,change){Ok(())=>return (Act::Idle,true),Err(e)=>self.error=Some(e)}
        }
        (act,false)
    }
}
#[test]
fn setup_returns_to_a_blank_editor_with_the_right_destination(){
    for (mode,replace,expected) in [(Mode::Review,None,None),(Mode::Edit(2),None,Some(2)),(Mode::Review,Some(1),Some(1))]{
        let mut editor=Manage{mode,replace,confirm_setup:true,address:"prior".into(),error:Some("retry".into()),..Default::default()};
        editor.setup_opened();
        assert!(editor.mode==Mode::Inspect && !editor.confirm_setup);
        assert!(editor.address.is_empty() && editor.error.is_none() && editor.preview.is_none());
        assert_eq!(editor.replace,expected);
        assert!(editor.back());
        assert!(editor.mode==expected.map_or(Mode::List,Mode::Edit));
    }
}
fn setup_row(ui:&mut Ui,a:&Addon)->bool{
    if !a.configurable&&!a.needs_setup{return false}
    let r=slot(ui,71.);
    row(ui,"configure-addon",r,"Configure provider","Review the setup link before opening",Some(Icon::Compass),None).clicked()
}
fn rename(ui:&mut Ui,name:&mut String,hint:&str)->bool{
    caption(ui,"Display name");
    let r=slot(ui,58.);
    let resp=edit_line(ui,"custom-name",rect(r.left(),r.top(),r.width()-102.,46.),name,hint,false,false);
    text_button(ui,"rename",rect(r.right()-92.,r.top(),92.,46.),"Save",Tone::Neutral)||((resp.has_focus()||resp.lost_focus())&&ui.input(|i|i.key_pressed(Key::Enter)))
}
fn move_row(ui:&mut Ui,i:usize,len:usize)->Option<usize>{
    if len<2{return None}
    let r=slot(ui,66.);
    if i>0&&text_button(ui,"earlier",rect(r.left(),r.top()+10.,130.,46.),"Move up",Tone::Neutral){return Some(i-1)}
    if i+1<len&&text_button(ui,"later",rect(r.left()+if i>0{140.}else{0.},r.top()+10.,130.,46.),"Move down",Tone::Neutral){return Some(i+1)}
    None
}
fn summary(a:&Addon)->String{
    let mut labels=vec![];
    for (id,name) in [("catalog","Catalogs"),("meta","Details"),("stream","Video"),("subtitles","Subtitles")]{if a.resources.iter().any(|r|r.name==id){labels.push(name)}}
    labels.join("   ·   ")
}
