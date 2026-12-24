//! DirectWrite coverage for complex scripts in custom-painted labels. The
//! texture belongs to this egui context. Never retain names, URLs or strings
//! in the cache key or in the renderer diagnostics.
use super::*;
use crate::translation::windows_text::{needs_shaping, rasterize};
use egui::emath::GuiRounding;
use std::collections::VecDeque;

const CACHE_LIMIT: usize = 6 * 1024 * 1024;
const ENTRY_LIMIT: usize = 160;

#[derive(Clone, Default)]
struct Cache {
    entries: VecDeque<(Id, Option<TextureHandle>)>,
    bytes: usize,
}

/// A mask can contain a profile's own text. Drop all masks at a viewer boundary.
pub fn clear_shaped_text(ctx: &Context) {
    ctx.data_mut(|d| d.remove_by_type::<Cache>());
}

impl Cache {
    fn find(&mut self, key: Id) -> Option<Option<TextureHandle>> {
        let pos = self.entries.iter().position(|e| e.0 == key)?;
        let entry = self.entries.remove(pos)?;
        let texture = entry.1.clone();
        self.entries.push_front(entry);
        Some(texture)
    }
    fn insert(&mut self, key: Id, texture: Option<TextureHandle>) {
        let bytes = texture.as_ref().map_or(0, TextureHandle::byte_size);
        if bytes > CACHE_LIMIT {
            return;
        }
        while self.entries.len() >= ENTRY_LIMIT || self.bytes + bytes > CACHE_LIMIT {
            if let Some((_, Some(tex))) = self.entries.pop_back() {
                self.bytes -= tex.byte_size();
            }
        }
        self.bytes += bytes;
        self.entries.push_front((key, texture));
    }
}

fn texture(p: &Painter, s: &str, font: &FontId, width: f32, rows: usize) -> Option<TextureHandle> {
    if s.is_ascii() || !needs_shaping(s) || width <= 0. || rows == 0 {
        return None;
    }
    let scale = p.pixels_per_point();
    let px = font.size * scale;
    let weight = match &font.family {
        FontFamily::Name(n) if n.as_ref() == "Kinno Bold" => 700,
        FontFamily::Name(n) if n.as_ref() == "Kinno Medium" => 600,
        _ => 400,
    };
    let side = p.ctx().input(|i| i.max_texture_side.min(8192));
    let limit = (width * scale).floor().clamp(1., side as f32) as u32;
    let rows = rows.min(128);
    let cache = Id::new("kinno-shaped-labels");
    let key = Id::new((s, weight, px.to_bits(), limit, rows));
    // A previously measured line already has all its ink. Reuse it when
    // possible, even if its typographic advance exceeds the tight ink box.
    let natural = (rows == 1 && limit < side as u32)
        .then(|| Id::new((s, weight, px.to_bits(), side as u32, rows)));
    let found = p.ctx().data_mut(|d| {
        let entries = d.get_temp_mut_or_default::<Cache>(cache);
        if let Some(id) = natural
            && let Some(Some(tex)) = entries.find(id)
            && tex.size()[0] <= limit as usize
        {
            return Some(Some(tex));
        }
        entries.find(key)
    });
    if let Some(texture) = found {
        return texture;
    }
    let single;
    let s = if rows == 1 && s.contains(['\n', '\r']) {
        single = s.replace(['\n', '\r'], " ");
        &single
    } else {
        s
    };
    // Do not hold the context's data lock while shaping or uploading pixels.
    let texture = rasterize(s, weight, px, limit, rows).and_then(|mask| {
        let size = [mask.width as usize, mask.height as usize];
        if size[1] > side || mask.alpha.len() > CACHE_LIMIT / 4 {
            return None;
        }
        let image = ColorImage::new(
            size,
            mask.alpha
                .into_iter()
                .map(Color32::from_white_alpha)
                .collect(),
        );
        Some(
            p.ctx()
                .load_texture("shaped label", image, TextureOptions::LINEAR),
        )
    });
    p.ctx().data_mut(|d| {
        d.get_temp_mut_or_default::<Cache>(cache)
            .insert(key, texture.clone())
    });
    texture
}

pub(super) fn paint(
    p: &Painter,
    r: Rect,
    s: &str,
    font: &FontId,
    color: Color32,
    rows: usize,
    align: Align2,
) -> bool {
    if !r.intersects(p.clip_rect()) {
        return true;
    }
    let Some(tex) = texture(p, s, font, r.width(), rows) else {
        return false;
    };
    let area = align.align_size_within_rect(tex.size_vec2() / p.pixels_per_point(), r);
    let area = area.translate(area.min.round_to_pixels(p.pixels_per_point()) - area.min);
    p.with_clip_rect(r.intersect(p.clip_rect())).image(
        tex.id(),
        area,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        color,
    );
    true
}

