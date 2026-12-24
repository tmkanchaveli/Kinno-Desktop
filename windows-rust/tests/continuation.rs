use kinno_windows::{model::{Data,Episode,Title,Progress},prefs::Key};

fn series()->Title{
    Title{id:"demo".into(),kind:"series".into(),episodes:[(1,3),(1,1),(0,1),(1,4),(1,2),(2,1)].into_iter()
        .map(|(s,n)|Episode{id:format!("{s}:{n}"),season:s,number:n,..Episode::default()}).collect(),..Title::default()}
}
fn record(d:&mut Data,t:&Title,i:usize,completed:bool,stamp:u64){
    d.active_mut().progress.insert(t.episode_key(&t.episodes[i]),Progress{
        updated_ms:stamp,completed,position_ms:if completed{240000}else{24000},duration_ms:240000,..Default::default()});
}
#[test]
fn recent_partial_cannot_be_confused_with_stale_successor(){
    let t=series();let mut d=Data::default();
    record(&mut d,&t,4,false,1);
    record(&mut d,&t,0,true,2);
    record(&mut d,&t,1,true,3);
    for (furthest,target) in [("true",3),("false",4)]{
        Key::Furthest.set(&mut d,Some(furthest)).unwrap();
        assert_eq!(t.watching_index(d.active()),target);
        assert_eq!(t.resume_index(d.active()),target);
    }
    record(&mut d,&t,4,false,4);
    Key::Furthest.set(&mut d,None).unwrap();
    assert_eq!(t.watching_index(d.active()),4);
    assert_eq!(t.resume_index(d.active()),4);
}
#[test]
fn future_can_be_visible_without_being_a_playback_target(){
    let mut t=series();let mut d=Data::default();
    t.episodes[3].unavailable=true;record(&mut d,&t,0,true,1);
    assert_eq!(t.watching_index(d.active()),3);
    assert_eq!(t.resume_index(d.active()),5);
    Key::ShowUnaired.set(&mut d,Some("false")).unwrap();
    assert_eq!(t.watching_index(d.active()),5);
    assert_eq!(t.resume_index(d.active()),5);
    t.episodes[5].unavailable=true;
    assert_eq!(t.watching_index(d.active()),0);
    assert_eq!(t.resume_index(d.active()),0);
}
#[test]
fn legacy_upcoming_choice_has_one_safe_native_equivalent(){
    let mut d=Data::default();
    Key::WatchingAction.set(&mut d,Some("DETAILS_FOR_UPCOMING")).unwrap();
    assert_eq!(Key::WatchingAction.value(&d),"STREAM");
    assert_eq!(Key::WatchingAction.saved(&d),Some("DETAILS_FOR_UPCOMING"));
    Key::WatchingAction.set(&mut d,None).unwrap();
    assert_eq!(Key::WatchingAction.saved(&d),None);
}