//! Keep the private file alive through retries and asynchronous mpv retirement.
use super::*;
use kinno_windows::{caption_fonts::Library,font_import::{ActiveFont,is_custom},tasks::{Pool,Ticket}};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct CaptionFace {
    work:Option<Ticket<ActiveFont>>,
    pub(super) loaded:Option<Arc<ActiveFont>>,
    pub(super) missing:bool,
}
impl CaptionFace{
    pub fn ready(&mut self,store:&Store,ctx:&Context,pool:&Pool)->bool{
        let id=Pref::Face.value(store.data());
        if !is_custom(id)||self.loaded.is_some()||self.missing{return true}
        if self.work.is_none(){
            let viewer=Library::snapshot(store);
            let id=id.to_owned();
            self.work=Some(pool.submit(ctx,move|_,_|viewer?.activate(&id)));
        }
        let Some(done)=Ticket::take(&mut self.work)else{return false};
        match done{Ok(font)=>self.loaded=Some(Arc::new(font)),Err(_)=>self.missing=true}
        true
    }
}
