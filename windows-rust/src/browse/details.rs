use super::*;
use kinno_windows::customization::{Background,Depth,Details,EpisodeStyle,Section as Part,Surface};
mod sections;
pub(super) use sections::Synopsis;
mod episodes;
mod lead;
fn is_series(t:&Title)->bool{t.kind=="series"||t.episodes.len()>1||t.episodes.first().is_some_and(|e|e.number>0)}

impl Browse{
    pub fn close_find(&mut self,page:&Page)->bool{
        match page{
            Page::Detail(_) if self.finding_episode=>{
                self.finding_episode=false;self.episode_filter.clear();focus::request("episode-find")
            }
            Page::Sources(..) if self.finding_release=>{
                self.finding_release=false;self.release_filter.clear();focus::request("source-find")
            }
            _=>return false,
        }
        true
    }
    pub fn details(&mut self,ui:&mut Ui,art:&mut Art,brand:&Brand,store:&mut kinno_windows::storage::Store,key:&str,status:&Status,pool:&Pool)->Act{
        if self.personal.active(){return self.personal.show(ui,store,pool)}
        if self.reader.active(){return self.reader.show(ui,store,pool)}
        if self.tracker.active(){return self.tracker.show(ui,store,pool)}
        self.related.tick(ui.ctx(),store,key,pool);
        let d=store.data();
        let b=Bounds::get(ui);
        let Some(t)=find(d,key)else{return missing(ui)};
        let mut result=Act::Idle;
        let profile=d.active();
        let layout=Details::read(profile);
        let depth=Depth::read(profile);
        let viewer=Id::new((profile.slot,&profile.identity.owner,&profile.identity.server,&profile.identity.remote_id));
        let body_id=format!("episodes-{}-{}",token(t),viewer.value());
        if layout.overall{self.scores.visible(ui.ctx(),pool,profile,t,false)}
        else{self.scores=Default::default()}
        let ratings=if layout.overall{ratings::get(profile,t,false)}else{Vec::new()};
        let poster=posters::resolve(profile,t,"details","poster");
        let series=is_series(t);
        let lead=lead::Lead::new(ui,b,art,d,t,self.detail_deck.primary(d,t),Id::new((&body_id,"plot")));
        let height=lead.height;
        let episodes=series&&layout.enabled(Part::Episodes);
        let about=kinno_windows::integrations::personal::writable(profile,t)||tracking::available(profile,t)
            ||!ratings.is_empty()||self.scores.failed();
        let base=sections::backdrop(ui,art,b,t,layout.background);
        let scroll=vertical_offset(ui,&body_id);
        let top=rect(0.,0.,b.w,74.);
        if scroll<154.{
            let p=ui.painter().with_clip_rect(top);
            sections::header(&p,art,rect(0.,-scroll,b.w,height),t,base);
            if scroll>0.{p.rect_filled(top,0,BG.gamma_multiply(scroll/154.));}
        }else{ui.painter().rect_filled(top,0,BG);}
        if click(ui,"back",rect(b.side,16.,96.,44.),"Back",Icon::Back,true,Tone::Glass){return Act::Back}
        let labelled=b.w>=600.;
        let folder_width=if labelled{190.}else{48.};
        if click(ui,"add-to",rect(b.end-folder_width,16.,folder_width,44.),"Add to collection",Icon::Folder,labelled,Tone::Glass){return Act::AddTo(t.key())}
        if layout.enabled(Part::Trailers)&&!t.trailer.is_empty(){
            let text=b.w>=735.;
            let width=if text{128.}else{46.};
            if click(ui,"trailer",rect(b.end-folder_width-width-10.,16.,width,44.),"Trailer",Icon::Play,text,Tone::Glass){return Act::Trailer(t.key())}
        }
        let jump=episodes&&t.episodes.len()>1&&ui.input_mut(|i|i.consume_key(Modifiers::CTRL,egui::Key::F));
        if jump{
            self.finding_episode=true;focus::request("episode-search");
        }
        vertical(ui,&body_id,rect(0.,74.,b.w,b.h-74.),|ui|{
            let part=slot(ui,height-74.);
            let r=rect(0.,part.top()-74.,b.w,height);
            sections::header(ui.painter(),art,r,t,base);
            if base==CLEAR {
                let body=rect(0.,r.bottom(),b.w,b.h-r.bottom());
                // Continue both header layers in the same order below the hero.
                sections::shade(ui.painter(),body,BG);
                ui.painter().rect_filled(body,0,Color32::from_black_alpha(208));
            }
            lead.draw(ui,b,r,t,d,&layout,&mut result);
            let left=b.inner();
            let start=ui.cursor().top();
            let mut main=ui.new_child(UiBuilder::new().id_salt("episode-column").max_rect(rect(b.side-4.,start,left+8.,0.)));
            if status.busy&&status.error.is_none()&&t.episodes.is_empty(){
                let r=slot(&mut main,126.);
                let c=pos2(r.left()+81.,r.top()+94.);
                brand.loading(main.painter(),c,0.76);
                let text=tr(if series{"Loading episodes…"}else{"Loading details…"});
                describe(&main,r,text,false);
                main.painter().text(c,Align2::CENTER_CENTER,text,medium(15.),DIM);
            }else if status.error.is_some(){status.set(&mut result,&mut main,tr("Loading details…"))}
            if t.episodes.is_empty()&&!status.busy&&status.error.is_none(){
                note(&mut main,"Episode information is missing. Check the add-on that provides this title.",DIM)
            }else if b.w<790.&&!series&&let Some(e)=t.episodes.first(){
                let action=movie_state(&mut main,t,e,profile.progress.get(&t.episode_key(e)));
                if !matches!(action,Act::Idle){result=action}
            }
            let reviews=profile.discovery.extras.get(key).filter(|_|tmdb::reviews_enabled(profile))
                .map_or(&[][..],|extra|extra.reviews.as_slice());
            let feature=!series && b.w>=1040. && !t.cast.is_empty() && !t.trailer.is_empty()
                && layout.enabled(Part::Cast) && layout.enabled(Part::Trailers)
                && profile.settings.get("meta_screen_settings").is_none_or(|s|s.trim().is_empty());
            let blocks=sections::blocks(&layout,|part|match part{
                Part::Actions|Part::Overview=>false,
                Part::Episodes=>series&&!t.episodes.is_empty(),
                Part::Production=>!t.studios.is_empty()||!t.networks.is_empty()||!t.director.is_empty(),
                Part::Cast=>!t.cast.is_empty(),
                Part::Trailers=>!feature&&!t.trailer.is_empty(),
                Part::Comments=>!reviews.is_empty()||kinno_windows::integrations::comments::eligible(profile,t),
                Part::Details=>!t.description.is_empty()||!t.genres.is_empty()||!t.original_language.is_empty()||!t.runtime.is_empty()||!t.year.is_empty()||!t.country.is_empty()||!t.certification.is_empty()||!t.released.is_empty(),
                Part::Collection|Part::MoreLikeThis=>self.related.available(d,key,part)
            });
            let bounds=Bounds{w:left,side:b.side,end:b.side+left,h:b.h};
            for block in blocks{
                let (part,tab)=block.select(&mut main,bounds,jump);
                if block.includes_episodes()&&part!=Part::Episodes{
                    self.finding_episode=false;
                    self.episode_filter.clear();
                }
                match part{
                    Part::Actions|Part::Overview=>{},
                    Part::Episodes=>{
                        let action=self.episodes(&mut main,art,t,d,&layout,tab);
                        if !matches!(action,Act::Idle){result=action}
                    }
                    Part::Production=>sections::production(&mut main,t,tab),
                    Part::Cast if feature=>{
                        if sections::feature(&mut main,t,depth,art){result=Act::Trailer(t.key())}
                    }
                    Part::Cast=>sections::cast(&mut main,t,depth,tab,art),
                    Part::Comments if !reviews.is_empty()=>sections::reviews(&mut main,reviews,tab,viewer,t),
                    Part::Comments=>self.reader.link(&mut main,profile,t,pool),
                    Part::Trailers=>{
                        if sections::trailer(&mut main,art,t,depth){result=Act::Trailer(t.key())}
                    }
                    Part::Details=>sections::about(&mut main,t,tab,d,pool,&mut self.synopsis,art,poster.as_deref()),
                    Part::Collection|Part::MoreLikeThis=>self.related.show(&mut main,art,bounds,d,key,part,&mut result),
                }
                main.add_space(10.);
            }
            let mut end=main.min_rect().bottom();
            if about{
                let x=b.side;
                let y=end+12.;
                let mut info=ui.new_child(UiBuilder::new().id_salt("info").max_rect(rect(x-4.,y,(b.end-x).min(520.),0.)));
                self.scores.details(&mut info,&ratings);
                self.personal.link(&mut info,d,t);
                self.tracker.link(&mut info,d,t);
                end=end.max(info.min_rect().bottom())
            }
            ui.add_space(end-start+35.);
        });
        result
    }
    fn episodes(&mut self,ui:&mut Ui,art:&mut Art,t:&Title,d:&Data,layout:&Details,tab:bool)->Act{
        let mut result=Act::Idle;
        let seasons=t.episodes.iter().map(|e|e.season).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        let position=self.detail_deck.primary(d,t);
        let current=t.episodes.get(position).unwrap_or(&t.episodes[0]);
        let season=self.season.filter(|n|seasons.contains(n)).unwrap_or(current.season);
        let count=t.episodes.iter().filter(|e|e.season==season).count();
        let close=self.finding_episode;
        let r=slot(ui,68.);
        let (cols,width)=episodes::columns(r.width());
        let pages=!close&&layout.episodes==EpisodeStyle::Horizontal&&count>cols&&r.width()>=340.;
        let tools=if pages{r.right()-102.}else{r.right()};
        let multiple=t.episodes.len()>1;
        let mix=Key::Shuffle.on(d)&&kinno_windows::shuffle::eligible(t)&&!close;
        let marked=kinno_windows::shuffle::mode(d,t).is_some();
        let room=tools-r.left();
        let tool=if !multiple{0.}else if close{82.}else if room>if mix{540.}else{400.}{166.}else{46.};
        let mix_w=if !mix{0.}else if room>400.{if marked{142.}else{120.}}else{46.};
        let season_name=if season==0{tr("Specials").to_owned()}else{format!("Season {season}")};
        let title=if close{tr("Search").to_owned()}else if !tab{tr("Episodes").to_owned()}
            else if seasons.len()>1{format!("{} seasons",seasons.len())}else{season_name.clone()};
        let p=ui.painter();
        let mut label=rect(r.left(),r.top(),room-tool-mix_w-14.,r.height());
        if !close&&label.width()>195.&&let Some(url)=d.active().discovery.extras.get(&t.key()).and_then(|e|e.seasons.get(&season)){
            art.paint(p,rect(label.left(),r.center().y-26.,36.,52.),url,&season_name,6);
            label.min.x+=48.;
        }
        let font=bold(if r.width()>=430.{23.}else{21.});
        if close{
            describe(ui,label,&title,true);
            line(p,label,&title,font,FG);
        }else{
            let summary=format!("{count} {}",if count==1{"episode"}else{"episodes"});
            let summary=if !tab&&seasons.len()==1{format!("{season_name}  ·  {summary}")}else{summary};
            let name=rect(label.left(),label.center().y-25.,label.width(),28.);
            let detail=rect(label.left(),label.center().y+4.,label.width(),22.);
            describe(ui,name,&title,true);
            describe(ui,detail,&summary,false);
            line(p,name,&title,font,FG);
            line(p,detail,&summary,body(14.5),DIM);
        }
        if mix{
            let area=rect(tools-tool-mix_w-if multiple{7.}else{0.},r.center().y-22.,mix_w,44.);
            if click(ui,"shuffle",area,if marked{"Shuffle on"}else{"Shuffle"},Icon::Shuffle,mix_w>46.,if marked{Tone::Selected}else{Tone::Neutral}){
                return Act::Go(Page::Shuffle(t.key()))
            }
        }
        if multiple{
            let button=rect(tools-tool,r.center().y-22.,tool,44.);
            if if close{text_button(ui,"episode-find",button,"Done",Tone::Neutral)}else{click(ui,"episode-find",button,"Find an episode",Icon::Search,tool>46.,Tone::Neutral)}{
                self.finding_episode=!close;self.episode_filter.clear();
                focus::request(if close{"episode-find"}else{"episode-search"});
            }
        }
        let mut enter=false;
        if self.finding_episode{
            let r=slot(ui,61.);
            (_,enter)=search(ui,"episode-search",rect(r.left(),r.top(),r.width(),48.),&mut self.episode_filter,"Episode title or number in any season");
        }else if seasons.len()>1{
            let mut idx=seasons.iter().position(|n|*n==season).unwrap_or(0);
            let names=seasons.iter().map(|n|if *n==0{tr("Specials").into()}else{format!("Season {n}")}).collect::<Vec<_>>();
            let b=Bounds{w:r.width(),side:r.left(),end:r.right(),h:r.height()};
            tabs(ui,b,"season",None,&names.iter().map(String::as_str).collect::<Vec<_>>(),&mut idx);
            self.season=Some(seasons[idx]);
        }
        let query=self.episode_filter.trim().to_lowercase();
        let matches=t.episodes.iter().enumerate().filter(|(_,e)|{
            if self.finding_episode{episode_matches(e,&query)}
            else{seasons.len()==1||Some(e.season)==self.season}
        }).collect::<Vec<_>>();
        if enter&&let Some((i,_))=matches.iter().find(|(_,e)|!e.unavailable){
            focus::return_to(&format!("episode-{i}"));
            result=Act::Go(Page::Sources(t.key(),*i));
        }
        let cards=episodes::Cards::new(t,d.active(),layout);
        if layout.episodes==EpisodeStyle::Horizontal&&!matches.is_empty(){
            let height=width*0.5625+105.;
            let rail=slot(ui,height+19.);
            let id=format!("episode-strip-{:?}-{}",self.season,self.finding_episode);
            if pages&&matches.len()>cols{
                episodes::pager(ui,&id,r,cols,width,matches.len());
            }
            horizontal(ui,&id,rail,|ui|{
                for (n,&(i,e)) in matches.iter().enumerate(){
                    if n>0{ui.add_space(12.)}
                    let (area,_)=ui.allocate_exact_size(vec2(width,height),Sense::hover());
                    cards.paint(ui,art,i,e,area,&mut result);
                }
            });
        }else{
            let h=if r.width()>=550.{114.}else{95.};
            for &(i,e) in &matches{
                let row=slot(ui,h);
                cards.paint(ui,art,i,e,row,&mut result);
            }
        }
        if matches.is_empty(){
            note(ui,"No episodes match. Try an episode number or a shorter title.",DIM);
        }else if enter&&matches.iter().all(|(_,e)|e.unavailable){
            note(ui,"These episodes haven’t been released yet.",DIM)
        }
        result
    }
}

