//! Approved desktop SVG sources only. The runtime never parses provider SVG.
use resvg::{tiny_skia::{Pixmap,Transform},usvg};
use std::{fs,path::PathBuf,env};
fn main(){
    let out=PathBuf::from(env::var_os("OUT_DIR").unwrap());
    public_project(&out);
    let mut entries=String::new();
    let mut assets=vec![
        ("emby".to_owned(),"assets/emby.svg".into(),42.,42.),
        ("word".to_owned(),"../composeApp/src/commonMain/composeResources/drawable/kinno_wordmark_vector.svg".into(),112.,40.),
        ("mark".into(),"../composeApp/src/commonMain/composeResources/drawable/kinno_symbol_vector.svg".into(),36.,36.)
    ];
    for (name,file) in [("trakt","trakt_tv_favicon"),("simkl","simkl_logo_glyph"),("mdblist","mdblist_logo")]{
        assets.push((name.into(),format!("../composeApp/src/commonMain/composeResources/drawable/{file}.svg"),42.,42.));
    }
    for name in ["anilist","publicmetadb"]{
        assets.push((name.into(),format!("assets/{name}.svg"),42.,42.));
    }
    for id in [213,2739,1024,453,3353,4330,49,2552,67,174,88,4,1112,56,13]{
        assets.push((id.to_string(),format!("assets/networks/{id}.svg"),98.,26.));
    }
    for (name,source,w,h)in assets{
        println!("cargo:rerun-if-changed={source}");
        let raw=fs::read(&source).unwrap();
        let tree=usvg::Tree::from_data(&raw,&usvg::Options::default()).unwrap();
        let size=tree.size();
        for n in [4,5,6,7,8,10,12,16]{
            let scale=(w/size.width()).min(h/size.height())*n as f32/4.;
            let mut buf=Pixmap::new((size.width()*scale).ceil()as u32,(size.height()*scale).ceil()as u32).unwrap();
            resvg::render(&tree,Transform::from_scale(scale,scale),&mut buf.as_mut());
            assert!(buf.pixels().iter().any(|p|p.alpha()>0),"Empty vector {source}");
            let file=format!("brand_{name}_{n}.png");
            buf.save_png(out.join(&file)).unwrap();
            entries.push_str(&format!("(\"{name}\",{n}) => include_bytes!(concat!(env!(\"OUT_DIR\"),\"/{file}\")),\n"));
        }
    }
    fs::write(out.join("brand.rs"),format!("pub fn vector(key:&str,n:u8)->&'static [u8]{{match(key,n){{{entries}_=>&[]}}}}")).unwrap();
}

// Read only the generated public-client constants, never account, environment
// or developer property stores. The fingerprint pins both origin and anonymous
// project configuration. Review a rotation before shipping a new official key.
fn public_project(out: &std::path::Path) {
    use sha2::{Digest, Sha256};
    const SOURCE: &str = "../composeApp/build/generated/runtime-config/kotlin/com/nuvio/app/core/network/SupabaseConfig.kt";
    const APPROVED: &str = "E3A3A6110472A18EBCD5376109573A8D64982C23ADE0D734F68701AC392B8507";
    println!("cargo:rerun-if-env-changed=KINNO_PUBLIC_PROJECT_FILE");
    let supplied = env::var_os("KINNO_PUBLIC_PROJECT_FILE");
    let path = supplied.as_ref().map_or_else(|| PathBuf::from(SOURCE), PathBuf::from);
    let target = out.join("project.bin");
    if !path.is_file() && supplied.is_none() {
        fs::write(target, []).expect("prepare custom-server build");
        return;
    }
    println!("cargo:rerun-if-changed={}", path.display());
    let data = fs::read(&path).expect("missing public project configuration");
    if format!("{:X}", Sha256::digest(&data)) != APPROVED {
        if supplied.is_some() { panic!("The public project configuration changed. Check its origin and anonymous role.") }
        fs::write(target, []).expect("prepare custom-server build");
        return;
    }
    let config = std::str::from_utf8(&data).expect("invalid project encoding");
    let value = |key: &str| {
        let prefix = format!("const val {key} = \"");
        config.lines().find_map(|line| line.trim().strip_prefix(&prefix)?.strip_suffix('"'))
            .expect("missing public project field")
    };
    assert!(value("URL").trim_end_matches('/') == "https://api.nuvio.tv");
    fs::write(target, value("ANON_KEY").as_bytes()).expect("embed anonymous project key");
}

