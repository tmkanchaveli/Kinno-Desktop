use super::*;

// Measure the copy before the scroll area, so a large title or an expanded
// synopsis pushes the controls down instead of covering either of them.
pub(super) struct Lead {
    pub height: f32,
    width: f32,
    title_h: f32,
    title_font: FontId,
    logo: Option<TextureHandle>,
    plot_h: f32,
    plot_font: FontId,
    rows: usize,
    clipped: bool,
    expanded: bool,
    scope: Id,
    index: usize,
    episode: String,
    wide: bool,
    story: String,
}
impl Lead {
    pub fn new(
        ui: &Ui,
        b: Bounds,
        art: &mut Art,
        d: &Data,
        t: &Title,
        index: usize,
        scope: Id,
    ) -> Self {
        let p = ui.painter();
        let wide = b.w >= 790.;
        let width = (b.inner() - if wide { 48. } else { 8. }).min(720.);
        let title_font = bold(if b.h < 390. {
            27.
        } else if wide {
            (b.w * 0.038).clamp(38., 62.)
        } else {
            (b.w * 0.082).clamp(28., 40.)
        });
        let logo = feature_title(t, art);
        let title_h = if let Some(tex) = &logo {
            (width.min(426.) / tex.aspect_ratio()).min(if b.h < 390. {
                42.
            } else if wide {
                104.
            } else {
                76.
            })
        } else {
            text_size(p, &t.name, title_font.clone(), width, 2).y
        };
        let plot_font = body(if wide { 15.5 } else { 14.5 });
        let story = if t.description.is_empty() && t.provider == "local" {
            tr(kinno_windows::device_text!("On this ")).into()
        } else {
            t.description.clone()
        };
        let limit = if b.h < 390. {
            if t.episodes.get(index).is_some_and(|e| e.number > 0) {
                1
            } else {
                2
            }
        } else if wide {
            3
        } else {
            4
        };
        let full = if story.is_empty() {
            0.
        } else {
            text_size(p, &story, plot_font.clone(), width, usize::MAX).y
        };
        let short = text_size(p, &story, plot_font.clone(), width, limit).y;
        let clipped = full > short + 1.;
        let expanded = clipped && ui.data(|v| v.get_temp(scope).unwrap_or(false));
        let rows = if expanded { usize::MAX } else { limit };
        let plot_h = if clipped && !expanded { short } else { full };
        let ep = t.episodes.get(index);
        let at = ep
            .and_then(|e| t.episode_progress(d.active(), e))
            .map_or(0., Progress::resume);
        let episode = if let Some(e) = ep
            && e.number > 0
            && !e.unavailable
        {
            if at > 0. {
                format!("{}    ·    {}", e.label(), time(at))
            } else {
                e.label()
            }
        } else if at > 0. {
            format!("{}   {}", tr("Resume"), time(at))
        } else {
            String::new()
        };
        let content = title_h
            + 87.
            + plot_h
            + if clipped { 42. } else { 0. }
            + if episode.is_empty() { 0. } else { 30. }
            + if wide { 84. } else { 120. };
        let artwork = if wide {
            (b.h * 0.696).min(880.)
        } else {
            (b.h * 0.616).min(572.)
        };
        let height = artwork.max(content + if wide { 100. } else { 86. });
        Self {
            height,
            width,
            title_h,
            title_font,
            logo,
            plot_h,
            plot_font,
            rows,
            clipped,
            expanded,
            scope,
            index,
            episode,
            wide,
            story,
        }
    }

