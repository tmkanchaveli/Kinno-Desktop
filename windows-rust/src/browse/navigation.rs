//! One floating toolbar. The menu overlays the current page without moving its rails.
use super::*;

pub(crate) const HEIGHT: f32 = 56.;
fn key() -> Id {
    Id::new("navigation-panel")
}
pub(crate) fn open(ctx: &Context) -> bool {
    ctx.data(|m| m.get_temp::<Id>(key()).is_some())
}
pub(crate) fn dismiss(ctx: &Context) -> bool {
    if !open(ctx) {
        return false;
    }
    ctx.data_mut(|m| m.remove::<Id>(key()));
    focus::request("menu");
    ctx.request_repaint();
    true
}
pub(crate) fn active(ctx: &Context, page: &Page, d: &Data) -> bool {
    let Some(scope) = ctx.data(|m| m.get_temp::<Id>(key())) else {
        return false;
    };
    if scope != Id::new((page.label(), d.active_slot)) || d.active().needs_pin() {
        ctx.data_mut(|m| m.remove::<Id>(key()));
        return false;
    }
    true
}

fn tool(ui: &Ui, id: &str, x: f32, label: &str, glyph: Option<Icon>, background: bool) -> bool {
    let r = rect(x, 6., 42., 44.);
    let response = hit(ui, id, r, label, None);
    let p = ui.painter();
    let face = press(r.shrink2(vec2(4., 5.)), &response);
    if background || response.hovered() || response.has_focus() {
        p.circle_filled(
            face.center(),
            face.width() / 2.,
            Color32::from_black_alpha(if response.hovered() { 194 } else { 114 }),
        );
    }
    hover(p, face, 18, &response);
    if response.has_focus() {
        outline(p, r, 21)
    }
    icon(p, face.center(), 17., FG, glyph.unwrap_or(Icon::Sidebar));
    label_tooltip(response, label).clicked()
}
pub(crate) fn search_field(b: Bounds) -> Option<Rect> {
    (b.w >= 655.).then(|| rect(b.end - 119. - 300., 7., 300., 42.))
}
pub fn top(ui: &Ui, brand: &Brand, art: &mut Art, d: &Data, active: Page) -> Act {
    controls(ui, brand, art, d, active, false)
}

// Keep the scroll viewport below the controls for keyboard reveal, but
// paint the moving content through the gap between the control groups.
pub(super) fn overlay(
    ui: &mut Ui,
    brand: &Brand,
    art: &mut Art,
    d: &Data,
    active: Page,
    feed: &str,
) -> Act {
    let scrolled = vertical_offset(ui, feed) > 8.;
    let layer = LayerId::new(Order::Middle, ui.id().with("media-toolbar"));
    let toolbar = ui.new_child(UiBuilder::new().layer_id(layer).max_rect(rect(
        0.,
        0.,
        ui.max_rect().width(),
        HEIGHT,
    )));
    controls(&toolbar, brand, art, d, active, scrolled)
}

pub(super) fn feed(ui: &mut Ui, id: &str, b: Bounds, draw: impl FnOnce(&mut Ui)) {
    vertical(ui, id, rect(0., HEIGHT, b.w, b.h - HEIGHT), |ui| {
        // Keep the scrolling viewport below the floating controls. Only the
        // artwork and labels can pass underneath their reserved input area.
        let stack = egui::UiStackInfo::default().with_tag_value("kinno-toolbar", HEIGHT);
        ui.scope_builder(UiBuilder::new().ui_stack_info(stack), |ui| {
            let mut clip = ui.clip_rect();
            clip.min.y = 0.;
            ui.set_clip_rect(clip);
            draw(ui);
        });
    });
}

