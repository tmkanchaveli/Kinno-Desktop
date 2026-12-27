//! Explicit choices live in the active profile. A fallback on a missing track,
//! recovery or autoplay is never itself a preference.
use crate::{model::{Title,Profile,Episode},mpv::{self,Track},storage::Properties,subtitles::Caption};
use std::collections::BTreeMap;
use sha2::{Sha256,Digest};
const AUDIO:&[&str]=&["audio_language","audio_name","audio_track_id"];
const SUB:&[&str]=&["subtitle_type","subtitle_language","subtitle_name","subtitle_track_id","subtitle_is_forced",
"addon_subtitle_id","addon_subtitle_url","addon_subtitle_item_id","addon_subtitle_addon_name","windows_caption_fingerprint"];
const SUB_MS:&str="subtitle_delay_ms";
const AUDIO_MS:&str="audio_delay_ms";

pub fn import(profile:&mut Profile,props:&Properties){
    let suffix=format!("_{}",profile.slot);
    for (key,value) in props{
        let Some((name,raw))=key.strip_suffix(&suffix).and_then(|s|s.split_once('|'))else{continue};
        let id=raw.trim();
        if id.is_empty()||value.trim().is_empty()||!(AUDIO.contains(&name)||SUB.contains(&name)||matches!(name,SUB_MS|AUDIO_MS)){continue}
        profile.overrides.entry(id.into()).or_default().insert(name.into(),value.clone());
    }
}
fn seconds(row:&Properties,field:&str)->Option<f64>{
    let ms=row.get(field)?.trim().parse::<i64>().ok()?;
    Some(ms.clamp(-60_000,60_000)as f64/1000.)
}
fn fingerprint(c:&Caption)->String{format!("{:x}",Sha256::digest(c.uri.as_bytes()))}
#[derive(Clone, Default)]
pub struct Book{
    title:String,video:String,item:String,
    selected:Properties,
    pub delay:f64,
    pub outputs:BTreeMap<String,f64>,
    edits:BTreeMap<String,Properties>,
}
fn output_id(id: &str) -> bool {
    id.starts_with("wasapi-") || id.starts_with("coreaudio-")
}
impl Book{
    pub fn open(p:&Profile,t:&Title,e:&Episode,remember:bool)->Self{
        if matches!(t.kind.as_str(),"tv"|"trailer"){return Self::default()}
        let title=t.id.trim().to_owned();
        let video=e.id.trim().to_owned();
        let selected=p.overrides.get(&title).cloned().unwrap_or_default();
        let delay=p.overrides.get(&video).and_then(|r|seconds(r,SUB_MS)).unwrap_or_default();
        let mut outputs=BTreeMap::new();
        if remember{
            for (id,row) in &p.overrides{
                if output_id(id)&&let Some(delay)=seconds(row,AUDIO_MS){outputs.insert(id.clone(),delay);}
            }
        }
        let item=if e.number>0{format!("{video}|{}|{}",e.season,e.number)}else{format!("{video}|-1|-1")};
        Self{title,video,item,selected,delay,outputs,edits:BTreeMap::new()}
    }
    pub fn enabled(&self)->bool{!self.title.is_empty()}
    fn get(&self,key:&str)->&str{self.selected.get(key).map_or("",String::as_str).trim()}
    pub fn saved(&self,audio:bool)->bool{
        (if audio{AUDIO}else{SUB}).iter().any(|key|!self.get(key).is_empty())
    }
    pub fn disabled(&self)->bool{self.get("subtitle_type")=="DISABLED"}
    pub fn provider(&self)->bool{self.get("subtitle_type")=="ADDON"}
    pub fn embedded(&self,audio:bool)->Option<Track>{
        if !self.saved(audio)||(!audio&&self.get("subtitle_type")!="INTERNAL"){return None}
        let (kind,lang,label,id)=if audio{("audio",AUDIO[0],AUDIO[1],AUDIO[2])}else{("sub",SUB[1],SUB[2],SUB[3])};
        // Some previous controller IDs have a type prefix. Never infer a
        // different language solely from a coincidental numeric match.
        let raw=self.get(id);
        let id=raw.rsplit([':', '-']).next().and_then(|n|n.parse::<i64>().ok()).unwrap_or(0);
        let language=self.get(lang).to_owned();
        let label=self.get(label).to_owned();
        if id<=0&&label.is_empty()&&language.is_empty(){return None}
        Some(Track{kind:kind.into(),id,language,label,external:false,forced:!audio&&self.get("subtitle_is_forced")=="true"})
    }
    /// Match only against fresh, approved results. Never issue a request to a
    /// URL remembered by an earlier client or a previous episode.
    pub fn match_provider<'a>(&self,items:&'a[Caption],complete:bool)->Option<&'a Caption>{
        if !self.provider(){return None}
        let exact=self.get("addon_subtitle_item_id")==self.item;
        let language=self.get("subtitle_language");
        let service=self.get("addon_subtitle_addon_name");
        let valid=|c:&&Caption|language.is_empty()||mpv::language(&c.lang)==mpv::language(language);
        if exact&&let Some(c)=items.iter().filter(valid).find(|c|c.uri==self.get("addon_subtitle_url")||
            (!self.get("windows_caption_fingerprint").is_empty()&&fingerprint(c)==self.get("windows_caption_fingerprint"))){return Some(c)}
        if !complete||service.is_empty()||language.is_empty(){return None}
        items.iter().filter(valid).find(|c|c.name.eq_ignore_ascii_case(service))
    }
    fn field(&mut self,key:&str,value:&str){
        if !self.enabled(){return}
        let value=value.trim();
        if value.is_empty(){self.selected.remove(key);}else{self.selected.insert(key.into(),value.into());}
        self.edits.entry(self.title.clone()).or_default().insert(key.into(),value.into());
    }
    pub fn clear(&mut self,audio:bool){for k in if audio{AUDIO}else{SUB}{self.field(k,"")}}
    pub fn pick(&mut self,audio:bool,track:Option<&Track>){
        if track.is_some_and(|t|t.external){return}
        self.clear(audio);
        if !audio{self.field("subtitle_type",if track.is_none(){"DISABLED"}else{"INTERNAL"})}
        let Some(t)=track else{return};
        let fields=if audio{AUDIO}else{&SUB[1..4]};
        self.field(fields[0],&t.language);
        self.field(fields[1],&t.label);
        self.field(fields[2],&t.id.to_string());
        if !audio{self.field("subtitle_is_forced",if t.forced{"true"}else{"false"})}
    }
    pub fn pick_provider(&mut self,track:&Caption){
        self.clear(false);
        self.field("subtitle_type","ADDON");
        self.field("subtitle_language",&track.lang);
        self.field("addon_subtitle_addon_name",&track.name);
        self.field("addon_subtitle_item_id",&self.item.clone());
        self.field("windows_caption_fingerprint",&fingerprint(track));
    }
    pub fn timing(&mut self,device:Option<&str>,value:f64){
        let (id,key)=if let Some(id)=device{
            if !output_id(id){return}
            self.outputs.insert(id.into(),value);
            (id,AUDIO_MS)
        }else{
            self.delay=value;
            (self.video.as_str(),SUB_MS)
        };
        if id.is_empty()||!value.is_finite(){return}
        let ms=(value.clamp(-60.,60.)*1000.).round()as i64;
        self.edits.entry(id.into()).or_default().insert(key.into(),if ms==0{String::new()}else{ms.to_string()});
    }
    pub fn pending(&self)->bool{!self.edits.is_empty()}
    pub fn apply(&self,p:&mut Profile){
        for(id,changes)in &self.edits{
            let record=p.overrides.entry(id.clone()).or_default();
            for(key,value)in changes{
                if value.is_empty(){record.remove(key);}else{record.insert(key.clone(),value.clone());}
            }
            if record.is_empty(){p.overrides.remove(id);}
        }
    }
    /// A choice made while the disk write ran still needs its own save.
    pub fn acknowledge(&mut self, saved: &Self) {
        self.edits.retain(|id, fields| {
            if let Some(written) = saved.edits.get(id) {
                fields.retain(|key, value| written.get(key) != Some(value));
            }
            !fields.is_empty()
        });
    }
    pub fn committed(&mut self){self.edits.clear()}
}


