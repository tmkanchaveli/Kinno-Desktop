//! Per-show shuffle settings persist. Preview history belongs only to the
//! current profile, UI surface and visit. Video IDs survive metadata refresh.
use crate::{model::*,prefs::Key,storage::Result};
use ring::rand::{SecureRandom,SystemRandom};
use serde::{Serialize,Deserialize};
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet,VecDeque};

#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Settings{
    pub enabled:bool,
    #[serde(rename="includeWatched")]pub include:bool,
    #[serde(flatten)]extra:BTreeMap<String,Value>,
}

pub fn migrate(p:&mut Profile,mut v:Value)->Result<()>{
    let invalid="Check episode shuffle settings in the copied profile.";
    let top=v.as_object_mut().ok_or(invalid)?;
    if let Some(enabled)=top.remove("available"){
        p.settings.insert(Key::Shuffle.spec().id.into(),enabled.as_bool().ok_or(invalid)?.to_string());
    }
    if let Some(shows)=top.remove("shows"){p.shuffle=serde_json::from_value(shows).map_err(|_|invalid)?}
    Ok(())
}
pub fn update(d:&mut Data,key:&str,include:Option<bool>)->Result<()>{
    if !Key::Shuffle.on(d)||d.active().needs_pin(){return Err("Turn on episode shuffle in Settings first.".into())}
    let p=d.active_mut();
    let title=p.titles.iter().find(|t|t.key()==key&&eligible(t)&&!t.id.is_empty()).ok_or("This series isn’t available.")?;
    let saved=p.shuffle.entry(title.id.clone()).or_default();
    saved.enabled=include.is_some();
    if let Some(value)=include{saved.include=value}
    Ok(())
}
pub fn eligible(t:&Title)->bool{matches!(t.kind.as_str(),"series"|"show"|"tvshow"|"tv")}
/// Provider refreshes can append episodes out of order. Follow the season and
/// episode numbers for regular shows and retain listing order for unnumbered media.
fn adjacent(t:&Title,current:usize,forward:bool)->Option<usize>{
    let playing=t.episodes.get(current)?;
    let numbered=matches!(t.kind.as_str(),"series"|"show"|"tvshow")&&playing.season>0&&playing.number>0;
    let position=|i:usize,e:&Episode|if numbered{(e.season,e.number)}else{(0,i as u32)};
    let here=position(current,playing);
    let choices=t.episodes.iter().enumerate().filter(|(_,e)|{
        !e.unavailable&&!e.id.trim().is_empty()&&e.id!=playing.id&&(!numbered||e.season>0&&e.number>0)
    }).map(|(i,e)|(position(i,e),i));
    if forward{
        choices.filter(|(at,_)|*at>here).min_by_key(|(at,_)|*at)
    }else{
        choices.filter(|(at,_)|*at<here).max_by_key(|(at,_)|*at)
    }.map(|(_,i)|i)
}
pub fn previous(t:&Title,current:usize)->Option<usize>{adjacent(t,current,false)}
pub fn mode(d:&Data,t:&Title)->Option<bool>{
    if !eligible(t)||!Key::Shuffle.on(d){return None}
    d.active().shuffle.get(&t.id).filter(|s|s.enabled).map(|s|s.include)
}
pub fn candidates(p:&Profile,t:&Title,include:bool,current:Option<usize>)->Vec<usize>{
    let mut ids=BTreeSet::new();
    let mut numbers=BTreeSet::new();
    let playing=current.and_then(|i|t.episodes.get(i));
    t.episodes.iter().enumerate().filter(|(_,e)|{
        e.season>0&&e.number>0&&!e.unavailable&&!e.id.trim().is_empty()
            &&!playing.is_some_and(|v|v.id==e.id||v.season==e.season&&v.number==e.number)
            &&numbers.insert((e.season,e.number))&&ids.insert(&e.id)
            &&(include||!t.episode_progress(p,e).is_some_and(|v|v.completed))
    }).map(|(i,_)|i).collect()
}
#[derive(Default)]
struct Cycle{
    slot:u8,title:String,include:bool,shown:BTreeSet<String>,last:Option<String>,selected:Option<String>
}
#[derive(Default)]
pub struct Deck(VecDeque<Cycle>);
impl Deck{
    pub fn clear_pick(&mut self){for c in &mut self.0{c.selected=None}}
    pub fn select(&mut self,p:&Profile,t:&Title,include:bool,current:Option<usize>)->Option<usize>{
        let active=self.0.iter().position(|x|x.slot==p.slot&&x.title==t.id&&x.include==include);
        let mut c=active.and_then(|i|self.0.remove(i))
            .unwrap_or_else(||Cycle{slot:p.slot,title:t.id.clone(),include,..Default::default()});
        let choices=candidates(p,t,include,current);
        if let Some(ep)=current.and_then(|i|t.episodes.get(i)){c.shown.insert(ep.id.clone());}
        let selected=c.selected.as_ref().and_then(|id|choices.iter().copied().find(|&i|t.episodes[i].id==*id));
        let index=selected.or_else(||{
            let mut pool=choices.iter().copied().filter(|&i|!c.shown.contains(&t.episodes[i].id)).collect::<Vec<_>>();
            if pool.is_empty(){
                c.shown.clear();
                if let Some(ep)=current.and_then(|i|t.episodes.get(i)){c.shown.insert(ep.id.clone());}
                pool=choices;
                if pool.len()>1{pool.retain(|&i|Some(&t.episodes[i].id)!=c.last.as_ref())}
            }
            if pool.is_empty(){return None}
            let mut seed=[0u8;8];
            if SystemRandom::new().fill(&mut seed).is_err(){seed=now().to_le_bytes()}
            pool.get(u64::from_le_bytes(seed)as usize%pool.len()).copied()
        });
        if let Some(n)=index{
            let id=&t.episodes[n].id;
            c.selected=Some(id.clone());c.last=Some(id.clone());c.shown.insert(id.clone());
        }else{c.selected=None}
        self.0.push_front(c);
        self.0.truncate(96);
        index
    }
    pub fn primary(&mut self,d:&Data,t:&Title)->usize{
        let p=d.active();
        let Some(include)=mode(d,t)else{return t.resume_index(p)};
        let unfinished=candidates(p,t,true,None).into_iter()
            .filter_map(|i|t.episode_progress(p,&t.episodes[i]).filter(|v|v.resume()>0.).map(|v|(v.updated_ms,i)))
            .max_by_key(|v|v.0);
        unfinished.map(|v|v.1).or_else(||self.select(p,t,include,None)).unwrap_or_else(||t.resume_index(p))
    }
    pub fn next(&mut self,d:&Data,t:&Title,current:usize)->Option<usize>{
        if let Some(include)=mode(d,t){
            self.clear_pick();
            return self.select(d.active(),t,include,Some(current))
        }
        adjacent(t,current,true)
    }
}


