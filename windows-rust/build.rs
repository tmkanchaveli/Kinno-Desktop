//! Approved desktop SVG sources only. The runtime never parses provider SVG.
use resvg::{tiny_skia::{Pixmap,Transform},usvg};
use std::{fs,path::PathBuf,env};
fn main(){
    let out=PathBuf::from(env::var_os("OUT_DIR").unwrap());
    public_project(&out);
    let mut entries=String::new();
    let mut assets=vec![
        ("emby".to_owned(),"assets/emby.svg".into(),42.,42.),
        ("type".to_owned(),"assets/kinno-type.svg".into(),82.,24.),
        ("mark".into(),"assets/kinno-mark.svg".into(),36.,36.)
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
        if name=="mark" { windows_icon(&out, std::str::from_utf8(&raw).unwrap()); }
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

// The transparent toolbar mark and the Windows tile share one set of folds.
// Encode every size directly from the vector, including small taskbar icons.
fn windows_icon(out: &std::path::Path, mark: &str) {
    let tile = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
        <rect width="64" height="64" rx="14" fill="#101113"/>
        <g transform="translate(6 6) scale(.8125)">{mark}</g></svg>"##);
    let tree = usvg::Tree::from_str(&tile, &usvg::Options::default()).unwrap();
    let png = |size| {
        let mut buffer = Pixmap::new(size, size).unwrap();
        let scale = size as f32 / 64.;
        resvg::render(&tree, Transform::from_scale(scale, scale), &mut buffer.as_mut());
        buffer.encode_png().unwrap()
    };
    fs::write(out.join("KinnoLogo.png"), png(512)).unwrap();
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for size in sizes {
        let image = png(size);
        let offset = 6 + 16 * sizes.len() + images.len();
        // ICO stores 256 as zero in the one-byte width and height fields.
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((image.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        images.extend(image);
    }
    ico.extend(images);
    fs::write(out.join("Kinno.ico"), ico).unwrap();
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") { return }
    fs::write(out.join("Kinno.rc"), "1 ICON \"Kinno.ico\"\r\n").unwrap();
    for tool in ["rc.exe", "llvm-rc.exe"] {
        match std::process::Command::new(tool).current_dir(out)
            .args(["/fo", "Kinno.res", "Kinno.rc"]).status() {
            Ok(status) => {
                assert!(status.success(), "Failed to compile the Kinno icon");
                println!("cargo:rustc-link-arg-bin=kinno={}", out.join("Kinno.res").display());
                return
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("Unable to run the Windows resource compiler: {e}"),
        }
    }
    println!("cargo:warning=Explorer icon omitted. Add rc.exe or llvm-rc.exe to PATH for distribution.");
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

