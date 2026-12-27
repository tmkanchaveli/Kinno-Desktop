//! A hand-picked folder lives on this PC. A catalog collection owns one or
//! more folders of provider queries and may travel with an opted-in profile.
use eframe::egui::*;
use kinno_windows::{focus,model::*,net,sets::{self,id,title,folders,sources,text},storage::{Result,Store},theme::*};
use serde_json::Value as V;
use crate::{art::Art,browse,nav::{Act,Page},widgets::*};

fn folder_items(ctx:&Context,d:&Data,keys:&[String],selected:Option<&str>)->(usize,Vec<String>){
    browse::catalog::membership(ctx,d,selected.and_then(|k|browse::find(d,k)),keys.iter().filter_map(|k|browse::find(d,k)))
}

fn toggle_item(ctx:&Context,d:&mut Data,name:&str,key:Option<&str>,create:bool)->Result<()>{
    if !create&&let Some(k)=key&&let Some(keys)=d.active().folders.get(name){
        let (_,matches)=folder_items(ctx,d,keys,Some(k));
        if !matches.is_empty(){
            // An explicit uncheck changes only this local folder. Each saved
            // title and all of its progress remain available in the Library.
            if let Some(ids)=d.active_mut().folders.get_mut(name){ids.retain(|v|!matches.contains(v))}
            return Ok(())
        }
    }
    sets::local(d.active_mut(),name,key,create)
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn removing_one_visible_work_only_changes_that_folder() {
        let ctx = Context::default();
        let mut d = Data::default();
        let p = d.active_mut();
        for (kind,id) in [("series","tt123"), ("series","tmdb:4"), ("movie","tt123"), ("series","tt456")] {
            let mut title = Title { kind:kind.into(), id:id.into(), name:"Same".into(), ..Default::default() };
            if id=="tmdb:4" { title.external_ids.push("tt123".into()) }
            p.saved.insert(title.key());
            p.titles.push(title);
        }
        let keys = p.titles.iter().map(Title::key).collect::<Vec<_>>();
        p.folders.insert("Edit".into(),keys.clone());
        p.folders.insert("Other".into(),keys.clone());
        let mut expected = d.clone();
        expected.active_mut().folders.insert("Edit".into(),keys[2..].to_vec());
        for selected in &keys[..2] {
            let mut copy = d.clone();
            assert_eq!(folder_items(&ctx,&copy,&keys,Some(selected)),(3,keys[..2].to_vec()));
            toggle_item(&ctx,&mut copy,"Edit",Some(selected),false).unwrap();
            assert!(copy==expected);
        }
    }

    #[test]
    fn conflicting_links_do_not_remove_other_members() {
        let ctx = Context::default();
        let mut d = Data::default();
        let p = d.active_mut();
        for id in ["tt123","tmdb:4","tmdb:5"] {
            let mut t = Title {kind:"series".into(),id:id.into(),..Default::default()};
            if id!="tt123" { t.external_ids.push("tt123".into()) }
            p.titles.push(t);
        }
        let keys = p.titles.iter().map(Title::key).collect::<Vec<_>>();
        p.folders.insert("Edit".into(),keys.clone());
        assert_eq!(folder_items(&ctx,&d,&keys,None).0,3);
        toggle_item(&ctx,&mut d,"Edit",Some(&keys[0]),false).unwrap();
        assert_eq!(d.active().folders["Edit"],keys[1..]);
    }
}
mod artwork;
mod editor;
mod trakt;
mod viewer;
pub use viewer::home;
pub(crate) use artwork::folder_preview;

// Covers share the same bounded textures as media cards, never the
// full-size copy and ambient background reserved for a hero.
fn paint_cover(p:&Painter,art:&mut Art,area:Rect,key:&str,name:&str,radius:u8){
    if key.is_empty(){Art::placeholder(p,area,name,radius)}
    else{art.paint(p,area,&format!("card:{key}"),name,radius)}
}

