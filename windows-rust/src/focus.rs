//! Named return targets survive a refreshed list, a resize or a different layout.
use eframe::egui::{Context,Response,Rect,Id,FocusDirection,Key};
use std::cell::RefCell;
#[derive(Default)]
struct Focus {
    target:Option<String>, clicked:Option<String>, current:Option<String>,
    viewport:Option<eframe::egui::Vec2>, resized:bool,
    reveal:bool,order:Vec<Id>,home_header:usize,diagnostic:bool, widgets:Vec<(String,Rect)>, contrast:bool,
}
thread_local!{static STATE:RefCell<Focus>=RefCell::default();}
pub fn request(id:impl Into<String>){STATE.with_borrow_mut(|s|s.target=Some(id.into()))}
pub fn home_body(){STATE.with_borrow_mut(|s|s.home_header=s.order.len())}
// Default spatial focus can choose a scroll gesture, then change focus
// after the frame's reveal pass. Navigate the same named controls as Tab
// while we can still scroll the page and its nested rail in this frame.
pub fn home_arrows(ctx:&Context){
    let Some((axis,sign))=ctx.input(|i|{
        if !i.modifiers.is_none(){return None}
        [(Key::ArrowDown,1,1.),(Key::ArrowUp,1,-1.),(Key::ArrowRight,0,1.),(Key::ArrowLeft,0,-1.)]
            .into_iter().find(|(k,_,_)|i.key_pressed(*k)).map(|(_,a,s)|(a,s))
    })else{return};
    let Some(id)=ctx.memory(|m|m.focused())else{return};
    let Some(current)=ctx.read_response(id)else{return};
    let next=STATE.with_borrow(|s|{
        if s.target.is_some()||!s.order.contains(&id){return None}
        // The hero has its own ordered row, including its paging buttons.
        if axis==0&&matches!(s.current.as_deref(),Some("play"|"details"|"previous"|"next-feature")){return None}
        let in_header=s.order.iter().take(s.home_header).any(|v|*v==id);
        s.order.iter().enumerate().filter_map(|(i,&candidate)|{
            let header=i<s.home_header;
            if axis==0&&in_header!=header{return None}
            let r=ctx.read_response(candidate)?.rect;
            let delta=r.center()-current.rect.center();
            let forward=sign*delta[axis];
            let across=delta[1-axis].abs();
            if forward<=1.||across>forward||axis==0&&!r.y_range().intersects(current.rect.y_range()){return None}
            // The pinned toolbar can overlap the preceding row on a short
            // window. Move through the feed before returning to the toolbar.
            Some((candidate,header&&!in_header,forward+across*0.8))
        }).min_by(|a,b|a.1.cmp(&b.1).then_with(||a.2.total_cmp(&b.2))).map(|v|v.0)
    });
    if let Some(next)=next{
        ctx.memory_mut(|m|{m.move_focus(FocusDirection::None);m.request_focus(next)});
        ctx.request_repaint();
    }
}
// The renderer creates scroll gestures and drag handles interleaved with
// actionable widgets. Traverse the previous frame's actual control order,
// so Tab has a visible target even across nested horizontal rows.
pub fn begin(ctx:&Context,diagnostic:bool,contrast:bool){
    let direction=ctx.input(|i|{
        let m=i.modifiers;
        (i.key_pressed(Key::Tab)&&!m.alt&&!m.command&&!m.ctrl).then_some(m.shift)
    });
    if let Some(reverse)=direction{
        let current=ctx.memory(|m|m.focused());
        if let Some(next)=STATE.with_borrow(|s|adjacent(&s.order,current,reverse)){
            ctx.memory_mut(|m|{
                m.move_focus(FocusDirection::None);
                m.request_focus(next)
            });
            ctx.request_repaint();
        }
    }
    let size=ctx.viewport_rect().size();
    STATE.with_borrow_mut(|s|{
        s.resized=s.viewport.replace(size).is_some_and(|prior|prior!=size);
        s.current=None;s.clicked=None;s.diagnostic=diagnostic;s.contrast=contrast;s.widgets.clear();s.order.clear();s.reveal=false;})
}
pub fn contrast()->bool{STATE.with_borrow(|s|s.contrast)}
pub fn current()->Option<String>{STATE.with_borrow(|s|s.current.clone())}
/// Replace the current anchor when a temporary chooser closes and hands
/// its action to the underlying page in the same frame.
pub fn return_to(id:&str){STATE.with_borrow_mut(|s|s.clicked=Some(id.to_owned()))}
pub fn anchor()->Option<String>{STATE.with_borrow(|s|s.clicked.clone().or_else(||s.current.clone()))}
pub fn widgets()->Vec<(String,Rect)>{STATE.with_borrow(|s|s.widgets.clone())}
pub fn register(id:&str,r:&Response){
    STATE.with_borrow_mut(|s|{
        if !r.enabled(){return}
        s.order.push(r.id);
        let wanted=s.target.as_deref()==Some(id);
        // Reflow can shrink a scroll viewport while the text editor keeps
        // its ID. Reveal once on resize. Leave deliberate scrolling alone.
        let clipped=s.resized&&r.has_focus()&&!r.interact_rect.contains_rect(r.rect);
        if clipped{r.scroll_to_me(Some(eframe::egui::Align::Center));r.ctx.request_repaint()}
        if r.gained_focus()||wanted||clipped{s.reveal=true}
        if wanted||r.clicked(){
            r.request_focus();
            s.target=None;
            if r.clicked(){s.clicked=Some(id.into());}
            if wanted{r.scroll_to_me(None);r.ctx.request_repaint()}
        }
        if r.has_focus(){s.current=Some(id.into())}
        if s.diagnostic{s.widgets.push((id.into(),r.interact_rect))}
    });
}
pub fn clear(ctx:&Context){ctx.memory_mut(|m|m.stop_text_input());STATE.with_borrow_mut(|s|s.target=None)}

