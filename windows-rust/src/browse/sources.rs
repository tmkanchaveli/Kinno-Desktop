use super::*;
use kinno_windows::{downloads,selection};

pub(crate) fn source_surface(ui:&mut Ui,art:&mut Art,d:&Data,t:&Title,ep:&Episode)->(f32,f32,f32){
        let b=Bounds::get(ui);
        let w=if b.w<815.{b.w}else{(b.w*0.45).clamp(450.,640.)};
        let x=b.w-w;
        let pad=if w<445.{14.}else{25.};
        let p=ui.painter().clone();
        let pro=d.active();
        let progress=t.episode_progress(pro,ep);
        let at=progress.map_or(0.,Progress::resume);
        let artwork=if t.art.is_empty(){&t.poster}else{&t.art};
        let cinema=Key::SourceBackdrop.value(d)=="cinematic"&&!artwork.is_empty();
        if cinema{
            let screen=rect(0.,0.,b.w,b.h);
            art.paint(&p,screen,artwork,&t.name,0);
            fade(&p,screen,Color32::from_black_alpha(42),BG,true);
            fade(&p,screen,CLEAR,Color32::from_black_alpha(98),false);
        }
        if x>0.{
            let bg=rect(0.,0.,x,b.h);
            if !cinema{
                art.paint(&p,bg,artwork,&t.name,0);
                fade(&p,bg,Color32::from_black_alpha(22),BG,true);
            }
            let width=x-b.side*2.;
            let h=if b.h>=440.{78.}else{44.};
            let mut layout=egui::text::LayoutJob::simple(t.name.clone(),bold(if width>510.{42.}else{31.}),FG,width);
            layout.wrap.max_rows=2;
            let title=p.layout_job(layout);
            let top=b.h-h-44.-title.size().y;
            let label=Rect::from_min_size(pos2(b.side,top),title.size());
            describe(ui,label,&t.name,true);
            p.galley(label.min,title,FG);
            line(&p,rect(b.side,b.h-h-30.,width,32.),&subtitle(t),medium(16.),DIM);
            if let Some(progress)=progress&&at>0.{
                progress_bar(&p,rect(b.side-14.,b.h-h+19.,width.min(394.)+28.,18.),progress);
            }
        }
        p.rect_filled(rect(x,0.,w,b.h),0,if cinema{Color32::from_rgba_unmultiplied(9,13,18,186)}else{SIDE});
        p.vline(x,0.0..=b.h,Stroke::new(1.,HAIRLINE));
        (x,w,pad)
}

