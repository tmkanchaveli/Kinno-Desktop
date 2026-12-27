//! Choose a built-in face, try a private one and review local file changes.
use super::*;
use crate::art::Art;
use kinno_windows::{appearance,caption_fonts::{Library,Import},font_import::{self,Font},
    storage::Result,tasks::{self,Pool,Ticket}};
use std::path::{Path,PathBuf};
use std::sync::Arc;

const PREFIX:&str="Kinno.PrivateCaption.";
fn family(slot:u8,id:&str)->String{format!("{PREFIX}{slot}.{id}")}

fn replace(ctx:&Context, next:Option<(String,Vec<u8>)>){
    let mut defs=ctx.fonts(|f|f.definitions().clone());
    let n=defs.font_data.len();
    defs.font_data.retain(|key,_|!key.starts_with(PREFIX));
    if next.is_none()&&n==defs.font_data.len(){return}
    defs.families.retain(|family,_|!matches!(family,FontFamily::Name(name) if name.starts_with(PREFIX)));
    if let Some((key,bytes))=next{
        let mut names=vec![key.clone()];
        names.extend(defs.families.get(&FontFamily::Proportional).into_iter().flatten().cloned());
        defs.font_data.insert(key.clone(),Arc::new(FontData::from_owned(bytes)));
        defs.families.insert(FontFamily::Name(key.into()),names);
    }
    ctx.set_fonts(defs);
    ctx.request_repaint()
}

pub(crate) fn clear_private_font(ctx:&Context){replace(ctx,None)}
pub(super) fn sample_font(ctx:&Context,slot:u8,id:&str,size:f32)->Option<FontId>{
    if !font_import::is_custom(id){return None}
    let font=FontFamily::Name(family(slot,id).into());
    ctx.fonts(|f|f.definitions().families.contains_key(&font)).then(||FontId::new(size,font))
}
pub(super) fn focus_id(d:&Data)->String{
    let id=Key::Face.value(d);
    font_import::list(d.active()).ok().and_then(|fonts|fonts.iter().position(|f|f.id==id))
        .map_or_else(||"font-import".into(),|i|format!("font-{i}"))
}

