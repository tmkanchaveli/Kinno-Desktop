#[cfg(windows)]
use kinno_windows::theme::{self,body,medium,bold};

#[cfg(windows)]
#[test]
fn windows_caption_and_profile_names_can_show_georgian(){
    let ctx=eframe::egui::Context::default();
    theme::install(&ctx);
    let sample="რეგულარული ქართული";
    let root=std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("Fonts");
    let mut available=false;
    for file in ["segoeui.ttf","segoeuib.ttf","sylfaen.ttf","arial.ttf"]{
        if let Ok(data)=std::fs::read(root.join(file))&&let Ok(font)=ttf_parser::Face::parse(&data,0){
            let complete=sample.chars().all(|c|font.glyph_index(c).is_some());
            println!("{file} has Georgian sample: {complete}");
            available|=complete;
        }
    }
    let _=ctx.run(Default::default(), |ctx|{
        for id in [body(16.),medium(16.),bold(16.)]{
            let supports=ctx.fonts_mut(|fonts|fonts.has_glyphs(&id,sample));
            println!("UI {:?} support={supports}",id.family);
            if available{assert!(supports)}
        }
    });
}

#[cfg(target_os = "macos")]
#[test]
fn core_text_draws_georgian_in_regular_and_bold() {
    use kinno_windows::translation::native_text::{needs_shaping, rasterize};
    let label = "რეგულარული ქართული";
    assert!(needs_shaping(label));
    for weight in [400, 600, 700] {
        let mask = rasterize(label, weight, 20., 400, 1).unwrap();
        assert!(mask.alpha.iter().any(|&alpha| alpha > 0));
        assert!(!mask.rtl && !mask.clipped);
    }
}
