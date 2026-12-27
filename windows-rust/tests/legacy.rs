#![cfg(windows)]
//! Optional cross-reader test uses only the isolated Gradle worker output.
use kinno_windows::storage::Store;
use std::{fs,path::PathBuf};
#[test]
#[ignore="requires the explicitly isolated Kotlin test output in the evidence directory"]
fn read_kotlin_fixture(){
    let isolated=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../verification/kinno-2.0/windows/runs/00-legacy/isolated/APPDATA/NuvioFork");
    let tmp=tempfile::tempdir().unwrap();
    let src=tmp.path().join("kotlin");
    let dst=tmp.path().join("rust");
    fs::create_dir(&src).unwrap();
    let file="nuvio_player_settings.properties";
    let bytes=fs::read(isolated.join(file)).unwrap();
    assert!(bytes.starts_with(b"dpapi:v1:"));
    fs::write(src.join(file),&bytes).unwrap();
    fs::write(src.join("nuvio_profiles.properties"),br#"profiles={"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"A"},{"profile_index":2,"name":"B"}]}"#).unwrap();
    let mut store=Store::open(&dst).unwrap();
    assert_eq!(store.import(&src).unwrap(),2);
    for (slot,lang,next) in [(1,"en","false"),(2,"fr","true"),(1,"en","false")]{
        store.edit(|d|d.switch(slot)).unwrap();
        let settings=&store.data().active().settings;
        assert_eq!(settings["preferred_subtitle_language"],lang);
        assert_eq!(settings["stream_auto_play_next_episode_enabled"],next);
    }
    assert!(bytes==fs::read(src.join(file)).unwrap());
    assert_eq!(Store::open(&dst).unwrap().import(&src).unwrap(),2);
}

#[test]
#[ignore="requires JAVA_HOME pointing at a test JDK 17"]
fn bidirectional_java_link(){
    use std::{io::{BufRead,BufReader},process::{Command,Stdio}};
    use kinno_windows::instance::{Owner,Claim};
    let tmp=tempfile::tempdir().unwrap();
    let root=tmp.path().join("preview");
    let java=std::path::Path::new(&std::env::var_os("JAVA_HOME").unwrap()).join("bin/java.exe");
    let command=|mode:&str|{let mut c=Command::new(&java);c.arg(format!("-Djava.io.tmpdir={}",tmp.path().display())).arg(format!("-Duser.home={}",tmp.path().display())).arg("tests/BridgeFixture.java").arg(mode).arg(tmp.path().join("preview.instance"));c};
    let Claim::Primary(owner)=Owner::acquire(&root,vec![]).unwrap()else{panic!()};
    let batch=vec!["nuvio://detail/კინო/🎞".to_owned()];
    assert!(command("forward").status().unwrap().success());
    assert_eq!(owner.messages().next(),Some(kinno_windows::instance::Activation::Links(batch.clone())));
    drop(owner);
    let mut java=command("listen").stdout(Stdio::piped()).spawn().unwrap();
    let mut line=String::new();
    BufReader::new(java.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(),"ready");
    let claim=Owner::acquire(&root,batch);
    assert!(java.wait().unwrap().success());
    assert!(matches!(claim.unwrap(),Claim::Forwarded));
}
