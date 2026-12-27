use super::*;
use std::borrow::Cow;

// Keep whole cards in view. The last page overlaps the previous page
// when needed so the final episode still reaches the right edge.
pub(super) fn columns(available:f32)->(usize,f32){
    let cols=((available+12.)/314.).round().max(1.) as usize;
    (cols,((available+12.)/cols as f32-12.).min(available))
}

pub(super) fn pager(ui:&Ui,id:&str,r:Rect,cols:usize,width:f32,count:usize){
    let rail=ui.id().with(Id::new(id)).with(Id::new("rail"));
    let mut state=scroll_area::State::load(ui.ctx(),rail).unwrap_or_default();
    let stride=width+12.;
    let last=(count-cols) as f32*stride;
    // Keep the first visible episode when a resize changes the card pitch.
    let old=ui.data_mut(|data|{
        let key=rail.with("stride");
        let old=data.get_temp::<f32>(key);
        data.insert_temp(key,stride);
        old
    });
    if let Some(old)=old&&old!=stride{
        state.offset.x=((state.offset.x/old).round()*stride).clamp(0.,last);
        state.store(ui.ctx(),rail);
    }
    let offset=state.offset.x;
    for (back,key,title,symbol) in [
        (true,"episode-previous","Previous episodes",Icon::Previous),
        (false,"episode-next","Next episodes",Icon::Next),
    ]{
        let area=rect(r.right()-if back{94.}else{44.},r.center().y-22.,44.,44.);
        if if back{offset<1.}else{offset>=last-1.}{
            ui.painter().circle_filled(area.center(),17.,Color32::from_white_alpha(13));
            icon(ui.painter(),area.center(),17.,DIM.gamma_multiply(0.65),symbol);
        }else if click(ui,key,area,title,symbol,false,Tone::Neutral){
            let step=if back{-(cols as f32)}else{cols as f32};
            let next=(((offset/stride).round()+step)*stride).clamp(0.,last);
            if next==0.||next==last{focus::request(if back{"episode-next"}else{"episode-previous"})}
            state.offset.x=next;
            state.store(ui.ctx(),rail);
            ui.ctx().request_repaint();
            break;
        }
    }
}

pub(super) struct Cards<'a>{
    title:&'a Title,
    profile:&'a Profile,
    layout:&'a Details,
    depth:Depth,
}

fn artwork<'a>(layout:&Details, watched:bool, image:&'a str)->Cow<'a,str>{
    if layout.blur&&!watched&&!image.is_empty(){
        Cow::Owned(format!("spoiler:{image}"))
    }else{Cow::Borrowed(image)}
}

fn rating(layout:&Details, watched:bool, e:&Episode)->Option<String>{
    if e.unavailable||!layout.ratings.show(watched){return None}
    let value=e.rating.trim().parse::<f32>().ok()?;
    (value>0. && value<=10.).then(||format!("{value:.1}/10"))
}