#[cfg(test)]
mod tests{
    use super::*;
    use crate::{model::Data,storage::Legacy};
    #[test]
    fn earlier_receipt_keeps_newer_language_and_reset() {
        let mut book = Book::default();
        let changes = book.edits.entry("episode".into()).or_default();
        changes.insert("language".into(),"fr".into());
        changes.insert("id".into(),"3".into());
        changes.insert("delay".into(),"100".into());
        let saved = book.clone();
        let changes = book.edits.get_mut("episode").unwrap();
        changes.insert("language".into(),"de".into());
        changes.insert("id".into(),String::new());
        book.acknowledge(&saved);
        let left = &book.edits["episode"];
        assert_eq!(left.len(),2);
        assert_eq!(left["language"],"de");
        assert_eq!(left["id"],"");
        let next = book.clone();
        book.acknowledge(&next);
        assert!(!book.pending());
    }

    #[test]fn imported_choices_survive_reordered_tracks_and_local_reset(){
        let mut l=Properties::new();
        for (field,v) in [("subtitle_type","INTERNAL"),("subtitle_language","spa"),("subtitle_track_id","sub:2"),("audio_language","eng"),("audio_name","Commentary"),("audio_track_id","4"),("future_key","test")]{
            l.insert(format!("{field}|xt|1_1"),v.into());
        }
        l.insert("subtitle_type|xt|1_2".into(),"DISABLED".into());
        l.insert("subtitle_delay_ms|xt|1_1".into(),"-91052".into());
        l.insert("audio_delay_ms|wasapi-demo_1".into(),"320".into());
        let mut d=Data::from_legacy(Legacy::from([("nuvio_player_track_preferences".into(),l)])).unwrap();
        let t=Title{id:"xt|1".into(),..Default::default()};
        let e=Episode{id:t.id.clone(),..Default::default()};
        let mut b=Book::open(d.active(),&t,&e,true);
        assert!(!b.pending()&&!b.disabled());assert_eq!(b.embedded(false).unwrap().id,2);
        assert_eq!(b.embedded(true).unwrap().label,"Commentary");
        assert_eq!(b.delay,-60.);assert_eq!(b.outputs["wasapi-demo"],0.32);
        b.pick(false,None);b.timing(None,0.23);b.timing(Some("wasapi-other"),-0.25);
        b.apply(d.active_mut());b.committed();
        let mut again=Book::open(d.active(),&t,&e,false);
        assert!(again.outputs.is_empty()&&again.disabled()&&again.embedded(false).is_none());
        assert_eq!(again.delay,0.23);
        again.clear(false);again.timing(None,0.);
        again.apply(d.active_mut());
        assert_eq!(d.active().overrides[&t.id].len(),3);
        assert!(d.legacy["nuvio_player_track_preferences"].contains_key("future_key|xt|1_1"));
        assert_eq!(Book::open(d.active(),&t,&e,true).outputs.len(),2);
        assert_eq!(Book::open(d.active(),&t,&Episode{id:"xt|2".into(),..Default::default()},true).delay,0.);
        assert!(Book::open(d.active(),&t,&e,true).saved(true));
        assert!(!Book::open(d.active(),&t,&e,true).saved(false));
    }
    #[test]fn never_replay_embedded_urls_from_earlier_items(){
        let mut d=Data::default();
        let t=Title{id:"season".into(),..Default::default()};
        let e=Episode{id:"v1".into(),season:1,number:1,..Default::default()};
        let first=Caption{name:"Studio".into(),uri:"https://example.invalid/foo.srt".into(),lang:"es".into()};
        let second=Caption{uri:"https://example.invalid/bar.srt".into(),..first.clone()};
        let now=[first.clone(),second.clone()];
        let mut b=Book::open(d.active(),&t,&e,true);
        b.pick_provider(&second);b.apply(d.active_mut());
        assert!(d.active().overrides["season"].values().all(|s|!s.contains("https:")));
        assert!(b.match_provider(&[],true).is_none());
        assert_eq!(b.match_provider(&now,false).unwrap().uri,second.uri);
        let next=Book::open(d.active(),&t,&Episode{id:"v2".into(),number:2,..e},true);
        assert!(next.match_provider(&now,false).is_none());
        assert_eq!(next.match_provider(&now,true).unwrap().uri,first.uri)
    }
}