fn controls(ui: &Ui, brand: &Brand, art: &mut Art, d: &Data, active: Page, scrolled: bool) -> Act {
    let b = Bounds::media(ui);
    let p = ui.painter();
    let back = !matches!(active, Page::Home | Page::Live | Page::Sports);
    let x = if b.w < 510. { 5. } else { 9. };
    let mut action = Act::Idle;
    if scrolled {
        let fill = Color32::from_black_alpha(238);
        p.rect_filled(rect(x, 9., if back { 126. } else { 83. }, 38.), 19, fill);
        p.rect_filled(rect(b.w - x - 126., 9., 126., 38.), 19, fill);
    }
    if tool(ui, "menu", x, tr("Menu"), None, !scrolled) {
        ui.data_mut(|m| m.insert_temp(key(), Id::new((active.label(), d.active_slot))));
        focus::request("nav-home");
        ui.ctx().request_repaint();
    }
    if back && tool(ui, "back", x + 43., tr("Back"), Some(Icon::Back), !scrolled) {
        return Act::Back;
    }
    let start = x + if back { 92. } else { 49. };
    let right = b.w - x;
    let end = right - 128.;
    let width = if !scrolled && end - start > 175. {
        102.
    } else {
        28.
    };
    let logo = rect(start, 12., width, 32.);
    brand.paint_key(
        p,
        if scrolled { logo.shrink(4.) } else { logo },
        if width > 30. { "word" } else { "mark" },
    );
    if active == Page::Home {
        describe(ui, logo, tr("Home"), true);
    } else {
        let logo_button = hit(ui, "home", logo.expand2(vec2(4., 6.)), tr("Home"), None);
        if logo_button.has_focus() {
            outline(p, logo_button.rect, 8)
        }
        if logo_button.clicked() {
            return Act::Go(Page::Home);
        }
    }
    if active != Page::Search {
        let room = end - start - if end - start > 175. { 112. } else { 38. };
        let w = if room >= 220. { room.min(300.) } else { 42. };
        let search = rect(end - w, 6., w, 44.);
        let response = hit(ui, "search", search, tr("Search"), None);
        let face = press(search.shrink2(vec2(3., 5.)), &response);
        p.rect_filled(
            face,
            18,
            Color32::from_black_alpha(if scrolled { 237 } else { 145 }),
        );
        p.rect_stroke(
            face,
            18,
            Stroke::new(1., Color32::from_white_alpha(45)),
            StrokeKind::Inside,
        );
        hover(p, face, 18, &response);
        icon(p, face.left_center() + vec2(18., 0.), 16., FG, Icon::Search);
        if w > 50. {
            let prompt = tr("Search by title, genre or network");
            line(
                p,
                rect(
                    face.left() + 36.,
                    face.top(),
                    face.width() - 46.,
                    face.height(),
                ),
                prompt,
                body(13.),
                rgb(0xd2d2d2),
            );
        }
        if response.has_focus() {
            outline(p, search, 21)
        }
        if response.clicked() {
            action = Act::Go(Page::Search)
        }
        if w <= 50. {
            label_tooltip(response, tr("Search"));
        }
    }
    if active == Page::Library {
        icon(p, pos2(end + 23., 28.), 17., FG, Icon::Library);
    } else if tool(
        ui,
        "library",
        end + 2.,
        tr("Library"),
        Some(Icon::Library),
        false,
    ) {
        action = Act::Go(Page::Library)
    }
    if active == Page::Settings {
        icon(p, pos2(end + 65., 28.), 17., FG, Icon::Settings);
    } else if tool(
        ui,
        "settings",
        end + 44.,
        tr("Settings"),
        Some(Icon::Settings),
        false,
    ) {
        action = Act::Go(Page::Settings)
    }
    let profile = d.active();
    let mut name = format!("{}   ·   {}", tr("Profiles"), profile.name);
    if profile.identity.remote_index.is_some()
        && profile.admitted
        && profile
            .account
            .as_ref()
            .is_some_and(|a| a.official() && profile.identity.accepts(a))
    {
        name.push_str("   ·   ");
        name.push_str(tr("Kinno account"));
    }
    let r = rect(right - 42., 6., 42., 44.);
    let response = hit(ui, "profiles", r, &name, None);
    let avatar = press(
        Rect::from_center_size(r.center(), vec2(29., 29.)),
        &response,
    );
    crate::viewers::avatar(ui, avatar, profile, art);
    p.circle_stroke(
        avatar.center(),
        avatar.width() * 0.5 + 1.,
        Stroke::new(
            1.,
            Color32::from_white_alpha(if response.hovered() { 212 } else { 60 }),
        ),
    );
    if response.has_focus() {
        outline(p, r, 21)
    }
    if label_tooltip(response, &name).clicked() {
        action = Act::Go(Page::Profiles)
    }
    action
}