impl<'a> Cards<'a>{
    pub(super) fn new(title:&'a Title, profile:&'a Profile, layout:&'a Details)->Self{
        Self{title,profile,layout,depth:Depth::read(profile)}
    }
    pub(super) fn paint(&self,ui:&Ui,art:&mut Art,i:usize,e:&Episode,r:Rect,result:&mut Act){
        let t=self.title;
        let progress=t.episode_progress(self.profile,e);
        let watched=progress.is_some_and(|p|p.completed);
        let at=progress.map_or(0.,Progress::resume);
        let caption=if e.number==0&&e.title.is_empty(){&t.name}else{&e.label()};
        let status=if e.unavailable{"Upcoming".into()}else if watched{"Watched".into()}else if at>0.{format!("Resume at {}",time(at))}else{String::new()};
        let score=rating(self.layout,watched,e).unwrap_or_default();
        let date=release_date(&e.released);
        let mut info=[score.as_str(),&status,&date].into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>().join("  ·  ");
        let strip=self.layout.episodes==EpisodeStyle::Horizontal;
        if info.is_empty()&&(strip||e.overview.is_empty()){info="Choose a source".into()}
        let label=[caption.as_str(),&info,&e.overview].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(", ");
        let area=if strip{rect(r.left(),r.top(),r.width(),r.height()-if e.unavailable{0.}else{48.})}
            else{rect(r.left(),r.top()+4.,r.width()-if e.unavailable{0.}else{54.},r.height()-8.)};
        let action=(!e.unavailable).then(||hit(ui,&format!("episode-{i}"),area,&label,None));
        if action.as_ref().is_some_and(Response::clicked){*result=Act::Go(Page::Sources(t.key(),i))}
        let p=ui.painter();
        let visible=ui.is_rect_visible(r);
        if visible{
            let hot=action.as_ref().is_some_and(|v|v.hovered()||v.has_focus());
            if hot&&!strip{p.rect_filled(area,10,HOVER);}
            if e.unavailable{describe(ui,area,&label,false)}
            let thumb=if strip{
                let w=r.width();
                rect(r.left(),r.top()+3.,w,w*0.5625)
            }else{
                let w=if r.width()>574.{151.}else if r.width()>411.{118.}else{86.};
                rect(area.left()+6.,r.center().y-w*0.28125,w,w*0.5625)
            };
            let image=artwork(self.layout,watched,&e.art);
            if !image.is_empty()&&!art.card_failed(&image){
                if let Some(tex)=art.frame(p.ctx(),&image,false){
                    cover(p,&tex,thumb,9);
                }else{Art::placeholder(p,thumb,"",9)}
            }else{
                let fallback=kinno_windows::home_preferences::hero_images(t).into_iter()
                    .map(|key|artwork(self.layout,watched,key))
                    .find(|key|!art.failed(key)).unwrap_or_default();
                art.paint(p,thumb,&fallback,"",9);
            }
            card_style::depth(p,thumb,9,self.depth,Surface::EpisodeCards);
            if let Some(pos)=progress{progress_bar(p,thumb,pos)}
            if !e.unavailable{
                let radius=if strip||r.width()>411.{17.}else{14.};
                p.circle_filled(thumb.center(),radius,if hot{ACCENT}else{Color32::from_black_alpha(179)});
                p.circle_stroke(thumb.center(),radius,Stroke::new(1.,Color32::from_white_alpha(86)));
                icon(p,thumb.center(),16.,if hot{INK}else{FG},Icon::Play)
            }
            let fg=if e.unavailable{DIM}else{FG};
            let dim=if watched||at>0.{FOCUS}else{DIM};
            if strip{
                let title=if e.number>0{format!("{}   {}",e.code(),e.title)}else{caption.clone()};
                let text=rect(r.left()+2.,thumb.bottom()+7.,r.width()-4.,22.);
                line(p,text,&title,medium(15.),fg);
                if !e.overview.is_empty(){
                    paragraph(p,rect(text.left(),text.bottom()+3.,text.width(),34.),&e.overview,body(13.5),DIM,2);
                }
                line(p,rect(text.left(),r.bottom()-48.,text.width()-if e.unavailable{0.}else{40.},44.),&info,body(13.),dim);
                if hot{p.rect_stroke(thumb,9,Stroke::new(1.5,FG),StrokeKind::Inside);}
            }else{
                let x=thumb.right()+15.;let text_w=area.right()-x-6.;
                let extra=!e.overview.is_empty()&&text_w>218.;
                let top=if extra&&!info.is_empty(){r.center().y-40.}else{r.center().y-28.};
                line(p,rect(x,top,text_w,26.),caption,medium(if r.width()>420.{17.}else{15.5}),fg);
                if !info.is_empty(){line(p,rect(x,top+28.,text_w,24.),&info,body(14.),dim)}
                if extra||info.is_empty(){
                    let y=top+if info.is_empty(){29.}else{55.};
                    line(p,rect(x,y,text_w,22.),&e.overview,body(14.),DIM)
                }
                p.hline(x..=r.right()-8.,r.bottom()-0.5,Stroke::new(1.,HAIRLINE));
            }
            if action.as_ref().is_some_and(Response::has_focus){outline(p,if strip{thumb}else{area},10)}
        }
        if !e.unavailable{
            let area=if strip{rect(r.right()-48.,r.bottom()-46.,44.,44.)}else{rect(r.right()-45.,r.center().y-22.,44.,44.)};
            let message=if watched{"Mark unwatched"}else{"Mark watched"};
            let resp=hit(ui,&format!("watched-{i}"),area,&format!("{message}, {caption}"),Some(watched));
            if visible{
                button_face(p,area.shrink(5.),&resp,if watched{Tone::Selected}else{Tone::Neutral},17);
                icon(p,area.center(),17.,if watched{FG}else{DIM},if watched{Icon::Check}else{Icon::Eye});
                if resp.has_focus(){outline(p,area.shrink(3.),19)}
            }
            if resp.on_hover_text(message).clicked(){*result=Act::Watched(t.key(),i)}
        }
    }
}

#[test]
fn spoiler_and_rating_rules_are_independent_of_title_scores(){
    use kinno_windows::customization::Ratings;
    let mut settings=Details{blur:true,overall:false,ratings:Ratings::Watched,..Default::default()};
    let mut ep=Episode{rating:"7.8".into(),..Default::default()};
    assert_eq!(artwork(&settings,false,"fixture:studio"),"spoiler:fixture:studio");
    assert_eq!(artwork(&settings,true,"fixture:studio"),"fixture:studio");
    assert_eq!(rating(&settings,false,&ep),None);
    assert_eq!(rating(&settings,true,&ep).as_deref(),Some("7.8/10"));
    settings.ratings=Ratings::None;
    assert_eq!(rating(&settings,true,&ep),None);
    settings.ratings=Ratings::All;
    assert!(rating(&settings,false,&ep).is_some());
    ep.unavailable=true;
    assert_eq!(rating(&settings,true,&ep),None);
    ep.unavailable=false;
    for bad in ["","NaN","0","11"]{
        ep.rating=bad.into();
        assert_eq!(rating(&settings,true,&ep),None);
    }
}
