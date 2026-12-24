use super::*;
fn framed(ui:&Ui,rect:Rect,title:&str,second:&str,id:&str,live:bool)->bool{
    let resp=hit(ui,id,rect,&format!("{title}, {second}"),None);
    let p=ui.painter();let inside=rect.shrink2(vec2(12.,7.));
    p.rect_filled(rect,8,if resp.hovered(){HOVER}else if live{Color32::from_rgb(47,39,35)}else{PANEL});
    if live{p.rect_filled(Rect::from_min_size(rect.left_top()+vec2(2.,9.),vec2(3.,rect.height()-18.)),2,ACCENT);}
    if resp.has_focus(){outline(p,rect,8)}
    let (top,rest)=inside.split_top_bottom_at_y(inside.top()+24.);
    line(p,top,second,medium(14.),if live{FOCUS}else{DIM});
    line(p,rest,title,medium(16.),FG);
    resp.clicked()
}
impl Live{
    pub(super)fn guide(&mut self,ui:&mut Ui)->Change{
        let b=Bounds::get(ui);let now=guide::seconds();let at=now+self.offset;
        if head(ui,"Guide",Some(&guide::dated(at))){return Change::Back}
        let mut action=Change::No;
        let wide=b.w>=700.;let n=if wide{2}else{1};
        let mut x=b.side;
        for (name,label,shift) in [("earlier","Earlier",-3600),("now","Now",0),("later","Later",3600)]{
            if text_button(ui,name,rect(x,75.,95.,44.),label,if shift==0&&self.offset==0{Tone::Selected}else{Tone::Neutral}){
                self.offset=if shift==0{0}else{(self.offset+shift).clamp(-10800,169200)};
            }
            x+=100.;
        }
        if wide{line(ui.painter(),rect(x+12.,75.,b.end-x-12.,44.),"Select a programme for times and details",body(15.),DIM)}
        let key=format!("guide-{}-{}",self.offset,self.screen);
        vertical(ui,&key,b.body(131.),|ui|{
            if self.visible.is_empty(){note(ui,"No channels match this filter.",DIM)}
            let from=self.screen*48;
            if from>0{let r=slot(ui,56.);if text_button(ui,"guide-prev",rect(r.left(),r.top(),200.,44.),"Previous channels",Tone::Neutral){self.screen-=1;focus::request("now")}}
            for &i in self.visible.iter().skip(from).take(48){
                let c=&self.snapshot.channels[i];
                let r=slot(ui,83.).shrink2(vec2(0.,4.));
                let left=(r.width()*if wide{0.25}else{0.36}).min(264.);
                let channel=rect(r.left(),r.top(),left-5.,r.height());
                let resp=hit(ui,&format!("tune-{i}"),channel,&format!("Watch {}",c.name),None);
                if resp.hovered(){ui.painter().rect_filled(channel,8,HOVER);}
                if resp.has_focus(){outline(ui.painter(),channel,8)}
                paragraph(ui.painter(),channel.shrink2(vec2(7.,14.)),&c.name,medium(16.),FG,2);
                if resp.clicked(){action=Change::Play(i)}
                let list=self.snapshot.schedule(&c.id);
                let mut col=0;let width=(r.width()-left)/n as f32;
                for (j,show)in list.iter().enumerate().filter(|(_,s)|s.end>at).take(n){
                    let area=rect(r.left()+left+width*col as f32+4.,r.top(),width-7.,r.height());
                    if framed(ui,area,&show.title,&show.hours(),&format!("programme-{i}-{j}"),show.airing(now)){action=Change::Open(View::Programme(i,j))}
                    col+=1;
                }
                if col==0{
                    let a=rect(r.left()+left+6.,r.top(),r.width()-left-8.,r.height());
                    line(ui.painter(),a,"No listing for this time",body(15.),DIM)
                }
            }
            if self.visible.len()>from+48{let r=slot(ui,58.);if text_button(ui,"guide-next",rect(r.left(),r.top(),180.,44.),"More channels",Tone::Neutral){self.screen+=1;focus::request("now")}}
        });
        action
    }
    pub(super)fn programme(&mut self,ui:&mut Ui,i:usize,j:usize,art:&mut Art)->Change{
        let b=Bounds::get(ui);let now=guide::seconds();
        let snapshot=self.snapshot.clone();
        let Some(c)=snapshot.channels.get(i)else{return Change::Back};
        let Some(show)=snapshot.schedule(&c.id).get(j)else{return Change::Back};
        let future=show.start>now;
        let wide=b.w>925.;
        if wide&&!show.art.is_empty(){
            let bg=rect(b.w*0.32,0.,b.w*0.68,b.h);
            art.paint(ui.painter(),bg,&show.art,&show.title,0);fade(ui.painter(),bg,BG,CLEAR,false)
        }
        if head(ui,"Programme",None){return Change::Back}
        let width=b.inner().min(680.);
        vertical(ui,&format!("programme-{i}-{j}"),rect(b.side-4.,91.,width+8.,b.h-99.),|ui|{
            let mut result=self.status(ui);
            caption(ui,&c.name);
            let text_width=ui.painter().layout_no_wrap(show.title.clone(),bold(if b.w<530.{27.}else{32.}),FG).size().x;
            let r=slot(ui,if text_width>width-22.{84.}else{47.});
            paragraph(ui.painter(),r,&show.title,bold(if b.w<530.{27.}else{32.}),FG,2);
            note(ui,&format!("{}    ·    {}",if future{"Upcoming"}else if show.airing(now){"On now"}else{"Ended"},format!("{} – {}",guide::dated(show.start),guide::clock(show.end))),ACCENT);
            if !show.description.is_empty(){note(ui,&show.description,DIM)}
            if future{note(ui,"This programme hasn’t started. Opening the channel plays what’s on now.",FG)}
            if show.end<=now{note(ui,"This programme has ended. You can watch the current broadcast.",FG)}
            let r=slot(ui,66.);
            if click(ui,"watch-channel",rect(r.left(),r.top()+4.,212.,50.),if show.airing(now){"Watch live"}else{"Open channel now"},Icon::Play,true,Tone::Primary){result=Change::Play(i)}
            if self.snapshot.schedule(&c.id).len()>1{
                ui.add_space(12.);
                caption(ui,"More on this channel");
                for (id,delta) in [("programme-earlier",-1isize),("programme-later",1)]{
                    if let Some(k)=j.checked_add_signed(delta)&&let Some(adjacent)=self.snapshot.schedule(&c.id).get(k){
                        let r=slot(ui,75.).shrink2(vec2(0.,3.));
                        let label=if delta<0{"Previous"}else{"Next"};
                        if framed(ui,r,&adjacent.title,&format!("{label}    ·    {}",guide::dated(adjacent.start)),id,adjacent.airing(now)){
                            self.view=View::Programme(i,k);
                            focus::request("watch-channel")
                        }
                    }
                }
            }
            result
        })
    }
    pub(super)fn preferences(&mut self,ui:&mut Ui)->Change{
        let b=Bounds::get(ui);
        if head(ui,"Your sports",None){return Change::Back}
        if text_button(ui,"apply-interests",rect(b.end-100.,17.,100.,46.),"Save",Tone::Primary){return Change::SaveInterests}
        let w=(b.inner()+8.).min(850.);
        vertical(ui,"sports-prefs",rect((b.w-w)*0.5,80.,w,b.h-87.),|ui|{
            let change=self.status(ui);
            caption(ui,"Choose the sports you follow");
            let r=slot(ui,66.);let col=(r.width()+5.)/3.;
            for(i,(v,label))in [("Soccer","Soccer"),("F1","Formula 1"),("UFC","UFC")].iter().enumerate(){
                let on=self.choice.sports.contains(*v);
                let area=rect(r.left()+i as f32*col,r.top()+5.,col-5.,49.);
                if button(ui,&format!("interest-{v}"),area,label,if on&&col>145.{Some(Icon::Check)}else{None},true,if on{Tone::Selected}else{Tone::Neutral}).clicked(){
                    if on{self.choice.sports.remove(*v);}else{self.choice.sports.insert(v.to_string());}
                    self.error.clear()
                }
            }
            if self.choice.sports.contains("Soccer"){
                note(ui,"Leave both lists empty for all soccer. Selecting a team or league narrows your schedule.",DIM);
                let r=slot(ui,59.);
                for (i,(name,count)) in [("Leagues",self.choice.soccer_league_ids.len()),("Teams",self.choice.soccer_team_ids.len())].iter().enumerate(){
                    if text_button(ui,&format!("scope-{i}"),rect(r.left()+i as f32*154.,r.top(),147.,46.),&format!("{name}   {count}"),if self.area==i as u8{Tone::Selected}else{Tone::Neutral}){
                        self.area=i as u8;self.team.clear()
                    }
                }
                let r=slot(ui,56.);
                search(ui,"team-filter",rect(r.left(),r.top(),r.width(),46.),&mut self.team,if self.area==0{"Find a league"}else{"Find a team"});
                let q=sports::normalized(&self.team);
                let (list,ids)=if self.area==0{(sports::LEAGUES,&mut self.choice.soccer_league_ids)}else{(sports::TEAMS,&mut self.choice.soccer_team_ids)};
                for &(key,name,aliases) in list{
                    if !q.is_empty()&&!sports::normalized(name).contains(&q)&&!aliases.iter().any(|v|sports::normalized(v).contains(&q)){continue}
                    let r=slot(ui,54.).shrink2(vec2(0.,2.));
                    if row(ui,&format!("follow-{key}"),r,name,"",None,Some(ids.contains(key))).clicked()&&!ids.remove(key){ids.insert(key.into());}
                }
            }
            change
        })
    }

