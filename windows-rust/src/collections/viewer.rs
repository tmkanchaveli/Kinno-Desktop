use super::*;
use kinno_windows::tasks::{Pool,Ticket};
use std::sync::{Arc,Weak};
use std::collections::BTreeMap;

fn dimensions(v:&V,unit:f32)->Vec2{
    match text(v,"tileShape").to_ascii_lowercase().as_str(){
        "square"=>Vec2::splat(unit*1.13),
        "landscape"|"wide"=>vec2(unit*1.83,unit*1.03),
        _=>vec2(unit,unit*1.46)
    }
}
fn tile(ui:&Ui,art:&mut Art,d:&Data,main:Rect,f:&V,name:&str)->bool{
    let heading=title(f);let detail=count(sources(f).len(),"catalog");
    let resp=hit(ui,name,main,&format!("{heading}, {detail}"),None);
    if ui.is_rect_visible(main){
        let p=ui.painter();
        let area=press(main.shrink(3.),&resp);
        let show=f["hideTitle"]!=true;
        let photo=rect(area.left(),area.top(),area.width(),area.height()-if show{42.}else{0.});
        let photo_key=first_art(d,f);
        let emoji=text(f,"coverEmoji");
        let focused=artwork::focused(ui,art,d,f,&resp);
        if let Some(tex)=focused{
            cover(p,&tex,photo,12)
        }else if photo_key.is_empty(){
            let (light,dark)=match id(f).bytes().fold(0usize,|s,b|s+b as usize)%4{
                0=>(rgb(0x345d6c),rgb(0x142933)),1=>(rgb(0x835235),rgb(0x331f1b)),
                2=>(rgb(0x474276),rgb(0x201c2e)),_=>(rgb(0x305955),rgb(0x122826))
            };
            finish(p,photo,12,light,dark,Color32::from_white_alpha(36));
            let q=rect(photo.left()+16.,photo.top()+15.,photo.width()-32.,photo.height()-30.);
            if emoji.is_empty(){icon(p,q.left_top()+vec2(14.,14.),28.,FOCUS,Icon::Folder)}
            else{line(p,rect(q.left(),q.top(),q.width(),36.),emoji,body(29.),FG)}
            if !show{paragraph(p,rect(q.left(),q.top()+38.,q.width(),q.height()-40.),heading,bold(21.),FG,3)}
            else{line(p,rect(q.left(),q.bottom()-24.,q.width(),24.),&detail,medium(15.),FG)}
        }else{paint_cover(p,art,photo,&photo_key,heading,12)}
        if show{line(p,rect(photo.left()+2.,photo.bottom()+3.,photo.width()-4.,36.),heading,medium(16.),FG)}
        hover(p,photo,12,&resp);
        if resp.has_focus(){outline(p,photo.expand(2.),14)}
    }
    resp.on_hover_text(heading).clicked()
}
pub fn home(ui:&mut Ui,art:&mut Art,b:Bounds,d:&Data,set:&V,label:&str,action:&mut Act){
    if browse::row_heading(ui,b,label,true,&format!("browse-collection-{:x}",Id::new(id(set)).value())){*action=Act::Go(Page::Collection(id(set).into(),String::new()))}
    let unit=(b.inner()*0.166).clamp(135.,193.);
    let area=|f:&V|dimensions(f,unit)+vec2(6.,if f["hideTitle"]==true{6.}else{48.});
    let tallest=folders(set).iter().map(|f|area(f).y).fold(0f32,f32::max);
    let r=slot(ui,tallest+27.);
    // Use the outer Home clip, since the inner scroll area can be fully clipped
    // just below the viewport. Leave the other workers for visible artwork.
    let view=ui.clip_rect();
    let nearby=r.bottom()>=view.top()-64.&&r.top()<=view.bottom()+440.;
    let key=sets::key(set);
    horizontal(ui,&key,rect(b.side-3.,r.top(),b.inner()+3.,tallest+13.),|ui|{
        for f in folders(set){
            let size=area(f);
            let (raw,_)=ui.allocate_exact_size(size,Sense::hover());
            let rect=Rect::from_min_size(pos2(raw.left(),r.top()+3.),size);
            if nearby&&art.can_prepare(1)&&!ui.is_rect_visible(rect)
                &&rect.right()>=b.side-3.&&rect.left()<b.side+b.inner()+size.x{
                art.prepare(&first_art(d,f),1);
            }
            if tile(ui,art,d,rect,f,&control(set,f)){*action=Act::Go(Page::Collection(id(set).into(),id(f).into()))}
            ui.add_space(10.);
        }
    })
}
fn control(set:&V,f:&V)->String{
    let hash=Id::new((id(set),id(f)));
    format!("collection-tile-{:x}",hash.value())
}
fn landing(ui:&mut Ui,art:&mut Art,d:&Data,v:&V)->Act{
    if head(ui,title(v),None){return Act::Back}
    let b=Bounds::get(ui);let mut action=Act::Idle;
    vertical(ui,&sets::key(v),b.body(79.),|ui|{
        if folders(v).is_empty(){note(ui,"There are no folders in this collection yet.",DIM)}
        for (i,f) in folders(v).iter().enumerate(){
            let r=slot(ui,103.).shrink2(vec2(0.,4.));
            let k=format!("open-folder-{i}");let n=title(f);
            let names=sources(f).iter().take(3).map(|s|sets::label(d,s)).collect::<Vec<_>>().join("   ·   ");
            let label=if names.is_empty(){"Choose a source in Edit collection"}else{&names};
            let resp=hit(ui,&k,r,&format!("{n}, {label}"),None);
            if ui.is_rect_visible(r){
                let p=ui.painter();
                if resp.hovered()||resp.has_focus(){p.rect_filled(r,12,HOVER);}
                if resp.has_focus(){outline(p,r,12)}
                let img=first_art(d,f);
                let t=rect(r.left()+9.,r.top()+10.,if b.w<610.{91.}else{133.},r.height()-20.);
                if img.is_empty(){face(p,t.shrink2(vec2(9.,6.)),true)}else{paint_cover(p,art,t,&img,n,9)}
                let x=t.right()+18.;let w=r.right()-x-43.;
                line(p,rect(x,r.center().y-27.,w,31.),n,bold(18.),FG);
                line(p,rect(x,r.center().y+6.,w,22.),label,body(14.),DIM);
                icon(p,r.right_center()-vec2(23.,0.),20.,DIM,Icon::Next);
            }
            if resp.clicked(){action=Act::Go(Page::Collection(id(v).into(),id(f).into()))}
        }
    });
    action
}
#[derive(Default)]
struct Request{ticket:Option<Ticket<sets::Reply>>,skip:usize,before:sets::Page,error:Option<String>,attempted:bool}
#[derive(Default)]
pub(super) struct Viewer{
    tab:usize,folder:Option<(String,V)>,requests:BTreeMap<String,Request>,grid_page:usize,
    expand:Option<usize>,owner:Weak<()>
}
impl Viewer{
    fn tick(&mut self,ctx:&Context,store:&mut Store,pool:&Pool,collection:&str,f:&V){
        let owner=Arc::downgrade(&store.data().active().viewer_lifetime);
        if !self.owner.ptr_eq(&owner)||self.folder.as_ref().is_none_or(|(c,v)|c!=collection||v!=f){
            *self=Self{folder:Some((collection.to_string(),f.clone())),owner,..Default::default()};
        }
        let mut active=0;
        for (q,r) in &mut self.requests{
            if let Some(result)=Ticket::take(&mut r.ticket){
                let result=result.and_then(|reply|store.edit(|d|reply.commit(d,q,std::mem::take(&mut r.before))));
                r.error=result.err()
            }
            if r.ticket.is_some(){active+=1}
        }
        let d=store.data();
        for s in sources(f){
            if active>=4{break}
            let Ok(q)=sets::source_key(d,s)else{continue};
            let preset=self.requests.contains_key(&q);
            let r=self.requests.entry(q).or_default();
            if r.ticket.is_some()||r.attempted{continue}
            r.attempted=true;
            r.before=sets::page(d,s).unwrap_or_default();
            if !preset&&now().saturating_sub(r.before.updated)<15*60*1000{continue}
            let load=match sets::Load::new(d,s,r.skip){Ok(load)=>load,Err(e)=>{r.error=Some(e);continue}};
            r.error=None;
            r.ticket=Some(pool.submit(ctx,move|agent,alive|load.run(agent,alive)));
            active+=1
        }
    }
    fn list<'a>(&mut self,ui:&mut Ui,d:&'a Data,f:&V,i:usize)->(Vec<&'a Title>,bool,bool){
        let s=&sources(f)[i];
        let q=match sets::source_key(d,s){
            Ok(key)=>key,
            Err(e)=>{
                note(ui,&format!("{}  ·  {e}",sets::label(d,s)),ERROR);
                return (vec![],false,false)
            }
        };
        let page=sets::page(d,s).unwrap_or_default();
        let entry=self.requests.get(&q);
        let loading=entry.is_none_or(|r|r.ticket.is_some()||!r.attempted);
        let error=entry.and_then(|r|r.error.as_ref());
        let failed=error.is_some();
        if let Some(e)=error{
            note(ui,&format!("{}  ·  {e}",sets::label(d,s)),ERROR);
            let r=slot(ui,58.);
            if click(ui,&format!("retry-catalog-{i}"),rect(r.left(),r.top()+4.,153.,46.),"Try again",Icon::Retry,true,Tone::Neutral){
                self.requests.get_mut(&q).unwrap().attempted=false;
                ui.ctx().request_repaint()
            }
        }else if loading{note(ui,&format!("Loading {}…",sets::label(d,s)),DIM)}
        let items=page.keys.iter().filter_map(|k|browse::find(d,k)).filter(|t|browse::visible(d,t)).collect();
        (items,page.more&&!loading&&!failed,loading||failed)
    }
    fn more(&mut self,ui:&mut Ui,d:&Data,f:&V,indices:&[usize]){
        if indices.is_empty(){return}
        let r=slot(ui,69.);
        if text_button(ui,"more-catalog",rect(r.left(),r.top()+8.,171.,46.),"Load more",Tone::Neutral){
            for &i in indices{
                let s=&sources(f)[i];
                if let Ok(key)=sets::source_key(d,s)&&let Some(page)=sets::page(d,s){
                    if let Some(r)=self.requests.get_mut(&key){r.attempted=false;r.skip=page.next}
                }
            }
            ui.ctx().request_repaint()
        }
    }
    fn draw(&mut self,ui:&mut Ui,art:&mut Art,d:&Data,v:&V,f:&V)->Act{
        let b=Bounds::get(ui);let mut action=Act::Idle;
        if head(ui,title(f),Some(title(v))){return Act::Back}
        let rows=matches!(text(v,"viewMode"),"ROWS"|"FOLLOW_LAYOUT");
        let ss=sources(f);
        let all=v["showAllTab"]!=false&&ss.len()>1;
        let seed=format!("folder-{:x}-{}-{}",Id::new((id(v),id(f))).value(),self.tab,self.grid_page);
        vertical(ui,&seed,b.body(78.),|ui|{
            if self.grid_page==0&&self.expand.is_none()&&artwork::banner(ui,art,b,v,f){
                action=Act::FolderPreview;
            }
            if ss.is_empty(){note(ui,"This folder has no sources. Choose a catalog in Edit collection.",DIM);return}
            if rows&&self.expand.is_none(){
                for (i,s) in ss.iter().enumerate(){
                    if browse::row_heading(ui,b,&sets::label(d,s),true,&format!("browse-source-{i}")){
                        self.expand=Some(i);self.grid_page=0;focus::request("all-rows")
                    }
                    let (items,_,busy)=self.list(ui,d,f,i);
                    if !items.is_empty()||!busy{browse::rail(ui,art,b,d,&format!("catalog-{i}"),&items,false,&mut action)}
                }
                return
            }
            if let Some(i)=self.expand{
                let r=slot(ui,58.);
                if click(ui,"all-rows",rect(r.left(),r.top(),132.,46.),"All rows",Icon::Back,true,Tone::Neutral){self.expand=None;focus::request("back")}
                caption(ui,&sets::label(d,&ss[i]))
            }else if ss.len()>1{
                let mut labels=ss.iter().map(|s|sets::label(d,s)).collect::<Vec<_>>();
                if all{labels.insert(0,"All".into())}
                self.tab=self.tab.min(labels.len()-1);let before=self.tab;
                browse::tabs(ui,b,"catalog-tab",None,&labels.iter().map(String::as_str).collect::<Vec<_>>(),&mut self.tab);
                if self.tab!=before{self.grid_page=0}
            }
            let selected=if rows{self.expand}else{self.tab.checked_sub(usize::from(all))};
            let mut list=vec![];let mut more=vec![];let mut busy=false;
            for i in 0..ss.len(){
                if selected.is_some_and(|at|at!=i){continue}
                let (items,can_page,pending)=self.list(ui,d,f,i);
                busy|=pending;
                if can_page{more.push(i)}
                list.extend(items);
            }
            let list=browse::catalog::distinct(ui.ctx(),d,list,browse::catalog::Keep::Best);
            if list.is_empty()&&!busy{note(ui,"No titles in this selection.",DIM)}
            self.grid_page=self.grid_page.min(list.len().saturating_sub(1)/60);
            let start=self.grid_page*60;
            if start>0{
                let r=slot(ui,58.);
                if text_button(ui,"prev-catalog",rect(r.left(),r.top(),178.,46.),"Previous titles",Tone::Neutral){self.grid_page-=1;focus::request("back")}
            }
            let (cols,w,h)=browse::grid_metrics(b,d);
            for group in list[start..list.len().min(start+60)].chunks(cols){
                let row=slot(ui,h+24.);
                for (col,t)in group.iter().enumerate(){
                    let r=rect(row.left()+col as f32*(w+15.),row.top()+5.,w,h);
                    let resp=browse::card(ui,art,d,&format!("collection-card-{:x}",browse::token(t)),r,t,false,"collections");
                    if resp.clicked(){action=Act::Go(Page::Detail(t.key()))}
                    if resp.secondary_clicked(){action=Act::Save(t.key())}
                }
            }
            if start+60<list.len(){
                let r=slot(ui,66.);
                if text_button(ui,"next-catalog",rect(r.left(),r.top(),177.,46.),"More titles",Tone::Neutral){self.grid_page+=1;focus::request("prev-catalog")}
            }else{self.more(ui,d,f,&more)}
            let r=slot(ui,57.);
            if !busy&&click(ui,"refresh-catalog",rect(r.left(),r.top(),166.,46.),"Refresh folder",Icon::Retry,true,Tone::Quiet){
                self.requests.values_mut().for_each(|r|*r=Request::default());
                ui.ctx().request_repaint()
            }
        });
        action
    }
}
impl Collections{
    pub fn collapse(&mut self)->bool{
        if let Some(i)=self.viewer.expand.take(){
            self.viewer.grid_page=0;
            focus::request(format!("browse-source-{i}"));true
        }else{false}
    }
    pub fn open(&mut self,ui:&mut Ui,store:&mut Store,pool:&Pool,art:&mut Art,set:&str,folder:&str)->Act{
        let d=store.data();
        if let Some(v)=sets::find(d.active(),set){
            if folder.is_empty(){return landing(ui,art,d,v)}
            if let Some(f)=folders(v).iter().find(|f|id(f)==folder).cloned(){
                self.viewer.tick(ui.ctx(),store,pool,set,&f);
                let d=store.data();
                if let Some(v)=sets::find(d.active(),set){return self.viewer.draw(ui,art,d,v,&f)}
            }
        }
        self.leave();
        if head(ui,"Collection changed",None){return Act::Back}
        hint(ui,Bounds::get(ui).body(86.),"This folder is no longer available.","Go back to see the latest collections.");Act::Idle
    }
}
