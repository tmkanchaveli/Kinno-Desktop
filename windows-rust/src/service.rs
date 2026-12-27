//! Configured Kinno service. A viewer must opt in and sign in. This module
//! never reads the installed app's credentials or authenticates a guest.
use crate::{instance,net,model::now,storage::Result};
use serde::{Serialize,Deserialize};
use serde_json::{Value,json};
use url::Url;
mod portraits;
mod home_layout;
pub mod viewers;
pub mod addon_preview;
#[derive(Clone,Default,Serialize,Deserialize,PartialEq)]
#[serde(default)]
pub struct Account{
    pub base:String,pub client:String,pub device:String,pub user:String,
    access:String,refresh:String,pub expires:u64,
}
fn token(raw:&Value,key:&str)->Result<String>{
    let s=raw[key].as_str().ok_or("Missing sign-in information.")?;
    if s.is_empty()||s.len()>16384||s.chars().any(char::is_control){return Err("Invalid sign-in response.".into())}
    Ok(s.to_owned())
}
fn host(raw:&str)->Result<Url>{
    let url=net::endpoint(raw.trim())?;
    let test=url.host_str().is_some_and(|s|matches!(s,"127.0.0.1"|"localhost"|"[::1]"));
    if url.query().is_some()||url.scheme()!="https"&&!test{return Err("Use the HTTPS project address without a query.".into())}
    Ok(url)
}
impl Account{
    fn post(&self,agent:&ureq::Agent,path:&str,params:&Value,auth:bool)->Result<Value>{
        let url=net::endpoint(&format!("{}{path}",self.base))?;
        if agent.config().max_redirects()!=0{return Err("Reconnect to your original Kinno server.".into())}
        let req=agent.post(url.as_str()).header("apikey",&self.client);
        let req=if auth{req.header("authorization",format!("Bearer {}",self.access))}else{req};
        let mut res=req.send_json(params).map_err(net::failure)?;
        let status=res.status().as_u16();
        let body=res.body_mut().with_config().limit(4*1024*1024).read_to_vec().map_err(|_|"Incomplete server response.")?;
        if status==204{return Ok(Value::Null)}
        let json=serde_json::from_slice::<Value>(&body);
        if auth&&json.as_ref().is_ok_and(|v|v["code"]=="PGRST202"){return Err("Service method unavailable.".into())}
        if !auth&&matches!(status,400|401|403|422){return Err("Sign-in failed. Check the server and your details.".into())}
        net::status(status)?;
        json.map_err(|_|"Unexpected service response.".into())
    }
    pub fn login(agent:&ureq::Agent,base:&str,client:&str,email:&str,password:&str)->Result<Self>{
        let base=host(base)?.to_string().trim_end_matches('/').to_string();
        let client=client.trim();
        if client.is_empty()||client.len()>4096||client.chars().any(char::is_control)||client.starts_with("sb_secret_"){return Err("Use a public project key.".into())}
        if !email.trim().contains('@')||password.is_empty(){return Err("Enter the account email and password.".into())}
        let mut account=Self{base,client:client.into(),device:device_id()?,..Default::default()};
        let value=account.post(agent,"/auth/v1/token?grant_type=password",&json!({"email":email.trim(),"password":password}),false)?;
        account.update(&value)?;Ok(account)
    }
    fn update(&mut self,v:&Value)->Result<()>{
        let id=token(&v["user"],"id")?;
        if !self.user.is_empty()&&self.user!=id{return Err("The server returned a different account. Sign in again.".into())}
        self.access=token(v,"access_token")?;
        self.refresh=token(v,"refresh_token")?;self.user=id;
        self.expires=now().saturating_add(v["expires_in"].as_u64().unwrap_or(3600).clamp(1,86400)*1000);Ok(())
    }
    pub fn expires_soon(&self)->bool{self.expires<now().saturating_add(60_000)}
    pub fn renew(&self,agent:&ureq::Agent)->Result<Self>{
        let value=self.post(agent,"/auth/v1/token?grant_type=refresh_token",&json!({"refresh_token":self.refresh}),false)?;
        let mut next=self.clone();next.update(&value)?;Ok(next)
    }
    pub fn rpc(&self,agent:&ureq::Agent,function:&str,mut body:Value)->Result<Value>{
        if !function.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'_'){return Err("Unknown operation.".into())}
        let path=format!("/rest/v1/rpc/{function}");
        match self.post(agent,&path,&body,true){
            Err(e)if e=="Service method unavailable."&&body.get("p_profile_index").is_some()&&matches!(function,"watch_party_create"|"watch_party_join")=>{
                if let Some(object)=body.as_object_mut(){object.remove("p_profile_index");}
                self.post(agent,&path,&body,true)
            }
            reply=>reply
        }
    }
    pub fn channel(&self,ctx:&eframe::egui::Context,party:&str,member:&str)->crate::websocket::Channel{
        let address=format!("{}/realtime/v1/websocket?apikey={}&vsn=1.0.0",self.base,crate::providers::segment(&self.client));
        let options=json!({"config":{"private":true,"broadcast":{"self":false,"ack":false},"presence":{"enabled":true,"key":member},"postgres_changes":[]},"access_token":self.access});
        crate::websocket::Channel::connect(ctx,address,format!("realtime:watch-party:{party}"),options)
    }
}
pub fn device_id()->Result<String>{
    use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};
    let error=if cfg!(windows) { "Windows couldn't create a device ID." } else { "Kinno couldn't create a device ID." };
    let mut bytes=URL_SAFE_NO_PAD.decode(instance::nonce().map_err(|_|error)?).map_err(|_|error)?;
    bytes[6]=(bytes[6]&15)|0x40;bytes[8]=(bytes[8]&63)|0x80;
    let hex=bytes.iter().take(16).map(|b|format!("{b:02x}")).collect::<String>();
    Ok(format!("{}-{}-{}-{}-{}",&hex[..8],&hex[8..12],&hex[12..16],&hex[16..20],&hex[20..]))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn origin_and_user_boundaries(){
        assert!(host("http://192.168.1.42").is_err());
        assert!(host("https://example.org/?query").is_err());
        let mut a=Account{user:"a".into(),..Default::default()};
        assert!(a.update(&json!({"user":{"id":"b"}})).is_err());
        assert_eq!(a.user,"a");assert_eq!(device_id().unwrap().len(),36)
    }
}