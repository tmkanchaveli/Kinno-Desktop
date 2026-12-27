//! Per-viewer presentation and the single PC-wide language choice.
use crate::{art::Art, browse::card_style, widgets::*};
use eframe::egui::{Ui, vec2};
use kinno_windows::{
    customization::{
        self as c, Artwork, Background, Change, Depth, Details, EpisodeStyle, Ratings, Section,
        Style, Surface,
    },
    focus,
    storage::{Save, Store},
    theme::*,
    translation::label as tr,
};

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Page {
    #[default]
    Menu,
    Language,
    Cards,
    Lighting,
    Title,
    Order,
    Edit(Section),
}
impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Menu => "Appearance",
            Self::Language => "App language",
            Self::Cards => "Cards",
            Self::Lighting => "Card depth",
            Self::Title => "Title details",
            Self::Order => "Sections",
            Self::Edit(section) => section_name(section),
        }
    }
    fn key(self) -> String {
        match self {
            Self::Language => "display-language",
            Self::Cards => "display-cards",
            Self::Lighting => "display-depth",
            Self::Title => "display-details",
            Self::Order => "display-order",
            Self::Edit(section) => return format!("section-{section:?}"),
            Self::Menu => "setting-Display",
        }
        .into()
    }
    fn parent(self) -> Self {
        match self {
            Self::Edit(_) => Self::Order,
            Self::Order => Self::Title,
            _ => Self::Menu,
        }
    }
}
fn section_name(s: Section) -> &'static str {
    match s {
        Section::Actions => "Actions",
        Section::Overview => "Overview",
        Section::Episodes => "Episodes",
        Section::Production => "Production",
        Section::Cast => "Cast",
        Section::Comments => "Comments",
        Section::Trailers => "Trailers",
        Section::Details => "Details",
        Section::Collection => "Collection",
        Section::MoreLikeThis => "More like this",
    }
}
#[derive(Default)]
pub(super) struct Editor {
    page: Page,
    confirm: bool,
    error: String,
    saving: Option<Save<Option<&'static str>>>,
}

