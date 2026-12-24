//! Local generated code only. No remote or profile-supplied program runs here.
use super::*;

const DESKTOP: &str = r#"
module.exports.getStreams = async function(tmdbId, mediaType) {
    return [{
        title: "Desktop stream " + tmdbId + " " + mediaType,
        url: "https://example.test/movie.mp4",
        quality: "1080p",
        provider: "Desktop Test"
    }];
};
"#;
const CONCURRENT: &str = r#"
module.exports.getStreams = async function(tmdbId, mediaType) {
    await Promise.resolve();
    return [{
        title: "Concurrent stream " + tmdbId + " " + mediaType,
        url: "https://example.test/" + tmdbId + ".mp4",
        provider: "Desktop Stress Test"
    }];
};
"#;
const ID: &str = "local-synthetic-id";
fn profile(code: &str, origin: &str) -> Profile {
    let mut p = Profile::new(1, "Review");
    p.plugins.repositories.push(Repository {
        id: "review".into(),
        enabled: true,
        network: true,
        scrapers: vec![Scraper {
            id: ID.into(),
            origin: origin.into(),
            code: Script(Arc::from(code)),
            digest: digest(code),
            compatible: true,
            enabled: true,
            manifest_enabled: true,
            network: true,
            has_settings: true,
            types: vec!["movie".into(), "tv".into()],
            settings: json!({}),
            ..Default::default()
        }],
        ..Default::default()
    });
    p
}
fn movie() -> Title {
    Title {
        id: "tmdb:603".into(),
        kind: "movie".into(),
        ..Default::default()
    }
}
fn request(code: &str, origin: &str) -> Invocation {
    prepare(
        &profile(code, origin),
        ID,
        &movie(),
        &Episode::default(),
        "en",
    )
    .unwrap()
}
fn execute(code: &str) -> Result<String> {
    request(code, "").execute(&net::client(2), &AtomicBool::new(true))
}
#[test]
fn desktop_scraper_contract() {
    let rows: Value = serde_json::from_str(&execute(DESKTOP).unwrap()).unwrap();
    assert_eq!(
        rows,
        json!([{"title":"Desktop stream 603 movie","url":"https://example.test/movie.mp4","quality":"1080p","provider":"Desktop Test"}])
    );
}
#[test]
fn desktop_concurrent_scraper_contract() {
    thread::scope(|s| {
        let group = (0..32)
            .map(|i| {
                s.spawn(move || {
                    // The legacy test passes "0" directly. The native title picker
                    // accepts only valid public IDs, so supply the old call JSON here.
                    let mut v = request(CONCURRENT, "");
                    v.args["tmdbId"] = i.to_string().into();
                    v.input_digest = input_digest(&v.args, &v.settings, &v.language);
                    let raw = v.execute(&net::client(2), &AtomicBool::new(true)).unwrap();
                    let rows: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(rows[0]["url"], format!("https://example.test/{i}.mp4"));
                })
            })
            .collect::<Vec<_>>();
        for j in group {
            j.join().unwrap()
        }
    });
}

#[test]
fn settings_stay_private_and_each_call_starts_fresh() {
    let code = r#"
        const cfg = JSON.parse(__get_scraper_settings());
        if (globalThis.visits || !SCRAPER_ID || TMDB_API_KEY || __get_tmdb_api_key()) throw Error();
        globalThis.visits = 1;
        exports.onSettings = async () => {
            await Promise.resolve();
            if (cfg.secret || SCRAPER_SETTINGS.secret || __get_call_args() !== "{}") throw Error();
            return [{type:"text",key:"secret",isPassword:true,label:"Access"}];
        };
        exports.getStreams = async (tmdb,type,season,episode) => {
            await Promise.resolve();
            if(cfg.secret!=="synthetic-local-only" || cfg.secret!==SCRAPER_SETTINGS.secret)throw Error();
            const args=JSON.parse(__get_call_args());
            return [{name: [tmdb,type,season,episode,args.language].join(" "),
                    url:"http://127.0.0.1:18444/clip.mp4"}];
        };
    "#;
    let mut p = profile(code, "http://127.0.0.1:18444");
    let agent = net::client(1);
    let alive = AtomicBool::new(true);
    let form = layout(&p, ID).unwrap();
    let raw = form.execute(&agent, &alive).unwrap();
    form.apply_layout(&mut p, &raw).unwrap();
    set_values(&mut p, ID, &json!({"secret":"synthetic-local-only"})).unwrap();
    let fresh = layout(&p, ID).unwrap();
    assert!(!fresh.network);
    assert_eq!(fresh.execute(&agent, &alive).unwrap(), raw);
    let episode = Episode {
        season: 2,
        number: 3,
        ..Default::default()
    };
    let show = Title {
        kind: "series".into(),
        episodes: vec![episode.clone()],
        ..movie()
    };
    let mut call = prepare(&p, ID, &show, &episode, "ka").unwrap();
    for _ in 0..2 {
        let raw = call.execute(&agent, &alive).unwrap();
        let rows = call.sources(&p, &raw).unwrap();
        assert_eq!(rows[0].name, "603 tv 2 3 ka");
        assert!(!raw.contains("synthetic-local-only"))
    }
    call.settings["secret"] = "different".into();
    assert!(call.execute(&agent, &alive).is_err());
    call.settings["secret"] = "synthetic-local-only".into();
    call.code = Arc::from(DESKTOP);
    assert!(call.execute(&agent, &alive).is_err());
}

