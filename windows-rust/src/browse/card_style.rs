//! Shared card geometry, artwork treatment and read-only title preview.
use super::*;
use kinno_windows::{customization::Artwork, home_preferences};
use std::time::Duration;

pub(super) fn rank(p: &Painter, art: Rect, number: usize, space: f32, active: bool) {
    let color = if focus::contrast() {
        if active { Color32::YELLOW } else { Color32::WHITE }
    } else if active { ACCENT } else { rgb(0xe1e2e4) };
    let gap = (art.width() * 0.05).min(10.);
    let size = (art.height() * 0.64).min((space - gap) / if number == 10 { 1.18 } else { 0.67 });
    let text = p.layout_no_wrap(number.to_string(), bold(size), color);
    let baseline = pos2(art.left() - gap, art.bottom() - art.height() * 0.07);
    let origin = baseline - text.mesh_bounds.right_bottom().to_vec2();
    p.galley(origin, text, color);
}

pub(super) fn type_badge(p: &Painter, r: Rect, radius: u8, label: &str) {
    let font = medium(11.5);
    let inset = (radius as f32 * 0.32).max(7.);
    let width = (text_width(p, label, font.clone()) + 14.).min(r.width() - 2. * inset);
    if width < 34. || r.height() < 58. { return }
    let badge = rect(r.right() - width - inset, r.top() + inset, width, 21.);
    p.rect_filled(badge, 5, Color32::from_black_alpha(202));
    if focus::contrast() { p.rect_stroke(badge, 5, Stroke::new(1., FG), StrokeKind::Inside); }
    line(p, badge.shrink2(vec2(6., 0.)), label, font, Color32::WHITE);
}

fn width_factor(style: CardStyle) -> f32 {
    style.width.clamp(90, 190) as f32 / 126.
}

fn height(width: f32, style: CardStyle) -> f32 {
    if style.landscape {
        width * 9. / 16. + if style.hide_labels { 0. } else { 30. }
    } else {
        let ratio = (style.height as f32 / style.width.max(1) as f32).clamp(1., 2.);
        width * ratio * (1.46 / 1.5) + if style.hide_labels { 0. } else { 61. }
    }
}

pub(super) fn rail_size(b: Bounds, mut style: CardStyle, watching_poster: bool) -> Vec2 {
    if watching_poster {
        // Keep the explicit Continue Watching format and progress metadata.
        style.landscape = false;
        style.hide_labels = false;
    }
    let base = if style.landscape {
        (b.inner() * 0.24).clamp(209., 302.)
    } else {
        (b.inner() * 0.12).clamp(140., 148.)
    };
    let width = (base * width_factor(style)).min((b.inner() - 8.).max(96.));
    vec2(width, height(width, style))
}

pub(crate) fn grid_metrics(b: Bounds, d: &Data) -> (usize, f32, f32) {
    grid(b.inner(), CardStyle::read(d.active()))
}

fn grid(inner: f32, style: CardStyle) -> (usize, f32, f32) {
    let pitch = if style.landscape { 238. } else { 151. } * width_factor(style) + 15.;
    let min_cols = if style.landscape { 1. } else { 2. };
    let cols = ((inner + 14.) / pitch).floor().max(min_cols);
    let width = ((inner - 8. - 15. * (cols - 1.)) / cols).max(1.);
    (cols as usize, width, height(width, style))
}

