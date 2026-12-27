//! Kinno's desktop type, material and focus rules. All coordinates are logical pixels.
use eframe::egui::{self, *};
pub const BG:Color32=Color32::from_gray(15);
pub const PANEL:Color32=Color32::from_gray(35);
pub const HOVER:Color32=Color32::from_gray(53);
pub const FG:Color32=Color32::from_gray(250);
pub const DIM:Color32=Color32::from_gray(185);
pub const LINE:Color32=Color32::from_gray(58);
pub const FOCUS:Color32=Color32::from_rgb(255,219,153);
pub const ACCENT:Color32=Color32::from_rgb(255,170,83);
pub const ACTIVE:Color32=Color32::from_gray(57);
pub const WARM:Color32=Color32::from_rgb(168,63,9);
pub const ERROR:Color32=Color32::from_rgb(255,173,148);
pub const EDGE:Color32=Color32::from_black_alpha(155);
pub const CLEAR:Color32=Color32::TRANSPARENT;
pub const ICON:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/KinnoLogo.png"));
pub fn body(n:f32)->FontId{FontId::proportional(n)}
pub fn bold(n:f32)->FontId{FontId::new(n,FontFamily::Name("Kinno Bold".into()))}
pub fn medium(n:f32)->FontId{FontId::new(n,FontFamily::Name("Kinno Medium".into()))}
pub fn install(ctx:&Context){
    let mut fonts=FontDefinitions::default();
    let fallback=fonts.families[&FontFamily::Proportional].clone();
    for (family,name,data) in [
        (FontFamily::Proportional,"Kinno Regular",include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice()),
        (FontFamily::Name("Kinno Medium".into()),"Kinno Medium",include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice()),
        (FontFamily::Name("Kinno Bold".into()),"Kinno Bold",include_bytes!("../assets/fonts/Inter-Bold.ttf").as_slice())
    ]{
        fonts.font_data.insert(name.into(),FontData::from_static(data).into());
        fonts.families.insert(family,[vec![name.to_owned()],fallback.clone()].concat());
    }
    // Inter does not cover every profile or title. Use the Windows UI
    // families locally, without distributing system fonts with the app.
    #[cfg(windows)]
    if let Some(root)=std::env::var_os("SystemRoot"){
        let root=std::path::PathBuf::from(root).join("Fonts");
        for (label,files,weight) in [
            ("Windows fallback",["segoeui.ttf","sylfaen.ttf","segoeuib.ttf"],false),
            ("Windows bold fallback",["segoeuib.ttf","segoeui.ttf","sylfaen.ttf"],true),
        ]{
            let Some(bytes)=files.into_iter().find_map(|file|{
                let path=root.join(file);
                if !path.symlink_metadata().is_ok_and(|m|m.is_file()&&m.len()<4_000_000){return None}
                let bytes=std::fs::read(path).ok()?;
                ttf_parser::Face::parse(&bytes,0).ok()?.glyph_index('ა')?;
                Some(bytes)
            })else{continue};
            fonts.font_data.insert(label.into(),FontData::from_owned(bytes).into());
            for (family,names) in &mut fonts.families{
                let heavy=matches!(family,FontFamily::Name(n) if matches!(n.as_ref(),"Kinno Medium"|"Kinno Bold"));
                if heavy==weight{names.push(label.to_owned())}
            }
        }
    }
    #[cfg(target_os = "macos")]
    for heavy in [false, true] {
        let Some(font) = crate::translation::core_text::system_face("Helvetica", 'ა', heavy) else { continue };
        let label = if heavy { "Mac bold fallback" } else { "Mac fallback" };
        fonts.font_data.insert(label.into(),font.into());
        for (family,names) in &mut fonts.families {
            let bold = matches!(family,FontFamily::Name(n) if matches!(n.as_ref(),"Kinno Medium"|"Kinno Bold"));
            if bold == heavy { names.push(label.to_owned()) }
        }
    }
    ctx.set_fonts(fonts);
    ctx.style_mut(|s|{
        s.visuals=Visuals::dark();
        s.visuals.panel_fill=BG;s.visuals.window_fill=PANEL;s.visuals.extreme_bg_color=PANEL;
        s.visuals.override_text_color=Some(FG);
        s.visuals.selection.bg_fill=ACTIVE;
        s.visuals.selection.stroke=Stroke::new(1.,FOCUS);
        s.visuals.widgets.hovered.bg_fill=HOVER;
        s.visuals.widgets.active.bg_stroke=Stroke::new(2.,FOCUS);
        s.spacing.item_spacing=vec2(8.,8.);
        s.spacing.interact_size.y=44.;
        // Leave the row's content width intact. The thumb expands only at the edge.
        let scroll=&mut s.spacing.scroll;
        scroll.floating=true;
        scroll.floating_width=2.;
        scroll.bar_width=5.;
        scroll.bar_outer_margin=0.;
        scroll.dormant_handle_opacity=0.23;
        scroll.active_handle_opacity=0.48;
        scroll.interact_handle_opacity=0.72;
        scroll.dormant_background_opacity=0.;
        scroll.active_background_opacity=0.10;
        scroll.interact_background_opacity=0.28;
        s.text_styles.insert(TextStyle::Body,body(15.));
        s.text_styles.insert(TextStyle::Button,medium(15.));
        s.animation_time=0.10;
    });
}
pub fn texture(ctx:&Context,name:&str,bytes:&[u8])->Option<TextureHandle>{
    let mut reader=image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits=image::Limits::default();
    limits.max_image_width=Some(8192);limits.max_image_height=Some(8192);limits.max_alloc=Some(180*1024*1024);
    reader.limits(limits);
    let raw=reader.decode().ok()?.to_rgba8();
    let pixels=ColorImage::from_rgba_unmultiplied([raw.width() as usize,raw.height() as usize],&raw);
    Some(ctx.load_texture(name,pixels,TextureOptions::LINEAR))
}
mod finish;
pub use finish::*;
mod shaped;
pub use shaped::{center_line,clear_shaped_text,label_tooltip,text_size,text_width};
pub fn cover(p:&Painter,tex:&TextureHandle,r:Rect,radius:u8){
    let ratio=(r.aspect_ratio()/tex.aspect_ratio()).max(0.001);
    let uv=Rect::from_center_size(pos2(0.5,0.5),vec2(ratio.min(1.),ratio.recip().min(1.)));
    p.add(egui::epaint::RectShape::filled(r,radius,Color32::WHITE).with_texture(tex.id(),uv));
}
pub fn fade(p:&Painter,r:Rect,start:Color32,end:Color32,vertical:bool){
    let mut mesh=Mesh::default();
    for (pos,c) in [(r.left_top(),start),(r.right_top(),if vertical{start}else{end}),(r.right_bottom(),end),(r.left_bottom(),if vertical{end}else{start})]{
        mesh.colored_vertex(pos,c);
    }
    mesh.add_triangle(0,1,2);mesh.add_triangle(2,3,0);
    p.add(Shape::mesh(mesh));
}
pub fn rect(x:f32,y:f32,w:f32,h:f32)->Rect{Rect::from_min_size(pos2(x,y),vec2(w.max(0.),h.max(0.)))}
pub fn line(p:&Painter,r:Rect,s:&str,font:FontId,color:Color32){
    if r.width()<=0.{return}
    let color=if crate::focus::contrast()&&(color==DIM||color==FG){Color32::WHITE}else{color};
    if shaped::paint(p,r,s,&font,color,1,Align2::LEFT_CENTER){return}
    let mut job=egui::text::LayoutJob::simple_singleline(s.replace(['\n','\r']," "),font,color);
    job.wrap.max_width=r.width();
    job.wrap.max_rows=1;job.wrap.break_anywhere=true;
    let galley=p.layout_job(job);
    let pos=pos2(r.left(),r.center().y-galley.size().y*0.5);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(pos,galley,color);
}
pub fn paragraph(p:&Painter,r:Rect,s:&str,font:FontId,color:Color32,rows:usize){
    let color=if crate::focus::contrast()&&(color==DIM||color==FG){Color32::WHITE}else{color};
    if shaped::paint(p,r,s,&font,color,rows,Align2::LEFT_TOP){return}
    let mut job=egui::text::LayoutJob::simple(s.into(),font,color,r.width());
    job.wrap.max_rows=rows;
    let galley=p.layout_job(job);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(r.min,galley,color);
}
pub fn centered(p:&Painter,r:Rect,s:&str,font:FontId,color:Color32,rows:usize){
    if !r.intersects(p.clip_rect())||s.is_empty(){return}
    let color=if crate::focus::contrast(){Color32::WHITE}else{color};
    if shaped::paint(p,r,s,&font,color,rows,Align2::CENTER_TOP){return}
    let mut job=egui::text::LayoutJob::simple(s.into(),font,color,r.width());
    job.wrap.max_rows=rows;
    job.halign=Align::Center;
    let galley=p.layout_job(job);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(r.center_top(),galley,color);
}
pub fn outline(p:&Painter,r:Rect,rad:u8){
    if crate::focus::contrast(){p.rect_stroke(r.expand(1.),rad,Stroke::new(4.,Color32::BLACK),StrokeKind::Inside);p.rect_stroke(r,rad,Stroke::new(3.,Color32::YELLOW),StrokeKind::Inside);}else{
        p.rect_stroke(r.shrink(1.1),rad,Stroke::new(2.6,Color32::from_black_alpha(180)),StrokeKind::Inside);
        p.rect_stroke(r,rad,Stroke::new(2.,FOCUS),StrokeKind::Inside);
    }
}
#[derive(Clone,Copy,PartialEq,Debug)]
pub enum Icon{Play,Pause,SkipPrevious,SkipNext,Back,Previous,Next,Search,Home,Library,Settings,Profile,Audio,Cc,Full,Small,Check,Close,Plus,Minus,Up,Down,Retry,More,Party,Download,Volume,Muted,Grid,Clock,Star,Folder,Info,Live,Lock,Bolt,Compass,Smile,Film,Strip,Print,Paper,Wand,Flame,Rocket,Eye,Ghost,Orbit,Pulse,Sliders,Users,Rewind,Forward,Pip,Shuffle,Sidebar,Bookmark,Sports,Playback,Sources,Addon,Servers,Monitor,Metadata,Choice}
pub fn icon(p:&Painter,c:Pos2,s:f32,col:Color32,i:Icon){
    let pt=|x:f32,y:f32|c+vec2(x-12.,y-12.)*(s/24.);
    let st=Stroke::new(if crate::focus::contrast(){(s/10.).max(1.7)}else{(s/14.).clamp(1.1,2.3)},col);
    let seg=|a:f32,b:f32,x:f32,y:f32|{p.line_segment([pt(a,b),pt(x,y)],st);};
    let path=|a:&[(f32,f32)]|{p.add(Shape::line(a.iter().map(|&(x,y)|pt(x,y)).collect(),st));};
    let ring=|x:f32,y:f32,r:f32|{p.circle_stroke(pt(x,y),r*s/24.,st);};
    let boxy=|x:f32,y:f32,w:f32,h:f32|{p.rect_stroke(Rect::from_min_max(pt(x,y),pt(x+w,y+h)),2,st,StrokeKind::Middle);};
    match i{
        Icon::Play=>{p.add(Shape::convex_polygon(vec![pt(5.8,4.4),pt(6.15,3.5),pt(7.1,3.4),pt(20.45,11.1),pt(21.,12.),pt(20.45,12.9),pt(7.1,20.6),pt(6.15,20.5),pt(5.8,19.6)],col,Stroke::NONE));}
        Icon::Shuffle=>{
            path(&[(2.,6.),(6.,6.),(9.,9.)]);
            path(&[(14.,15.),(17.,18.),(22.,18.)]);
            path(&[(2.,18.),(6.,18.),(17.,6.),(22.,6.)]);
            for y in [6.,18.]{path(&[(18.5,y-3.5),(22.,y),(18.5,y+3.5)])}
        }
        Icon::Pause=>{for x in [6.,14.]{p.rect_filled(Rect::from_min_max(pt(x,4.),pt(x+4.,20.)),1,col);}}
        Icon::SkipPrevious|Icon::SkipNext=>{
            let x=|u:f32|if i==Icon::SkipPrevious{24.-u}else{u};
            p.add(Shape::convex_polygon(vec![pt(x(4.),5.),pt(x(5.3),4.5),pt(x(16.),11.4),
                pt(x(16.),12.6),pt(x(5.3),19.5),pt(x(4.),19.)],col,Stroke::NONE));
            p.rect_filled(Rect::from_two_pos(pt(x(17.5),4.5),pt(x(20.),19.5)),1,col);
        }
        Icon::Back|Icon::Previous=>path(&[(15.,4.5),(7.5,12.),(15.,19.5)]),
        Icon::Next=>path(&[(9.,5.),(16.,12.),(9.,19.)]),
        Icon::Up=>path(&[(5.,15.),(12.,8.),(19.,15.)]),
        Icon::Down=>path(&[(5.,9.),(12.,16.),(19.,9.)]),
        Icon::Search=>{ring(10.5,10.5,7.5);seg(16.,16.,21.5,21.5);}
        Icon::Home=>path(&[(3.,10.),(12.,2.8),(21.,10.),(21.,19.5),(19.5,21.),(15.,21.),(15.,14.),(9.,14.),(9.,21.),(4.5,21.),(3.,19.5),(3.,10.)]),
        Icon::Sidebar=>{boxy(1.5,3.,21.,18.);seg(14.5,3.,14.5,21.);for y in [9.,15.]{seg(14.5,y,22.5,y)}}
        Icon::Sports=>{
            ring(12.,12.,10.);
            let corners=[(12.,7.4),(16.4,10.6),(14.7,15.7),(9.3,15.7),(7.6,10.6)];
            p.add(Shape::convex_polygon(corners.iter().map(|&(x,y)|pt(x,y)).collect(),col,Stroke::NONE));
            for ((x,y),(u,v)) in corners.into_iter().zip([(12.,2.),(21.6,9.),(18.,20.),(6.,20.),(2.4,9.)]){seg(x,y,u,v)}
        }
        Icon::Sources=>for y in [5.5,12.,18.5]{p.circle_filled(pt(3.,y),s*0.055,col);seg(7.,y,22.,y)}
        Icon::Playback=>{ring(12.,12.,10.);path(&[(10.,7.5),(16.5,12.),(10.,16.5),(10.,7.5)])}
        Icon::Servers=>for y in [3.,13.5]{boxy(2.,y,20.,7.5);p.circle_filled(pt(6.,y+3.75),s*0.047,col);seg(10.,y+3.75,18.,y+3.75)}
        Icon::Addon=>path(&[(3.,5.5),(9.,5.5),(9.,3.5),(10.,2.),(12.,2.),(13.5,3.5),(13.5,5.5),(19.,5.5),(19.,11.),(21.,11.),(22.5,12.),(22.5,14.),(21.,15.5),(19.,15.5),(19.,21.),(13.,21.),(13.,19.),(12.,17.5),(10.,17.5),(8.5,19.),(8.5,21.),(3.,21.),(3.,15.5),(5.,15.5),(6.5,14.),(6.5,12.),(5.,11.),(3.,11.),(3.,5.5)]),
        Icon::Metadata=>{
            path(&[(10.,4.),(4.,4.),(2.,6.),(2.,21.),(7.,17.),(18.,17.),(20.,15.),(20.,13.)]);
            path(&[(17.,1.5),(18.6,6.),(23.,7.5),(18.6,9.),(17.,13.5),(15.4,9.),(11.,7.5),(15.4,6.),(17.,1.5)]);
            seg(6.,12.,12.,12.);
        }
        Icon::Choice=>{path(&[(6.,9.),(12.,3.),(18.,9.)]);path(&[(6.,15.),(12.,21.),(18.,15.)])}
        Icon::Pip=>{
            p.rect_stroke(Rect::from_min_max(pt(2.,4.),pt(22.,20.)),3,st,StrokeKind::Middle);
            p.rect_filled(Rect::from_min_max(pt(11.,11.),pt(19.,17.)),1,col);
        }
        Icon::Library=>{
            path(&[(2.,16.),(2.,5.),(4.,3.),(16.,3.)]);boxy(6.,7.,16.,14.);
            p.add(Shape::convex_polygon(vec![pt(12.,10.5),pt(17.5,14.),pt(12.,17.5)],col,Stroke::NONE));
        }
        Icon::Bookmark=>path(&[(5.,21.),(5.,5.),(7.,3.),(17.,3.),(19.,5.),(19.,21.),(12.,16.),(5.,21.)]),
        Icon::Settings=>{
            ring(12.,12.,3.2);
            let mut edge=Vec::with_capacity(25);
            for n in 0..=24{
                let a=(n as f32-0.5)*std::f32::consts::TAU/24.;
                let radius=if n%4<2{10.1}else{7.7};
                edge.push(pt(12.+a.cos()*radius,12.+a.sin()*radius))
            }
            p.add(Shape::closed_line(edge,st));
        }
        Icon::Profile=>{ring(12.,12.,10.);ring(12.,9.,3.3);path(&[(5.5,19.),(7.,16.5),(9.5,15.3),(14.5,15.3),(17.,16.5),(18.5,19.)]);}
        Icon::Audio=>{for (x,h) in [(3.,3.),(7.5,7.),(12.,10.),(16.5,6.),(21.,3.)]{seg(x,12.-h,x,12.+h)}}
        Icon::Cc=>{boxy(1.,4.,22.,16.);p.text(c,Align2::CENTER_CENTER,"CC",bold(s*0.49),col);}
        Icon::Full=>{for (x,y,a,b) in [(3.,3.,6.,6.),(21.,3.,-6.,6.),(3.,21.,6.,-6.),(21.,21.,-6.,-6.)]{path(&[(x+a,y),(x,y),(x,y+b)])}}
        Icon::Small=>{boxy(2.,4.,20.,16.);p.rect_filled(Rect::from_min_max(pt(11.,11.),pt(20.,18.)),1,col);}
        Icon::Check=>path(&[(3.,12.),(9.,18.),(21.,5.)]),
        Icon::Close=>{seg(5.,5.,19.,19.);seg(5.,19.,19.,5.);}
        Icon::Plus|Icon::Minus=>{seg(4.,12.,20.,12.);if i==Icon::Plus{seg(12.,4.,12.,20.);}}
        Icon::Retry=>{path(&[(3.,4.),(3.,10.),(9.,10.)]);path(&(0..22).map(|n|{let a=(n as f32*0.238)+3.5;(12.+8.5*a.cos(),12.+8.5*a.sin())}).collect::<Vec<_>>())}
        Icon::More=>for x in [5.,12.,19.]{p.circle_filled(pt(x,12.),s*0.085,col);},
        Icon::Party=>{path(&[(3.,3.),(21.,3.),(21.,17.),(11.,17.),(5.,21.),(5.,17.),(3.,17.),(3.,3.)]);seg(7.,8.,17.,8.);seg(7.,12.,14.,12.);}
        Icon::Download=>{ring(12.,12.,10.);seg(12.,6.,12.,17.);path(&[(7.,12.),(12.,17.),(17.,12.)]);}
        Icon::Volume|Icon::Muted=>{path(&[(2.,9.),(6.,9.),(12.,4.),(12.,20.),(6.,15.),(2.,15.),(2.,9.)]);if i==Icon::Muted{seg(16.,8.,22.,16.);seg(16.,16.,22.,8.)}else{path(&[(15.,8.),(17.,12.),(15.,16.)]);path(&[(18.,5.),(21.,9.),(21.,15.),(18.,19.)]);}}
        Icon::Grid=>for x in [3.,14.]{for y in [3.,14.]{boxy(x,y,7.,7.)}},
        Icon::Clock=>{ring(12.,12.,9.);path(&[(12.,6.),(12.,12.),(16.,14.)]);}
        Icon::Star=>{path(&(0..=10).map(|n|{let r=if n%2==0{10.}else{5.};let a=n as f32*std::f32::consts::TAU/10.;(12.+r*a.sin(),12.-r*a.cos())}).collect::<Vec<_>>());}
        Icon::Folder=>path(&[(2.,5.),(9.,5.),(12.,8.),(22.,8.),(22.,20.),(2.,20.),(2.,5.)]),
        Icon::Info=>{ring(12.,12.,9.);seg(12.,10.,12.,17.);seg(12.,6.,12.,8.);}
        Icon::Live=>{boxy(2.,6.,20.,15.);path(&[(7.,1.5),(12.,6.),(17.,1.5)]);path(&[(10.,10.),(15.5,13.5),(10.,17.),(10.,10.)]);}
        Icon::Monitor=>{boxy(2.,3.,20.,14.);seg(12.,17.,12.,21.);seg(7.,21.,17.,21.);}
        Icon::Bolt=>path(&[(13.,2.),(4.,14.),(11.,14.),(10.,22.),(20.,9.),(13.,9.),(13.,2.)]),
        Icon::Compass=>{ring(12.,12.,9.8);path(&[(16.7,7.3),(10.,10.),(7.3,16.7),(14.,14.),(16.7,7.3)]);}
        Icon::Smile=>{ring(12.,12.,9.7);for x in [8.5,15.5]{p.circle_filled(pt(x,9.5),s*0.07,col);}path(&[(7.3,14.),(9.,16.),(12.,17.),(15.,16.),(16.7,14.)]);}
        Icon::Film=>{boxy(2.,6.,20.,15.);seg(2.,11.,22.,11.);for x in [5.,11.,17.]{seg(x,6.,x+3.,11.)}}
        Icon::Strip=>{boxy(4.,3.,16.,18.);for x in [8.,16.]{seg(x,3.,x,21.)}for y in [7.,12.,17.]{seg(4.,y,8.,y);seg(16.,y,20.,y)}seg(8.,12.,16.,12.)}
        Icon::Print=>{
            for rad in [3.,6.,9.]{let arc=(0..=16).map(|i|{let a=i as f32*0.19635;(12.+rad*a.cos(),11.-rad*a.sin())}).collect::<Vec<_>>();path(&arc)}
            path(&[(3.,14.),(4.,17.),(6.,20.)]);path(&[(6.,13.),(7.,17.),(10.,21.)]);path(&[(9.,12.),(10.,16.),(12.,19.),(16.,22.)]);path(&[(12.,11.),(13.,15.),(16.,18.),(19.,19.)]);path(&[(15.,11.),(16.,14.),(19.,16.)]);seg(18.,11.,20.,13.);
        }
        Icon::Paper=>{path(&[(5.,21.),(5.,3.),(14.,3.),(19.,8.),(19.,21.),(5.,21.)]);path(&[(13.,3.),(13.,9.),(19.,9.)]);for y in [13.,17.]{seg(8.,y,16.,y)}}
        Icon::Wand=>{path(&[(3.,18.),(14.,7.),(17.,10.),(6.,21.),(3.,18.)]);seg(11.,10.,14.,13.);for(x,y)in[(6.,6.),(18.,4.),(19.,16.)]{seg(x-1.7,y,x+1.7,y);seg(x,y-1.7,x,y+1.7)}}
        Icon::Flame=>{path(&[(5.,9.),(8.,11.),(10.,8.),(10.,2.),(15.,5.),(18.,9.),(19.,14.),(18.,18.),(15.,21.),(9.,21.),(6.,19.),(4.,15.),(5.,9.)]);path(&[(10.,21.),(9.,18.),(10.,15.),(13.,12.),(15.,16.),(15.,19.),(14.,21.)]);}
        Icon::Rocket=>{path(&[(7.,12.),(12.,6.),(16.,4.),(21.,3.),(20.,9.),(18.,12.),(12.,17.),(7.,12.)]);path(&[(8.,11.),(3.,10.),(7.,6.),(12.,6.)]);path(&[(13.,16.),(14.,21.),(18.,17.),(18.,12.)]);ring(15.5,8.5,1.7);seg(7.,17.,3.,21.);seg(5.,15.,3.,17.);seg(9.,19.,7.,21.);}
        Icon::Eye=>{path(&[(2.,12.),(5.,8.),(8.,6.),(12.,5.),(16.,6.),(19.,8.),(22.,12.),(19.,16.),(16.,18.),(12.,19.),(8.,18.),(5.,16.),(2.,12.)]);ring(12.,12.,3.6)}
        Icon::Ghost=>{path(&[(4.,21.),(4.,10.),(5.,6.),(8.,3.),(12.,2.),(16.,3.),(19.,6.),(20.,10.),(20.,21.),(16.,18.),(12.,21.),(8.,18.),(4.,21.)]);seg(9.,9.,9.,12.);seg(15.,9.,15.,12.);}
        Icon::Orbit=>{ring(12.,12.,7.5);path(&[(5.,12.),(1.,17.),(2.,18.),(7.,17.),(14.,14.),(21.,10.),(23.,7.),(22.,6.),(18.,6.)]);}
        Icon::Pulse=>path(&[(1.,12.),(6.,12.),(9.,4.),(14.,20.),(17.,12.),(23.,12.)]),
        Icon::Sliders=>for (y,x) in [(6.,15.),(12.,8.),(18.,13.)]{seg(2.,y,x-2.,y);ring(x,y,2.);seg(x+2.,y,22.,y)},
        Icon::Users=>{ring(9.,8.,3.8);path(&[(2.,21.),(2.,19.),(4.,16.),(7.,15.),(11.,15.),(14.,16.),(16.,19.),(16.,21.)]);path(&[(16.,4.),(19.,6.),(19.,10.),(16.,12.)]);path(&[(18.,15.),(21.,17.),(22.,21.)]);}
        Icon::Rewind|Icon::Forward=>{
            let reverse=if i==Icon::Rewind{-1.}else{1.};
            let points=(0..28).map(|n|{
                let a=std::f32::consts::FRAC_PI_2+n as f32*0.188;
                (12.-reverse*9.8*a.cos(),13.+9.8*a.sin())
            }).collect::<Vec<_>>();
            path(&points);path(&[(12.,0.3),(12.+4.5*reverse,3.7),(12.,7.2)]);
            p.text(pt(12.,13.9),Align2::CENTER_CENTER,"10",bold(s*0.4),col);
        }
        Icon::Lock=>{boxy(4.,10.,16.,11.);path(&[(7.,10.),(7.,6.),(10.,3.),(14.,3.),(17.,6.),(17.,10.)]);}
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Tone { Quiet, Neutral, Primary, Selected, Glass, Danger }
pub fn click_target(ui:&Ui,id:&str,r:Rect)->Response{
    let mut target=r;
    if let Some(top)=ui.stack().iter().find_map(|s|s.tags().get_downcast::<f32>("kinno-toolbar")){
        target.min.y=target.min.y.max(*top);
    }
    let mut response=ui.interact(target,ui.make_persistent_id(id),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    // Keyboard focus should still reveal the entire item, including its top.
    response.rect=r;
    response
}
pub fn hit(ui:&Ui,id:&str,r:Rect,name:&str,selected:Option<bool>)->Response{
    let name=match (id,name){
        ("pause","Play"|"Pause")=>crate::translation::label(name),
        _=>name,
    };
    let response=click_target(ui,id,r);
    response.widget_info(||if let Some(b)=selected{WidgetInfo::selected(WidgetType::SelectableLabel,true,b,name)}else{WidgetInfo::labeled(WidgetType::Button,true,name)});
    crate::focus::register(id,&response);
    if response.gained_focus(){response.scroll_to_me(None)}
    response
}
pub fn button(ui:&Ui,id:&str,r:Rect,name:&str,symbol:Option<Icon>,label:bool,tone:Tone)->Response{
    let name=crate::translation::action(id,name);
    let resp=hit(ui,id,r,name,(tone==Tone::Selected).then_some(true));
    if !ui.is_rect_visible(r){return resp}
    let p=ui.painter();
    let fg=match tone{Tone::Danger=>ERROR,Tone::Primary=>INK,_=>FG};
    // Keep the input target and accessibility bounds generous, even for a compact face.
    let big=r.height()>=52.;
    let material=if label{
        Rect::from_center_size(r.center(),vec2((r.width()-4.).max(1.),(r.height()-4.).clamp(1.,if big{42.}else{38.})))
    }else{Rect::from_center_size(r.center(),Vec2::splat((r.height().min(r.width())-4.).clamp(1.,if big{40.}else{34.})))};
    let curve=if label{8}else{(material.height()*0.5).round() as u8};
    button_face(p,material,&resp,tone,curve);
    if resp.has_focus(){outline(p,material.expand(2.),curve+2)}
    if label{
        let mut font=medium(if big{14.5}else{13.5});
        let mut width=text_width(p,name,font.clone());
        let extra=if symbol.is_some(){if big{25.}else{22.}}else{0.};
        if width+extra+17.>r.width(){
            font.size=13.;width=text_width(p,name,font.clone());
        }
        let x=(r.center().x-(width+extra)*0.5).max(r.left()+7.);
        if let Some(i)=symbol{
            let tint=if tone==Tone::Neutral&&!resp.hovered()&&!resp.has_focus(){rgb(0xe1e1e1)}else{fg};
            icon(p,pos2(x+if big{9.}else{8.},r.center().y),if big{18.}else{16.},tint,i);
        }
        line(p,rect(x+extra,r.top(),r.right()-x-extra-6.,r.height()),name,font,fg);
        if width+extra+14.>r.width(){label_tooltip(resp,name)}else{resp}
    }else{
        if let Some(i)=symbol{
            let size=if matches!(i,Icon::Rewind|Icon::Forward){22.}else if big||tone==Tone::Quiet{19.}else{17.};
            icon(p,material.center(),size,fg,i)
        }
        label_tooltip(resp,name)
    }
}
pub fn toggle(p:&Painter,r:Rect,on:bool){
    let frame=Rect::from_center_size(r.center(),vec2(38.,22.));
    p.rect_filled(frame,11,if on{rgb(0x20d65b)}else{rgb(0x535353)});
    p.circle_filled(frame.center()+vec2(if on{8.}else{-8.},0.),9.,Color32::WHITE);
    if crate::focus::contrast(){p.rect_stroke(frame,11,Stroke::new(1.,FG),StrokeKind::Outside);}
}
