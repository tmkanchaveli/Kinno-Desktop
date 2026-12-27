use super::*;
use kinno_windows::providers::Catalog;

#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Confirm{DiscardSet,DeleteSet,DiscardFolder,RemoveFolder,RemoveSource(usize)}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Step{Overview,Folder,Artwork,Pick,Trakt,Genre(usize,usize),Ask(Confirm)}
struct Folder{at:usize,old:V,work:V}
pub(super) struct Editor{
    index:Option<usize>,old:V,work:V,step:Step,folder:Option<Folder>,error:String,query:String,preview:Option<String>,trakt:Option<trakt::Picker>
}
pub(super) enum Change{
    None,Save,Cancel,Addons,Trakt,Connect,Add(V),Folder(usize),Ask(Confirm),Yes,Pick,Artwork,Use(usize,usize),Genre(usize,usize,Option<usize>),Move(usize,usize),
}
fn name(ui:&mut Ui,record:&mut V,key:&str,control:&str,hint:&str){
    let mut content=text(record,key).to_owned();
    let r=slot(ui,60.);
    if edit_line(ui,control,rect(r.left(),r.top()+5.,r.width(),48.),&mut content,hint,false,false).changed(){
        record[key]=V::String(content)
    }
}
fn option(ui:&mut Ui,record:&mut V,key:&str,control:&str,label:&str,default:bool){
    let on=record[key].as_bool().unwrap_or(default);
    let r=slot(ui,54.).shrink2(vec2(0.,2.));
    let resp=hit(ui,control,r,label,Some(on));
    if resp.hovered()||resp.has_focus(){ui.painter().rect_filled(r,10,HOVER);}
    if resp.has_focus(){outline(ui.painter(),r,10)}
    line(ui.painter(),rect(r.left()+9.,r.top(),r.width()-84.,r.height()),label,medium(15.5),FG);
    toggle(ui.painter(),rect(r.right()-62.,r.top(),52.,r.height()),on);
    if resp.clicked(){record[key]=V::from(!on)}
}
fn choose(ui:&mut Ui,record:&mut V,key:&str,prefix:&str,options:&[(&str,&str)]){
    let value=text(record,key);
    let at=options.iter().position(|(k,_)|k.eq_ignore_ascii_case(value))
        .unwrap_or(if value=="wide"||value=="FOLLOW_LAYOUT"{1}else{0});
    let r=slot(ui,56.);let w=(r.width()+6.)/options.len()as f32;
    for (i,(value,label)) in options.iter().enumerate(){
        if text_button(ui,&format!("{prefix}-{i}"),rect(r.left()+w*i as f32,r.top()+4.,w-6.,46.),label,if at==i{Tone::Selected}else{Tone::Neutral}){
            record[key]=V::from(*value)
        }
    }
}
fn reorder(ui:&Ui,r:Rect,name:&str,i:usize,len:usize)->(Rect,Change){
    let mut after=r.right();let mut change=Change::None;
    if len>1{
        for (enabled,key,label,symbol) in [(i+1<len,"later","later",Icon::Down),(i>0,"earlier","earlier",Icon::Up)]{
            if !enabled{continue}
            after-=48.;
            if click(ui,&format!("{key}-{i}"),rect(after,r.center().y-22.,44.,44.),&format!("Move {name} {label}"),symbol,false,Tone::Neutral){
                change=Change::Move(i,if key=="later"{i+1}else{i-1})
            }
        }
    }
    (rect(r.left(),r.top(),after-r.left()-6.,r.height()),change)
}
fn valid_image(edited:&V,old:&V,key:&str)->Result<()>{
    if edited.get(key)==old.get(key)||text(edited,key).trim().is_empty(){return Ok(())}
    if art_url(edited,key).is_empty(){return Err("Use a public HTTPS image address or clear the field.".into())}
    Ok(())
}
fn available(d:&Data,a:usize,c:usize)->Result<(&Addon,&Catalog)>{
    let msg="This provider changed. Choose the catalog again.";
    let a=d.addons().get(a).filter(|a|a.enabled&&!a.needs_setup).ok_or(msg)?;
    Ok((a,a.catalogs.get(c).ok_or(msg)?))
}
impl Editor{
    pub fn new(d:&Data,index:Option<usize>)->Result<Self>{
        let old=if let Some(i)=index{d.active().replica.collections.get(i).ok_or("Open the collection again.")?.clone()}else{sets::new_set()?};
        Ok(Self{index,work:old.clone(),old,step:Step::Overview,folder:None,error:String::new(),query:String::new(),preview:None,trakt:None})
    }
    fn target(&self)->String{self.index.map_or_else(||"new-set".into(),|i|format!("edit-set-{i}"))}
    fn jump(&mut self,step:Step,target:impl Into<String>){
        self.error.clear();self.step=step;focus::request(target)
    }
    fn close_folder(&mut self,commit:bool){
        let f=self.folder.take().expect("folder");
        let i=f.at;
        let existing=i<folders(&self.work).len();
        if commit{
            let mut updated=folders(&self.work).to_vec();
            if existing{updated[i]=f.work}else{updated.push(f.work)}
            self.work["folders"]=V::Array(updated)
        }
        self.jump(Step::Overview,if existing||commit{format!("set-folder-{i}")}else{"add-folder".into()})
    }
    pub fn back(&mut self)->bool{
        self.error.clear();
        match self.step{
            Step::Ask(r)=>match r{
                Confirm::DiscardSet|Confirm::DeleteSet=>self.jump(Step::Overview,"set-name"),
                Confirm::RemoveSource(i)=>self.jump(Step::Folder,format!("remove-src-{i}")),
                _=>self.jump(Step::Folder,"catalog-folder-name")
            },
            Step::Artwork=>self.jump(Step::Folder,"artwork"),
            Step::Genre(a,c)=>self.jump(Step::Pick,format!("pick-{a}-{c}")),
            Step::Pick=>self.jump(Step::Folder,"add-catalog"),
            Step::Trakt=>{self.trakt=None;self.jump(Step::Folder,"add-trakt")}
            Step::Folder=>{
                if self.folder.as_ref().is_some_and(|f|f.work!=f.old){self.jump(Step::Ask(Confirm::DiscardFolder),"cancel")}
                else{self.close_folder(false)}
            }
            Step::Overview=>{
                if self.old==self.work{focus::request(self.target());return true}
                self.jump(Step::Ask(Confirm::DiscardSet),"cancel")
            }
        }
        false
    }
    fn commit(&mut self,store:&mut Store)->Result<bool>{
        if self.step==Step::Artwork{
            let f=self.folder.as_ref().unwrap();
            for key in ["coverImageUrl","heroBackdropUrl","titleLogoUrl"]{valid_image(&f.work,&f.old,key)?}
            self.jump(Step::Folder,"artwork");return Ok(false)
        }
        if self.step==Step::Folder{
            let f=self.folder.as_mut().unwrap();
            if title(&f.work)!=title(&f.old)||title(&f.work).is_empty(){f.work["title"]=V::String(sets::valid_name(title(&f.work))?)}
            valid_image(&f.work,&f.old,"coverImageUrl")?;
            if sources(&f.work).is_empty()&&f.at>=folders(&self.work).len(){return Err("Choose at least one catalog for this folder.".into())}
            self.close_folder(true);return Ok(false)
        }
        if title(&self.work)!=title(&self.old)||title(&self.work).is_empty(){self.work["title"]=V::String(sets::valid_name(title(&self.work))?)}
        if folders(&self.work).is_empty()&&self.index.is_none(){return Err("Add a folder, then choose a catalog.".into())}
        valid_image(&self.work,&self.old,"backdropImageUrl")?;
        let before=self.index.map(|_|&self.old);
        store.edit(|d|sets::save(d,before,Some(self.work.clone())))?;
        let pos=store.data().active().replica.collections.iter().position(|v|id(v)==id(&self.work)).unwrap_or_default();
        focus::request(format!("set-{pos}"));Ok(true)
    }
    fn apply(&mut self,store:&mut Store,cmd:Change)->Result<bool>{
        let d=store.data();
        match cmd{
            Change::None|Change::Addons|Change::Connect=>{}
            Change::Trakt=>{self.trakt=Some(trakt::Picker::default());self.jump(Step::Trakt,"list-query")}
            Change::Save=>return self.commit(store),
            Change::Cancel=>return Ok(self.back()),
            Change::Folder(i)=>{
                let old=if let Some(v)=folders(&self.work).get(i){v.clone()}else{sets::new_folder()?};
                self.folder=Some(Folder{at:i,work:old.clone(),old});
                self.jump(Step::Folder,"catalog-folder-name")
            }
            Change::Artwork=>{self.preview=None;self.jump(Step::Artwork,"cover-art")}
            Change::Pick=>{self.query.clear();self.jump(Step::Pick,"catalog-search")}
            Change::Use(a,c)=>{
                let (_,item)=available(d,a,c)?;
                if item.genres.is_empty(){return self.apply(store,Change::Genre(a,c,None))}
                self.jump(Step::Genre(a,c),if item.home{"genre-all"}else{"genre-opt-0"})
            }
            Change::Genre(a,c,index)=>{
                let (addon,catalog)=available(d,a,c)?;
                let genre=index.map(|i|catalog.genres.get(i).ok_or("Choose a valid genre.")).transpose()?;
                let source=sets::source(addon,catalog,genre.map(String::as_str));
                return self.apply(store,Change::Add(source))
            }
            Change::Add(source)=>{
                let f=&mut self.folder.as_mut().unwrap().work;
                let mut list=sources(f).to_vec();
                if list.iter().any(|s|sets::same_source(s,&source)){return Err("This source is already in the folder.".into())}
                if list.len()>=512{return Err("This folder has reached the source limit.".into())}
                list.push(source);sets::set_sources(f,list);
                if self.trakt.take().is_some(){self.jump(Step::Folder,"add-trakt")}else{self.jump(Step::Folder,"add-catalog")}
            }
            Change::Move(i,j)=>{
                if let Some(f)=&mut self.folder{
                    let mut list=sources(&f.work).to_vec();list.swap(i,j);sets::set_sources(&mut f.work,list);
                    focus::request(format!("{}-{j}",if i>j{"later"}else{"earlier"}))
                }else{
                    let mut list=folders(&self.work).to_vec();list.swap(i,j);self.work["folders"]=V::Array(list);
                    focus::request(format!("set-folder-{j}"))
                }
            }
            Change::Ask(reason)=>self.jump(Step::Ask(reason),"cancel"),
            Change::Yes=>if let Step::Ask(reason)=self.step{
                match reason{
                    Confirm::DiscardSet=>{focus::request(self.target());return Ok(true)}
                    Confirm::DeleteSet=>{
                        store.edit(|d|sets::save(d,Some(&self.old),None))?;
                        focus::request("new-set");return Ok(true)
                    }
                    Confirm::DiscardFolder=>self.close_folder(false),
                    Confirm::RemoveFolder=>{
                        let mut list=folders(&self.work).to_vec();
                        list.remove(self.folder.take().unwrap().at);self.work["folders"]=V::Array(list);
                        self.jump(Step::Overview,"add-folder")
                    }
                    Confirm::RemoveSource(i)=>{
                        let f=&mut self.folder.as_mut().unwrap().work;
                        let mut list=sources(f).to_vec();list.remove(i);sets::set_sources(f,list);
                        self.jump(Step::Folder,"add-catalog")
                    }
                }
            }
        }
        Ok(false)
    }
    fn overview(&mut self,ui:&mut Ui)->Change{
        let v=&mut self.work;
        name(ui,v,"title","set-name","Collection name");
        if sets::on_home(id(v)){option(ui,v,"pinToTop","pin-set","Pin above other catalog rows",false)}
        section(ui,"Inside a folder");
        choose(ui,v,"viewMode","layout",&[("TABBED_GRID","Tabs"),("ROWS","Rows")]);
        if !matches!(text(v,"viewMode"),"ROWS"|"FOLLOW_LAYOUT"){
            option(ui,v,"showAllTab","all-tab","Show an All tab for multiple sources",true)
        }
        section(ui,"Folders");
        for(i,f)in folders(v).iter().enumerate(){
            let r=slot(ui,70.);
            let (part,change)=reorder(ui,r,title(f),i,folders(v).len());
            if !matches!(change,Change::None){return change}
            if row(ui,&format!("set-folder-{i}"),part,title(f),&count(sources(f).len(),"source"),Some(Icon::Folder),None).clicked(){return Change::Folder(i)}
        }
        let r=slot(ui,68.);
        if click(ui,"add-folder",rect(r.left(),r.top()+10.,164.,48.),"Add folder",Icon::Plus,true,Tone::Neutral){return Change::Folder(folders(v).len())}
        if folders(v).is_empty(){note(ui,"Choose which catalogs fill each folder. People using this profile can browse them on Home.",DIM)}
        if self.index.is_some(){
            let r=slot(ui,74.);
            if text_button(ui,"delete-set",rect(r.left(),r.top()+12.,202.,46.),"Remove collection",Tone::Danger){return Change::Ask(Confirm::DeleteSet)}
        }
        Change::None
    }
    fn edit_folder(&mut self,ui:&mut Ui,d:&Data)->Change{
        let f=self.folder.as_mut().unwrap();let v=&mut f.work;
        name(ui,v,"title","catalog-folder-name","Folder name");
        section(ui,"Catalogs");
        for(i,s)in sources(v).iter().enumerate(){
            let label=sets::label(d,s);let r=slot(ui,70.);
            let (part,change)=reorder(ui,r,&label,i,sources(v).len());
            if !matches!(change,Change::None){return change}
            let provider=text(s,"provider");
            let desc=if provider.eq_ignore_ascii_case("tmdb")||provider.eq_ignore_ascii_case("trakt"){
                if sets::source_key(d,s).is_err(){"Check connection or list"}
                else if provider.eq_ignore_ascii_case("tmdb"){"TMDB"}else if matches!(text(s,"mediaType"),"tv"|"series"){"Trakt · Series"}else{"Trakt · Movies"}
            }else{sets::resolve(d,s).map_or("Source unavailable",|(a,_)|a.display())};
            let title=rect(r.left(),r.top()+8.,part.width()-50.,30.);
            describe(ui,title,&format!("{label}, {desc}"),false);line(ui.painter(),title,&label,medium(16.),FG);
            line(ui.painter(),title.translate(vec2(0.,23.)),desc,body(14.),DIM);
            if click(ui,&format!("remove-src-{i}"),rect(part.right()-46.,part.center().y-22.,44.,44.),&format!("Remove {label}"),Icon::Close,false,Tone::Quiet){return Change::Ask(Confirm::RemoveSource(i))}
        }
        let r=slot(ui,68.);
        let width=((r.width()-8.)*0.5).min(171.);
        if click(ui,"add-catalog",rect(r.left(),r.top()+8.,width,48.),"Add catalog",Icon::Plus,true,Tone::Neutral){return Change::Pick}
        if click(ui,"add-trakt",rect(r.left()+width+8.,r.top()+8.,width,48.),"Trakt lists",Icon::Plus,true,Tone::Neutral){return Change::Trakt}
        section(ui,"Home tile");
        choose(ui,v,"tileShape","shape",&[("poster","Poster"),("landscape","Wide"),("square","Square")]);
        option(ui,v,"hideTitle","hide-title","Hide the title under the tile",false);
        let r=slot(ui,68.);
        if row(ui,"artwork",r,"Cover image",if text(v,"coverImageUrl").is_empty(){"Automatic"}else{"Custom"},Some(Icon::Film),None).clicked(){return Change::Artwork}
        if f.at<folders(&self.work).len(){
            let r=slot(ui,73.);
            if text_button(ui,"delete-set-folder",rect(r.left(),r.top()+12.,170.,46.),"Remove folder",Tone::Danger){return Change::Ask(Confirm::RemoveFolder)}
        }
        Change::None
    }


