use kinno_windows::{
    caption_fonts::Library, font_import, prefs::Key, storage::Store,
};
use std::{fs,os::windows::fs::OpenOptionsExt};
const FONT:&[u8]=include_bytes!("../assets/fonts/Inter-Regular.ttf");
const ID:&str="custom-d32d6d2c-6df9-4055-9626-f40087b219b4";

#[test]
fn reviewed_file_survives_locked_save_and_does_not_cross_profiles(){
    let tmp=tempfile::tempdir().unwrap();
    let root=tmp.path().join("preview");
    let file=tmp.path().join("Studio.ttf");
    fs::write(&file,FONT).unwrap();
    let mut s=Store::open(&root).unwrap();
    s.edit(|d|{d.add("Two")?;Key::Face.set(d,Some("serif"))}).unwrap();
    let mut review=Library::snapshot(&s).unwrap().prepare(&file).unwrap();
    assert_eq!(review.preview(),FONT);
    fs::write(&file,b"changed input").unwrap();
    let lock=fs::OpenOptions::new().read(true).share_mode(1).open(root.join("kinno.state")).unwrap();
    assert!(review.save(&mut s).is_err());
    assert_eq!(Key::Face.value(s.data()),"serif");
    assert!(font_import::list(s.data().active()).unwrap().is_empty());
    drop(lock);
    review.save(&mut s).unwrap();
    let id=review.font.id.clone();
    let mut s=Store::open(&root).unwrap();
    assert_eq!(Key::Face.value(s.data()),id);
    let viewer=Library::snapshot(&s).unwrap();
    assert_eq!(viewer.preview(&id).unwrap(),FONT);
    s.edit(|d|d.switch(2)).unwrap();
    assert!(Library::snapshot(&s).unwrap().preview(&id).is_err());
    assert!(viewer.remove(&mut s,&id).is_err());
    assert!(s.edit(|d|Key::Face.set(d,Some(&id))).is_err());
    s.edit(|d|d.switch(1)).unwrap();
    let lock=fs::OpenOptions::new().read(true).share_mode(1).open(root.join("kinno.state")).unwrap();
    assert!(viewer.remove(&mut s,&id).is_err());
    assert_eq!(Key::Face.value(s.data()),id);
    drop(lock);
    viewer.remove(&mut s,&id).unwrap();
    let s=Store::open(&root).unwrap();
    assert_eq!(Key::Face.value(s.data()),"default");
    assert!(font_import::list(s.data().active()).unwrap().is_empty());
    assert_eq!(fs::read(&file).unwrap(),b"changed input");
}

#[test]
fn missing_legacy_faces_repair_without_changing_newer_preferences(){
    let tmp=tempfile::tempdir().unwrap();
    let root=tmp.path().join("preview");
    let legacy=tmp.path().join("copied");
    let fonts=legacy.join("subtitle-fonts");
    fs::create_dir_all(&fonts).unwrap();
    let prefs=format!(r#"subtitle_appearance_1={{"fontId":"{ID}","unknown":3}}
windows_subtitle_fonts_v1_1=untrusted
"#);
    fs::write(legacy.join("nuvio_player_settings.properties"),&prefs).unwrap();
    fs::write(fonts.join("fonts.json"),format!(r#"[{{"name":"Studio","id":"{ID}"}}]"#)).unwrap();
    let mut s=Store::open(&root).unwrap();
    assert_eq!(s.import(&legacy).unwrap(),1);
    assert!(font_import::list(s.data().active()).unwrap().is_empty());
    assert_eq!(Key::Face.saved(s.data()),Some(ID));
    assert!(Library::snapshot(&s).unwrap().preview(ID).is_err());
    s.edit(|d|Key::Bold.set(d,Some("true"))).unwrap();
    fs::write(fonts.join(ID),FONT).unwrap();
    let alive=std::sync::atomic::AtomicBool::new(true);
    let ready=s.importer().prepare(&legacy,&alive).unwrap();
    assert_eq!(ready.as_ref().unwrap().repair_count(),Some(1));
    drop(ready);
    assert!(Library::snapshot(&s).unwrap().preview(ID).is_err());
    let ready=s.importer().prepare(&legacy,&alive).unwrap();
    s.edit(|d|Key::Face.set(d,Some("mono"))).unwrap();
    assert!(s.commit(ready).is_err());
    assert_eq!(Key::Face.value(s.data()),"mono");
    assert!(s.importer().prepare(&legacy,&alive).unwrap().is_none());
    let root=tmp.path().join("another");
    fs::write(fonts.join(ID),b"incompatible").unwrap();
    let mut s=Store::open(&root).unwrap();
    s.import(&legacy).unwrap();
    s.edit(|d|Key::Bold.set(d,Some("true"))).unwrap();
    fs::write(fonts.join(ID),FONT).unwrap();
    s.import(&legacy).unwrap();
    let mut s=Store::open(&root).unwrap();
    assert_eq!(Key::Face.value(s.data()),ID);
    assert_eq!(Library::snapshot(&s).unwrap().preview(ID).unwrap(),FONT);
    assert!(Key::Bold.on(s.data()));
    assert!(s.importer().prepare(&legacy,&alive).unwrap().is_none());
    assert_eq!(fs::read_to_string(legacy.join("nuvio_player_settings.properties")).unwrap(),prefs);
    s.edit(|d|Key::Face.set(d,None)).unwrap();
    assert_eq!(Key::Face.value(s.data()),"default");
    assert_eq!(s.data().active().settings["subtitle_appearance"],r#"{"unknown":3}"#);
}
