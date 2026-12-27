use super::*;

pub(super) struct Block {
    group: Option<u8>,
    members: Vec<Part>,
}

// Keep the first available member's position. Empty groups disappear and a
// lone survivor renders directly, without a one-button tab bar.
pub(super) fn blocks(settings: &Details, available: impl Fn(Part) -> bool) -> Vec<Block> {
    let mut result: Vec<Block> = Vec::new();
    for row in &settings.rows {
        if !row.enabled || !row.section.editable() || !available(row.section) {
            continue;
        }
        let group = settings.group(row.section);
        if group.is_some()
            && let Some(block) = result.iter_mut().find(|b| b.group == group)
        {
            block.members.push(row.section);
        } else {
            result.push(Block { group, members: vec![row.section] });
        }
    }
    result
}

fn name(section: Part) -> &'static str {
    match section {
        Part::Actions => "Actions",
        Part::Overview => "Overview",
        Part::Episodes => "Episodes",
        Part::Production => "Production",
        Part::Cast => "Cast",
        Part::Comments => "Comments",
        Part::Trailers => "Trailers",
        Part::Details => "Details",
        Part::Collection => "Collection",
        Part::MoreLikeThis => "More like this",
    }
}

impl Block {
    pub(super) fn select(&self, ui: &mut Ui, b: Bounds, jump: bool) -> (Part, bool) {
        if self.members.len() == 1 { return (self.members[0], false); }
        let group = self.group.expect("only grouped sections share a block");
        let id = format!("detail-tabs-{group}");
        let key = ui.make_persistent_id((&id, self.members.iter().map(|s| *s as u8).collect::<Vec<_>>()));
        let mut selected = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or(0);
        if jump && let Some(i) = self.members.iter().position(|s| *s == Part::Episodes) {
            selected = i;
        }
        let names = self.members.iter().map(|s| tr(name(*s))).collect::<Vec<_>>();
        tabs(ui, b, &id, None, &names, &mut selected);
        ui.data_mut(|d| d.insert_temp(key, selected));
        (self.members[selected], true)
    }
    pub(super) fn includes_episodes(&self) -> bool { self.members.contains(&Part::Episodes) }
}

// Use the same hero and fades at the top in every mode. The chosen material
// continues underneath it as the viewer scrolls through the sections.
pub(super) fn backdrop(ui: &Ui, art: &mut Art, b: Bounds, t: &Title, mode: Background) -> Color32 {
    let body = rect(0., 0., b.w, b.h);
    let p = ui.painter();
    match mode {
        Background::Normal => BG,
        Background::Cinematic => {
            art.hero(p, body, t);
            p.rect_filled(body, 0, Color32::from_black_alpha(46));
            Color32::TRANSPARENT
        }
        Background::DominantColor => {
            // Follow the very same key as Art::hero. Do not start a second
            // request for poster fallback while the preferred still loads.
            let color = kinno_windows::home_preferences::hero_images(t)
                .into_iter().find(|key| !art.failed(key))
                .and_then(|key| art.dominant(key)).unwrap_or(Color32::BLACK);
            // Keep the artwork hue legible even when the still is mostly shadow.
            // Cap its contribution so a white backdrop never creates a grey floor.
            let peak = color.r().max(color.g()).max(color.b()).max(16) as f32;
            let tint = |c:u8| (c as f32 * 16. / peak).round() as u8;
            let base = Color32::from_rgb(BG.r()+tint(color.r()), BG.g()+tint(color.g()), BG.b()+tint(color.b()));
            p.rect_filled(body, 0, base);
            if let Some(key)=kinno_windows::home_preferences::hero_images(t).into_iter().find(|key|!art.failed(key)){
                art.ambient(p,body,key);
            }
            base
        }
    }
}

