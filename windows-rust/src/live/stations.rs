use super::*;
fn group(ui:&Ui,r:Rect,id:&str,label:&str,count:usize,on:bool)->bool{
    let resp=hit(ui,id,r,&format!("{label}, {count} channels"),Some(on));
    let p=ui.painter();
    if on||resp.hovered(){p.rect_filled(r.shrink(1.),9,if on{ACTIVE}else{HOVER});}
    if resp.has_focus(){outline(p,r,10)}
    let colour=if on{FOCUS}else{FG};
    let n=count.to_string();let w=p.layout_no_wrap(n.clone(),medium(14.),colour).size().x;
    line(p,rect(r.left()+12.,r.top(),r.width()-w-36.,r.height()),label,medium(15.),colour);
    line(p,rect(r.right()-w-11.,r.top(),w+1.,r.height()),&n,medium(14.),if on{ACCENT}else{DIM});
    resp.clicked()
}
impl Live{
    fn navigation(&self,ui:&mut Ui)->Change{
        let mut change=Change::No;
        for (filter,id,n) in [
            (Filter::All,"all",self.snapshot.channels.len()),
            (Filter::Favorites,"favorites",self.favourite_count),
            (Filter::Recent,"recent",self.recent_count)
        ]{
            let r=slot(ui,49.).shrink2(vec2(0.,2.));
            if group(ui,r,&format!("group-{id}"),filter.label(),n,self.filter==filter){change=Change::Filter(filter)}
        }
        if !self.groups.is_empty(){ui.add_space(15.);caption(ui,"Groups")}
        for(i,(name,n))in self.groups.iter().enumerate().take(1500){
            let r=slot(ui,48.).shrink2(vec2(0.,2.));
            if group(ui,r,&format!("group-{i}"),name,*n,matches!(&self.filter,Filter::Group(s) if s==name)){change=Change::Filter(Filter::Group(name.clone()))}
        }
        change
    }
    pub(super)fn filters(&self,ui:&mut Ui)->Change{
        if head(ui,"Channel groups",None){return Change::Back}
        vertical(ui,"channel-groups",Bounds::get(ui).body(82.),|ui|self.navigation(ui))
    }
    fn empty(&self,ui:&mut Ui,b:Bounds)->Change{
        let wide=b.w>=780.&&b.h>400.;
        let width=if wide{(b.w*0.48).min(520.)}else{b.inner()};
        let top=if wide{(b.h*0.32).max(95.)}else{90.};
        vertical(ui,"first-feed",rect(b.side-4.,top,width+16.,b.h-top-4.),|ui|{
            let r=slot(ui,if wide{68.}else{54.});
            line(ui.painter(),r,"Your channels",bold(if wide{39.}else{31.}),FG);
            note(ui,"Connect a TV provider or add an M3U playlist. Programme times appear when a guide is available.",DIM);
            ui.add_space(9.);
            let r=slot(ui,61.);
            if click(ui,"add-feed",rect(r.left(),r.top(),176.,48.),"Add source",Icon::Plus,true,Tone::Primary){return Change::Open(View::Add)}
            Change::No
        })
    }
    pub(super)fn stations(&mut self,ui:&mut Ui,d:&Data,art:&mut Art)->Change{
        let b=Bounds::get(ui);
        if d.active().feeds.is_empty(){return self.empty(ui,b)}
        let wide=b.w>=900.;let mut change=Change::No;
        let x=if wide{b.side+(b.inner()*0.24).min(280.)+26.}else{b.side};let w=b.end-x;
        if wide{
            let r=rect(b.side,89.,x-b.side-24.,42.);
            line(ui.painter(),r,"Live TV",bold(28.),FG);
            let next=vertical(ui,"groups",rect(b.side-4.,145.,x-b.side-17.,b.h-154.),|ui|self.navigation(ui));
            if !matches!(next,Change::No){change=next}
        }
        let compact=w<630.;
        let actions_y=if compact{140.}else{83.};
        let mut right=b.end;
        for (name,label,ico,event) in [("tv-manage","Manage sources",Icon::Settings,Change::Open(View::Management)),("refresh-live","Refresh",Icon::Retry,Change::Refresh),
            ("layout","Change layout",Icon::Grid,Change::Layout),("open-guide","Guide",Icon::Clock,Change::Open(View::Guide))]{
            let label_on=name=="open-guide"&&(wide||w>=450.);
            let width=if label_on{110.}else{45.};
            if click(ui,name,rect(right-width,actions_y,width,45.),label,ico,label_on,if label_on{Tone::Neutral}else{Tone::Quiet}){change=event}
            right-=width+5.;
        }
        if !wide{
            let width=if compact{(right-x).min(215.)}else{131.};
            if click(ui,"groups",rect(if compact{x}else{right-width},actions_y,width,45.),self.filter.label(),Icon::Down,true,Tone::Neutral){change=Change::Open(View::Filters)}
            right-=width+8.
        }
        let (changed,enter)=search(ui,"channel-search",rect(x,81.,if compact{w}else{right-x-5.},48.),&mut self.query,if w<580.{"Find a channel"}else{"Search channels and programmes"});
        if changed||self.visible.is_empty()&&!self.snapshot.channels.is_empty()&&self.query.is_empty()&&self.filter==Filter::All{self.rebuild(d)}
        if enter&&let Some(&n)=self.visible.first(){return Change::Play(n)}
        let top=actions_y+55.;
        let key=format!("station-{}-{}-{}-{}",self.screen,self.filter.label(),self.query,Pref::Grid.value(d));
        let list_action=vertical(ui,&key,rect(x-4.,top,w+8.,b.h-top-6.),|ui|{
            let mut action=self.status(ui);
            let grid=Pref::Grid.value(d)=="grid";
            let cols=if grid{(ui.available_width()/201.).floor().max(1.)as usize}else{1};
            let now=guide::seconds();
            let n=self.visible.len();let meta=slot(ui,40.);
            let title=if n==1{"1 channel".into()}else{format!("{n} channels")};
            line(ui.painter(),meta,&format!("{}    ·    {title}",self.filter.label()),medium(15.),DIM);
            if n==0&&self.loading.is_none(){
                note(ui,if !self.query.is_empty(){"No matching channels. Try a shorter name or another group."}
                    else if self.filter==Filter::Favorites{"Select a star beside a channel to save it here."}
                    else if self.filter==Filter::Recent{"Channels you watch appear here."}
                    else{"No channels are available. Check that a source is enabled."},DIM);
                let r=slot(ui,62.);
                if text_button(ui,"manage-empty",rect(r.left(),r.top()+4.,176.,46.),"Manage sources",Tone::Neutral){action=Change::Open(View::Management)}
            }
            if self.screen>0{
                let r=slot(ui,58.);
                if text_button(ui,"previous-channels",rect(r.left(),r.top(),195.,46.),"Previous channels",Tone::Neutral){self.screen-=1;focus::request("channel-search")}
            }
            for row in self.visible.iter().skip(self.screen*48).take(48).collect::<Vec<_>>().chunks(cols){
                let r=slot(ui,if grid{139.}else{86.});
                let width=(r.width()+10.)/cols as f32;
                for (col,&&n) in row.iter().enumerate(){
                    let r=rect(r.left()+col as f32*width,r.top()+4.,width-10.,r.height()-8.);
                    let c=&self.snapshot.channels[n];
                    let (current,next)=self.snapshot.on(&c.id,now);
                    let favorite=d.active().favourites.contains(&c.id);
                    let star=rect(r.right()-46.,if grid{r.top()+4.}else{r.center().y-22.},44.,44.);
                    let main=if grid{rect(r.left(),r.top(),r.width()-49.,r.height())}else{rect(r.left(),r.top(),r.width()-53.,r.height())};
                    let show=current.map_or("No programme information",|s|&s.title);
                    let resp=hit(ui,&format!("channel-{n}"),main,&format!("Watch {}, {show}",c.name),None);
                    let p=ui.painter();
                    if resp.hovered()||resp.has_focus()||grid{p.rect_filled(r,10,if resp.hovered(){HOVER}else{PANEL});}
                    if resp.has_focus(){outline(p,main,10)}
                    let icon_area=rect(r.left()+12.,if grid{r.top()+12.}else{r.top()+14.},50.,50.);
                    if resp.hovered()||resp.has_focus(){
                        p.rect_filled(icon_area,8,PANEL);icon(p,icon_area.center(),19.,FG,Icon::Play)
                    }else{art.paint(p,icon_area,&c.logo,&c.name,8)}
                    let x=if grid{r.left()+12.}else{r.left()+75.};let end=if grid{r.right()-12.}else{star.left()-8.};
                    let y=if grid{r.top()+67.}else{r.top()+9.};
                    let extent=end-x;let next_on=!grid&&extent>=530.;
                    let avail=if next_on{extent*0.54}else{extent};
                    line(p,rect(x,y,avail,25.),&c.name,medium(17.),FG);
                    line(p,rect(x,y+26.,avail,22.),show,body(14.),DIM);
                    if next_on&&let Some(programme)=next{
                        let right=x+avail+22.;
                        line(p,rect(right,y,end-right,25.),&format!("Next    {}",guide::clock(programme.start)),medium(14.),FOCUS);
                        line(p,rect(right,y+26.,end-right,22.),&programme.title,body(14.),DIM);
                    }
                    let z=r.bottom()-9.;let span=if next_on{avail}else{extent};
                    p.rect_filled(rect(x,z,span,2.),1,LINE);
                    if let Some(now_show)=current{p.rect_filled(rect(x,z,span*now_show.progress(now),2.),1,ACCENT);}
                    if resp.clicked(){action=Change::Play(n)}
                    if click(ui,&format!("star-{n}"),star,if favorite{"Remove from favourites"}else{"Add to favourites"},Icon::Star,false,if favorite{Tone::Selected}else{Tone::Quiet}){action=Change::Star(n)}
                }
            }
            if n>(self.screen+1)*48{
                let r=slot(ui,68.);
                if click(ui,"more-channels",rect(r.left(),r.top()+9.,195.,46.),"More channels",Icon::Next,true,Tone::Neutral){
                    self.screen+=1;focus::request(format!("channel-{}",self.visible[self.screen*48]));
                }
            }
            action
        });
        if !matches!(list_action,Change::No){change=list_action}
        change
    }
}
