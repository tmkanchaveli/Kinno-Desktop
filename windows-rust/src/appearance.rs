//! The legacy Windows caption format uses alpha first. Keep every custom
//! value and unknown appearance field until the viewer edits that field.
use crate::{model::Data,mpv::SubtitleStyle,prefs::{Choice,Key},storage::Properties};
use serde_json::Value;
const STORE:&str="subtitle_appearance";
/// Shared by Settings and the saved style reset. Track selection, filters,
/// timing and the profile's imported font files stay intact.
pub const STYLE_KEYS:&[Key]=&[
    Key::Size,Key::Offset,Key::CaptionColor,Key::CaptionBack,Key::Face,Key::Bold,
    Key::Outline,Key::Border,Key::EdgeColor,Key::Shadow,Key::ShadowSize,Key::ShadowOpacity,
];
/// Submit as one Store::edit so a failed save retains the entire prior style.
pub fn reset_style(data:&mut Data)->Result<(),String>{
    for &key in STYLE_KEYS{key.set(data,None)?;}
    Ok(())
}
pub const COLORS:&[Choice]=&[
    ("#FFFFFFFF","White"),("#FFFFD700","Gold"),("#FF00E5FF","Cyan"),("#FFFF5C5C","Coral"),
    ("#FF00FF88","Mint"),("#FF9B59B6","Purple"),("#FFF97316","Orange"),("#FF22C55E","Green"),
    ("#FF3B82F6","Blue"),("#FF000000","Black")
];
pub const BACKGROUNDS:&[Choice]=&[
    ("#00000000","Clear"),("#8C000000","Smoke"),("#B8111827","Ink"),("#AD7F1D1D","Wine"),("#AD064E3B","Pine"),("#AD1E3A8A","Navy")
];
const SANS: &str = if cfg!(windows) { "Segoe UI" } else { "Helvetica" };
const MONO: &str = if cfg!(windows) { "Consolas" } else { "Menlo" };
pub const FACES:&[Choice]=&[("default","Player default"),("sans",SANS),("serif","Georgia"),("mono",MONO)];
pub fn argb(raw:&str)->Option<u32>{
    let raw=raw.trim();
    let s=raw.strip_prefix('#').unwrap_or(raw);
    if !matches!(s.len(),6|8)||!s.bytes().all(|b|b.is_ascii_hexdigit()){return None}
    let color=u32::from_str_radix(s,16).ok()?;
    Some(if s.len()==6{color|0xFF000000}else{color})
}
pub fn normalize(raw:&str)->Option<String>{argb(raw).map(|color|format!("#{color:08X}"))}
pub fn opacity(raw:&str)->Option<u8>{
    let alpha=argb(raw)?>>24;
    Some(((alpha*100+127)/255)as u8)
}
/// Change only the alpha byte. Keep the unpremultiplied RGB even at 0%.
pub fn with_opacity(raw:&str,percent:u8)->Option<String>{
    if percent>100{return None}
    let alpha=(u32::from(percent)*255+50)/100;
    let rgb=argb(raw)?&0x00FF_FFFF;
    Some(format!("#{alpha:02X}{rgb:06X}"))
}
pub fn visible(raw:&str)->bool{argb(raw).is_some_and(|n|n>>24!=0)}
pub fn font_name(id:&str)->&'static str{
    match id{"sans"=>SANS,"serif"=>"Georgia","mono"=>MONO,_=>""}
}
pub fn new_video(data:&Data)->SubtitleStyle{
    use Key::*;
    let color=|k:Key|normalize(k.value(data)).unwrap_or_default();
    SubtitleStyle{text:color(CaptionColor),background:color(CaptionBack),outline:color(EdgeColor),
        font:font_name(Face.value(data)).into(),shadow:(Shadow.available(data)&&Shadow.on(data))
            .then(||(ShadowOpacity.number(data)as u8,ShadowSize.number(data)as u8))}
}
// Preserve the original nested object in the protected store. The directory's
// flat projections let each child keep the same reset and undo semantics.
pub fn project(settings:&mut Properties){
    let Some(Value::Object(obj))=settings.get(STORE).and_then(|s|serde_json::from_str(s).ok())else{return};
    for k in [Key::Face,Key::Shadow,Key::ShadowOpacity,Key::ShadowSize]{
        let id=k.spec().id;
        let name=id.trim_start_matches("subtitle_appearance.");
        if let Some(v)=obj.get(name).filter(|v|v.is_boolean()||v.is_number()||v.is_string()){
            settings.entry(id.into()).or_insert_with(||v.as_str().map_or_else(||v.to_string(),str::to_owned));
        }
    }
}
pub fn update(settings:&mut Properties,id:&str,value:Option<&str>){
    let Some(field)=id.strip_prefix("subtitle_appearance.")else{return};
    let mut obj=match settings.get(STORE){
        None=>serde_json::Map::new(),
        Some(raw)=>match serde_json::from_str(raw){Ok(Value::Object(map))=>map,_=>return}
    };
    if let Some(s)=value{
        let v=if field=="fontId"{Value::String(s.to_owned())}else{serde_json::from_str(s).unwrap_or_else(|_|Value::String(s.into()))};
        obj.insert(field.into(),v);
    }else{obj.remove(field);}
    if obj.is_empty(){settings.remove(STORE);}else{settings.insert(STORE.into(),Value::Object(obj).to_string());}
}
#[cfg(test)]mod tests{
    use super::*;
    use crate::storage::Legacy;
    #[test]fn scope_and_projected_style(){
        assert_eq!(normalize("  9b59b6 ").as_deref(),Some("#FF9B59B6"));
        assert_eq!(argb("#00ff0000"),Some(0x00ff0000));
        assert!(argb("++FFFF").is_none()&&argb("0xffffff").is_none()&&argb("#aabbccd").is_none());
        let mut props=Properties::new();
        props.insert("subtitle_appearance_1".into(),r#"{"fontId":"serif","shadowEnabled":true,"shadowSize":3,"backgroundRadius":11,"future":{"v":4}}"#.into());
        props.insert("subtitle_text_color_1".into(),"#5A5500".into());
        props.insert("subtitle_text_color_2".into(),"#DEADBEEF".into());
        let mut d=Data::from_legacy(Legacy::from([("nuvio_player_settings".into(),props)])).unwrap();
        let style=new_video(&d);
        assert_eq!(style.font,"Georgia");assert_eq!(style.shadow,Some((75,3)));assert_eq!(style.text,"#FF5A5500");
        Key::CaptionBack.set(&mut d,Some("#8C000000")).unwrap();
        assert!(new_video(&d).shadow.is_none());
        Key::CaptionBack.set(&mut d,None).unwrap();
        assert_eq!(new_video(&d).shadow,Some((75,3)));
        Key::Face.set(&mut d,None).unwrap();Key::ShadowOpacity.set(&mut d,Some("25")).unwrap();
        let retained:Value=serde_json::from_str(&d.active().settings[STORE]).unwrap();
        assert!(retained.get("fontId").is_none());assert_eq!(retained["shadowOpacity"],25);
        assert_eq!(retained["backgroundRadius"],11);assert_eq!(retained["future"]["v"],4);
        assert_eq!(retained["shadowSize"],3);
    }
}