pub(super) fn header(p: &Painter, art: &mut Art, r: Rect, t: &Title, base: Color32) {
    if base!=CLEAR { art.hero(p,r,t) }
    let end=if base==CLEAR{Color32::from_black_alpha(208)}else{base};
    fade(p,rect(r.left(),r.top(),r.width(),135.),Color32::from_black_alpha(184),CLEAR,true);
    let split=(r.height()*0.47).min((r.height()-345.).max(40.));
    let start=r.top()+split;
    let middle=(r.bottom()-230.).max(start+1.);
    let dark=Color32::from_black_alpha(165);
    fade(p,rect(r.left(),start,r.width(),middle-start),CLEAR,dark,true);
    fade(p,rect(r.left(),middle,r.width(),r.bottom()-middle),dark,end,true);
}

fn heading(ui: &mut Ui, text: &str) {
    let text=tr(text);
    let r = slot(ui, 46.);
    describe(ui, r, text, true);
    line(ui.painter(), r, text, bold(if r.width() > 430. { 18. } else { 17. }), FG);
}
fn fact(ui:&mut Ui,name:&str,value:&str,inset:f32) {
    if value.is_empty(){return}
    let label=tr(name);
    let available=(ui.available_width()-8.-inset).max(1.);
    let label_width=(available*0.4).min(205.);
    let value_width=(available-label_width-16.).max(1.);
    let l=text_size(ui.painter(),label,medium(13.5),label_width,usize::MAX);
    let v=text_size(ui.painter(),value,body(14.),value_width,usize::MAX);
    let mut r=slot(ui,43f32.max(l.y.max(v.y)+17.));
    r.min.x+=inset;
    let p=ui.painter();
    p.hline(r.x_range(),r.bottom()-1.,Stroke::new(1.,Color32::from_white_alpha(29)));
    paragraph(p,rect(r.left(),r.center().y-l.y/2.,label_width,l.y+2.),label,medium(13.5),DIM,usize::MAX);
    let width=(v.x+2.).min(value_width);
    paragraph(p,rect(r.right()-width,r.center().y-v.y/2.,width,v.y+2.),value,body(14.),FG,usize::MAX);
    describe(ui,r,&format!("{label}  {value}"),false);
}

pub(super) fn production(ui:&mut Ui,t:&Title,tab:bool){
    if !tab{heading(ui,"Production")}
    for (label,values) in [("Directed by",&t.director),("Written by",&t.writer),("Created by",&t.creator),("Network",&t.networks),("Studios",&t.studios)]{
        fact(ui,label,&values.join(", "),0.);
    }
}