    fn pick(&mut self,ui:&mut Ui,d:&Data)->Change{
        let r=slot(ui,64.);edit_line(ui,"catalog-search",rect(r.left(),r.top()+5.,r.width(),48.),&mut self.query,"Find a catalog",true,false);
        let q=self.query.trim().to_lowercase();let mut any=false;
        for (i,a) in d.addons().iter().enumerate().filter(|(_,a)|a.enabled&&!a.needs_setup){
            let mut shown=false;
            for (j,c) in a.catalogs.iter().enumerate().filter(|(_,c)|kinno_windows::integrations::addons::folder(c)){
                if !q.is_empty()&&!format!("{} {} {}",a.display(),c.name,c.kind).to_lowercase().contains(&q){continue}
                if !shown{caption(ui,a.display());shown=true;any=true}
                let r=slot(ui,64.);
                let detail=if c.genres.is_empty(){c.kind.clone()}else{format!("{}   ·   {}",c.kind,count(c.genres.len(),"genre"))};
                if row(ui,&format!("pick-{i}-{j}"),r,&c.name,&detail,Some(Icon::Grid),None).clicked(){return Change::Use(i,j)}
            }
        }
        if !any{
            note(ui,if q.is_empty(){"Connect a catalog in Add-ons to fill a folder."}else{"No matching catalogs. Try another name."},DIM);
            if q.is_empty(){
                let r=slot(ui,60.);
                if click(ui,"open-addons",rect(r.left(),r.top()+5.,163.,48.),"Add-ons",Icon::Plus,true,Tone::Neutral){return Change::Addons}
            }
        }
        Change::None
    }
    fn content(&mut self,ui:&mut Ui,d:&Data,art:&mut Art,pool:&kinno_windows::tasks::Pool)->Change{
        match self.step{
            Step::Overview=>self.overview(ui),
            Step::Folder=>self.edit_folder(ui,d),
            Step::Artwork=>{
                let folder=self.folder.as_mut().unwrap();
                let f=&mut folder.work;
                let before=text(f,"coverImageUrl").to_string();
                name(ui,f,"coverImageUrl","cover-art","Cover image URL");
                if text(f,"coverImageUrl")!=before{self.preview=None;self.error.clear()}
                let r=slot(ui,58.);
                if click(ui,"preview-cover",rect(r.left(),r.top()+4.,151.,46.),"Preview",Icon::Film,true,Tone::Neutral){
                    let url=art_url(f,"coverImageUrl");
                    if url.is_empty()&&!text(f,"coverImageUrl").is_empty(){self.error="Use a public HTTPS image address or clear the field.".into()}
                    else{self.preview=Some(url)}
                }
                note(ui,"Clear the field to use a title from the catalog.",DIM);
                let r=slot(ui,206.);
                let shape=match text(f,"tileShape"){"landscape"|"wide"=>vec2(293.,165.),"square"=>vec2(165.,165.),_=>vec2(123.,185.)};
                let mat=Rect::from_min_size(r.min+vec2(2.,7.),shape);
                let key=if let Some(preview)=&self.preview{preview.clone()}
                    else if text(f,"coverImageUrl")==text(&folder.old,"coverImageUrl"){first_art(d,f)}
                    else{String::new()};
                paint_cover(ui.painter(),art,mat,&key,title(f),11);
                Change::None
            }
            Step::Pick=>self.pick(ui,d),
            Step::Trakt=>self.trakt.as_mut().unwrap().show(ui,pool,d,&mut self.error),
            Step::Genre(a,c)=>{
                let Ok((_,item))=available(d,a,c)else{return Change::Cancel};
                caption(ui,&item.name);
                if item.home{
                    let r=slot(ui,58.);
                    if row(ui,"genre-all",r,"All genres","",None,None).clicked(){return Change::Genre(a,c,None)}
                }
                for (i,g) in item.genres.iter().enumerate(){
                    let r=slot(ui,58.);
                    if row(ui,&format!("genre-opt-{i}"),r,g,"",None,None).clicked(){return Change::Genre(a,c,Some(i))}
                }
                Change::None
            }
            Step::Ask(reason)=>{
                let (msg,yes,no)=match reason{
                    Confirm::DiscardSet|Confirm::DiscardFolder=>("Leave without saving these changes?".to_owned(),"Discard","Keep editing"),
                    Confirm::DeleteSet=>(format!("Remove “{}” and its folders from this profile? This change travels with Sync when enabled.",title(&self.old)),"Remove","Keep collection"),
                    Confirm::RemoveSource(i)=>(format!("Remove “{}” from this folder? The service stays connected.",sets::label(d,&sources(&self.folder.as_ref().unwrap().work)[i])),"Remove","Keep source"),
                    Confirm::RemoveFolder=>(format!("Remove “{}” from the collection? Your saved titles stay in Library.",title(&self.folder.as_ref().unwrap().work)),"Remove","Keep folder")
                };
                note(ui,&msg,FG);
                let (yes,no)=paired(ui,("confirm-delete",yes,Tone::Danger),("cancel",no,Tone::Neutral));
                if yes{Change::Yes}else if no{Change::Cancel}else{Change::None}
            }
        }
    }
    pub fn show(&mut self,ui:&mut Ui,store:&mut Store,art:&mut Art,pool:&kinno_windows::tasks::Pool)->(Act,bool){
        let b=Bounds::get(ui);
        let (heading,save)=match self.step{
            Step::Overview=>(if self.index.is_some(){"Edit collection"}else{"New collection"},Some("Save")),
            Step::Folder=>("Catalog folder",Some("Done")),
            Step::Artwork=>("Cover image",Some("Done")),
            Step::Pick=>("Add a catalog",None),
            Step::Trakt=>("Trakt lists",None),
            Step::Genre(..)=>("Choose a genre",None),
            Step::Ask(_)=>("Confirm changes",None),
        };
        let mut area=b.body(80.);area.max.x=area.max.x.min(area.left()+755.);
        let mut cmd=Change::None;
        if click(ui,"back",rect(b.side,16.,44.,44.),"Back",Icon::Back,false,Tone::Neutral){cmd=Change::Cancel}
        let h=rect(b.side+54.,12.,area.width()-68.-if save.is_some(){104.}else{0.},52.);
        describe(ui,h,heading,true);line(ui.painter(),h,heading,bold(if b.w<520.{22.}else{29.}),FG);
        if let Some(label)=save&&click(ui,"save-set",rect(area.right()-105.,15.,98.,46.),label,Icon::Check,true,Tone::Primary){cmd=Change::Save}
        if !self.error.is_empty()&&self.step!=Step::Trakt{
            let r=rect(b.side,area.top(),area.width()-10.,58.);
            describe(ui,r,&self.error,false);paragraph(ui.painter(),r,&self.error,medium(15.),ERROR,3);
            area.min.y+=61.;
        }
        let key=match self.step{Step::Overview=>"edit",Step::Folder=>"folder",Step::Pick=>"catalog",Step::Trakt=>"trakt-lists",Step::Artwork=>"cover",Step::Genre(..)=>"genres",Step::Ask(_)=>"confirm"};
        let action=vertical(ui,key,area,|ui|self.content(ui,store.data(),art,pool));
        if !matches!(action,Change::None){cmd=action}
        if matches!(cmd,Change::Connect){return (Act::Go(Page::Trackers),false)}
        if matches!(cmd,Change::Addons){return (Act::Go(Page::Addons),false)}
        let close=match self.apply(store,cmd){Ok(close)=>close,Err(e)=>{self.error=e;false}};
        (Act::Idle,close)
    }
}