#[test]
fn bounded_helpers_are_available_without_system_or_dynamic_evaluation() {
    let code = r#"
       globalThis.getStreams = async () => {
          for (const k of ["eval","Function","require","process","std","os","scriptArgs","load",
              "readFile","Deno","Bun","SharedArrayBuffer","Atomics","WebAssembly","XMLHttpRequest"]) {
                  if (typeof globalThis[k] !== "undefined") throw Error();
          }
          if ((function(){}).constructor || (async function(){}).constructor) throw Error();
          if (window!==self || global!==self) throw Error();
          const sample = new URL("../clip","https://example.invalid/video/test");
          sample.searchParams.append("one","hello world");
          sample.searchParams.append("one","2");
          if (sample.searchParams.getAll("one").length !== 2) throw Error();
          const message = new TextDecoder().decode(new TextEncoder().encode("სინჯი"));
          if(atob(btoa("test")) !== "test")throw Error();
          const timer = setTimeout(() => { throw Error(); },0);
          clearTimeout(timer);
          await new Promise(resolve=>setTimeout(resolve,2));
          return [{url:sample.href,name:message}];
       };
    "#;
    let raw = execute(code).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&raw).unwrap(),
        json!([{"url":"https://example.invalid/clip?one=hello+world&one=2","name":"სინჯი"}])
    );
}

#[test]
fn malformed_errors_and_unsupported_operations_stay_private() {
    for body in [
        "throw new Error('synthetic-private')",
        "return new Promise(()=>{})",
        "return {hidden:'synthetic-private'}",
        "return Array(301).fill({})",
        "await import('unavailable-module')",
        "return require('unknown')",
        "return [{title:'x'.repeat(1100000)}]",
        "return [{title:'x'.repeat(32*1024*1024)}]",
        "return (function deep(){return deep()})()",
        "for(let i=0;i<257;i++) btoa('test');return []",
        "for(let i=0;i<5000;i++)await Promise.resolve();return []",
    ] {
        let program = format!("exports.getStreams = async function(){{ {body} }};");
        let failure = execute(&program).unwrap_err();
        assert!(!failure.contains("synthetic-private"));
        assert!(matches!(
            failure.as_str(),
            FAILED | LIMIT | UNSUPPORTED | EXPIRED
        ));
    }
    assert!(execute("exports.getStreams=();").is_err());
    assert!(execute(DESKTOP).is_ok())
}

#[test]
fn noisy_and_infinite_scripts_can_be_stopped_without_poisoning_the_next_call() {
    let agent = net::client(2);
    for body in [
        "while(true){console.warn('synthetic-private')}",
        "while(true){try {for(;;){} } catch (_){} }",
        "for(;;)await Promise.resolve()",
    ] {
        let code = format!("module.exports.getStreams=async ()=>{{ {body} }}");
        let call = request(&code, "");
        let start = Instant::now();
        let failure = call
            .execute_for(&agent, &AtomicBool::new(true), Duration::from_millis(90))
            .unwrap_err();
        assert!(matches!(failure.as_str(), EXPIRED | LIMIT));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    for body in ["while(true){}", "await new Promise(f=>setTimeout(f,1000))"] {
        let code = format!("exports.getStreams=async ()=>{{ {body}; return []; }}");
        let call = request(&code, "");
        let alive = AtomicBool::new(true);
        let start = Instant::now();
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(40));
                alive.store(false, Ordering::Release)
            });
            assert!(call.execute(&agent, &alive).is_err());
        });
        assert!(start.elapsed() < Duration::from_millis(900));
        assert!(call.execute(&agent, &alive).is_err());
    }
    assert!(execute(DESKTOP).is_ok());
}

