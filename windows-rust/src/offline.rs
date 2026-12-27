use crate::{nav::{Act,Page},widgets::*};
use eframe::egui::*;
use kinno_windows::{downloads::{Item,State,Transfers},focus,model::Data,theme::*};
#[derive(Default)]
pub struct Offline{pub jobs:Transfers,confirm:Option<(String,usize)>}
pub(crate) fn amount(n:u64)->String{
    if n>=1_000_000_000{format!("{:.1} GB",n as f64/1_000_000_000.)}
    else if n>=1_000_000{format!("{:.1} MB",n as f64/1_000_000.)}
    else{format!("{} KB",n.div_ceil(1000))}
}
impl Offline{
    pub fn back(&mut self)->bool{
        if let Some((_,n))=self.confirm.take(){focus::request(format!("discard-{n}"));true}else{false}
    }
    pub fn show(&mut self,ui:&mut Ui,d:&Data)->Act{
        let b=Bounds::get(ui);
        let p=d.active();
        if head(ui,"Downloads",Some(&p.name)){return Act::Back}
        let w=(b.inner()+8.).min(960.);
        let mut act=Act::Idle;
        vertical(ui,"transfers",rect((b.w-w)*0.5,83.,w,b.h-91.),|ui|{
            if let Some((id,_))=&self.confirm&&let Some(item)=p.downloads.iter().find(|i|&i.id==id){
                caption(ui,kinno_windows::device_text!("Remove from this ", "?"));
                note(ui,&format!("{}    {}",item.title,item.caption),FG);
                note(ui,"The video and any unfinished transfer will be deleted. Your watch progress and Library stay here.",DIM);
                let r=slot(ui,54.);
                if text_button(ui,"keep-download",rect(r.left(),r.top(),132.,46.),"Keep",Tone::Neutral){act=Act::Back}
                if text_button(ui,"remove-download",rect(r.left()+142.,r.top(),140.,46.),"Remove",Tone::Danger){
                    act=Act::Transfer(id.clone(),State::Removing);self.confirm=None;focus::request("back")
                }
                return
            }
            if p.downloads.is_empty(){
                caption(ui,"Watch offline");
                note(ui,"Choose the download arrow beside a direct video file in Sources. Downloads stay with this profile.",DIM);
                let r=slot(ui,54.);
                if click(ui,"find-download",rect(r.left(),r.top(),177.,46.),"Find a title",Icon::Search,true,Tone::Primary){act=Act::Go(Page::Search)}
            }
            for (n,item) in p.downloads.iter().enumerate(){
                if let Some(change)=self.item(ui,d,n,item){act=change}
            }
        });
        act
    }
    fn item(&mut self,ui:&mut Ui,d:&Data,n:usize,item:&Item)->Option<Act>{
        use State::*;
        let mut action=None;
        let (bytes,total)=self.jobs.progress(d.active_slot,item);
        let wide=ui.available_width()>=708.;
        let r=slot(ui,if wide{122.}else{170.});
        let x=r.left();let y=r.top()+6.;let width=r.width()-if wide{260.}else{0.};
        let p=ui.painter();
        line(p,rect(x,y,width,27.),&item.title,bold(19.),FG);
        let summary=match item.state{
            Ready=>format!("Ready    ·    {}",amount(bytes)),
            Queued if total!=0=>format!("{:.0}%    ·    {} of {}",bytes as f64*100./total as f64,amount(bytes),amount(total)),
            Queued if bytes==0=>"Connecting…".into(),
            Queued=>format!("Downloading    ·    {}",amount(bytes)),
            Paused=>format!("Paused    ·    {}",amount(bytes)),
            Failed=>"Download stopped".into(),
            Removing=>"Removing…".into(),
            RemoveFailed=>"Couldn't remove the file".into(),
        };
        line(p,rect(x,y+29.,width,22.),&item.caption,body(15.),DIM);
        line(p,rect(x,y+54.,width,21.),&summary,medium(14.),if matches!(item.state,Ready|Queued){ACCENT}else{DIM});
        if matches!(item.state,Queued|Paused){
            p.rect_filled(rect(x,y+82.,width,4.),2,LINE);
            if total>0{p.rect_filled(rect(x,y+82.,width*(bytes as f32/total as f32).min(1.),4.),2,ACCENT);}
        }
        if item.state!=Removing{
            let a=if wide{r.right()-240.}else{x};let top=if wide{y+16.}else{y+94.};
            let name=format!("transfer-{n}");
            let primary=rect(a,top,128.,45.);
            let allow_remove=item.state==RemoveFailed;
            if item.state==Ready{
                if click(ui,&name,primary,"Play",Icon::Play,true,Tone::Primary){
                    if let Some(index)=crate::browse::find(d,&item.key).and_then(|t|t.episodes.iter().position(|e|e.id==item.episode)){
                        action=Some(Act::Offline(item.key.clone(),index))
                    }else{action=Some(Act::Go(Page::Detail(item.key.clone())))}
                }
            }else if !allow_remove{
                let (s,icon,state)=match item.state{Queued=>("Pause",Icon::Pause,Paused),Paused=>("Resume",Icon::Play,Queued),_=>("Retry",Icon::Retry,Queued)};
                if click(ui,&name,primary,s,icon,true,Tone::Neutral){action=Some(Act::Transfer(item.id.clone(),state))}
            }
            let left=if allow_remove{a}else{a+134.};
            if text_button(ui,&format!("discard-{n}"),rect(left,top,104.,45.),"Remove",Tone::Quiet){
                self.confirm=Some((item.id.clone(),n));focus::request("keep-download")
            }
        }
        if !item.error.is_empty(){note(ui,&item.error,DIM)}
        let rule=slot(ui,10.);
        ui.painter().hline(rule.x_range(),rule.top(),Stroke::new(1.,LINE));
        action
    }
}