fn link(ui: &mut Ui, next: &mut Option<Page>, page: Page, subtitle: &str, icon: Icon) {
    let r = slot(ui, 72.).shrink(3.);
    if row(
        ui,
        &page.key(),
        r,
        tr(page.title()),
        subtitle,
        Some(icon),
        None,
    )
    .clicked()
    {
        *next = Some(page)
    }
}
fn switch(ui: &mut Ui, id: &str, title: &str, description: &str, on: bool) -> bool {
    let r = slot(ui, 69.).shrink(3.);
    toggle_row(ui, id, r, tr(title), tr(description), on).clicked()
}
fn option(ui: &mut Ui, id: &str, title: &str, on: bool) -> bool {
    let r = slot(ui, 52.).shrink(3.);
    row(ui, id, r, title, "", None, Some(on)).clicked()
}
fn step(
    ui: &mut Ui,
    id: &str,
    title: &str,
    value: &str,
    less: Option<Change>,
    more: Option<Change>,
    change: &mut Option<Change>,
) {
    let r = slot(ui, 64.);
    let edge = [less.is_none(), more.is_none()];
    let p = ui.painter();
    let x = r.right() - 158.;
    line(
        p,
        rect(r.left() + 10., r.top(), r.width() - 174., 64.),
        tr(title),
        medium(16.),
        FG,
    );
    center_line(p, rect(x + 44., r.top(), 70., 64.), value, medium(15.), FG);
    for (action, icon, left, delta) in [
        ("Decrease", Icon::Minus, x, less),
        ("Increase", Icon::Plus, x + 114., more),
    ] {
        let target = rect(left, r.center().y - 22., 44., 44.);
        if delta.is_none()
            && edge[0] != edge[1]
            && focus::current().as_deref() == Some(&format!("{id}-{action}"))
        {
            focus::request(format!(
                "{id}-{}",
                if edge[0] { "Increase" } else { "Decrease" }
            ));
        }
        if let Some(delta) = delta {
            if click(
                ui,
                &format!("{id}-{action}"),
                target,
                &format!("{} {}, {value}", tr(action), tr(title)),
                icon,
                false,
                Tone::Neutral,
            ) {
                *change = Some(delta);
            }
        } else {
            kinno_windows::theme::icon(p, target.center(), 18., MUTED, icon)
        }
    }
}
fn sample(ui: &mut Ui, art: &mut Art, style: Style, depth: Depth) {
    let wide = style.landscape;
    let width = style.width.clamp(90, 170) as f32 * if wide { 1.42 } else { 0.73 };
    let height = if wide { width * 9. / 16. } else { width * 1.5 };
    let band = slot(ui, height + if style.hide_labels { 16. } else { 44. });
    let p = ui.painter().with_clip_rect(band);
    for (i, (key, name)) in [
        ("fixture:studio", "Studio"),
        ("fixture:arena", "Arena"),
        ("fixture:field", "Stadium"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = rect(
            band.left()
                + ((band.width() - 3. * width - 26.) * 0.5).max(6.)
                + i as f32 * (width + 13.),
            band.top() + 6.,
            width,
            height,
        );
        let rad = style.corners.clamp(0, 40) as u8;
        art.paint(&p, r, key, name, rad);
        card_style::depth(&p, r, rad, depth, Surface::Posters);
        if !style.hide_labels {
            line(
                &p,
                rect(r.left(), r.bottom() + 3., width, 27.),
                tr(name),
                medium(14.),
                FG,
            );
        }
    }
}
impl Editor {
    pub(super) fn back(&mut self) -> bool {
        if self.saving.is_some() { return true; }
        self.error.clear();
        if self.confirm {
            self.confirm = false;
            focus::request("display-reset");
            return true;
        }
        if self.page == Page::Menu {
            return false;
        }
        focus::request(self.page.key());
        self.page = self.page.parent();
        true
    }
    pub(super) fn show(&mut self, ui: &mut Ui, store: &mut Store, art: &mut Art) -> bool {
        let data = store.data();
        let (style, depth, details) = (
            Style::read(data.active()),
            Depth::read(data.active()),
            Details::read(data.active()),
        );
        let b = Bounds::get(ui);
        let width = b.inner().min(650.);
        let title = tr(if self.confirm {
            "Restore defaults"
        } else {
            self.page.title()
        });
        let x = (b.w - width) * 0.5;
        if click(
            ui,
            "back",
            rect(x, 18., 44., 44.),
            "Back",
            Icon::Back,
            false,
            Tone::Neutral,
        ) {
            return true;
        }
        let header = rect(x + 56., 14., width - 56., 52.);
        describe(ui, header, title, true);
        let size = if text_width(ui.painter(), title, bold(28.)) > header.width() {
            21.
        } else if b.w < 520. {
            25.
        } else {
            30.
        };
        line(ui.painter(), header, title, bold(size), FG);
        let mut next = None;
        let mut change = None;
        let mut cancel = false;
        let mut ask = false;
        let mut target = None;
        let key = format!(
            "appearance-{:?}-{}-{}",
            self.page,
            self.confirm,
            self.error.is_empty()
        );
        vertical(
            ui,
            &key,
            rect((b.w - width) * 0.5, 76., width, b.h - 84.),
            |ui| {
                if !self.error.is_empty() {
                    note(ui, &self.error, ERROR)
                }
                if self.confirm {
                    let (prompt, reset) = match self.page {
                        Page::Cards => (
                            "Reset card size, corners, artwork layout and labels? Your preview and animation choices will stay the same.",
                            Change::ResetStyle,
                        ),
                        Page::Lighting => (
                            "Reset lighting and surface choices for this profile?",
                            Change::ResetDepth,
                        ),
                        _ => (
                            "Reset title sections, layout, episode cards and ratings for this profile?",
                            Change::ResetDetails,
                        ),
                    };
                    note(ui, tr(prompt), FG);
                    let r = slot(ui, 66.).shrink2(vec2(6., 9.));
                    let w = (r.width() - 12.) / 2.;
                    cancel = text_button(
                        ui,
                        "display-keep",
                        rect(r.left(), r.top(), w, r.height()),
                        tr("Cancel"),
                        Tone::Neutral,
                    );
                    if text_button(
                        ui,
                        "display-confirm",
                        rect(r.right() - w, r.top(), w, r.height()),
                        tr("Reset"),
                        Tone::Danger,
                    ) {
                        change = Some(reset)
                    }
                    return;
                }
                match self.page {
                    Page::Menu => {
                        let current = c::LANGUAGES
                            .iter()
                            .find(|x| x.0 == c::language(data))
                            .unwrap()
                            .1;
                        caption(ui, tr(kinno_windows::device_text!("This ")));
                        link(
                            ui,
                            &mut next,
                            Page::Language,
                            if c::language(data) == "device" {
                                tr(current)
                            } else {
                                current
                            },
                            Icon::Compass,
                        );
                        caption(
                            ui,
                            &format!("{}   ·   {}", tr("Profile"), data.active().name),
                        );
                        link(
                            ui,
                            &mut next,
                            Page::Cards,
                            &format!(
                                "{}   ·   {} px",
                                tr(if style.landscape {
                                    "Landscape"
                                } else {
                                    "Posters"
                                }),
                                style.width
                            ),
                            Icon::Grid,
                        );
                        link(
                            ui,
                            &mut next,
                            Page::Lighting,
                            tr(if depth.enabled {
                                "Edges and sheen"
                            } else {
                                "Off"
                            }),
                            Icon::Wand,
                        );
                        link(
                            ui,
                            &mut next,
                            Page::Title,
                            tr("Sections, episodes and ratings"),
                            Icon::Film,
                        );
                    }
                    Page::Language => {
                        note(
                            ui,
                            tr(
                                kinno_windows::device_text!("Applies to everyone on this ", ". Untranslated text stays in English."),
                            ),
                            DIM,
                        );
                        for &(code, title) in c::LANGUAGES {
                            if option(
                                ui,
                                &format!("language-{code}"),
                                if code == "device" { tr(title) } else { title },
                                code == c::language(data),
                            ) {
                                change = Some(Change::Language(code.into()))
                            }
                        }
                    }
                    Page::Cards => {
                        sample(ui, art, style, depth);
                        for (id, name, choices, v, apply) in [
                            (
                                "width",
                                "Card size",
                                c::WIDTHS,
                                style.width,
                                Change::Width as fn(i32) -> Change,
                            ),
                            (
                                "radius",
                                "Corners",
                                c::CORNERS,
                                style.corners,
                                Change::Corners,
                            ),
                        ] {
                            step(
                                ui,
                                id,
                                name,
                                &format!("{v} px"),
                                choices.iter().rev().find(|&&n| n < v).copied().map(apply),
                                choices.iter().find(|&&n| n > v).copied().map(apply),
                                &mut change,
                            );
                        }
                        if switch(
                            ui,
                            "hover",
                            "Title previews",
                            "On hover or keyboard focus",
                            style.hover,
                        ) {
                            change = Some(Change::Hover(!style.hover))
                        }
                        if style.hover {
                            let ms = style.delay_ms;
                            step(
                                ui,
                                "delay",
                                "Preview delay",
                                &format!("{:.1} s", ms as f32 / 1000.),
                                (ms > 500).then_some(Change::Delay(ms - 500)),
                                (ms < 5000).then_some(Change::Delay(ms + 500)),
                                &mut change,
                            );
                        }
                        if switch(
                            ui,
                            "landscape",
                            "Landscape artwork",
                            "Prefer wide cards",
                            style.landscape,
                        ) {
                            change = Some(Change::Landscape(!style.landscape))
                        }
                        if switch(
                            ui,
                            "labels",
                            "Title labels",
                            "Show names below cards",
                            !style.hide_labels,
                        ) {
                            change = Some(Change::HideLabels(!style.hide_labels))
                        }
                        if switch(
                            ui,
                            "clearlogo",
                            "Title logos",
                            "Prefer logos on wide cards",
                            style.clearlogo,
                        ) {
                            change = Some(Change::Clearlogo(!style.clearlogo))
                        }
                        caption(ui, tr("Animated artwork"));
                        for (v, name) in [
                            (Artwork::Always, "Always"),
                            (Artwork::OnHover, "On hover or focus"),
                            (Artwork::Off, "Off"),
                        ] {
                            if option(
                                ui,
                                &format!("animation-{v:?}"),
                                tr(name),
                                style.artwork == v,
                            ) {
                                change = Some(Change::Artwork(v))
                            }
                        }
                    }
                    Page::Lighting => {
                        sample(ui, art, style, depth);
                        if switch(
                            ui,
                            "depth",
                            "Card depth",
                            "Light the card edges",
                            depth.enabled,
                        ) {
                            change = Some(Change::Depth(!depth.enabled))
                        }
                        if depth.enabled {
                            if !depth.selected(Surface::Posters) {
                                note(
                                    ui,
                                    tr(
                                        "Poster preview is unlit. Select Posters below to see the effect.",
                                    ),
                                    DIM,
                                )
                            }
                            for (id, name, v, apply) in [
                                (
                                    "edge",
                                    "Edge strength",
                                    depth.edge,
                                    Change::Edge as fn(i32) -> Change,
                                ),
                                (
                                    "coverage",
                                    "Edge coverage",
                                    depth.coverage,
                                    Change::Coverage,
                                ),
                                ("sheen", "Sheen", depth.sheen, Change::Sheen),
                            ] {
                                step(
                                    ui,
                                    id,
                                    name,
                                    &format!("{v}%"),
                                    (v > 0).then(|| apply((v - 5).max(0))),
                                    (v < 100).then(|| apply((v + 5).min(100))),
                                    &mut change,
                                );
                            }
                            caption(ui, tr("Apply to"));
                            for (surface, name) in Surface::ALL.into_iter().zip([
                                "Posters",
                                "Continue watching",
                                "Episode cards",
                                "Cast",
                                "Trailers",
                            ]) {
                                let on = depth.selected(surface);
                                if option(ui, &format!("depth-{surface:?}"), tr(name), on) {
                                    change = Some(Change::Surface(surface, !on))
                                }
                            }
                        }
                    }
                    Page::Title => {
                        link(
                            ui,
                            &mut next,
                            Page::Order,
                            tr("Visibility, order and tabs"),
                            Icon::Sliders,
                        );
                        caption(ui, tr("Background"));
                        for (v, name) in [
                            (Background::Normal, "Normal"),
                            (Background::Cinematic, "Cinematic"),
                            (Background::DominantColor, "Artwork colour"),
                        ] {
                            if option(
                                ui,
                                &format!("background-{v:?}"),
                                tr(name),
                                v == details.background,
                            ) {
                                change = Some(Change::Background(v))
                            }
                        }
                        caption(ui, tr("Episode cards"));
                        for (v, name) in [
                            (EpisodeStyle::Horizontal, "Horizontal"),
                            (EpisodeStyle::List, "List"),
                        ] {
                            if option(
                                ui,
                                &format!("episodes-{v:?}"),
                                tr(name),
                                v == details.episodes,
                            ) {
                                change = Some(Change::Episodes(v))
                            }
                        }
                        if switch(
                            ui,
                            "blur",
                            "Blur unwatched",
                            "Soften episode thumbnails",
                            details.blur,
                        ) {
                            change = Some(Change::Blur(!details.blur))
                        }
                        if switch(
                            ui,
                            "ratings",
                            "Overall ratings",
                            "Show the title score",
                            details.overall,
                        ) {
                            change = Some(Change::Overall(!details.overall))
                        }
                        caption(ui, tr("Episode ratings"));
                        for (v, name) in [
                            (Ratings::All, "All episodes"),
                            (Ratings::Watched, "Watched only"),
                            (Ratings::None, "None"),
                        ] {
                            if option(ui, &format!("rating-{v:?}"), tr(name), v == details.ratings)
                            {
                                change = Some(Change::Ratings(v))
                            }
                        }
                    }
                    Page::Order => {
                        if switch(
                            ui,
                            "tabs",
                            "Group into tabs",
                            "Up to three per group",
                            details.tabs,
                        ) {
                            change = Some(Change::Tabs(!details.tabs))
                        }
                        note(
                            ui,
                            tr(
                                "Actions and overview stay first. Choose a section to move it or change its visibility.",
                            ),
                            DIM,
                        );
                        for item in details.rows.iter().filter(|item| item.section.editable()) {
                            let summary = if !item.enabled {
                                tr("Hidden").into()
                            } else if let Some(n) = details.group(item.section) {
                                format!("{} {n}", tr("Group"))
                            } else {
                                tr("Visible").into()
                            };
                            link(
                                ui,
                                &mut next,
                                Page::Edit(item.section),
                                &summary,
                                if item.enabled { Icon::Eye } else { Icon::Ghost },
                            )
                        }
                    }
                    Page::Edit(id) => {
                        let enabled = details.enabled(id);
                        if switch(
                            ui,
                            "visible",
                            "Show section",
                            "When content is available",
                            enabled,
                        ) {
                            change = Some(Change::Visible(id, !enabled))
                        }
                        let items: Vec<_> = details
                            .rows
                            .iter()
                            .map(|r| r.section)
                            .filter(|s| s.editable())
                            .collect();
                        let index = items.iter().position(|v| *v == id).unwrap();
                        caption(
                            ui,
                            &format!("{} {} / {}", tr("Position"), index + 1, items.len()),
                        );
                        for (n, key, name, icon) in [
                            (index.wrapping_sub(1), "earlier", "Move up", Icon::Up),
                            (index + 1, "later", "Move down", Icon::Down),
                        ] {
                            if let Some(&other) = items.get(n) {
                                let r = slot(ui, 68.).shrink(3.);
                                if row(
                                    ui,
                                    key,
                                    r,
                                    tr(name),
                                    tr(section_name(other)),
                                    Some(icon),
                                    None,
                                )
                                .clicked()
                                {
                                    change = Some(Change::Move(id, other));
                                    target = Some(if n == 0 {
                                        "later"
                                    } else if n == items.len() - 1 {
                                        "earlier"
                                    } else {
                                        key
                                    });
                                }
                            }
                        }
                        if details.tabs
                            && enabled
                            && id == Section::Episodes
                            && details.episodes == EpisodeStyle::List
                        {
                            note(
                                ui,
                                tr(
                                    "List view keeps episodes separate. Choose horizontal cards to group them in tabs.",
                                ),
                                DIM,
                            );
                        } else if details.tabs && enabled {
                            caption(ui, tr("Tab group"));
                            for (n, name) in [
                                (None, "No group"),
                                (Some(1), "Group 1"),
                                (Some(2), "Group 2"),
                                (Some(3), "Group 3"),
                            ] {
                                if details.can_group(id, n) {
                                    if option(
                                        ui,
                                        &format!("join-{}", n.unwrap_or(0)),
                                        tr(name),
                                        details.group(id) == n,
                                    ) {
                                        change = Some(Change::Group(id, n))
                                    }
                                } else {
                                    note(ui, &format!("{}   ·   {}", tr(name), tr("Full")), DIM)
                                }
                            }
                        }
                    }
                }
                if matches!(self.page, Page::Cards | Page::Lighting | Page::Title) {
                    let r = slot(ui, 76.);
                    ask = click(
                        ui,
                        "display-reset",
                        rect(r.left() + 5., r.top() + 14., 218., 48.),
                        tr("Restore defaults"),
                        Icon::Retry,
                        true,
                        Tone::Neutral,
                    );
                }
            },
        );
        if cancel {
            return true;
        }
        if ask {
            self.error.clear();
            self.confirm = true;
            focus::request("display-keep")
        }
        if let Some(page) = next {
            self.error.clear();
            self.page = page;
            focus::request(match page {
                Page::Language => format!("language-{}", c::language(data)),
                Page::Cards => if style.width > c::WIDTHS[0] {
                    "width-Decrease"
                } else {
                    "width-Increase"
                }
                .into(),
                Page::Lighting => "depth".into(),
                Page::Title => "display-order".into(),
                Page::Order => "tabs".into(),
                Page::Edit(_) => "visible".into(),
                Page::Menu => "display-language".into(),
            })
        }
        if let Some(delta) = change && self.saving.is_none() {
            self.saving = Some(store.save_later(move |data| {
                c::apply(data, delta)?;
                Ok(target)
            }));
        }
        false
    }

    pub(super) fn saving(&self) -> bool { self.saving.is_some() }

    pub(super) fn complete_save(&mut self) {
        if let Some(result) = Save::take(&mut self.saving) {
            match result {
                Ok(target) => {
                    let retry = !self.error.is_empty();
                    self.error.clear();
                    if self.confirm {
                        self.back();
                    } else if let Some(key) = target {
                        focus::request(key)
                    } else if retry && let Some(id) = focus::anchor() {
                        focus::request(id)
                    }
                }
                Err(e) => {
                    self.error = e;
                    focus::request(if self.confirm { "display-keep" } else { "back" })
                }
            }
        }
    }
}