fn fixture(run: impl FnOnce(&str)) -> Vec<String> {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::scope(|scope| {
        let (stop, stopped) = mpsc::channel::<()>();
        let server=scope.spawn(move||{
            let mut seen=vec![];
            while matches!(stopped.try_recv(),Err(mpsc::TryRecvError::Empty)){
                let Ok((mut socket,_))=listener.accept() else {thread::sleep(Duration::from_millis(1));continue};
                socket.set_nonblocking(false).unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut request=BufReader::new(&socket).lines().map_while(|x|x.ok());
                let first=request.next().unwrap();
                for line in request.take_while(|x|!x.is_empty()){
                    let name=line.split_once(':').unwrap().0.to_ascii_lowercase();
                    assert!(!matches!(name.as_str(),"cookie"|"authorization"|"proxy-authorization"|"x-private-token"));
                }
                let path=first.split_whitespace().nth(1).unwrap();
                let (status,extra,body)=match path{
                    "/redirect"=>(302,"Location: /unexpected\r\n","".to_owned()),
                    "/oversized"=>(200,"","x".repeat(512*1024+1)),
                    "/slow"=>{thread::sleep(Duration::from_millis(180));(200,"","late".into())}
                    "/error"=>(503,"","private-diagnostic".into()),
                    "/headers"=>(204,"",String::new()),
                    _=>(200,"",json!({"title":"Local only"}).to_string()),
                };
                seen.push(first);
                let _=write!(socket,"HTTP/1.1 {status} fixture\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}",body.len());
            }
            seen
        });
        run(&base);
        drop(stop);
        server.join().unwrap()
    })
}

#[test]
fn same_origin_fetch_has_no_credentials_redirect_or_retry() {
    let calls = fixture(|base| {
        let run = |body: &str| {
            let code =
                format!("exports.getStreams = async () => {{ const base='{base}'; {body} }}");
            request(&code, base).execute(&net::client(2), &AtomicBool::new(true))
        };
        let ok = run(r#"
            const h=await fetch(base+"/headers",{method:"HEAD"});
            if(h.status!==204 || !h.ok) throw Error();
            const response = await fetch(base+"/clip");
            const item = await response.json();
            return [{title:item.title, url:base+"/preview.mp4"}];
        "#)
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&ok).unwrap()[0]["title"],
            "Local only"
        );
        let raw = run(
            "const r=await fetch(base+'/error'); if(!r.ok) throw Error(await r.text());return []",
        )
        .unwrap_err();
        assert_eq!(raw, FAILED);
        for body in [
            "await fetch(base+'/redirect')",
            "await fetch(base+'/oversized')",
            "await fetch(base+'/unexpected',{method:'POST'})",
            "await fetch(base+'/unexpected',{headers:{'X-Private-Token':'synthetic-only'}})",
            "await fetch('http://127.0.0.1:1/forbidden')",
            "await fetch('file:///C:/forbidden')",
            "await fetch(base+'/unexpected',{credentials:'include'})",
            "const c=new AbortController(); c.abort(); await fetch(base+'/unexpected',{signal:c.signal})",
        ] {
            assert!(run(body).is_err());
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_millis(55)))
            .build();
        let script =
            format!("exports.getStreams = async () => {{await fetch('{base}/slow');return []}}");
        assert!(
            request(&script, base)
                .execute(
                    &ureq::Agent::new_with_config(config),
                    &AtomicBool::new(true)
                )
                .is_err()
        );
    });
    assert_eq!(
        calls,
        [
            "HEAD /headers HTTP/1.1",
            "GET /clip HTTP/1.1",
            "GET /error HTTP/1.1",
            "GET /redirect HTTP/1.1",
            "GET /oversized HTTP/1.1",
            "GET /slow HTTP/1.1"
        ]
    )
}

