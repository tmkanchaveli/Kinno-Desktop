//! Local notices are readable offline. Fetch public names only on request.
use super::*;
use kinno_windows::{
    focus,
    notices::{CREDITS, Catalog, Directory, PRIVACY_URL, Person},
    tasks::{Pool, Ticket},
};

#[derive(Default, PartialEq, Clone, Copy)]
enum Section {
    #[default]
    Main,
    Licenses,
    Credits,
    People(Directory),
}
#[derive(Default)]
pub(crate) struct About {
    section: Section,
    query: String,
    catalog: Option<Catalog>,
    loading: Option<Ticket<Catalog>>,
    people: Vec<Person>,
    fetching: Option<Ticket<Vec<Person>>>,
    document: Option<(usize, String)>,
    link: Option<(String, String)>,
    error: String,
}
impl About {
    pub fn back(&mut self) -> bool {
        self.error.clear();
        if let Some((id, _)) = self.link.take() {
            focus::request(id);
            return true;
        }
        if let Some((i, _)) = self.document.take() {
            focus::request(format!("license-{i}"));
            return true;
        }
        let id = match self.section {
            Section::Main => return false,
            Section::Licenses => "about-licenses",
            Section::Credits => "about-credits",
            Section::People(Directory::Contributors) => "about-contributors",
            Section::People(Directory::Supporters) => "about-supporters",
        };
        *self = Self::default();
        focus::request(id);
        true
    }
    fn open(&mut self, ui: &Ui, pool: &Pool, section: Section) {
        self.section = section;
        self.error.clear();
        match section {
            Section::People(Directory::Contributors) if !kinno_windows::net::isolated() => {
                focus::request("original-contributors");
                return;
            }
            Section::People(dir) => {
                self.fetching = Some(pool.submit(ui.ctx(), move |a, alive| dir.load(a, alive)))
            }
            Section::Licenses => {
                self.loading = Some(pool.submit(ui.ctx(), |_, _| Catalog::packaged()))
            }
            _ => {}
        }
        focus::request("back");
    }
    fn confirm(&mut self, id: &str, url: &str) {
        self.link = Some((id.to_string(), url.to_string()));
        focus::request("cancel-link");
    }
    fn main(&mut self, ui: &mut Ui, engine: &str, brand: &Brand, pool: &Pool, update:&mut crate::upgrade::Update) {
        let r = slot(ui, 76.);
        brand.paint(ui.painter(), rect(r.left() + 7., r.top() + 12., 46., 50.));
        let x = r.left() + 68.;
        let title = rect(x, r.top() + 7., r.width() - 70., 31.);
        line(ui.painter(), title, concat!("Kinno ",env!("CARGO_PKG_VERSION")), bold(23.), FG);
        line(
            ui.painter(),
            title.translate(vec2(0., 27.)),
            if cfg!(windows) { "Windows   ·   x64" }
            else if cfg!(target_arch = "aarch64") { "macOS   ·   Apple Silicon" }
            else { "macOS   ·   Intel" },
            body(15.),
            DIM,
        );
        let platform = if cfg!(windows) { "Windows, x64" }
            else if cfg!(target_arch = "aarch64") { "macOS, Apple Silicon" } else { "macOS, Intel" };
        describe(ui, r, &format!("Kinno {}, {platform}", env!("CARGO_PKG_VERSION")), false);
        if let Some(details) = crate::shell::report() {
            caption(ui, "Last unexpected exit");
            note(ui, &details, FG);
            note(ui, kinno_windows::device_text!("Saved on this ", " only. No viewing history or account details."), DIM);
            let area = slot(ui, 54.);
            if text_button(ui, "dismiss-crash", rect(area.left(),area.top(),168.,42.), "Dismiss report", Tone::Neutral) {
                if crate::shell::dismiss() {
                    focus::request("about-privacy");
                } else {
                    self.error = "Couldn't remove the report. Check access to Kinno's data folder.".into()
                }
            }
        }
        update.show(ui,pool);
        let r = slot(ui, 66.);
        if row(
            ui,
            "about-privacy",
            r,
            "Privacy policy",
            "Open nuvio.tv in your browser",
            Some(Icon::Lock),
            None,
        )
        .clicked()
        {
            self.confirm("about-privacy", PRIVACY_URL)
        }
        for (id, title, hint, icon, section) in [
            (
                "about-licenses",
                "Licenses",
                "Search installed notices",
                Icon::Paper,
                Section::Licenses,
            ),
            (
                "about-credits",
                "Credits",
                "Data, software and artwork",
                Icon::Star,
                Section::Credits,
            ),
            (
                "about-contributors",
                "Contributors",
                "People behind the project",
                Icon::Users,
                Section::People(Directory::Contributors),
            ),
            (
                "about-supporters",
                "Supporters",
                "Community members",
                Icon::Smile,
                Section::People(Directory::Supporters),
            ),
        ] {
            let r = slot(ui, 66.);
            if row(ui, id, r, title, hint, Some(icon), None).clicked() {
                self.open(ui, pool, section)
            }
        }
        ui.add_space(12.);
        note(ui, engine, DIM);
        note(ui, kinno_windows::tmdb::NOTICE, DIM);
    }
    fn licenses(&mut self, ui: &mut Ui) {
        let Some(catalog) = &self.catalog else { return };
        if catalog.partial() {
            note(
                ui,
                "Some files are missing or damaged. Available notices are listed below.",
                FOCUS,
            );
        }
        let r = slot(ui, 62.).shrink2(vec2(1., 7.));
        let (_, enter) = search(
            ui,
            "license-search",
            r,
            &mut self.query,
            "Find software or a license",
        );
        let mut found = 0;
        for (i, e) in catalog
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.matches(&self.query))
        {
            found += 1;
            let r = slot(ui, 66.);
            if row(
                ui,
                &format!("license-{i}"),
                r,
                &e.title,
                if i == 1 { "Runtime and distribution notes" } else { &e.subtitle },
                None,
                None,
            )
            .clicked()
                || (enter && found == 1)
            {
                match catalog.text(i) {
                    Ok(text) => {
                        self.document = Some((i, text));
                        focus::request("back");
                    }
                    Err(e) => self.error = e,
                }
                break;
            }
        }
        if found == 0 {
            note(ui, "No matching notices. Try a name or license type.", DIM)
        }
    }
    pub fn show(&mut self, ui: &mut Ui, engine: Option<&str>, brand: &Brand, pool: &Pool, update:&mut crate::upgrade::Update) -> Act {
        if let Some(result) = Ticket::take(&mut self.loading) {
            match result {
                Ok(c) => {
                    self.catalog = Some(c);
                    focus::request("license-search")
                }
                Err(e) => self.error = e,
            }
        }
        if let Some(result) = Ticket::take(&mut self.fetching) {
            match result {
                Ok(rows) => self.people = rows,
                Err(e) => self.error = e,
            }
        }
        let name = if self.link.is_some() {
            "Open in browser?"
        } else if self.document.is_some() {
            "License text"
        } else {
            match self.section {
                Section::Main => "About Kinno",
                Section::Licenses => "Licenses",
                Section::Credits => "Credits",
                Section::People(Directory::Contributors) => "Contributors",
                Section::People(Directory::Supporters) => "Supporters",
            }
        };
        if head(ui, name, None) {
            return Act::Back;
        }
        let b = Bounds::get(ui);
        let width = b
            .inner()
            .min(if self.document.is_some() { 810. } else { 640. });
        let area = rect((b.w - width) * 0.5 - 4., 78., width + 8., b.h - 86.);
        let scroll = if let Some((i, _)) = &self.document {
            format!("notice-{i}")
        } else {
            name.into()
        };
        vertical(ui, &scroll, area, |ui| {
            if let Some((_, target)) = &self.link {
                note(ui, "Your browser will open this address.", DIM);
                note(ui, target, FG);
                if !self.error.is_empty() {
                    note(ui, &self.error, ERROR)
                }
                let r = slot(ui, 62.);
                if text_button(
                    ui,
                    "open-link",
                    rect(r.left(), r.top() + 7., 158., 48.),
                    "Open browser",
                    Tone::Primary,
                ) {
                    match crate::platform::open_https(target) {
                        Ok(()) => {
                            self.back();
                        }
                        Err(e) => self.error = e,
                    }
                } else if text_button(
                    ui,
                    "cancel-link",
                    rect(r.left() + 169., r.top() + 7., 105., 48.),
                    "Cancel",
                    Tone::Neutral,
                ) {
                    self.back();
                }
                return;
            }
            if self.loading.is_some() || self.fetching.is_some() {
                note(ui, "Loading…", DIM);
                return;
            }
            if !self.error.is_empty() {
                note(ui, &self.error, ERROR);
                let r = slot(ui, 60.);
                if click(
                    ui,
                    "about-retry",
                    rect(r.left(), r.top() + 4., 130., 46.),
                    "Retry",
                    Icon::Retry,
                    true,
                    Tone::Neutral,
                ) {
                    self.open(ui, pool, self.section)
                }
                return;
            }
            if let Some((i, text)) = &self.document {
                if let Some(c) = &self.catalog {
                    caption(ui, &c.entries()[*i].title)
                }
                let page = area.height() * 0.85;
                for (key, delta) in [
                    (Key::PageDown, -page),
                    (Key::PageUp, page),
                    (Key::Home, 1e7),
                    (Key::End, -1e7),
                ] {
                    if ui.input(|i| i.key_pressed(key)) {
                        ui.scroll_with_delta(vec2(0., delta));
                    }
                }
                ui.add(
                    Label::new(RichText::new(text.as_str()).font(body(15.)).color(FG))
                        .wrap()
                        .selectable(true),
                );
                return;
            }
            match self.section {
                Section::Main => self.main(
                    ui,
                    engine.unwrap_or("Checking the playback engine…"),
                    brand,
                    pool,
                    update,
                ),
                Section::Licenses => self.licenses(ui),
                Section::Credits => {
                    for (i, credit) in CREDITS.iter().enumerate() {
                        let id = format!("credit-{i}");
                        let r = slot(ui, 49.);
                        if row(ui, &id, r, credit.title, "", Some(Icon::Compass), None).clicked() {
                            self.confirm(&id, credit.url)
                        }
                        note(ui, credit.detail, DIM);
                        ui.add_space(10.);
                    }
                }
                Section::People(Directory::Contributors) if !kinno_windows::net::isolated() => {
                    note(
                        ui,
                        "Kinno’s contributor list is unavailable. You can view the contributors to the original Nuvio Desktop project on GitHub.",
                        DIM,
                    );
                    let r = slot(ui, 66.);
                    if row(
                        ui,
                        "original-contributors",
                        r,
                        "Nuvio Desktop contributors",
                        "GitHub",
                        Some(Icon::Compass),
                        None,
                    )
                    .clicked()
                    {
                        self.confirm(
                            "original-contributors",
                            &format!("{}/graphs/contributors", CREDITS[0].url),
                        );
                    }
                }
                Section::People(_) => {
                    if self.people.is_empty() {
                        note(ui, "No names are listed yet.", DIM)
                    }
                    let mut target = None;
                    for (i, p) in self.people.iter().enumerate() {
                        let id = format!("person-{i}");
                        if let Some(url) = &p.profile {
                            let r = slot(ui, 66.);
                            if row(ui, &id, r, &p.name, &p.detail, Some(Icon::Profile), None)
                                .clicked()
                            {
                                target = Some((id, url.clone()))
                            }
                        } else {
                            note(ui, &format!("{}   ·   {}", p.name, p.detail), FG);
                        }
                        if let Some(url) = p.support {
                            let r = slot(ui, 60.);
                            let id = format!("person-support-{i}");
                            if text_button(
                                ui,
                                &id,
                                rect(r.left() + 30., r.top() + 7., 148., 44.),
                                "View Ko-fi page",
                                Tone::Neutral,
                            ) {
                                target = Some((id, url.into()))
                            }
                        }
                    }
                    if let Some((id, url)) = target {
                        self.confirm(&id, &url)
                    }
                }
            }
        });
        Act::Idle
    }
}