pub(super) fn cast(ui:&mut Ui,t:&Title,depth:Depth,tab:bool,art:&mut Art){
    if !tab {heading(ui,"Cast")}
    let cols=((ui.available_width()/118.).floor() as usize).clamp(2,20);
    let scope=ui.make_persistent_id((token(t),"all-cast"));
    let all=ui.data(|data|data.get_temp(scope).unwrap_or(false));
    let shown=if all{t.cast.len()}else{t.cast.len().min(cols)};
    let size=if ui.available_width()>580.{80.}else{72.};
    let roles=!t.cast_roles.is_empty();
    ui.add_space(10.);
    for group in t.cast[..shown].chunks(cols){
        let row=slot(ui,size+if roles{79.}else{57.});
        if !ui.is_rect_visible(row){continue}
        let pitch=(row.width()/cols as f32).min(144.);
        for (i,name) in group.iter().enumerate(){
            let x=row.left()+pitch*i as f32;
            let image=rect(x+(pitch-size)*0.5,row.top()+3.,size,size);
            let ink=[0x283d4c,0x443339,0x3c384e,0x243f40,0x493a2e];
            let p=ui.painter();
            let radius=(size*0.5) as u8;
            if let Some(tex)=t.cast_photos.get(name).and_then(|url|art.frame(p.ctx(),url,false)){
                cover(p,&tex,image,radius);
            }else{
                p.circle_filled(image.center(),size*0.5,rgb(ink[name.bytes().map(usize::from).sum::<usize>()%ink.len()]));
                let initials=name.split_whitespace().filter_map(|s|s.chars().next()).take(2).collect::<String>().to_uppercase();
                p.text(image.center(),Align2::CENTER_CENTER,initials,medium(20.),FG);
            }
            card_style::depth(p,image,radius,depth,Surface::Cast);
            let text=rect(x+3.,image.bottom()+9.,pitch-6.,35.);
            centered(p,text,name,medium(14.),FG,2);
            let mut label=name.clone();
            if let Some(role)=t.cast_roles.get(name){
                let y=text.top()+text_size(p,name,medium(14.),text.width(),2).y+2.;
                centered(p,rect(text.left(),y,text.width(),31.),role,body(12.5),DIM,2);
                label.push_str(&format!(", {role}"));
            }
            describe(ui,rect(x,row.top(),pitch,row.height()),&label,false);
        }
    }
    if t.cast.len()>cols{
        let row=slot(ui,46.);
        let label=if all{tr("Show less").into()}else{format!("{}  ({})",tr("All cast"),t.cast.len())};
        if click(ui,"all-cast",rect(row.left(),row.top(),159.,44.),&label,if all{Icon::Up}else{Icon::Down},true,Tone::Neutral){
            ui.data_mut(|d|d.insert_temp(scope,!all));
        }
    }
}
pub(super) fn trailer(ui: &mut Ui, art: &mut Art, t: &Title, depth: Depth, tab:bool) -> bool {
    if !tab { heading(ui, "Trailers") }
    let w=ui.available_width().min(274.);
    let row=slot(ui,w*0.5625+40.);
    let thumb=rect(row.left(),row.top()+3.,w,w*0.5625);
    let area=rect(row.left(),row.top(),w,row.height());
    let resp=hit(ui,"trailer-watch",area,&format!("Watch trailer, {}",t.name),None);
    let p=ui.painter();
    art.paint(p,thumb,if t.art.is_empty(){&t.poster}else{&t.art},"",8);
    card_style::depth(p,thumb,8,depth,Surface::Trailers);
    let hot=resp.hovered()||resp.has_focus();
    p.circle_filled(thumb.center(),21.,if hot{FG}else{EDGE});
    icon(p,thumb.center(),17.,if hot{INK}else{FG},Icon::Play);
    line(p,rect(thumb.left(),thumb.bottom()+5.,w,23.),tr("Watch trailer"),medium(14.),FG);
    if resp.has_focus(){outline(p,thumb,9)}
    resp.clicked()
}
#[derive(Default)]
pub(crate) struct Synopsis {
    scope: Option<Id>,
    pending: Option<kinno_windows::tasks::Ticket<String>>,
    full: Option<String>,
    expanded: bool,
    failed: bool,
}

