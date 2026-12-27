use super::*;
pub(super) fn language_name(code:&str)->String{
    let short=mpv::language(code);
    kinno_windows::labels::LANGUAGES.iter().find(|(v,_)|*v==short).map(|(_,name)|name.to_string()).unwrap_or_else(||code.to_owned())
}
pub(super) fn counter(ui:&mut Ui,id:&str,title:&str,value:&str)->i32{
    let r=slot(ui,56.);let y=r.center().y;let x=r.right()-162.;
    line(ui.painter(),rect(r.left()+6.,r.top(),x-r.left()-9.,r.height()),title,medium(15.),FG);
    ui.painter().text(pos2(x+81.,y),Align2::CENTER_CENTER,value,medium(14.),FG);
    if click(ui,&format!("less-{id}"),rect(x,y-22.,44.,44.),&format!("Decrease {title}"),Icon::Minus,false,Tone::Neutral){-1}
    else if click(ui,&format!("more-{id}"),rect(r.right()-44.,y-22.,44.,44.),&format!("Increase {title}"),Icon::Plus,false,Tone::Neutral){1}else{0}
}
impl Player{
    pub(super)fn menu_bounds(&self,menu:Menu,b:Bounds)->Rect{
        if menu==Menu::Party{
            if b.w>=800.{
                let w=(b.w*0.32).clamp(335.,436.);
                return rect(b.w-w-10.,10.,w,b.h-20.)
            }
            let min_height=(b.h*0.48).max(224.).min(b.h-28.);
            let h=(b.h-b.w*0.5625-20.).clamp(min_height,452.0_f32.max(min_height));
            return rect(10.,10.,b.w-20.,h)
        }
        if matches!(menu,Menu::Captions|Menu::Timing|Menu::Style){
            return self.caption_bounds(menu,b)
        }
        let w=359.0_f32.min(b.w-24.);
        let target=if menu==Menu::Share{self.share_height()}else if menu==Menu::Chapters{
            let count=self.chapters.marks().len();
            70.+61.*count.clamp(1,if b.w<800.{5}else{7})as f32
        }else if menu==Menu::Audio&&self.transport.has_audio()&&b.w>=800.{
            (b.h-305.).clamp(340.,470.)
        }else if menu==Menu::Audio&&b.w>=800.{
            (b.h-360.).clamp(327.,424.)
        }else{327.};
        let top=b.w<800.||b.h<target+310.;
        let h=if top{target.min((b.h*0.71-14.).max(130.))}else{target};
        let y=if top{14.}else{b.h-h-78.};
        rect(b.w-w-14.,y,w,h)
    }
    pub(super)fn menu_panel(&mut self,ui:&mut Ui,b:Bounds,store:&mut Store){
        let Some(menu)=self.menu else{return};
        let r=self.menu_bounds(menu,b);
        let (x,y,w,h)=(r.left(),r.top(),r.width(),r.height());
        if menu!=Menu::Party&&ui.input(|i|i.pointer.any_pressed()&&i.pointer.interact_pos().is_some_and(|pt|!r.contains(pt))){self.dismiss();return}
        let p=ui.painter();p.rect_filled(r,12,Color32::from_gray(25));p.rect_stroke(r,12,Stroke::new(1.,LINE),StrokeKind::Inside);
        if menu==Menu::Party{self.party_ui(ui,r,store.data());return}
        let symbol=match menu{Menu::Audio=>Icon::Audio,Menu::Captions=>Icon::Cc,Menu::Style=>Icon::Sliders,Menu::Timing=>Icon::Clock,Menu::Sources=>Icon::Sources,Menu::More=>Icon::More,Menu::Speed|Menu::Share=>Icon::Clock,Menu::Chapters|Menu::Episodes=>Icon::Film,Menu::Party=>Icon::Party};
        icon(p,pos2(x+29.,y+30.),18.,FG,symbol);
        let header=rect(x+51.,y+8.,w-116.,44.);
        describe(ui,header,menu.title(),true);
        line(p,header,menu.title(),medium(18.),FG);
        if matches!(menu,Menu::Captions|Menu::Audio){
            if menu==Menu::Captions&&!self.transport.burned()&&self.tracks.saved(false)
                &&click(ui,"caption-default",rect(r.right()-99.,y+8.,44.,44.),"Use profile settings",Icon::Retry,false,Tone::Quiet){
                self.track_defaults(store.data(),false);
                self.dismiss();return
            }
            let scope=if self.transport.adaptive().is_some(){"This stream"}else if !self.tracks.enabled()||menu==Menu::Captions&&self.online.selected.as_ref().is_some_and(|t|t.local){"This video"}else if self.title.kind=="series"||self.title.episodes.len()>1{"This series"}else{"This title"};
            let a=rect(x+150.,y+8.,w-if menu==Menu::Captions&&self.tracks.saved(false){252.}else{208.},44.);
            if a.width()>56.{
                describe(ui,a,&format!("Track choice for {}",scope.to_ascii_lowercase()),false);
                line(p,a,scope,medium(14.),DIM)
            }
        }
        let subpage=matches!(menu,Menu::Style|Menu::Timing);
        if click(ui,"close-menu",rect(r.right()-52.,y+8.,44.,44.),if subpage{"Back to captions"}else{"Close"},if subpage{Icon::Back}else{Icon::Close},false,Tone::Neutral){self.dismiss();return}
        let content=rect(x+8.,y+59.,w-16.,h-70.);
        if menu==Menu::Timing{self.timing_menu(ui,content,store.data());return}
        if menu==Menu::Captions&&!self.transport.burned(){self.caption_picker(ui,content,store.data());return}
        vertical(ui,&format!("player-{}",menu.id()),content,|ui|match menu{
            Menu::Audio|Menu::Captions=>self.track_menu(ui,menu==Menu::Audio,store.data()),
            Menu::Chapters=>self.chapter_menu(ui),
            Menu::Share=>self.share_times(ui,store.data()),
            Menu::Episodes=>{
                for (i,ep) in self.title.episodes.iter().enumerate(){
                    let r=slot(ui,61.);
                    if row(ui,&format!("pick-episode-{i}"),r,&ep.label(),if ep.unavailable{"Upcoming"}else{""},None,Some(self.ep==i)).clicked()&&!ep.unavailable&&self.ep!=i{
                        self.request_episode=Some((i,false))
                    }
                }
            }
            Menu::Sources=>{
                let mut chosen=None;
                for (i,src) in self.sources.iter().enumerate(){
                    let r=slot(ui,68.);
                    if row(ui,&format!("source-{i}"),r,&src.name,&src.detail,None,Some(i==self.index)).clicked(){chosen=Some(i)}
                }
                if let Some(i)=chosen{if i!=self.index{self.select(i)}else{self.dismiss()}}
            }
            Menu::Style=>self.caption_style(ui,store.data()),
            Menu::More=>{
                self.server_detail(ui);
                self.share_entry(ui,store.data());
                if self.guide.available(){
                    let r=slot(ui,63.);
                    if row(ui,"content-guide",r,"Content guide","Show warnings again",Some(Icon::Info),None).clicked(){
                        self.guide.repeat();self.dismiss()
                    }
                }
                if self.chapters.visible(){
                    let r=slot(ui,61.);
                    let detail=format!("{} chapters    ·    D",self.snap.chapters.len());
                    if row(ui,"chapters",r,"Chapters",&detail,Some(Icon::Film),None).clicked(){self.open_chapters(true)}
                }
                if self.title.episodes.len()>1{
                    let r=slot(ui,54.);
                    if row(ui,"episodes",r,"Episodes","",Some(Icon::Grid),None).clicked(){self.open_menu(Menu::Episodes)}
                }
                let r=slot(ui,54.);
                if row(ui,"speed",r,"Playback speed","",Some(Icon::Clock),None).clicked(){self.open_menu(Menu::Speed)}
                let r=slot(ui,54.);
                if row(ui,"pip",r,"Picture in picture","",Some(Icon::Pip),None).clicked(){self.toggle_pip(ui.ctx())}
                let r=slot(ui,54.);
                if row(ui,"rewind",r,"Back 10 seconds","",Some(Icon::Rewind),None).clicked(){self.step(-10.,true)}
                let r=slot(ui,54.);
                if row(ui,"forward",r,"Forward 10 seconds","",Some(Icon::Forward),None).clicked(){self.step(10.,true)}
                if !self.is_trailer(){
                    let r=slot(ui,54.);
                    if row(ui,"party-entry",r,"Watch Party","",Some(Icon::Party),None).clicked(){self.open_menu(Menu::Party)}
                }
                note(ui,&format!("{} × {}    {}    {}    {} dropped frames",self.snap.video_size.0,self.snap.video_size.1,self.snap.codec,self.snap.decoder,self.snap.drops),DIM);
            }
            Menu::Speed=>{
                for (n,v) in [0.5,0.75,1.,1.25,1.5,1.75,2.,2.5,3.].into_iter().enumerate(){
                    let r=slot(ui,49.);
                    if row(ui,&format!("speed-{n}"),r,&format!("{v}×"),"",None,Some(v==self.intent.speed)).clicked(){
                        if self.party_blocked(){self.dismiss();return}self.intent.speed=v;self.party_publish();if let Some(s)=&self.session{s.property("speed",v)}self.dismiss()
                    }
                }
            }
            Menu::Party|Menu::Timing=>unreachable!()
        });
    }
    pub(super) fn track_menu(&mut self,ui:&mut Ui,audio:bool,d:&Data){
        let kind=if audio{"audio"}else{"sub"};
        let current=if audio{self.snap.audio}else{self.snap.sub};
        let preferred=!audio&&Pref::OnlyPreferred.available(d)&&Pref::OnlyPreferred.on(d);
        let filter=preferred&&!self.show_all_tracks;
        let mut picked=None;
        let remote_audio=audio&&self.transport.has_audio();
        
        if self.server_tracks(ui,audio,filter,d){return}
        let mut count=usize::from(remote_audio||!audio&&self.transport.adaptive().is_some_and(|p|!p.burn_in.is_empty()&&!filter));
        for track in self.snap.tracks.iter().filter(|t|!remote_audio&&t.kind==kind&&(audio||self.snap.provider_sub!=Some(t.id))){
            let code=mpv::language(&track.language);
            if filter&&current!=Some(track.id)&&![Pref::Subtitles,Pref::SubFallback].iter().any(|k|{
                let lang=k.value(d);!lang.is_empty()&&code==mpv::language(&if lang=="device"{system_language()}else{lang.into()})
            }){continue}
            let label=language_name(&track.language);
            let title=if label.is_empty(){if track.label.is_empty(){format!("Track {}",track.id)}else{track.label.clone()}}else{label};
            let detail=if audio&&track.external&&self.is_trailer(){"Trailer audio"}else if track.external&&self.transport.info.is_some()&&!track.label.is_empty()&&track.label!=title{&track.label}else if track.external{"External file"}else if track.forced{"Forced"}else if track.label!=title{&track.label}else{""};
            let r=slot(ui,if detail.is_empty(){47.}else{64.});
            if row(ui,&format!("{kind}-{}",track.id),r,&title,detail,None,Some(current==Some(track.id))).clicked(){
                picked=Some((Some(track.id),track.language.clone()));
            }
            count+=1
        }
        if count==0&&(audio||!self.online.selected.as_ref().is_some_and(|v|v.local)){note(ui,if filter{"No preferred tracks found."}else if audio{"No tracks available in this source."}else{"This video has no embedded subtitles."},DIM)}
        if preferred{
            let r=slot(ui,50.);
            if text_button(ui,"show-other-tracks",r,if filter{"Show all languages"}else{"Show preferred only"},Tone::Neutral){
                self.show_all_tracks=filter;
                focus::request("sub-off")
            }
        }
        if let Some((id,lang))=picked{
            if audio{if let Some(s)=&self.session{s.property("aid",id.map(|n|n.to_string()).unwrap_or_else(||"no".into()))}}else{self.select_subtitle(id)}
            let track=self.snap.tracks.iter().find(|t|t.kind==kind&&Some(t.id)==id).cloned();
            if !audio&&track.as_ref().is_some_and(|t|t.external){self.tracks.clear(false)}else{self.tracks.pick(audio,track.as_ref());}
            if audio{self.intent.audio=Some(lang);self.intent.audio_track=track}else{
                if id.is_none(){
                    self.last_sub=current.or(self.last_sub);self.online.suspend()
                }else{self.online.cancel();self.last_sub=id}
                self.intent.sub=Some(lang);self.intent.sub_track=track;
            }
            self.dismiss();return
        }
        ui.add_space(5.);
        if audio&&!remote_audio&&self.tracks.saved(true){
            let r=slot(ui,51.);
            if click(ui,"audio-default",r,"Use profile settings",Icon::Retry,true,Tone::Neutral){
                self.track_defaults(d,audio);
                self.dismiss();
                return
            }
        }
        if audio{
            let step=counter(ui,"volume","Volume",&format!("{}%",self.intent.volume));
            if step!=0{self.volume(step as f64*5.)}
            let output=self.snap.output.clone();
            let step=counter(ui,"audio-delay",if output.is_some(){"Output delay"}else{"Delay"},&format!("{:+.1} s",self.intent.audio_delay));
            if step!=0{
                self.intent.audio_delay=(self.intent.audio_delay+0.1*step as f64).clamp(-60.,60.);
                if let Some(id)=output.as_deref(){self.tracks.timing(Some(id),self.intent.audio_delay)}
                if let Some(s)=&self.session{s.property("audio-delay",self.intent.audio_delay)}
            }
            if self.intent.audio_delay.abs()>=0.0005{
                let r=slot(ui,50.);
                if click(ui,"reset-audio-delay",r,"Reset audio delay",Icon::Retry,true,Tone::Quiet){
                    self.intent.audio_delay=0.;
                    if let Some(id)=output.as_deref(){self.tracks.timing(Some(id),0.)}
                    if let Some(s)=&self.session{s.property("audio-delay",0)}
                }
            }
            let r=slot(ui,49.);
            if click(ui,"mute",r,if self.intent.muted{"Unmute"}else{"Mute"},if self.intent.muted{Icon::Muted}else{Icon::Volume},true,Tone::Neutral){self.mute()}
            note(ui,if output.is_some(){"Delay is saved for this sound output."}else{"Delay lasts until you leave."},DIM);
        }else{
            if self.online.selected.as_ref().is_some_and(|t|t.local){
                let r=slot(ui,58.);
                if row(ui,"file-caption",r,"Subtitle file","This video",None,Some(self.has_text())).clicked(){self.restore_provider();self.dismiss();return}
            }
        }
    }
}

impl Player{
    pub(super) fn track_defaults(&mut self,d:&Data,audio:bool){
        self.tracks.clear(audio);
        let language=|k:Pref|match k.value(d){
            "device"=>system_language(),
            "original" if !self.title.original_language.is_empty()=>self.title.original_language.clone(),
            code=>code.into()
        };
        if audio{
            self.intent.audio=None;self.intent.audio_track=None;
            let selected=mpv::preferred(&self.snap.tracks,"audio",&language(Pref::Audio),&language(Pref::AudioFallback),false)
                .or(self.snap.file_audio).or_else(||self.snap.tracks.iter().find(|t|t.kind=="audio").map(|t|t.id));
            if let Some(s)=&self.session&&let Some(id)=selected{s.property("aid",id)}
        }else{
            self.intent.sub=None;self.intent.sub_track=None;
            self.online.reset_choice();
            self.last_sub=None;
            let native=self.snap.tracks.iter().filter(|t|Some(t.id)!=self.snap.provider_sub).cloned().collect::<Vec<_>>();
            let id=mpv::preferred(&native,"sub",&language(Pref::Subtitles),&language(Pref::SubFallback),Pref::Forced.on(d));
            self.select_subtitle(id)
        }
    }
}
