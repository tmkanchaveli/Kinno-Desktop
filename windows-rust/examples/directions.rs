//! Native visual studies, excluded from the shipped binary. Run under an isolated desktop.
use kinno_windows::theme::*;
use eframe::egui::*;
use std::path::PathBuf;
include!(concat!(env!("OUT_DIR"),"/brand.rs"));
fn rgb(h:u32)->Color32{Color32::from_rgb((h>>16)as u8,(h>>8)as u8,h as u8)}
fn panel(p:&Painter,a:Rect,curve:u8,top:Color32,bottom:Color32,border:Color32){
    let ctx=p.ctx();
    let id=Id::new((top,bottom));
    let t=ctx.data(|d|d.get_temp::<TextureHandle>(id)).unwrap_or_else(||{
        let tex=ctx.load_texture("tone",ColorImage::new([1,2],vec![top,bottom]),TextureOptions::LINEAR);
        ctx.data_mut(|d|d.insert_temp(id,tex.clone()));tex
    });
    let uv=Rect::from_min_max(pos2(0.,0.25),pos2(1.,0.75));
    p.add(epaint::RectShape::filled(a,curve,Color32::WHITE).with_texture(t.id(),uv));
    p.rect_stroke(a,curve,Stroke::new(1.,border),StrokeKind::Inside);
}
fn txt(p:&Painter,x:f32,y:f32,s:&str,font:FontId,c:Color32){p.text(pos2(x,y),Align2::LEFT_CENTER,s,font,c);}
fn centre(p:&Painter,a:Rect,s:&str,font:FontId,c:Color32){p.text(a.center(),Align2::CENTER_CENTER,s,font,c);}
fn plain(p:&Painter,a:Rect,r:u8){panel(p,a,r,rgb(0x30343c),rgb(0x20252d),Color32::from_white_alpha(28))}
fn flame(p:&Painter,a:Rect,r:u8){
    let uv=Color32::from_white_alpha(77);
    p.rect_filled(a.translate(vec2(0.,3.)).expand(1.),r,Color32::from_black_alpha(62));
    panel(p,a,r,rgb(0xffad58),rgb(0xff772a),uv);
    p.hline(a.left()+r as f32..=a.right()-r as f32,a.top()+0.6,Stroke::new(0.9,Color32::from_white_alpha(97)));
}
struct Study{frame:usize,requested:bool,out:PathBuf,art:Vec<TextureHandle>,brand:TextureHandle,logos:Vec<TextureHandle>}
impl Study{
    fn new(ctx:&Context)->Self{
        install(ctx);
        let art=[include_bytes!("../../composeApp/src/commonMain/composeResources/drawable/kinno_live_studio.jpg").as_slice(),include_bytes!("../../composeApp/src/commonMain/composeResources/drawable/kinno_sports_arena.jpg"),include_bytes!("../../composeApp/src/commonMain/composeResources/drawable/kinno_sports_stadium.png")].iter().map(|a|texture(ctx,"scene",a).unwrap()).collect();
        let logos=kinno_windows::labels::NETWORKS.iter().map(|(id,_)|texture(ctx,"network",vector(&id.to_string(),4)).unwrap()).collect();
        Self{frame:0,requested:false,out:std::env::args_os().nth(1).unwrap().into(),art,brand:texture(ctx,"word",vector("word",4)).unwrap(),logos}
    }
    fn home(&self,p:&Painter,a:usize){
        let warm=rgb(0xff9450);let white=rgb(0xfffaf2);let faint=Color32::from_white_alpha(32);
        let dark=rgb(0x0b0d11);let w=1240.;let side=62.;
        p.rect_filled(rect(0.,0.,w,820.),0,dark);
        cover(p,&self.art[0],rect(0.,0.,w,515.),0);
        fade(p,rect(0.,0.,w*0.77,515.),dark,CLEAR,false);
        fade(p,rect(0.,215.,w,308.),CLEAR,dark,true);
        fade(p,rect(0.,0.,w,116.),Color32::from_black_alpha(175),CLEAR,true);
        p.image(self.brand.id(),rect(side,23.,112.,40.),rect(0.,0.,1.,1.),FG);
        if a==1{panel(p,rect(455.,16.,330.,54.),27,Color32::from_rgba_unmultiplied(29,34,41,220),Color32::from_rgba_unmultiplied(13,14,18,217),faint)}
        for (i,name)in ["Home","Live TV","Sports"].iter().enumerate(){
            let r=rect(461.+i as f32*106.,22.,106.,42.);
            if i==0{match a{
                1=>panel(p,r,21,Color32::from_rgb(194,83,14),Color32::from_rgb(140,50,9),Color32::from_rgb(232,121,61)),
                0=>{p.hline(r.left()+33.0..=r.right()-33.,r.bottom()-2.,Stroke::new(2.,warm));}
                _=>{p.circle_filled(r.left_center()+vec2(18.,0.),3.,warm);}
            }}
            centre(p,r,name,medium(16.),if i>0&&a!=1{DIM}else{white})
        }
        for (i,ico)in [Icon::Profile,Icon::Library,Icon::Search,Icon::Settings].iter().enumerate(){
            let c=pos2(w-side-22.-(3-i)as f32*51.,43.);
            if a==1{panel(p,Rect::from_center_size(c,vec2(42.,42.)),21,Color32::from_rgba_unmultiplied(34,34,42,219),Color32::from_black_alpha(156),faint)}
            if i==0&&a==1{p.circle_filled(c,13.,rgb(0x863a26));p.text(c,Align2::CENTER_CENTER,"A",medium(15.),white);}
            else{icon(p,c,22.,white,*ico)}
        }
        let label="Signal at Midnight";
        match a{
            0=>{
                txt(p,side,234.,"Signal at Midnight",bold(61.),white);
                txt(p,side,288.,"2026    ·    Documentary    ·    Series",medium(16.),DIM);
                txt(p,side,336.,"A camera operator follows a strange signal across the city.",body(18.),FG);
                let r=rect(side,391.,212.,54.);
                p.rect_filled(r,12,white);
                icon(p,r.left_center()+vec2(32.,0.),22.,dark,Icon::Play);
                txt(p,side+53.,418.,"Resume S1 E2",medium(18.),dark);
                let r=rect(side+224.,391.,144.,54.);plain(p,r,12);
                icon(p,r.left_center()+vec2(32.,0.),21.,white,Icon::Info);
                txt(p,r.left()+54.,418.,"Details",medium(17.),white);
            }
            1=>{
                txt(p,side,200.,"DOCUMENTARY",medium(13.),warm);
                txt(p,side+124.,200.,"Series     /     2026",medium(14.),FG);
                txt(p,side-2.,262.,label,bold(59.),white);
                txt(p,side,324.,"At the end of a night shift, a camera operator follows",body(18.),FG);
                txt(p,side,348.,"a strange transmission across the city.",body(18.),FG);
                let r=rect(side,390.,208.,53.);flame(p,r,27);
                icon(p,r.left_center()+vec2(31.,0.),23.,dark,Icon::Play);
                txt(p,side+53.,416.,"Resume S1 E2",bold(17.),dark);
                let r=rect(side+222.,390.,147.,53.);plain(p,r,27);
                icon(p,r.left_center()+vec2(34.,0.),20.,white,Icon::Info);
                txt(p,r.left()+56.,416.,"Details",medium(17.),white);
            }
            _=>{
                txt(p,side,192.,label,bold(53.),white);
                txt(p,side,246.,"Series    ·    Documentary    ·    2026",body(16.),DIM);
                txt(p,side,290.,"A camera operator follows a strange signal across the city.",body(17.),FG);
                let r=rect(side,352.,466.,84.);plain(p,r,18);
                let c=r.left_center()+vec2(44.,0.);
                flame(p,Rect::from_center_size(c,vec2(54.,54.)),27);icon(p,c,26.,dark,Icon::Play);
                txt(p,side+90.,378.,"Resume    ·    S1 E2   Night shift",medium(16.),white);
                p.rect_filled(rect(side+90.,405.,143.,3.),2,LINE);p.rect_filled(rect(side+90.,405.,24.,3.),2,warm);
                txt(p,side+243.,406.,"4 min left",body(13.),DIM);
                p.vline(side+349.,369.0..=420.,Stroke::new(1.,faint));
                txt(p,side+372.,394.,"Details",medium(16.),white);icon(p,pos2(side+441.,394.),16.,DIM,Icon::Next)
            }
        }
        for i in 0..2{
            let c=pos2(if i==0{w-side-190.}else{w-side-22.},416.);
            let r=Rect::from_center_size(c,vec2(43.,43.));plain(p,r,22);
            let s=if i==0{-1.}else{1.};p.add(Shape::line(vec![c+vec2(-3.*s,-6.),c+vec2(3.*s,0.),c+vec2(-3.*s,6.)],Stroke::new(2.,FG)));
        }
        if a==0{centre(p,rect(w-side-161.,394.,110.,44.),"01   /   08",medium(15.),white)}
        else{for i in 0..8{p.rect_filled(rect(w-side-157.+i as f32*12.+if i>0{12.}else{0.},414.,if i==0{19.}else{5.},5.),3,if i==0{warm}else{Color32::from_white_alpha(103)});}}
        txt(p,side,500.,"Continue Watching",bold(24.),white);
        for (i,(label,meta)) in [("Signal at Midnight","S1 E2    ·    4 min left"),("After the final whistle","3 min left"),("A Signal at the Edge of the Horizon","S1 E1    ·    2 min left"),("Side street","S1 E1    ·    2 min left")].iter().enumerate(){
            let r=rect(side+i as f32*283.,531.,267.,151.);
            cover(p,&self.art[i%3],r,13);
            let clipped=p.with_clip_rect(r);
            fade(&clipped,rect(r.left(),r.top()+48.,267.,104.),CLEAR,Color32::from_black_alpha(252),true);
            p.rect_stroke(r,12,Stroke::new(1.,faint),StrokeKind::Inside);
            let x=r.left()+14.;
            if a==1{
                let c=pos2(x+11.,r.top()+25.);p.circle_filled(c,14.,Color32::from_black_alpha(139));p.circle_stroke(c,14.,Stroke::new(1.,faint));icon(p,c,14.,Color32::WHITE,Icon::Play);
            }
            line(p,rect(x,610.,239.,26.),label,medium(17.),white);
            txt(p,x,648.,meta,body(13.5),FG);
            p.rect_filled(rect(x,669.,239.,3.),2,Color32::from_white_alpha(88));p.rect_filled(rect(x,669.,27.+i as f32*36.,3.),2,warm);
        }
        txt(p,side,726.,"Networks",bold(24.),white);
        icon(p,pos2(1099.,726.),17.,DIM,Icon::Grid);txt(p,1118.,726.,"Browse",medium(15.),FG);
        for (i,logo)in self.logos.iter().take(8).enumerate(){
            let r=rect(side+i as f32*141.,757.,132.,43.);
            if i==0{panel(p,r,12,rgb(0x66361f),rgb(0x34221b),warm)}else{plain(p,r,12)}
            p.image(logo.id(),Rect::from_center_size(r.center(),logo.size_vec2()),rect(0.,0.,1.,1.),Color32::WHITE);
        }
    }

