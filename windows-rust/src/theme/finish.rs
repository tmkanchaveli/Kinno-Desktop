use super::*;

pub const fn rgb(value:u32)->Color32{
    Color32::from_rgb((value>>16)as u8,(value>>8)as u8,value as u8)
}
pub const INK:Color32=rgb(0x1c1007);
pub const SECTION:Color32=rgb(0x171b22);
pub const SIDE:Color32=rgb(0x11151c);
pub const MUTED:Color32=rgb(0x929eae);
pub const HAIRLINE:Color32=Color32::from_rgba_premultiplied(24,24,24,24);
/// Two texels, linear sampling. Only finite palette pairs belong in this cache.
/// Rounded artwork and overlays use identical silhouettes.
pub fn finish(p:&Painter,r:Rect,curve:u8,top:Color32,bottom:Color32,border:Color32){
    if !r.intersects(p.clip_rect()){return}
    let id=Id::new(("surface",top,bottom));
    let t=p.ctx().data(|d|d.get_temp::<TextureHandle>(id)).unwrap_or_else(||{
        let tex=p.ctx().load_texture("material",ColorImage::new([1,2],vec![top,bottom]),TextureOptions::LINEAR);
        p.ctx().data_mut(|d|d.insert_temp(id,tex.clone()));
        tex
    });
    let uv=Rect::from_min_max(pos2(0.,0.25),pos2(1.,0.75));
    p.add(egui::epaint::RectShape::filled(r,curve,Color32::WHITE).with_texture(t.id(),uv));
    if border!=CLEAR{p.rect_stroke(r,curve,Stroke::new(1.,border),StrokeKind::Inside);}
}
pub fn raised(p:&Painter,r:Rect,curve:u8){
    finish(p,r,curve,rgb(0x303946),rgb(0x262d38),Color32::from_white_alpha(24))
}
pub fn smoke(p:&Painter,r:Rect,curve:u8){
    finish(p,r,curve,Color32::from_rgba_unmultiplied(30,36,45,226),Color32::from_rgba_unmultiplied(19,24,31,216),Color32::from_white_alpha(31))
}
pub fn flame(p:&Painter,r:Rect,curve:u8){
    p.rect_filled(r.translate(vec2(0.,2.)),curve,Color32::from_black_alpha(62));
    finish(p,r,curve,rgb(0xffb357),rgb(0xff862e),Color32::from_white_alpha(51));
}
pub fn selected(p:&Painter,r:Rect,curve:u8){
    finish(p,r,curve,rgb(0x61371f),rgb(0x482919),Color32::from_rgba_unmultiplied(255,162,90,175))
}
pub fn hover(p:&Painter,r:Rect,curve:u8,response:&Response){
    if response.is_pointer_button_down_on(){p.rect_filled(r,curve,Color32::from_black_alpha(42));}
    else if response.hovered(){p.rect_filled(r,curve,Color32::from_white_alpha(26));}
}
pub fn press(r:Rect,resp:&Response)->Rect{
    if resp.is_pointer_button_down_on()&&resp.ctx.style().animation_time>0.{
        r.shrink(1.)
    }else{r}
}
pub fn button_face(p:&Painter,r:Rect,resp:&Response,tone:Tone,curve:u8){
    let r=press(r,resp);
    match tone{
        Tone::Primary=>flame(p,r,curve),
        Tone::Neutral=>raised(p,r,curve),
        Tone::Glass=>smoke(p,r,curve),
        Tone::Selected=>selected(p,r,curve),
        Tone::Quiet=>if resp.hovered()||resp.is_pointer_button_down_on(){p.rect_filled(r,curve,Color32::from_white_alpha(13));},
        Tone::Danger=>finish(p,r,curve,rgb(0x512220),rgb(0x381c1d),Color32::from_rgba_unmultiplied(255,130,110,72)),
    }
    hover(p,r,curve,resp);
    if resp.hovered()&&!resp.is_pointer_button_down_on()&&tone!=Tone::Quiet{
        p.rect_stroke(r,curve,Stroke::new(1.,Color32::from_white_alpha(66)),StrokeKind::Inside);
    }
}
include!(concat!(env!("OUT_DIR"),"/brand.rs"));
#[derive(Default)]
pub struct Brand{
    cached:std::cell::RefCell<std::collections::HashMap<(String,u8),TextureHandle>>,
}
impl Brand{
    pub fn new(ctx:&Context)->Self{
        let brand=Self::default();
        let _=brand.image(ctx,"word",1.);
        let _=brand.image(ctx,"mark",1.);
        brand
    }
    fn image(&self,ctx:&Context,key:&str,multiplier:f32)->TextureHandle{
        if key=="tmdb"{
            const TMDB:&[u8]=include_bytes!("../../../composeApp/src/commonMain/composeResources/drawable/rating_tmdb.png");
            return self.cached.borrow_mut().entry((key.into(),0)).or_insert_with(||texture(ctx,"TMDB",TMDB).expect("validated image")).clone()
        }
        if key=="wetrakr"{
            const WT:&[u8]=include_bytes!("../../../composeApp/src/commonMain/composeResources/drawable/wetrakr_logo.png");
            return self.cached.borrow_mut().entry((key.into(),0)).or_insert_with(||texture(ctx,"WeTrakr",WT).expect("validated image")).clone()
        }
        if key=="jellyfin"{
            const JELLY:&[u8]=include_bytes!("../../../composeApp/src/commonMain/composeResources/drawable/jellyfin_logo.png");
            return self.cached.borrow_mut().entry((key.into(),0)).or_insert_with(||texture(ctx,"Jellyfin",JELLY).expect("validated image")).clone()
        }
        let desired=ctx.pixels_per_point()*multiplier*4.;
        let index=[4,5,6,7,8,10,12,16].into_iter().find(|&n|n as f32>=desired-0.01).unwrap_or(16);
        self.cached.borrow_mut().entry((key.into(),index)).or_insert_with(||texture(ctx,"Kinno vector",vector(key,index)).expect("validated vector")).clone()
    }
    /// Indeterminate activity, independent of how much media is buffered.
    pub fn loading(&self,p:&Painter,c:Pos2,scale:f32){
        let track=Rect::from_center_size(c+vec2(0.,-29.*scale),vec2(208.,6.)*scale);
        let word=Rect::from_center_size(c-vec2(0.,79.*scale),vec2(167.,59.)*scale);
        if !p.clip_rect().intersects(track.union(word)){return}
        self.paint_key(p,word,"word");
        let moving=p.ctx().style().animation_time>0.;
        let phase=if moving{
            p.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            p.ctx().input(|i|i.time%2.) as f32*std::f32::consts::PI
        }else{std::f32::consts::FRAC_PI_2};
        let span=track.width()*(0.43+0.10*phase.sin().abs());
        let x=track.left()+(track.width()-span)*(0.5-0.5*phase.cos());
        let band=rect(x,track.top(),span,track.height());
        let radius=band.height()*0.5;
        p.rect_filled(track,4,Color32::from_white_alpha(36));
        let a=rgb(0xffedd0);
        let b=rgb(0xff852e);
        fade(p,band.shrink2(vec2(radius,0.)),a,b,false);
        p.circle_filled(band.left_center()+vec2(radius,0.),radius,a);
        p.circle_filled(band.right_center()-vec2(radius,0.),radius,b);
    }
    pub fn paint(&self,p:&Painter,r:Rect){
        let key=if r.width()>=95.{"word"}else{"mark"};
        self.paint_key(p,r,key);
    }
    pub fn paint_key(&self,p:&Painter,r:Rect,key:&str){
        if !r.intersects(p.clip_rect()){return}
        let base=match key{"word"=>40.,"mark"=>36.,"emby"|"anilist"|"publicmetadb"|"trakt"|"simkl"|"mdblist"=>42.,_=>26.};
        let tex=self.image(p.ctx(),key,r.height()/base);
        let size=tex.size_vec2();
        let scale=(r.width()/size.x).min(r.height()/size.y);
        let pixels=p.ctx().pixels_per_point();
        let snapped=(size*scale*pixels).round()/pixels;
        let min=((r.center()-snapped*0.5).to_vec2()*pixels).round().to_pos2()/pixels;
        p.image(tex.id(),Rect::from_min_size(min,snapped),Rect::from_min_max(Pos2::ZERO,pos2(1.,1.)),Color32::WHITE);
    }
}