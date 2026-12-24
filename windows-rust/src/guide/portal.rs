//! Portal negotiation credentials never follow a media redirect or enter
//! the player's headers. Only an extracted media URL can reach libmpv.
use super::*;
use serde_json::Value;
use url::Url;
const MAG:&str="Mozilla/5.0 (QtEmbedded; U; Linux; MAG254; en) AppleWebKit/533.3 MAG200 stbapp ver: 4 rev: 2721 Mobile Safari/533.3";
const MODEL:&str="Model: MAG254; Link: Ethernet";
fn text(v:&Value,key:&str)->String{
    match &v[key]{Value::String(s)=>s.trim().to_owned(),Value::Number(n)=>n.to_string(),_=>String::new()}
}
fn first(v:&Value,keys:&[&str])->String{keys.iter().map(|k|text(v,k)).find(|s|!s.is_empty()).unwrap_or_default()}
fn list(v:&Value)->&[Value]{v.as_array().or_else(||v["data"].as_array()).map_or(&[],Vec::as_slice)}
fn xtream_url(feed:&Feed,file:&str)->Result<Url>{
    let mut url=net::endpoint(&feed.address)?;
    url.set_query(None);
    url.path_segments_mut().map_err(|_|INVALID)?.pop_if_empty().push(file);
    url.query_pairs_mut().append_pair("username",&feed.user).append_pair("password",&feed.password);
    Ok(url)
}
pub fn xtream(agent:&ureq::Agent,feed:&Feed,alive:&AtomicBool)->Result<(Vec<Channel>,Vec<String>)>{
    let call=|key:&str|->Result<Value>{
        tasks::check(alive)?;
        let mut url=xtream_url(feed,"player_api.php")?;
        if !key.is_empty(){url.query_pairs_mut().append_pair("action",key);}
        net::json(agent,&url)
    };
    let categories=call("get_live_categories")?;
    let map=list(&categories).iter().map(|cat|(first(cat,&["category_id","id"]),text(cat,"category_name"))).collect::<HashMap<_,_>>();
    let account=call("").unwrap_or_default();
    let allowed=list(&account["user_info"]["allowed_output_formats"]);
    let contains=|ext:&str|allowed.iter().any(|v|v.as_str().is_some_and(|s|s.eq_ignore_ascii_case(ext)));
    let ext=if contains("m3u8")&&!contains("ts"){"m3u8"}else{"ts"};
    let data=call("get_live_streams")?;
    let mut ids=BTreeSet::new();
    let mut channels=Vec::new();
    for item in list(&data){
        let name=text(item,"name");let id=first(item,&["stream_id","id"]);
        if name.is_empty()||id.is_empty()||!ids.insert(id.clone()){continue}
        if channels.len()>=50_000{return Err(INVALID.into())}
        let mut url=net::endpoint(&feed.address)?;url.set_query(None);
        url.path_segments_mut().map_err(|_|INVALID)?.pop_if_empty().extend(["live",&feed.user,&feed.password,&format!("{id}.{ext}")]);
        channels.push(Channel{name,id:format!("xtream:{id}"),station:text(item,"epg_channel_id"),owner:feed.id.clone(),
            url:url.into(),logo:first(item,&["stream_icon","logo"]),group:map.get(&text(item,"category_id")).cloned().unwrap_or_default(),
            headers:vec![("User-Agent".into(),VLC.into()),("Accept".into(),"*/*".into())],..Default::default()});
    }
    Ok((channels,vec![xtream_url(feed,"xmltv.php")?.into()]))
}
struct Stalker<'a>{agent:&'a ureq::Agent,feed:&'a Feed,token:String}
impl<'a> Stalker<'a>{
    fn new(agent:&'a ureq::Agent,feed:&'a Feed)->Self{Self{agent,feed,token:String::new()}}
    fn call(&self,action:&str,extra:&[(&str,&str)])->Result<(u16,Value)>{
        let f=self.feed;let handshake=action=="handshake";
        let mut url=net::endpoint(&f.address)?;
        let path=url.path().trim_end_matches('/');let root=path.trim_end_matches("/portal.php").trim_end_matches("/server/load.php").trim_end_matches("/c").to_owned();
        if !path.ends_with("portal.php")&&!path.ends_with("server/load.php"){url.set_path(&format!("{root}/portal.php"))}
        let mut referer=url.clone();referer.set_query(None);referer.set_path(&format!("{root}/c/"));
        {
            let mut q=url.query_pairs_mut();
            q.append_pair("type",if handshake{"stb"}else{"itv"}).append_pair("action",action).append_pair("JsHttpRequest","1-xml");
            if !handshake{q.append_pair("token",&self.token);}
            if !f.user.is_empty(){q.append_pair("login",&f.user);}
            if !f.password.is_empty(){q.append_pair("password",&f.password);}
            q.extend_pairs(extra.iter().copied());
        }
        for _ in 0..=10{
            let mut req=self.agent.get(url.as_str()).header("User-Agent",MAG).header("X-User-Agent",MODEL)
                .header("Accept","application/json").header("Referer",referer.as_str())
                .header("Cookie",format!("mac={}; stb_lang=en; timezone=Europe%2FIstanbul",f.device));
            if !handshake{req=req.header("Authorization",format!("Bearer {}",self.token))}
            let mut response=req.call().map_err(net::failure)?;
            let status=response.status().as_u16();
            if matches!(status,301|302|303|307|308){
                let next=response.headers().get("location").and_then(|s|s.to_str().ok()).and_then(|v|url.join(v).ok()).ok_or(INVALID)?;
                if next.origin()!=url.origin(){return Err("The portal moved to a different server. Verify its address.".into())}
                url=net::endpoint(next.as_str())?;continue
            }
            if matches!(status,401|403){return Ok((status,Value::Null))}
            net::status(status)?;
            let mut value:Value=response.body_mut().with_config().limit(32*1024*1024).read_json().map_err(|_|INVALID)?;
            return Ok((status,if value.get("js").is_some(){value["js"].take()}else{value}))
        }
        Err(INVALID.into())
    }
    fn request(&mut self,action:&str,extra:&[(&str,&str)])->Result<Value>{
        for i in 0..2{
            if self.token.is_empty(){
                let (code,handshake)=self.call("handshake",&[])?;net::status(code)?;
                self.token=text(&handshake,"token");
                if self.token.is_empty(){return Err("The portal did not return an access token.".into())}
            }
            let (code,result)=self.call(action,extra)?;
            if i==0&&matches!(code,401|403){self.token.clear();continue}
            net::status(code)?;return Ok(result)
        }
        Err(INVALID.into())
    }
}

