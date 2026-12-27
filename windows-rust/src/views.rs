use eframe::egui::*;
use kinno_windows::{model::*,theme::*};
use crate::{widgets::*,nav::{Act,Page}};

mod about;
#[derive(Default)]
pub struct Forms{pub(crate) about:about::About,pub copying:Option<crate::import_copy::CopyJob>,pub copy:String}
impl Forms{
    pub fn back_about(&mut self)->bool{self.about.back()}
    pub fn show(&mut self,ui:&mut Ui,d:&Data,page:&Page)->Act{
        let b=Bounds::get(ui);
        let title=match page{
            Page::Import=>"Import settings",Page::ClearHistory=>"Clear search history",
            Page::Addons=>"Add-ons",
            _=>"Kinno",
        };
        if head(ui,title,None){return Act::Back}
        let mut result=Act::Idle;let p=d.active();
        let area=rect(b.side-4.,83.,b.inner().min(780.)+8.,b.h-89.);
        vertical(ui,"form",area,|ui|match page{
            Page::Import=>{
                if self.copying.is_some(){
                    caption(ui,"Checking your copy…");
                    note(ui,"Verifying profiles, preferences and offline media. The live profile stays unchanged until the checks finish.",DIM);
                    let r=slot(ui,56.);
                    if text_button(ui,"cancel-import",rect(r.left(),r.top(),128.,46.),"Cancel",Tone::Neutral){result=Act::Back}
                    return
                }
                caption(ui,if cfg!(windows) { "From a copy of the previous Windows data" } else { "From a copy of desktop preferences" });
                note(ui,if cfg!(windows) { "Choose a separate folder of copied preferences from this Windows account. Include the downloads folder for offline videos. Start with a fresh preview folder. You can bring the same copy back later to fill in missing videos." } else { "Choose a separate copy of unencrypted desktop preferences. Include the downloads folder to recover offline videos. Windows account encryption cannot be opened on a Mac." },DIM);
                let r=slot(ui,60.);
                edit_line(ui,"copy",r.shrink2(vec2(0.,6.)),&mut self.copy,"Full path to the copied folder",false,false);
                let r=slot(ui,64.);
                if click(ui,"read-copy",rect(r.left(),r.top()+7.,154.,48.),"Import copy",Icon::Folder,true,Tone::Primary){result=Act::Import}
            }
            Page::ClearHistory=>{
                note(ui,&format!("Remove {} recent searches from {}? Searches in other profiles stay in place.",p.history.len(),p.name),FG);
                let r=slot(ui,62.);
                if text_button(ui,"confirm",rect(r.left(),r.top()+6.,127.,48.),"Clear history",Tone::Danger){result=Act::Clear}
                if text_button(ui,"cancel",rect(r.left()+139.,r.top()+6.,105.,48.),"Cancel",Tone::Neutral){result=Act::Back}
            }
            _=>{}
        });
        result
    }
}
