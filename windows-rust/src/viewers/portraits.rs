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
        let face_size = if compact { 110. } else { 176. };
        let gap = if compact { 8. } else { 20. };
        let columns = (((width + gap) / (face_size + gap)).floor() as usize).clamp(1, 6);
        let cell = ((width + gap) / columns as f32 - gap).min(if compact { 142. } else { 176. });
        let diameter = (cell - 18.).min(if compact { 120. } else { 158. });
        if let Some(n) = centered_count {
            let rows = n.div_ceil(columns) as f32;
            let height = rows * (diameter + if compact { 79. } else { 88. })
                + if compact { 112. } else { 164. };
            ui.add_space(((ui.clip_rect().height() - height) * 0.44).max(4.));
        }
        let area = slot(ui, if compact { 49. } else { 69. });
        let text = "Who's watching?";
        describe(ui, area, text, true);
        let heading = if centered_count.is_some() { center } else { line };
        heading(
            ui.painter(),
            area,
            text,
            if compact { medium(34.) } else { body(58.) },
            Color32::from_rgb(245, 240, 230),
        );
        ui.add_space(if compact { 13. } else { 35. });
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
        let fg = Color32::from_rgb(245, 240, 230);
        let amber = Color32::from_rgb(255, 165, 68);
        let tint = v.colour.gamma_multiply(0.27);
        p.circle_filled(c, outer, tint);
        let r = outer - if compact { 4. } else { 6. };
        if let Some(texture) = art.load(v.image) {
            cover(
                p,
                &texture,
                Rect::from_center_size(c, Vec2::splat(2. * r)),
                r.ceil() as u8,
            );
        } else {
            p.circle_filled(c, r, v.colour);
            icon(p, c, 1.02 * r, ink(v.colour), Icon::Profile);
        }
        if v.current {
            p.circle_stroke(c, r, Stroke::new(2., fg));
        }
        if resp.hovered() {
            p.circle_stroke(c, outer - 2., Stroke::new(3., amber));
        }
        if resp.has_focus() {
            p.circle_stroke(c, outer + 2., Stroke::new(5., BG));
            p.circle_stroke(c, outer + 2., Stroke::new(2.5, FOCUS));
        }
        if v.locked {
            let at = c + vec2(0.69, 0.69) * outer;
            p.circle_filled(at, 15., BG);
            icon(p, at, 17., fg, Icon::Lock);
        }
        let y = c.y + radius + if compact { 8. } else { 12. };
        center(
            p,
            rect(hitbox.left(), y, self.width, 26.),
            v.name,
            medium(if compact { 17. } else { 20. }),
            fg,
        );
        center(
            p,
            rect(hitbox.left(), y + 25., self.width, 20.),
            &status,
            medium(if compact { 13. } else { 15. }),
            amber,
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
