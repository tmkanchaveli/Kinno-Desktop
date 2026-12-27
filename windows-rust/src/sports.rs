//! Sports uses current guide evidence. A dedicated station is a candidate,
//! never proof of a particular event or a score.
use crate::{guide::{Snapshot,Show},storage::Result,tasks};
use std::{collections::{HashMap,HashSet,BTreeSet},sync::{LazyLock,atomic::AtomicBool}};
use serde::{Serialize,Deserialize};
mod catalog;
use catalog::*;
pub use catalog::{LEAGUES,TEAMS};
pub type Choice=(&'static str,&'static str,&'static [&'static str]);
#[derive(Default,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,rename_all="camelCase")]
pub struct Interests{
    pub completed:bool,pub sports:BTreeSet<String>,pub soccer_league_ids:BTreeSet<String>,pub soccer_team_ids:BTreeSet<String>
}
impl Interests{
    pub fn normalize(&mut self){
        let specified=!self.soccer_team_ids.is_empty()||!self.soccer_league_ids.is_empty();
        self.soccer_league_ids.retain(|v|LEAGUES.iter().any(|e|e.0==v));
        self.soccer_team_ids.retain(|v|TEAMS.iter().any(|e|e.0==v));
        self.sports.retain(|s|matches!(s.as_str(),"Soccer"|"F1"|"UFC"));
        self.completed&=!self.sports.is_empty()&&!(specified&&self.sports.contains("Soccer")&&self.soccer_team_ids.is_empty()&&self.soccer_league_ids.is_empty());
    }
    fn follows(&self,leagues:&[&str],teams:&[&str])->bool{
        self.sports.contains("Soccer")&&(self.soccer_league_ids.is_empty()&&self.soccer_team_ids.is_empty()||
            leagues.iter().any(|id|self.soccer_league_ids.contains(*id))||teams.iter().any(|id|self.soccer_team_ids.contains(*id)))
    }
}
#[cfg(target_os = "macos")]
fn decompose(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfkd().collect()
}
#[cfg(windows)]
fn decompose(s:&str)->String{
    use windows_sys::Win32::Globalization::{NormalizationKD,NormalizeString};
    if s.is_ascii(){return s.to_owned()}
    let raw=s.encode_utf16().collect::<Vec<_>>();
    let mut out=vec![0u16;raw.len()*3+8];
    for _ in 0..2{
        // SAFETY: stack-owned buffers are live, lengths count UTF-16 units.
        let n=unsafe{NormalizeString(NormalizationKD,raw.as_ptr(),raw.len() as i32,out.as_mut_ptr(),out.len() as i32)};
        if n>0{return String::from_utf16_lossy(&out[..n as usize])}
        if n>=0||n.unsigned_abs()>1_000_000{break}
        out.resize(n.unsigned_abs()as usize,0);
    }
    s.to_owned()
}
pub fn normalized(s:&str)->String{
    static MARKS:LazyLock<regex::Regex>=LazyLock::new(||regex::Regex::new(r"\p{M}+").unwrap());
    let text=decompose(s).to_lowercase();
    MARKS.replace_all(&text,"").split(|c:char|!c.is_alphanumeric()).filter(|v|!v.is_empty()).collect::<Vec<_>>().join(" ")
}
fn has(text:&str,term:&str)->bool{
    text.match_indices(term).any(|(idx,_)|(idx==0||text.as_bytes()[idx-1]==32)&&(idx+term.len()==text.len()||text.as_bytes()[idx+term.len()]==32))
}
fn any(text:&str,phrases:&[&str])->bool{phrases.iter().any(|v|has(text,v))}
type Index=HashMap<String,Vec<(&'static str,String)>>;
fn index(choices:&[Choice])->Index{
    let mut out=Index::new();
    for &(id,name,aliases)in choices{
        for alias in aliases.iter().copied().chain([name]){
            let phrase=normalized(alias);
            out.entry(phrase.split_whitespace().next().unwrap_or("").to_owned()).or_default().push((id,phrase))
        }
    }
    out
}
fn matched(text:&str,leagues:bool)->Vec<&'static str>{
    static CLUBS:LazyLock<Index>=LazyLock::new(||index(TEAMS));
    static COMPETITIONS:LazyLock<Index>=LazyLock::new(||index(LEAGUES));
    let map=if leagues{&*COMPETITIONS}else{&*CLUBS};
    let mut ids=Vec::new();
    for token in text.split_whitespace(){
        if let Some(entries)=map.get(token){
            for (id,alias)in entries{
                if !has(text,alias)||ids.contains(id){continue}
                if *id=="premier-league"&&any(text,&["scottish premier league","indian premier league"])||
                    *id=="champions-league"&&any(text,&["afc champions league","caf champions league","concacaf champions league"]){continue}
                ids.push(*id)
            }
        }
    }
    ids
}
fn sport(show:&Show,preferences:&Interests)->Option<&'static str>{
    let trim=|s:&str,n|normalized(&s.chars().take(n).collect::<String>());
    let title=trim(&show.title,512);let evidence=format!("{} {}",title,trim(&show.category,128));
    if title.is_empty()||any(&evidence,EXCLUDED_PROGRAMME_WORDS)||any(&evidence,OTHER_SPORTS){return None}
    let desc=trim(&show.description,2048);
    if ["documentary","a documentary","highlights","live highlights","replay","repeat","a look back","a review","a preview","latest news"].iter().any(|k|desc==*k||desc.strip_prefix(k).is_some_and(|s|s.starts_with(' '))){return None}
    let other=any(&evidence,OTHER_RACING);
    let f1=any(&evidence,F1_WORDS)&&!other;let ufc=any(&evidence,UFC_WORDS);
    if f1&&ufc{return None}
    if f1{return preferences.sports.contains("F1").then_some("Formula 1")}
    if ufc{return preferences.sports.contains("UFC").then_some("UFC")}
    if other||!preferences.sports.contains("Soccer"){return None}
    let fixture=(any(&title,&["v","vs","versus","at"])||show.title.contains('@'))&&matched(&title,false).len()>=2;
    if !fixture&&matched(&evidence,true).is_empty()&&!any(&evidence,SOCCER_WORDS){return None}
    let all=format!("{evidence} {desc}");
    preferences.follows(&matched(&all,true),&matched(&all,false)).then_some("Soccer")
}
fn candidate(name:&str,p:&Interests)->bool{
    let name=normalized(name);
    if any(&name,OTHER_SPORTS){return false}
    if p.sports.contains("F1")&&any(&name,F1_WORDS)&&!any(&name,OTHER_RACING)||p.sports.contains("UFC")&&any(&name,UFC_WORDS){return true}
    if !p.sports.contains("Soccer"){return false}
    let leagues=matched(&name,true);let teams=matched(&name,false);
    let dedicated=!leagues.is_empty()||any(&name,&["sky sports football","fox soccer"])||!teams.is_empty()&&any(&name,&["tv","v","vs","versus","at"]);
    dedicated&&p.follows(&leagues,&teams)
}
#[derive(Default)]
pub struct Matches{
    pub events:Vec<(usize,usize,&'static str)>,pub candidates:Vec<usize>,pub limited:bool
}
pub fn select(guide:&Snapshot,p:&Interests,now:i64,active:&AtomicBool)->Result<Matches>{
    let mut out=Matches::default();if !p.completed{return Ok(out)}
    let order=|(i,j,_):&(usize,usize,&'static str)|{
        let ch=&guide.channels[*i];let s=&guide.schedule(&ch.id)[*j];(s.start>now,s.start,&ch.name,&ch.id)
    };
    let mut unique=HashSet::new();
    for (i,c) in guide.channels.iter().enumerate(){
        if i%64==0{tasks::check(active)?}
        if !unique.insert(&c.id){continue}
        for (j,s) in guide.schedule(&c.id).iter().enumerate(){
            if j%64==0{tasks::check(active)?}
            if s.end<=now||s.start>now+172800||s.end<=s.start||s.end.saturating_sub(s.start)>43200{continue}
            if let Some(label)=sport(s,p){
                let e=(i,j,label);
                let n=out.events.partition_point(|v|order(v)<=order(&e));
                if n<120{out.events.insert(n,e)}
                if out.events.len()>120||n==120{out.limited=true;out.events.truncate(120)}
            }
        }
    }
    for (i,ch) in guide.channels.iter().enumerate(){
        if i%64==0{tasks::check(active)?}
        if out.events.iter().any(|e|e.0==i)||!candidate(&ch.name,p){continue}
        if out.candidates.len()>=24{out.limited=true;break}
        out.candidates.push(i)
    }
    Ok(out)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn live_fixtures_are_not_broadcaster_guesses(){
        assert_eq!(LEAGUES.len(),16);assert_eq!(TEAMS.len(),59);
        let mut p=Interests{sports:["Soccer".into(),"UFC".into(),"F1".into()].into(),completed:true,..Default::default()};
        let recognize=|s:&str,p:&Interests|sport(&Show{title:s.into(),..Default::default()},p);
        for title in ["NFL Football","F1 highlights","Formula 1 news","Formula E","UFC replay","Formula 1 versus UFC","United v City","Soccer documentary","Classic UFC","F1 Academy","AFC Champions League"]{assert_eq!(recognize(title,&p),None,"{title}")}
        for title in ["Liverpool v Arsenal","Real Madrid vs Barcelona","UEFA Champions League","FENERBAHÇE @ Galatasaray"]{assert_eq!(recognize(title,&p),Some("Soccer"),"{title}")}
        assert_eq!(recognize("Formula 1 Grand Prix",&p),Some("Formula 1"));
        assert!(candidate("UFC TV",&p));assert!(!candidate("Sports channel",&p));
        p.soccer_team_ids.insert("liverpool".into());
        assert!(recognize("Arsenal v Chelsea",&p).is_none());assert!(recognize("Liverpool v Arsenal",&p).is_some());
        p.soccer_team_ids=["old-team".into()].into();p.normalize();assert!(!p.completed)
    }
    #[test]fn bounded_events_and_candidate_only_without_listing(){
        let mut g=Snapshot::default();let mut p=Interests::default();p.sports.insert("F1".into());p.completed=true;
        for i in 0..180{
            let id=i.to_string();g.channels.push(crate::guide::Channel{name:format!("F1 TV {i}"),id:id.clone(),..Default::default()});
            g.shows.insert(id,vec![Show{start:1000+i,end:10000,title:"Formula One".into(),..Default::default()}]);
        }
        let out=select(&g,&p,1050,&AtomicBool::new(true)).unwrap();
        assert!(out.limited);assert_eq!(out.events.len(),120);assert_eq!(out.candidates.len(),24);
        assert_eq!(out.events[0].0,0);assert_eq!(out.events[119].0,119);
        assert!(out.candidates.iter().all(|i|*i>=120))
    }
}
