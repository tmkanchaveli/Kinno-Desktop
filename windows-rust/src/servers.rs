//! Jellyfin and Emby connections are local to the active profile. The
//! connection, credential, library selection and identity commit together.
use crate::{model::*,net,providers,storage::{Properties,Result}};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value as V};
use std::{collections::BTreeSet,sync::atomic::AtomicBool};
use url::Url;
mod catalog;
mod playback;
mod relay;
mod negotiation;
pub use negotiation::{Request,Playback,PlayMethod,Track};
mod matching;
#[cfg(test)]
mod negotiation_tests;
pub use matching::Lookup;
pub use catalog::{Item,Page,Projection,apply,apply_detail,order,prune};
pub use playback::{Candidate,Prepared,Report,Reporter,finish_reports};

const BAD:&str="The media server returned incomplete information. Check the address and try again.";
const EXPIRED:&str="Your media server session has expired. Sign in again to reconnect.";
const DENIED:&str="This user cannot access the selected library.";
const REMOVED:&str="This media server is no longer connected to the profile.";
fn text<'a>(v:&'a V,key:&str)->&'a str{v.get(key).and_then(V::as_str).map(str::trim).unwrap_or_default()}
fn required(v:&V,key:&str)->Result<String>{let s=text(v,key);if valid(s){Ok(s.to_string())}else{Err(BAD.into())}}
fn valid(s:&str)->bool{!s.trim().is_empty()&&s.len()<=2048&&!s.chars().any(char::is_control)&&!matches!(s,"."|"..")}
fn name(v:&V,key:&str)->String{
    let s=text(v,key);
    if s.contains("://"){return String::new()}
    s.chars().filter(|c|!c.is_control()).take(256).collect()
}
fn array<'a>(v:&'a V,key:&str)->&'a [V]{v[key].as_array().map_or(&[],Vec::as_slice)}
fn yes()->bool{true}
fn item_type(library:&Library)->&'static str{
    match library.kind.as_str(){"MOVIE"=>"Movie","SERIES"=>"Series","COLLECTION"=>"BoxSet",_=>"Movie,Series"}
}
fn segment(s:&str)->String{url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+',"%20")}
pub fn normalize(raw:&str,kind:&str)->Result<String>{
    let input=raw.trim();
    if input.is_empty(){return Err("Enter your media server address.".into())}
    let url=if input.contains("://"){net::endpoint(input)?}
        else{net::endpoint(&format!("http://{input}")).or_else(|_|net::endpoint(&format!("https://{input}")))?};
    if url.query().is_some(){return Err("Use the server address without a query or token.".into())}
    let mut s=url.as_str().trim_end_matches('/');
    s=s.strip_suffix("/web/index.html").or_else(||s.strip_suffix("/web")).unwrap_or(s).trim_end_matches('/');
    if kind=="emby"&&s.to_ascii_lowercase().ends_with("/emby"){s=&s[..s.len()-5]}
    Ok(s.trim_end_matches('/').to_owned())
}
#[derive(Clone,Default,PartialEq,Serialize,Deserialize)]
pub struct Library{
    pub id:String,pub name:String,pub kind:String,#[serde(default="yes")]pub selected:bool
}
#[derive(Default,Clone,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Connection{
    pub id:String,pub provider_id:String,pub name:String,pub address:String,
    pub remote_server_id:String,pub remote_user_id:String,pub user_name:String,
    credential_ref:String,
    #[serde(default)]pub libraries:Vec<Library>,#[serde(default="yes")]pub enabled:bool,
    #[serde(default)]pub use_catalog_metadata:bool,#[serde(default)]pub import_watch_state:bool,
    #[serde(default)]token:String,#[serde(default)]device:String,
}
pub fn load(p:&mut Profile,legacy:&Properties)->Result<()>{
    let Some(raw)=legacy.get(&format!("profile.{}.connections",p.slot))else{return Ok(())};
    let mut entries=serde_json::from_str::<Vec<Connection>>(raw).map_err(|_|BAD)?;
    let mut seen=BTreeSet::new();
    for c in &mut entries{
        if !valid(&c.id)||c.id.contains([':','|'])||!seen.insert(c.id.clone())||!valid(&c.remote_user_id)||!valid(&c.remote_server_id){return Err(BAD.into())}
        c.token=legacy.get(&format!("credential.{}",c.credential_ref)).cloned().unwrap_or_default();
        // Stable across independent imports. Never use a bearer token or
        // the user’s Windows machine name as a device identifier.
        c.device=format!("kinno-{}-{}",p.slot,c.id);
        if let Ok(addr)=normalize(&c.address,&c.provider_id){c.address=addr}else{c.enabled=false}
    }
    p.servers=entries;Ok(())
}
pub fn find<'a>(p:&'a Profile,id:&str)->Option<&'a Connection>{p.servers.iter().find(|s|s.id==id)}
pub fn connected(p:&Profile)->impl Iterator<Item=&Connection>{
    p.servers.iter().filter(|s|s.enabled&&s.usable()&&s.libraries.iter().any(|l|l.selected))
}
pub fn set(d:&mut Data,old:Option<&Connection>,mut next:Option<Connection>)->Result<()>{
    let p=d.active_mut();
    let same=|s:&Connection|next.as_ref().is_some_and(|v|s.provider_id==v.provider_id&&s.remote_server_id==v.remote_server_id&&s.remote_user_id==v.remote_user_id);
    let existing=if let Some(old)=old{
        if next.is_some()&&!same(old){return Err("That login belongs to another user or server. Add it separately.".into())}
        Some(p.servers.iter().position(|s|s==old).ok_or(REMOVED)?)
    }else{p.servers.iter().position(same)};
    if let Some(i)=existing{
        let before=&p.servers[i];
        if let Some(v)=next.as_mut(){
            if old.is_none(){return Err("This server is already connected. Choose Sign in again on the existing connection.".into())}
            v.id.clone_from(&before.id)
        }
        let owner=before.row_source();
        if next.as_ref().is_none_or(|s|s.address!=before.address||!s.enabled){
            p.shelves.retain(|s|s.source!=owner);
        }
        if next.is_none(){
            p.server_marks.retain(|key,_|Item::parse(key).is_none_or(|t|t.connection!=before.id));
        }
        if let Some(v)=next{p.servers[i]=v}else{p.servers.remove(i);}
        p.fetched.clear();p.hits.clear();
    }else if let Some(v)=next{
        if p.servers.len()>=48{return Err("Remove an unused media server before adding another.".into())}
        p.servers.push(v)
    }
    providers::order(d);Ok(())
}
enum Method{Get,Post(V),Delete}
impl Connection{
    pub fn provider(&self)->&str{match self.provider_id.as_str(){"jellyfin"=>"Jellyfin","emby"=>"Emby",_=>"Other server"}}
    pub fn usable(&self)->bool{
        matches!(self.provider_id.as_str(),"jellyfin"|"emby")&&!self.token.is_empty()&&!self.device.is_empty()&&self.auth().is_ok()
    }
    pub fn selected(&self)->usize{self.libraries.iter().filter(|l|l.selected).count()}
    fn emby(&self)->bool{self.provider_id=="emby"}
    fn root(&self)->String{if self.emby(){format!("{}/emby",self.address)}else{self.address.clone()}}
    fn url(&self,route:&str)->Result<Url>{
        if !route.starts_with('/')||route.starts_with("//"){return Err(BAD.into())}
        let u=net::endpoint(&format!("{}{route}",self.root()))?;
        self.check_origin(&u)?;
        Ok(u)
    }
    fn check_origin(&self,u:&Url)->Result<()>{
        let root=net::endpoint(&self.root())?;
        let prefix=format!("{}/",root.path().trim_end_matches('/'));
        if u.origin()!=root.origin() || !u.path().starts_with(&prefix) || root.query().is_some()
            || (!self.token.is_empty() && (u.path().contains(&self.token)||u.query_pairs().any(|(_,v)|v.as_ref()==self.token))) {
            return Err(BAD.into())
        }
        Ok(())
    }
    fn auth(&self)->Result<(&'static str,String)>{
        fn clean(s:&str)->bool{s.len()<=8192&&s.bytes().all(|c|c.is_ascii_graphic()&&!matches!(c,b'"'|b'\\'|b','))}
        if !clean(&self.device)||!clean(&self.token){return Err(BAD.into())}
        let mut value=format!(r#"MediaBrowser Client="Kinno", Device="{}", DeviceId="{}", Version="{}""#,crate::SYSTEM_NAME,self.device,env!("CARGO_PKG_VERSION"));
        if !self.token.is_empty(){value.push_str(&format!(", Token=\"{}\"",self.token))}
        Ok((if self.emby(){"X-Emby-Authorization"}else{"Authorization"},value))
    }
    fn request(&self,agent:&ureq::Agent,url:Url,method:Method)->Result<V>{
        if agent.config().max_redirects()!=0{return Err("Use a media server connection without redirects.".into())}
        self.check_origin(&url)?;
        let (k,v)=self.auth()?;
        let mut res=match method{
            Method::Get=>agent.get(url.as_str()).header(k,v).header("Accept","application/json").call(),
            Method::Post(body)=>agent.post(url.as_str()).header(k,v).header("Accept","application/json").send_json(&body),
            Method::Delete=>agent.delete(url.as_str()).header(k,v).call(),
        }.map_err(net::failure)?;
        match res.status().as_u16(){
            401=>return Err(if self.token.is_empty(){"Sign-in failed. Check your username and password."}else{EXPIRED}.into()),
            403=>return Err(DENIED.into()),
            204=>return Ok(V::Null),
            status=>net::status(status)?
        }
        let bytes=res.body_mut().with_config().limit(12*1024*1024).read_to_vec().map_err(|_|BAD)?;
        if bytes.is_empty(){return Ok(V::Null)}
        serde_json::from_slice(&bytes).map_err(|_|BAD.into())
    }
    fn user_url(&self,path:&str)->Result<Url>{
        if self.emby(){
            self.url(&format!("/Users/{}{}",segment(&self.remote_user_id),path))
        }else{
            let mut url=self.url(path)?;
            url.query_pairs_mut().append_pair("userId",&self.remote_user_id);
            Ok(url)
        }
    }
    pub fn sign_in(agent:&ureq::Agent,active:&AtomicBool,provider:&str,raw:&str,user:&str,pass:&str,old:Option<&Self>)->Result<Self>{
        crate::tasks::check(active)?;
        if !matches!(provider,"jellyfin"|"emby"){return Err("Choose Jellyfin or Emby.".into())}
        if old.is_some_and(|s|s.provider_id!=provider){return Err(REMOVED.into())}
        if !valid(user)||pass.len()>4096{return Err("Check the username and password.".into())}
        let mut c=Self{
            provider_id:provider.into(),address:normalize(raw,provider)?,enabled:true,device:if let Some(s)=old{s.device.clone()}else{crate::sets::uid()?},
            id:if let Some(s)=old{s.id.clone()}else{format!("c{}",&crate::sets::uid()?.replace('-', "")[..15])},
            credential_ref:format!("k{}",&crate::sets::uid()?.replace('-', "")[..15]),..Default::default()
        };
        let info=c.request(agent,c.url("/System/Info/Public")?,Method::Get)?;
        let product=text(&info,"ProductName").to_ascii_lowercase();
        let mut version=text(&info,"Version").split('.').take(2).filter_map(|v|v.parse::<u32>().ok());
        let version=(version.next().unwrap_or(0),version.next().unwrap_or(0));
        if c.emby()&&(version<(4,7)||product.contains("jellyfin"))||!c.emby()&&(version<(10,9)||product.contains("emby")){
            return Err("Check the server type. Use Jellyfin 10.9 or later, or Emby 4.7 or later.".into())
        }
        c.remote_server_id=required(&info,"Id")?;
        if old.is_some_and(|s|s.remote_server_id!=c.remote_server_id){return Err("This address belongs to a different server.".into())}
        c.name=name(&info,"ServerName");
        if c.name.is_empty(){c.name=c.url("/")?.host_str().unwrap_or(c.provider()).into()}
        crate::tasks::check(active)?;
        let result=c.request(agent,c.url("/Users/AuthenticateByName")?,Method::Post(json!({"Username":user.trim(),"Pw":pass})))?;
        if !text(&result,"ServerId").is_empty()&&text(&result,"ServerId")!=c.remote_server_id{return Err(BAD.into())}
        c.remote_user_id=required(&result["User"],"Id")?;
        c.user_name=name(&result["User"],"Name");
        if c.user_name.is_empty(){c.user_name=user.trim().to_owned()}
        c.token=required(&result,"AccessToken")?;
        if let Some(before)=old{
            if c.remote_user_id!=before.remote_user_id{return Err("Choose the same user to reconnect. Add other users separately.".into())}
            c.libraries.clone_from(&before.libraries);
            c.use_catalog_metadata=before.use_catalog_metadata;c.import_watch_state=before.import_watch_state;
        }
        crate::tasks::check(active)?;
        c.refresh(agent)?;
        crate::tasks::check(active)?;
        Ok(c)
    }
    pub fn refresh(&mut self,agent:&ureq::Agent)->Result<()>{
        if !self.usable(){return Err(EXPIRED.into())}
        let data=self.request(agent,self.user_url(if self.emby(){"/Views"}else{"/UserViews"})?,Method::Get)?;
        let raw=data["Items"].as_array().ok_or(BAD)?;
        if raw.len()>1024{return Err(BAD.into())}
        let mut list=Vec::new();let mut ids=BTreeSet::new();
        for item in raw{
            let kind=match text(item,"CollectionType").to_ascii_lowercase().as_str(){
                "movies"=>"MOVIE","tvshows"=>"SERIES","boxsets"=>"COLLECTION",""|"mixed" if text(item,"Type").eq_ignore_ascii_case("CollectionFolder")=>"MIXED",
                _=>continue
            };
            let id=required(item,"Id")?;
            if !ids.insert(id.clone())||id=="resume"{return Err(BAD.into())}
            let selected=self.libraries.iter().find(|v|v.id==id).is_none_or(|v|v.selected);
            list.push(Library{id,name:required(item,"Name")?,kind:kind.into(),selected})
        }
        self.libraries=list;Ok(())
    }
    pub fn logout(&self,agent:&ureq::Agent)->Result<()>{
        if self.usable(){self.request(agent,self.url("/Sessions/Logout")?,Method::Post(json!({})))?;}
        Ok(())
    }
    pub fn played(&self,agent:&ureq::Agent,item:&str,played:bool)->Result<()>{
        if !self.enabled||!self.usable(){return Err(REMOVED.into())}
        if !self.safe_id(item){return Err(BAD.into())}
        let path=if self.emby(){"/PlayedItems"}else{"/UserPlayedItems"};
        let url=self.user_url(&format!("{path}/{}",segment(item)))?;
        self.request(agent,url,if played{Method::Post(json!({}))}else{Method::Delete})?;Ok(())
    }
    pub fn row_source(&self)->String{format!("server-{}",self.id)}
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn connection_migration_and_owner(){
        let mut legacy=Properties::new();
        legacy.insert("profile.1.connections".into(),json!([{
            "id":"c99","credentialRef":"k99","name":"Study","remoteUserId":"1","userName":"First",
            "address":"https://m.invalid/base/emby/web","providerId":"emby","remoteServerId":"r",
            "libraries":[{"id":"TV","name":"Series","kind":"SERIES"},{"id":"Film","name":"Film","kind":"MOVIE","selected":false}]
        }]).to_string());
        let mut d=Data::default();load(d.active_mut(),&legacy).unwrap();
        assert!(!d.active().servers[0].usable());
        legacy.insert("credential.k99".into(),"test-fixture".into());
        load(d.active_mut(),&legacy).unwrap();
        let c=d.active().servers[0].clone();
        assert!(c.usable());assert_eq!(c.selected(),1);
        assert_eq!(c.root(),"https://m.invalid/base/emby");
        providers::order(&mut d);
        let rows=&d.active().shelves;
        assert_eq!(rows.len(),2);assert_eq!(rows[1].id,"server:c99:TV");
        let mut changed=c.clone();changed.remote_user_id="other".into();
        assert!(set(&mut d,Some(&c),Some(changed)).is_err());
        d.profiles.push(Profile::new(2,"Second"));d.switch(2).unwrap();load(d.active_mut(),&legacy).unwrap();
        assert!(d.active().servers.is_empty());d.switch(1).unwrap();
        assert!(d.active().servers==[c.clone()]);
        load(d.active_mut(),&legacy).unwrap();assert!(d.active().servers==[c.clone()]);
        set(&mut d,Some(&c),None).unwrap();assert!(d.active().shelves.is_empty());
    }
    #[test]fn compatible_ids_and_safe_addresses(){
        let t=Item{id:"a:1%3A#b".into(),connection:"c3".into(),..Default::default()};
        assert_eq!(t.encode(),"srv1:c3:a%3A1%253A#b");
        assert!(Item::parse(&t.encode()).as_ref()==Some(&t));
        assert!(Item::parse("srv1::x").is_none());assert!(Item::parse("srv1:a:x:z").is_none());
        assert_eq!(normalize("127.0.0.1:8096/web/index.html","jellyfin").unwrap(),"http://127.0.0.1:8096");
        for value in ["https://host.invalid?debug","https://user@host.invalid","file:///D:/music","http://public.invalid"]{assert!(normalize(value,"emby").is_err())}
    }
}

