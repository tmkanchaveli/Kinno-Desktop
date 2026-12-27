//! Explicit device permission. A migrated preference is a reminder until
//! someone using this PC decides to share activity with the local Discord app.
use crate::{browse,nav::{Act,Page},player::Player,widgets::*};
use eframe::egui::*;
use kinno_windows::{focus,integrations::discord::{Presence,Snapshot,Status,valid_id},
    model::Data,net,prefs::Key as Pref,storage::Store,theme::*};
use std::{path::Path,time::{Duration,Instant}};

// Public application identity from the desktop build. Never an account credential.
const APPLICATION:&str="1538974392376369212";

pub struct Activity{
    worker:Presence,
    application:String,
    last:Option<(u8,Instant)>,
    stop_error:Option<String>,
}
impl Activity{
    pub fn new(review:Option<&Path>)->Self{
        let read=|name:&str|review.and_then(|p|std::fs::read_to_string(p.join(name)).ok())
            .map(|s|s.trim().to_owned());
        let suffix=read("discord.pipe");
        let application=if net::isolated(){read("discord.review-id").filter(|v|valid_id(v)).unwrap_or_default()}
            else{option_env!("NUVIO_DISCORD_CLIENT_ID").map(str::trim).filter(|v|valid_id(v)).unwrap_or(APPLICATION).to_owned()};
        Self{worker:Presence::new(suffix.as_deref()),application,last:None,stop_error:None}
    }
    pub fn clear(&mut self){
        if self.last.take().is_some(){self.worker.clear()}
    }
    pub fn shutdown(&mut self){self.worker.shutdown()}
    pub fn tick(&mut self,ctx:&Context,d:&Data,page:&Page,player:Option<&Player>,failed_stop:Option<&str>){
        let viewer=d.active();
        // Revocation is immediate for every viewer. Keep it in effect across
        // navigation even when the saved device preference cannot be changed.
        let on=Pref::Activity.on(d);
        if !on{self.stop_error=None}
        else if let Some(err)=failed_stop&&self.stop_error.is_none(){self.stop_error=Some(err.to_owned())}
        if !on||self.stop_error.is_some()||viewer.needs_pin()||matches!(page,Page::Profiles|Page::Import){
            self.clear();return
        }
        // Position updates are coalesced on the worker as well. Limit formatting
        // and artwork inspection in the render path while a video is playing.
        if let Some((slot,time))=self.last{
            if slot!=viewer.slot{self.clear()}
            else if player.is_some()&&time.elapsed()<Duration::from_millis(350){
                ctx.request_repaint_after(Duration::from_millis(350).saturating_sub(time.elapsed()));return
            }
        }
        let snapshot=if let Some(p)=player{p.activity()}
            else{match page{
                Page::Activity=>Snapshot::browsing("settings"),
                Page::Detail(key)=>browse::find(d,key).map_or_else(Snapshot::idle,Snapshot::details),
                _=>Snapshot::browsing(page.label())
            }};
        self.last=Some((viewer.slot,Instant::now()));
        let _=self.worker.publish(&self.application,viewer.slot,snapshot);
        if matches!(page,Page::Activity){
            ctx.request_repaint_after(Duration::from_millis(if self.worker.status()==Status::Active{2000}else{550}));
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store)->Act{
        let b=Bounds::get(ui);let width=b.inner().min(656.);let x=(b.w-width)*0.5;
        if click(ui,"back",rect(x,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return Act::Back}
        let title=rect(x+56.,13.,width-56.,52.);
        line(ui.painter(),title,"Discord activity",bold(if b.w<520.{25.}else{31.}),FG);
        describe(ui,title,"Discord activity",true);
        let on=Pref::Activity.on(store.data());
        let previous=store.data().legacy.get("nuvio_discord_rich_presence").and_then(|v|v.get("enabled")).is_some_and(|v|v=="true");
        let retry=on&&self.stop_error.is_some();
        let state=if on&&!retry{self.worker.status()}else{Status::Off};
        let (status,detail)=match state{
            Status::Off if retry=>("Sharing stopped","Retry to keep sharing off when Kinno restarts."),
            Status::Active=>(kinno_windows::device_text!("Sharing on this "),"Discord accepted your latest activity."),
            Status::Connecting=>("Connecting…","Waiting for the Discord desktop app."),
            Status::Retrying=>("Waiting for Discord",kinno_windows::device_text!("Open Discord on this ", ". Kinno will try again automatically.")),
            Status::Unavailable=>("Unavailable","Kinno couldn’t connect. Check Discord and try again."),
            Status::Off if on=>("Starting…","Looking for the Discord desktop app."),
            Status::Off=>("Sharing is off","Kinno is keeping your activity private."),
        };
        let mut act=Act::Idle;
        vertical(ui,"discord-activity",rect(x-4.,78.,width+12.,b.h-84.),|ui|{
            let header=slot(ui,54.);
            let ink=if state==Status::Active{ACCENT}else{DIM};
            let p=ui.painter();
            p.rect_filled(rect(header.left(),header.top()+4.,44.,44.),12,PANEL);
            icon(p,pos2(header.left()+22.,header.top()+26.),24.,ink,Icon::Pulse);
            line(p,rect(header.left()+58.,header.top(),header.width()-60.,52.),status,bold(21.),FG);
            describe(ui,header,status,true);
            note(ui,detail,DIM);
            if let Some(err)=&self.stop_error{note(ui,err,ERROR)}
            if previous&&!on&&Pref::Activity.saved(store.data()).is_none(){
                note(ui,"This was on in your previous app. You can turn it on here when you’re ready.",ACCENT)
            }
            let r=slot(ui,69.);
            if on{
                let (label,tone)=if retry{("Retry save",Tone::Primary)}else{("Stop sharing",Tone::Danger)};
                if text_button(ui,"activity-stop",rect(r.left(),r.top()+7.,174.,46.),label,tone){
                    match store.edit(|d|Pref::Activity.set(d,Some("false"))){
                        Ok(())=>{self.clear();self.stop_error=None;focus::request("activity-settings")}
                        Err(e)=>self.stop_error=Some(e)
                    }
                }
            }else if click(ui,"activity-settings",rect(r.left(),r.top()+7.,215.,46.),"Sharing settings",Icon::Sliders,true,Tone::Primary){act=Act::TitleSettings}
            let r=slot(ui,60.);
            ui.painter().hline(r.x_range(),r.top(),Stroke::new(1.,LINE));
            let label="What people can see";
            line(ui.painter(),r,label,bold(20.),FG);describe(ui,r,label,true);
            note(ui,"When enabled, Kinno shares the section you’re browsing and public titles you open or play. Discord may show the episode, artwork, pause state and time left.",FG);
            note(ui,kinno_windows::device_text!("This applies to every profile on this ", ". Sharing stops at the profile picker. Search terms, local filenames, private server titles and profile names stay private."),DIM);
        });act
    }
}