pub(super) fn episode_matches(e:&Episode,q:&str)->bool{
    if q.is_empty(){return true}
    if q.as_bytes().iter().all(u8::is_ascii_digit){return q.parse::<u32>()==Ok(e.number)}
    let words=format!("{} s{}e{} s{:02}e{:02} season {} episode {}",e.label(),e.season,e.number,e.season,e.number,e.season,e.number).to_lowercase();
    q.split_whitespace().all(|word|words.contains(word))
}

#[test]
fn find_ignores_the_active_season(){
    let e=Episode{number:3,season:2,title:"Changing light".into(),..Default::default()};
    for q in ["changing","3","s02e03","s2e3","s2 e3","season 2 episode 3"]{assert!(episode_matches(&e,q),"{q}")}
    assert!(!episode_matches(&e,"4"));
}


pub fn handoff(ui:&mut Ui,art:&mut Art,d:&Data,key:&str)->Act{
    let Some(t)=find(d,key)else{return missing(ui)};
    let Ok(url)=crate::platform::external(&t.trailer)else{return missing(ui)};
    let b=Bounds::get(ui);
    let r=rect(0.,0.,b.w,b.h);
    let p=ui.painter();
    let image=if t.art.is_empty(){&t.poster}else{&t.art};
    art.paint(p,r,image,&t.name,0);
    fade(p,r,Color32::from_black_alpha(227),Color32::from_black_alpha(40),false);
    fade(p,r,Color32::from_black_alpha(35),BG,true);
    let width=b.inner().min(545.);
    let x=if b.w>880.{b.side+23.}else{b.side+5.};
    let top=(b.h*0.57-137.).clamp(17.,(b.h-247.).max(20.));
    let kicker=rect(x,top,width,23.);
    describe(ui,kicker,"Trailer",false);
    line(p,kicker,"TRAILER",medium(14.),ACCENT);
    let mut layout=egui::text::LayoutJob::simple(t.name.clone(),bold(if b.w<610.{30.}else{44.}),FG,width);
    layout.wrap.max_rows=if b.h<480.{1}else{2};
    let title=p.layout_job(layout);
    let target=Rect::from_min_size(pos2(x,top+32.),title.size());
    describe(ui,target,&t.name,true);p.galley(target.min,title,FG);
    let host=url.host_str().unwrap_or_default();
    let hint="Open this trailer in your default browser?";
    let r=rect(x,target.bottom()+19.,width,27.);
    line(p,r,hint,body(if b.w<410.{15.}else{17.}),FG);
    let address=r.translate(vec2(0.,28.));
    line(p,address,host,medium(16.),DIM);
    describe(ui,r.union(address),&format!("{hint} {host}"),false);
    let y=address.bottom()+22.;
    if text_button(ui,"cancel-handoff",rect(x,y,111.,51.),"Cancel",Tone::Neutral){return Act::Back}
    if click(ui,"open-handoff",rect(x+122.,y,184.,51.),"Open browser",Icon::Next,true,Tone::Primary){return Act::Handoff(t.trailer.clone())}
    Act::Idle
}


