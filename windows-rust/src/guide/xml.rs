//! Bounded, forward-only XMLTV reader. No DTD loading or entity expansion.
use super::*;
use quick_xml::{events::{BytesStart,Event},Reader};
use std::io::{self,Read,BufRead,BufReader};
const BAD:&str="This guide is incomplete, over the size limit or in an unsupported format.";
const LIMIT:u64=160*1024*1024;
fn timestamp(s:&str)->Option<i64>{
    let s=s.trim();let n=s.bytes().take_while(u8::is_ascii_digit).count();
    if n!=12&&n!=14{return None}
    let date=time::Date::from_calendar_date(s[0..4].parse().ok()?,time::Month::try_from(s[4..6].parse::<u8>().ok()?).ok()?,s[6..8].parse().ok()?).ok()?;
    let time=date.with_hms(s[8..10].parse().ok()?,s[10..12].parse().ok()?,if n==14{s[12..14].parse::<u8>().ok()?.min(59)}else{0}).ok()?;
    let rest=s[n..].trim();let mut offset=0i64;
    if rest.starts_with(['+','-']){
        let d=rest[1..].replace(':',"");
        if d.len()!=4||!d.bytes().all(|c|c.is_ascii_digit()){return None}
        let h:i64=d[..2].parse().ok()?;let m:i64=d[2..].parse().ok()?;
        if h>=24||m>=60{return None}
        offset=(h*3600+m*60)*if rest.starts_with('-'){-1}else{1};
    }
    Some(time.assume_utc().unix_timestamp()-offset)
}
fn alias(s:&str)->String{
    let mut depth=0u32;let mut value=String::new();
    for c in s.to_lowercase().chars(){
        match c{'('| '['|'{' =>depth+=1,')'|']'|'}'=>depth=depth.saturating_sub(1),_ if depth==0=>value.push(c),_=>{}}
    }
    let mut key=value.trim();
    if let Some((a,b))=key.split_once([':', '|'])&&(1..=5).contains(&a.chars().count())&&!b.is_empty(){key=b}
    let parts=key.split(|c:char|!c.is_alphanumeric());
    let name=parts.clone().filter(|s|!matches!(*s,"hd"|"fhd"|"sd"|"uhd"|"hq"|"lq"|"4k"|"8k"|"hevc"|"h264"|"h265"|"2160p"|"1080p"|"1080i"|"720p"|"576p"|"480p"|"50fps"|"60fps"|"backup"|"raw")).collect::<String>();
    if name.is_empty(){parts.collect()}else{name}
}
fn keys(id:&str)->[String;2]{
    let short=id.rsplit_once('.').filter(|(_,suffix)|suffix.len()==2&&suffix.bytes().all(|c|c.is_ascii_alphabetic())).map_or("",|(root,_)|root);
    [alias(short),alias(id)]
}
#[derive(Default)]
pub struct Listing{shows:HashMap<String,Vec<Show>>,names:HashMap<String,Option<String>>,ids:HashMap<String,Option<String>>}
fn register(map:&mut HashMap<String,Option<String>>,key:String,id:&str){
    if key.is_empty(){return}
    map.entry(key).and_modify(|v|{if v.as_deref()!=Some(id){*v=None}}).or_insert_with(||Some(id.to_string()));
}
impl Listing{
    pub fn matching(&self,ch:&Channel)->Option<&[Show]>{
        let key=ch.station.trim().to_lowercase();
        if let Some(shows)=self.shows.get(&key)&&!shows.is_empty(){return Some(shows)}
        for k in keys(&key).into_iter().chain([alias(&ch.name)]){
            if let Some(Some(id))=self.names.get(&k).or_else(||self.ids.get(&k))&&let Some(list)=self.shows.get(id)&&!list.is_empty(){return Some(list)}
        }
        None
    }
}
fn attr(e:&BytesStart<'_>,key:&[u8])->Result<String>{
    let Some(a)=e.try_get_attribute(key).map_err(|_|BAD)?else{return Ok(String::new())};
    let v=a.decode_and_unescape_value(e.decoder()).map_err(|_|BAD)?;
    if v.len()>8192{return Err(BAD.into())}
    Ok(v.trim().to_owned())
}
struct Limit<R>{inner:R,remaining:u64}
impl<R:Read> Read for Limit<R>{
    fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
        let max=((self.remaining+1)as usize).min(buf.len());
        let n=self.inner.read(&mut buf[..max])?;
        self.remaining=self.remaining.checked_sub(n as u64).ok_or_else(||io::Error::other(BAD))?;
        Ok(n)
    }
}
/// Keep only channels that can match the selected feed and a sliding -3/+48h window.
pub fn decode(reader:impl Read,channels:&[&Channel],now:i64,active:&AtomicBool)->Result<Listing>{
    let mut buf=BufReader::new(Limit{inner:reader,remaining:LIMIT});
    let gzip=buf.fill_buf().map_err(|_|BAD)?.starts_with(&[0x1f,0x8b]);
    let decoded:Box<dyn Read+'_>=if gzip{Box::new(flate2::read::MultiGzDecoder::new(buf))}else{Box::new(buf)};
    let mut xml=Reader::from_reader(BufReader::new(Limit{inner:decoded,remaining:LIMIT}));
    xml.config_mut().expand_empty_elements=true;
    let mut station_ids=HashSet::new();let mut wanted=HashSet::new();
    for ch in channels{
        if !ch.station.is_empty(){station_ids.insert(ch.station.trim().to_lowercase());wanted.extend(keys(&ch.station))}
        wanted.insert(alias(&ch.name));
    }
    wanted.remove("");
    let mut out=Listing::default();
    let mut stack=Vec::<Vec<u8>>::new();
    let mut raw=Vec::new();let mut channel=String::new();let mut station=String::new();
    let mut show=None::<Show>;let mut text=String::new();let mut displaying=false;
    let mut found=false;let mut programs=false;let mut count=0;let mut retained=0;let mut bytes=0;
    loop{
        tasks::check(active)?;
        raw.clear();
        match xml.read_event_into(&mut raw).map_err(|_|BAD)?{
            Event::Start(e)=>{
                if stack.len()>=32||e.len()>1024*1024{return Err(BAD.into())}
                let tag=e.local_name();let name=tag.as_ref();
                match (stack.len(),name){
                    (0,b"tv") if !found=>found=true,
                    (0,_)=>return Err(BAD.into()),
                    (1,b"channel")=>{
                        count+=1;if count>50_000||programs{return Err(BAD.into())}
                        channel=attr(&e,b"id")?.to_lowercase();
                        for k in keys(&channel){if wanted.contains(&k){station_ids.insert(channel.clone());register(&mut out.ids,k,&channel)}}
                    }
                    (1,b"programme")=>{
                        programs=true;station=attr(&e,b"channel")?.to_lowercase();show=None;
                        if station_ids.contains(&station)&&let Some(start)=timestamp(&attr(&e,b"start")?)&&start<=now+172800{
                            let end=timestamp(&attr(&e,b"stop")?).unwrap_or(0);
                            if end==0||end>=now-10800{show=Some(Show{start,end,..Default::default()})}
                        }
                    }
                    (2,b"icon")=>if let Some(programme)=show.as_mut(){
                        let src=attr(&e,b"src")?;
                        if net::endpoint(&src).is_ok(){programme.art=src}
                    }
                    (2,b"display-name"|b"title"|b"desc"|b"category")=>{
                        displaying=show.is_some()||!channel.is_empty();text.clear()
                    }
                    _=>{}
                }
                stack.push(name.into())
            }
            Event::Text(e) if displaying=>text.push_str(&e.decode().map_err(|_|BAD)?),
            Event::CData(e) if displaying=>text.push_str(&e.decode().map_err(|_|BAD)?),
            Event::GeneralRef(e)=>{
                let c=match e.as_ref(){
                    b"lt"=>'<',b"gt"=>'>',b"amp"=>'&',b"quot"=>'"',b"apos"=>'\'',_=>e.resolve_char_ref().map_err(|_|BAD)?.ok_or(BAD)?
                };
                if displaying{text.push(c)}
            }
            Event::DocType(d) if d.contains(&b'[')=>return Err(BAD.into()),
            Event::End(_)=>{
                let tag=stack.pop().ok_or(BAD)?;
                match (stack.len(),tag.as_slice()){
                    (2,b"display-name") if !channel.is_empty()=>{
                        let k=alias(&text);
                        if wanted.contains(&k){register(&mut out.names,k,&channel);station_ids.insert(channel.clone());}
                    }
                    (2,field) if displaying=>if let Some(show)=&mut show{
                        let v=text.trim();
                        match field{
                            b"title" if show.title.is_empty()=>show.title=v.to_owned(),
                            b"desc" if show.description.is_empty()=>show.description=v.to_owned(),
                            b"category" if show.category.is_empty()=>show.category=v.to_owned(),
                            _=>{}
                        }
                    }
                    (1,b"channel")=>channel.clear(),
                    (1,b"programme")=>if let Some(programme)=show.take()&&!programme.title.is_empty(){
                        retained+=1;
                        bytes+=programme.title.len()+programme.description.len()+programme.category.len()+programme.art.len();
                        if retained>100_000||bytes>16*1024*1024{return Err(BAD.into())}
                        out.shows.entry(station.clone()).or_default().push(programme)
                    }
                    _=>{}
                }
                if stack.len()==2{displaying=false}
            }
            Event::Eof=>break,
            _=>{}
        }
        if text.len()>65536{return Err(BAD.into())}
    }
    if !found||!stack.is_empty(){return Err(BAD.into())}
    for list in out.shows.values_mut(){
        list.sort_by_key(|s|s.start);list.dedup_by_key(|s|s.start);
        for i in 0..list.len(){
            if list[i].end<=list[i].start{list[i].end=list.get(i+1).map_or(list[i].start+3600,|s|s.start)}
        }
        list.retain(|s|s.end>=now-10800)
    }
    Ok(out)
}