pub(crate) fn depth(p: &Painter, r: Rect, radius: u8, model: Depth, surface: Surface) {
    if !model.applies(surface) || !p.clip_rect().intersects(r) || r.height() < 2. {
        return;
    }
    if model.sheen > 0 {
        // Clamp the transparent texel below the top 22%. Using the original
        // silhouette keeps the sheen inside the largest rounded corners too.
        let id = Id::new("card-sheen");
        let ramp = p
            .ctx()
            .data(|d| d.get_temp::<TextureHandle>(id))
            .unwrap_or_else(|| {
                let tex = p.ctx().load_texture(
                    "card sheen",
                    ColorImage::new([1, 2], vec![Color32::WHITE, CLEAR]),
                    TextureOptions::LINEAR,
                );
                p.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
                tex
            });
        let warm = Color32::from_rgba_unmultiplied(255, 245, 223, (model.sheen * 255 / 100) as u8);
        let uv = Rect::from_min_max(pos2(0., 0.25), pos2(1., 0.25 + 0.5 / 0.22));
        p.add(epaint::RectShape::filled(r, radius, warm).with_texture(ramp.id(), uv));
    }
    if model.edge > 0 {
        let mut points = Vec::new();
        epaint::tessellator::path::rounded_rectangle(
            &mut points,
            r.shrink(0.6),
            epaint::CornerRadiusF32::same((radius as f32 - 0.6).max(0.)),
        );
        let strength = model.edge as f32 * 2.55;
        let coverage = model.coverage as f32 / 100.;
        let stroke = epaint::PathStroke::new_uv(1.2, move |_, point| {
            let y = ((point.y - r.top()) / r.height()).clamp(0., 1.);
            let alpha = strength * (coverage + (1. - coverage) * (1. - y).powf(1.6));
            Color32::from_rgba_unmultiplied(255, 236, 208, alpha.round() as u8)
        });
        p.add(Shape::closed_line(points, stroke));
    }
}

fn animated(mode: Artwork, active: bool, motion: bool) -> bool {
    motion
        && match mode {
            Artwork::Always => true,
            Artwork::OnHover => active,
            Artwork::Off => false,
        }
}

