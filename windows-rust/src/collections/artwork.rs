//! Imported collection art stays with its folder. A preview requires a click
//! and resolves the saved source again against the current viewer.
use super::*;
use kinno_windows::customization::Style;

pub(super) fn focused(
    ui: &Ui,
    art: &mut Art,
    d: &Data,
    f: &V,
    resp: &Response,
) -> Option<TextureHandle> {
    if f["focusGifEnabled"] == false || !(resp.hovered() || resp.has_focus()) {
        return None;
    }
    let key = art_url(f, "focusGifUrl");
    if key.is_empty() || !browse::card_style::motion(Style::read(d.active()), resp) {
        return None;
    }
    art.frame(ui.ctx(), &key, true)
}

fn video(f: &V) -> Option<String> {
    let url = art_url(f, "heroVideoUrl");
    crate::platform::direct_video(&url).then_some(url)
}

pub(crate) fn folder_preview(d: &Data, set: &str, folder: &str) -> Option<(String, String)> {
    let v = sets::find(d.active(), set)?;
    let f = folders(v).iter().find(|item| id(item) == folder)?;
    Some((title(f).to_string(), video(f)?))
}

pub(super) fn banner(ui: &mut Ui, art: &mut Art, b: Bounds, set: &V, f: &V) -> bool {
    let play = video(f).is_some();
    let logo = art_url(f, "titleLogoUrl");
    let hero = art_url(f, "heroBackdropUrl");
    let background = art_url(set, "backdropImageUrl");
    // Keep the first row of titles visible when only a tile cover was saved.
    if !play && logo.is_empty() && hero.is_empty() && background.is_empty() {
        return false;
    }
    let backdrop = [hero, background, art_url(f, "coverImageUrl")]
        .into_iter()
        .find(|url| !url.is_empty() && !art.failed(url));
    if !play && backdrop.is_none() && (logo.is_empty() || art.failed(&logo)) {
        return false;
    }
    let height = (b.h * 0.25).clamp(128., 235.);
    let area = slot(ui, height + 16.);
    let r = rect(area.left(), area.top(), area.width(), height);
    if !ui.is_rect_visible(r) {
        return false;
    }
    let p = ui.painter();
    if let Some(key) = backdrop {
        art.paint(p, r, &key, "", 0);
        fade(p, r, Color32::from_black_alpha(195), CLEAR, false);
        fade(
            p,
            rect(r.left(), r.center().y, r.width(), height * 0.5),
            CLEAR,
            BG,
            true,
        );
    }
    let inset = if b.w < 550. { 14. } else { 26. };
    let left = r.left() + inset;
    let bottom = r.bottom() - 12.;
    let top = r.top() + 12.;
    let content = rect(
        left,
        top,
        (r.width() - inset * 2.).min(320.),
        bottom - top - if play { 54. } else { 0. },
    );
    if !logo.is_empty()
        && let Some(tex) = art.load(&logo)
    {
        let size = tex.size_vec2();
        let size = size * (content.width() / size.x).min(content.height() / size.y);
        let at = Rect::from_min_size(pos2(left, content.center().y - size.y / 2.), size);
        p.image(
            tex.id(),
            at,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }
    play && click(
        ui,
        "folder-preview",
        rect(left, bottom - 46., 171., 46.),
        "Play preview",
        Icon::Play,
        true,
        Tone::Primary,
    )
}