#[derive(Default)]
pub(super) struct Picker {
    entry:bool,
    path:String,
    from_drop:bool,
    work:Option<Ticket<Import>>,
    review:Option<Import>,
    remove:Option<(usize,Font,Library)>,
    error:String,
    tried:String,
    pending:Option<Ticket<Vec<u8>>>,
    unavailable:bool,
    sample:Option<String>,
    pointer:bool,
}
impl Picker{
    pub fn open(&mut self){*self=Self::default()}
    pub fn drop_file(&mut self,path:&Path){
        self.open();self.entry=true;
        self.path=path.to_string_lossy().into_owned();
        self.from_drop=true;
    }
    pub fn back(&mut self)->bool{
        if let Some((i,_,_))=self.remove.take(){
            self.error.clear();focus::request(format!("font-remove-{i}"));return true
        }
        if self.entry{
            self.open();
            focus::request("font-import");
            return true
        }
        false
    }
    pub fn ensure(&mut self,ctx:&Context,store:&Store,pool:&Pool,id:&str){
        if !font_import::is_custom(id){return}
        let slot=store.data().active_slot;
        let name=family(slot,id);
        if name!=self.tried{
            self.tried=name.clone();self.unavailable=false;self.pending=None;
            if sample_font(ctx,slot,id,16.).is_some(){return}
            let viewer=Library::snapshot(store);
            let value=id.to_owned();
            self.pending=Some(pool.submit(ctx,move|_,alive|{
                tasks::check(alive)?;
                viewer?.preview(&value)
            }));
        }
        if let Some(result)=Ticket::take(&mut self.pending){
            match result{Ok(bytes)=>replace(ctx,Some((name,bytes))), Err(_)=>self.unavailable=true}
        }
    }
    fn prepare(&mut self,ctx:&Context,store:&Store,pool:&Pool){
        let viewer=Library::snapshot(store);
        let path=PathBuf::from(self.path.trim().trim_matches('"'));
        self.error.clear();self.pending=None;
        self.work=Some(pool.submit(ctx,move|_,alive|{
            tasks::check(alive)?;
            let candidate=viewer?.prepare(&path)?;
            tasks::check(alive)?;
            Ok(candidate)
        }));
        focus::request("font-cancel");
    }
    fn import(&mut self,ui:&mut Ui,r:Rect,store:&mut Store,pool:&Pool,art:&mut Art)->bool{
        if std::mem::take(&mut self.from_drop){self.prepare(ui.ctx(),store,pool)}
        if let Some(answer)=Ticket::take(&mut self.work){
            match answer{
                Ok(mut proposal)=>{
                    self.tried=family(store.data().active_slot,&proposal.font.id);
                    replace(ui.ctx(),Some((self.tried.clone(),proposal.preview())));
                    self.unavailable=false;
                    self.review=Some(proposal);
                    focus::request("font-use");
                }
                Err(e)=>{self.error=e;focus::request("font-path")}
            }
        }
        let mut save=false;
        let mut cancel=false;
        let mut again=false;
        vertical(ui,if self.review.is_some(){"font-review"}else{"font-pick"},r.expand2(vec2(4.,0.)),|ui|{
            if let Some(review)=&self.review{
                let sample=slot(ui,(r.height()*0.34).clamp(80.,176.)).shrink2(vec2(0.,4.));
                colors::preview(ui,art,sample,store.data(),Some((Key::Face,&review.font.id)));
                let label=if review.font.name==review.font.family{review.font.name.clone()}else{format!("{}  ·  {}",review.font.name,review.font.family)};
                caption(ui,&label);
                note(ui,kinno_windows::device_text!("Use this font for plain text captions in new videos. The private copy stays on this ", " for this profile."),DIM);
                if !self.error.is_empty(){note(ui,&self.error,ERROR)}
                let row=slot(ui,55.);
                save=text_button(ui,"font-use",rect(row.left(),row.top(),149.,48.),if self.error.is_empty(){"Use font"}else{"Retry"},Tone::Primary);
                cancel=text_button(ui,"font-cancel",rect(row.left()+158.,row.top(),101.,48.),"Cancel",Tone::Neutral);
                let row=slot(ui,50.);
                again=click(ui,"font-again",rect(row.left(),row.top(),209.,46.),"Choose another file",Icon::Folder,true,Tone::Quiet);
            }else if self.work.is_some(){
                note(ui,"Checking this font…",FG);
                let row=slot(ui,55.);
                cancel=text_button(ui,"font-cancel",rect(row.left(),row.top(),109.,48.),"Cancel",Tone::Neutral);
            }else{
                let row=slot(ui,60.);
                if click(ui,"font-browse",rect(row.left(),row.top(),182.,48.),"Choose file",Icon::Folder,true,Tone::Primary){
                    match crate::platform::pick_caption_font(){
                        Ok(Some(path))=>{self.drop_file(&path);ui.ctx().request_repaint()}
                        Ok(None)=>focus::request("font-browse"),
                        Err(e)=>self.error=e
                    }
                }
                note(ui,"Choose a TrueType or OpenType file up to 10 MB. You can also drop the file here or paste its local path.",DIM);
                let input=slot(ui,53.).shrink2(vec2(0.,3.));
                let edit=edit_line(ui,"font-path",input,&mut self.path,"Local font file",false,false);
                if edit.changed(){self.error.clear()}
                if !self.error.is_empty(){note(ui,&self.error,ERROR)}
                let row=slot(ui,60.);
                let filled=!self.path.trim().is_empty();
                let go=filled&&(text_button(ui,"font-check",rect(row.left(),row.top()+7.,138.,48.),"Preview font",Tone::Primary)
                    ||edit.lost_focus()&&ui.input(|i|i.key_pressed(egui::Key::Enter)));
                cancel=text_button(ui,"font-cancel",rect(row.left()+if filled{148.}else{0.},row.top()+7.,109.,48.),"Cancel",Tone::Neutral);
                if go{self.prepare(ui.ctx(),store,pool)}
            }
        });
        if cancel{self.back();clear_private_font(ui.ctx())}
        if again{self.open();self.entry=true;focus::request("font-browse");clear_private_font(ui.ctx())}
        if save&&let Some(review)=self.review.as_mut(){
            match review.save(store){
                Ok(())=>{self.open();return true}
                Err(e)=>{self.error=e;focus::request("font-use")}
            }
        }
        false
    }


