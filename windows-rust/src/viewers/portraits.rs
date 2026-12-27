//! The local and account selectors share focus geometry, not identities.
use super::*;

pub(crate) struct Grid {
    columns: usize,
    width: f32,
    gap: f32,
    diameter: f32,
    compact: bool,
    row: Rect,
    centered_count: Option<usize>,
}
pub(crate) struct Face<'a> {
    pub name: &'a str,
    pub image: &'a str,
    pub colour: Color32,
    pub primary: bool,
    pub current: bool,
    pub locked: bool,
    pub status: &'a str,
    pub discovery: bool,
    pub reference: Option<&'a str>,
    pub identifier: Option<&'a str>,
}

fn center(p: &Painter, r: Rect, label: &str, font: FontId, color: Color32) {
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(
        pos2(
            r.center().x - galley.size().x * 0.5,
            r.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}
impl Grid {
    pub fn new(ui: &mut Ui) -> Self {
        Self::layout(ui, None)
    }
    pub fn chooser(ui: &mut Ui, count: usize) -> Self {
        Self::layout(ui, Some(count))
    }
    fn layout(ui: &mut Ui, centered_count: Option<usize>) -> Self {
        let width = (ui.available_width() - 8.).max(1.);
        let compact = width < 620. || ui.ctx().content_rect().height() < 550.;
        let face_size = if compact { 108. } else { 158. };
        let gap = if compact { 8. } else { 16. };
        let columns = (((width + gap) / (face_size + gap)).floor() as usize).clamp(1, 6);
        let cell = ((width + gap) / columns as f32 - gap).min(if compact { 126. } else { 158. });
        let diameter = cell - 18.;
        if let Some(n) = centered_count {
            let rows = n.div_ceil(columns) as f32;
            let height = rows * (diameter + if compact { 79. } else { 88. })
                + if compact { 76. } else { 98. };
            ui.add_space(((ui.clip_rect().height() - height) * 0.43).max(4.));
        }
        let area = slot(ui, if compact { 36. } else { 46. });
        let text = "Who's watching?";
        describe(ui, area, text, true);
        let heading = if centered_count.is_some() { center } else { line };
        heading(
            ui.painter(),
            area,
            text,
            medium(if compact { 27. } else { 36. }),
            FG,
        );
        if centered_count.is_none() {
            ui.add_space(if compact { 12. } else { 20. });
        }
        Self {
            columns,
            width: cell,
            gap,
            diameter,
            compact,
            row: Rect::NOTHING,
            centered_count,
        }
    }
    pub fn face(
        &mut self,
        ui: &mut Ui,
        art: &mut Art,
        index: usize,
        id: &str,
        v: Face<'_>,
    ) -> bool {
        let compact = self.compact;
        let col = index % self.columns;
        if col == 0 {
            self.row = slot(ui, self.diameter + if compact { 79. } else { 88. });
            if let Some(count) = self.centered_count {
                let cells = (count - index).min(self.columns) as f32;
                let span = cells * (self.width + self.gap) - self.gap;
                self.row.min.x = self.row.center().x - span * 0.5;
            }
        }
        let hitbox = rect(
            self.row.left() + col as f32 * (self.width + self.gap),
            self.row.top(),
            self.width,
            self.row.height() - 9.,
        );
        let primary = if v.current {
            "Current"
        } else if v.primary {
            "Primary"
        } else {
            ""
        };
        let status = [primary, v.status]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let mut label = v.name.to_owned();
        if !status.is_empty() {
            label.push_str(", ");
            label.push_str(&status)
        }
        if v.locked {
            label.push_str(", PIN required")
        }
        if let Some(token) = v.reference.or(v.identifier) {
            label.push_str(", ID ");
            label.push_str(token)
        }
        if v.discovery {
            label.push_str(", Discovery ready")
        }
        let resp = hit(ui, id, hitbox, &label, None);
        let p = ui.painter();
        let c = hitbox.center_top() + vec2(0., self.diameter * 0.5 + 7.);
        let radius = self.diameter * 0.5;
        let outer = if resp.is_pointer_button_down_on() {
            radius - 2.
        } else {
            radius
        };
        let fg = FG;
        let tile = Rect::from_center_size(c, Vec2::splat(2. * outer));
        let corners = if compact { 12 } else { 16 };
        p.rect_filled(tile, corners, v.colour);
        if let Some(texture) = art.load(v.image) {
            cover(p, &texture, tile, corners);
        } else {
            icon(p, c, outer, ink(v.colour), Icon::Profile);
        }
        if resp.has_focus() {
            let high = focus::contrast();
            let stroke = if high { Stroke::new(3., Color32::YELLOW) } else { Stroke::new(2., FG) };
            p.rect_stroke(tile.expand(5.), corners + 5, stroke, StrokeKind::Inside);
        } else {
            let alpha = if resp.hovered() { 240 } else if v.current { 170 } else { 35 };
            p.rect_stroke(tile, corners, Stroke::new(1.5, Color32::from_white_alpha(alpha)), StrokeKind::Inside);
        }
        if v.locked {
            let at = tile.right_bottom() - vec2(19., 19.);
            p.circle_filled(at, 13., Color32::from_black_alpha(205));
            icon(p, at, 16., fg, Icon::Lock);
        }
        let y = c.y + radius + if compact { 8. } else { 12. };
        center(
            p,
            rect(hitbox.left(), y, self.width, 26.),
            v.name,
            medium(if compact { 15. } else { 17. }),
            fg,
        );
        center(
            p,
            rect(hitbox.left(), y + 25., self.width, 20.),
            &status,
            body(13.),
            if v.current { FG } else { DIM },
        );
        if let Some(token) = v.identifier {
            center(
                p,
                rect(hitbox.left(), y + 45., self.width, 17.),
                &format!("ID {token}"),
                body(13.),
                DIM,
            );
        }
        resp.on_hover_text(label).clicked()
    }
    pub fn end(&self, ui: &mut Ui) {
        ui.add_space(if self.compact { 3. } else { 14. });
        let r = slot(ui, 16.);
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1., LINE));
    }
}
