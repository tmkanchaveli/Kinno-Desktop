use eframe::egui::*;
use kinno_windows::{focus,theme::*,translation};

#[derive(Clone,Copy)]
pub struct Bounds{pub w:f32,pub h:f32,pub side:f32,pub end:f32}
impl Bounds{
    pub fn get(ui:&Ui)->Self{
        let w=ui.max_rect().width();let h=ui.max_rect().height();
        let side=if w>=800.{(w*0.055).min(92.)}else if w<470.{12.}else{20.};
        Self{w,h,side,end:w-side}
    }
    /// Media canvases bleed behind the toolbar and use a narrow rail gutter.
    pub fn media(ui:&Ui)->Self{
        let b=Self::get(ui);
        let side=if b.w<600.{12.}else{18.};
        Self{side,end:b.w-side,..b}
    }
    pub fn inner(self)->f32{self.end-self.side}
    pub fn body(self,top:f32)->Rect{rect(self.side-4.,top,self.inner()+8.,self.h-top-6.)}
}
/// egui 0.33 exposes the pan gesture and drag handle as unnamed controls.
/// Keep the gestures themselves out of the reading order. Provide one
/// named scroll bar with working range actions for each overflowing axis.
pub fn scroll_access<T>(ui:&Ui,mut out:scroll_area::ScrollAreaOutput<T>,axis:usize)->T{
    use accesskit::{Action,ActionData};
    let ctx=ui.ctx();
    ctx.accesskit_node_builder(out.id.with("area"),|node|node.set_hidden());
    let bar=out.id.with(axis);
    let extent=out.inner_rect.size()[axis];
    let limit=(out.content_size[axis]-extent).max(0.);
    let current=out.state.offset[axis];
    let mut target=None;
    let bounds=out.inner_rect.intersect(ui.clip_rect());
    if limit>=1.&&ui.is_enabled()&&bounds.is_positive(){
        let title=if axis==0{"Scroll row"}else{"Scroll page"};
        ctx.accesskit_node_builder(bar,|node|{
            node.set_role(accesskit::Role::ScrollBar);
            // The horizontal range has no painted thumb. Expose its visible
            // viewport to Windows, and never expose rows behind the menu.
            if axis==0{
                node.set_bounds(accesskit::Rect{x0:bounds.left().into(),y0:bounds.top().into(),x1:bounds.right().into(),y1:bounds.bottom().into()});
            }
            node.set_label(title);
            node.set_min_numeric_value(0.);
            node.set_max_numeric_value(limit as f64);
            node.set_numeric_value(current.clamp(0.,limit) as f64);
            node.set_numeric_value_step(44.);
            node.set_numeric_value_jump(extent as f64);
            node.remove_action(Action::Click);
            node.add_action(Action::SetValue);
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        });
        ui.input(|i|{
            let step=i.num_accesskit_action_requests(bar,Action::Increment)as f32-i.num_accesskit_action_requests(bar,Action::Decrement)as f32;
            if step!=0.{target=Some(current+step*44.)}
            for req in i.accesskit_action_requests(bar,Action::SetValue){
                if let Some(ActionData::NumericValue(n))=req.data&&n.is_finite(){target=Some(n as f32)}
            }
        });
    }else{ctx.accesskit_node_builder(bar,|node|node.set_hidden());}
    if let Some(n)=target{
        out.state.offset[axis]=n.clamp(0.,limit);
        out.state.store(ctx,out.id);
        ctx.request_repaint()
    }
    out.inner
}
pub fn vertical_offset(ui:&Ui,id:&str)->f32{
    let list=ui.id().with(Id::new(id)).with(Id::new("list"));
    scroll_area::State::load(ui.ctx(),list).map_or(0.,|s|s.offset.y)
}
pub fn vertical<T>(ui:&mut Ui,id:&str,area:Rect,f:impl FnOnce(&mut Ui)->T)->T{
    let mut sub=ui.new_child(UiBuilder::new().id_salt(id).max_rect(area).layout(Layout::top_down(Align::Min)));
    sub.set_clip_rect(area.intersect(ui.clip_rect()));
    let out=ScrollArea::vertical().id_salt("list").auto_shrink([false,false]).min_scrolled_height(1.).max_height(area.height()).show(&mut sub,|ui|{
        ui.set_width((area.width()-9.).max(1.));
        ui.spacing_mut().item_spacing.y=0.;
        f(ui)
    });scroll_access(&sub,out,1)
}
pub fn horizontal<T>(ui:&mut Ui,id:&str,area:Rect,f:impl FnOnce(&mut Ui)->T)->T{
    let mut sub=ui.new_child(UiBuilder::new().id_salt(id).max_rect(area).layout(Layout::left_to_right(Align::Min)));
    sub.set_clip_rect(area.intersect(ui.clip_rect()));
    // egui consumes both axes for the innermost scroll area. The parent
    // page must still reveal the row when an item inside it gains focus.
    focus::take_reveal();
    let out=ScrollArea::horizontal().id_salt("rail").auto_shrink([false,false]).min_scrolled_width(1.).max_width(area.width())
      .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
      .show(&mut sub,|ui|{
          ui.spacing_mut().item_spacing.x=0.;
          let inner=f(ui);
          row_arrows(ui,id,area);
          inner
      });
    if focus::take_reveal(){ui.scroll_to_rect(area,None)}
    scroll_access(&sub,out,0)
}