#[cfg(test)]
mod tests{
    use super::*;
    const RAW:&str=r#"<?xml version="1.0"?><!DOCTYPE tv SYSTEM "xmltv.dtd"><tv><channel id="one.ge"><display-name>Camera HD</display-name></channel>
    <programme channel="one.ge" start="202603281100 +0400"><title>Sun &amp; Rain &#x2600;</title><desc><![CDATA[a > b]]></desc></programme>
    <programme channel="one.ge" start="202603280800 +00:00" stop="202603280900 +0000"><title>Morning</title></programme>
    <programme channel="one.ge" start="broken"><title>Skip</title></programme><programme channel="other" start="20260328083000"><title>Other</title></programme></tv>"#;
    #[test]fn timezone_boundaries_gzip_and_alias(){
        use std::io::Write;
        let ch=Channel{name:"GE | Camera (EN) 4K".into(),..Default::default()};
        let now=timestamp("20260328080000").unwrap();
        let mut encoder=flate2::write::GzEncoder::new(Vec::new(),flate2::Compression::fast());encoder.write_all(RAW.as_bytes()).unwrap();
        let compressed=encoder.finish().unwrap();
        for input in [RAW.as_bytes(),compressed.as_slice()]{
            let guide=decode(input,&[&ch],now,&AtomicBool::new(true)).unwrap();
            let list=guide.matching(&ch).unwrap();assert_eq!(list.len(),2);
            assert_eq!(list[0].title,"Sun & Rain ☀");assert_eq!(list[0].description,"a > b");
            assert_eq!(list[0].start,now-3600);assert_eq!(list[0].end,now);
            assert!(!list[0].airing(now));assert!(list[1].airing(now));assert!(!list[1].airing(now+3600));
        }
        assert!(timestamp("202602301500").is_none());assert!(timestamp("202603011200 +2960").is_none());
        assert_eq!(timestamp("20260328030000 -0500"),Some(now));
        assert!(!clock(now).is_empty())
    }
    #[test]fn ambiguous_or_incomplete_data(){
        let ch=Channel{name:"Camera".into(),..Default::default()};
        let xml=RAW.replace("<tv>","<tv><channel id=\"two\"><display-name>Camera</display-name></channel>");
        let now=timestamp("20260328080000").unwrap();
        let xml=decode(xml.as_bytes(),&[&ch],now,&AtomicBool::new(true)).unwrap();
        assert!(xml.matching(&ch).is_none());
        for raw in ["<tv>","<html></html>","<tv/><tv/>","<!DOCTYPE tv [<!ENTITY x 'x'>]><tv/>","<tv>&foo;</tv>"]{
            assert!(decode(raw.as_bytes(),&[&ch],now,&AtomicBool::new(true)).is_err(),"{raw}")
        }
        assert!(decode(RAW.as_bytes(),&[&ch],now,&AtomicBool::new(false)).is_err())
    }
}