#[cfg(test)]
mod tests{
    use super::*;
    fn series()->Title{
        Title{id:"tt001".into(),kind:"series".into(),name:"Night".into(),episodes:vec![
            (0,1,"extra"),(1,1,"a"),(1,1,"dup"),(1,2,"b"),(1,3,"a"),(2,1,"c"),(2,2,""),(2,3,"future")
        ].into_iter().map(|(season,number,id)|Episode{
            id:id.into(),season,number,unavailable:id=="future",..Default::default()
        }).collect(),..Default::default()}
    }
    #[test]fn episode_steps_follow_numbers_across_seasons_and_stop_at_the_ends(){
        let mut t=series();
        t.episodes.swap(3,5); // S2 E1 is listed before S1 E2.
        t.episodes[4].unavailable=true;
        let d=Data::default();
        let mut deck=Deck::default();
        assert_eq!(previous(&t,1),None); // Neither the special nor the duplicate.
        assert_eq!(deck.next(&d,&t,1),Some(5));
        assert_eq!(deck.next(&d,&t,5),Some(3));
        assert_eq!(previous(&t,3),Some(5));
        assert_eq!(deck.next(&d,&t,3),None); // Missing ID, then unreleased.
        assert_eq!(previous(&t,99),None);
        t.episodes[5].id=t.episodes[3].id.clone();
        assert_eq!(previous(&t,3),Some(2)); // Never switch to the current ID.
    }
    #[test]fn scoped_import_preserves_unknown_fields_and_per_show_choice(){
        let mut legacy=crate::storage::Legacy::new();
        legacy.entry("nuvio_profiles".into()).or_default().insert("profiles".into(),
            r#"{"profiles":[{"profile_index":1,"name":"One"},{"profile_index":2,"name":"Two"}]}"#.into());
        let settings=legacy.entry("episode_shuffle".into()).or_default();
        settings.insert("episode_shuffle_1".into(),r#"{"available":true,"future":23,"shows":{"tt001":{"enabled":true,"includeWatched":true,"future":19}}}"#.into());
        settings.insert("episode_shuffle_2".into(),r#"{"available":false,"shows":{}}"#.into());
        let mut d=Data::from_legacy(legacy).unwrap();
        let t=series();d.active_mut().titles.push(t.clone());
        assert_eq!(mode(&d,&t),Some(true));
        d.switch(2).unwrap();
        assert_eq!(mode(&d,&t),None);
        assert!(update(&mut d,&t.key(),Some(true)).is_err());
        d.switch(1).unwrap();
        Key::Shuffle.set(&mut d,None).unwrap();
        assert_eq!(mode(&d,&t),None);
        Key::Shuffle.set(&mut d,Some("true")).unwrap();
        assert_eq!(mode(&d,&t),Some(true));
        update(&mut d,&t.key(),Some(false)).unwrap();
        let data:Data=serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        assert_eq!(mode(&data,&t),Some(false));
        assert_eq!(data.active().shuffle["tt001"].extra["future"],19);
        assert!(data.legacy["episode_shuffle"]["episode_shuffle_1"].contains("23"));
    }
    #[test]fn no_repeats_in_cycle_and_exclude_completed_specials_duplicates_and_future(){
        let mut d=Data::default();let t=series();
        let mut deck=Deck::default();
        let p=d.active_mut();
        assert_eq!(candidates(p,&t,false,None),vec![1,3,5]);
        p.progress.insert(t.episode_key(&t.episodes[3]),Progress{completed:true,..Default::default()});
        assert_eq!(candidates(p,&t,false,None),vec![1,5]);
        assert_eq!(candidates(p,&t,false,Some(1)),vec![5]);
        let mut previous=None;
        for _ in 0..20{
            let selected=deck.select(p,&t,false,None);
            assert_ne!(selected,previous);
            assert_eq!(selected,deck.select(p,&t,false,None));
            previous=selected;deck.clear_pick();
        }
        for _ in 0..6{
            let mut seen=BTreeSet::new();
            for _ in 0..3{
                assert!(seen.insert(deck.select(p,&t,true,None).unwrap()));
                deck.clear_pick()
            }
        }
    }
    #[test]fn unfinished_wins_over_completed_and_adapt_after_refresh(){
        let mut d=Data::default();let mut t=series();
        d.active_mut().titles.push(t.clone());
        Key::Shuffle.set(&mut d,Some("true")).unwrap();
        update(&mut d,&t.key(),Some(false)).unwrap();
        let mut deck=Deck::default();
        for n in [1,3,5]{
            d.active_mut().progress.insert(t.episode_key(&t.episodes[n]),Progress{updated_ms:n as u64,position_ms:13000,completed:n!=1,..Default::default()});
        }
        assert_eq!(deck.primary(&d,&t),1);
        assert_eq!(deck.next(&d,&t,1),None);
        // A refreshed response drops both duplicate records and marks the
        // previously resumable episode unavailable.
        t.episodes.retain(|v|v.id!="dup"&&v.number!=3);
        t.episodes[1].unavailable=true;
        assert!(candidates(d.active(),&t,false,None).is_empty());
        let mut t=Title{episodes:[false,true,false].into_iter().enumerate().map(|(i,unavailable)|Episode{id:i.to_string(),unavailable,..Default::default()}).collect(),..Default::default()};
        assert_eq!(deck.next(&d,&t,0),Some(2));t.episodes[2].unavailable=true;
        assert_eq!(deck.next(&d,&t,0),None);
    }
}