/// Paint after the cards so a click on the chevron belongs to the row.
/// The overlay consumes no layout space and follows the viewport during a pan.
fn row_arrows(ui: &Ui, id: &str, area: Rect) {
    if !ui.is_enabled() || !ui.is_rect_visible(area) { return }
    let content = ui.min_rect();
    let landing = ui.id().with("page-landing");
    if let Some((edge, expires, source, forward)) = ui.data(|m|m.get_temp::<(f32, f64, Id, bool)>(landing)) {
        let arrived = (content.left()-edge).abs()<1.;
        let cancelled = ui.input(|i|i.time>expires) || ui.memory(|m|m.focused().is_some_and(|id|id!=source));
        if arrived || cancelled {
            ui.data_mut(|m|m.remove::<(f32, f64, Id, bool)>(landing));
            if arrived && !cancelled { focus::land_on_page(ui.ctx(), area, forward); }
        }
    }
    if !ui.rect_contains_pointer(area) { return }
    let compact = area.height() < 80.;
    let size = if compact { 36. } else { 44. };
    let height = content.height().min(area.height());
    let y = area.top() + if compact { 23. } else if height>220. { height*0.4 } else { height*0.46 };
    let inset = size * 0.5 + if compact { 2. } else { 6. };
    for (side, remaining, x, sign, glyph, label) in [
        ("previous", area.left()-content.left(), area.left()+inset, 1., Icon::Previous, "Previous"),
        ("next", content.right()-area.right(), area.right()-inset, -1., Icon::Next, "Next"),
    ] {
        if remaining < 1. { continue }
        let center = pos2(x,y);
        let target = Rect::from_center_size(center,Vec2::splat(size));
        if !ui.clip_rect().contains_rect(target) { continue }
        let response = hit(ui,&format!("row-{side}-{id}"),target,translation::label(label),None);
        let down = response.is_pointer_button_down_on();
        let radius = if compact { 15. } else { 20. } - if down { 1.5 } else { 0. };
        let p = ui.painter();
        let alpha = if focus::contrast() || down { 255 } else if response.hovered() { 225 } else { 175 };
        p.circle_filled(center,radius,Color32::from_black_alpha(alpha));
        if response.has_focus() || focus::contrast() {
            p.circle_stroke(center,radius,Stroke::new(1.5,FOCUS));
        }
        icon(p,center,if compact { 16. } else { 20. },FG,glyph);
        if response.clicked() {
            let step = (area.width()*0.84).min(remaining);
            let expires = ui.input(|i|i.time)+0.5;
            ui.data_mut(|m|m.insert_temp(landing,(content.left()+sign*step, expires, response.id, sign<0.)));
            let duration = if ui.style().animation_time>0. { 0.15 } else { 0. };
            ui.scroll_with_delta_animation(vec2(sign*step,0.),style::ScrollAnimation::duration(duration));
        }
    }
}
pub fn slot(ui:&mut Ui,h:f32)->Rect{
    let (r,_)=ui.allocate_exact_size(vec2(ui.available_width(),h),Sense::hover());
    r.shrink2(vec2(4.,0.))
}
pub fn click(ui:&Ui,id:&str,r:Rect,name:&str,symbol:Icon,label:bool,tone:Tone)->bool{
    button(ui,id,r,name,Some(symbol),label,tone).clicked()
}
pub fn text_button(ui:&Ui,id:&str,r:Rect,name:&str,tone:Tone)->bool{
    button(ui,id,r,name,None,true,tone).clicked()
}
/// Supply context for custom-painted text without creating another tab stop.
pub fn describe(ui:&Ui,r:Rect,text:&str,heading:bool){
    if text.is_empty()||!ui.is_enabled()||!ui.is_rect_visible(r){return}
    let id=ui.make_persistent_id(("description",r.min.x.to_bits(),r.min.y.to_bits()));
    ui.ctx().accesskit_node_builder(id,|node|{
        if heading{
            node.set_role(accesskit::Role::Heading);
            node.set_label(text);node.set_level(1);
        }else{
            node.set_role(accesskit::Role::Label);
            node.set_value(text);
        }
        node.set_bounds(accesskit::Rect{x0:r.left().into(),y0:r.top().into(),x1:r.right().into(),y1:r.bottom().into()});
    });
}
pub fn name_field(resp:&Response,label:&str){
    resp.ctx.accesskit_node_builder(resp.id,|node|node.set_label(label));
}
pub fn head(ui:&Ui,title:&str,right:Option<&str>)->bool{
    let b=Bounds::get(ui);
    let clicked=click(ui,"back",rect(b.side,18.,44.,44.),"Back",Icon::Back,false,Tone::Neutral);
    let limit=if right.is_some(){(b.inner()*0.36).min(250.)}else{0.};
    describe(ui,rect(b.side+56.,14.,b.inner()-limit-56.,52.),title,true);
    line(ui.painter(),rect(b.side+56.,14.,b.inner()-limit-56.,52.),title,bold(if b.w<520.{25.}else{30.}),FG);
    if let Some(text)=right{
        let width=text_width(ui.painter(),text,medium(15.)).min(limit-8.);
        line(ui.painter(),rect(b.end-width,20.,width+1.,40.),text,medium(15.),DIM);
    }
    clicked
}
pub fn row(ui:&Ui,id:&str,r:Rect,title:&str,detail:&str,symbol:Option<Icon>,selected:Option<bool>)->Response{
    // Other rows can carry arbitrary media, provider and profile names.
    let title=match id{
        "cloud-library"|"item-details"|"comments"|"genre-all"|"next-episode"|"content-guide"|
        "chapters"|"episodes"|"speed"|"pip"|"sub-off"|"about-privacy"=>translation::label(title),
        _=>title,
    };
    let label=if detail.is_empty(){title.into()}else{format!("{title}, {detail}")};
    let resp=hit(ui,id,r,&label,selected);
    let p=ui.painter();
    let on=selected==Some(true);
    if resp.hovered()||resp.has_focus()||on{
        p.rect_filled(r.shrink(1.),8,if on{ACTIVE}else if resp.hovered(){HOVER}else{PANEL});
    }else{p.hline(r.left()+12.0..=r.right()-12.,r.bottom()-0.5,Stroke::new(1.,LINE));}
    if resp.has_focus(){outline(p,r,10)}
    let mut x=r.left()+13.;
    if let Some(sym)=symbol{icon(p,r.left_center()+vec2(24.,0.),17.,FG,sym);x+=32.;}
    let padding=if selected==Some(false){12.}else{44.};
    let width=r.right()-x-padding;
    if !detail.is_empty()&&r.height()>=76.{
        let color=if focus::contrast(){Color32::WHITE}else{DIM};
        let size=text_size(p,detail,body(14.),width.max(1.),128);
        let top=r.center().y-(size.y+28.)*0.5;
        line(p,rect(x,top,width,24.),title,medium(14.),FG);
        paragraph(&p.with_clip_rect(p.clip_rect().intersect(r)),rect(x,top+28.,width,size.y),detail,body(14.),color,128);
    }else{
        let y=r.center().y;
        line(p,rect(x,y-if detail.is_empty(){14.}else{25.},width,28.),title,medium(14.),FG);
        if !detail.is_empty(){line(p,rect(x,y+2.,width,23.),detail,body(14.),DIM)}
    }
    if on||selected.is_none(){icon(p,r.right_center()-vec2(22.,0.),16.,if on{FG}else{DIM},if on{Icon::Check}else{Icon::Next})}
    resp
}
pub fn caption(ui:&mut Ui,text:&str){
    let r=slot(ui,44.);describe(ui,r,text,false);line(ui.painter(),r,text,medium(16.),DIM);
}
pub fn note(ui:&mut Ui,text:&str,color:Color32){
    if translation::native_text::needs_shaping(text){
        let w=(ui.available_width()-12.).max(1.);
        let size=text_size(ui.painter(),text,body(15.),w,128);
        let r=slot(ui,size.y+18.);describe(ui,r,text,false);
        paragraph(ui.painter(),rect(r.left()+2.,r.top()+9.,w,size.y),text,body(15.),color,128);
        return
    }
    let job=eframe::egui::text::LayoutJob::simple(text.into(),body(15.),color,(ui.available_width()-12.).max(1.));
    let galley=ui.painter().layout_job(job);
    let r=slot(ui,galley.size().y+18.);describe(ui,r,text,false);ui.painter().galley(r.min+vec2(2.,9.),galley,color);
}
pub fn edit_line(ui:&mut Ui,id:&str,r:Rect,text:&mut String,hint:&str,search:bool,secret:bool)->Response{
    let hint=match id{
        "setting-search"|"team-filter"|"profile-name"|"rename-folder"|"chat-input"|
        "cloud-secret"|"collection-name"|"folder-name"|"email"|"password"=>translation::label(hint),
        _=>hint,
    };
    let p=ui.painter().clone();
    p.rect_filled(r,11,PANEL);
    p.rect_stroke(r,11,Stroke::new(1.,Color32::from_white_alpha(34)),StrokeKind::Inside);
    let inset=if search{46.}else{14.};
    if search{icon(&p,r.left_center()+vec2(23.,0.),20.,DIM,Icon::Search)}
    let end=if search&&text.is_empty()&&r.width()>245.{72.}else{12.};
    if end>12.{
        let key=Rect::from_center_size(pos2(r.right()-40.,r.center().y),vec2(56.,25.));
        p.rect_stroke(key,6,Stroke::new(1.,Color32::from_white_alpha(43)),StrokeKind::Inside);
        p.text(key.center(),Align2::CENTER_CENTER,if cfg!(target_os="macos") { "Cmd + F" } else { "Ctrl + F" },medium(12.),DIM);
    }
    let a=rect(r.left()+inset,r.center().y-19.,r.width()-inset-end,38.);
    let mut sub=ui.new_child(UiBuilder::new().id_salt(id).max_rect(a).layout(Layout::left_to_right(Align::Center)));
    let shaped=translation::native_text::needs_shaping(hint);
    let placeholder=if shaped{""}else{hint};
    let resp=sub.add_sized(a.size(),TextEdit::singleline(text).id_source(id).font(body(16.)).password(secret).hint_text(RichText::new(placeholder).color(DIM)).margin(Margin::ZERO).vertical_align(Align::Center).frame(false).desired_width(a.width()).char_limit(if search{256}else{8192}));
    if shaped&&text.is_empty(){line(&p,a.shrink2(vec2(2.,0.)),hint,body(16.),DIM)}
    name_field(&resp,match id{"party-code"=>"Room code","provider-url"=>"Add-on manifest address","profile-name"=>translation::label("Profile name"),"custom-name"=>"Display name",_=>hint});
    if secret&&let Some(mut state)=TextEdit::load_state(ui.ctx(),resp.id){
        // The UI masks the field, but undo state would otherwise keep the
        // original input after clearing a password or changing profiles.
        state.clear_undoer();
        TextEdit::store_state(ui.ctx(),resp.id,state)
    }
    focus::register(id,&resp);
    if resp.has_focus(){outline(&p,r,11)}
    if resp.gained_focus(){resp.scroll_to_me(None)}
    resp
}
pub fn search(ui:&mut Ui,id:&str,r:Rect,text:&mut String,hint:&str)->(bool,bool){
    if ui.input_mut(|i|i.consume_key(Modifiers::COMMAND,Key::F)){focus::request(id)}
    let filled=!text.is_empty();
    let resp=edit_line(ui,id,rect(r.left(),r.top(),r.width()-if filled{50.}else{0.},r.height()),text,hint,true,false);
    let mut changed=resp.changed();
    if filled&&click(ui,&format!("{id}-clear"),rect(r.right()-44.,r.center().y-22.,44.,44.),"Clear search",Icon::Close,false,Tone::Neutral){
        text.clear();changed=true;focus::request(id)
    }
    (changed,(resp.has_focus()||resp.lost_focus())&&ui.input(|i|i.key_pressed(Key::Enter)))
}
pub fn hint(ui:&Ui,area:Rect,title:&str,message:&str){
    let y=area.top()+((area.height()-114.).max(0.)*0.3).min(120.);
    describe(ui,rect(area.left(),y,area.width(),42.),title,true);
    describe(ui,rect(area.left(),y+49.,area.width().min(580.),86.),message,false);
    line(ui.painter(),rect(area.left(),y,area.width(),42.),title,bold(23.),FG);
    paragraph(ui.painter(),rect(area.left(),y+49.,area.width().min(580.),86.),message,body(16.),DIM,3);
}


