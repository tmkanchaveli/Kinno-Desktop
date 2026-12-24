//! The two Home discovery rows share their identity and dimensions with
//! their loading states. Selecting a card always opens Details.
use super::*;

pub(crate) fn size(b: Bounds) -> Vec2 {
    let width = (b.inner() * 0.23).clamp(209., 260.);
    vec2(width, width * 9. / 16. + 30.)
}

pub(super) fn entry(ui: &mut Ui, b: Bounds, id: &str, name: &str) -> bool {
    let r = slot(ui, 60.);
    let font = medium(15.);
    let w = (text_width(ui.painter(), name, font.clone()) + 61.).min(b.inner());
    let r = rect(b.side - 2., r.top() + 3., w, 49.);
    let resp = hit(ui, id, r, name, None);
    let p = ui.painter();
    button_face(p, r.shrink(2.), &resp, Tone::Neutral, 12);
    if resp.has_focus() { outline(p, r, 14) }
    icon(p, r.left_center() + vec2(26., 0.), 17., FG, Icon::Grid);
    line(p, rect(r.left()+41.,r.top(),w-53.,r.height()), name, font, FG);
    resp.clicked()
}
fn surface(p: &Painter, r: Rect, response: &Response, active: bool, radius: u8) {
    let mat = press(r.shrink(2.), response);
    let (top, bottom, edge) = if active {
        (0x90502d, 0x67351f, 0xb47753)
    } else {
        (0x242b32, 0x10151b, 0x565c61)
    };
    finish(p, mat, radius, rgb(top), rgb(bottom), CLEAR);
    p.rect_stroke(mat, radius, Stroke::new(1.4, rgb(edge)), StrokeKind::Inside);
    hover(p, mat, radius, response);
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
    surface(p, r, resp, active, 11);
    let c = r.center();
    if network {
        let (key, name) = NETWORKS[index];
        let key = key.to_string();
        match index {
            0 => {
                let width = p.layout_no_wrap(name.into(), medium(15.), FG).size().x;
                brand.paint_key(
                    p,
                    Rect::from_center_size(c - vec2(width / 2. + 2., 0.), vec2(16., 25.)),
                    &key,
                );
                p.text(
                    c + vec2(10., 0.),
                    Align2::CENTER_CENTER,
                    name,
                    medium(15.),
                    FG,
                );
            }
            4 | 5 | 8 => {
                brand.paint_key(
                    p,
                    Rect::from_center_size(c - vec2(0., 8.), vec2(42., 14.)),
                    &key,
                );
                p.text(
                    c + vec2(0., 8.),
                    Align2::CENTER_CENTER,
                    name,
                    medium(13.),
                    FG,
                );
            }
            _ => brand.paint_key(p, Rect::from_center_size(c, vec2(86., 26.)), &key),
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
        let font = medium(if name.chars().count() > 10 { 14. } else { 15. });
        let width = text_width(p,name,font.clone()).min(r.width()-44.);
        let left = c.x - (width + 26.) * 0.5;
        icon(p, pos2(left + 9., c.y), 18., FG, sym);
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
