use super::*;

// Measure the copy before the scroll area, so a large title or an expanded
// synopsis pushes the controls down instead of covering either of them.
pub(super) struct Lead {
    pub height:f32,
    width:f32, title_h:f32, title_font:FontId, logo:Option<TextureHandle>,
    plot_h:f32, plot_font:FontId, rows:usize, clipped:bool, expanded:bool,
    scope:Id, index:usize, episode:String, wide:bool, story:String,
}
impl Lead {
    pub fn new(ui:&Ui,b:Bounds,art:&mut Art,d:&Data,t:&Title,index:usize,scope:Id)->Self{
        let p=ui.painter();
        let wide=b.w>=790.;
        let width=if wide{(b.inner()*0.56).clamp(454.,735.)}else{b.inner().min(595.)};
        let title_font=bold(if wide{(b.w*0.048).clamp(44.,76.)}else{(b.w*0.082).clamp(29.,44.)});
        let logo=(!t.home_art.logo.is_empty()).then(||art.title_logo(&t.home_art.logo)).flatten()
            .filter(|v|v.aspect_ratio()>=1.55);
        let title_h=if let Some(tex)=&logo{(width*0.84/tex.aspect_ratio()).min(if wide{122.}else{76.})}
            else{text_size(p,&t.name,title_font.clone(),width,2).y};
        let plot_font=body(if wide{(b.w*0.0125).clamp(17.,20.)}else{15.5});
        let story=if t.description.is_empty()&&t.provider=="local"{tr("On this PC").into()}else{t.description.clone()};
        let limit=if wide{5}else{4};
        let full=if story.is_empty(){0.}else{text_size(p,&story,plot_font.clone(),width,usize::MAX).y};
        let short=text_size(p,&story,plot_font.clone(),width,limit).y;
        let clipped=full>short+1.;
        let expanded=clipped&&ui.data(|v|v.get_temp(scope).unwrap_or(false));
        let rows=if expanded{usize::MAX}else{limit};
        let plot_h=if clipped&&!expanded{short}else{full};
        let ep=t.episodes.get(index);
        let at=ep.and_then(|e|t.episode_progress(d.active(),e)).map_or(0.,Progress::resume);
        let episode=if let Some(e)=ep&&e.number>0&&!e.unavailable {
            if at>0.{format!("{}    ·    {}",e.label(),time(at))}else{e.label()}
        }else if at>0.{format!("{}   {}",tr("Resume"),time(at))}else{String::new()};
        let content=30.+title_h+49.+plot_h+if clipped{42.}else{0.}
            +if episode.is_empty(){0.}else{34.}+if wide{107.}else{86.};
        let height=if wide{(b.h*0.59).clamp(428.,710.)}else{(b.h*0.51).clamp(338.,462.)}
            .max(content+if wide{112.}else{86.});
        Self{height,width,title_h,title_font,logo,plot_h,plot_font,rows,clipped,expanded,scope,index,episode,wide,story}
    }