pub(crate) fn motion(style: CardStyle, resp: &Response) -> bool {
    animated(
        style.artwork,
        resp.hovered() || resp.has_focus(),
        resp.ctx.style().animation_time > 0.,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn artwork(
    art: &mut Art,
    p: &Painter,
    frame: Rect,
    radius: u8,
    t: &Title,
    style: CardStyle,
    resp: &Response,
    custom: Option<&str>,
    show_wide_title: bool,
) {
    let selected = home_preferences::card(t, style.landscape, style.clearlogo);
    let animate = motion(style, resp);
    let image = selected.image.unwrap_or(&t.art);
    // Keep native art while a custom URL loads. Only try the provider fallback
    // after a failed request. Its embedded title may differ from the primary.
    let fallback = selected.fallback.is_some() && art.card_failed(image);
    let key = if fallback {
        selected.fallback.unwrap_or(image)
    } else {
        image
    };
    let custom = custom.and_then(|url| {
        art.frame(p.ctx(), url, animate)
            .map(|texture| (url, texture))
    });
    let embedded = if let Some((url, _)) = custom.as_ref() {
        *url == t.home_art.landscape || *url == t.home_art.raw_landscape
    } else if fallback {
        selected.fallback_titled
    } else {
        selected.titled
    };
    let texture = custom
        .map(|(_, tex)| tex)
        .or_else(|| art.frame(p.ctx(), key, animate));
    let overlay = style.landscape
        && (!embedded || texture.is_none())
        && (show_wide_title || style.hide_labels || style.clearlogo);
    if let Some(tex) = texture {
        cover(p, &tex, frame, radius);
    } else {
        Art::placeholder(p, frame, if overlay { "" } else { &t.name }, radius);
    }
    if !overlay {
        return;
    }
    let logo = if fallback {
        selected.fallback_logo
    } else {
        selected.logo
    }
    .or_else(|| (!embedded && !t.home_art.logo.is_empty()).then_some(t.home_art.logo.as_str()));
    let logo = logo.and_then(|key| art.frame(p.ctx(), key, animate));
    if logo.is_none() && !style.hide_labels {
        return;
    }
    let h = frame.height();
    finish(
        p,
        rect(
            frame.left(),
            frame.top() + 0.35 * h,
            frame.width(),
            0.65 * h,
        ),
        radius,
        CLEAR,
        Color32::from_black_alpha(216),
        CLEAR,
    );
    let baseline = frame.bottom() - if h < 120. { 17. } else { 22. };
    let x = frame.left() + 13.;
    if let Some(logo) = logo {
        let size = logo.size_vec2();
        let scale = (frame.width() * 0.62 / size.x).min(h * 0.29 / size.y);
        let dest = Rect::from_min_size(pos2(x, baseline - size.y * scale), size * scale);
        p.image(
            logo.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        line(
            p,
            rect(x, baseline - 23., frame.width() - 26., 23.),
            &t.name,
            medium(16.),
            FG,
        );
    }
}

#[derive(Clone, Copy)]
struct Preview {
    card: Id,
    prior_focus: Option<Id>,
    frame: u64,
    since: f64,
    pointer: bool,
    visible: bool,
    dismissed: bool,
}

pub(crate) fn dismiss_preview(ctx: &Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    let previous = ctx.data_mut(|d| {
        let id = Id::new("card-preview");
        let Some(mut state) = d.get_temp::<Preview>(id) else {
            return None;
        };
        if !state.visible || state.frame + 1 < now {
            return None;
        }
        state.dismissed = true;
        state.visible = false;
        d.insert_temp(id, state);
        Some(state.prior_focus)
    });
    // egui clears focus at the start of an Escape frame, before the host
    // can consume it. Restore the actual prior target, never the hovered card.
    if let Some(Some(id)) = previous {
        ctx.memory_mut(|m| {
            if m.focused().is_none() {
                m.request_focus(id)
            }
        });
    }
    previous.is_some()
}

pub(super) fn preview(resp: &Response, style: CardStyle, t: &Title, info: &str, saved: bool) {
    if !style.hover
        || (!resp.hovered() && !resp.has_focus())
        || resp.clicked()
        || resp.secondary_clicked()
    {
        return;
    }
    let ctx = &resp.ctx;
    let frame = ctx.cumulative_frame_nr();
    let (time, focused, source, scrolling) = ctx.input(|i| {
        let latest = i.events.iter().rev().find_map(|event| match event {
            Event::PointerMoved(_) | Event::PointerButton { .. } => Some(true),
            Event::Key {
                pressed: true, key, ..
            } if *key != egui::Key::Escape => Some(false),
            _ => None,
        });
        (
            i.time,
            i.focused,
            latest,
            i.smooth_scroll_delta != Vec2::ZERO,
        )
    });
    if !focused || scrolling || !resp.interact_rect.is_positive() {
        return;
    }
    let id = Id::new("card-preview");
    let prev = ctx
        .data(|d| d.get_temp::<Preview>(id))
        .filter(|s| s.frame + 1 >= frame);
    let pointer = source
        .or_else(|| prev.map(|s| s.pointer))
        .unwrap_or(resp.hovered());
    if !(if pointer {
        resp.hovered()
    } else {
        resp.has_focus()
    }) {
        return;
    }
    let mut state = prev
        .filter(|s| s.card == resp.id && s.pointer == pointer)
        .unwrap_or(Preview {
            card: resp.id,
            prior_focus: None,
            frame,
            since: time,
            pointer,
            visible: false,
            dismissed: false,
        });
    state.frame = frame;
    state.prior_focus = ctx.memory(|m| m.focused());
    let remaining = f64::from(style.delay_ms) / 1000. - (time - state.since);
    state.visible = !state.dismissed && remaining <= 0.;
    ctx.data_mut(|d| d.insert_temp(id, state));
    if state.dismissed {
        return;
    }
    if !state.visible {
        ctx.request_repaint_after(Duration::from_secs_f64(remaining));
        return;
    }
    let desc = t.description.trim();
    let foot = if saved {
        "Right-click to remove from Library."
    } else {
        "Right-click to save to Library."
    };
    let message = format!("{info}\n{desc}\n{}", tr(foot));
    ctx.accesskit_node_builder(resp.id, |node| node.set_description(message));
    // A painter-only preview cannot intercept the pointer, Tab or activation.
    let p = ctx.layer_painter(LayerId::new(Order::Tooltip, id));
    let viewport = ctx.content_rect().shrink(10.);
    let target = resp.interact_rect;
    let width = viewport.width().min(352.);
    let height = if desc.is_empty() { 100. } else { 165. };
    let min_x = viewport.left();
    let max_x = (viewport.right() - width).max(min_x);
    let mut left = (target.center().x - width / 2.).clamp(min_x, max_x);
    let top = if target.top() - height - 9. >= viewport.top() {
        target.top() - height - 9.
    } else if target.bottom() + 9. + height <= viewport.bottom() {
        target.bottom() + 9.
    } else {
        // On short windows a side position can preserve the whole card.
        if target.right() + 9. <= max_x {
            left = target.right() + 9.
        } else if target.left() - 9. - width >= min_x {
            left = target.left() - 9. - width
        }
        if pointer
            && ctx
                .pointer_hover_pos()
                .is_some_and(|pos| pos.y > viewport.center().y)
        {
            viewport.top()
        } else {
            (viewport.bottom() - height).max(viewport.top())
        }
    };
    let r = rect(left, top, width, height);
    p.rect_filled(
        r.translate(vec2(0., 3.)),
        14,
        Color32::from_black_alpha(120),
    );
    finish(
        &p,
        r,
        14,
        rgb(0x272d34),
        rgb(0x10151b),
        Color32::from_white_alpha(61),
    );
    let row = |offset, h| rect(left + 16., top + offset, width - 32., h);
    line(&p, row(11., 25.), &t.name, bold(18.), FG);
    line(&p, row(37., 21.), info, medium(14.), FOCUS);
    if !desc.is_empty() {
        paragraph(&p, row(63., 60.), desc, body(15.), FG, 3)
    }
    line(&p, row(height - 33., 21.), tr(foot), body(13.), DIM);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_preference_never_overrides_reduced_motion() {
        for mode in [Artwork::Always, Artwork::OnHover, Artwork::Off] {
            assert!(!animated(mode, true, false));
            assert!(!animated(mode, false, false));
        }
        assert!(animated(Artwork::Always, false, true));
        assert!(!animated(Artwork::OnHover, false, true));
        assert!(animated(Artwork::OnHover, true, true));
        assert!(!animated(Artwork::Off, true, true));
    }

    #[test]
    fn size_and_labels_reflow_without_changing_watch_format() {
        let default = CardStyle::default();
        for inner in [366., 480., 1140., 1736.] {
            let bounds = Bounds {
                side: 0.,
                end: inner,
                w: inner,
                h: 720.,
            };
            let (cols, width, h) = grid(inner, default);
            assert_eq!(cols, ((inner + 14.) / 166.).floor().max(2.) as usize);
            assert!((h - (width * 1.46 + 61.)).abs() < 0.01);
            let mut style = default;
            let mut previous = 0.;
            for &w in kinno_windows::customization::WIDTHS {
                style.width = w;
                style.height = w * 3 / 2;
                let sz = rail_size(bounds, style, false);
                assert!(sz.x > previous);
                previous = sz.x;
                let (n, w, _) = grid(inner, style);
                assert!((n as f32 * (w + 15.) - 15. - inner + 8.).abs() < 0.01);
            }
            style = default;
            style.landscape = true;
            let wide = rail_size(bounds, style, false);
            style.hide_labels = true;
            let hidden = rail_size(bounds, style, false);
            assert_eq!(
                rail_size(bounds, style, true),
                rail_size(bounds, default, true)
            );
            assert!((wide.y - hidden.y - 30.).abs() < 0.01);
            assert!((hidden.y / hidden.x - 9. / 16.).abs() < 0.001);
        }
    }

    #[test]
    fn keyboard_preview_respects_delay_dismissal_and_interruption() {
        let ctx = Context::default();
        kinno_windows::theme::install(&ctx);
        let title = Title {
            name: "Fixture".into(),
            ..Default::default()
        };
        let run = |time, enabled, show| {
            let input = RawInput {
                time: Some(time),
                focused: true,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let r = ui.button("Fixture");
                    r.request_focus();
                    if show {
                        let style = CardStyle {
                            hover: enabled,
                            delay_ms: 500,
                            ..Default::default()
                        };
                        preview(&r, style, &title, "Series", false);
                    }
                    assert!(r.has_focus());
                });
            });
        };
        run(0., true, true);
        run(0.4, true, true);
        assert!(!dismiss_preview(&ctx));
        run(0.6, true, true);
        let id = ctx.memory(|m| m.focused()).unwrap();
        ctx.memory_mut(|m| m.surrender_focus(id));
        assert!(dismiss_preview(&ctx));
        assert_eq!(ctx.memory(|m| m.focused()), Some(id));
        run(1.2, true, true);
        assert!(!dismiss_preview(&ctx));
        run(1.3, true, false);
        run(1.4, true, true);
        run(1.8, true, false);
        run(2.2, true, true);
        assert!(!dismiss_preview(&ctx));
        run(3., false, true);
        assert!(!dismiss_preview(&ctx));
    }
}