/// Use the same script, font and DPI for measurement and painting.
pub fn text_width(p: &Painter, s: &str, font: FontId) -> f32 {
    if let Some(tex) = texture(p, s, &font, f32::INFINITY, 1) {
        return tex.size_vec2().x / p.pixels_per_point();
    }
    p.layout_no_wrap(s.into(), font, FG).size().x
}

pub fn text_size(p: &Painter, s: &str, font: FontId, width: f32, rows: usize) -> Vec2 {
    if let Some(tex) = texture(p, s, &font, width, rows) {
        return tex.size_vec2() / p.pixels_per_point();
    }
    let mut job = egui::text::LayoutJob::simple(s.into(), font, FG, width);
    job.wrap.max_rows = rows;
    p.layout_job(job).size()
}

pub fn center_line(p: &Painter, r: Rect, s: &str, font: FontId, color: Color32) {
    if needs_shaping(s) {
        let color = if crate::focus::contrast() && (color == DIM || color == FG) {
            Color32::WHITE
        } else {
            color
        };
        if paint(p, r, s, &font, color, 1, Align2::CENTER_CENTER) {
            return;
        }
    }
    let width = (text_width(p, s, font.clone()) + 1.).min(r.width());
    line(
        p,
        Rect::from_center_size(r.center(), vec2(width, r.height())),
        s,
        font,
        color,
    );
}

pub fn label_tooltip(response: Response, text: &str) -> Response {
    if !needs_shaping(text) {
        return response.on_hover_text(text);
    }
    response.on_hover_ui(|ui| {
        let width = ui
            .available_width()
            .min(380.)
            .min(text_width(ui.painter(), text, body(14.)) + 2.);
        let size = text_size(ui.painter(), text, body(14.), width, 6);
        let (r, _) = ui.allocate_exact_size(vec2(width, size.y + 2.), Sense::hover());
        paragraph(ui.painter(), r, text, body(14.), FG, 6);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translation::{action, label, set_language, text};

    #[test]
    fn language_switches_are_local_and_data_is_not_an_action() {
        set_language("es-MX");
        assert_eq!(label("Home"), "Inicio");
        assert_eq!(action("back", "Back"), text("es", "Back"));
        for id in ["groups", "provider-0", "viewer", "collection", "media"] {
            assert_eq!(action(id, "Home"), "Home");
            assert_eq!(action(id, "Play"), "Play");
        }
        assert_eq!(std::thread::spawn(|| label("Home")).join().unwrap(), "Home");
        set_language("ja");
        assert_eq!(label("Home"), "ホーム");
        set_language("en");
        assert_eq!(label("Home"), "Home");
    }

    #[test]
    fn button_name_changes_without_changing_id_or_focus() {
        let ctx = Context::default();
        install(&ctx);
        ctx.enable_accesskit();
        let mut stable = None;
        for language in ["en", "es", "ja", "ar", "bn", "ur", "ta", "he", "en"] {
            set_language(language);
            let expected = text(language, "Play");
            let output = ctx.run(Default::default(), |ctx| {
                crate::focus::begin(ctx, false, false);
                CentralPanel::default().show(ctx, |ui| {
                    let r = rect(10., 10., 158., 48.);
                    let resp = button(ui, "play", r, "Play", Some(Icon::Play), true, Tone::Primary);
                    if let Some(id) = stable {
                        assert_eq!(resp.id, id);
                        assert!(resp.has_focus());
                    } else {
                        stable = Some(resp.id);
                        resp.request_focus();
                    }
                    if needs_shaping(expected) {
                        let p = ui.painter();
                        let a = texture(p, expected, &medium(15.), 120., 1).unwrap();
                        let b = texture(p, expected, &medium(15.), 120., 1).unwrap();
                        assert_eq!(a.id(), b.id());
                        assert!(a.byte_size() > 0);
                        clear_shaped_text(ctx);
                        let c = texture(p, expected, &medium(15.), 120., 1).unwrap();
                        assert_ne!(a.id(), c.id());
                    }
                });
            });
            let update = output.platform_output.accesskit_update.unwrap();
            assert!(
                update
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some(expected)),
                "{language}"
            );
        }
    }

    #[test]
    fn size_and_count_limits_evict_inactive_textures() {
        let ctx = Context::default();
        let mut cache = Cache::default();
        for i in 0..=ENTRY_LIMIT {
            cache.insert(Id::new(i), None);
        }
        assert_eq!(cache.entries.len(), ENTRY_LIMIT);
        assert!(cache.find(Id::new(0usize)).is_none());
        let pixels = ColorImage::filled([512, 512], Color32::WHITE);
        for i in 0..9 {
            let tex = ctx.load_texture("cache test", pixels.clone(), TextureOptions::LINEAR);
            cache.insert(Id::new(("large", i)), Some(tex));
            assert!(cache.bytes <= CACHE_LIMIT);
        }
        assert_eq!(cache.entries.len(), 6);
        assert!(cache.find(Id::new(("large", 2))).is_none());
        assert!(cache.find(Id::new(("large", 8))).unwrap().is_some());
    }
}
