use eframe::egui::{self,*};
use kinno_windows::{focus,model::Data,prefs::{Group,Kind,Key},storage::Store,theme::*};
use crate::widgets::*;
mod display;
use kinno_windows::translation::label as tr;
mod colors;
mod rules;
mod fonts;
pub(crate) mod skipping;
pub(crate) use fonts::clear_private_font;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Destination{Display,Back,Account,Profiles,Addons,Import,ClearHistory,OpenFile,About,Live,Downloads,Sync,Collections,Servers,Metadata,Trackers,Plugins,Scores,Posters,Activity,Badges,Cloud,Peers,SkipServices}
impl Destination{
    fn entries()->&'static [(Self,Group,&'static str,&'static str,&'static str)]{
        use Destination::*;
        &[
            (Display,Group::Quick,"Appearance","Language, cards and title details","app language display appearance hover preview delay poster size width edges corner radius sheen depth animated artwork animation landscape labels clearlogo reset layout order section tabs episode style blur unwatched ratings background"),
            (SkipServices,Group::Playback,"Intro services","Find anime intros or share episode timings","skip intro animeskip anime skip introdb api key client id timestamps opening recap outro contribution"),
            (Account,Group::Services,"Kinno account","Choose a profile, read your library or use Watch Party","login server email password connection disconnect party sign in profiles library"),
            (Profiles,Group::Services,"Profiles","Switch profiles or add someone on this PC","user switch guest account"),
            (Metadata,Group::Metadata,"TMDB access","Connect TMDB for discovery, artwork and episode details","tmdb metadata types movie database api access token key disconnect networks genres trending"),
            (Servers,Group::Services,"Media servers","Connect Jellyfin or Emby and choose libraries","server media jellyfin emby address watch state personal collection"),
            (Scores,Group::Metadata,"MDBList ratings","Set up ratings for featured titles and details","imdb tmdb tomatoes myanimelist metacritic letterboxd score audience ratings mdblist api key"),
            (Posters,Group::Metadata,"Custom poster service","Set a poster URL and choose where it appears","custom poster artwork locations template pattern url image screens api key"),
            (Addons,Group::Services,"Add-ons","Manage catalog and playback providers","stremio addons configure enable sources url manifest"),
            (Cloud,Group::Services,"Debrid services","Connect Torbox or Premiumize and browse cloud files","debrid stream prepare link files playback sources provider cloud library account preferred availability filters quality codec sort hdr dolby vision source name template description result limit limits resolution file size advanced rules release group"),
            (Plugins,Group::Services,"Plugins","Review repositories and choose video sources","plugins scrapers repositories scripts network permissions install group"),
            (Trackers,Group::Services,"Watch trackers","Connect a service for lists and viewing progress","trakt simkl mdblist anilist wetrakr publicmetadb sync account connect watchlist scrobble tracking history comments"),
            (Sync,Group::Services,"Library & progress","Sync saved titles and review conflicts","sync pending offline watch progress history conflicts collections account"),
            (Live,Group::Services,"Live TV & guide","Manage playlists and program guides","iptv m3u xmltv epg channels"),
            (Collections,Group::Home,"Collections","Manage saved titles and shelves","library favorites favourites folders collection"),
            (ClearHistory,Group::Home,"Clear search history","Remove recent searches for this profile","privacy searches forget"),
            (Peers,Group::Sources,"Peer playback","Choose whether to show peer sources","p2p torrent torrents peer connections privacy consent stats uploads cache limit location clear size"),
            (Badges,Group::Sources,"Stream badges","Import labels and choose a set for playback","source badges regex rules stream player video show badges in player provider labels"),
            (OpenFile,Group::Sources,"Open a video","Watch a file from this PC","media library file video disk local"),
            (Downloads,Group::Sources,"Downloads","View transfers and offline files","save download offline"),
            (Activity,Group::Pc,"Discord status","See what’s shared and check the connection","discord status privacy pause rich presence local pc"),
            (Import,Group::Pc,"Import settings","Read a copy of the previous Windows data","migration restore old import"),
            (About,Group::Pc,"About Kinno","Privacy, licenses and community","about version updates credits license licences attribution policy privacy supporters contributors community notices playback engine"),
        ]
    }
}
#[derive(Default)]
pub struct Settings{
    display:Option<display::Editor>,
    group:Group,query:String,topics:bool,editor:Option<Key>,draft:String,
    previous_rule:Option<String>,reset_style:bool,
    fonts:fonts::Picker,
    allowed:std::collections::BTreeSet<String>,
    failed:Option<(Key,Option<String>,String)>,notice:String,custom:bool,undo:Option<(Key,String)>,
}