fn address(cmd:&str)->Option<String>{
    let segment=cmd.trim().trim_start_matches("ffmpeg ").trim_start_matches("auto ").split_whitespace().next()?;
    net::endpoint(segment).ok().map(Into::into)
}
pub fn stalker(agent:&ureq::Agent,f:&Feed,alive:&AtomicBool)->Result<(Vec<Channel>,Vec<String>)>{
    let mut session=Stalker::new(agent,f);
    let genres=session.request("get_genres",&[])?;
    let groups=list(&genres).iter().map(|g|(first(g,&["id","alias"]),first(g,&["title","name","id"]))).collect::<HashMap<_,_>>();
    let mut channels=Vec::new();let mut ids=HashSet::new();
    for page in 1..=200{
        tasks::check(alive)?;
        let data=session.request("get_ordered_list",&[("p",&page.to_string())])?;
        let before=channels.len();
        for (i,entry) in list(&data).iter().enumerate(){
            let command=first(entry,&["cmd","mc_cmd","url"]);let name=first(entry,&["name","title"]);
            if command.is_empty()||name.is_empty(){continue}
            let id=text(entry,"id");let id=if id.is_empty(){format!("stalker:{page}:{i}")}else{format!("stalker:{id}")};
            if !ids.insert(id.clone()){continue}
            channels.push(Channel{id,name,station:text(entry,"xmltv_id"),group:groups.get(&first(entry,&["tv_genre_id","genre_id"])).cloned().unwrap_or_default(),
                owner:f.id.clone(),url:address(&command).unwrap_or_default(),command,logo:first(entry,&["logo","logo_url"]),..Default::default()});
            if channels.len()>50_000{return Err(INVALID.into())}
        }
        if before==channels.len()||text(&data,"total_items").parse::<usize>().is_ok_and(|n|channels.len()>=n){break}
        if page==200{return Err("The portal returned too many channel pages.".into())}
    }
    Ok((channels,Vec::new()))
}
pub fn programmes(agent:&ureq::Agent,f:&Feed,now:i64,alive:&AtomicBool)->Result<BTreeMap<String,Vec<Show>>>{
    let raw=Stalker::new(agent,f).request("get_epg_info",&[("period","48")])?;
    let mut out=BTreeMap::new();
    for (id,value) in raw["data"].as_object().ok_or(INVALID)?{
        tasks::check(alive)?;
        let mut entries=vec![];
        for p in list(value){
            let Ok(start)=text(p,"start_timestamp").parse::<i64>()else{continue};
            let Ok(end)=text(p,"stop_timestamp").parse::<i64>()else{continue};
            if end<=start||start>now+172800||end<now-10800||start<0||end>now+604800{continue}
            let title=text(p,"name");if title.is_empty(){continue}
            entries.push(Show{start,end,title,description:text(p,"descr"),category:text(p,"category"),..Default::default()})
        }
        entries.sort_by_key(|p|p.start);
        if !entries.is_empty(){out.insert(format!("stalker:{id}"),entries);}
    }
    Ok(out)
}
pub fn resolve(agent:&ureq::Agent,feed:&Feed,ch:&Channel)->Result<Channel>{
    if ch.owner!=feed.id||!feed.enabled||feed.kind!=Kind::Stalker{return Err(INVALID.into())}
    let data=Stalker::new(agent,feed).request("create_link",&[("cmd",&ch.command)])?;
    let cmd=first(&data,&["cmd","url","stream_url"]);
    let mut prepared=ch.clone();prepared.url=address(if cmd.is_empty(){&ch.command}else{&cmd}).ok_or("The portal returned an unsupported link.")?;
    prepared.headers=vec![("User-Agent".into(),MAG.into()),("X-User-Agent".into(),MODEL.into()),("Accept".into(),"*/*".into())];
    Ok(prepared)
}