    fn confirm_remove(&mut self,ui:&mut Ui,r:Rect,store:&mut Store)->bool{
        let Some((i,font,library))=&self.remove else{return false};
        let is_current=Key::Face.value(store.data())==font.id;
        let mut confirm=false;let mut cancel=false;
        vertical(ui,"font-detach",r.expand2(vec2(4.,0.)),|ui|{
            caption(ui,&format!("Remove {}?",font.name));
            note(ui,if is_current{"New videos will use the player default. Your original file and other profiles stay unchanged."}else{"Remove this font from your choices. Your original file and other profiles stay unchanged."},FG);
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            let row=slot(ui,58.);
            cancel=text_button(ui,"font-keep",rect(row.left(),row.top(),105.,48.),"Keep",Tone::Neutral);
            confirm=text_button(ui,"font-confirm",rect(row.left()+115.,row.top(),154.,48.),"Remove font",Tone::Danger);
        });
        if confirm{
            let index=*i;
            match library.remove(store,&font.id){
                Ok(())=>{
                    clear_private_font(ui.ctx());
                    self.open();
                    if is_current{return true}
                    focus::request(if index==0{"font-import".into()}else{format!("font-{}",index-1)});
                }
                Err(e)=>{self.error=e;focus::request("font-confirm")}
            }
        }else if cancel{self.back();}
        false
    }
    pub fn show(&mut self,ui:&mut Ui,area:Rect,store:&mut Store,pool:&Pool,art:&mut Art)->bool{
        if self.entry{return self.import(ui,area,store,pool,art)}
        if self.remove.is_some(){return self.confirm_remove(ui,area,store)}
        let d=store.data();
        let saved=Key::Face.value(d);
        let list=font_import::list(d.active());
        let imported=list.as_deref().unwrap_or_default();
        let selected_missing=font_import::is_custom(saved)&&!imported.iter().any(|f|f.id==saved);
        let height=(area.height()*0.27).clamp(82.,164.);
        let pin=area.height()>312.;
        let y=area.top();
        let mut pick=None;
        let mut remove=None;
        let mut importing=false;
        let mut sample=None;
        let mut hover=None;
        let mut keyboard=None;
        let mut start=y;
        if pin{
            sample=Some(rect(area.left(),start,area.width()-5.,height));
            start+=height+7.;
        }
        let list_area=rect(area.left()-4.,start,area.width()+8.,area.bottom()-start);
        vertical(ui,"font-choices",list_area,|ui|{
            if !pin{
                let r=slot(ui,height+6.).shrink2(vec2(0.,3.));
                let id=self.sample.as_deref().unwrap_or(saved);
                colors::preview(ui,art,r,d,Some((Key::Face,id)));
            }
            let bar=slot(ui,54.);
            let import=rect(bar.right()-143.,bar.top()+3.,143.,46.);
            let msg=if bar.width()>=475.{"Plain text captions in new videos"}else{"For new videos"};
            line(ui.painter(),rect(bar.left(),bar.top(),bar.width()-150.,54.),msg,body(15.),DIM);
            importing=click(ui,"font-import",import,"Import font",Icon::Plus,true,Tone::Neutral);
            if let Err(message)=&list{note(ui,message,ERROR)}
            if selected_missing||self.unavailable{
                note(ui,"This font is unavailable. Import the file or choose another face. New videos use the player default until then.",ERROR)
            }
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            for (i,f) in imported.iter().enumerate(){
                let r=slot(ui,66.);
                let choice=rect(r.left(),r.top()+1.,r.width()-51.,r.height()-2.);
                let resp=row(ui,&format!("font-{i}"),choice,&f.name,&f.family,None,Some(saved==f.id));
                if resp.has_focus(){keyboard=Some(f.id.clone())}
                if resp.hovered(){hover=Some(f.id.clone())}
                if resp.clicked(){pick=Some((f.id.clone(),format!("font-{i}")))}
                if click(ui,&format!("font-remove-{i}"),rect(r.right()-46.,r.center().y-23.,46.,46.),&format!("Remove {}",f.name),Icon::Close,false,Tone::Neutral){remove=Some((i,f.clone()))}
            }
            if !imported.is_empty(){caption(ui,"Built in")}
            for &(id,label) in appearance::FACES{
                let r=slot(ui,54.).shrink2(vec2(0.,1.));
                let resp=row(ui,&format!("option-{id}"),r,label,"",None,Some(saved==id));
                if resp.has_focus(){keyboard=Some(id.into())}
                if resp.hovered(){hover=Some(id.into())}
                if resp.clicked(){pick=Some((id.to_owned(),format!("option-{id}")))}
            }
        });
        if ui.input(|i|i.pointer.delta()!=Vec2::ZERO||i.pointer.any_pressed()){self.pointer=true}
        if ui.input(|i|i.events.iter().any(|e|matches!(e,Event::Key{pressed:true,..}))){self.pointer=false}
        let chosen=if self.pointer{hover.or(keyboard)}else{keyboard.or(hover)};
        if let Some(chosen)=chosen{
            if self.sample.as_ref()!=Some(&chosen){ui.ctx().request_repaint()}
            self.sample=Some(chosen);
        }
        let id=self.sample.clone().unwrap_or_else(||saved.to_owned());
        self.ensure(ui.ctx(),store,pool,&id);
        if let Some(r)=sample{colors::preview(ui,art,r,d,Some((Key::Face,&id)))}
        if importing{
            self.open();self.entry=true;focus::request("font-browse");
        }else if let Some((i,font))=remove{
            match Library::snapshot(store){
                Ok(library)=>{self.error.clear();self.remove=Some((i,font,library));focus::request("font-keep")}
                Err(e)=>self.error=e,
            }
        }else if let Some((value,control))=pick{
            let result:Result<()>=if font_import::is_custom(&value)&&(self.unavailable||self.pending.is_some()){
                Err(if self.pending.is_some(){"Checking this font. Try again in a moment."}else{"Import this font again before using it."}.into())
            }else{store.edit(|d|Key::Face.set(d,Some(&value)))};
            match result{
                Ok(())=>{self.open();return true}
                Err(e)=>{self.error=e;focus::request(control)}
            }
        }
        false
    }
}