#[derive(Default)]
pub struct Collections{
    input:String,add:Option<String>,local:Option<Local>,edit:Option<editor::Editor>,
    viewer:viewer::Viewer,message:String,pick_filter:String,pick_page:usize,
}
struct Local{original:String,draft:String,confirm:bool,index:usize}
fn section(ui:&mut Ui,label:&str){
    let r=slot(ui,44.);describe(ui,r,label,true);line(ui.painter(),r,label,bold(21.),FG)
}
fn art_url(v:&V,field:&str)->String{
    let path=text(v,field).trim();if path.is_empty(){return String::new()}
    net::endpoint(path).ok().filter(|u|!net::local(u)||net::isolated()).map_or_else(String::new,Into::into)
}
fn first_art(d:&Data,folder:&V)->String{
    let key=art_url(folder,"coverImageUrl");
    if !key.is_empty(){return key}
    sources(folder).iter().filter_map(|s|sets::page(d,s)).flat_map(|s|s.keys.into_iter()).find_map(|k|{
        let t=browse::find(d,&k)?;let img=if t.art.is_empty(){&t.poster}else{&t.art};
        (!img.is_empty()).then(||img.clone())
    }).unwrap_or_default()
}
fn count(n:usize,what:&str)->String{format!("{n} {what}{}",if n==1{""}else{"s"})}
fn face(p:&Painter,r:Rect,catalog:bool){
    // Overlapping folder tabs echo the Home tiles at thumbnail size.
    let (light,shade,edge,symbol)=if catalog{(rgb(0x304a5c),rgb(0x172b3d),rgb(0x82cbee),Icon::Grid)}else{(rgb(0x72402b),rgb(0x3b241b),ACCENT,Icon::Folder)};
    let back=r.translate(vec2(4.,-4.));p.rect_filled(back,8,edge.gamma_multiply(0.62));
    finish(p,r,8,light,shade,edge.gamma_multiply(0.65));
    icon(p,r.center(),r.height()*0.54,edge,symbol)
}
fn intro(ui:&mut Ui,catalog:bool,profile:&str){
    let header=if catalog{"Catalog collections"}else{"Personal folders"};
    let desc=if catalog{"Build a Home row that updates from your catalogs.".to_string()}else{format!("Pick titles by hand for {profile} on {}.",kinno_windows::device_text!("this "))};
    let w=ui.available_width()-88.;
    let galley=ui.painter().layout(desc.clone(),body(15.),DIM,w);
    let r=slot(ui,galley.size().y+58.);
    face(ui.painter(),rect(r.left()+1.,r.top()+14.,50.,50.),catalog);
    let heading=rect(r.left()+75.,r.top()+5.,w,32.);
    describe(ui,heading,header,true);line(ui.painter(),heading,header,bold(21.),FG);
    let below=rect(heading.left(),heading.bottom()+3.,w,galley.size().y);
    describe(ui,below,&desc,false);
    ui.painter().galley(below.min,galley,DIM)
}
struct Entry<'a>{name:&'a str,detail:String,art:String,catalog:bool,selected:Option<bool>}
fn entry(ui:&mut Ui,art:&mut Art,i:usize,item:Entry<'_>)->(bool,bool){
    let prefix=if item.catalog{"set"}else{"folder"};
    let r=slot(ui,80.).shrink2(vec2(0.,3.));
    let main=rect(r.left(),r.top(),r.width()-if item.selected.is_none(){60.}else{0.},r.height());
    let resp=hit(ui,&format!("{prefix}-{i}"),main,&format!("{}, {}",item.name,item.detail),item.selected);
    let p=ui.painter();
    if ui.is_rect_visible(main){
        let on=item.selected==Some(true);
        if on||resp.hovered()||resp.has_focus(){p.rect_filled(main,12,if on{ACTIVE}else{HOVER});}
        if resp.has_focus(){outline(p,main,12)}
        let thumb=rect(main.left()+10.,main.top()+13.,54.,48.);
        if item.art.is_empty(){face(p,thumb.shrink(4.),item.catalog)}
        else{paint_cover(p,art,thumb,&item.art,item.name,8)}
        let x=thumb.right()+15.;let w=main.right()-x-37.;
        line(p,rect(x,main.top()+11.,w,28.),item.name,medium(17.),if on{FOCUS}else{FG});
        line(p,rect(x,main.top()+38.,w,25.),&item.detail,body(14.),DIM);
        icon(p,main.right_center()-vec2(20.,0.),19.,if on{ACCENT}else{DIM},if on{Icon::Check}else if item.selected.is_some(){Icon::Plus}else{Icon::Next});
        p.hline(r.left()+6.0..=r.right()-6.,r.bottom()+3.,Stroke::new(1.,LINE));
    }
    let edit=item.selected.is_none()&&click(ui,&format!("edit-{prefix}-{i}"),rect(r.right()-48.,r.center().y-22.,44.,44.),&format!("Edit {}",item.name),Icon::Sliders,false,Tone::Neutral);
    (resp.clicked(),edit)
}
fn paired(ui:&mut Ui,first:(&str,&str,Tone),second:(&str,&str,Tone))->(bool,bool){
    let r=slot(ui,64.);let w=((r.width()-10.)*0.5).min(185.);
    let a=text_button(ui,first.0,rect(r.left(),r.top()+8.,w,48.),first.1,first.2);
    let b=text_button(ui,second.0,rect(r.left()+w+10.,r.top()+8.,w,48.),second.1,second.2);
    (a,b)
}
enum Change{Idle,NewLocal,Toggle(String),Rename,Remove,NewSet,EditSet(usize)}
impl Collections{
    pub fn add_to(&mut self,key:String){self.add=Some(key);self.input.clear();self.message.clear();self.local=None;self.edit=None}
    pub fn leave(&mut self){self.viewer=Default::default()}
    pub fn back(&mut self)->bool{
        self.message.clear();
        if let Some(edit)=self.edit.as_mut(){
            if edit.back(){self.edit=None}
            return true
        }
        if let Some(local)=self.local.as_mut(){
            if local.confirm{local.confirm=false;focus::request("remove-local")}
            else{focus::request(format!("edit-folder-{}",local.index));self.local=None}
            return true
        }
        self.add=None;self.input.clear();false
    }
    fn personal(&mut self,ui:&mut Ui,d:&Data,art:&mut Art,action:&mut Act,change:&mut Change){
        let p=d.active();
        if let Some(t)=self.add.as_ref().and_then(|k|browse::find(d,k)){
            section(ui,&t.name);
            note(ui,"Choose a folder to add or remove this title. It stays in your library.",DIM)
        }else{intro(ui,false,&p.name)}
        let r=slot(ui,65.);
        let resp=edit_line(ui,"folder-name",rect(r.left(),r.top()+6.,r.width()-120.,48.),&mut self.input,"New folder name",false,false);
        if click(ui,"new-folder",rect(r.right()-112.,r.top()+6.,112.,48.),"Create",Icon::Plus,true,Tone::Primary)||resp.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter)){
            *change=Change::NewLocal
        }
        if p.folders.is_empty()&&self.add.is_none(){
            note(ui,"Create a folder, then pick one or more titles.",DIM)
        }
        for(i,(name,ids))in p.folders.iter().enumerate(){
            let img=ids.iter().find_map(|k|browse::find(d,k)).map(|t|if !t.art.is_empty(){t.art.clone()}else{t.poster.clone()}).unwrap_or_default();
            let (total,matches)=folder_items(ui.ctx(),d,ids,self.add.as_deref());
            let (open,edit)=entry(ui,art,i,Entry{name,detail:count(total,"title"),art:img,catalog:false,selected:self.add.as_ref().map(|_|!matches.is_empty())});
            if open{
                if self.add.is_some(){*change=Change::Toggle(name.clone())}else{*action=Act::Go(Page::Folder(name.clone()))}
            }
            if edit{self.local=Some(Local{original:name.clone(),draft:name.clone(),confirm:false,index:i});self.message.clear();focus::request("rename-folder")}
        }
    }
    fn catalogs(&mut self,ui:&mut Ui,d:&Data,art:&mut Art,action:&mut Act,change:&mut Change){
        let p=d.active();intro(ui,true,&p.name);
        let r=slot(ui,65.);
        if click(ui,"new-set",rect(r.left(),r.top()+6.,193.,48.),"New collection",Icon::Plus,true,Tone::Neutral){*change=Change::NewSet}
        if p.replica.collection_conflict.is_some(){
            note(ui,"Two versions are waiting for your choice.",ERROR);
            let r=slot(ui,52.);
            if text_button(ui,"collection-sync",rect(r.left(),r.top(),168.,46.),"Review in Sync",Tone::Neutral){*action=Act::Go(Page::Sync)}
        }else if p.replica.collections.is_empty(){
            note(ui,if p.replica.enabled{"Changes sync with this profile."}else{"Stored in this profile. Turn on Sync to share across devices."},DIM)
        }
        for (i,v) in p.replica.collections.iter().enumerate(){
            let mut img=art_url(v,"backdropImageUrl");
            if img.is_empty()&&let Some(f)=folders(v).first(){img=first_art(d,f)}
            let mut detail=count(folders(v).len(),"folder");
            if sets::on_home(id(v))&&v["pinToTop"]==true{detail.push_str("  ·  Pinned")}
            if p.shelves.iter().any(|s|s.id==sets::key(v)&&s.hidden){detail.push_str("  ·  Hidden")}
            let (open,edit)=entry(ui,art,i,Entry{name:title(v),detail,art:img,catalog:true,selected:None});
            if open{*action=Act::Go(Page::Collection(id(v).into(),String::new()))}
            if edit{*change=Change::EditSet(i)}
        }
    }
    fn change(&mut self,ctx:&Context,store:&mut Store,change:Change)->Result<Act>{
        match change{
            Change::Idle=>return Ok(Act::Idle),
            Change::NewLocal|Change::Toggle(_)=>{
                let create=matches!(change,Change::NewLocal);
                let name=if let Change::Toggle(n)=change{n}else{self.input.clone()};
                store.edit(|d|toggle_item(ctx,d,&name,self.add.as_deref(),create))?;
                self.input.clear();
                if self.add.is_some(){return Ok(Act::Back)}
                self.message.clear();return Ok(Act::Go(Page::Folder(name.trim().into())))
            }
            Change::Rename|Change::Remove=>{
                if let Some(local)=&self.local{
                    let name=matches!(change,Change::Rename).then_some(local.draft.as_str());
                    store.edit(|d|sets::rename(d.active_mut(),&local.original,name))?;
                    self.local=None;focus::request("folder-name")
                }
            }
            Change::NewSet|Change::EditSet(_)=>{
                if store.data().active().replica.collection_conflict.is_some(){return Err("Review the two versions in Sync first.".into())}
                self.edit=Some(editor::Editor::new(store.data(),if let Change::EditSet(i)=change{Some(i)}else{None})?);
                focus::request("set-name")
            }
        }
        self.message.clear();Ok(Act::Idle)
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,art:&mut Art,pool:&kinno_windows::tasks::Pool)->Act{
        if let Some(edit)=self.edit.as_mut(){
            let (action,close)=edit.show(ui,store,art,pool);
            if close{self.edit=None;self.message.clear()}
            return action
        }
        let d=store.data();
        let b=Bounds::get(ui);let mut change=Change::Idle;let mut action=Act::Idle;
        let label=if self.add.is_some(){"Save to folder"}else if self.local.is_some(){"Edit folder"}else{"Collections"};
        if head(ui,label,Some(&d.active().name)){return Act::Back}
        let mut top=86.;
        if !self.message.is_empty(){
            let area=rect(b.side,top,b.inner(),40.);describe(ui,area,&self.message,false);line(ui.painter(),area,&self.message,medium(15.),ERROR);top+=46.;
        }
        let mut area=b.body(top);area.max.x=area.max.x.min(area.left()+1160.);
        if let Some(local)=&mut self.local{
            area.max.x=area.max.x.min(area.left()+660.);
            vertical(ui,"local-edit",area,|ui|{
                if local.confirm{
                    section(ui,"Remove this folder?");
                    note(ui,&format!("“{}” will be removed from this profile. Titles stay in your library.",local.original),DIM);
                    let (yes,no)=paired(ui,("confirm-delete","Remove folder",Tone::Danger),("cancel","Keep folder",Tone::Neutral));
                    if yes{change=Change::Remove}else if no{action=Act::Back}
                }else{
                    section(ui,"Folder name");
                    let r=slot(ui,60.);edit_line(ui,"rename-folder",rect(r.left(),r.top(),r.width(),48.),&mut local.draft,"Folder name",false,false);
                    let (yes,no)=paired(ui,("save-local","Save changes",Tone::Primary),("remove-local","Remove folder",Tone::Danger));
                    if yes{change=Change::Rename}else if no{local.confirm=true;focus::request("cancel")}
                }
            });
        }else if self.add.is_none()&&area.width()>848.{
            let x=area.center().x;
            let end=(top+180.+80.*(d.active().folders.len().max(d.active().replica.collections.len())as f32)).min(area.bottom()-12.);
            ui.painter().vline(x,top+7.0..=end,Stroke::new(1.,LINE));
            let mut a=area;a.max.x=x-24.;let mut b=area;b.min.x=x+30.;
            vertical(ui,"personal",a,|ui|self.personal(ui,d,art,&mut action,&mut change));
            vertical(ui,"catalogs",b,|ui|self.catalogs(ui,d,art,&mut action,&mut change));
        }else{
            area.max.x=area.max.x.min(area.left()+710.);
            vertical(ui,"collections",area,|ui|{
                self.personal(ui,d,art,&mut action,&mut change);
                if self.add.is_none(){
                    let gap=slot(ui,49.);
                    ui.painter().hline(gap.x_range(),gap.center().y,Stroke::new(1.,LINE));
                    self.catalogs(ui,d,art,&mut action,&mut change)
                }
            });
        }
        match self.change(ui.ctx(),store,change){Ok(Act::Idle)=>action,Ok(act)=>act,Err(e)=>{self.message=e;Act::Idle}}
    }
}