pub(super) fn about(ui: &mut Ui, t: &Title, tab: bool, d: &Data, pool: &Pool, state: &mut Synopsis,art:&mut Art,poster:Option<&str>) {
    use kinno_windows::providers::clipped_summary;
    if !tab { heading(ui, "Details") }
    if !t.description.is_empty() && clipped_summary(&t.description) {
        let lookup = (clipped_summary(&t.description) && tmdb::configured(d) && t.server.is_none()
            && matches!(t.kind.as_str(), "movie" | "series"))
            .then(|| std::iter::once(&t.id).chain(&t.external_ids).find(|id| tmdb::imdb(id))).flatten();
        let scope = lookup.map(|id| Id::new((d.active().slot,&t.kind,id,&t.description,tmdb::language(d))));
        if state.scope != scope {
            *state = Synopsis { scope, ..Default::default() };
        }
        if let Some(result) = kinno_windows::tasks::Ticket::take(&mut state.pending) {
            state.full = result.ok().filter(|s| !s.is_empty() && !clipped_summary(s));
            state.expanded = state.full.is_some();
            state.failed = state.full.is_none();
        }
        let text = state.full.as_ref().filter(|_| state.expanded).unwrap_or(&t.description);
        let width = (ui.available_width()-12.).clamp(1., 720.);
        let height = text_size(ui.painter(),text,body(16.),width,usize::MAX).y;
        heading(ui,"About");
        let r = slot(ui,height+21.);
        describe(ui,r,text,false);
        paragraph(ui.painter(),rect(r.left(),r.top()+3.,width,height+4.),text,body(16.),FG,usize::MAX);
        if let Some(id) = lookup {
            if state.failed { note(ui,"TMDB couldn’t provide a complete synopsis.",DIM) }
            let label = if state.pending.is_some() { "Loading synopsis…" }
                else if state.expanded { "Show original" }
                else if state.failed { "Try TMDB again" }
                else { "Full synopsis from TMDB" };
            let row = slot(ui,57.);
            if text_button(ui,"full-synopsis",rect(row.left(),row.top(),row.width().min(232.),43.),label,Tone::Neutral)
                && state.pending.is_none() {
                if state.full.is_some() {
                    state.expanded = !state.expanded;
                } else if let Ok(client) = tmdb::Client::from_data(d) {
                    let (kind,id)=(t.kind.clone(),id.clone());
                    state.failed=false;
                    state.pending=Some(pool.submit(ui.ctx(),move |a,_| {
                        client.watching_preview(a,&kind,&id).map(|v|v.description)
                    }));
                } else {
                    state.failed=true;
                }
            }
        }
    }
    let code=t.original_language.split(['-','_']).next().unwrap_or_default();
    let language=kinno_windows::labels::LANGUAGES.iter().find(|v|v.0.eq_ignore_ascii_case(code)).map_or(t.original_language.as_str(),|v|v.1);
    let released=release_date(&t.released);
    let facts=[("Release date",if released.is_empty(){t.year.clone()}else{released}),
        ("Runtime",lead::duration(t)),("Certification",t.certification.clone()),
        ("Origin country",t.country.clone()),("Original language",language.to_owned()),("Genres",t.genres.join(", "))];
    let fields=facts.iter().filter(|(_,value)|!value.is_empty()).collect::<Vec<_>>();
    if fields.is_empty(){return}
    let cover=poster.filter(|_|ui.available_width()>610.).and_then(|key|art.load(key));
    let inset=if cover.is_some(){122.}else{0.};
    let y=ui.cursor().top();
    for (label,value) in fields{fact(ui,label,value,inset)}
    if let Some(tex)=cover{
        let frame=rect(ui.max_rect().left()+4.,y,99.,148.);
        kinno_windows::theme::cover(ui.painter(),&tex,frame,9);
        describe(ui,frame,&format!("Poster for {}",t.name),false);
        ui.add_space((y+150.-ui.cursor().top()).max(0.));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grouping_follows_saved_order_and_only_offers_available_sections() {
        let mut layout = Details { tabs:true, ..Default::default() };
        let visible = |s| matches!(s, Part::Production|Part::Cast|Part::Episodes|Part::Trailers);
        let groups = blocks(&layout, visible);
        assert_eq!(groups[0].members, [Part::Episodes, Part::Cast, Part::Trailers]);
        assert_eq!(groups[1].members, [Part::Production]);
        layout.rows.iter_mut().find(|r| r.section == Part::Episodes).unwrap().enabled=false;
        let groups = blocks(&layout, |s| visible(s) && s != Part::Cast);
        assert_eq!(groups[0].members, [Part::Trailers]);
        assert_eq!(groups[1].members, [Part::Production]);
        layout.rows.reverse();
        assert_eq!(blocks(&layout, visible)[1].members, [Part::Trailers, Part::Cast]);
    }
    #[test]
    fn list_ungroups_only_episodes_and_restores_its_slot() {
        let mut layout = Details { tabs:true, episodes: EpisodeStyle::List, ..Default::default() };
        let visible=|s|matches!(s,Part::Episodes|Part::Cast|Part::Trailers);
        assert_eq!(blocks(&layout,visible)[0].members,[Part::Episodes]);
        assert_eq!(blocks(&layout,visible)[1].members,[Part::Cast,Part::Trailers]);
        layout.episodes=EpisodeStyle::Horizontal;
        assert_eq!(blocks(&layout,visible).len(),1);
        layout.tabs=false;
        assert_eq!(blocks(&layout,visible).len(),3);
    }
}

// TMDB does not provide reliable spoiler flags. Only reveal full review text
// on an explicit action, and never add hidden text to the accessibility tree.
pub(super) fn reviews(ui:&mut Ui,entries:&[(String,String)],tab:bool,viewer:Id,t:&Title){
    if !tab{heading(ui,"Comments")}
    let id=ui.make_persistent_id((viewer,token(t),"tmdb-reviews",entries));
    let open=ui.data(|v|v.get_temp::<usize>(id)).filter(|n|*n<entries.len());
    let columns=((ui.available_width()/310.).floor() as usize).clamp(1,5);
    let row=slot(ui,106.);
    let pitch=((row.width()+12.)/columns as f32).min(440.);
    let mut choice=open;
    let start=ui.data(|d|d.get_temp::<usize>(id.with("start"))).unwrap_or(0).min(entries.len().saturating_sub(columns));
    for (n,(author,_)) in entries.iter().enumerate().skip(start).take(columns){
        let r=rect(row.left()+(n-start) as f32*pitch,row.top()+3.,pitch-12.,90.);
        let response=hit(ui,&format!("review-{n}"),r,&format!("TMDB review by {author}, may contain spoilers"),Some(open==Some(n)));
        let p=ui.painter();
        p.rect_filled(r,12,if response.hovered()||response.has_focus(){HOVER}else{PANEL});
        let text=rect(r.left()+16.,r.top()+16.,r.width()-32.,25.);
        line(p,text,author,medium(16.),FG);
        line(p,text.translate(vec2(0.,30.)),if open==Some(n){"Hide review"}else{"Read review  ·  TMDB"},medium(14.),FOCUS);
        icon(p,pos2(r.right()-27.,r.bottom()-31.),16.,DIM,if open==Some(n){Icon::Up}else{Icon::Down});
        if response.has_focus(){outline(p,r,12)}
        if response.clicked(){choice=if open==Some(n){None}else{Some(n)}}
    }
    if let Some(n)=choice&&let Some((_,text))=entries.get(n){
        let width=(ui.available_width()-12.).min(780.);
        let h=text_size(ui.painter(),text,body(16.),width,usize::MAX).y;
        let r=slot(ui,h+20.);
        if choice!=open{ui.scroll_to_rect(row.union(r),Some(Align::Min));}
        describe(ui,r,text,false);
        paragraph(ui.painter(),rect(r.left(),r.top()+4.,width,h+3.),text,body(16.),FG,usize::MAX);
    }
    let footer=slot(ui,if entries.len()>columns{48.}else{28.});
    let warning="Reviews may contain spoilers";
    line(ui.painter(),rect(footer.left(),footer.top(),footer.width()-if entries.len()>columns{110.}else{0.},footer.height()),warning,body(14.),DIM);
    describe(ui,footer,warning,false);
    if entries.len()>columns{
        for (prev,x,label,icon) in [(true,footer.right()-99.,"Previous reviews",Icon::Previous),(false,footer.right()-45.,"Next reviews",Icon::Next)]{
            if (if prev{start>0}else{start+columns<entries.len()})&&click(ui,if prev{"reviews-prev"}else{"reviews-next"},rect(x,footer.top(),44.,44.),label,icon,false,Tone::Neutral){
                let offset=if prev{start.saturating_sub(columns)}else{(start+columns).min(entries.len()-columns)};
                ui.data_mut(|d|d.insert_temp(id.with("start"),offset));
                choice=None;
                focus::request(format!("review-{offset}"));
            }
        }
    }
    ui.data_mut(|d|d.insert_temp(id,choice.unwrap_or(usize::MAX)));
}
