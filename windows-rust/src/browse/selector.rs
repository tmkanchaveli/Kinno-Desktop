//! The two Home discovery rows share their identity and dimensions with
//! their loading states. Selecting a card always opens Details.
use super::*;

pub(crate) fn size(b: Bounds) -> Vec2 {
    let width = (b.inner() * 0.23).clamp(209., 260.);
    vec2(width, width * 9. / 16. + 30.)
}

pub(super) fn entry(ui: &mut Ui, b: Bounds, id: &str, name: &str) -> bool {
    let r = slot(ui, 60.);
    let font = medium(13.5);
    let w = (text_width(ui.painter(), name, font.clone()) + 61.).min(b.inner());
    let r = rect(b.side - 2., r.top() + 3., w, 49.);
    let resp = hit(ui, id, r, name, None);
    let p = ui.painter();
    button_face(p, r.shrink2(vec2(2.,5.5)), &resp, Tone::Neutral, 8);
    if resp.has_focus() { outline(p, r.shrink2(vec2(0.,3.5)), 10) }
    icon(p, r.left_center() + vec2(24., 0.), 16., FG, Icon::Grid);
    line(p, rect(r.left()+39.,r.top(),w-53.,r.height()), name, font, FG);
    resp.clicked()
}
fn surface(p: &Painter, r: Rect, response: &Response, active: bool, radius: u8) {
    let mat = press(r.shrink(2.), response);
    let over = response.hovered();
    let bg = match (active, over) {
        (true, true) => 72, (true, false) => 62,
        (false, true) => 44, (false, false) => 28,
    };
    p.rect_filled(mat, radius, Color32::from_gray(bg));
    let edge = Color32::from_white_alpha(if active { 218 } else if over { 89 } else { 32 });
    if !response.has_focus() {
        p.rect_stroke(mat, radius, Stroke::new(if active { 1.5 } else { 1. }, edge), StrokeKind::Inside);
    }
    if response.is_pointer_button_down_on() {
        p.rect_filled(mat, radius, Color32::from_black_alpha(38));
    }
    if response.has_focus() {
        outline(p, r, radius + 2)
    }
}
pub(super) fn tab(
    p: &Painter,
    r: Rect,
    resp: &Response,
    brand: &Brand,
    network: bool,
    index: usize,
    active: bool,
) {
    surface(p, r, resp, active, 9);
    let c = r.center();
    if network {
        let (id, name) = NETWORKS[index];
        let key = id.to_string();
        // Symbols and names share a baseline. Size each wordmark optically
        // inside the same hit target, preserving its original aspect ratio.
        match id {
            213 | 3353 | 4330 | 67 | 1112 => {
                let mark = if id == 213 { vec2(14., 22.) } else { vec2(19., 19.) };
                let font = medium(13.5);
                let width = text_width(p, name, font.clone());
                let gap = 6.;
                let left = c.x - (width + mark.x + gap) * 0.5;
                brand.paint_key(p, Rect::from_center_size(pos2(left + mark.x / 2., c.y), mark), &key);
                p.text(pos2(left + mark.x + gap, c.y), Align2::LEFT_CENTER, name, font, FG);
            }
            id => {
                let height = match id {
                    2739 => 32.5,
                    13 => 30.,
                    56 => 29.,
                    453 | 49 | 2552 => 21.,
                    88 | 174 | 4 => 22.,
                    _ => 24.,
                };
                // The Disney+ vector has an asymmetric transparent top margin.
                let center = if id == 2739 { c - vec2(0., 4.) } else { c };
                brand.paint_key(p, Rect::from_center_size(center, vec2(86., height)), &key);
            }
        }
    } else {
        let sym = [
            Icon::Film,
            Icon::Compass,
            Icon::Strip,
            Icon::Print,
            Icon::Paper,
            Icon::Users,
            Icon::Wand,
            Icon::Flame,
            Icon::Rocket,
            Icon::Eye,
        ][index];
        let name = tr(if index == 8 {
            "Sci-Fi"
        } else {
            GENRES[index].1
        });
        let font = medium(if name.chars().count() > 10 { 13. } else { 13.5 });
        let width = text_width(p,name,font.clone()).min(r.width()-44.);
        let left = c.x - (width + 26.) * 0.5;
        icon(p, pos2(left + 9., c.y), 16., FG, sym);
        line(p,rect(left+26.,r.top(),width+1.,r.height()),name,font,FG);
    }
}

pub(super) fn empty(ui: &mut Ui, b: Bounds, network: bool, out: &mut Act) {
    let r = slot(ui, 67.);
    let id = if network {
        "network-setup"
    } else {
        "genre-setup"
    };
    let name = if network {
        "Set up network discovery"
    } else {
        "Set up genre discovery"
    };
    if click(
        ui,
        id,
        rect(b.side - 2., r.top(), 244., 47.),
        name,
        Icon::Plus,
        true,
        Tone::Neutral,
    ) {
        *out = Act::Go(Page::Metadata);
    }
}