    pub fn draw(
        &self,
        ui: &Ui,
        b: Bounds,
        r: Rect,
        t: &Title,
        d: &Data,
        layout: &Details,
        out: &mut Act,
    ) {
        let p = ui.painter();
        let mid = r.center().x;
        let x = mid - self.width * 0.5;
        let wide = self.wide;
        let h = 44.;
        let buttons = r.bottom() - if wide { 72. } else { 113. };
        let short = b.h < 390.;
        let mut end = buttons - if short { 7. } else { 15. };
        if !self.episode.is_empty() {
            end -= 30.;
            let e = rect(x, end + 4., self.width, 26.);
            center_line(p, e, &self.episode, medium(14.), FOCUS);
            describe(ui, e, &self.episode, false);
        }
        if self.clipped {
            end -= 42.
        }
        let plot = rect(x, end - self.plot_h, self.width, self.plot_h + 2.);
        let score = if layout.overall {
            let values = ratings::get(d.active(), t, false);
            if values.is_empty() {
                t.rating.clone()
            } else {
                values
                    .iter()
                    .take(if wide { 4 } else { 2 })
                    .map(|v| format!("{}  {}", v.label(), v.formatted()))
                    .collect::<Vec<_>>()
                    .join("     ")
            }
        } else {
            String::new()
        };
        let score_h = if score.is_empty() {
            0.
        } else if short {
            26.
        } else {
            32.
        };
        let gap = if short { 35. } else { 50. };
        let title = rect(
            x,
            plot.top() - gap - score_h - self.title_h,
            self.width,
            self.title_h + 2.,
        );
        describe(ui, title, &t.name, true);
        if let Some(tex) = &self.logo {
            let w = self.title_h * tex.aspect_ratio();
            p.image(
                tex.id(),
                rect(mid - w * 0.5, title.top(), w, self.title_h),
                rect(0., 0., 1., 1.),
                Color32::WHITE,
            );
        } else {
            centered(p, title, &t.name, self.title_font.clone(), FG, 2)
        }
        let facts = rect(
            x,
            title.bottom() + if short { 1. } else { 8. },
            self.width,
            24.,
        );
        let genres = t
            .genres
            .iter()
            .take(if wide { 3 } else { 2 })
            .cloned()
            .collect::<Vec<_>>()
            .join(" • ");
        let runtime = duration(t);
        let parts = [t.year.as_str(), &runtime, &genres]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("    ·    ");
        let font = medium(if wide { 14.5 } else { 13. });
        let badge = if t.certification.is_empty() {
            0.
        } else {
            (text_width(p, &t.certification, medium(12.5)) + 16.).min(95.) + 10.
        };
        let width = (text_width(p, &parts, font.clone()) + 3.).min(facts.width() - badge);
        let left = mid - (width + badge) * 0.5;
        center_line(p, rect(left, facts.top(), width, 24.), &parts, font, FG);
        if badge > 0. {
            let area = rect(left + width + 10., facts.top() + 1., badge - 10., 22.);
            p.rect_stroke(
                area,
                5,
                Stroke::new(1., Color32::from_white_alpha(150)),
                StrokeKind::Inside,
            );
            center_line(p, area, &t.certification, medium(12.5), FG);
        }
        describe(ui, facts, &format!("{parts}   {}", t.certification), false);
        if !score.is_empty() {
            let w = (text_width(p, &score, medium(14.)) + 26.).min(self.width);
            let area = rect(
                mid - w / 2.,
                facts.bottom() + if short { 1. } else { 6. },
                w,
                24.,
            );
            icon(
                p,
                area.left_center() + vec2(10., 0.),
                16.,
                rgb(0xffcd54),
                Icon::Star,
            );
            line(
                p,
                rect(area.left() + 24., area.top(), area.width() - 24., 24.),
                &score,
                medium(14.),
                FG,
            );
            describe(ui, area, &score, false);
        }
        if !self.story.is_empty() {
            centered(p, plot, &self.story, self.plot_font.clone(), FG, self.rows);
            describe(ui, plot, &self.story, false)
        }
        if self.clipped
            && click(
                ui,
                "story-toggle",
                rect(mid - 73., plot.bottom(), 146., 42.),
                if self.expanded {
                    "Show less"
                } else {
                    "Read more"
                },
                if self.expanded { Icon::Up } else { Icon::Down },
                true,
                Tone::Quiet,
            )
        {
            ui.data_mut(|v| v.insert_temp(self.scope, !self.expanded));
        }
        let i = self.index;
        let ep = t.episodes.get(i);
        let progress = ep.and_then(|e| t.episode_progress(d.active(), e));
        let at = progress.map_or(0., Progress::resume);
        let name = tr(if at > 0. {
            "Resume"
        } else if progress.is_some_and(|v| v.completed) {
            "Replay"
        } else {
            "Play"
        });
        let label = if let Some(e) = ep
            && e.number > 0
        {
            format!("{name} {}", e.code())
        } else {
            name.to_owned()
        };
        let upcoming = ep.is_some_and(|e| e.unavailable)
            || ep.is_none() && kinno_windows::providers::future(&t.released);
        let play = !upcoming && ep.is_some();
        let mark = play && !is_series(t) && wide;
        let trailer = layout.enabled(Part::Trailers) && !t.trailer.is_empty();
        let saved = d.active().saved.contains(&t.key());
        let full = b.inner() >= 912.;
        let sw = if wide {
            if saved { 122. } else { 90. }
        } else {
            h
        };
        let src = if wide || b.inner() > 364. { 106. } else { h };
        let tw = if full || !wide { 98. } else { h };
        let folder = if full || !wide { 174. } else { h };
        let tools = if trailer { tw + 5. } else { 0. } + folder;
        let primary = (text_width(p, &label, medium(13.5)) + 56.)
            .clamp(122., 224.)
            .min(b.inner() - sw - src - 13.);
        let width = sw
            + if play { primary + src + 10. } else { 0. }
            + if mark { 161. } else { 0. }
            + if wide { tools + 5. } else { 0. };
        let mut next = mid - width * 0.5;
        if play {
            let glyph = if at == 0. && kinno_windows::shuffle::mode(d, t).is_some() {
                Icon::Shuffle
            } else {
                Icon::Play
            };
            if click(
                ui,
                "play",
                rect(next, buttons, primary, h),
                &label,
                glyph,
                true,
                Tone::Primary,
            ) {
                *out = Act::Choose(t.key(), i)
            }
            next += primary + 5.;
            if click(
                ui,
                "sources",
                rect(next, buttons, src, h),
                "Sources",
                Icon::Sources,
                src > h,
                Tone::Glass,
            ) {
                *out = Act::Go(Page::Sources(t.key(), i))
            }
            next += src + 5.;
        } else if focus::waiting_for("play") {
            focus::request("save")
        }
        if click(
            ui,
            "save",
            rect(next, buttons, sw, h),
            if saved { "In Library" } else { "Save" },
            if saved { Icon::Check } else { Icon::Bookmark },
            wide,
            if saved {
                Tone::Selected
            } else if upcoming {
                Tone::Primary
            } else {
                Tone::Glass
            },
        ) {
            *out = Act::Save(t.key())
        }
        next += sw + 5.;
        if mark {
            if let action @ Act::Watched(..) =
                watched(ui, rect(next, buttons, 156., h), t, progress)
            {
                *out = action
            }
            next += 161.;
        }
        let y = if wide {
            buttons
        } else {
            next = mid - tools * 0.5;
            buttons + h + 4.
        };
        if trailer {
            if click(
                ui,
                "trailer",
                rect(next, y, tw, h),
                "Trailer",
                Icon::Film,
                full || !wide,
                Tone::Glass,
            ) {
                *out = Act::Trailer(t.key())
            }
            next += tw + 5.;
        }
        if click(
            ui,
            "add-to",
            rect(next, y, folder, h),
            "Add to collection",
            Icon::Folder,
            folder > h,
            Tone::Glass,
        ) {
            *out = Act::AddTo(t.key())
        }
        if upcoming {
            let date = ep
                .map(|e| e.released.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&t.released);
            let when = format!("Upcoming  {}", release_date(date));
            let area = rect(x, y + h, self.width, 18.);
            center_line(p, area, &when, medium(13.), DIM);
            describe(ui, area, &when, false);
        }
    }
}
pub(super) fn duration(t: &Title) -> String {
    let raw = runtime(t);
    match raw.trim().trim_end_matches("min").trim().parse::<u32>() {
        Ok(n) if n >= 60 && n % 60 == 0 => format!("{}h", n / 60),
        Ok(n) if n >= 60 => format!("{}h {}m", n / 60, n % 60),
        _ => raw.into_owned(),
    }
}