fn id(key:Key)->String{format!("pref-{}",key.spec().id)}
impl Settings{
    pub fn failed_activity_stop(&self)->Option<&str>{
        match &self.failed{
            Some((Key::Activity,value,reason)) if value.as_deref()!=Some("true")=>Some(reason),
            _=>None,
        }
    }
    pub fn drop_font(&mut self,path:&std::path::Path)->bool{
        if self.editor!=Some(Key::Face)||self.failed.is_some(){return false}
        self.fonts.drop_file(path);
        true
    }
    pub fn search_text(&self)->&str{&self.query}
    pub fn title_settings(&mut self,key:Key){
        *self=Self{group:key.spec().group,..Default::default()};
        focus::request(id(key));
    }
    pub fn open_display(&mut self){
        self.display=Some(display::Editor::default());
        focus::request("display-language");
    }
    pub fn mode(&self)->&'static str{
        if self.display.is_some(){"appearance"}else if self.failed.is_some(){"save-error"}else if self.editor.is_some(){"editor"}else if self.topics{"topics"}else{"settings"}
    }
    pub fn back(&mut self)->bool{
        if let Some(editor)=self.display.as_mut(){
            if !editor.back(){self.display=None;focus::request("setting-Display")}
            return true
        }
        if self.reset_style{self.reset_style=false;self.notice.clear();focus::request("style-reset");return true}
        if self.editor==Some(Key::Face)&&self.fonts.back(){return true}
        if let Some((key,_,_))=self.failed.take(){
            focus::request(if self.editor.is_some(){match key.spec().kind{Kind::Swatches(_)=>"custom-color".into(),Kind::Checks(_)=>"apply".into(),Kind::Pick(_)=>format!("option-{}",key.spec().default),_=>"choice-search".into()}}else{id(key)});return true
        }
        if let Some(key)=self.editor.take(){self.draft.clear();self.previous_rule=None;focus::request(id(key));return true}
        if self.topics{self.topics=false;focus::request("topics");return true}
        if !self.query.is_empty(){self.query.clear();focus::request("setting-search");return true}
        if self.custom{self.custom=false;focus::request("changes");return true}
        false
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,art:&mut crate::art::Art,pool:&kinno_windows::tasks::Pool)->Option<Destination>{
        if let Some(editor)=self.display.as_mut(){
            if editor.show(ui,store,art){self.back();}
            return None
        }
        let mut result=None;let mut change=None;
        let data=store.data();let b=Bounds::get(ui);
        let wide=b.w>=810.;
        if self.reset_style{
            if head(ui,"Reset subtitle style?",None){self.back();return None}
            let width=b.inner().min(580.);
            let mut reset=false;
            vertical(ui,"style-reset-confirm",rect((b.w-width)*0.5,84.,width,b.h-92.),|ui|{
                note(ui,&format!("Restore the default font, colors, position, outline and shadow for {}?",data.active().name),FG);
                note(ui,"Your languages, timing and imported fonts stay in place.",DIM);
                if !self.notice.is_empty(){note(ui,&self.notice,ERROR)}
                let r=slot(ui,66.);
                if text_button(ui,"style-keep",rect(r.left(),r.top()+8.,112.,47.),"Cancel",Tone::Neutral){self.back();}
                reset=text_button(ui,"style-confirm",rect(r.left()+124.,r.top()+8.,148.,47.),"Reset style",Tone::Primary)
            });
            if reset{
                match store.edit(kinno_windows::appearance::reset_style){
                    Ok(())=>{self.back();self.notice="Subtitle style reset".into();}
                    Err(e)=>{self.notice=e;focus::request("style-confirm")}
                }
            }
            return None
        }
        if self.editor.is_some_and(|k|k!=Key::Face&&section(k.spec().group,k)=="Subtitle appearance"){
            self.fonts.ensure(ui.ctx(),store,pool,Key::Face.value(data));
        }
        let profile=format!("Profile   ·   {}",data.active().name);
        if let Some((key,proposal,error))=&self.failed{
            let key=*key;let spec=key.spec();
            let description=error.clone();let value=proposal.clone();
            if head(ui,"Settings",Some(&profile)){self.back();return None}
            let w=b.inner().min(620.);let x=(b.w-w)*0.5;
            vertical(ui,"save-failed",rect(x,95.,w,b.h-105.),|ui|{
                caption(ui,spec.group.label());
                if section(spec.group,key)=="Subtitle appearance"{
                    let r=slot(ui,136.).shrink2(vec2(0.,5.));
                    colors::preview(ui,art,r,data,Some((key,value.as_deref().unwrap_or(spec.default))))
                }
                let r=slot(ui,46.);
                line(ui.painter(),r,&spec.title,bold(22.),FG);
                let proposed=key.display(value.as_deref().unwrap_or(spec.default));
                note(ui,&format!("Saved   {}     /     Your change   {proposed}",key.display(key.value(data))),FG);
                if self.failed_activity_stop().is_some()&&Key::Activity.on(data){
                    note(ui,"Sharing stopped. Retry to keep it off when Kinno restarts.",FG);
                }
                note(ui,&description,ERROR);
                let r=slot(ui,58.);
                if click(ui,"retry",rect(r.left(),r.top()+6.,121.,46.),"Retry",Icon::Retry,true,Tone::Primary){change=Some((key,value))}
                if text_button(ui,"discard",rect(r.left()+130.,r.top()+6.,123.,46.),"Cancel",Tone::Neutral){self.back();}
            });
        }else if let Some(key)=self.editor{
            let spec=key.spec();
            let width=b.inner().min(808.);
            let x=(b.w-width)*0.5;
            let heading=if width>560.{31.}else{23.};
            if click(ui,"back",rect(x,17.,45.,45.),"Back",Icon::Back,false,Tone::Neutral){self.back();return None}
            describe(ui,rect(x+58.,12.,width-58.,54.),spec.title,true);
            line(ui.painter(),rect(x+58.,12.,width-58.,54.),spec.title,bold(heading),FG);
            let current=shown(key,data);
            let baseline=key.display(spec.default);
            let field_w=(width-28.)*0.5;
            let y=if b.h<490.{63.}else{83.};
            let p=ui.painter();
            let cards=rect(x,y,width,if b.h<430.{46.}else{75.});
            p.rect_filled(cards,13,SECTION);
            p.rect_stroke(cards,13,Stroke::new(1.,HAIRLINE),StrokeKind::Inside);
            p.vline(cards.center().x,y+12.0..=cards.bottom()-12.,Stroke::new(1.,HAIRLINE));
            let scope=if key.device(){"This PC".into()}else{shorten(&data.active().name,22)};
            let saved=if matches!(spec.kind,Kind::Checks(_)|Kind::Providers|Kind::Pattern){"Saved"}else{"Current"};
            for (i,(label,value))in [(format!("{saved}   ·   {scope}"),current),("Default".into(),baseline)].into_iter().enumerate(){
                let left=cards.left()+16.+i as f32*width*0.5;
                describe(ui,rect(left,y,field_w-10.,cards.height()),&format!("{label}, {value}"),false);
                if b.h<430.{
                    line(p,rect(left,y,field_w-10.,46.),&format!("{}   {value}",if i==0{saved}else{"Default"}),medium(14.),if i==0{ACCENT}else{DIM})
                }else{
                    line(p,rect(left,y+9.,field_w-10.,24.),&label,body(14.),DIM);
                    line(p,rect(left,y+33.,field_w-10.,33.),&value,medium(18.),if i==0{ACCENT}else{FG})
                }
            }
            let mut top=cards.bottom()+if b.h<490.{8.}else{17.};
            match spec.kind{
                Kind::Swatches(values)=>{
                    let region=rect(x,top,width,b.h-top-9.);
                    if let Some(value)=colors::palette(ui,art,data,key,values,&mut self.draft,region){
                        change=Some((key,Some(value)));
                    }
                }
                Kind::Checks(options)=>{
                    let panel_h=(b.h-top-78.).min(72.*options.len()as f32+98.);
                    let r=rect(x-4.,top,width+9.,panel_h);
                    let footer=r.bottom()+12.;
                    vertical(ui,spec.id,r,|ui|{
                        let section=surface(ui);
                        for (i,&(slug,label)) in options.iter().enumerate(){
                            let on=self.allowed.contains(slug);
                            let detail=match slug{
                                "intro"=>"Opening titles and theme songs",
                                "recap"=>"Scenes from earlier episodes",
                                "outro"=>"End titles in a series",
                                "movie-credits"=>"Stop for a scene after the credits",
                                _=>if on{"Selected"}else{"Off"},
                            };
                            let r=slot(ui,69.).shrink2(vec2(6.,1.));
                            if i!=0{ui.painter().hline((r.left()+10.)..=(r.right()-10.),r.top(),Stroke::new(1.,HAIRLINE));}
                            let id=format!("check-{slug}");
                            if toggle_row(ui,&id,r,label,detail,on).clicked(){
                                if on{self.allowed.remove(slug);}else{self.allowed.insert(slug.into());}
                                focus::request(id);
                            }
                        }
                        close_surface(ui,section);
                        if key==Key::PosterScreens{note(ui,"If your service has no image, Kinno keeps the original artwork.",DIM)}
                        if key==Key::AutoSkip{
                            note(ui,"Kinno leaves a section playing when you rewind into it. A scene after the credits always plays.",DIM)
                        }
                    });
                    let count=options.iter().filter(|(k,_)|self.allowed.contains(*k)).count();
                    let text=if count==0{"Save  ·  None".to_owned()}else{format!("Save  ·  {count} selected")};
                    if text_button(ui,"apply",rect(x,footer,194.,48.),&text,Tone::Primary)
                        &&let Ok(value)=serde_json::to_string(&self.allowed){change=Some((key,Some(value)))}
                    if text_button(ui,"cancel",rect(x+204.,footer,110.,48.),"Cancel",Tone::Neutral){self.back();}
                }
                Kind::Providers=>{
                    let plugins=key==Key::PluginList;
                    let (reset,enter)=search(ui,"choice-search",rect(x,top,width,46.),&mut self.draft,if plugins{"Find a plugin"}else{"Find an add-on"});
                    top+=55.;
                    let all=self.allowed.is_empty();
                    let mut providers=std::collections::BTreeMap::new();
                    if plugins{
                        for (key,label) in kinno_windows::selection::options(data){providers.insert(key,(label,true));}
                    }else{
                        for a in data.addons(){
                            let item=providers.entry(a.name.clone()).or_insert((a.name.clone(),false));item.1|=a.enabled
                        }
                    }
                    for (n,name) in self.allowed.iter().enumerate(){
                        providers.entry(name.clone()).or_insert_with(||(if plugins{format!("Unavailable plugin {}",n+1)}else{name.clone()},false));
                    }
                    let mut providers=providers.into_iter().collect::<Vec<_>>();
                    if plugins{providers.sort_by_cached_key(|(_, (label,_))|label.to_lowercase())}
                    let query=self.draft.trim().to_lowercase();
                    let panel_h=(b.h-top-72.).min(65.*(1+providers.len())as f32+8.);
                    let footer=top+panel_h+12.;
                    let r=rect(x-4.,top,width+9.,panel_h);
                    vertical(ui,"provider-toggles",r,|ui|{
                        if reset{ui.scroll_to_cursor(Some(Align::TOP))}
                        if query.is_empty(){
                            let r=slot(ui,65.);
                            if row(ui,"all-providers",r,if plugins{"All enabled plugins"}else{"All add-ons"},if plugins{"Also allow new enabled plugins"}else{"Also allow new add-ons"},Some(Icon::Grid),Some(all)).clicked(){self.allowed.clear()}
                        }
                        let mut visible=0;
                        for (i,(name,(label,enabled))) in providers.into_iter().enumerate(){
                            if !label.to_lowercase().contains(&query){continue}
                            let on=self.allowed.contains(&name);
                            let r=slot(ui,65.);
                            let state=if !enabled{"Unavailable on this profile"}else if on{"Selected"}else if self.allowed.is_empty(){"Select to limit automatic playback"}else{"Manual choice only"};
                            let id=format!("provider-choice-{i}");
                            let clicked=row(ui,&id,r,&label,state,None,Some(on)).clicked();
                            if clicked||enter&&visible==0{
                                if on{self.allowed.remove(&name);}else{self.allowed.insert(name);}
                                focus::request(id)
                            }
                            visible+=1;
                        }
                        if visible==0{note(ui,if plugins{"No matching plugins."}else{"No matching add-ons."},DIM)}
                    });
                    let count=self.allowed.len();
                    let text=if count==0{"Allow all".into()}else{format!("Save  ·  {count} selected")};
                    if text_button(ui,"apply",rect(x,footer,196.,48.),&text,Tone::Primary){
                        if let Ok(value)=serde_json::to_string(&self.allowed){change=Some((key,Some(value)))}
                    }
                    if text_button(ui,"cancel",rect(x+208.,footer,109.,48.),"Cancel",Tone::Neutral){self.back();}
                }
                Kind::Pick(_) if key==Key::Face=>{
                    let area=rect(x,top,width,b.h-top-8.);
                    if self.fonts.show(ui,area,store,pool,art){
                        self.editor=None;self.notice.clear();self.undo=None;focus::request(id(key));
                    }
                    return None
                }
                Kind::Pattern=>{
                    if self.rule_editor(ui,rect(x,top,width,b.h-top-7.)){
                        change=Some((key,Some(self.draft.clone())));
                    }
                }
                Kind::Pick(values)|Kind::Language(values)=>{
                    let mut enter=false;let is_lang=matches!(spec.kind,Kind::Language(_));
                    if is_lang{
                        (_,enter)=search(ui,"choice-search",rect(x,top,width,48.),&mut self.draft,"Find a language");
                        top+=if b.h<490.{55.}else{62.};
                    }
                    if b.h>490.{
                        line(ui.painter(),rect(x,top,width,32.),spec.help,body(15.),DIM);
                        top+=43.;
                    }
                    let mut query=self.draft.trim().to_lowercase();
                    if key==Key::TmdbLanguage{query=query.replace('_',"-")}
                    let language_options=if is_lang{kinno_windows::labels::LANGUAGES}else{&[]};
                    let mut matches=values.iter().chain(language_options).filter(|(code,_)|key.offered(data,code)).filter(|(code,name)|query.is_empty()||name.to_lowercase().contains(&query)||code.eq_ignore_ascii_case(&query)).collect::<Vec<_>>();
                    if !query.is_empty(){matches.sort_by_key(|(code,name)|(!code.eq_ignore_ascii_case(&query),!name.to_lowercase().starts_with(&query)))}
                    else if is_lang{matches.sort_by_key(|(code,_)|!key.value(data).eq_ignore_ascii_case(code))}
                    // Offer imported/script-specific tags alongside the preset choices.
                    let typed;
                    let region;
                    if key==Key::TmdbLanguage{
                        typed=kinno_windows::tmdb::locale(if query.is_empty(){key.value(data)}else{&query});
                        if let Some(code)=typed.as_deref()
                            &&(query.is_empty()||code.contains('-')||matches.is_empty()&&code.len()==2)
                            &&!matches.iter().any(|(v,_)|v.eq_ignore_ascii_case(code)){
                            region=(code,code);
                            matches.insert(0,&region);
                        }
                    }
                    let seed=format!("choice-{}-{}",spec.id,query);
                    vertical(ui,&seed,rect(x-4.,top,width+8.,b.h-top-8.),|ui|{
                        if matches.is_empty(){note(ui,"No languages found. Try a name or a language code.",DIM);return}
                        let cols=if is_lang&&width>675.{2}else{1};
                        for (j,choices)in matches.chunks(cols).enumerate(){
                            let full=slot(ui,58.);
                            let cell=(full.width()+10.)/cols as f32;
                            for (k,&&(value,label)) in choices.iter().enumerate(){
                                let r=rect(full.left()+cell*k as f32,full.top()+2.,cell-10.,54.);
                                let active=key.value(data).eq_ignore_ascii_case(value)&&(key!=Key::PersonalRating||value=="off"||kinno_windows::integrations::choices::effective_rating(data.active()).is_some());
                                let resp=hit(ui,&format!("option-{value}"),r,label,Some(active));
                                if ui.is_rect_visible(r){
                                    let p=ui.painter();
                                    if active{selected(p,r,11)}
                                    else if resp.hovered()||resp.has_focus(){p.rect_filled(r,11,HOVER);}
                                    else{p.hline(r.left()+12.0..=r.right()-12.,r.bottom(),Stroke::new(1.,HAIRLINE));}
                                    if resp.has_focus(){outline(p,r,11)}
                                    if active{
                                        p.circle_filled(r.right_center()-vec2(26.,0.),11.,ACCENT);
                                        icon(p,r.right_center()-vec2(26.,0.),14.,INK,Icon::Check);
                                    }
                                    line(p,rect(r.left()+16.,r.top(),r.width()-59.,r.height()),label,medium(16.),if active{FOCUS}else{FG});
                                }
                                if resp.clicked()||j==0&&k==0&&enter{change=Some((key,Some(value.into())))}
                            }
                        }
                    });
                }
                _=>{}
            }
        }else if self.topics{
            if head(ui,"Browse settings",None){self.back();return None}
            vertical(ui,"topic-list",b.body(80.),|ui|self.categories(ui,false));
        }else{
            let sidebar=(b.w*0.25).clamp(257.,310.);
            let margin=(b.w*0.045).clamp(26.,72.);
            let width=if wide{(b.w-sidebar-margin*2.).min(895.)}else{b.inner()};
            let x=if wide{sidebar+(b.w-sidebar-width)*0.5}else{b.side};
            let changed=Key::ALL.iter().copied().filter(|k|modified(*k,data)&&k.available(data)).collect::<Vec<_>>();
            let find_rect=if wide{
                let p=ui.painter();
                p.rect_filled(rect(0.,0.,sidebar,b.h),0,SIDE);
                p.vline(sidebar,0.0..=b.h,Stroke::new(1.,HAIRLINE));
                if click(ui,"back",rect(23.,23.,46.,46.),"Back",Icon::Back,false,Tone::Neutral){if !self.back(){return Some(Destination::Back)}return None}
                describe(ui,rect(82.,20.,sidebar-89.,52.),tr("Settings"),true);
                line(p,rect(82.,20.,sidebar-89.,52.),tr("Settings"),bold(30.),FG);
                rect(20.,94.,sidebar-40.,48.)
            }else{
                if head(ui,tr("Settings"),None){if !self.back(){return Some(Destination::Back)}return None}
                if width>412.{
                    ui.painter().text(pos2(b.end-128.,40.),Align2::RIGHT_CENTER,shorten(&data.active().name,12),medium(14.),DIM);
                }
                if click(ui,"topics",rect(b.end-112.,18.,112.,44.),"Browse",Icon::Grid,true,Tone::Neutral){
                    self.topics=true;focus::request(format!("group-{:?}",self.group));
                }
                rect(b.side,80.,width,48.)
            };
            let (typed,enter)=search(ui,"setting-search",find_rect,&mut self.query,"Search settings");
            if typed{self.notice.clear();self.undo=None;self.custom=false}
            if wide{
                let show_user=b.h>=520.;
                let bottom=if show_user{b.h-91.}else{b.h-6.};
                vertical(ui,"side-settings",rect(14.,163.,sidebar-21.,bottom-163.),|ui|self.categories(ui,true));
                if show_user{
                    let p=ui.painter();
                    let r=rect(17.,b.h-79.,sidebar-34.,63.);
                    let resp=hit(ui,"settings-profile",r,&format!("Change profile, {}",data.active().name),None);
                    if resp.hovered(){p.rect_filled(r,12,HOVER);}
                    if resp.has_focus(){outline(p,r,12)}
                    let c=r.left_center()+vec2(33.,0.);
                    let color=crate::viewers::colour(&data.active().identity.colour);
                    p.circle_filled(c,20.,color);
                    p.text(c,Align2::CENTER_CENTER,data.active().name.chars().next().unwrap_or('?').to_uppercase().to_string(),bold(18.),crate::viewers::ink(color));
                    line(p,rect(r.left()+68.,r.top()+7.,r.width()-102.,24.),&data.active().name,medium(16.),FG);
                    line(p,rect(r.left()+68.,r.top()+30.,r.width()-102.,24.),"Switch profile",body(14.),DIM);
                    icon(p,r.right_center()-vec2(19.,0.),17.,DIM,Icon::Next);
                    if resp.clicked(){result=Some(Destination::Profiles)}
                }
            }
            let querying=!self.query.trim().is_empty();
            let title=if querying{"Search results"}else if self.custom{"Changed settings"}else{self.group.label()};
            let title=tr(title);
            let start=if wide{31.}else{138.};
            let compact=width<455.;
            let show_changes=!changed.is_empty()||self.custom;
            let button_w=if compact{88.}else if wide&&width>=615.{213.}else{134.};
            let mut h_size=if wide&&width>=615.{34.}else if compact{20.}else{24.};
            let header=rect(x,start,width-if show_changes{button_w+9.}else{0.},51.);
            if ui.painter().layout_no_wrap(title.into(),bold(h_size),FG).size().x>header.width(){h_size-=3.}
            line(ui.painter(),header,title,bold(h_size),FG);
            if show_changes{
                let count=changed.len();
                let label=if self.custom{"Done".to_string()}else if compact{format!("Edits {count}")}else if wide&&width>=615.{format!("{count} changed {}",if count==1{"setting"}else{"settings"})}else{format!("Changed ({count})")};
                if button(ui,"changes",rect(x+width-button_w,start+3.,button_w,45.),&label,
                    if self.custom{Some(Icon::Check)}else if button_w>145.{Some(Icon::Sliders)}else{None},true,
                    if self.custom{Tone::Selected}else{Tone::Neutral}).clicked(){
                    self.query.clear();self.custom=!self.custom;self.undo=None;self.notice.clear();focus::request("changes");
                }
            }
            let mut keys=if self.custom{changed}else{Key::results(data,self.group,&self.query)};
            if self.custom{keys.sort_by_key(|k|k.device())}
            else if !querying{
                let mut order=Vec::new();
                for &key in &keys{let label=section(self.group,key);if !order.contains(&label){order.push(label)}}
                keys.sort_by_key(|&k|order.iter().position(|&label|label==section(self.group,k)));
            }
            // A service query should take the viewer to that account first,
            // even when connecting it makes additional preferences available.
            let provider=kinno_windows::integrations::Provider::ALL.into_iter()
                .find(|p|p.label().eq_ignore_ascii_case(self.query.trim()));
            let links=Destination::entries().iter().filter(|(dest,g,title,help,aliases)|{
                if provider.is_some()&&*dest==Destination::Trackers{return false}
                if self.custom{return false}
                if !querying{return self.group==*g}
                let haystack=format!("{title} {help} {aliases} {} {}",tr(title),tr(help)).to_lowercase();
                self.query.split_whitespace().all(|w|haystack.contains(&w.to_lowercase()))
            }).collect::<Vec<_>>();
            let seed=if self.custom{"changed-prefs".into()}else if querying{"filtered-prefs".into()}else{format!("prefs-{:?}",self.group)};
            let mut top=if wide{96.}else{191.};
            if !self.notice.is_empty(){
                let a=rect(x,top,width,48.);
                ui.painter().rect_filled(a,10,SECTION);
                line(ui.painter(),rect(x+13.,top,width-105.,48.),&self.notice,body(14.),FOCUS);
                if let Some((key,old))=&self.undo&&text_button(ui,"undo",rect(a.right()-86.,a.top()+2.,82.,44.),"Undo",Tone::Neutral){
                    change=Some((*key,Some(old.clone())));
                    focus::request(id(*key));
                }
                top+=55.;
            }
            let reset_search=querying&&self.query.to_lowercase().split_whitespace().any(|w|w=="reset")
                &&self.query.to_lowercase().split_whitespace().all(|w|"reset subtitle style appearance captions colors".contains(w));
            let appearance=keys.first().is_some_and(|&k|section(k.spec().group,k)=="Subtitle appearance");
            let show_sample=!self.custom&&((self.group==Group::Tracks&&!querying)||querying&&appearance);
            let pin=show_sample&&b.h-top>=360.;
            if pin{
                let h=(0.23*(b.h-top)).clamp(92.,182.);
                self.fonts.ensure(ui.ctx(),store,pool,Key::Face.value(data));
                colors::preview(ui,art,rect(x,top,width-8.,h),data,None);
                top+=h+11.;
            }
            vertical(ui,&seed,rect(x-4.,top,width+8.,b.h-top-7.),|ui|{
                if keys.is_empty()&&links.is_empty()&&provider.is_none()&&!reset_search{
                    note(ui,if self.custom{"All active settings use their defaults."}else{"No matching settings for this profile. Try a shorter search or choose a topic."},DIM);
                }
                if show_sample&&!pin{
                    let r=slot(ui,99.).shrink2(vec2(0.,4.));
                    self.fonts.ensure(ui.ctx(),store,pool,Key::Face.value(data));
                    colors::preview(ui,art,r,data,None)
                }
                let mut first=enter;
                if let Some(provider)=provider{
                    let panel=surface(ui);
                    let r=slot(ui,80.);
                    let detail=if data.active().tracking.connected(provider){"Manage lists and viewing progress"}else{"Connect to use lists and viewing progress"};
                    if row(ui,"setting-Trackers",r.shrink(4.),provider.label(),detail,Some(Icon::Pulse),None).clicked()||first{result=Some(Destination::Trackers)}
                    first=false;
                    close_surface(ui,panel)
                }
                let grouped=!querying&&!self.custom;
                let mut list=keys.as_slice();
                while !list.is_empty(){
                    let group=|key|if self.custom{if Key::device(key){"This PC"}else{"Current profile"}}else if grouped{section(self.group,key)}else{""};
                    let heading=group(list[0]);
                    let n=list.iter().position(|k|group(*k)!=heading).unwrap_or(list.len());
                    if !heading.is_empty(){group_title(ui,heading,wide)}
                    let panel=surface(ui);
                    for (idx,&key) in list[..n].iter().enumerate(){
                        let action=setting_row(ui,key,data,first,idx>0,wide,self.custom);first=false;
                        match action{
                            Some(RowAction::Edit)=>{
                                self.draft=match key.spec().kind{
                                    Kind::Pattern=>{self.previous_rule=None;key.saved(data).unwrap_or_default().into()},
                                    Kind::Swatches(values) if !values.iter().any(|v|v.0==key.value(data))=>key.value(data).into(),
                                    _=>String::new()
                                };
                                if matches!(key.spec().kind,Kind::Providers|Kind::Checks(_)){
                                    self.allowed=if key==Key::PluginList{kinno_windows::selection::selected_plugins(data)}else{kinno_windows::prefs::names(key.value(data))}.unwrap_or_default();
                                }
                                self.editor=Some(key);
                                if key==Key::Face{self.fonts.open()}
                                self.notice.clear();self.undo=None;
                                focus::request(colors::focus_id(key,data));
                            }
                            Some(RowAction::Commit(v))=>change=Some((key,v)),
                            None=>{}
                        }
                    }
                    close_surface(ui,panel);
                    list=&list[n..];
                }
                if reset_search||!self.custom&&self.group==Group::Tracks&&!querying{
                    let r=slot(ui,65.);
                    if click(ui,"style-reset",rect(r.left()+3.,r.top()+8.,226.,48.),"Reset subtitle style",Icon::Retry,true,Tone::Neutral)||reset_search&&first{
                        self.reset_style=true;self.undo=None;self.notice.clear();focus::request("style-keep");first=false
                    }
                }
                if !links.is_empty(){
                    if grouped{group_title(ui,match self.group{Group::Playback=>"Intro skipping",Group::Home=>"Manage",Group::Services=>"Connections",Group::Metadata=>"Connections",Group::Pc=>"About this PC",Group::Sources=>"Manage",_=>"Files"},wide)}
                    let panel=surface(ui);
                    for (idx,(dest,_,title,help,_)) in links.into_iter().enumerate(){
                        let (title,help)=(tr(title),tr(help));
                        let text=text_size(ui.painter(),help,body(14.),(ui.available_width()-109.).max(20.),128);
                        let r=slot(ui,(text.y+53.).max(if wide{77.}else{71.}));
                        if idx>0{separator(ui,r)}
                        let ico=match dest{
                            Destination::Display=>Icon::Wand,Destination::Metadata|Destination::Posters=>Icon::Film,Destination::Scores=>Icon::Star,Destination::Profiles=>Icon::Users,Destination::Account=>Icon::Profile,Destination::Addons|Destination::Servers=>Icon::Grid,
                            Destination::Peers=>Icon::Users,Destination::Cloud=>Icon::Bolt,Destination::Badges=>Icon::Grid,Destination::Plugins=>Icon::Orbit,Destination::Trackers|Destination::Activity=>Icon::Pulse,Destination::Sync=>Icon::Retry,Destination::Import|Destination::Downloads=>Icon::Download,
                            Destination::SkipServices=>Icon::Forward,Destination::Live=>Icon::Live,Destination::ClearHistory=>Icon::Clock,Destination::About=>Icon::Info,
                            _=>Icon::Folder,
                        };
                        if row(ui,&format!("setting-{dest:?}"),r.shrink(4.),title,help,Some(ico),None).clicked()||first{result=Some(*dest)}
                        first=false;
                    }
                    close_surface(ui,panel);
                }
            });
        }
        if let Some((key,value))=change{
            if let Some(text)=&value{
                if let Err(error)=key.validate(text){self.failed=Some((key,value,error));focus::request("retry");return None}
            }
            let target=focus::anchor();
            let old=key.saved(data).filter(|v|key.validate(v).is_ok()).map(str::to_owned);
            match store.edit(|d|key.set(d,value.as_deref())){
                Ok(())=>{
                    let prior=self.editor.take().is_some()||self.failed.is_some();
                    self.failed=None;self.draft.clear();self.previous_rule=None;
                    let v=key.display(key.value(store.data()));
                    self.notice=if value.is_none(){format!("{} reset to {v}",key.spec().title)}else{String::new()};
                    self.undo=if value.is_none(){old.map(|s|(key,s))}else{None};
                    if self.custom&&self.undo.is_some(){focus::request("undo")}
                    else if self.custom&&!modified(key,store.data()){focus::request("changes")}
                    else if prior||value.is_none()||target.as_deref()==Some("setting-search"){focus::request(id(key))}
                }
                Err(e)=>{self.failed=Some((key,value,e));focus::request("retry")}
            }
        }
        result
    }
    fn categories(&mut self,ui:&mut Ui,wide:bool){
        for group in Group::ALL{
            let r=slot(ui,if wide{55.}else{57.}).shrink2(vec2(0.,3.));
            let on=self.group==group&&self.query.is_empty()&&!self.custom;
            let resp=hit(ui,&format!("group-{group:?}"),r,tr(group.label()),Some(on));
            let p=ui.painter();
            if on{
                finish(p,r,12,rgb(0x3f2a20),rgb(0x30231e),Color32::from_rgba_unmultiplied(235,140,64,67));
                p.rect_filled(rect(r.left()+1.,r.center().y-11.,3.,22.),2,ACCENT);
            }
            hover(p,r,12,&resp);
            if resp.has_focus(){outline(p,r,12)}
            let symbol=match group{
                Group::Quick=>Icon::Sliders,Group::Tracks=>Icon::Cc,Group::Playback=>Icon::Play,Group::Sources=>Icon::Grid,
                Group::Home=>Icon::Home,Group::Pc=>Icon::Live,Group::Metadata=>Icon::Film,Group::Services=>Icon::Users,
            };
            icon(p,r.left_center()+vec2(26.,0.),20.,if on{ACCENT}else{DIM},symbol);
            line(p,rect(r.left()+50.,r.top(),r.width()-55.,r.height()),tr(group.label()),medium(16.),if on||resp.hovered(){FG}else{DIM});
            if resp.clicked(){
                self.group=group;self.query.clear();self.topics=false;self.custom=false;self.undo=None;self.notice.clear();
                if !wide{focus::request("topics")}
            }
        }
    }
}
fn shorten(s:&str,max:usize)->String{
    let mut text=s.chars().take(max).collect::<String>();
    if text.len()<s.len(){text.push('…')}
    text
}
fn section(group:Group,key:Key)->&'static str{
    use Key::*;
    match group{
        Group::Quick=>if matches!(key,Live|Sports){"Navigation"}else{"Watching"},
        Group::Tracks=>match key{AutoSync|FlexibleSync|SyncTolerance=>"Subtitle sync",Audio|AudioFallback|RememberDelay=>"Audio",Size|Offset|Bold|Outline|Border|CaptionColor|CaptionBack|EdgeColor|Face|Shadow|ShadowSize|ShadowOpacity=>"Subtitle appearance",_=>"Captions"},
        Group::Playback=>match key{Chapters|ChapterTitle|Skip|AutoSkip|Guide=>"Chapters and skips",Next|NextFallback|ReuseGroup|SameGroup|NextThreshold|NextPercent|NextMinutes=>"Next episode",Decode=>"Picture",_=>"Player"},
        Group::Sources=>match key{Reuse|ReuseFor=>"Last source",BadgeLogo|BadgeSize|BadgePosition|BadgePlayer|SourceBackdrop=>"Source list",_=>"Automatic selection"},
        Group::Metadata=>match key{PosterScreens=>"Posters",Ratings|HeroRatings=>"Ratings",ScoreImdb|ScoreTmdb|ScoreCritics|ScoreMeta|ScoreTrakt|ScoreLetterboxd|ScoreAudience|ScoreAnime=>"Rating sources",Tmdb|TmdbLanguage=>"Catalog and discovery",MoreSource|TmdbRelated|TmdbCollection|TmdbTrailers=>"Explore",_=>"Title details"},
        Group::Services=>match key{PersonalRating|AnimeIds=>"Watch trackers",_=>"Live TV"},
        Group::Home=>match key{Live|Sports|Grid=>"Navigation",Hero|Upcoming|CatalogType=>"Discovery",History=>"Search",_=>"Continue Watching"},
        Group::Pc=>if key==Activity{"Privacy"}else if matches!(key,Scale|Contrast|Motion){"Accessibility"}else{"Startup and sound"},
    }
}
fn shown(key:Key,data:&Data)->String{
    use kinno_windows::integrations::choices;
    if key==Key::PersonalRating&&key.saved(data).is_some()&&choices::effective_rating(data.active()).is_none(){"Choose account".into()}
    else if key==Key::MoreSource&&key.value(data)=="AUTO"{format!("Auto · {}",choices::effective_recommendations(data.active()).label())}
    else if key==Key::MoreSource&&!key.offered(data,key.value(data)){format!("{} · paused",key.display(key.value(data)))}
    else if key==Key::Face{kinno_windows::caption_fonts::label(data.active(),key.value(data))}
    else{key.display(key.value(data))}
}
fn modified(key:Key,data:&Data)->bool{
    key.saved(data).is_some_and(|s|key.validate(s).is_err()||key.value(data)!=key.spec().default)
}
fn group_title(ui:&mut Ui,s:&str,wide:bool){
    let a=slot(ui,if wide{52.}else{41.});
    line(ui.painter(),a,tr(s),medium(if wide{17.}else{15.}),if wide{FG}else{DIM})
}
fn surface(ui:&mut Ui)->(egui::layers::ShapeIdx,Rect){
    let shape=ui.painter().add(Shape::Noop);
    let origin=slot(ui,3.);
    (shape,origin)
}
fn close_surface(ui:&mut Ui,(shape,r):(egui::layers::ShapeIdx,Rect)){
    let end=slot(ui,3.);
    let area=r.union(end);
    ui.painter().set(shape,egui::epaint::RectShape::new(area,15,SECTION,Stroke::new(1.,HAIRLINE),StrokeKind::Inside));
    ui.add_space(9.);
}
fn separator(ui:&Ui,r:Rect){
    ui.painter().hline(r.left()+19.0..=r.right()-19.,r.top(),Stroke::new(1.,HAIRLINE));
}
enum RowAction{Edit,Commit(Option<String>)}
fn setting_row(ui:&mut Ui,key:Key,data:&Data,enter:bool,divider:bool,wide:bool,custom:bool)->Option<RowAction>{
    let spec=key.spec();let cur=key.value(data);let value=shown(key,data);
    let reset=modified(key,data);
    let invalid=key.saved(data).is_some_and(|s|key.validate(s).is_err());
    let help=if invalid{"Saved value unavailable. Using the default.".into()}else if custom{
        format!("Default   ·   {}",key.display(spec.default))
    }else{tr(spec.help).to_string()};
    let title=tr(spec.title);
    let a=ui.available_width()-8.;
    let reset_w=if reset{47.}else{0.};
    let width=match spec.kind{
        Kind::Number(..)=>158.,Kind::Switch=>56.,Kind::Swatches(_)=>if value.starts_with('#'){154.}else{131.},
        _=>(ui.painter().layout_no_wrap(value.clone(),medium(15.),FG).size().x+52.).clamp(if a<530.{101.}else{145.},(a*0.43).max(124.))
    };
    let title_font=medium(if wide{17.}else{16.});
    let title_w=text_width(ui.painter(),title,title_font.clone());
    // Keep the reset target separate from the ring around the whole editable row.
    let compact=a<500.;
    let inset=if compact{14.}else{21.};
    let trail=if compact{16.}else{22.};
    let inline=a-trail-reset_w-width-inset-12.;
    let stacked=inline<title_w.max(140.);
    let area=if stacked{a-inset-trail-reset_w-10.}else{inline}.max(20.);
    let text_color=if invalid{ERROR}else if focus::contrast(){Color32::WHITE}else{DIM};
    let title_color=if focus::contrast(){Color32::WHITE}else{FG};
    let heading=text_size(ui.painter(),title,title_font.clone(),area,128);
    let description=text_size(ui.painter(),&help,body(14.),area,128);
    let text_h=heading.y+5.+description.y;
    let height=(text_h+if stacked{78.}else{27.}).max(if stacked{123.}else if wide{80.}else{73.});
    let r=slot(ui,height);
    if divider{separator(ui,r)}
    let mut main=r.shrink(4.);
    if reset{main.max.x-=if compact{52.}else{58.}}
    let left=r.left()+inset;
    let edge=r.right()-trail-reset_w;
    let controls=if stacked{r.bottom()-31.}else{r.center().y};
    let y=r.top()+((r.height()-text_h-if stacked{56.}else{0.})*0.5).floor();
    let p=ui.painter();let mut action=None;
    if let Kind::Number(lo,hi,step,_)=spec.kind{
        let current=key.number(data);let x=edge-width;
        for (item,icon_id,label,delta) in [("minus",Icon::Minus,"Decrease",-step),("plus",Icon::Plus,"Increase",step)]{
            let v=(current+delta).clamp(lo,hi);let target=if delta<0{x}else{edge-44.};
            let name=format!("{label} {}, now {value}",spec.title.to_lowercase());
            if v==current{icon(p,pos2(target+22.,controls),18.,MUTED,icon_id);continue}
            let button_id=if delta<0{id(key)}else{format!("{item}-{}",spec.id)};
            if click(ui,&button_id,rect(target,controls-22.,44.,44.),&name,icon_id,false,Tone::Neutral){action=Some(RowAction::Commit(Some(v.to_string())))}
        }
        p.text(pos2(x+width*0.5,controls),Align2::CENTER_CENTER,&value,medium(15.),FG);
        if enter{focus::request(if current<hi{format!("plus-{}",spec.id)}else{id(key)})}
    }else{
        let switch=matches!(spec.kind,Kind::Switch);
        
        let name=format!("{title}, {value}, {help}");
        let resp=if switch{
            let resp=ui.interact(main,ui.make_persistent_id(id(key)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            resp.widget_info(||WidgetInfo::selected(WidgetType::Checkbox,true,key.on(data),&name));focus::register(&id(key),&resp);
            if resp.gained_focus(){resp.scroll_to_me(None)}
            resp
        }else{hit(ui,&id(key),main,&name,None)};
        if resp.hovered(){p.rect_filled(main,11,HOVER);}
        if resp.has_focus(){outline(p,main,11)}
        if switch{
            toggle(p,rect(edge-48.,controls-22.,44.,44.),key.on(data))
        }else{
            let r=rect(edge-width,controls-20.,width,40.);
            button_face(p,r,&resp,Tone::Neutral,11);
            let inset=if matches!(spec.kind,Kind::Swatches(_)){colors::sample(p,r.left_center()+vec2(20.,0.),cur,18.);35.}else{13.};
            line(p,rect(r.left()+inset,controls-18.,width-inset-29.,36.),&value,medium(if value.starts_with('#'){14.}else{15.}),FG);
            icon(p,pos2(r.right()-17.,controls),15.,DIM,Icon::Next);
        }
        if resp.clicked()||enter{action=Some(if switch{RowAction::Commit(Some((!key.on(data)).to_string()))}else{RowAction::Edit})}
        if !switch&&p.layout_no_wrap(value.clone(),medium(15.),FG).size().x>width-42.{resp.on_hover_text(name);}
    }
    paragraph(p,rect(left,y,area,heading.y+1.),title,title_font,title_color,128);
    paragraph(p,rect(left,y+heading.y+5.,area,description.y+1.),&help,body(14.),text_color,128);
    if reset&&click(ui,&format!("reset-{}",spec.id),rect(edge+11.,controls-22.,44.,44.),&format!("Reset {} to {}",spec.title.to_lowercase(),key.display(spec.default)),Icon::Retry,false,Tone::Glass){
        action=Some(RowAction::Commit(None))
    }
    action
}