impl Collections{
    pub fn clear_pick(&mut self){self.pick_filter.clear();self.pick_page=0;self.message.clear()}
    pub fn pick(&mut self,ui:&mut Ui,store:&mut Store,art:&mut Art,name:&str)->Act{
        let b=Bounds::get(ui);let d=store.data();let p=d.active();
        let Some(keys)=p.folders.get(name)else{return Act::Back};
        if head(ui,"Pick titles",None)||click(ui,"finish-pick",rect(b.end-107.,16.,107.,46.),"Done",Icon::Check,true,Tone::Primary){return Act::Back}
        let mut area=b.body(77.);area.max.x=area.max.x.min(area.left()+820.);
        let filter=rect(area.left()+4.,area.top(),area.width()-16.,47.);
        if edit_line(ui,"pick-search",filter,&mut self.pick_filter,"Find a film or series",true,false).changed(){self.pick_page=0}
        area.min.y+=59.;
        let mut choose=None;let mut action=Act::Idle;
        vertical(ui,"pick-titles",area,|ui|{
            if !self.message.is_empty(){note(ui,&self.message,ERROR)}
            let (total,_)=folder_items(ui.ctx(),d,keys,None);
            caption(ui,&format!("{} in {}   ·   Saved as you go",count(total,"title"),name));
            let q=self.pick_filter.to_lowercase();
            let list=p.titles.iter().filter(|t|q.is_empty()||t.name.to_lowercase().contains(&q)).collect::<Vec<_>>();
            let list=browse::catalog::distinct(ui.ctx(),d,list,browse::catalog::Keep::Member(keys));
            if list.is_empty(){
                note(ui,"Open a title or search your catalogs first. Then choose the folder icon on its details page.",DIM);
                let r=slot(ui,58.);
                if click(ui,"find-more",rect(r.left(),r.top(),158.,47.),"Search",Icon::Search,true,Tone::Neutral){action=Act::Go(Page::Search)}
                return
            }
            self.pick_page=self.pick_page.min((list.len()-1)/50);
            let at=self.pick_page*50;
            if at>0{
                let r=slot(ui,58.);
                if text_button(ui,"pick-prev",rect(r.left(),r.top(),174.,46.),"Previous titles",Tone::Neutral){self.pick_page-=1;focus::request("pick-search")}
            }
            for (i,t) in list.iter().skip(at).take(50).enumerate(){
                let info=if p.saved.contains(&t.key()){"In Library"}else{"Add to Library"};
                let detail=[info,&t.year].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join("   ·   ");
                let (clicked,_)=entry(ui,art,i,Entry{name:&t.name,art:if t.art.is_empty(){t.poster.clone()}else{t.art.clone()},detail,catalog:false,selected:Some(keys.contains(&t.key()))});
                if clicked{choose=Some(t.key())}
            }
            if at+50<list.len(){
                let r=slot(ui,58.);
                if text_button(ui,"pick-next",rect(r.left(),r.top(),152.,46.),"More titles",Tone::Neutral){self.pick_page+=1;focus::request("pick-prev")}
            }
        });
        if let Some(key)=choose{self.message=store.edit(|d|toggle_item(ui.ctx(),d,name,Some(&key),false)).err().unwrap_or_default()}
        action
    }
}