#[test]
fn both_grants_are_required_and_layout_is_always_offline() {
    let calls = fixture(|base| {
        let script = format!(
            r#"
            exports.onSettings=async () => {{await fetch('{base}/layout');return []}};
            exports.getStreams=async () => {{await fetch('{base}/clip');return []}};
        "#
        );
        let mut data = Data::default();
        data.profiles[0] = profile(&script, base);
        let agent = net::client(1);
        let alive = AtomicBool::new(true);
        let call = |d: &Data| prepare_data(d, ID, &movie(), &Episode::default(), "en").unwrap();
        assert!(
            layout_data(&data, ID)
                .unwrap()
                .execute(&agent, &alive)
                .is_err()
        );
        let owner = call(&data);
        assert_eq!(owner.execute(&agent, &alive).unwrap(), "[]");
        let mut viewer = Profile::new(2, "Other");
        viewer.inherited_plugins = true;
        data.profiles.push(viewer);
        data.switch(2).unwrap();
        assert!(owner.check_data(&data).is_err());
        let mut blocked = call(&data);
        assert!(blocked.execute(&agent, &alive).is_err());
        blocked.network = true;
        assert!(blocked.execute(&agent, &alive).is_err());
        configure_shared(&mut data, "review", None, true, true).unwrap();
        assert!(call(&data).execute(&agent, &alive).is_err());
        configure_shared(&mut data, "review", Some(ID), true, true).unwrap();
        let permitted = call(&data);
        let reply = permitted.execute(&agent, &alive).unwrap();
        assert!(permitted.sources_data(&data, &reply).is_ok());
        configure_shared(&mut data, "review", None, true, false).unwrap();
        assert!(permitted.sources_data(&data, &reply).is_err());
        assert!(call(&data).execute(&agent, &alive).is_err());
        configure_shared(&mut data, "review", None, true, true).unwrap();
        assert!(call(&data).execute(&agent, &alive).is_err());
        data.switch(1).unwrap();
        assert!(call(&data).network);
    });
    assert_eq!(calls, ["GET /clip HTTP/1.1", "GET /clip HTTP/1.1"]);
}

#[test]
fn network_request_limit_is_per_invocation() {
    let seen = fixture(|base| {
        let code = format!(
            "exports.getStreams=async()=>{{for(let i=0;i<9;i++)await fetch('{base}/one');return []}}"
        );
        assert!(
            request(&code, base)
                .execute(&net::client(1), &AtomicBool::new(true))
                .is_err()
        );
    });
    assert_eq!(seen.len(), 8)
}

#[test]
fn nested_media_links_are_scoped_and_unsupported_secrets_rejected() {
    let base = "http://127.0.0.1:18555";
    let code = r#"module.exports.getStreams = async () => [{
        title:"A local preview",url:{url:"http://127.0.0.1:18555/synthetic.mp4"},
        subtitles:[{url:"http://127.0.0.1:18556/unrelated.vtt",language:"en"},
                       {url:"http://127.0.0.1:18555/matching.vtt",language:"ka"}]
    }]"#;
    let p = profile(code, base);
    let call = prepare(&p, ID, &movie(), &Episode::default(), "en").unwrap();
    let result = call
        .execute(&net::client(1), &AtomicBool::new(true))
        .unwrap();
    let rows = call.sources(&p, &result).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].remote.len(), 1);
    assert_eq!(rows[0].remote[0].lang, "ka");
    for bad in [
        json!([{"url":"http://127.0.0.1:18556/other.mp4"}]),
        json!([{"url":"http://169.254.169.254/other.mp4"}]),
        json!([{"url":"http://127.0.0.1:18555/preview","headers":{"Cookie":"synthetic"}}]),
        json!([{"url":"http://127.0.0.1:18555/preview","headers":{"Authorization":"synthetic"}}]),
    ] {
        assert!(call.sources(&p, &bad.to_string()).is_err())
    }
}

#[test]
fn layout_rejects_enormous_or_invalid_forms_without_replacing_saved_values() {
    for body in [
        "return [{type:'open',label:'unsupported'}]",
        "return Array(65).fill({type:'info',label:'field'})",
        "return [{type:'text',key:'x',label:'a'.repeat(33000)}]",
    ] {
        let mut p = profile(&format!("exports.onSettings=async()=>{{ {body} }}"), "");
        p.plugins.repositories[0].scrapers[0].settings = json!({"secret":"synthetic"});
        let before = p.plugins.clone();
        let result = layout(&p, ID)
            .unwrap()
            .execute(&net::client(1), &AtomicBool::new(true));
        assert!(result.is_err() && p.plugins == before);
    }
}