pub(crate) fn panel(ui: &mut Ui, active: &Page, d: &Data) -> Act {
    let entries = [
        ("nav-home", "Home", Icon::Home, Page::Home),
        ("nav-search", "Search", Icon::Search, Page::Search),
        (
            "nav-explore",
            "Explore",
            Icon::Compass,
            Page::Explore(Default::default()),
        ),
        ("nav-library", "Library", Icon::Library, Page::Library),
        ("nav-history", "History", Icon::Clock, Page::History),
        (
            "nav-downloads",
            "Downloads",
            Icon::Download,
            Page::Downloads,
        ),
        ("live", "Live TV", Icon::Live, Page::Live),
        ("sports", "Sports", Icon::Sports, Page::Sports),
        ("nav-profiles", "Profiles", Icon::Users, Page::Profiles),
        ("nav-settings", "Settings", Icon::Settings, Page::Settings),
    ];
    let visible = entries
        .iter()
        .filter(|e| e.3.enabled(d))
        .collect::<Vec<_>>();
    let b = Bounds::get(ui);
    let h = (b.h - HEIGHT - 14.).min(33. * visible.len() as f32);
    let pane = rect(8., HEIGHT, 184., h + 10.);
    if ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|v| !pane.contains(v))
    }) {
        dismiss(ui.ctx());
        return Act::Idle;
    }
    let p = ui.painter();
    p.rect_filled(pane, 14, Color32::from_rgba_unmultiplied(27, 26, 26, 247));
    p.rect_stroke(
        pane,
        14,
        Stroke::new(1., Color32::from_white_alpha(39)),
        StrokeKind::Inside,
    );
    let arrow = ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, egui::Key::ArrowUp) {
            -1
        } else if i.consume_key(Modifiers::NONE, egui::Key::ArrowDown) {
            1
        } else {
            0
        }
    });
    let mut target = None;
    vertical(ui, "navigation", pane.shrink(5.), |ui| {
        if arrow != 0 {
            let current = ui.memory(|m| m.focused());
            if let Some(i) = visible
                .iter()
                .position(|e| Some(ui.make_persistent_id(e.0)) == current)
            {
                ui.memory_mut(|m| m.move_focus(FocusDirection::None));
                let next = (i as i32 + arrow).rem_euclid(visible.len() as i32) as usize;
                focus::request(visible[next].0);
            }
        }
        for (id, label, glyph, page) in visible {
            let label = tr(label);
            let r = slot(ui, 33.);
            let selected = active.label() == page.label();
            let resp = hit(ui, id, r, label, Some(selected));
            let p = ui.painter();
            if selected || resp.hovered() || resp.has_focus() {
                p.rect_filled(
                    r.shrink(1.),
                    8,
                    Color32::from_white_alpha(if resp.hovered() {
                        47
                    } else if selected {
                        32
                    } else {
                        18
                    }),
                );
            }
            if selected {
                p.rect_stroke(
                    r.shrink(1.),
                    8,
                    Stroke::new(1., HAIRLINE),
                    StrokeKind::Inside,
                );
            }
            let ink = if selected || resp.hovered() || resp.has_focus() {
                FG
            } else {
                rgb(0xd8d8d8)
            };
            icon(p, r.left_center() + vec2(19., 0.), 16., ink, *glyph);
            line(
                p,
                rect(r.left() + 37., r.top(), r.width() - 45., r.height()),
                label,
                if selected { medium(13.) } else { body(13.5) },
                ink,
            );
            if resp.has_focus() {
                outline(p, r, 9)
            }
            if resp.clicked() {
                target = Some(page.clone())
            }
        }
    });
    if let Some(page) = target {
        dismiss(ui.ctx());
        focus::return_to("menu");
        if page.label() != active.label() {
            return Act::Go(page);
        }
    }
    Act::Idle
}
