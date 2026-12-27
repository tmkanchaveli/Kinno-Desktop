//! Small faces, full-size hit targets. Filters never change the active catalog order.
use super::*;

fn paint(
    ui: &Ui,
    id: &str,
    label: &str,
    r: Rect,
    selected: Option<bool>,
    glyph: Option<Icon>,
    pill: bool,
) -> bool {
    let response = hit(ui, id, r, label, selected);
    let p = ui.painter();
    let group = glyph.is_none();
    let face = press(
        r.shrink2(vec2(
            if group { 1. } else { 0. },
            if group { 8. } else { 5. },
        )),
        &response,
    );
    let active = selected == Some(true);
    let radius = if pill {
        16
    } else if group {
        5
    } else {
        7
    };
    if active || !group {
        p.rect_filled(
            face,
            radius,
            rgb(if active {
                if group { 0x565656 } else { 0x414141 }
            } else {
                0x252525
            }),
        );
    }
    hover(p, face, radius, &response);
    if active && pill || focus::contrast() {
        p.rect_stroke(
            face,
            radius,
            Stroke::new(1., if active { FG } else { DIM }),
            StrokeKind::Inside,
        );
    }
    if response.has_focus() {
        outline(p, face.expand(2.), radius + 2)
    }
    let font = if active { medium(12.5) } else { body(12.5) };
    let color = if active || response.hovered() {
        Color32::WHITE
    } else {
        rgb(0xe2e2e2)
    };
    let extra = if group { 0. } else { 19. };
    let w = text_width(p, label, font.clone());
    let x = (face.center().x - (w + extra) * 0.5).max(face.left() + 6.);
    if let Some(glyph) = glyph {
        icon(p, pos2(x + 6.5, face.center().y), 13., color, glyph);
    }
    line(
        p,
        rect(
            x + extra,
            face.top(),
            face.right() - x - extra - 4.,
            face.height(),
        ),
        label,
        font,
        color,
    );
    if w + extra + 11. > face.width() {
        label_tooltip(response, label).clicked()
    } else {
        response.clicked()
    }
}

pub(super) fn types(ui: &Ui, b: Bounds, y: f32, media: usize) -> Option<usize> {
    let tabs = [
        ("explore-all", tr("All types")),
        ("explore-movies", tr("Movies")),
        ("explore-series", tr("Series")),
    ];
    let widths =
        tabs.map(|(_, label)| (text_width(ui.painter(), label, medium(12.5)) + 26.).max(59.));
    let total = widths.iter().sum::<f32>();
    let w = total.min(b.inner() - sort_width(b) - 14.);
    ui.painter()
        .rect_filled(rect(b.side, y + 6., w + 4., 30.), 7, rgb(0x252525));
    let mut x = b.side + 2.;
    let mut change = None;
    for (i, (id, label)) in tabs.into_iter().enumerate() {
        let width = widths[i] * w / total;
        if paint(
            ui,
            id,
            label,
            rect(x, y, width, 42.),
            Some(i == media),
            None,
            false,
        ) && i != media
        {
            change = Some(i)
        }
        x += width;
    }
    change
}

fn sort_width(b: Bounds) -> f32 {
    if b.inner() > 545. { 148. } else { 98. }
}

pub(super) fn sort(ui: &Ui, b: Bounds, y: f32, order: usize) -> bool {
    let labels = if b.inner() > 545. {
        ["Catalog order", "Sort by title", "Sort by year"]
    } else {
        ["Default", "Title", "Year"]
    };
    let width = sort_width(b);
    paint(
        ui,
        "explore-sort",
        tr(labels[order]),
        rect(b.end - width, y, width, 42.),
        None,
        Some(Icon::Sliders),
        false,
    )
}

pub(super) fn category(ui: &mut Ui, source: Option<usize>, label: &str, selected: bool) -> bool {
    let symbol = match source {
        None => Icon::Grid,
        Some(0) => Icon::Film,
        Some(1) => Icon::Monitor,
        Some(2) => Icon::Wand,
        Some(3 | 4) => Icon::Star,
        Some(5) => Icon::Plus,
        Some(6) => Icon::Flame,
        Some(7) => Icon::Strip,
        _ => Icon::Clock,
    };
    let w = (text_width(ui.painter(), label, medium(12.5)) + 45.).clamp(72., 295.);
    let (r, _) = ui.allocate_exact_size(vec2(w, 42.), Sense::hover());
    paint(
        ui,
        &format!("discover-{}", source.map_or(0, |v| v + 1)),
        label,
        r,
        Some(selected),
        Some(symbol),
        true,
    )
}