// The native editor asks for the form each time it opens. Only a semantic
// change should invalidate in-flight work or require a store replacement.
const LAYOUT: &str = r#"[{"type":"text","key":"angle","label":"Angle"}]"#;
const SAME_LAYOUT: &str = r#"[ { "label": "Angle", "description":"", "key":"angle", "type":"text", "isPassword":false } ]"#;
const UPDATED_LAYOUT: &str = r#"[{"type":"text","key":"caption","label":"Caption"}]"#;

#[test]
fn form_reopen_while_state_is_locked_is_read_only_and_changes_are_atomic() {
    use crate::storage::Store;
    use std::{
        fs::{self, OpenOptions},
        os::windows::fs::OpenOptionsExt,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .edit(|d| {
            *d.active_mut() = profile(DESKTOP, "");
            layout_data(d, ID)?.apply_layout_data(d, LAYOUT)?;
            set_shared_values(d, ID, &json!({"angle":"main"}))
        })
        .unwrap();
    drop(store);
    let mut store = Store::open(dir.path()).unwrap();
    let state = dir.path().join("kinno.state");
    let before = fs::read(&state).unwrap();
    let saved = store.data().active().plugins.clone();
    let original = layout_data(store.data(), ID).unwrap();
    let hold = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&state)
        .unwrap();
    for form in [LAYOUT, SAME_LAYOUT] {
        store.edit(|d| original.apply_layout_data(d, form)).unwrap();
        assert!(original.check_data(store.data()).is_ok());
        assert!(store.data().active().plugins == saved);
        assert_eq!(fs::read(&state).unwrap(), before);
    }
    assert!(
        store
            .edit(|d| original.apply_layout_data(d, "[{}]"))
            .is_err()
    );
    assert!(
        store
            .edit(|d| original.apply_layout_data(d, UPDATED_LAYOUT))
            .is_err()
    );
    assert!(original.check_data(store.data()).is_ok());
    assert!(store.data().active().plugins == saved);
    assert_eq!(fs::read(&state).unwrap(), before);
    drop(hold);

    store
        .edit(|d| original.apply_layout_data(d, UPDATED_LAYOUT))
        .unwrap();
    let next = &store.data().active().plugins;
    assert_eq!(next.revision, saved.revision + 1);
    assert_eq!(next.scraper(ID).unwrap().schema[0].key, "caption");
    assert_eq!(next.scraper(ID).unwrap().values(), &json!({}));
    assert!(fs::read(&state).unwrap() != before);
    assert!(original.check_data(store.data()).is_err());
    assert!(
        store
            .edit(|d| original.apply_layout_data(d, UPDATED_LAYOUT))
            .is_err()
    );
    assert!(
        Store::open(dir.path()).unwrap().data().active().plugins == store.data().active().plugins
    );
}

#[test]
fn form_reopen_in_shared_profile_preserves_owner_and_rejects_stale_values() {
    let mut d = Data::default();
    *d.active_mut() = profile(DESKTOP, "");
    let owner = d.active().plugins.clone();
    let mut viewer = Profile::new(2, "Second");
    viewer.inherited_plugins = true;
    d.profiles.push(viewer);
    d.switch(2).unwrap();
    layout_data(&d, ID)
        .unwrap()
        .apply_layout_data(&mut d, LAYOUT)
        .unwrap();
    let values = json!({"angle":"side"});
    set_shared_values(&mut d, ID, &values).unwrap();
    let before = d.clone();
    let form = layout_data(&d, ID).unwrap();
    form.apply_layout_data(&mut d, SAME_LAYOUT).unwrap();
    set_shared_values(&mut d, ID, &values).unwrap();
    assert!(d == before && form.check_data(&d).is_ok());
    assert!(set_shared_values(&mut d, ID, &json!({"unknown":true})).is_err());
    assert!(d == before);
    set_shared_values(&mut d, ID, &json!({"angle":"front"})).unwrap();
    assert_eq!(
        d.active().plugins.revision,
        before.active().plugins.revision + 1
    );
    assert!(form.apply_layout_data(&mut d, SAME_LAYOUT).is_err());
    assert_eq!(
        effective(&d).scraper(ID).unwrap().values(),
        &json!({"angle":"front"})
    );
    assert!(d.profiles[0].plugins == owner);
}