    fn settings(&self,p:&Painter,a:usize){
        let warm=rgb(0xff9954);let paper=rgb(0x191e25);let dark=rgb(0x0b0e13);
        let linecol=Color32::from_white_alpha(25);
        p.rect_filled(rect(0.,0.,1240.,820.),0,dark);
        let left=if a==1{310.}else{300.};
        let menu=[("Quick settings",Icon::Grid),("Audio & captions",Icon::Cc),("Playback",Icon::Play),("Home & library",Icon::Home),("Sources",Icon::Folder),("Services",Icon::Party),("This PC",Icon::Live)];
        let rows=[("Subtitle language","For new videos","English"),("Audio language","For new videos","English"),("Play next episode","When this episode ends","Off"),("Source selection","When you press Play","Ask me"),("Live TV","Show in navigation","On"),("Sports","Show in navigation","On")];
        if a==1{
            p.rect_filled(rect(0.,0.,left,820.),0,rgb(0x12161d));
            p.vline(left,0.0..=820.,Stroke::new(1.,linecol));
        }
        let back=rect(35.,35.,42.,42.);
        plain(p,back,21);icon(p,back.center(),20.,FG,Icon::Back);
        txt(p,91.,56.,"Settings",bold(30.),FG);
        if a==2{
            for (i,(label,_)) in menu.iter().enumerate(){
                let r=rect(41.+i as f32*166.,110.,161.,42.);
                if i==0{p.rect_filled(r,21,ACTIVE);}
                centre(p,r,label,medium(16.),if i==0{FOCUS}else{DIM});
            }
        }else{
            let y=if a==0{156.}else{204.};
            for (i,(label,ico)) in menu.iter().enumerate(){
                let r=rect(25.,y+i as f32*56.,260.,48.);
                let text=if i==0{FG}else{DIM};
                if i==0{
                    if a==0{p.rect_filled(r,9,PANEL);}
                    else{panel(p,r,12,rgb(0x392820),rgb(0x30231f),Color32::from_rgba_unmultiplied(235,140,64,54));}
                    p.rect_filled(rect(r.left()+1.,r.top()+13.,3.,22.),2,warm);
                }
                icon(p,r.left_center()+vec2(27.,0.),20.,if i==0{warm}else{DIM},*ico);
                txt(p,75.,r.center().y,label,medium(16.),text);
            }
        }
        let search=match a{0=>rect(324.,30.,647.,49.),1=>rect(25.,112.,260.,46.),_=>rect(450.,30.,477.,49.)};
        panel(p,search,12,paper,paper,if a==1{Color32::from_white_alpha(58)}else{linecol});
        icon(p,search.left_center()+vec2(23.,0.),19.,DIM,Icon::Search);
        txt(p,search.left()+42.,search.center().y,"Search settings",body(15.),DIM);
        let key=Rect::from_center_size(search.right_center()-vec2(36.,0.),vec2(50.,24.));
        p.rect_stroke(key,6,Stroke::new(1.,LINE),StrokeKind::Inside);
        centre(p,key,"Ctrl  F",medium(12.),DIM);
        let c=if a==1{pos2(54.,751.)}else{pos2(1071.,55.)};
        p.circle_filled(c,20.,rgb(0x76371c));p.text(c,Align2::CENTER_CENTER,"A",medium(18.),FG);
        txt(p,c.x+34.,c.y-10.,"Alex",medium(16.),FG);txt(p,c.x+34.,c.y+11.,"Profile",body(14.),DIM);
        if a==2{
            txt(p,57.,242.,"Quick settings",bold(40.),FG);
            for (i,(label,detail,value)) in rows.iter().enumerate(){
                let r=rect(57.+(i%3)as f32*380.,306.+(i/3)as f32*193.,360.,172.);
                plain(p,r,18);
                txt(p,r.left()+23.,r.top()+35.,label,medium(20.),FG);
                txt(p,r.left()+23.,r.top()+67.,detail,body(15.),DIM);
                if i==2||i>3{toggle(p,rect(r.left()+23.,r.top()+111.,45.,35.),*value=="On")}
                else{
                    txt(p,r.left()+23.,r.top()+127.,value,bold(23.),warm);
                    icon(p,r.right_bottom()-vec2(32.,45.),20.,FG,Icon::Next);
                    if i<2{icon(p,r.right_top()+vec2(-30.,33.),20.,DIM,Icon::Retry);}
                }
            }
        }else{
            let x=left+if a==0{22.}else{58.};
            txt(p,x,if a==1{68.}else{160.},"Quick settings",bold(35.),FG);
            if a==1{
                let r=rect(950.,46.,225.,44.);plain(p,r,22);
                icon(p,r.left_center()+vec2(23.,0.),17.,warm,Icon::Retry);
                txt(p,r.left()+42.,68.,"Review 2 changes",medium(15.),FG);
            }
            for (j,title)in ["Watching","Navigation"].iter().enumerate(){
                let top=if a==0{222.+j as f32*349.}else{143.+j as f32*382.};
                txt(p,x,top,title,medium(17.),if a==1{FG}else{DIM});
                let count=if j==0{4}else{2};let height=if a==1{80.}else{73.};
                let group=rect(x,top+29.,1180.-x,count as f32*height);
                if a==1{p.rect_filled(group,16,rgb(0x161a21));p.rect_stroke(group,16,Stroke::new(1.,linecol),StrokeKind::Inside);}
                for k in 0..count{
                    let i=j*4+k;let (label,detail,value)=rows[i];let y=group.top()+(k as f32+0.5)*height;
                    let x=x+if a==1{22.}else{0.};
                    if k>0{p.hline(x..=group.right()-21.,y-height/2.,Stroke::new(1.,linecol));}
                    txt(p,x,y-11.,label,medium(17.),FG);txt(p,x,y+13.,detail,body(14.5),DIM);
                    let end=group.right()-24.;
                    if i==2||i>3{toggle(p,rect(end-44.,y-22.,44.,44.),value=="On")}
                    else{
                        let r=rect(end-143.,y-20.,143.,40.);
                        if a==1{plain(p,r,11);}
                        txt(p,r.left()+16.,y,value,medium(15.),if a==1{FG}else{warm});
                        icon(p,r.right_center()-vec2(21.,0.),17.,DIM,if a==1{Icon::Down}else{Icon::Next});
                        if i<2{
                            if a==1{p.circle_filled(pos2(r.left()-28.,y),18.,rgb(0x222731));}
                            icon(p,pos2(r.left()-28.,y),17.,DIM,Icon::Retry);
                        }
                    }
                }
            }
        }
    }
}
impl eframe::App for Study{
    fn update(&mut self,ctx:&Context,_:&mut eframe::Frame){
        let files=["a-home","b-home","c-home","a-settings","b-settings","c-settings"];
        for event in ctx.input(|i|i.events.clone()){
            if let Event::Screenshot{image,..}=event{
                let file=self.out.join(format!("{}.png",files[self.frame]));
                let bytes:Vec<_>=image.pixels.iter().flat_map(|p|p.to_array()).collect();
                image::save_buffer(file,&bytes,image.width()as u32,image.height()as u32,image::ColorType::Rgba8).unwrap();
                self.frame+=1;self.requested=false;
            }
        }
        if self.frame==files.len(){ctx.send_viewport_cmd(ViewportCommand::Close);return}
        CentralPanel::default().frame(Frame::NONE).show(ctx,|ui|{
            let p=ui.painter();
            if self.frame<3{self.home(p,self.frame)}else{self.settings(p,self.frame-3)}
        });
        ctx.request_repaint();
        if !self.requested{
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));self.requested=true
        }
    }
}
fn main(){
    let options=eframe::NativeOptions{viewport:ViewportBuilder::default().with_inner_size([1240.,820.]),persist_window:false,..Default::default()};
    eframe::run_native("Kinno · Directions",options,Box::new(|cc|Ok(Box::new(Study::new(&cc.egui_ctx))))).unwrap();
}
