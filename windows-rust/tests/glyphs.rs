use kinno_windows::theme::{self,body,medium,bold};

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