pub fn take_reveal()->bool{STATE.with_borrow_mut(|s|std::mem::take(&mut s.reveal))}
/// A pointer-only arrow can disappear on mouse leave or at the row end.
/// Hand the keyboard to a whole item on the new page without activating it.
pub fn land_on_page(ctx: &Context, area: Rect, forward: bool) {
    let target = STATE.with_borrow(|s| s.order.iter().filter_map(|&id| ctx.read_response(id))
        .filter(|r| area.expand(0.5).contains_rect(r.rect) && r.interact_rect.is_positive())
        .min_by(|a,b| if forward { a.rect.left().total_cmp(&b.rect.left()) }
                     else { b.rect.right().total_cmp(&a.rect.right()) }));
    if let Some(target) = target {
        target.request_focus();
        ctx.request_repaint();
    }
}
/// A title may disappear while Details is open. Only apply after the
/// complete current list has registered its controls.
pub fn fallback_missing_card(ctx:&Context,fallback:&str){
    if STATE.with_borrow(|s|s.target.as_deref().is_some_and(|v|v.starts_with("card-"))){
        request(fallback);
        ctx.request_repaint();
    }
}
pub fn waiting_for(id:&str)->bool{STATE.with_borrow(|s|s.target.as_deref()==Some(id))}


fn adjacent(order:&[Id],focused:Option<Id>,reverse:bool)->Option<Id>{
    if order.is_empty(){return None}
    let len=order.len();
    let at=focused.and_then(|id|order.iter().position(|v|*v==id));
    let index=if reverse{(at.unwrap_or(0)+len-1)%len}else{at.map_or(0,|i|(i+1)%len)};
    Some(order[index])
}
#[test]
fn tab_wraps_over_only_the_named_enabled_controls(){
    let [a,b,c]=[1,2,3].map(Id::new);
    let order=[a,b,c];
    assert_eq!(adjacent(&order,Some(c),false),Some(a));
    assert_eq!(adjacent(&order,Some(a),true),Some(c));
    assert_eq!(adjacent(&order,Some(b),true),Some(a));
    assert_eq!(adjacent(&order,None,false),Some(a));
    assert_eq!(adjacent(&[],Some(a),false),None);
}

