//! Profile-bound font transactions. Carry only the protected index to the
//! background worker. Do not copy credentials, browsing or playback history.
use crate::{font_import::{self, ActiveFont, Batch, Font}, model::Profile, prefs::Key, storage::{Result,Store}};
use std::path::{Path,PathBuf};

const CHANGED:&str="The active profile or its fonts changed. Review the font again.";

pub struct Library {
    root:PathBuf,
    viewer:Profile,
    selected:Option<String>,
}

impl Library {
    pub fn snapshot(store:&Store)->Result<Self>{
        let p=store.data().active();
        if p.needs_pin(){return Err("Unlock this profile to use its fonts.".into())}
        let mut viewer=Profile{slot:p.slot,..Default::default()};
        if let Some(value)=p.settings.get(font_import::KEY){
            viewer.settings.insert(font_import::KEY.into(),value.clone());
        }
        Ok(Self{root:store.root().to_owned(),viewer,selected:Key::Face.saved(store.data()).map(str::to_owned)})
    }
    pub fn preview(&self,id:&str)->Result<Vec<u8>>{font_import::preview(&self.root,&self.viewer,id)}
    pub fn activate(self,id:&str)->Result<ActiveFont>{
        if self.selected.as_deref()!=Some(id){return Err(CHANGED.into())}
        font_import::activate(&self.root,&self.viewer,id)
    }
    fn current(&self,store:&Store)->bool{
        let d=store.data();
        let p=d.active();
        store.root()==self.root&&p.slot==self.viewer.slot&&!p.needs_pin()
            &&p.settings.get(font_import::KEY)==self.viewer.settings.get(font_import::KEY)
            &&Key::Face.saved(d)==self.selected.as_deref()
    }
    pub fn prepare(self,path:&Path)->Result<Import>{
        let mut trial=self.viewer.clone();
        let mut batch=Batch::new(&self.root);
        let (font,bytes)=batch.add_preview(&mut trial,path)?;
        let index=trial.settings.remove(font_import::KEY).ok_or(CHANGED)?;
        Ok(Import{library:self,batch:Some(batch),font,bytes,index,published:false})
    }
    pub fn remove(&self,store:&mut Store,id:&str)->Result<()>{
        if !self.current(store){return Err(CHANGED.into())}
        store.edit(|d|{
            font_import::remove(d.active_mut(),id)?;
            if Key::Face.saved(d)==Some(id){Key::Face.set(d,None)?}
            Ok(())
        })
    }
}
pub struct Import{
    library:Library,
    batch:Option<Batch>,
    pub font:Font,
    bytes:Vec<u8>,
    index:String,
    published:bool,
}
impl Import {
    pub fn preview(&mut self)->Vec<u8>{std::mem::take(&mut self.bytes)}
    pub fn save(&mut self,store:&mut Store)->Result<()>{
        if !self.library.current(store){return Err(CHANGED.into())}
        let batch=self.batch.as_mut().ok_or(CHANGED)?;
        if !self.published{
            batch.publish()?;
            self.published=true;
        }
        // If the state file is locked, retain the exact reviewed file until
        // Retry or Cancel. Cancelling drops the uncommitted reservation.
        store.edit(|d|{
            d.active_mut().settings.insert(font_import::KEY.into(),self.index.clone());
            Key::Face.set(d,Some(&self.font.id))
        })?;
        if let Some(b)=self.batch.take(){b.finish()}
        Ok(())
    }
}
pub fn label(p:&Profile,id:&str)->String{
    if !font_import::is_custom(id){return Key::Face.display(id)}
    font_import::list(p).ok().and_then(|fonts|fonts.into_iter().find(|f|f.id==id))
        .map(|f|if f.name.chars().count()>16{f.family}else{f.name}).unwrap_or_else(||"Missing font".into())
}