    pub(super)fn events(&mut self,ui:&mut Ui,d:&Data)->Change{
        let b=Bounds::get(ui);let now=guide::seconds();let wide=b.w>840.&&b.h>=560.;let configured=d.active().sports.completed;
        let mut action=Change::No;
        let top=if wide{105.}else{78.};
        line(ui.painter(),rect(b.side,top,b.inner()*0.5,54.),"Sports",bold(if wide{39.}else{29.}),FG);
        let right=if wide{b.side+233.}else{b.end-150.};
        if click(ui,"interests",rect(right,top+5.,151.,46.),"Interests",Icon::Settings,true,Tone::Neutral){action=Change::Open(View::Preferences)}
        if wide&&click(ui,"events-guide",rect(right+160.,top+5.,116.,46.),"Guide",Icon::Clock,true,Tone::Neutral){action=Change::Open(View::Guide)}
        let y=top+73.;
        if configured{
            let w=if wide{(b.inner()*0.63).min(750.)}else{b.inner()-58.};
            search(ui,"event-search",rect(b.side,y,w,48.),&mut self.event_search,"Find a team or channel");
            if !wide&&click(ui,"events-guide",rect(b.end-47.,y,47.,46.),"Guide",Icon::Clock,false,Tone::Neutral){action=Change::Open(View::Guide)}
        }
        let body_y=y+if configured{64.}else{0.};
        let mut area=b.body(body_y);
        if wide{area.max.x=area.left()+(b.inner()*0.63).min(750.)+16.}
        vertical(ui,"sport-results",area,|ui|{
            let change=self.status(ui);if !matches!(change,Change::No){action=change}
            if !configured{
                note(ui,"Choose sports, teams or leagues to see matching broadcasts in your channel guide.",FG);
                let r=slot(ui,66.);
                if click(ui,"select-sports",rect(r.left(),r.top()+6.,206.,48.),"Choose sports",Icon::Star,true,Tone::Primary){action=Change::Open(View::Preferences)}
                return
            }
            if self.matching.is_some(){note(ui,"Finding programmes…",DIM)}
            let mut any=false;
            let q=self.event_search.trim().to_lowercase();
            for live in [true,false]{
                let mut heading=true;
                for &(i,j,sport)in &self.matches.events{
                    let Some(c)=self.snapshot.channels.get(i)else{continue};
                    let Some(s)=self.snapshot.schedule(&c.id).get(j)else{continue};
                    if s.end<=now||s.airing(now)!=live||!q.is_empty()&&!format!("{} {sport} {} {}",s.title,c.name,s.description).to_lowercase().contains(&q){continue}
                    any=true;
                    if heading{caption(ui,if live{"On now in your guide"}else{"Next 48 hours"});heading=false}
                    let r=slot(ui,if wide{110.}else{90.}).shrink2(vec2(0.,5.));
                    let label=format!("{}    ·    {}    ·    {}",if live{s.hours()}else{guide::dated(s.start)},sport,c.name);
                    let detail=if live{rect(r.left(),r.top(),r.width()-51.,r.height())}else{r};
                    let resp=hit(ui,&format!("event-{i}-{j}"),detail,&format!("{}    {label}",s.title),None);
                    let p=ui.painter();
                    p.rect_filled(r,11,if resp.hovered(){HOVER}else{PANEL});
                    if resp.has_focus(){outline(p,detail,11)}
                    let x=r.left()+17.;let y=r.center().y;let w=r.width()-58.;
                    line(p,rect(x,y-29.,w,23.),&label,medium(14.),if live{FOCUS}else{DIM});
                    line(p,rect(x,y-3.,w,32.),&s.title,bold(if wide{22.}else{18.}),FG);
                    if live{
                        if click(ui,&format!("watch-event-{i}-{j}"),rect(r.right()-50.,y-23.,46.,46.),&format!("Watch {}",s.title),Icon::Play,false,Tone::Quiet){
                            action=Change::Play(i)
                        }
                    }else{icon(p,r.right_center()-vec2(23.,0.),19.,DIM,Icon::Next)}
                    if live{p.rect_filled(rect(x,r.bottom()-6.,(r.width()-34.)*s.progress(now),2.),1,ACCENT);}
                    if resp.clicked(){action=Change::Open(View::Programme(i,j))}
                }
            }
            if !any&&self.matching.is_none()&&self.loading.is_none(){note(ui,if q.is_empty(){"No matching broadcasts in the guide."}else{"No matching broadcasts. Try another team or channel."},DIM)}
            if !self.matches.candidates.is_empty(){
                caption(ui,"Possible channels");
                note(ui,"These channel names match your interests. The programme hasn’t been confirmed.",DIM);
                for &i in &self.matches.candidates{
                    if let Some(ch)=self.snapshot.channels.get(i)&&ch.name.to_lowercase().contains(&q){
                        let r=slot(ui,68.);
                        if row(ui,&format!("candidate-{i}"),r,&ch.name,"Open current broadcast",Some(Icon::Live),None).clicked(){action=Change::Play(i)}
                    }
                }
            }
            if self.matches.limited{note(ui,"Showing the first 120 matches and up to 24 possible channels.",DIM)}
            let r=slot(ui,68.);
            if click(ui,"sport-sources",rect(r.left(),r.top()+9.,179.,46.),"TV sources",Icon::Settings,true,Tone::Neutral){action=Change::Open(View::Management)}
            if click(ui,"refresh-live",rect(r.left()+186.,r.top()+9.,129.,46.),"Refresh",Icon::Retry,true,Tone::Quiet){action=Change::Refresh}
        });
        action
    }
}