    pub fn draw(&self,ui:&Ui,b:Bounds,r:Rect,t:&Title,d:&Data,layout:&Details,out:&mut Act){
        let x=b.side;
        let wide=self.wide;
        let p=ui.painter();
        let buttons=r.bottom()-if wide{88.}else{68.};
        let mut end=buttons-if wide{19.}else{18.};
        if !self.episode.is_empty(){
            end-=34.;
            let episode=rect(x,end+7.,b.inner().min(720.),26.);
            line(p,episode,&self.episode,medium(15.),FOCUS);
            describe(ui,episode,&self.episode,false);
        }
        if self.clipped{end-=42.}
        let plot=rect(x,end-self.plot_h,self.width,self.plot_h+2.);
        let title=rect(x,plot.top()-49.-self.title_h,self.width,self.title_h+2.);
        let eyebrow=rect(x,title.top()-30.,self.width,22.);
        let kind=tr(type_name(t)).to_uppercase();
        let len=text_width(p,&kind,medium(13.)).min(self.width*0.4)+4.;
        line(p,rect(x,eyebrow.top(),len,22.),&kind,medium(13.),ACCENT);
        let genres=t.genres.iter().take(3).cloned().collect::<Vec<_>>().join("   ·   ");
        if !genres.is_empty(){
            let sx=x+len+12.;
            p.vline(sx,eyebrow.top()+5.0..=eyebrow.bottom()-5.,Stroke::new(1.,Color32::from_white_alpha(90)));
            line(p,rect(sx+15.,eyebrow.top(),self.width-len-27.,22.),&genres,medium(14.),FG);
        }
        describe(ui,eyebrow,&format!("{kind}  {genres}"),false);
        describe(ui,title,&t.name,true);
        if let Some(tex)=&self.logo{
            p.image(tex.id(),rect(x,title.top(),self.title_h*tex.aspect_ratio(),self.title_h),rect(0.,0.,1.,1.),Color32::WHITE);
        }else{paragraph(p,title,&t.name,self.title_font.clone(),FG,2)}
        let facts=rect(x,title.bottom()+5.,self.width,30.);
        let mut cursor=x;
        let score=if layout.overall{
            ratings::get(d.active(),t,false).first().map(|v|format!("{} {}",v.label(),v.formatted())).unwrap_or_else(||t.rating.clone())
        }else{String::new()};
        let font=medium(if wide{16.}else{14.});
        let runtime=duration(t);
        for (i,s) in [score.as_str(),&t.year,&runtime,&t.certification].into_iter().enumerate(){
            if s.is_empty(){continue}
            let badge=i==3;
            let color=if i==0{rgb(0xffce71)}else{FG};
            let size=text_width(p,s,font.clone())+3.;
            if cursor+size+if badge{15.}else{0.}>facts.right(){break}
            if i==0{
                icon(p,pos2(cursor+9.,facts.center().y),17.,color,Icon::Star);
                cursor+=23.;
            }
            if badge{
                p.rect_stroke(rect(cursor,facts.top()+3.,size+13.,24.),5,Stroke::new(1.,Color32::from_white_alpha(125)),StrokeKind::Inside);
                cursor+=7.;
            }
            line(p,rect(cursor,facts.top(),size,30.),s,font.clone(),color);
            cursor+=size+if wide{21.}else{14.};
        }
        describe(ui,facts,&[&score,&t.year,&runtime,&t.certification].into_iter().filter(|s|!s.is_empty()).map(String::as_str).collect::<Vec<_>>().join("   "),false);
        if !self.story.is_empty(){
            paragraph(p,plot,&self.story,self.plot_font.clone(),FG,self.rows);
            describe(ui,plot,&self.story,false)
        }
        if self.clipped&&click(ui,"story-toggle",rect(x-2.,plot.bottom(),146.,42.),
            if self.expanded{"Show less"}else{"Read more"},if self.expanded{Icon::Up}else{Icon::Down},true,Tone::Quiet){
            ui.data_mut(|v|v.insert_temp(self.scope,!self.expanded));
        }
        let i=self.index;
        let ep=t.episodes.get(i);
        let progress=ep.and_then(|e|t.episode_progress(d.active(),e));
        let at=progress.map_or(0.,Progress::resume);
        let name=tr(if at>0.{"Resume"}else if progress.is_some_and(|v|v.completed){"Replay"}else{"Play"});
        let label=if let Some(e)=ep&&e.number>0{format!("{name} {}",e.code())}else{name.to_owned()};
        let upcoming=ep.is_some_and(|e|e.unavailable)||ep.is_none()&&kinno_windows::providers::future(&t.released);
        let h=if wide{56.}else{49.};
        let mut next=x;
        if !upcoming&&ep.is_some(){
            let glyph=if at==0.&&kinno_windows::shuffle::mode(d,t).is_some(){Icon::Shuffle}else{Icon::Play};
            let room=b.inner();
            let show=room>=344.;
            let sec=if wide{146.}else if show{116.}else{h};
            let gap=if wide{10.}else{6.};
            let primary=(text_width(p,&label,medium(17.))+83.).clamp(if wide{182.}else{142.},250.).min(room-sec-h-gap*2.);
            if click(ui,"play",rect(next-2.,buttons,primary,h),&label,glyph,true,Tone::Primary){*out=Act::Choose(t.key(),i)}
            next+=primary+gap;
            if click(ui,"sources",rect(next,buttons,sec,h),"Sources",Icon::Grid,show,Tone::Neutral){*out=Act::Go(Page::Sources(t.key(),i))}
            next+=sec+gap;
        }else if focus::waiting_for("play"){focus::request("save")}
        let saved=d.active().saved.contains(&t.key());
        let full=b.end-next>153.;
        let sw=if !full{h}else if saved{151.}else{119.};
        if click(ui,"save",rect(next,buttons,sw,h),if saved{"In Library"}else{"Save"},if saved{Icon::Check}else{Icon::Library},full,if saved{Tone::Selected}else if upcoming{Tone::Primary}else{Tone::Glass}){*out=Act::Save(t.key())}
        next+=sw+10.;
        if upcoming{
            let date=ep.map(|e|e.released.as_str()).filter(|s|!s.is_empty()).unwrap_or(&t.released);
            line(p,rect(next,buttons,b.end-next,h),&format!("Upcoming  {}",release_date(date)),medium(15.),DIM)
        }else if !is_series(t)&&ep.is_some()&&wide{
            if let action @ Act::Watched(..)=watched(ui,rect(next,buttons,181.,h),t,progress){*out=action}
        }
    }
}
pub(super) fn duration(t:&Title)->String{
    let raw=runtime(t);
    match raw.trim().trim_end_matches("min").trim().parse::<u32>(){
        Ok(n) if n>=60&&n%60==0=>format!("{}h",n/60),
        Ok(n) if n>=60=>format!("{}h {}m",n/60,n%60),
        _=>raw.into_owned(),
    }
}
