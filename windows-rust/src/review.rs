//! Isolated review only. The harness drives the window, reads its framebuffer
//! and can supply a plain-text paste without accessing the user's clipboard.
use eframe::egui::{Context,Event,ViewportCommand};
use kinno_windows::{focus,model::*,storage::{Result,Store},prefs::Key};
use serde_json::{Value,json};
use std::{fs,path::{Path,PathBuf},time::Instant};
mod hold_input;
mod desktop;
pub struct Review{script:Option<desktop::Script>,hold_pointer:Option<hold_input::Pointer>,pub typed_chars:usize,pub query_chars:usize,pub choice:Option<usize>,pointer:std::collections::VecDeque<(u128,&'static str)>,pub art:(usize,usize,usize),pub live:Value,pub scores:Value,dir:PathBuf,requested:Option<String>,start:Instant,jobs:Vec<std::thread::JoinHandle<()>>}
impl Review{
    pub fn new(dir:PathBuf,start:&crate::Start)->Self{Self{script:desktop::Script::new(start),hold_pointer:hold_input::Pointer::for_fixture(start),typed_chars:0,query_chars:0,choice:None,pointer:Default::default(),art:(0,0,0),live:Value::Null,scores:Value::Null,dir,requested:None,start:Instant::now(),jobs:Vec::new()}}
    pub fn hold_input(&mut self,input:&mut eframe::egui::RawInput,ctx:&Context,player:Option<&crate::Player>){
        if let Some(script)=&mut self.script{script.poll(ctx,input)}
        if let Some(pointer)=&self.hold_pointer{
            if let Some(player)=player{pointer.poll(input,ctx.content_rect(),player)}
            else{pointer.hover(input,ctx.content_rect())}
        }
    }
    pub fn paste(&self,input:&mut eframe::egui::RawInput){
        let path=self.dir.join("paste.txt");
        if !path.symlink_metadata().is_ok_and(|m|m.is_file()&&m.len()<=8192){return}
        if let Ok(text)=fs::read_to_string(&path)&&fs::remove_file(&path).is_ok()&&!text.chars().any(char::is_control){input.events.push(Event::Paste(text))}
    }
    pub fn tick(&mut self,ctx:&Context,route:&str,store:&Store,video:Option<Value>,ready:bool){
        if self.script.is_some(){ctx.request_repaint_after(std::time::Duration::from_millis(60));}
        let d=store.data();
        self.jobs.retain(|t|!t.is_finished());
        for event in ctx.input(|i|i.events.clone()){
            let signal=match event{
                Event::PointerGone=>Some("gone"),
                Event::MouseWheel{..}=>Some("wheel"),
                Event::PointerMoved(..)=>Some("move"),
                Event::PointerButton{pressed:true,..}=>Some("down"),
                Event::PointerButton{pressed:false,..}=>Some("up"),
                _=>None,
            };
            if let Some(name)=signal{
                if self.pointer.len()>=12{self.pointer.pop_front();}
                self.pointer.push_back((self.start.elapsed().as_millis(),name))
            }
            if let Event::Screenshot{image,..}=event&&let Some(name)=self.requested.take(){
                let path=self.dir.join(format!("{name}.png"));
                self.jobs.push(std::thread::spawn(move||{
                    let raw=image.pixels.iter().flat_map(|p|p.to_array()).collect::<Vec<_>>();
                    let tmp=path.with_extension("partial.png");
                    if image::save_buffer(&tmp,&raw,image.width() as u32,image.height() as u32,image::ColorType::Rgba8).is_ok(){let _=fs::rename(tmp,path);}
                }));
            }
        }
        let file=self.dir.join("request");
        if self.requested.is_some()||!file.is_file(){return}
        let Ok(raw)=fs::read_to_string(&file)else{return};
        let Some((op,name))=raw.trim().split_once(' ')else{return};
        if !matches!(op,"inspect"|"capture")||name.is_empty()||name.len()>50||!name.bytes().all(|c|c.is_ascii_alphanumeric()||b"-_".contains(&c)){return}
        let hold=kinno_windows::hold::Settings::parse(Key::HoldSpeed.saved(d),Key::HoldRate.saved(d));
        let scale=ctx.pixels_per_point();
        let controls=focus::widgets().into_iter().map(|(id,r)|(id,json!([r.left(),r.top(),r.width(),r.height()]))).collect::<serde_json::Map<String,Value>>();
        let repaints=ctx.repaint_causes().into_iter().map(|cause|format!("{}:{}",Path::new(cause.file).file_name().unwrap_or_default().to_string_lossy(),cause.line)).collect::<Vec<_>>();
        let mut state=json!({
            "repaints":repaints,
            "pointer":self.pointer,"route":route,"elapsed_ms":self.start.elapsed().as_millis(),"runtime_ready":ready,"slot":d.active_slot,
            "viewer": {"remote_slot":d.active().identity.remote_index,"admitted":d.active().admitted,"official":kinno_windows::service::viewers::official_available(),"locked":d.active().needs_pin(),"pin":d.active().locked,"inherited":d.active().inherited_addons,
                "timed_out":d.active().identity.wait()>0,"colour":d.active().identity.colour},
            "titles":d.active().titles.len(),"profiles":d.profiles.len(),"connected":d.active().account.is_some(),"saved":d.active().saved.len(),
            "discovery":metadata_summary(d),
            "art":self.art,"guide":self.live,"stars":d.active().favourites.len(),"recent":d.active().recent.len(),"tv_feeds":d.active().feeds.len(),
            "servers":d.active().servers.iter().map(|s|json!({"enabled":s.enabled,"configured":s.usable(),"selected":s.selected(),"libraries":s.libraries.len(),"history":s.import_watch_state,"metadata":s.use_catalog_metadata})).collect::<Vec<_>>(),
            "server_marks":d.active().server_marks.len(),
            "folders":{"personal":d.active().folders.values().map(Vec::len).collect::<Vec<_>>(),
                "catalog":d.active().replica.collections.iter().map(|v|kinno_windows::sets::folders(v).iter().map(|f|kinno_windows::sets::sources(f).len()).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "cache":d.active().set_pages.values().map(|p|p.keys.len()).collect::<Vec<_>>(),
                "ordered":d.active().shelves.iter().enumerate().filter(|(_,s)|s.source=="collection").map(|(i,_)|i).collect::<Vec<_>>()},
            "downloads":d.active().downloads.iter().map(|j|json!([j.state,j.bytes,j.total,j.path.is_some()])).collect::<Vec<_>>(),
            "catalog": {"providers":d.addons().len(),"enabled":d.addons().iter().filter(|a|a.enabled).count(),"shelves":d.active().shelves.iter().map(|s|s.titles.len()).collect::<Vec<_>>(),"visible":d.active().shelves.iter().filter(|s|!s.hidden&&!s.duplicate).count(),"hero":d.active().shelves.iter().filter(|s|!s.hidden&&!s.exclude_hero).count(),"search":d.active().hits.len(),"titles":d.active().titles.len(),"saved":d.active().saved.len(),"sources":d.active().fetched.values().map(Vec::len).sum::<usize>()},
            "state": {"next":Key::Next.on(d),"sub":Key::Subtitles.value(d),"audio":Key::Audio.value(d),
                "live":Key::Live.on(d),"sports":Key::Sports.on(d),"hero":Key::Hero.on(d),"size":Key::Size.number(d),
                "progress":d.active().progress.values().map(|p|p.position_ms).collect::<Vec<_>>(),
                "interrupted":d.active().interrupted.is_some(),"hidden":d.active().hidden.len(),"sync_enabled":d.active().replica.enabled,"auto_sync":d.active().replica.automatic,"checked":d.active().replica.last,
                "collections":d.active().replica.collections.len(),"queued":d.active().replica.outstanding(d.active()),
                "history":d.active().history.len(),"pending":d.active().pending.len(),"conflicts":d.active().conflicts.len()},
            "menu":crate::browse::navigation::open(ctx),"controls":controls,"focus":focus::current(),"scale":scale,
            "size":[ctx.viewport_rect().width(),ctx.viewport_rect().height()],"video":video,
            "fullscreen":ctx.input(|i|i.viewport().fullscreen)
        });
        if route=="settings"{state["input_counts"]=json!({"typed":self.typed_chars,"query":self.query_chars});}
        state["state"]["unread"]=json!(d.active().replica.incomplete);
        state["state"]["hold_speed"]=json!(hold.is_some_and(|v|v.enabled));
        state["state"]["hold_rate"]=json!(hold.map(|v|v.speed));
        state["enrichment"]=self.scores.clone();
        let t=&d.active().tracking;
        let plugins=kinno_windows::integrations::plugins::effective(d);
        state["animation_ms"]=json!((ctx.style().animation_time*1000.)as u32);
        state["language"]=json!(kinno_windows::customization::language(d));
        state["plugins"]=serde_json::json!({"enabled":plugins.enabled,"grouped":plugins.group_by_repository,"shared":d.active().inherited_plugins,"repositories":plugins.repositories.len(),"installed":plugins.repositories.iter().flat_map(|r|&r.scrapers).filter(|s|s.installed()).count(),"grants":plugins.repositories.iter().filter(|r|r.enabled&&r.network).flat_map(|r|&r.scrapers).filter(|s|s.enabled&&s.network).count(),"sources":d.active().fetched.values().flatten().filter(|s|s.provider.starts_with("plugin-")).count()});
        if matches!(route,"sources"|"debrid"|"peers"){
            let p=d.active();
            let peer=kinno_windows::peer::Settings::from(&p.settings);
            let debrid=kinno_windows::integrations::debrid::Settings::from_profile(p);
            let sources=p.fetched.values().flatten().collect::<Vec<_>>();
            state["optional"]=json!({"peer":peer.enabled,"upload":peer.upload,"hide":peer.hide_stats,"profile":peer.profile.key(),"limit":peer.cache.bytes(),
                "debrid":debrid.enabled,"library":debrid.cloud_library_enabled,"service":debrid.provider.map(|v|v.id()),"preflight":debrid.preparation_limit,"max":debrid.max_results,
                "debrid_sources":sources.iter().filter(|s|s.debrid.is_some()).count(),"peer_sources":sources.iter().filter(|s|s.peer.is_some()).count()});
        }
        state["state"]["comments"]=kinno_windows::integrations::comments::enabled(d.active()).into();
        state["trackers"]=kinno_windows::integrations::Provider::ALL.into_iter().map(|p|{
            let snap=t.snapshot(p);
            json!({"connected":t.connected(p),"library":t.effective_library()==Some(p),"progress":t.effective_progress()==Some(p),
                "reporting":kinno_windows::integrations::actions::reporting(d.active(),p),
                "automatic":kinno_windows::integrations::actions::automatic(d.active(),p),
                "additional":kinno_windows::integrations::actions::additional(d.active(),p),
                "requested_library":t.library==Some(p),"requested_progress":t.progress==Some(p),
                "hidden_lists":if p==kinno_windows::integrations::Provider::MdbList{kinno_windows::integrations::lists::options(d.active()).iter().filter(|r|!r.visible).count()}else{0},
                "lists":snap.map_or(0,|s|s.lists.len()),"titles":snap.map_or(0,|s|s.titles.len()),
                "positions":snap.map_or(0,|s|s.progress.len()),"pending":t.pending(p),"uncertain":t.uncertain(p)})
        }).collect::<Vec<_>>().into();
        state["state"]["shuffle"]=Key::Shuffle.on(d).into();
        state["state"]["shuffle_choice"]=self.choice.into();
        state["state"]["shuffled"]=d.active().shuffle.values().filter(|s|s.enabled).count().into();
        state["state"]["shuffle_all"]=d.active().shuffle.values().filter(|s|s.enabled&&s.include).count().into();
        if self.script.is_some(){state["desktop_smoke"]=true.into()}
        let tmp=self.dir.join("writing");
        let _=fs::remove_file(file);
        if fs::write(&tmp,state.to_string()).is_ok(){let _=fs::rename(tmp,self.dir.join(format!("{name}.json")));}
        if op=="capture"{
            self.requested=Some(name.into());
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
    }
}
impl Drop for Review{fn drop(&mut self){for job in self.jobs.drain(..){let _=job.join();}}}
pub fn seed(store:&mut Store,fixture:&Path)->Result<()>{
    if store.data()!=&Data::default(){return Ok(())}
    let good=fixture.join("Motion.mkv");
    if !good.is_file(){return Err("The review fixture is missing.".into())}
    let mut clip=Source::file(&good);
    clip.detail="720p    ·    English, Spanish    ·    Captions".into();
    clip.group="test".into();
    if let Ok(port)=fs::read_to_string(fixture.join("captions.port"))&&let Ok(port)=port.trim().parse::<u16>(){
        clip.remote=["early","late","drift","other-cut","near","partial"].into_iter().map(|name|
            kinno_windows::subtitles::Caption{lang:"fr".into(),name:name.into(),uri:format!("http://127.0.0.1:{port}/caption/{name}.srt")}).collect();
    }
    let mut backup=Source::file(&fixture.join("Motion.mp4"));
    backup.name="Local archive".into();backup.detail="720p    ·    H.264".into();
    let mut broken=Source::file(&fixture.join("missing.mkv"));
    broken.name="Missing copy".into();broken.detail="Unavailable file".into();
    let mut extra:Vec<Source>=Vec::new();
    if let Ok(port)=fs::read_to_string(fixture.join("service.port"))&&let Ok(port)=port.trim().parse::<u16>(){
        for route in ["healthy","stream.m3u8","slow","transient","permanent","stall","pending","subs-off","healthy-eof","unavailable"]{
            extra.push(Source{name:format!("Fixture {route}"),detail:"Isolated loopback".into(),uri:format!("http://127.0.0.1:{port}/{route}"),provider:"fixture".into(),subtitles:if fixture.join("eng.srt").is_file(){vec![fixture.join("eng.srt").to_string_lossy().into_owned()]}else{vec![]},headers:vec![("X-Kinno-Test".into(),"example".into())],..Default::default()})
        }
    }
    let mut list=Vec::new();
    let titles=["Signal at Midnight","After the final whistle","A Signal at the Edge of the Horizon","Side street","After hours","One second to play","The last weekend","Interpolations","Nocturne","Wild places","The home stretch","Chasing daylight","An empty theatre","End of the line","Northern road","The club","Off the air","Summer on the hill","Frame by frame","Changing light"];
    for (n,name) in titles.iter().enumerate(){
        let art=match n%5{0|3=>"fixture:studio",1=>"fixture:arena",2=>"fixture:field",_=>""};
        let series=n%3!=1;let network=kinno_windows::labels::NETWORKS[n%15].1;
        let genre=if n==0{"Documentary"}else{kinno_windows::labels::GENRES[n%10].1};
        let mut episodes=Vec::new();
        let use_imdb=fixture.join("imdb-ids").is_file();
        let id=if use_imdb{format!("tt{:07}",7000+n)}else{format!("test-{n}")};
        for (i,ep) in ["First light","Night shift","Transmission","The return"].iter().take(if series{4}else{1}).enumerate(){
            let mut sources=vec![clip.clone(),backup.clone(),broken.clone()];sources.extend(extra.clone());
            episodes.push(Episode{id:if use_imdb{if series{format!("{id}:1:{}",i+1)}else{id.clone()}}else{format!("test-{n}-{i}")},season:if series{1}else{0},number:if series{i as u32+1}else{0},title:if series{ep}else{name}.to_string(),art:if i==2{"fixture:arena"}else{art}.into(),sources,..Default::default()});
        }
        let mut t=Title{id,external_ids:if fixture.join("anilist-ids").is_file()&&n==0{vec!["anilist:99001".into()]}else{vec![]},kind:if series{"series"}else{"movie"}.into(),name:name.to_string(),
            description:if n==0{"At the end of a night shift, a camera operator follows a strange transmission across the city."}else{"A short collection of studies in motion, sound and light."}.into(),
            year:"2026".into(),poster:art.into(),art:art.into(),networks:vec![network.into()],genres:vec![genre.into()],episodes,provider:"fixture".into(),..Default::default()};
        if fixture.join("display-test").is_file(){
            t.rating="9.4".into();
            t.cast=vec!["River Jansen".into(),"Sam North".into()];
            t.trailer=good.to_string_lossy().into_owned();
            for (i,ep) in t.episodes.iter_mut().enumerate(){ep.rating=format!("7.{}",i+1)}
            t.home_art.landscape="fixture:arena".into();
            t.home_art.logo="fixture:field".into();
            if n==0 {t.poster=fixture.join("motion.png").to_string_lossy().into_owned();}
        }
        if n==0&&fixture.join("wide-season").is_file(){
            t.director=vec!["Avery Morgan".into()];
            t.studios=vec!["Field Unit".into(),"Northlight".into()];
            for i in 4..22{
                let mut ep=t.episodes[i%4].clone();
                ep.id=format!("wide-{i}");ep.number=i as u32+1;
                ep.title=format!("The night shift, part {}",i-3);
                t.episodes.push(ep);
            }
        }
        list.push(t);
    }
    store.edit(|d|{
        let p=d.active_mut();p.name="Alex".into();
        for (n,t) in list.iter().enumerate().take(4){
            let key=t.episode_key(&t.episodes[usize::from(n==0)]);
            p.progress.insert(key,Progress{position_ms:24000+n as u64*46000,duration_ms:240040,updated_ms:now()-n as u64*10000,..Default::default()});
            if n==0{
                p.saved.insert(t.key());
                if fixture.join("wide-season").is_file(){
                    let extra=p.discovery.extras.entry(t.key()).or_default();
                    extra.at=now();
                    extra.seasons.insert(1,"fixture:arena".into());
                }
            }
        }
        p.titles=list;
        d.add("Robin")?;
        if fixture.join("same-library").is_file(){
            d.profiles[1].titles=d.profiles[0].titles.clone();
        }
        Key::Remember.set(d,Some("true"))?;
        Key::Subtitles.set(d,Some("en"))?;
        Key::Audio.set(d,Some("en"))?;
        Ok(())
    })
}


// Only synthetic numeric metadata identities, counts and flags. No API
// addresses, user-supplied title text, private IDs or secret values.
fn metadata_summary(d:&kinno_windows::model::Data)->Value{
    use kinno_windows::tmdb;
    let profile=d.active();
    let public_id=|key:&str|{
        key.split_once(':').and_then(|(kind,id)|{
            if !matches!(kind,"movie"|"series"){return None}
            tmdb::tmdb_id(id).map(|id|format!("{kind}-{id}"))
        })
    };
    let mut rows=serde_json::Map::new();
    for (section,row) in &profile.discovery.rows{
        let ids=row.keys.iter().filter_map(|key|public_id(key)).collect::<Vec<_>>();
        rows.insert(section.clone(),json!({"ids":ids,"next":row.next,"partial":row.partial}));
    }
    let mut details=serde_json::Map::new();
    for (key,x) in &profile.discovery.extras{
        let Some(t)=profile.titles.iter().find(|t|&t.key()==key)else{continue};
        let id=public_id(key).unwrap_or_else(||"catalog".into());
        let changed=|f:fn(&kinno_windows::model::Title)->&String|x.original.as_ref().is_some_and(|orig|f(orig)!=f(t));
        let is_new=x.original.as_ref().is_some_and(|orig|orig.episodes.iter().zip(&t.episodes).any(|(a,b)|a.title!=b.title));
        details.insert(id,json!({"episodes":t.episodes.len(),"unavailable":t.episodes.iter().filter(|e|e.unavailable).count(),
            "seasons":x.seasons.len(),"related":x.similar.len(),"parts":x.parts.len(),"trailer":!t.trailer.is_empty(),
            "credits":t.cast.len(),"directors":t.director.len(),"networks":t.networks.len(),"studios":t.studios.len(),"title":changed(|t|&t.name),
            "runtime":changed(|t|&t.runtime),"art":changed(|t|&t.poster),"season":is_new,"partial":x.partial}));
    }
    json!({"active":tmdb::configured(d),"rows":rows,"details":details,"enhance":Key::Tmdb.on(d)})
}