/// Boolean preference with a permanent off-state cue and a switch role.
pub fn toggle_row(ui:&Ui,id:&str,r:Rect,title:&str,detail:&str,on:bool)->Response{
    let title=match id{
        "cloud-browse"|"connect-enhance"|"detect-epg"|"tracker-library"=>translation::label(title),
        _=>title,
    };
    let resp=click_target(ui,id,r);
    resp.widget_info(||WidgetInfo::selected(WidgetType::Checkbox,true,on,format!("{title}, {detail}")));
    focus::register(id,&resp);
    if resp.gained_focus(){resp.scroll_to_me(None)}
    let painter=ui.painter();
    if resp.hovered()||resp.has_focus(){painter.rect_filled(r.shrink(1.),10,HOVER);}
    else{painter.hline(r.left()+12.0..=r.right()-12.,r.bottom()-0.5,Stroke::new(1.,LINE));}
    if resp.has_focus(){outline(painter,r,10)}
    let x=r.left()+12.;let y=r.center().y;let w=r.width()-88.;
    line(painter,rect(x,y-26.,w,28.),title,medium(16.),FG);
    line(painter,rect(x,y+2.,w,23.),detail,body(14.),DIM);
    let track=rect(r.right()-59.,y-13.,47.,26.);
    toggle(painter,track,on);
    resp
}

pub fn field(ui:&mut Ui,key:&str,label:&str,hint:&str,value:&mut String,secret:bool)->bool{
    let label=match key{
        "server-address"|"server-pass"=>translation::label(label),
        _=>label,
    };
    let r=slot(ui,93.);
    let caption=rect(r.left(),r.top(),r.width(),29.);
    describe(ui,caption,label,false);
    line(ui.painter(),caption,label,medium(15.),FG);
    let resp=edit_line(ui,key,rect(r.left(),r.top()+33.,r.width(),48.),value,hint,false,secret);
    name_field(&resp,label);
    resp.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter))
}
