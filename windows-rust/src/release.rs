//! Release facts describe the media. Provider names and filenames retain
//! separate identities for filtering, accessible labels and retries.
use std::sync::LazyLock;
use regex::Regex;
type Fact=(&'static str,Regex);
fn group(items:&[(&'static str,&str)])->Vec<Fact>{
    items.iter().map(|(label,pattern)|(*label,Regex::new(&format!(r"(?i)(?:^|[^\pL\pN])(?:{pattern})(?:$|[^\pL\pN])")).expect("release tags"))).collect()
}
static TAGS:LazyLock<Vec<Vec<Fact>>>=LazyLock::new(||vec![
    group(&[("4K","2160p|4k|uhd"),("1080p","1080p|fhd|full[ ._-]+hd"),("1440p","1440p|qhd"),("720p","720p"),("480p","480p")]),
    group(&[("Dolby Vision","dolby[ ._-]*vision|dovi|dv")]),
    group(&[("HDR10+",r"hdr10\+|hdr10plus"),("HDR10","hdr10"),("HDR","hdr"),("HLG","hlg"),("SDR","sdr")]),
    group(&[("IMAX Enhanced","imax[ ._-]+enhanced"),("IMAX","imax"),("Open Matte","open[ ._-]+matte")]),
    group(&[("Director’s Cut","director['’]?s[ ._-]+cut"),("Extended","extended"),("Theatrical","theatrical"),("Final Cut","final[ ._-]+cut"),("Collector’s Edition","collector['’]?s[ ._-]+edition")]),
    group(&[("Atmos","atmos"),("DTS:X","dts[: ._-]+x"),("DTS-HD MA","dts[ ._-]+hd[ ._-]+ma"),("TrueHD","truehd"),("Dolby Digital+",r"dolby[ ._-]+digital[ ._-]*plus|dd\+|ddp|e[ ._-]?ac[ ._-]?3"),("Dolby Digital","ac[ ._-]?3|dolby[ ._-]+digital"),("DTS","dts"),("AAC","aac"),("FLAC","flac"),("Opus","opus")]),
    group(&[("7.1.4",r"7\.1\.4"),("7.1",r"7\.1"),("5.1",r"5\.1"),("2.0",r"2\.0|stereo")]),
    group(&[("Remux","remux"),("Blu-ray","blu[ ._-]?ray|bdrip"),("WEB-DL","web[ ._-]?dl"),("WEBRip","web[ ._-]?rip")]),
    group(&[("HEVC","hevc|[xh][.]?265"),("H.264","avc|[xh][.]?264"),("AV1","av1"),("VP9","vp9")])
]);
static LANG:LazyLock<Vec<Fact>>=LazyLock::new(||group(&[
    ("English","english|eng"),("French","french|fra|fre"),("Spanish","spanish|spa"),("German","german|deu|ger"),
    ("Italian","italian|ita"),("Portuguese","portuguese|por"),("Russian","russian|rus"),("Japanese","japanese|jpn"),
    ("Korean","korean|kor"),("Chinese","chinese|mandarin|cantonese|zho|chi"),("Hindi","hindi|hin"),("Arabic","arabic|ara"),
    ("Turkish","turkish|tur"),("Ukrainian","ukrainian|ukr"),("Polish","polish|pol"),("Dutch","dutch|nld|dut"),
    ("Georgian","georgian|geo|kat"),("Multi-audio","multi[ ._-]+audio|dual[ ._-]+audio|multi")
]));
static RELEASE:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i)(?:^|[^\pL\pN])(?:19\d{2}|20\d{2}|[248]k|\d{3,4}p|s\d{1,2}e\d{1,3})(?:$|[^\pL\pN])").unwrap());
static SIZE:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i)\d+(?:[.,]\d+)?\s*[kmgt]i?b\b").unwrap());
pub struct Description{
    pub provider:String,pub file:String,pub facts:Vec<&'static str>
}
pub fn describe(provider:&str,file:&str,fields:&[&str])->Description{
    let mut facts=vec![];
    let mut words=String::new();
    for value in fields.iter().copied().chain([file]){
        if let Some(m)=RELEASE.find(value){words.push(' ');words.push_str(&value[m.start()..]);}
        for entry in value.split(['|','•','·','\n',',','/','[',']','(',')']).map(str::trim).filter(|s|!s.is_empty()&&s.len()<30){
            if LANG.iter().any(|(_,re)|re.find(entry).is_some_and(|m|m.as_str()==entry)){words.push(' ');words.push_str(entry)}
        }
    }
    let tech=format!("{}\n{file}",fields.join("\n"));
    let cleaned=SIZE.replace_all(&tech," ");
    for group in TAGS.iter(){
        if let Some((label,_))=group.iter().find(|(_,re)|re.is_match(&cleaned)){facts.push(*label)}
    }
    for (label,re) in LANG.iter(){if re.is_match(&words){facts.push(*label)}}
    Description{provider:provider.to_string(),file:file.trim().to_string(),facts}
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn release_identity(){
        let file="Once.Upon.a.Time.in.Hollywood.2019.Extended.IMAX.2160p.DV.DDP.7.1.ENG.HEVC.mkv";
        let r=describe("Archive",file,&[file]);
        assert_eq!(r.file,file);assert_eq!(r.provider,"Archive");
        for fact in ["4K","Dolby Vision","IMAX","Extended","Dolby Digital+","7.1","English","HEVC"]{assert!(r.facts.contains(&fact),"{fact}")}
    }
    #[test]fn size_is_not_a_channel(){
        let r=describe("Archive","",&["Local 1080p","Feature.2024.1080p.AAC.mkv • 7.1 GB"]);
        assert_eq!(r.facts,["1080p","AAC"]);assert!(!r.provider.contains("AAC"));
    }
}