fn release_date(iso:&str)->String{
    use ::time::{Date,macros::format_description};
    let Some(iso)=iso.get(..10)else{return String::new()};
    Date::parse(iso,format_description!("[year]-[month]-[day]")).ok()
        .and_then(|day|day.format(format_description!("[day padding:none] [month repr:short] [year]")).ok())
        .unwrap_or_default()
}

fn watched(ui:&Ui,area:Rect,t:&Title,progress:Option<&Progress>)->Act{
    let seen=progress.is_some_and(|v|v.completed);
    if click(ui,"watched-0",area,if seen{"Mark unwatched"}else{"Mark watched"},if seen{Icon::Check}else{Icon::Empty},true,if seen{Tone::Selected}else{Tone::Glass}){Act::Watched(t.key(),0)}else{Act::Idle}
}
fn movie_state(ui:&mut Ui,t:&Title,e:&Episode,progress:Option<&Progress>)->Act{
    if e.unavailable{return Act::Idle}
    let watched=progress.is_some_and(|v|v.completed);
    let at=progress.map_or(0.,Progress::resume);
    let date=release_date(if e.released.is_empty(){&t.released}else{&e.released});
    let caption=if watched{"Mark unwatched"}else{"Mark watched"};
    let label=if watched{"Watched".to_owned()}else if at>0.{format!("Paused at {}",time(at))}
        else if !date.is_empty(){format!("Released {date}")}else{String::new()};
    let compact=ui.available_width()<423.&&!label.is_empty();
    let r=slot(ui,if compact{103.}else{74.});
    let area=rect(r.left()-1.,r.top()+9.,if watched{184.}else{167.},47.);
    let resp=button(ui,"watched-0",area,caption,Some(if watched{Icon::Check}else{Icon::Empty}),true,
        if watched{Tone::Selected}else{Tone::Neutral});
    let p=ui.painter();
    if !label.is_empty(){
        let x=if compact{r.left()}else{area.right()+21.};
        let y=if compact{area.bottom()+4.}else{area.center().y-13.};
        let bounds=rect(x,y,r.right()-x,26.);
        describe(ui,bounds,&label,false);
        line(p,bounds,&label,medium(15.),if at>0.||watched{FOCUS}else{DIM});
    }
    if let Some(v)=progress&&at>0.{
        progress_bar(p,rect(r.left()-14.,r.bottom()-13.,r.width()+28.,20.),v)
    }else{p.hline(r.x_range(),r.bottom()-2.,Stroke::new(1.,LINE));}
    if resp.clicked(){Act::Watched(t.key(),0)}else{Act::Idle}
}
