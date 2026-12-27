use kinno_windows::{focus,model::Data,prefs::Key};
/// Keep each visit's discovery choices on the navigation stack.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Explore{
    pub source:Option<usize>,pub media:usize,pub order:usize,pub page:usize,
}
#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub enum Page{
    #[default]Home,Search,Explore(Explore),Library,Profiles,Account,Settings,Shuffle(String),Trailer(String),Detail(String),Sources(String,usize),
    Metadata,SkipServices,Scores,Posters,Activity,Badges,Cloud,Peers,Servers,Plugins,Trackers,TvSettings,Network(usize),Genre(usize),Shelf(usize),Catalog(String),BoxSet(String),WatchList,Upcoming,History,HistoryItem(String,usize),Resume,Live,Sports,Addons,Import,
    ClearHistory,About,Downloads,Sync,Collections,Collection(String,String),Folder(String),PickTitles(String),Open
}
impl Page{
    pub fn label(&self)->&'static str{
        match self{
            Self::Home=>"home",Self::Account=>"account",Self::Search=>"search",Self::Explore(_)=>"explore",Self::Library=>"library",Self::Profiles=>"profiles",
            Self::Settings=>"settings",Self::Shuffle(_)=>"shuffle",Self::Trailer(_)=>"trailer",Self::Detail(_)=>"details",Self::Sources(..)=>"sources",
            Self::Network(_)=>"network",Self::Genre(_)=>"genre",Self::Shelf(_)|Self::Catalog(_)=>"shelf",Self::BoxSet(_)=>"box-set",Self::WatchList=>"watching",Self::Upcoming=>"upcoming",Self::History=>"history",Self::HistoryItem(..)=>"history-item",Self::Resume=>"resume",
            Self::SkipServices=>"skip-services",Self::Metadata=>"metadata",Self::Scores=>"scores",Self::Posters=>"posters",Self::Activity=>"activity",Self::Badges=>"badges",Self::Peers=>"peers",Self::Cloud=>"debrid",Self::Plugins=>"plugins",Self::Trackers=>"trackers",Self::Servers=>"servers",Self::TvSettings=>"tv-settings",Self::Live=>"live",Self::Sports=>"sports",Self::Addons=>"addons",Self::Import=>"import",
            Self::ClearHistory=>"clear-history",Self::About=>"about",Self::Downloads=>"downloads",
            Self::Sync=>"sync",Self::Collections=>"collections",Self::Collection(..)=>"collection",Self::Folder(_)=>"folder",Self::PickTitles(_)=>"pick-titles",Self::Open=>"open"
        }
    }
    pub fn enabled(&self,data:&Data)->bool{
        match self{Self::Live=>Key::Live.on(data),Self::Sports=>Key::Sports.on(data),_=>true}
    }
    pub fn first(&self)->&'static str{
        match self{Self::Home|Self::Live|Self::Sports=>"menu",Self::SkipServices=>"skip-anime",Self::Account=>"email",Self::Shuffle(_)=>"shuffle-play",Self::Detail(_)=>"play",Self::Settings=>"setting-search",Self::Search=>"find",Self::Explore(_)=>"explore-all",
            Self::PickTitles(_)=>"pick-search",Self::Resume=>"resume-now",Self::HistoryItem(..)=>"toggle-hidden",Self::Sources(..)=>"source-0",Self::Profiles=>"profile-1",Self::Scores|Self::Posters=>"service-value",Self::Badges=>"badge-import",Self::Plugins=>"plugins-enabled",Self::Open=>"open",_=>"back"}
    }
}
#[derive(Default)]
pub struct Nav{pub current:Page,stack:Vec<(Page,Option<String>)>}
impl Nav{
    pub fn start(data:&Data)->Self{
        let p=if data.active().needs_pin()||data.profiles.len()>1&&!Key::Remember.on(data){Page::Profiles}else{Self::home(data)};
        Self{current:p,stack:vec![]}
    }
    pub fn home(data:&Data)->Page{
        if data.active().needs_pin(){Page::Profiles}
        else if Key::ResumeAfter.on(data)&&crate::history::resume(data).is_some(){Page::Resume}
        else{Page::Home}
    }
    pub fn go(&mut self,page:Page){
        if page==self.current{return}
        if matches!(self.current,Page::Explore(_))&&matches!(page,Page::Explore(_)){
            // A different discovery filter stays in the same browsing destination.
            self.current=page;return
        }
        let target=focus::anchor();
        if page==Page::Home{self.reset(page);return}
        if self.stack.len()==16{self.stack.remove(0);}
        focus::request(page.first());
        self.stack.push((std::mem::replace(&mut self.current,page),target));
    }
    pub fn reset(&mut self,page:Page){
        self.stack.clear();focus::request(page.first());self.current=page;
    }
    pub fn back(&mut self,d:&Data){
        if d.active().needs_pin(){if self.current==Page::Account{self.reset(Page::Profiles)}return}
        while let Some((page,anchor))=self.stack.pop(){
            if page.enabled(d){
                focus::request(anchor.unwrap_or_else(||page.first().into()));
                self.current=page;return
            }
        }
        if self.current!=Page::Profiles{self.reset(Page::Home)}
    }
    pub fn titles(&self)->impl Iterator<Item=&str>+Clone{
        self.stack.iter().map(|v|&v.0).chain(std::iter::once(&self.current)).filter_map(|page|match page{
            Page::Shuffle(k)|Page::Detail(k)|Page::Trailer(k)|Page::BoxSet(k)|Page::Sources(k,_)|Page::HistoryItem(k,_)=>Some(k.as_str()),
            _=>None
        })
    }
    pub fn at_root(&self)->bool{self.stack.is_empty()}
}
#[derive(Clone,Copy)]
pub enum Pick{Play,Sources,Beginning}

#[test]
fn back_restores_the_specific_explore_view_without_filter_history(){
    let mut nav=Nav::default();
    let first=Explore{source:Some(1),media:2,order:1,page:1};
    nav.go(Page::Explore(Explore::default()));
    nav.go(Page::Explore(first));
    nav.go(Page::Library);
    nav.go(Page::Explore(Explore{media:1,..Default::default()}));
    let data=Data::default();
    nav.back(&data);
    assert_eq!(nav.current,Page::Library);
    nav.back(&data);
    assert_eq!(nav.current,Page::Explore(first));
    nav.back(&data);
    assert_eq!(nav.current,Page::Home);
}
#[derive(Default)]
pub enum Act{
    #[default]Idle,Availability,ScanLibraries,Cloud(Box<crate::cloud::Playback>),Manual,Shuffle(String,Option<(bool,usize,Pick)>),Retry,TitleSettings,FolderPreview,Trailer(String),Handoff(String),Tune(Box<kinno_windows::guide::Channel>),Queue(String,usize,usize),Transfer(String,kinno_windows::downloads::State),Offline(String,usize),MoreCatalogs,More(String,usize),BoxMore(usize),Go(Page),Back,Save(String),Choose(String,usize),Start(String,usize,usize),File,
    AddTo(String),Watched(String,usize),Remember(String),Forget(usize),OpenAccount(u8),OpenViewer(u8),Switch(u8),AddProfile(String),Lock,ViewerReady,Interrupted(bool),HistoryEdit(String,usize,bool),Clear,Import,Resolve(String,bool),
}
