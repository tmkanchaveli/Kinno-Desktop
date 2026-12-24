//! A machine readable snapshot of the very same entries rendered by the app.
use kinno_windows::{prefs::{Key,Kind,QUICK},labels::LANGUAGES};
use serde_json::json;
fn main(){
    let report=Key::ALL.iter().map(|&key|{
        let s=key.spec();
        let (kind,allowed)=match s.kind{
            Kind::Switch=>("Boolean","true, false".into()),
            Kind::Number(lo,hi,step,unit)=>("Number",format!("{lo}–{hi}{unit} in steps of {step}")),
            Kind::Swatches(values)=>("Color",format!("{} or custom RGB/ARGB",values.iter().map(|v|v.1).collect::<Vec<_>>().join(" / "))),
            Kind::Pick(choices)=>("Choice",choices.iter().map(|v|v.1).collect::<Vec<_>>().join(" / ")),
            Kind::Language(choices)=>("Language",format!("{} languages and {}",LANGUAGES.len(),choices.iter().map(|v|v.1).collect::<Vec<_>>().join(", "))),
            Kind::Checks(values)=>("Multiple choices",values.iter().map(|v|v.1).collect::<Vec<_>>().join(" / ")),
            Kind::Providers=>("List","Enabled and remembered provider names. Empty means all.".into()),
            Kind::Pattern=>("Pattern","Optional case-insensitive regular expression up to 2,048 bytes".into())
        };
        json!({"name":format!("{key:?}"),"key":s.id,"title":s.title,"default":s.default,"display":key.display(s.default),
            "scope":if key.device(){"PC"}else{"Profile"},"type":kind,"choices":allowed,"help":s.help,"aliases":s.aliases,
            "topic":s.group.label(),"quick":QUICK.contains(&key)})
    }).collect::<Vec<_>>();
    println!("{}",serde_json::to_string_pretty(&report).unwrap());
}
