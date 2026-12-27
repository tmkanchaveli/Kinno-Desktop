use super::*;
impl Live{
    pub(super) fn setup(&mut self,ui:&mut Ui,d:&Data)->Change{
        let b=Bounds::get(ui);let p=d.active();
        let title=match self.view{
            View::Add=>"Add a source",View::Form=>self.draft.kind.label(),View::Clear=>"Clear recent channels",
            View::Remove(_)=>"Remove source",_=>"TV sources"
        };
        if head(ui,title,if b.w>=620.{Some(&p.name)}else{None}){return Change::Back}
        let width=(b.inner()+8.).min(780.);
        let name=match self.view{View::Form=>"tv-source",View::Management=>"television",_=>"tv-choice"};
        vertical(ui,name,rect((b.w-width)*0.5,82.,width,b.h-90.),|ui|{
            let mut change=self.status(ui);
            if self.verifying.is_some(){return change}
            match self.view{
                View::Management=>{
                    let r=slot(ui,59.);
                    if click(ui,"add-feed",rect(r.left(),r.top(),162.,46.),"Add source",Icon::Plus,true,Tone::Primary){change=Change::Open(View::Add)}
                    if !p.feeds.is_empty()&&click(ui,"refresh-live",rect(r.left()+170.,r.top(),127.,46.),"Refresh",Icon::Retry,true,Tone::Neutral){change=Change::Refresh}
                    if p.feeds.is_empty(){note(ui,kinno_windows::device_text!("Connect a playlist or TV provider. Programme times use this ", "’s time zone."),DIM)}
                    for (n,feed) in p.feeds.iter().enumerate(){
                        let wide=ui.available_width()>610.;
                        let r=slot(ui,if wide{78.}else{130.});
                        let width=if wide{r.width()-220.}else{r.width()};
                        if row(ui,&format!("edit-feed-{n}"),rect(r.left(),r.top(),width,70.),&feed.name,&format!("{}   ·   {}",feed.kind.label(),feed.locator()),None,None).clicked(){change=Change::Edit(Some(n),feed.kind)}
                        let x=if wide{r.right()-213.}else{r.left()};let y=if wide{r.top()+13.}else{r.top()+75.};
                        if text_button(ui,&format!("toggle-feed-{n}"),rect(x,y,110.,44.),if feed.enabled{"Enabled"}else{"Disabled"},if feed.enabled{Tone::Selected}else{Tone::Neutral}){change=Change::Toggle(n)}
                        if text_button(ui,&format!("delete-feed-{n}"),rect(x+116.,y,97.,44.),"Remove",Tone::Quiet){change=Change::Open(View::Remove(n))}
                    }
                    ui.add_space(12.);
                    let r=slot(ui,78.);
                    if toggle_row(ui,"detect-epg",r,"Find programme guides","Use links supplied by playlists",Pref::Epg.on(d)).clicked(){change=Change::Auto}
                    if !p.recent.is_empty(){
                        let r=slot(ui,62.);
                        if row(ui,"clear-recent",r,"Clear recent channels","Only for this profile",None,None).clicked(){change=Change::Open(View::Clear)}
                    }
                }
                View::Clear|View::Remove(_)=>{
                    let focus=if let View::Remove(i)=self.view{
                        p.feeds.get(i).map_or("Source".to_owned(),|f|format!("Remove {} from this profile?",f.name))
                    }else{format!("Clear the channel history for {}?",p.name)};
                    caption(ui,&focus);
                    note(ui,if self.view==View::Clear{"Your favourite channels will stay saved."}else{kinno_windows::device_text!("This disconnects the source on this ", ". Your account with the provider stays active.")},DIM);
                    let r=slot(ui,59.);
                    if text_button(ui,"keep",rect(r.left(),r.top(),116.,46.),"Keep",Tone::Neutral){change=Change::Back}
                    let clear=self.view==View::Clear;
                    if text_button(ui,"confirm-tv",rect(r.left()+128.,r.top(),117.,46.),if clear{"Clear"}else{"Remove"},Tone::Danger){
                        change=if let View::Remove(i)=self.view{Change::Remove(i)}else{Change::Clear}
                    }
                }
                View::Add=>{
                    for (i,(kind,help)) in [
                        (Kind::Playlist,"Web address from your provider"),(Kind::File,kinno_windows::device_text!("Copy the channel list from this ")),
                        (Kind::Xtream,"Server address, username and password"),(Kind::Stalker,"Portal address and MAC address"),
                        (Kind::Xml,"Programme schedule for existing channels")
                    ].into_iter().enumerate(){
                        let r=slot(ui,76.);
                        let existing=matches!(kind,Kind::Xtream|Kind::Stalker)&&p.feeds.iter().any(|f|f.kind==kind);
                        if row(ui,&format!("feed-{i}"),r,kind.label(),if existing{"Edit the connected source"}else{help},Some(if kind==Kind::Xml{Icon::Clock}else{Icon::Live}),None).clicked(){
                            change=Change::Edit(if existing{p.feeds.iter().position(|f|f.kind==kind)}else{None},kind)
                        }
                    }
                }
                View::Form=>{
                    let f=&mut self.draft;
                    fn field(ui:&mut Ui,id:&str,text:&mut String,label:&str,hint:&str,password:bool)->bool{
                        caption(ui,label);let r=slot(ui,55.);
                        let response=edit_line(ui,id,rect(r.left(),r.top(),r.width(),46.),text,hint,false,password);crate::widgets::name_field(&response,label);
                        response.lost_focus()&&ui.input(|i|i.key_pressed(Key::Enter))
                    }
                    let mut submit=false;
                    field(ui,"feed-name",&mut f.name,"Display name","Optional",false);
                    if f.kind==Kind::File{
                        let r=slot(ui,56.);
                        if click(ui,"feed-file",rect(r.left(),r.top(),190.,46.),if f.address.is_empty(){"Choose file"}else{"Change file"},Icon::Folder,true,Tone::Neutral){change=Change::File}
                        if !f.address.is_empty(){note(ui,"A local playlist is ready to check.",FG)}
                    }else{
                        let portal=matches!(f.kind,Kind::Xtream|Kind::Stalker);
                        submit=field(ui,"feed-url",&mut f.address,"Address","https://",true)&&!portal;
                        if f.kind==Kind::Stalker{
                            field(ui,"device",&mut f.device,"MAC address","00:00:00:00:00:00",true);
                        }
                        if portal{
                            let heading=if f.kind==Kind::Xtream{"Username"}else{"Username, if required"};
                            field(ui,"feed-user",&mut f.user,heading,"Username",false);
                            submit|=field(ui,"feed-pass",&mut f.password,"Password","Password",true);
                        }
                    }
                    note(ui,"Only connect a source you trust. Kinno checks it before saving it for this profile.",DIM);
                    let r=slot(ui,64.);
                    if click(ui,"save-feed",rect(r.left(),r.top()+5.,198.,48.),"Check and save",Icon::Check,true,Tone::Primary)||submit{change=Change::Submit}
                }
                _=>{}
            }
            change
        })
    }
}
