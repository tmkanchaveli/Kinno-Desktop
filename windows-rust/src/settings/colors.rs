use super::*;
use crate::art::Art;
use kinno_windows::{appearance as style,prefs::Choice};
use egui::epaint::text::{FontInsert,InsertFontFamily,FontPriority};

pub(super) fn focus_id(k:Key,d:&Data)->String{
    match k.spec().kind{
        Kind::Swatches(values)=>{
            let value=style::normalize(k.value(d)).unwrap_or_default();
            if values.iter().any(|v|v.0==value){format!("swatch-{value}")}else{"custom-color".into()}
        }
        Kind::Checks(values)=>format!("check-{}",values[0].0),
        Kind::Pick(_) if k==Key::Face&&kinno_windows::font_import::is_custom(k.value(d))=>fonts::focus_id(d),
        Kind::Pick(values)=>{
            let current=k.value(d);
            format!("option-{}",values.iter().find(|v|v.0==current&&k.offered(d,current)).map_or(k.spec().default,|v|v.0))
        }
        _=>"choice-search".into()
    }
}
fn color(value:&str)->Color32{
    let [alpha,r,g,b]=style::argb(value).unwrap_or_default().to_be_bytes();
    Color32::from_rgba_unmultiplied(r,g,b,alpha)
}
pub(super) fn sample(p:&Painter,center:Pos2,value:&str,size:f32){
    let r=Rect::from_center_size(center,Vec2::splat(size));
    let c=color(value);
    if c.a()<255{
        p.rect_filled(r,5,rgb(0x8793A1));
        for pt in [r.left_top(),center]{
            p.rect_filled(Rect::from_min_size(pt,r.size()/2.),3,rgb(0x3A444D));
        }
    }
    p.rect_filled(r,5,c);
    p.rect_stroke(r,5,Stroke::new(1.,Color32::from_white_alpha(85)),StrokeKind::Inside);
}
// Keep the preview and the native subtitle renderer on the same family
// where available. Never bundle a system font into the portable build.
fn caption_font(ctx:&Context,id:&str,heavy:bool,size:f32)->FontId{
    #[cfg(windows)]
    let file=match (id,heavy){
        ("mono",false)=>"consola",("mono",true)=>"consolab",
        ("serif",false)=>"georgia",("serif",true)=>"georgiab",
        ("sans",false)=>"segoeui",("sans",true)=>"segoeuib",
        (_,false)=>"arial",(_,true)=>"arialbd"
    };
    #[cfg(windows)]
    let name=format!("Caption {file}");
    #[cfg(target_os = "macos")]
    let name=format!("Caption {} {heavy}",style::font_name(id));
    let family=FontFamily::Name(name.clone().into());
    if ctx.fonts(|f|f.definitions().families.contains_key(&family)){return FontId::new(size,family)}
    let attempted=Id::new(("caption-font",&name));
    if ctx.data_mut(|d|d.get_temp::<bool>(attempted).is_none()){
        ctx.data_mut(|d|d.insert_temp(attempted,true));
        #[cfg(target_os = "macos")]
        {
            let face = match style::font_name(id) { "" => "Arial", name => name };
            if let Some(font)=kinno_windows::translation::core_text::system_face(face,'A',heavy) {
                ctx.add_font(FontInsert::new(&name,font,vec![InsertFontFamily{family,priority:FontPriority::Highest}]));
                ctx.request_repaint();
            }
        }
        #[cfg(windows)]
        if let Some(root)=std::env::var_os("SystemRoot"){
            let path=std::path::PathBuf::from(root).join("Fonts").join(format!("{file}.ttf"));
            if path.metadata().is_ok_and(|m|m.is_file()&&m.len()<3_000_000)&&let Ok(bytes)=std::fs::read(path){
                ctx.add_font(FontInsert::new(&name,FontData::from_owned(bytes),vec![InsertFontFamily{family,priority:FontPriority::Highest}]));
                ctx.request_repaint();
            }
        }
    }
    if heavy{bold(size)}else{body(size)}
}
pub(super) fn preview(ui:&mut Ui,art:&mut Art,r:Rect,data:&Data,draft:Option<(Key,&str)>){
    if !r.intersects(ui.clip_rect()){return}
    let tmp=|key:Key|draft.filter(|(k,_)|*k==key).map(|(_,v)|v).unwrap_or_else(||key.value(data));
    let num=|key|tmp(key).parse::<f32>().unwrap_or(0.);
    let p=ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    art.paint(&p,r,"fixture:arena","",12);
    p.rect_stroke(r,12,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
    let size=(num(Key::Size)*1.27).clamp(8.,51.).min(r.height()*0.46);
    let face=tmp(Key::Face);
    let font=fonts::sample_font(ui.ctx(),data.active_slot,face,size)
        .unwrap_or_else(||caption_font(ui.ctx(),face,tmp(Key::Bold)=="true",size));
    let text=color(tmp(Key::CaptionColor));
    let label=if r.width()>size*11.{"The light is changing."}else{"First light."};
    let shape=p.layout_no_wrap(label.into(),font.clone(),text);
    let bg=color(tmp(Key::CaptionBack));
    let margin=if bg.a()>0{8.}else{5.};
    let offset=num(Key::Offset).clamp(0.,200.)/200.;
    let center=pos2(r.center().x,egui::lerp(r.bottom()-margin-shape.size().y/2.-5. ..= r.top()+margin+shape.size().y/2.+5.,offset));
    let box_rect=Rect::from_center_size(center,shape.size()).expand2(vec2(10.,4.));
    if bg.a()>0{
        p.rect_filled(box_rect,0,bg);
    }else if tmp(Key::Shadow)=="true"{
        let shade=Color32::from_black_alpha((num(Key::ShadowOpacity)*2.55).round() as u8);
        p.text(center+Vec2::splat(num(Key::ShadowSize)*0.65),Align2::CENTER_CENTER,label,font.clone(),shade);
    }
    if tmp(Key::Outline)=="true"&&num(Key::Border)>0.{
        let border=color(tmp(Key::EdgeColor));
        let radius=num(Key::Border)*0.6;
        for i in 0..12{
            let d=Vec2::angled(i as f32*std::f32::consts::TAU/12.);
            p.text(center+d*radius,Align2::CENTER_CENTER,label,font.clone(),border);
        }
    }
    p.galley(center-shape.size()/2.,shape,text);
    describe(ui,r,&format!("Caption preview, {label}"),false);
}
pub(super) fn palette(ui:&mut Ui,art:&mut Art,data:&Data,key:Key,values:&[Choice],draft:&mut String,area:Rect)->Option<String>{
    let available=area.height();
    let display_h=if available<262.{71.}else{(available*0.30).clamp(100.,200.)};
    let scene=rect(area.left(),area.top(),area.width(),display_h);
    let gap=if available<320.{7.}else{13.};
    let start=scene.bottom()+gap;
    let current=style::normalize(key.value(data)).unwrap_or_default();
    let mut chosen=None;
    let mut pointed=None;
    let mut focused=None;
    let mut typing=false;
    let mut moved_focus=false;
    let id=format!("palette-{}",key.spec().id);
    vertical(ui,&id,rect(area.left()-4.,start,area.width()+12.,area.bottom()-start),|ui|{
        let count=if values.len()==6&&area.width()>=485.{3}else if area.width()>=741.{5}else if area.width()>=580.{3}else{2};
        for row in values.chunks(count){
            let bar=slot(ui,if available<250.{57.}else{63.});
            let cell=(bar.width()+8.)/count as f32;
            for (i,&(value,name)) in row.iter().enumerate(){
                let r=rect(bar.left()+i as f32*cell,bar.top()+3.,cell-8.,bar.height()-7.);
                let active=current==value;
                let resp=hit(ui,&format!("swatch-{value}"),r,name,Some(active));
                if resp.clicked(){chosen=Some(value.into())}
                if resp.hovered(){pointed=Some(value)}
                if resp.has_focus(){focused=Some(value);moved_focus=resp.gained_focus()}
                if !ui.is_rect_visible(r){continue}
                let p=ui.painter();
                let card=press(r,&resp);
                if active{selected(p,card,11)}else{raised(p,card,11)}
                hover(p,card,11,&resp);
                sample(p,card.left_center()+vec2(23.,0.),value,24.);
                line(p,rect(card.left()+45.,card.top(),card.width()-if active{75.}else{54.},card.height()),name,medium(15.),if active{FOCUS}else{FG});
                if active{icon(p,card.right_center()-vec2(17.,0.),17.,FOCUS,Icon::Check)}
                if resp.has_focus(){outline(p,card,11)}
            }
        }
        ui.add_space(12.);
        caption(ui,"Custom color");
        let raw=if draft.trim().is_empty(){current.as_str()}else{draft.as_str()};
        if let Some(percent)=style::opacity(raw){
            let bar=slot(ui,57.);
            let x=bar.right()-158.;
            line(ui.painter(),rect(bar.left(),bar.top(),bar.width()-162.,bar.height()),"Opacity",medium(16.),FG);
            ui.painter().text(pos2(x+79.,bar.center().y),Align2::CENTER_CENTER,format!("{percent}%"),medium(15.),FG);
            for (id,icon_id,action,target,start) in [
                ("opacity-less",Icon::Minus,"Decrease",percent.saturating_sub(5),x),
                ("opacity-more",Icon::Plus,"Increase",(percent+5).min(100),x+114.)
            ]{
                let button=rect(start,bar.center().y-22.,44.,44.);
                if target==percent{icon(ui.painter(),button.center(),18.,MUTED,icon_id);continue}
                if click(ui,id,button,&format!("{action} opacity, now {percent}%"),icon_id,false,Tone::Neutral){
                    *draft=style::with_opacity(raw,target).unwrap();
                    if target==0||target==100{focus::request("apply-color")}
                    typing=true;
                    if available>262.{ui.scroll_to_rect(bar.expand2(vec2(0.,65.)),Some(Align::Max))}
                    break
                }
            }
        }
        let line=slot(ui,56.);
        let field=rect(line.left(),line.top()+3.,line.width()-127.,47.);
        let resp=edit_line(ui,"custom-color",field,draft,"#RRGGBB or #AARRGGBB",false,false);
        typing|=resp.has_focus()||resp.changed();
        let extent=ui.id().with("last-height");
        let height_changed=ui.ctx().data_mut(|d|{
            let changed=d.get_temp::<f32>(extent).is_some_and(|old|old!=available);
            d.insert_temp(extent,available);changed
        });
        if resp.gained_focus()||resp.changed()||height_changed&&resp.has_focus(){
            ui.scroll_to_rect(field.expand2(vec2(0.,9.)),Some(Align::Center))
        }
        let valid=style::normalize(draft);
        let apply=rect(line.right()-117.,field.top(),117.,47.);
        if let Some(v)=valid{
            if click(ui,"apply-color",apply,"Apply",Icon::Check,true,Tone::Primary)||
                resp.lost_focus()&&ui.input(|i|i.key_pressed(egui::Key::Enter)){chosen=Some(v)}
        }else{
            ui.painter().rect_filled(apply.shrink(2.),12,PANEL);
            ui.painter().text(apply.center(),Align2::CENTER_CENTER,"Apply",medium(15.),DIM);
        }
        if !draft.trim().is_empty()&&style::argb(draft).is_none(){
            note(ui,"Use 6 or 8 hex digits, for example #FFFFD700.",ERROR)
        }else{
            note(ui,"Use RGB or start with two digits for opacity.",DIM)
        }
    });
    let typed=style::normalize(draft);
    let input=ui.id().with(&id);
    if moved_focus||typing&&ui.input(|i|i.events.iter().any(|e|matches!(e,Event::Key{..}|Event::Paste(_)|Event::Text(_)))){
        ui.ctx().data_mut(|d|d.insert_temp(input,true));
    }else if ui.input(|i|i.pointer.is_moving()||i.pointer.any_pressed()){
        ui.ctx().data_mut(|d|d.insert_temp(input,false));
    }
    let keys=ui.ctx().data(|d|d.get_temp::<bool>(input).unwrap_or_default());
    let draft_or_focus=if typing||matches!(focus::current().as_deref(),Some("apply-color"|"opacity-less"|"opacity-more")){typed.as_deref()}else{focused.or(typed.as_deref())};
    let pending=if keys{draft_or_focus.or(pointed)}else{pointed.or(draft_or_focus)};
    preview(ui,art,scene,data,pending.map(|s|(key,s)));
    chosen
}