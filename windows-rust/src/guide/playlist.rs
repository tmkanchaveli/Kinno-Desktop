use super::*;
use std::sync::LazyLock;
fn locator(url:&str)->String{
    let url=url.split('#').next().unwrap_or(url);
    let Some((base,query))=url.split_once('?')else{return url.into()};
    let mut args=query.split('&').filter(|kv|{
        let key=kv.split('=').next().unwrap_or("").to_lowercase();
        !matches!(key.as_str(),""|"token"|"sig"|"signature"|"exp"|"expires"|"hdnea"|"hdnts"|"policy"|"key-pair-id")&&
            !key.starts_with("x-amz-")&&!key.starts_with("x-goog-")
    }).collect::<Vec<_>>();
    args.sort();
    if args.is_empty(){base.into()}else{format!("{base}?{}",args.join("&"))}
}
fn identify(channels:&mut [Channel]){
    let mut keys=channels.iter().map(|ch|[&ch.owner,&ch.station,&ch.name,&ch.group].map(|s|s.trim()).join("\0")).collect::<Vec<_>>();
    for pass in 0..2{
        let mut counts=HashMap::<String,usize>::new();
        for key in &keys{*counts.entry(key.clone()).or_default()+=1}
        for (key,ch) in keys.iter_mut().zip(channels.iter()){
            if counts[key]>1{key.push('\0');if pass==0{key.push_str(&locator(&ch.url))}else{key.push_str(&ch.url)}}
        }
    }
    for (ch,key) in channels.iter_mut().zip(keys){ch.id=format!("m3u:{:x}",Sha256::digest(key.as_bytes()))}
}
fn attributes(s:&str)->HashMap<String,&str>{
    static PAIR:LazyLock<regex::Regex>=LazyLock::new(||regex::Regex::new(r#"([a-zA-Z0-9_-]+)\s*=\s*"([^"]*)""#).unwrap());
    PAIR.captures_iter(s).take(80).map(|cap|(cap[1].to_ascii_lowercase(),cap.get(2).unwrap().as_str().trim())).collect()
}
fn header(ch:&mut Channel,key:&str,value:&str){
    if key.chars().any(char::is_control)||value.chars().any(char::is_control){return}
    let value=value.trim().trim_matches('"');
    if value.is_empty()||value.len()>8192||value.chars().any(char::is_control){return}
    let key=match key.trim().to_ascii_lowercase().as_str(){
        "user-agent"|"useragent"|"http-user-agent"=>"User-Agent",
        "referrer"|"referer"|"http-referrer"|"http-referer"=>"Referer",
        "cookie"|"http-cookie"=>"Cookie","origin"|"http-origin"=>"Origin",
        "host"|"connection"|"range"|"content-length"|"upgrade"|"transfer-encoding"|"proxy-authorization"|""=>return,
        _=>key.trim()
    };
    if key.len()>128||!key.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'){return}
    ch.headers.retain(|(k,_)|!k.eq_ignore_ascii_case(key));
    if ch.headers.len()<32{ch.headers.push((key.to_owned(),value.to_owned()))}
}
fn query(ch:&mut Channel,s:&str){
    for(k,v)in url::form_urlencoded::parse(s.replace('+',"%2B").as_bytes()).take(40){header(ch,&k,&v)}
}
pub fn parse(feed:&Feed,raw:&str,cancel:&AtomicBool)->Result<(Vec<Channel>,Vec<String>)>{
    let mut channels=vec![];let mut detected=vec![];let mut seen=HashSet::new();
    let mut ch=Channel::default();let mut playlist=false;
    let base=net::endpoint(&feed.address).ok();
    if raw.len()>32*1024*1024{return Err(INVALID.into())}
    for (index,line) in raw.trim_start_matches('\u{feff}').lines().map(str::trim).enumerate(){
        if index%256==0{tasks::check(cancel)?}
        if line.is_empty(){continue}
        if line.len()>65_536{return Err(INVALID.into())}
        if line.starts_with('#'){
            let (key,value)=line.split_once([':', ' ']).unwrap_or((line,""));
            match key.to_ascii_uppercase().as_str(){
                "#EXTM3U"=>{
                    playlist=true;
                    let header=attributes(value);
                    for key in ["url-tvg","x-tvg-url","tvg-url"]{
                        if let Some(urls)=header.get(key){
                            for url in urls.split(',').map(str::trim){
                                if net::endpoint(url).is_ok()&&detected.len()<32&&!detected.iter().any(|u|u==url){detected.push(url.into())}
                            }
                        }
                    }
                }
                "#EXTINF"=>{
                    playlist=true;
                    if !ch.name.is_empty(){ch=Channel::default()}
                    let mut quotes=false;
                    let (fields,title)=value.char_indices().find(|(_,v)|{if *v=='"'{quotes=!quotes}*v==','&&!quotes}).map_or((value,""),|(i,_)|(&value[..i],&value[i+1..]));
                    let attr=attributes(fields);
                    let read=|k:&str|attr.get(k).copied().unwrap_or_default();
                    ch.name=if title.trim().is_empty(){read("tvg-name")}else{title.trim()}.chars().take(512).collect();
                    ch.station=read("tvg-id").chars().take(2048).collect();ch.group=read("group-title").chars().take(256).collect();
                    ch.logo=net::endpoint(read("tvg-logo")).map_or(String::new(),Into::into);
                    for k in ["user-agent","http-user-agent","referer","referrer","http-referer","http-referrer"]{header(&mut ch,k,read(k))}
                }
                "#EXTGRP"=>ch.group=value.trim().chars().take(256).collect(),
                "#EXTVLCOPT"=>if let Some((k,v))=value.split_once('=')&&matches!(k.to_ascii_lowercase().as_str(),"http-user-agent"|"http-referrer"|"http-referer"|"http-cookie"|"http-origin"){header(&mut ch,k,v)},
                "#EXTHTTP"=>if let Ok(map)=serde_json::from_str::<BTreeMap<String,String>>(value){for(k,v) in map{header(&mut ch,&k,&v)}},
                "#KODIPROP"=>if let Some((k,v))=value.split_once('=')&&matches!(k.to_ascii_lowercase().as_str(),"inputstream.adaptive.stream_headers"|"inputstream.adaptive.common_headers"|"inputstream.adaptive.manifest_headers"){query(&mut ch,v)},
                "#EXT-X-TARGETDURATION"|"#EXT-X-STREAM-INF"=>return Err("This is a playback stream. Add a list of channels instead.".into()),
                _=>{}
            }
            continue
        }
        let mut channel=std::mem::take(&mut ch);
        let (location,params)=line.split_once('|').unwrap_or((line,""));query(&mut channel,params);
        let location=location.trim();
        let url=if net::endpoint(location).is_ok(){location.to_string()}else if playlist&&!location.starts_with(['<','{','['])&&let Some(base)=&base&&let Ok(child)=base.join(location)&&
            base.origin()==child.origin()&&net::endpoint(child.as_str()).is_ok(){child.to_string()}else{continue};
        if !seen.insert(url.clone()){continue}
        if channel.name.is_empty(){channel.name=format!("Channel {}",channels.len()+1)}
        if !channel.headers.iter().any(|(k,_)|k=="User-Agent"){header(&mut channel,"User-Agent",VLC)}
        channel.url=url;channel.owner=feed.id.clone();channels.push(channel);
        if channels.len()>50_000{return Err(INVALID.into())}
    }
    if channels.is_empty(){return Err(INVALID.into())}
    identify(&mut channels);
    Ok((channels,detected))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn parse_now(raw:&str)->Vec<Channel>{
        parse(&Feed{id:"playlist:1".into(),..Default::default()},raw,&AtomicBool::new(true)).unwrap().0
    }
    #[test]fn reject_non_playlists(){
        let f=Feed{address:"https://example.org/list".into(),..Default::default()};
        for input in ["Access denied","<html>Unauthorized</html>","{\"error\":400}","#EXTM3U\n#EXT-X-TARGETDURATION:6\nchunk1.ts"]{
            assert!(parse(&f,input,&AtomicBool::new(true)).is_err())
        }
    }
    #[test]fn signed_variants(){
        let raw="#EXTINF:-1 tvg-id=\"A\",One\nhttps://example.org/?quality=hd&token=old\n#EXTINF:-1 tvg-id=\"A\",One\nhttps://example.org/?quality=sd&token=old";
        let a=parse_now(raw);let b=parse_now(&raw.replace("old","new"));
        assert_ne!(a[0].id,a[1].id);assert_eq!(a[0].id,b[0].id);assert_eq!(a[1].id,b[1].id);
        assert!(!a[0].id.contains("old"))
    }
    #[test]fn header_precedence_and_escaping(){
        let ch=parse_now("#EXTM3U\n#EXTINF:-1 tvg-id=\"x\" group-title=\"Art, show\" user-agent=\"a\",TV 1\n#EXTVLCOPT:http-user-agent=b\n#EXTHTTP:{\"Referer\":\"url\"}\n#KODIPROP:inputstream.adaptive.stream_headers=Origin=home\nhttps://example.org/v|user-agent=c&Host=bad&cookie=key%3DA+B&test=%0AX\nhttps://example.org/v\nhttps://example.org/2");
        assert_eq!(ch.len(),2);assert_eq!(ch[0].group,"Art, show");
        assert_eq!(ch[0].headers.len(),4);assert!(ch[0].headers.contains(&("User-Agent".into(),"c".into())));
        assert!(ch[0].headers.contains(&("Cookie".into(),"key=A+B".into())));assert_eq!(ch[1].headers.len(),1);
    }
}
