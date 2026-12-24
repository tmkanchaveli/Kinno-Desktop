use super::*;
mod limits;
mod advanced;
use service::filters::{self as rules, Edit, Key as Field, Direction::Desc};
use service::{LIMIT,MINIMUM,MAX_RESULTS,CODEC,DV,HDR,SORT,NAME,DESCRIPTION};
type Options=&'static [(&'static str,&'static str)];
struct Control{key:&'static str,title:&'static str,hint:&'static str,options:Options}
const TAGS:Options=&[("ANY","Any"),("ONLY","Require"),("EXCLUDE","Exclude")];
const CONTROLS:&[Control]=&[
    Control{key:LIMIT,title:"Check availability",hint:"Look up these first results without preparing links",options:&[("0","Only when asked"),("1","First result"),("2","First 2"),("3","First 3"),("4","First 4"),("5","First 5")]},
    Control{key:MINIMUM,title:"Minimum resolution",hint:"Exclude lower resolutions",options:&[("ANY","Any"),("P720","720p"),("P1080","1080p"),("P2160","2160p")]},
    Control{key:SORT,title:"Sort by",hint:"Order the results from each add-on",options:&[("DEFAULT","Add-on order"),("QUALITY_DESC","Highest quality"),("SIZE_ASC","Smallest file"),("SIZE_DESC","Largest file"),("AUDIO","Audio first"),("LANGUAGE","Language first")]},
    Control{key:MAX_RESULTS,title:"Results per add-on",hint:"Enter 1 to 100, or 0 for all",options:&[]},
    Control{key:DV,title:"Dolby Vision",hint:"Use the format reported for each source",options:TAGS},
    Control{key:HDR,title:"High dynamic range",hint:"Use HDR tags, including combined HDR and Dolby Vision",options:TAGS},
    Control{key:CODEC,title:"Video codec",hint:"Filter by the reported encoding",options:&[("ANY","Any"),("H264","H.264"),("HEVC","HEVC"),("AV1","AV1")]},
    Control{key:NAME,title:"Source name",hint:"Use fields such as {service.shortName} and {stream.resolution}",options:&[]},
    Control{key:DESCRIPTION,title:"Source description",hint:"Use a label or fields such as {stream.filename}",options:&[]},
];
#[derive(Default)]
pub(super) struct Editor{index:Option<usize>,limits:Option<limits::Limits>,advanced:Option<advanced::Advanced>,undo:Option<rules::Undo>,draft:String,error:String}
fn initial(c:&Control)->&'static str{
    match c.key{MAX_RESULTS=>"0",_=>c.options.first().map_or("",|o|o.0)}
}
fn current<'a>(c:&Control,p:&'a Profile)->&'a str{
    p.settings.get(c.key).map_or_else(||initial(c),String::as_str)
}
fn order(first:Field)->Vec<(Field,rules::Direction)>{
    let mut keys=rules::best_order();
    keys.retain(|&(key,_)|key!=first);
    keys.insert(0,(first,Desc));
    keys
}
fn display(c:&Control,raw:&str)->String{
    if raw=="CUSTOM"&&!c.options.is_empty(){return "Custom rules".into()}
    if !c.options.is_empty(){return c.options.iter().find(|(k,_)|k==&raw).map_or("Imported choice",|o|o.1).into()}
    match c.key{
        MAX_RESULTS if raw=="0"=>"All results".into(),MAX_RESULTS=>raw.into(),
        _ if raw.is_empty()=>"Default".into(),_=>"Custom label".into()
    }
}
fn save(p:&mut Profile,c:&Control,text:&str,reset:bool)->Result<()>{
    if p.needs_pin(){return Err("Unlock this profile first.".into())}
    let value=if reset{initial(c)}else{text.trim()};
    match c.key{
        NAME|DESCRIPTION=>{
            if !reset{
                service::preview(p,c.key,value)?;
                p.settings.insert(c.key.into(),value.into());
            }
        }
        SORT if matches!(value,"AUDIO"|"LANGUAGE")=>{
            rules::apply(p,Edit::Order(order(if value=="AUDIO"{Field::Audio}else{Field::Language})))?;
        }
        LIMIT=>{
            if !c.options.iter().any(|v|v.0==value){return Err("Choose how many results to check.".into())}
            p.settings.insert(c.key.into(),value.into());
        }
        _=>service::set_filter(p,c.key,value)?,
    }
    if reset{p.settings.remove(c.key);}
    p.fetched.clear();
    Ok(())
}
impl Editor{
    pub fn step(&self)->usize{if let Some(a)=&self.advanced{return if self.index.is_some(){33}else{a.step()}}if self.limits.is_some(){return 20}self.index.map_or(0,|i|i+1)}
    pub fn back(&mut self)->bool{
        if let Some(a)=&mut self.advanced{
            if a.back(){return true}
            self.advanced=None;
            focus::request(if self.index.is_some(){"filter-custom"}else{"filter-rules"});
            return true
        }
        if self.limits.take().is_some(){focus::request("filter-limits");return true}
        let Some(i)=self.index.take()else{return false};
        self.error.clear();self.draft.clear();focus::request(format!("filter-{i}"));true
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store){
        if let Some(a)=&mut self.advanced{
            if self.index.is_some(){
                if a.sort(ui,store){self.advanced=None;self.back();}
            }else{a.show(ui,store)}
            return
        }
        if let Some(form)=&mut self.limits{
            if form.show(ui,store){self.back();}
            return
        }
        let p=store.data().active();
        if let Some(i)=self.index{
            let c=&CONTROLS[i];
            let r=slot(ui,47.);
            line(ui.painter(),r,c.title,bold(22.),FG);describe(ui,r,c.title,true);
            note(ui,c.hint,DIM);
            if !self.error.is_empty(){note(ui,&self.error,ERROR)}
            let mut submit=false;
            if c.options.is_empty(){
                let r=slot(ui,56.);
                let field=edit_line(ui,"filter-entry",rect(r.left(),r.top(),r.width(),47.),&mut self.draft,c.title,false,false);
                name_field(&field,c.title);
                submit=field.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter));
                if c.key!=MAX_RESULTS{
                    let sample=service::preview(p,c.key,self.draft.trim());
                    match sample{
                        Ok(example)=>note(ui,&format!("Example   ·   {example}"),FOCUS),
                        Err(e) if !self.draft.is_empty()&&self.error.is_empty()=>note(ui,&e,ERROR),
                        _=>{}
                    }
                }
            }else{
                for (j,(value,label)) in c.options.iter().enumerate(){
                    let r=slot(ui,53.).shrink2(vec2(0.,2.));
                    if row(ui,&format!("filter-option-{j}"),r,label,"",None,Some(*value==self.draft)).clicked(){
                        self.draft=(*value).into();self.error.clear();submit=true
                    }
                }
            }
            if c.key==SORT{
                let r=slot(ui,61.);
                if row(ui,"filter-custom",r,"Custom order","Choose priorities and direction",None,None).clicked(){
                    self.advanced=Some(advanced::Advanced::sorting(&rules::read(p)));return
                }
            }
            let r=slot(ui,69.);
            if c.options.is_empty()&&text_button(ui,"filter-save",rect(r.left(),r.top()+8.,112.,47.),"Save",Tone::Primary){submit=true}
            let x=r.left()+if c.options.is_empty(){124.}else{0.};
            let reset=click(ui,"filter-reset",rect(x,r.top()+8.,120.,47.),"Reset",Icon::Retry,true,Tone::Neutral);
            if submit||reset{
                match store.edit(|d|save(d.active_mut(),c,&self.draft,reset)){
                    Ok(())=>{self.back();}
                    Err(e)=>{self.error=e;focus::request(if c.options.is_empty(){"filter-entry"}else{"filter-option-0"})}
                }
            }
            return
        }
        note(ui,"Applies to the next search on this profile. Files in your cloud library are unaffected.",DIM);
        let state=rules::read(p);
        if !self.error.is_empty(){note(ui,&self.error,ERROR)}
        if let Some(last)=&self.undo{
            let r=slot(ui,56.);
            if text_button(ui,"filter-undo",rect(r.left(),r.top()+4.,164.,46.),"Undo reset",Tone::Neutral){
                match store.edit(|d|last.restore(d.active_mut())){
                    Ok(())=>{self.undo=None;self.error.clear();}
                    Err(e)=>self.error=e
                }
                return
            }
        }
        if state.invalid{
            note(ui,"Some saved filters are unreadable. Remove damaged filters to edit again. You can undo this here.",ERROR);
            let r=slot(ui,60.);
            if text_button(ui,"filter-recover",rect(r.left(),r.top()+5.,192.,47.),"Recover filters",Tone::Neutral){
                self.reset(store,Edit::Recover)
            }
            return
        }
        let total=Settings::from_profile(p).max_results.to_string();
        for (i,c) in CONTROLS.iter().enumerate(){
            if i==4{
                let r=slot(ui,78.);
                if row(ui,"filter-limits",r,"Result limits",&limits::summary(&state),None,None).clicked(){
                    self.undo=None;self.limits=Some(limits::Limits::new(&state));return
                }
            }
            if i==1{caption(ui,"Results")}
            if i==7{
                let r=slot(ui,75.);
                if row(ui,"filter-rules",r,"Advanced rules","Prefer, require or exclude by tag, language or group",None,None).clicked(){
                    self.undo=None;self.advanced=Some(advanced::Advanced::default());focus::request("rules-Resolution");return
                }
                caption(ui,"Labels")
            }
            let raw=match c.key{
                MAX_RESULTS=>total.as_str(),
                SORT if state.order==order(Field::Audio)=>"AUDIO",
                SORT if state.order==order(Field::Language)=>"LANGUAGE",
                MINIMUM|CODEC|SORT|HDR|DV=>state.basic(c.key).unwrap_or("CUSTOM"),
                _=>current(c,p)
            };
            let r=slot(ui,67.);
            if row(ui,&format!("filter-{i}"),r,c.title,&display(c,raw),None,None).clicked(){
                self.undo=None;self.index=Some(i);self.draft=raw.into();
                if c.options.is_empty(){focus::request("filter-entry")}
                else{focus::request(format!("filter-option-{}",c.options.iter().position(|o|o.0==raw).unwrap_or(0)))}
                return
            }
        }
        if p.settings.contains_key(NAME)||p.settings.contains_key(DESCRIPTION){
            let r=slot(ui,64.);
            if text_button(ui,"filter-reset-labels",rect(r.left(),r.top()+8.,204.,48.),"Reset both labels",Tone::Neutral){
                self.reset(store,Edit::ResetTemplates)
            }
        }
    }
    fn reset(&mut self,store:&mut Store,change:Edit){
        match store.edit(|d|rules::apply(d.active_mut(),change)){
            Ok(u)=>{self.error.clear();self.undo=Some(u);focus::request("filter-undo");}
            Err(e)=>self.error=e
        }
    }
}
