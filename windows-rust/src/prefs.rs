//! Every visible editor has one identity, a default, a scope and a consumer.
//! A Quick settings shortcut resolves the same entry as search and the topic view.
use crate::{model::Data, storage::{Properties,Result},labels::LANGUAGES};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum Group{#[default] Quick,Tracks,Playback,Home,Sources,Metadata,Services,Pc}
impl Group {
    pub const ALL:[Self;8]=[Self::Quick,Self::Tracks,Self::Playback,Self::Home,Self::Sources,Self::Metadata,Self::Services,Self::Pc];
    pub fn label(self)->&'static str{match self{
        Self::Quick=>"Quick settings",Self::Tracks=>"Audio & captions",Self::Playback=>"Playback",
        Self::Home=>"Home & library",Self::Sources=>"Sources",Self::Metadata=>"Title information",Self::Services=>"Services",Self::Pc=>crate::device_text!("This ")
    }}
}
pub type Choice=(&'static str,&'static str);
#[derive(Debug,Clone,Copy)]
pub enum Kind{Switch,Swatches(&'static [Choice]),Pick(&'static [Choice]),Language(&'static [Choice]),Number(i32,i32,i32,&'static str),Pattern,Providers,Checks(&'static [Choice])}
use Kind::*;
#[derive(Clone,Copy)]
pub struct Spec{
    pub id:&'static str,pub title:&'static str,pub help:&'static str,pub default:&'static str,
    pub aliases:&'static str,pub group:Group,pub kind:Kind,
}
macro_rules! preferences {
    ($($name:ident : $group:ident, $key:literal, $title:literal, $help:expr, $default:literal, $aliases:literal, $kind:expr;)+)=>{
        #[derive(Debug,Copy,Clone,PartialEq,Eq,Hash)]
        pub enum Key{$($name,)+}
        impl Key{
            pub const ALL:&'static[Key]=&[$(Key::$name,)+];
            pub fn spec(self)->Spec{match self{
                $(Self::$name=>Spec{id:$key,title:$title,help:$help,default:$default,aliases:$aliases,group:Group::$group,kind:$kind},)+
            }}
        }
    }
}
const LANG_OFF:&[Choice]=&[("none","Off"),("device",if cfg!(windows) { "Windows language" } else { "Mac language" }),("forced","Forced only")];
const LANG_AUDIO:&[Choice]=&[("device",if cfg!(windows) { "Windows language" } else { "Mac language" }),("original","Original"),("default","File default")];
const LANG_SECOND:&[Choice]=&[("","No preference")];
const POSTER_SCREENS:&[Choice]=&[("home","Home"),("continue_watching","Continue Watching"),("collections","Collections"),("library","Library"),("search","Search"),("details","Title details")];
const SKIP_CHOICES:&[Choice]=&[("recap","Recaps"),("intro","Intros"),("outro","Outros"),("movie-credits","Movie credits")];
/// The obsolete movie flag only supplied the original default. Project
/// it once, leaving the read-only source and unknown fields intact.
pub(crate) fn project_segments(settings:&mut Properties){
    if settings.remove("auto_skip_movie_credits").as_deref()==Some("true"){
        settings.entry("auto_skip_segment_types".into()).or_insert_with(||r#"["movie-credits"]"#.into());
    }
}
preferences!{
    Subtitles:Tracks,"preferred_subtitle_language","Subtitle language","For new videos","none","cc captions subtitles primary language foreign",Language(LANG_OFF);
    Audio:Tracks,"preferred_audio_language","Audio language","For new videos","device","sound track original primary language",Language(LANG_AUDIO);
    Next:Playback,"stream_auto_play_next_episode_enabled","Play next episode","When this episode ends","false","automatic autoplay auto play up next binge",Switch;
    StillWatching:Playback,"kinno_still_watching","Ask if I’m still watching","Stop after three automatic switches unless I continue","true","automatic autoplay sleep inactivity idle",Switch;
    Selection:Sources,"stream_auto_play_mode","Source selection","When you press Play","MANUAL","automatic autoplay auto play stream choice regex",Pick(&[("MANUAL","Ask me"),("FIRST_STREAM","First match"),("REGEX_MATCH","Match a rule")]);
    Live:Home,"navigation_enabled","Show Live TV","In the main menu","true","iptv television guide channels tab hide",Switch;
    Grid:Home,"channel_view_mode","Channel layout","Live TV opens in this view","list","tv stations gallery grid",Pick(&[("list","List"),("grid","Grid")]);
    Epg:Services,"epg_auto_detect_enabled","Find programme guides","Use XMLTV links supplied by your playlists","true","epg automatic xmltv detect schedules live",Switch;
    Sports:Home,"kinno_sports_enabled","Show Sports","In the main menu","true","sport scores games tab hide",Switch;
    SubFallback:Tracks,"secondary_preferred_subtitle_language","Second subtitle language","If your first choice is missing","","subtitle fallback secondary language captions",Language(LANG_SECOND);
    AudioFallback:Tracks,"secondary_preferred_audio_language","Second audio language","If your first choice is missing","","audio secondary fallback language",Language(LANG_SECOND);
    RememberDelay:Tracks,"remember_audio_delay_per_device","Remember audio delay",if cfg!(windows) { "Keep separate timing for each Windows sound output" } else { "Keep separate timing for each Mac audio output" },"true","sync device audio lag delay bluetooth speakers headphones",Switch;
    AutoSync:Tracks,"preferred_subtitle_auto_sync_on_start","Sync captions on start","Match subtitles to a text track or dialogue","true","autosync automatic captions subtitles timing alignment dialogue",Switch;
    FlexibleSync:Tracks,"auto_sync_aggressive_mode","Allow partial matches","Match timing even if some lines are missing","true","aggressive subtitle sync timing autosync captions",Switch;
    SyncTolerance:Tracks,"auto_sync_tolerance_ms","Ignore small timing gaps","Keep original timing within this range","0","auto sync subtitle tolerance delay milliseconds sync captions",Pick(&[("0","Exact"),("100","100 ms"),("200","200 ms"),("300","300 ms"),("400","400 ms"),("500","500 ms")]);
    Forced:Tracks,"subtitle_use_forced_subtitles","Use forced subtitles","For translated scenes without a preferred track","true","cc automatic foreign language captions",Switch;
    Size:Tracks,"subtitle_font_size_sp","Caption size","Plain text in new videos","18","subtitle captions text font size",Number(6,40,1,"");
    Offset:Tracks,"subtitle_bottom_offset","Caption height","Larger values raise plain text","4","subtitle captions position bottom offset padding margin",Number(0,200,2,"");
    CaptionColor:Tracks,"subtitle_text_color","Caption color","For plain text captions","#FFFFFFFF","subtitles foreground text colour swatch palette font",Swatches(crate::appearance::COLORS);
    CaptionBack:Tracks,"subtitle_background_color","Caption background","A background takes the place of the shadow","#00000000","subtitles text box colour color opacity fill",Swatches(crate::appearance::BACKGROUNDS);
    Face:Tracks,"subtitle_appearance.fontId","Caption font","For plain text captions","default","subtitles typeface serif mono sans font family",Pick(crate::appearance::FACES);
    Bold:Tracks,"subtitle_bold","Bold captions","For plain text in new videos","false","subtitle captions text font weight",Switch;
    Outline:Tracks,"subtitle_outline_enabled","Caption outline","Keep text clear over bright scenes","true","subtitles border stroke captions",Switch;
    Border:Tracks,"subtitle_outline_width","Outline width","For plain text in new videos","2","subtitle captions stroke width",Number(0,10,1,"");
    EdgeColor:Tracks,"subtitle_outline_color","Outline color","Around plain text captions","#FF000000","subtitle colour stroke border caption",Swatches(crate::appearance::COLORS);
    Shadow:Tracks,"subtitle_appearance.shadowEnabled","Caption shadow","Available with a clear background","false","subtitles drop shadow contrast",Switch;
    ShadowSize:Tracks,"subtitle_appearance.shadowSize","Shadow distance","Offset from the caption text","2","subtitles drop shadow size width",Number(1,8,1,"");
    ShadowOpacity:Tracks,"subtitle_appearance.shadowOpacity","Shadow opacity","How dark the shadow looks","75","subtitles drop shadow strength transparency",Number(0,100,5,"%");
    Sdh:Tracks,"subtitle_strip_sdh","Remove sound descriptions","Hide hearing cues in compatible tracks","false","sdh subtitles deaf descriptions captions",Switch;
    OnlyPreferred:Tracks,"subtitle_show_only_preferred_languages","Filter subtitle tracks","List only preferred languages in the player","false","cc language subtitles filter",Switch;
    Loading:Playback,"show_loading_overlay","Show opening screen","While a video loads","true","spinner loading overlay",Switch;
    LoadingDetail:Playback,"show_player_loading_status","Show loading status","Explain progress while opening a video","true","spinner overlay status",Switch;
    HoldSpeed:Playback,"hold_to_speed_enabled","Hold to change speed","Hold Space or the video. Release to restore playback.","true","temporary fast forward boost keyboard mouse press accelerate",Switch;
    HoldRate:Playback,"hold_to_speed_value","Temporary speed","Only while you hold Space or the video","2","speed boost hold fast playback rate",Pick(&[("1","1×"),("1.25","1.25×"),("1.5","1.5×"),("1.75","1.75×"),("2","2×"),("2.5","2.5×"),("3","3×"),("4","4×")]);
    PauseCard:Playback,"pause_overlay_enabled","Show title on pause","While the player controls are visible","true","overlay poster pause",Switch;
    Chapters:Playback,"android_exo_chapters_enabled","Chapter navigation","Mark the timeline and browse chapters in More","true","chapters seek markers skip scene",Switch;
    Guide:Playback,"show_parental_guide","Content guide","Check for content warnings when an online video starts","true","parental guide rating warnings violence frightening language",Switch;
    ChapterTitle:Playback,"chapter_title_enabled","Current chapter title","Show the chapter name under the video title","true","chapters label marker name scene",Switch;
    Skip:Playback,"skip_intro_enabled","Show skip buttons","Offer to skip recognized parts of a video","true","recap credits intro outro segment",Switch;
    AutoSkip:Playback,"auto_skip_segment_types","Skip automatically","Choose which parts to skip during uninterrupted playback","[]","recap credits intro outro segment auto skip",Checks(SKIP_CHOICES);
    Resize:Playback,"resize_mode","Picture fit","How new video fills the window","Fit","video zoom scale stretch aspect ratio resize",Pick(&[("Fit","Fit"),("Fill","Fill"),("Zoom","Zoom"),("Stretch","Stretch")]);
    Decode:Playback,"decoder_priority","Video decoder","For new videos in this profile","1","hardware software hwdec mpv acceleration priority",Pick(&[("1","Automatic"),("2","Software"),("0","Hardware only")]);
    Shuffle:Playback,"episode_shuffle.available","Episode shuffle","Show a shuffle option beside Find on series pages","false","random episodes choose pick unwatched",Switch;
    NextFallback:Playback,"stream_auto_play_next_episode_fallback_enabled","Try another episode source","If the next episode has no matching release","true","next autoplay fallback binge",Switch;
    ReuseGroup:Playback,"stream_auto_play_reuse_binge_group","Reuse a matching release","Try your previous release when starting this title","false","binge group remember series matching audio quality",Switch;
    SameGroup:Playback,"stream_auto_play_prefer_binge_group","Prefer the same release","Keep audio and quality between episodes","true","next binge group release",Switch;
    NextThreshold:Playback,"next_episode_threshold_mode","Show Up Next by","Choose how to time the next episode prompt","PERCENTAGE","threshold autoplay up next timing",Pick(&[("PERCENTAGE","Progress"),("MINUTES_BEFORE_END","Time left")]);
    NextPercent:Playback,"next_episode_threshold_percent_v2","Show Up Next at","Percentage of the episode watched","99","autoplay episode threshold progress percent",Pick(&[("97","97%"),("97.5","97.5%"),("98","98%"),("98.5","98.5%"),("99","99%"),("99.5","99.5%"),("100","100%")]);
    NextMinutes:Playback,"next_episode_threshold_minutes_before_end_v2","Up Next time left","Minutes before the episode ends","2","autoplay episode threshold duration",Pick(&[("0","At the end"),("0.5","30 seconds"),("1","1 minute"),("1.5","1½ minutes"),("2","2 minutes"),("2.5","2½ minutes"),("3","3 minutes"),("3.5","3½ minutes")]);
    Hero:Home,"heroEnabled","Featured hero","Show the large feature at the top of Home","true","banner carousel hero featured",Switch;
    Upcoming:Home,"hideUnreleasedContent","Hide unreleased titles","Keep upcoming releases out of discovery","false","unavailable future premieres",Switch;
    CatalogType:Home,"showCatalogType","Show catalog type","Include the media type in add-on shelf titles","true","catalog movie series shelf add-on",Switch;
    Watching:Home,"isVisible","Continue Watching","Show your progress on Home","true","recent progress history resume",Switch;
    WatchingStyle:Home,"style","Progress card shape","Choose how much artwork to see","Card","continue watching wide poster thumbnail",Pick(&[("Card","Card"),("Wide","Wide"),("Poster","Poster")]);
    WatchingSort:Home,"sort_mode","Continue Watching order","Place upcoming episodes together or apart","DEFAULT","continue watching sorting upcoming next",Pick(&[("DEFAULT","Most recent"),("STREAMING_STYLE","Available first"),("SPLIT_UPCOMING","Separate Upcoming row")]);
    Furthest:Home,"upNextFromFurthestEpisode","Follow the furthest episode","Keep your place when rewatching older episodes","true","continue watching next episode history",Switch;
    Blur:Home,"blur_continue_watching_next_up","Blur upcoming stills","Hide spoilers on unwatched progress cards","false","spoiler thumbnails continue watching next up",Switch;
    ResumeAfter:Playback,"showResumePromptOnLaunch","Resume after interruption","Offer to continue after an unexpected close","true","launch startup crash resume prompt recovery",Switch;
    WatchingAction:Home,"click_action","Open from Continue Watching","Upcoming episodes always open Details","STREAM","recent resume details click action upcoming",Pick(&[("STREAM","Play"),("DETAILS","Details")]);
    EpisodeArt:Home,"use_episode_thumbnails_in_cw","Episode artwork","Use episode stills in Continue Watching","true","continue watching thumbnails spoiler images",Switch;
    ShowUnaired:Home,"show_unaired_next_up","Show unaired episodes","Include upcoming episodes in Continue Watching","true","up next continue watching unreleased",Switch;
    Premieres:Home,"kinno_show_premieres","Show series premieres","Include new series I saved in Continue Watching","true","first episode new releases library upcoming premiere",Switch;
    History:Home,"recent_searches_enabled","Remember searches","Save new searches in this profile","true","search privacy recent history",Switch;
    Deadline:Sources,"stream_auto_play_timeout_seconds","Wait for sources","How long to give earlier providers before choosing a match","3","automatic selection timeout wait providers",Pick(&[("0","First reply"),("1","1 second"),("2","2 seconds"),("3","3 seconds"),("4","4 seconds"),("5","5 seconds"),("6","6 seconds"),("7","7 seconds"),("8","8 seconds"),("9","9 seconds"),("10","10 seconds"),("15","15 seconds"),("20","20 seconds"),("25","25 seconds"),("30","30 seconds"),("2147483647","All replies")]);
    Scope:Sources,"stream_auto_play_source","Automatic sources","Where to look for a match","ALL_SOURCES","scope source selection automatic plugins add-ons",Pick(&[("ALL_SOURCES","All sources"),("INSTALLED_ADDONS_ONLY","Add-ons and servers"),("ENABLED_PLUGINS_ONLY","Plugins")]);
    PluginList:Sources,"stream_auto_play_selected_plugins","Allowed plugins","Use only selected scrapers for automatic playback","[]","auto play sources plugins providers scrapers selected",Providers;
    ProvidersList:Sources,"stream_auto_play_selected_addons","Allowed add-ons","Limit automatic selection to chosen providers","[]","providers scope source selection automatic",Providers;
    Preload:Playback,"preload_next_episode_sources","Find next episode early","Look for sources shortly before Up Next appears","false","preload cache next episode sources",Switch;
    Rule:Sources,"stream_auto_play_regex","Source rule","Match a track name, quality or provider","","regex pattern automatic stream filter",Pattern;
    Fallback:Sources,"stream_auto_play_fallback_on_failure","Try another source","If automatic playback fails to start","false","failure retry fallback automatic stream autoplay",Switch;
    Attempts:Sources,"stream_auto_play_fallback_max_sources","Source limit","Includes the first source","3","failure fallback attempts retries maximum stream",Number(1,10,1,"");
    Timeout:Sources,"stream_auto_play_fallback_startup_timeout_seconds","Startup timeout","Before trying the next source","15","failure fallback waiting retry delay stream",Number(5,45,5," sec");
    Reuse:Sources,"stream_reuse_last_link_enabled","Reuse last source","Open the last working source when available","false","cache link last stream selection",Switch;
    ReuseFor:Sources,"stream_reuse_last_link_cache_hours","Remember source for","Reuse the last successful link for this long","24","cache hours reuse stream",Number(1,168,1," hr");
    BadgeSize:Sources,"show_file_size_badges","Show file size","When a source reports its size","true","size source list stream badges mb gb",Switch;
    BadgeLogo:Sources,"show_addon_logo","Show provider logo","Load the logo supplied by each add-on","false","provider source image addon icon badge",Switch;
    BadgePosition:Sources,"stream_badge_placement","Source label position","Place labels above or below the release","BOTTOM","badge source stream position top bottom placement",Pick(&[("TOP","Above"),("BOTTOM","Below")]);
    BadgePlayer:Sources,"show_badges_in_player","Show badges in player","Match imported rules to playback details","false","player video badges technical stream controls format",Switch;
    SourceBackdrop:Sources,"stream_background_mode","Source background","Show artwork behind the list in Cinema mode","normal","stream picker cinematic background backdrop normal",Pick(&[("normal","Standard"),("cinematic","Cinema")]);
    MoreSource:Metadata,"moreLikeThisSource","More like this source","Choose who suggests similar titles","AUTO","trakt tmdb simkl recommendations related movies",Pick(&[("AUTO","Automatic"),("TMDB","TMDB"),("TRAKT","Trakt"),("SIMKL","Simkl")]);
    PersonalRating:Services,"ratingSource","My rating provider","Read and review your own ratings","off","personal rating score service simkl mdblist anilist wetrakr publicmetadb",Pick(&[("off","Off"),("simkl","Simkl"),("mdblist","MDBList"),("anilist","AniList"),("wetrakr","WeTrakr"),("publicmetadb","PublicMetaDB")]);
    HistoryWindow:Home,"continueWatchingDaysCap","Continue Watching history","Limit how far back this row looks","60","history window days trakt publicmetadb resume recommendations upcoming",Pick(&[("14","14 days"),("30","30 days"),("60","60 days"),("90","90 days"),("180","180 days"),("365","1 year"),("0","All time")]);
    AnimeIds:Services,"simklAnimeIdPreference","Anime title IDs","Match Simkl and AniList titles by ID","IMDB","anime title match id preference kitsu mal tvdb imdb",Pick(&[("IMDB","IMDb"),("MAL","MyAnimeList"),("KITSU","Kitsu"),("TVDB","TVDB")]);
    Comments:Metadata,"trakt_comments_enabled","Trakt comments","Read viewer comments on title pages","true","trakt reviews spoilers community discussion",Switch;
    Tmdb:Metadata,"tmdb_enabled","Enhance catalog titles","Fill in add-on details with TMDB","false","enrich movies info descriptions",Switch;
    TmdbLanguage:Metadata,"tmdb_language","TMDB language","Search by name or enter a region code like fr-CA","en","metadata region language",Language(&[("en-GB","English (UK)"),("en-US","English (US)"),("fr-CA","French (Canada)"),("es-ES","Spanish (Spain)"),("es-MX","Spanish (Mexico)")]);
    TmdbArt:Metadata,"tmdb_use_artwork","TMDB artwork","Use TMDB posters and backdrops","true","metadata poster background",Switch;
    TmdbBasic:Metadata,"tmdb_use_basic_info","Title and summary","Use translated titles and summaries from TMDB","true","tmdb metadata plot description",Switch;
    TmdbDetails:Metadata,"tmdb_use_details","Genres and running time","Use TMDB genres, dates and running times","true","tmdb metadata length release year",Switch;
    TmdbCast:Metadata,"tmdb_use_credits","Cast and director","Use credits from TMDB","true","tmdb metadata actors crew",Switch;
    TmdbStudios:Metadata,"tmdb_use_productions","Production companies","Show studios from TMDB","true","tmdb metadata production studios",Switch;
    TmdbNetworks:Metadata,"tmdb_use_networks","TV networks on details","Show the original network from TMDB","true","tmdb metadata tv series networks",Switch;
    TmdbEpisodes:Metadata,"tmdb_use_episodes","Episode information","Use TMDB titles, dates, artwork and summaries","true","tmdb metadata season episodes",Switch;
    TmdbSeasons:Metadata,"tmdb_use_season_posters","Season artwork","Show a poster for the selected season","true","tmdb episodes poster",Switch;
    TmdbRelated:Metadata,"tmdb_use_more_like_this","More like this","Show TMDB recommendations under a title","true","tmdb suggestions similar related",Switch;
    TmdbCollection:Metadata,"tmdb_use_collections","Other films in a series","Show movies in the same TMDB collection","true","tmdb film collection franchise",Switch;
    TmdbTrailers:Metadata,"tmdb_use_trailers","Trailers from TMDB","Offer a trailer when one is available","true","tmdb preview trailer video",Switch;
    Ratings:Metadata,"mdblist_enabled","Show ratings","Use MDBList scores on title details","false","ratings mdblist imdb critics audience",Switch;
    HeroRatings:Metadata,"mdblist_show_on_hero","Ratings on Home","Include a score with featured titles","false","hero ratings mdblist score",Switch;
    ScoreImdb:Metadata,"mdblist_use_imdb","IMDb score","Out of 10","true","ratings mdblist imdb",Switch;
    ScoreTmdb:Metadata,"mdblist_use_tmdb","TMDB score","Out of 100","true","ratings mdblist tmdb",Switch;
    ScoreCritics:Metadata,"mdblist_use_tomatoes","Rotten Tomatoes score","Critics · percentage","true","ratings mdblist tomatoes",Switch;
    ScoreMeta:Metadata,"mdblist_use_metacritic","Metacritic score","Out of 100","true","ratings mdblist metacritic",Switch;
    ScoreTrakt:Metadata,"mdblist_use_trakt","Trakt score","Out of 100","true","ratings mdblist trakt",Switch;
    ScoreLetterboxd:Metadata,"mdblist_use_letterboxd","Letterboxd score","Out of 5","true","ratings mdblist letterboxd",Switch;
    ScoreAudience:Metadata,"mdblist_use_audience","Audience score","Rotten Tomatoes · percentage","true","ratings mdblist audience",Switch;
    ScoreAnime:Metadata,"mdblist_use_mal","MyAnimeList score","Out of 10","true","ratings mdblist mal",Switch;
    PosterScreens:Metadata,"custom_poster_enabled_screens","Custom poster locations","Choose where to use your poster service","[\"collections\",\"continue_watching\",\"details\",\"home\",\"library\",\"search\"]","custom poster artwork screens coverage",Checks(POSTER_SCREENS);
    Activity:Pc,"discord_activity_enabled","Share activity on Discord",crate::device_text!("Share titles for every profile on this "),"false","discord rich presence sharing privacy watching status",Switch;
    Volume:Pc,"windows_volume","Player volume","For all profiles","100","audio sound output level loud",Number(0,200,5,"%");
    Remember:Pc,"remember_last_profile","Remember profile","Skip profile choice at startup","false","last user startup default profile",Switch;
    Tray:Pc,"windows_download_tray","Keep downloads running",if cfg!(windows) { "When I close Kinno during a download, move it to the system tray" } else { "When I close Kinno during a download, minimize it to the Dock" },"false","background notifications minimize exit windows taskbar",Switch;
    Updates:Pc,"windows_updates","Check for updates automatically","Look for new Kinno releases on GitHub and ask before installing","true","update upgrade github windows version",Switch;
    Scale:Pc,"windows_zoom","Interface size",crate::device_text!("Scale text and controls on this "),"100","accessibility zoom text size display font dpi",Pick(&[("100","100%"),("110","110%"),("125","125%"),("150","150%")]);
    Motion:Pc,"windows_no_motion","Reduce motion",crate::device_text!("Stop transitions and smooth scrolling on this "),"false","accessibility animations movement",Switch;
    Contrast:Pc,"windows_contrast","High contrast",crate::device_text!("Increase text and focus contrast on this "),"false","accessibility high contrast visibility",Switch;
}
use Key::*;
pub const QUICK:&[Key]=&[Subtitles,Audio,Next,Selection,Live,Sports];
impl Key{
    pub fn device(self)->bool{self.spec().group==Group::Pc}
    pub fn storage(self,data:&Data)->&Properties{if self.device(){&data.device}else{&data.active().settings}}
    pub fn saved(self,data:&Data)->Option<&str>{
        match self{
            MoreSource|PersonalRating|HistoryWindow|AnimeIds=>crate::integrations::choices::stored(data.active(),self.spec().id),
            _=>self.storage(data).get(self.spec().id).map(String::as_str)
        }
    }
    pub fn offered(self,d:&Data,value:&str)->bool{
        use crate::integrations::{Provider as P,choices};
        match self{
            PersonalRating=>value=="off"||choices::RATINGS.into_iter().any(|v|v.label().eq_ignore_ascii_case(value)&&d.active().tracking.connected(v)),
            MoreSource=>match value{
                "AUTO"=>true,"TRAKT"=>d.active().tracking.connected(P::Trakt),
                "SIMKL"=>d.active().tracking.connected(P::Simkl),
                "TMDB"=>TmdbRelated.available(d)&&TmdbRelated.on(d),_=>false
            },
            _=>true,
        }
    }
    fn canonical(self,v:&str)->&str{
        if self==WatchingAction&&v=="DETAILS_FOR_UPCOMING"{return "STREAM"}
        if self==Deadline&&v=="11"{return "2147483647"}
        if matches!(self,NextPercent|NextMinutes)||self==HoldRate&&crate::hold::Settings::parse(None,Some(v)).is_some(){v.strip_suffix(".0").unwrap_or(v)}else{v}}
    pub fn validate(self,value:&str)->Result<()>{
        let value=self.canonical(value);
        let good=match self.spec().kind{
            Switch=>matches!(value,"true"|"false"),
            Swatches(_)=>crate::appearance::argb(value).is_some(),
            Pick(_) if self==HoldRate=>crate::hold::Settings::parse(None,Some(value)).is_some(),
            Pick(_) if self==HistoryWindow=>value.parse::<u16>().is_ok_and(|v|v==0||(7..=365).contains(&v)),
            Pick(c)=>c.iter().any(|p|p.0==value)||self==Face&&crate::font_import::is_custom(value),
            Language(_) if self==TmdbLanguage=>crate::tmdb::locale(value).is_some(),
            Language(c)=>c.iter().chain(LANGUAGES).any(|p|p.0.eq_ignore_ascii_case(value)),
            Number(lo,hi,_,_)=>value.parse::<f64>().is_ok_and(|n|n>=lo as f64&&n<=hi as f64),
            Providers|Checks(_)=>names(value).is_some(),
            Pattern=>valid_pattern(value)
        };
        if good{Ok(())}else{Err(match self.spec().kind{Pattern=>"Check the pattern. Use a valid rule up to 2,048 bytes.",_=>"Choose an available value."}.into())}
    }
    pub fn value(self,data:&Data)->&str{
        if let Some(s)=self.saved(data).filter(|v|self.validate(v).is_ok()){return self.canonical(s)}
        // Start connected viewers on movies and series. An explicit choice,
        // configured TV feeds or selected sports always take precedence.
        if matches!(self,Live|Sports){
            let p=data.active();
            if p.identity.remote_index.is_some()&&p.admitted&&
                ((self==Live&&p.feeds.is_empty())||(self==Sports&&p.sports.sports.is_empty())){
                return "false"
            }
        }
        self.spec().default
    }
    pub fn on(self,data:&Data)->bool{self.value(data)=="true"}
    pub fn number(self,data:&Data)->i32{self.value(data).parse::<f64>().unwrap_or_default().round() as i32}
    pub fn set(self,data:&mut Data,value:Option<&str>)->Result<()>{
        if data.active().needs_pin(){return Err("Unlock the profile to change settings.".into())}
        if matches!(self,MoreSource|PersonalRating|HistoryWindow|AnimeIds){
            if let Some(v)=value{self.validate(v)?;}
            return crate::integrations::choices::edit(data.active_mut(),self.spec().id,value)
        }
        if self==Face&&let Some(id)=value&&crate::font_import::is_custom(id)
            &&!crate::font_import::list(data.active())?.iter().any(|f|f.id==id){
            return Err("Import this font for the current profile first.".into());
        }
        if self==Comments&&data.active().tracking.connected(crate::integrations::Provider::Trakt){
            let setting=value.unwrap_or(self.spec().default);
            self.validate(setting)?;
            crate::integrations::comments::set_enabled(data.active_mut(),setting=="true")?;
        }
        // Resetting the master switch on a configured catalog is an explicit
        // opt-out, including the people lookup for otherwise untouched profiles.
        let value=if self==Tmdb&&value.is_none()&&crate::tmdb::configured(data){
            Some(self.spec().default)
        }else{value};
        let target=if self.device(){&mut data.device}else{&mut data.active_mut().settings};
        let id=self.spec().id;
        if let Some(v)=value{self.validate(v)?;target.insert(id.into(),v.into());}else{target.remove(id);}
        if self==TmdbLanguage{crate::tmdb::project_language(target)}
        crate::appearance::update(target,id,value);
        if id.starts_with("tmdb_")||self==Upcoming{crate::tmdb::update_scope(data,true)}
        Ok(())
    }
    pub fn display(self,v:&str)->String{match self.spec().kind{
        Switch=>if v=="true"{"On"}else{"Off"}.to_owned(),
        Swatches(c)=>{
            let color=crate::appearance::normalize(v).unwrap_or_default();
            c.iter().find(|p|p.0==color).map_or(color,|p|p.1.into())
        }
        Pick(_) if self==HoldRate=>format!("{}×",self.canonical(v)),
        Pick(c) if self==HistoryWindow=>c.iter().find(|p|p.0==v).map_or_else(||format!("{v} days"),|p|p.1.to_owned()),
        Pick(_) if self==Face&&crate::font_import::is_custom(v)=>"Imported font".into(),
        Pick(c)|Language(c)=>c.iter().chain(LANGUAGES).find(|p|p.0.eq_ignore_ascii_case(v)).map_or(if self==TmdbLanguage{v}else{"Unavailable"},|p|p.1).to_owned(),
        Number(_,_,_,unit)=>format!("{}{unit}",v.trim_end_matches(".0")),
        Providers=>match names(v).map(|v|v.len()){
            Some(0)=>"All".into(),Some(n)=>format!("{n} selected"),None=>"Check selection".into()
        },
        Checks(options)=>{
            let Some(values)=names(v)else{return "Check selection".into()};
            let labels=options.iter().filter(|(id,_)|values.contains(*id)).map(|v|v.1).collect::<Vec<_>>();
            match labels.as_slice(){
                []=>"None".into(),[label]=>(*label).into(),many=>format!("{} selected",many.len())
            }
        }
        Pattern=>if v.is_empty(){"No rule"}else{crate::selection::RULE_PRESETS.iter().find(|(_,pattern)|*pattern==v).map_or("Custom rule",|(name,_)|*name)}.to_owned(),
    }}
    fn badge_set(d:&Data)->bool{
        d.active().settings.contains_key(crate::integrations::badges::RULES)&&crate::integrations::badges::Settings::read(d.active()).imports.iter().any(|r|r.enabled>0)
    }
    pub fn available(self,d:&Data)->bool{
        if self.spec().id.starts_with("mdblist_"){
            return crate::integrations::ratings::configured(d.active())&&(self==Ratings||Ratings.on(d))
        }
        if self.spec().id.starts_with("tmdb_"){
            return crate::tmdb::configured(d)&&(matches!(self,Tmdb|TmdbLanguage)||Tmdb.on(d))
        }
        match self{
            PersonalRating=>self.saved(d).is_some()||crate::integrations::choices::RATINGS.iter().any(|&v|d.active().tracking.connected(v)),
            MoreSource=>self.saved(d).is_some()||[crate::integrations::Provider::Trakt,crate::integrations::Provider::Simkl].into_iter().any(|v|d.active().tracking.connected(v)),
            HistoryWindow=>self.saved(d).is_some()||matches!(d.active().tracking.effective_progress(),Some(crate::integrations::Provider::Trakt|crate::integrations::Provider::PublicMetaDb)),
            AnimeIds=>self.saved(d).is_some()||[crate::integrations::Provider::Simkl,crate::integrations::Provider::AniList].into_iter().any(|v|d.active().tracking.connected(v)),
            Comments=>d.active().tracking.connected(crate::integrations::Provider::Trakt),
            BadgePosition=>BadgeSize.on(d)||Self::badge_set(d),
            BadgePlayer=>Self::badge_set(d),
            PosterScreens=>d.active().settings.get(crate::integrations::posters::PATTERN).is_some_and(|s|!s.trim().is_empty()),
            PluginList=>Selection.value(d)!="MANUAL"&&Scope.value(d)!="INSTALLED_ADDONS_ONLY"&&(self.saved(d).is_some()||!crate::selection::options(d).is_empty()),
            ProvidersList=>Selection.value(d)!="MANUAL"&&Scope.value(d)!="ENABLED_PLUGINS_ONLY"&&(!d.addons().is_empty()||self.saved(d).is_some()),
            Deadline=>Selection.value(d)!="MANUAL"||Next.on(d),
            Scope=>Selection.value(d)!="MANUAL",
            Rule=>Selection.value(d)=="REGEX_MATCH",
            Fallback=>Selection.value(d)!="MANUAL",Attempts|Timeout=>Fallback.on(d)&&Selection.value(d)!="MANUAL",
            Shadow=>!crate::appearance::visible(CaptionBack.value(d)),
            ShadowOpacity|ShadowSize=>Shadow.available(d)&&Shadow.on(d),
            EdgeColor=>Outline.on(d)&&Border.number(d)>0,
            ReuseFor=>Reuse.on(d),Border=>Outline.on(d),LoadingDetail=>Loading.on(d),
            HoldRate=>HoldSpeed.on(d),
            ChapterTitle=>Chapters.on(d),AutoSkip=>Skip.on(d),
            NextFallback=>Next.on(d)&&SameGroup.on(d)&&Selection.value(d)=="MANUAL",
            StillWatching=>Next.on(d),
            ReuseGroup=>SameGroup.on(d),
            NextPercent=>NextThreshold.value(d)=="PERCENTAGE",NextMinutes=>NextThreshold.value(d)=="MINUTES_BEFORE_END",
            SubFallback|OnlyPreferred=>!matches!(Subtitles.value(d),"none"|"forced"),
            AudioFallback=>Audio.value(d)!="default",
            EpisodeArt=>Watching.on(d)&&WatchingStyle.value(d)!="Poster",
            Blur=>EpisodeArt.available(d)&&EpisodeArt.on(d),
            WatchingAction|ShowUnaired|WatchingStyle|WatchingSort|Furthest|Premieres=>Watching.on(d),
            _=>true,
        }
    }
    pub fn matches(self,q:&str)->bool{
        let s=self.spec();
        let hay=format!("{} {} {} {}",s.title,s.aliases,s.group.label(),s.help).to_lowercase();
        q.split_whitespace().all(|word|hay.contains(&word.to_lowercase()))
    }
    pub fn results(d:&Data,g:Group,query:&str)->Vec<Self>{
        let searching=!query.trim().is_empty();
        let mut keys:Vec<_>=if !searching&&g==Group::Quick{QUICK}else{Self::ALL}.iter().copied()
            .filter(|k|k.available(d)&&if searching{k.matches(query)}else{g==Group::Quick||k.spec().group==g}).collect();
        if searching{
            let text=query.trim().to_lowercase();
            keys.sort_by_key(|k|{
                let name=k.spec().title.to_lowercase();
                if name==text{0}else if name.starts_with(&text){1}else if name.contains(&text){2}else{3}
            });
        }
        keys
    }
}
// Listing Settings also asks whether the stored rule was changed or is
// unavailable. Never compile a user's expression once per row per redraw.
fn valid_pattern(raw:&str)->bool{
    if raw.is_empty(){return true}
    if raw.len()>2048{return false}
    use sha2::{Digest,Sha256};
    thread_local!{
        static RECENT:std::cell::Cell<Option<([u8;32],bool)>>=const{std::cell::Cell::new(None)};
    }
    let fingerprint=Sha256::digest(raw.as_bytes()).into();
    RECENT.with(|cache|{
        if let Some((previous,ok))=cache.get()&&previous==fingerprint{return ok}
        let valid=crate::selection::valid_rule(raw);
        cache.set(Some((fingerprint,valid)));
        valid
    })
}
pub fn names(raw:&str)->Option<std::collections::BTreeSet<String>>{
    let list=serde_json::from_str::<std::collections::BTreeSet<String>>(raw).ok()?;
    (list.len()<=512&&list.iter().all(|n|!n.trim().is_empty()&&n.len()<=512&&!n.chars().any(char::is_control))).then_some(list)
}
#[cfg(target_os = "macos")]
pub fn system_language() -> String {
    objc2_foundation::NSLocale::preferredLanguages()
        .firstObject().map(|language| language.to_string()).unwrap_or_default()
}
#[cfg(windows)]
pub fn system_language()->String{
    let mut buf=[0u16;85];
    // SAFETY: the Windows locale name API writes at most the supplied length.
    let n=unsafe{windows_sys::Win32::Globalization::GetUserDefaultLocaleName(buf.as_mut_ptr(),buf.len() as i32)};
    if n>1{String::from_utf16_lossy(&buf[..n as usize-1])}else{String::new()}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn pattern_validation_follows_each_edit(){
        for raw in ["[","[","",r"(?i)1080p",r"(?i)1080p","(",".*","  ",crate::selection::RULE_PRESETS[12].1,"[",""]{
            assert_eq!(valid_pattern(raw),crate::selection::valid_rule(raw))
        }
        assert!(!valid_pattern(&"a".repeat(2049)));
    }
    #[test]fn directory_consistency(){
        let mut d=Data::default();
        let mut keys=std::collections::BTreeSet::new();
        for key in Key::ALL{
            let s=key.spec();assert!(keys.insert(s.id));assert_eq!(key.value(&d),s.default);
            assert!(key.validate(s.default).is_ok(),"{}",s.title);
            key.set(&mut d,Some(s.default)).unwrap();key.set(&mut d,None).unwrap();
        }
        assert!(d==Data::default());
    }
    #[test]fn eligible_only_and_direct_hits(){
        let mut d=Data::default();let search=|d:&Data,q:&str|Key::results(d,Group::Quick,q);
        assert!(search(&d,"fallback attempts").is_empty());
        assert_eq!(search(&d,"caption size")[0],Size);
        Selection.set(&mut d,Some("FIRST_STREAM")).unwrap();
        Fallback.set(&mut d,Some("true")).unwrap();
        assert_eq!(search(&d,"fallback attempts"),vec![Attempts]);
        assert!(Rule.set(&mut d,Some("[")).is_err());
        assert!(Timeout.set(&mut d,Some("900")).is_err());
        Subtitles.set(&mut d,Some("ka")).unwrap();
        Remember.set(&mut d,Some("true")).unwrap();
        let slot=d.add("Test").unwrap();d.switch(slot).unwrap();
        assert!(!OnlyPreferred.available(&d));assert!(Remember.on(&d));
        d.switch(1).unwrap();assert_eq!(Subtitles.value(&d),"ka");
    }
}