impl Browse{
    pub fn beginning(&mut self,key:&str,i:usize){
        self.source_key=Some((key.into(),i));
        self.restart=true;
    }
    pub fn reset_picker(&mut self){
        self.release_filter.clear();
        self.finding_release=false;
        self.waiting_libraries=false;
        self.restart=false;
        self.had_auto=false;
        self.source_order.clear();
        self.source_key=None;
    }
    pub fn source_target(&self,id:&str)->String{
        self.source_order.get(id).map_or_else(||"source-0".into(),|rank|format!("source-{rank}"))
    }
    pub fn source_anchor(&self,s:&Source)->Option<String>{self.source_order.get(&selection::identity(s)).map(|rank|format!("source-{rank}"))}
    pub fn sources(&mut self,ui:&mut Ui,art:&mut Art,brand:&Brand,d:&Data,key:&str,i:usize,status:&Status,resolve:&crate::cloud::Resolve)->Act{
        let b=Bounds::get(ui);
        let Some(t)=find(d,key)else{return missing(ui)};
        let Some(ep)=t.episodes.get(i)else{return missing(ui)};
        let (x,w,pad)=source_surface(ui,art,d,t,ep);
        let p=ui.painter().clone();
        let mut action=Act::Idle;
        let pro=d.active();
        let progress=t.episode_progress(pro,ep);
        let at=progress.map_or(0.,Progress::resume);
        let heading=rect(x+pad,16.,w-2.*pad-101.,46.);
        line(&p,heading,"Choose a source",bold(if w<444.{23.}else{27.}),FG);
        describe(ui,heading,"Choose a source",true);
        if click(ui,"back",rect(b.w-pad-44.,17.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){return Act::Back}
        if !self.source_key.as_ref().is_some_and(|(k,n)|k==key&&*n==i){
            self.reset_picker();
            self.source_key=Some((key.into(),i));
        }
        let choices=selection::choices(d,t,i);
        let open=self.finding_release;
        if !choices.is_empty()||open{
            let clicked=click(ui,"source-find",rect(b.w-pad-94.,17.,44.,44.),if open{"Clear filter"}else{"Find by quality, provider or language"},if open{Icon::Close}else{Icon::Search},false,if open{Tone::Selected}else{Tone::Neutral});
            let key=ui.input_mut(|i|i.consume_key(Modifiers::COMMAND,egui::Key::F));
            if key||clicked{
                self.finding_release=key||!open;
                if !self.finding_release{self.release_filter.clear()}
                focus::request(if self.finding_release{"source-search"}else{"source-find"});
            }
        }
        let desc=if ep.number==0&&ep.title.is_empty(){t.name.clone()}else{ep.label()};
        if at<=0.{self.restart=false}
        let label=rect(x+pad,68.,w-2.*pad,26.);
        describe(ui,label,&desc,false);
        line(&p,label,&desc,body(15.),DIM);
        let mut y=106.;
        let fixed_start=at>0.&&b.h>=455.;
        if fixed_start{
            start_position(ui,rect(x+pad,y,w-2.*pad,50.),at,&mut self.restart);
            y+=60.;
        }
        let mut enter=false;
        let mut reset=false;
        if self.finding_release{
            (reset,enter)=search(ui,"source-search",rect(x+pad,y,w-2.*pad,46.),&mut self.release_filter,"Quality, provider or language");
            y+=56.;
        }
        let query=self.release_filter.trim().to_lowercase();
        // Keep the list steady as slower providers finish. Automatic selection
        // still uses configured provider priority. A press targets a release
        // identity throughout the visit, including after a download.
        let mut selected=Vec::with_capacity(choices.len());
        for (n,s) in choices.iter().enumerate(){
            let id=selection::identity(s);
            let next=self.source_order.len();
            let rank=*self.source_order.entry(id).or_insert(next);
            let mut labels=self.badges.list(s).to_vec();
            if Key::BadgeSize.on(d)&&s.video_size>0{
                let size=crate::offline::amount(s.video_size);
                if !labels.iter().any(|l|l==&size){labels.push(size)}
            }
            if matches_release(s,&query)||!labels.is_empty()&&labels.join(" ").to_lowercase().contains(&query){selected.push((rank,n,s,labels))}
        }
        selected.sort_unstable_by_key(|v|v.0);
        self.had_auto|=status.automatic.is_some();
        if let Some(wait)=&status.automatic{
            let row=rect(x+pad,y,w-2.*pad,46.);
            let msg=rect(row.left(),y,row.width()-158.,46.);
            describe(ui,msg,wait,false);
            line(&p,msg,wait,medium(14.),FOCUS);
            if text_button(ui,"manual-pick",rect(row.right()-151.,y,151.,46.),"Choose myself",Tone::Neutral){action=Act::Manual}
            y+=54.;
        }else if !choices.is_empty(){
            let mut count=match (selected.len(),choices.len()){
                (1,1)=>"1 source".into(),
                (a,b) if a==b=>format!("{a} sources"),
                (a,b)=>format!("{a} of {b} sources"),
            };
            if status.busy{count.push_str("    ·    Looking for more…")}
            else if status.error.is_some(){count.push_str("    ·    Some providers unavailable")}
            let a=rect(x+pad,y,w-2.*pad,28.);
            line(&p,a,&count,medium(14.),DIM);
            describe(ui,a,&count,false);
            y+=if self.had_auto{54.}else{34.};
        }
        let name=format!("source-options-{}-{i}",token(t));
        vertical(ui,&name,rect(x+pad-4.,y,w-2.*pad+11.,b.h-y-6.),|ui|{
            if reset{ui.scroll_to_cursor(Some(Align::TOP))}
            if at>0.&&!fixed_start{
                let r=slot(ui,64.);
                start_position(ui,rect(r.left(),r.top()+3.,r.width(),50.),at,&mut self.restart);
            }
            if choices.is_empty()&&status.automatic.is_none(){
                if status.busy&&status.error.is_none(){
                    let r=slot(ui,((b.h-y)*0.60).clamp(122.,372.));
                    let c=r.center()+vec2(0.,39.);
                    brand.loading(ui.painter(),c,0.84);
                    describe(ui,r,"Finding sources…",false);
                    ui.painter().text(c,Align2::CENTER_CENTER,tr("Finding sources…"),medium(16.),FG);
                }else{status.set(&mut action,ui,"Finding sources…")}
            }
            if choices.is_empty()&&!status.busy{
                note(ui,if ep.number>0{"No sources for this episode. Check your providers or open a local copy."}else{"No sources for this title. Check your providers or open a local copy."},DIM);
                if focus::waiting_for("source-0"){focus::request("configure")}
                let r=slot(ui,57.);
                if click(ui,"configure",rect(r.left(),r.top(),166.,48.),"Add-ons",Icon::Plus,true,Tone::Primary){action=Act::Go(Page::Addons)}
                if click(ui,"configure-plugins",rect(r.left()+175.,r.top(),(r.width()-175.).min(155.),48.),"Plugins",Icon::Orbit,true,Tone::Neutral){action=Act::Go(Page::Plugins)}
            }else if !choices.is_empty()&&selected.is_empty(){
                note(ui,"No matching sources. Try a shorter search.",DIM);
                let r=slot(ui,60.);
                if text_button(ui,"clear-options",rect(r.left(),r.top(),166.,48.),"Show all sources",Tone::Neutral){
                    self.release_filter.clear();focus::request("source-search")
                }
            }
            if !status.busy{
                if resolve.checking(){
                    note(ui,"Checking availability…",FOCUS);
                }else{
                    if !resolve.status().is_empty(){note(ui,resolve.status(),DIM)}
                    if resolve.can_check(&choices){
                        let r=slot(ui,57.);
                        if click(ui,"source-check",rect(r.left(),r.top(),202.,46.),"Check availability",Icon::Bolt,true,Tone::Neutral){action=Act::Availability}
                    }
                }
            }
            let previous=progress.map(|v|v.source_identity.as_str()).filter(|s|!s.is_empty());
            let has_download=pro.downloads.iter().any(|j|j.matches(t,ep));
            let logos=if Key::BadgeLogo.on(d){
                d.addons().iter().filter(|a|a.enabled&&!a.logo.is_empty()).map(|a|(a.identity(),a.logo.as_str())).collect::<std::collections::BTreeMap<_,_>>()
            }else{Default::default()};
            let top=Key::BadgePosition.value(d)=="TOP";
            for (k,(rank,n,item,labels)) in selected.into_iter().enumerate(){
                let used=previous.is_some_and(|id|selection::identity(item)==id);
                let action_key=format!("source-{rank}");
                if enter&&k==0{focus::request(&action_key)}
                let can_save=!selection::unresolved(item)&&downloads::supported(item);
                let release=Release::new(item,&labels);
                let download_width=if can_save{57.}else{0.};
                let width=(ui.available_width()-8.-download_width-TEXT_LEFT-14.).max(1.);
                let layout=ReleaseLayout::new(ui.painter(),&release,width,top,used);
                let r=slot(ui,(layout.height+34.).max(82.)).shrink2(vec2(0.,4.));
                let mut area=r;
                area.max.x-=download_width;
                let logo=logos.get(&item.provider).filter(|_|ui.is_rect_visible(area)).and_then(|url|art.load(url));
                if source_button(ui,&action_key,area,item,&layout,logo).clicked()||enter&&k==0{action=Act::Start(key.into(),i,n)}
                if can_save{
                    let label=if has_download{"View downloads"}else{"Download video"};
                    let button=button(ui,&format!("download-{rank}"),rect(r.right()-48.,r.center().y-23.,46.,46.),label,Some(if has_download{Icon::Folder}else{Icon::Download}),false,Tone::Neutral);
                    name_field(&button,&format!("{label}, {}",layout.description));
                    if button.clicked(){action=if has_download{Act::Go(Page::Downloads)}else{Act::Queue(key.into(),i,n)}}
                }
            }
            if !choices.is_empty()&&!status.busy&&status.error.is_some(){status.set(&mut action,ui,"")}
            use crate::sourcing::LibrarySearch;
            if status.libraries!=LibrarySearch::Hidden&&status.automatic.is_none()&&(!status.busy||status.libraries==LibrarySearch::Running){
                let r=slot(ui,76.);
                let (title,detail)=match status.libraries{
                    LibrarySearch::Available=>("Search all selected libraries","Look for the same title under other names".into()),
                    LibrarySearch::Running=>("Searching your libraries…","Matching by title ID".into()),
                    LibrarySearch::Complete(n)=>("Search libraries again",match n{0=>"No matching editions found".into(),1=>"One matching edition".into(),n=>format!("{n} matching editions")}),
                    _=>("Retry library search","Some libraries did not respond".into()),
                };
                if status.libraries==LibrarySearch::Running{
                    describe(ui,r,title,false);
                    line(ui.painter(),r,title,medium(15.),DIM);
                    self.waiting_libraries=true;
                }else{
                    if self.waiting_libraries{focus::request("all-libraries");self.waiting_libraries=false;}
                    if row(ui,"all-libraries",r,title,&detail,Some(Icon::Search),None).clicked(){action=Act::ScanLibraries}
                }
            }
            ui.add_space(13.);
            let r=slot(ui,58.);
            if click(ui,"file",rect(r.left(),r.top(),168.,46.),"Open file",Icon::Folder,true,Tone::Neutral){action=Act::File}
        });
        action
    }
}

// Only normalize picker copy. Keep the original filename, provider fields
// and playback identity intact for search, retries and resume.
fn source_text(raw:&str)->String{
    let text=raw.chars().map(|c|match c as u32{
        0x1d400..=0x1d6a3=>{
            let index=(c as u32-0x1d400)%52;
            ((if index<26{b'A'}else{b'a'})+(index%26) as u8) as char
        }
        0x1d7ce..=0x1d7ff=>char::from_digit((c as u32-0x1d7ce)%10,10).unwrap(),
        0x1f1e6..=0x1f1ff=>char::from_u32('A' as u32+c as u32-0x1f1e6).unwrap(),
        0xff01..=0xff5e=>char::from_u32(c as u32-0xfee0).unwrap(),
        0xe000..=0xf8ff|0xf0000..=0x10ffff|0x1f000..=0x1faff|0x2600..=0x27bf
        |0xfe0f|0xfe0e|0x25a1|0x25a0|0xfffd|0x20e3=>' ',
        _=>match c{
            'ᴀ'=>'A','ʙ'=>'B','ᴄ'=>'C','ᴅ'=>'D','ᴇ'=>'E','ꜰ'=>'F','ɢ'=>'G','ʜ'=>'H','ɪ'=>'I',
            'ᴊ'=>'J','ᴋ'=>'K','ʟ'=>'L','ᴍ'=>'M','ɴ'=>'N','ᴏ'=>'O','ᴘ'=>'P','ꞯ'=>'Q','ʀ'=>'R',
            'ꜱ'=>'S','ᴛ'=>'T','ᴜ'=>'U','ᴠ'=>'V','ᴡ'=>'W','ʏ'=>'Y','ᴢ'=>'Z',_=>c,
        }
    }).collect::<String>();
    text.split('·').map(|v|v.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|v|!v.is_empty()).collect::<Vec<_>>().join(" · ")
}
fn matches_release(source:&Source,query:&str)->bool{
    if query.is_empty(){return true}
    let fields=format!("{} {} {}",source.name,source.detail,source.filename);
    let mut searchable=format!("{} {}",fields,source_text(&fields));
    if source.video_size>0{searchable.push_str(&format!(" {}",crate::offline::amount(source.video_size)))}
    let searchable=searchable.to_lowercase();
    query.split_whitespace().all(|word|searchable.contains(word))
}

#[derive(Clone,Copy,PartialEq,Debug)]
enum Badge{Quality,Range,Sound,Format,Custom}
impl Badge{
    // Providers already project release facts into dot-separated labels.
    // Match entire fields only: "7.1 GB" isn't a speaker configuration.
    fn fact(value:&str)->Option<Self>{
        Some(match value.to_ascii_lowercase().as_str(){
            "8k"|"4k"|"2160p"|"1440p"|"1080p"|"1080i"|"720p"|"576p"|"480p"|"uhd"|"fhd"|"hd"|"sd"=>Self::Quality,
            "dolby vision"|"dv"|"hdr"|"hdr10"|"hdr10+"|"hlg"|"sdr"=>Self::Range,
            "atmos"|"dolby atmos"|"dts:x"|"dts-hd ma"|"truehd"|"dolby digital+"|"dolby digital"|
            "dts"|"aac"|"flac"|"opus"|"7.1.4"|"7.1"|"5.1"|"2.0"|"multi-audio"=>Self::Sound,
            "remux"|"blu-ray"|"web-dl"|"webrip"|"hevc"|"h.264"|"av1"|"vp9"|"imax"|"imax enhanced"|
            "open matte"|"director’s cut"|"extended"|"theatrical"|"final cut"|"collector’s edition"|
            "english"|"french"|"spanish"|"german"|"italian"|"portuguese"|"russian"|"japanese"|"korean"|
            "chinese"|"hindi"|"arabic"|"turkish"|"ukrainian"|"polish"|"dutch"|"georgian"=>Self::Format,
            _=>return None,
        })
    }
    fn colors(self)->(Color32,Color32){
        if focus::contrast(){return (Color32::BLACK,Color32::WHITE)}
        let rgb=Color32::from_rgb;
        match self{
            Self::Quality=>(rgb(248,198,112),rgb(39,27,13)),
            Self::Range=>(rgb(52,45,76),rgb(220,202,255)),
            Self::Sound=>(rgb(25,57,59),rgb(146,228,216)),
            Self::Format=>(rgb(44,51,63),rgb(204,213,226)),
            Self::Custom=>(ACTIVE,FOCUS),
        }
    }
}

struct Release{
    title:String,facts:Vec<(Badge,String)>,info:String,labels:Vec<String>,
}
impl Release{
    fn new(item:&Source,custom:&[String])->Self{
        let name=source_text(&item.name);
        let detail=source_text(&item.detail);
        let mut parts=name.split('·').map(str::trim);
        let title=parts.next().filter(|v|!v.is_empty()).unwrap_or("Video source").to_owned();
        let mut labels=Vec::<String>::new();
        for label in custom{
            let label=source_text(label);
            if !label.is_empty()&&!title.eq_ignore_ascii_case(&label)&&!labels.iter().any(|s|s.eq_ignore_ascii_case(&label)){labels.push(label)}
        }
        let mut facts=Vec::new();
        let mut metadata=Vec::new();
        let mut seen=vec![title.as_str()];
        seen.extend(labels.iter().map(String::as_str));
        for part in parts.chain(detail.split(['·','•','|']).map(str::trim)){
            if part.is_empty()||seen.iter().any(|v|v.eq_ignore_ascii_case(part)){continue}
            // A raw add-on name can repeat the full projected heading as a
            // single space-separated phrase. Preserve partial names and cuts.
            let mut rest=part;
            while let Some(prefix)=seen.iter().filter(|s|{
                rest.get(..s.len()).is_some_and(|v|v.eq_ignore_ascii_case(s))
                    &&(s.len()==rest.len()||rest.as_bytes().get(s.len())==Some(&b' '))
            }).max_by_key(|s|s.len()){
                rest=rest[prefix.len()..].trim_start();
                if rest.is_empty(){break}
            }
            if rest.is_empty(){continue}
            seen.push(part);
            if let Some(kind)=Badge::fact(part){facts.push((kind,part.to_owned()))}
            else{metadata.push(part)}
        }
        let info=if metadata.is_empty()&&item.detail.is_empty()&&!item.filename.is_empty(){
            source_text(&item.filename)
        }else{metadata.join(" · ")};
        Self{title,facts,info,labels}
    }
}

const TEXT_LEFT:f32=64.;
struct ReleaseLayout<'a>{
    width:f32,height:f32,title:Rect,info:Rect,used:bool,
    release:&'a Release,chips:Vec<(Rect,Badge,&'a str)>,description:String,
}
impl<'a> ReleaseLayout<'a>{
    fn new(p:&Painter,release:&'a Release,width:f32,top:bool,used:bool)->Self{
        let mut result=Self{width,height:0.,title:Rect::NOTHING,info:Rect::NOTHING,used,
            release,chips:Vec::new(),description:release.title.clone()};
        if used{result.height=23.}
        let custom=||release.labels.iter().map(|s|(Badge::Custom,s.as_str()));
        if top{result.badges(p,custom())}
        let title_height=text_size(p,&release.title,medium(16.),width,2).y.ceil()+1.;
        result.title=rect(0.,result.height,width,title_height);
        result.height+=title_height+7.;
        result.badges(p,release.facts.iter().map(|(kind,s)|(*kind,s.as_str())));
        if !release.info.is_empty(){
            let height=text_size(p,&release.info,body(14.),width,2).y.ceil()+1.;
            result.info=rect(0.,result.height,width,height);
            result.height+=height+7.;
            result.description.push_str(&format!(", {}",release.info));
        }
        if !top{result.badges(p,custom())}
        if used{result.description.push_str(", Last played")}
        result.height-=7.;
        result
    }
    fn badges(&mut self,p:&Painter,labels:impl Iterator<Item=(Badge,&'a str)>){
        let mut x=0.;
        for (kind,text) in labels{
            let width=(text_width(p,text,medium(13.)).ceil()+14.).min(self.width);
            if x>0.&&x+width>self.width{self.height+=27.;x=0.}
            self.chips.push((rect(x,self.height,width,22.),kind,text));
            self.description.push_str(", ");
            self.description.push_str(text);
            x+=width+5.;
        }
        if x>0.{self.height+=29.}
    }
    fn paint(&self,p:&Painter,area:Rect){
        let offset=vec2(area.left()+TEXT_LEFT,area.center().y-self.height*0.5);
        if self.used{line(p,rect(offset.x,offset.y,self.width,19.),"Last played",medium(13.),ACCENT)}
        paragraph(p,self.title.translate(offset),&self.release.title,medium(16.),FG,2);
        for &(bounds,kind,text) in &self.chips{
            let (fill,ink)=kind.colors();
            let chip=bounds.translate(offset);
            p.rect_filled(chip,4,fill);
            if focus::contrast(){p.rect_stroke(chip,4,Stroke::new(1.,ink),StrokeKind::Inside);}
            center_line(p,chip.shrink2(vec2(5.,0.)),text,medium(13.),ink);
        }
        if !self.release.info.is_empty(){
            let display=self.release.info.replace(" GB","\u{a0}GB").replace(" MB","\u{a0}MB").replace(" TB","\u{a0}TB");
            paragraph(p,self.info.translate(offset),&display,body(14.),DIM,2)
        }
    }
}
fn source_button(ui:&Ui,id:&str,area:Rect,item:&Source,layout:&ReleaseLayout<'_>,logo:Option<TextureHandle>)->Response{
    let glyph=if selection::unresolved(item){Icon::Bolt}else{Icon::Play};
    let description=if item.debrid.is_some(){format!("Review debrid source, {}",layout.description)}
        else if item.peer.is_some(){format!("Review peer playback, {}",layout.description)}else{layout.description.clone()};
    let resp=hit(ui,id,area,&description,None);
    if !ui.is_rect_visible(area){return resp}
    let p=ui.painter();
    let r=area.shrink(1.);
    let hot=resp.has_focus()||resp.hovered();
    p.rect_filled(r,9,if hot{HOVER}else{SECTION});
    p.rect_stroke(r,9,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
    let play=Rect::from_center_size(r.left_center()+vec2(33.,0.),Vec2::splat(34.));
    let face=press(play,&resp);
    if let Some(tex)=logo{
        raised(p,face,8);
        let ratio=tex.aspect_ratio().clamp(0.1,10.);
        let size=if ratio>1.{vec2(32.,32./ratio)}else{vec2(32.*ratio,32.)};
        p.image(tex.id(),Rect::from_center_size(face.center(),size),Rect::from_min_max(Pos2::ZERO,pos2(1.,1.)),Color32::WHITE);
        if hot{
            let badge=Rect::from_center_size(face.right_bottom()-vec2(1.,1.),Vec2::splat(19.));
            flame(p,badge,10);icon(p,badge.center(),11.,INK,glyph);
        }
    }else{
        if hot{flame(p,face,17)}else{raised(p,face,17)}
        icon(p,face.center(),16.,if hot{INK}else{FG},glyph);
    }
    layout.paint(p,area);
    if resp.has_focus(){outline(p,area,11)}
    label_tooltip(resp,&description)
}
#[test]
fn readable_source_labels(){
    assert_eq!(source_text("🎬 Film · \u{e112} Torrentio · ⚡ TorBox · 💾 𝟙.𝟝 GB"),"Film · Torrentio · TorBox · 1.5 GB");
    assert_eq!(source_text("□ · 🇬🇧 English · ქართული · 日本語"),"GB English · ქართული · 日本語");
}
#[test]
fn filter_matches_displayed_facts_and_never_url_parameters(){
    let s=Source{name:"Studio · 4K".into(),detail:"DTS English".into(),uri:"https://invalid/?secret".into(),..Default::default()};
    assert!(matches_release(&s,"eng 4k"));
    assert!(!matches_release(&s,"secret"));
}



#[test]
fn picker_details_skip_repeated_facts(){
    let item=Source{name:"Studio · 1080p · English".into(),detail:"Home camera • English · Commentary".into(),video_size:5_000_000,..Default::default()};
    assert_eq!(Release::new(&item,&[]).info,"Home camera · Commentary");
    assert!(matches_release(&item,"1080p 5.0"));
}


#[test]
fn release_facts_are_unique_and_exclude_provider_metadata(){
    let name="Nuvio Sources · 4K · Dolby Vision · HDR · Atmos · 7.1 · Blu-ray · HEVC · Multi-audio";
    let item=Source{name:name.into(),detail:format!("{name} · Dune Part Two 2024 · Torrentio · Real-Debrid · 𝟏𝟑.𝟗 ɢʙ · QTZ · +1 backup"),..Default::default()};
    let display=Release::new(&item,&[]);
    assert_eq!(display.title,"Nuvio Sources");
    assert_eq!(display.facts.len(),8);
    assert_eq!(display.facts[0].0,Badge::Quality);
    assert_eq!(display.info,"Dune Part Two 2024 · Torrentio · Real-Debrid · 13.9 GB · QTZ · +1 backup");
    assert!(matches_release(&item,"13.9 gb"));
    assert!(matches_release(&item,"𝟏𝟑.𝟗"));
}

#[test]
fn release_custom_labels_and_language_are_preserved(){
    let item=Source{name:"Archive".into(),detail:"4K · Dolby Vision · 7.1 GB · ქართული · 日本語 · 𝙂𝘽".into(),..Default::default()};
    let display=Release::new(&item,&["4K".into(),"Special".into()]);
    assert_eq!(display.labels,["4K","Special"]);
    assert_eq!(display.facts,[(Badge::Range,"Dolby Vision".to_owned())]);
    assert_eq!(display.info,"7.1 GB · ქართული · 日本語 · GB");
    let file=Source{name:kinno_windows::device_text!("On this ").into(),filename:"ფილმი.2024.4K.mkv".into(),..Default::default()};
    assert_eq!(Release::new(&file,&[]).info,file.filename);
}


#[test]
fn release_badges_wrap_and_respect_custom_position(){
    let ctx=Context::default();
    kinno_windows::theme::install(&ctx);
    let source=Source{name:"Studio · 4K · Dolby Vision · HDR10+ · Atmos · 7.1 · Blu-ray · HEVC · Multi-audio".into(),
        detail:"Theatrical release · +1 backup".into(),..Default::default()};
    let release=Release::new(&source,&["Preferred".into(),"13.9 GB".into()]);
    let _=ctx.run(Default::default(),|ctx|{
        CentralPanel::default().show(ctx,|ui|{
            for width in [194.,505.]{
                for top in [false,true]{
                    let layout=ReleaseLayout::new(ui.painter(),&release,width,top,true);
                    assert_eq!(layout.chips.len(),10);
                    for (i,(chip,kind,_)) in layout.chips.iter().enumerate(){
                        assert!(chip.left()>=0.&&chip.right()<=width&&chip.bottom()<=layout.height);
                        assert!(layout.chips[..i].iter().all(|(other,_,_)|!chip.intersects(*other)));
                        if *kind==Badge::Custom{
                            assert!(if top{chip.bottom()<layout.title.top()}else{chip.top()>layout.info.bottom()});
                        }else{
                            assert!(chip.top()>layout.title.bottom()&&chip.bottom()<layout.info.top());
                        }
                    }
                }
            }
        });
    });
}

/// Only an explicit source pick uses this value. A non-playing navigation
/// never modifies history or creates a profile preference.
fn start_position(ui:&Ui,r:Rect,seconds:f64,restart:&mut bool){
    let p=ui.painter();
    p.rect_filled(r,10,BG);
    p.rect_stroke(r,10,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
    let split=r.left()+r.width()*0.55;
    let resume=format!("Resume at {}",time(seconds));
    let left=rect(r.left()+2.,r.top()+2.,split-r.left()-3.,r.height()-4.);
    let right=rect(split+1.,r.top()+2.,r.right()-split-3.,r.height()-4.);
    for (value,id,label,face,symbol) in [
        (false,"resume-at",resume.as_str(),left,Icon::Clock),
        (true,"from-zero","Start over",right,Icon::Retry)
    ]{
        let selected=value==*restart;
        let resp=hit(ui,id,face,label,Some(selected));
        if resp.clicked(){*restart=value}
        if resp.has_focus()&&ui.input_mut(|i|i.consume_key(Modifiers::NONE,if value{egui::Key::ArrowLeft}else{egui::Key::ArrowRight})){
            ui.memory_mut(|m|m.move_focus(FocusDirection::None));
            *restart=!value;
            focus::request(if value{"resume-at"}else{"from-zero"});
            ui.ctx().request_repaint();
        }
        let bg=face.shrink(2.);
        button_face(p,bg,&resp,if selected{Tone::Selected}else{Tone::Quiet},8);
        let fg=if selected||resp.hovered(){FG}else{DIM};
        let font=medium(if r.width()<380.{13.}else{13.5});
        let width=p.layout_no_wrap(label.to_owned(),font.clone(),fg).size().x;
        let symbol_room=width+44.<face.width();
        let x=face.center().x-(width+if symbol_room{25.}else{0.})*0.5;
        if symbol_room{icon(p,pos2(x+9.,r.center().y),16.,fg,symbol)}
        let start=(x+if symbol_room{25.}else{0.}).max(face.left()+5.);
        line(p,rect(start,face.top(),face.right()-start-4.,face.height()),label,font,fg);
        if resp.has_focus(){outline(p,face,10)}
    }
}
