//! Profile identity and session admission. A viewer's admitted flag is never
//! serialized. A server-bound lock can only be edited with that account.
use crate::{model::{Data,now},service::Account,storage::{Legacy,Result}};
use ring::pbkdf2;
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use sha2::{Digest,Sha256};
use std::num::NonZeroU32;
use subtle::ConstantTimeEq;
use time::{OffsetDateTime,format_description::well_known::Rfc3339};
pub const COLOURS:[(&str,&str);16]=[
    ("Blue","#1E88E5"),("Coral","#E53935"),("Leaf","#43A047"),("Orange","#FB8C00"),
    ("Violet","#8E24AA"),("Cyan","#00ACC1"),("Ember","#F4511E"),("Indigo","#3949AB"),
    ("Lime","#C0CA33"),("Pink","#D81B60"),("Teal","#00897B"),("Purple","#5E35B1"),
    ("Green","#7CB342"),("Sky","#039BE5"),("Gold","#FFB300"),("Brown","#6D4C41")];
const LINK:&str="Sign in to this profile’s original Kinno server to check the PIN.";
const REQUIRED:&str="Use four digits for your PIN.";
const ITERATIONS:NonZeroU32=NonZeroU32::new(600_000).unwrap();
#[derive(Clone,Default,Serialize,Deserialize,PartialEq)]
#[serde(default)]
pub struct Identity{
    pub colour:String,pub avatar_url:String,pub avatar_id:String,pub background_url:String,pub background_id:String,
    pub owner:String,pub server:String,pub revision:String,pub remote_id:String,pub managed:bool,
    /// Populated only by an authenticated profile directory. A migrated or
    /// locally created viewer has no authority to address a server slot.
    #[serde(default,skip_serializing_if="Option::is_none")] pub remote_index:Option<u8>,
    #[serde(default,skip_serializing_if="String::is_empty")] pub created_at:String,
    salt:String,verifier:Vec<u8>,legacy:Option<LegacyPin>,failures:u8,pub until:u64,
}
#[derive(Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
struct LegacyPin{salt:String,digest:String,#[serde(default)]profile_updated_at:String}
fn text(v:&Value,k:&str)->String{v[k].as_str().unwrap_or_default().to_owned()}
pub(crate) fn timestamp(value:&str)->Result<u64>{
    if value.is_empty(){return Ok(0)}
    let t=OffsetDateTime::parse(value,&Rfc3339).map_err(|_|"The saved profile lock has an invalid date. Check the original profile.")?;
    Ok((t.unix_timestamp_nanos()/1_000_000).max(0)as u64)
}
impl Identity{
    pub fn new(slot:u8)->Self{Self{colour:COLOURS[(slot.saturating_sub(1)as usize*3)%16].1.into(),..Default::default()}}
    pub fn import(root:&Value,record:&Value,slot:u8,locked:bool,legacy:&Legacy)->Result<Self>{
        let mut identity=Self::new(slot);
        let colour=text(record,"avatar_color_hex");
        if !colour.is_empty(){identity.colour=colour}
        identity.owner=text(record,"user_id");
        let owner=text(root,"userId");
        if identity.owner.is_empty(){identity.owner=owner}
        else if !owner.is_empty()&&owner!=identity.owner{return Err("This profile belongs to another account. Check the copied data.".into())}
        identity.remote_id=text(record,"id");
        identity.managed=locked||!identity.owner.is_empty();
        identity.avatar_url=text(record,"avatar_url");identity.avatar_id=text(record,"avatar_id");
        identity.background_url=text(record,"profile_background_url");identity.background_id=text(record,"profile_background_id");
        identity.revision=text(record,"updated_at");
        identity.until=timestamp(&text(record,"pin_locked_until"))?;
        if let Some(settings)=legacy.get("server_configuration").filter(|s|s.get("custom_enabled").is_some_and(|v|v=="true")){
            if let Some(base)=settings.get("backend_url").and_then(|s|crate::net::endpoint(s).ok()){
                identity.server=base.as_str().trim_end_matches('/').to_owned()
            }
        }
        if locked{
            identity.legacy=legacy.get("nuvio_profile_pin_cache").and_then(|v|v.get(&format!("profile_pin_{slot}")))
                .and_then(|s|serde_json::from_str::<LegacyPin>(s).ok()).filter(|old|{
                    !old.salt.is_empty()&&old.salt.len()<=256&&old.digest.len()==64&&
                    (old.profile_updated_at.is_empty()||identity.revision.is_empty()||old.profile_updated_at==identity.revision)
                });
        }
        Ok(identity)
    }
    pub fn has_cache(&self)->bool{!self.verifier.is_empty()||self.legacy.is_some()}
    pub fn wait(&self)->u64{self.until.saturating_sub(now()).div_ceil(1000)}
    fn check_local(&self,slot:u8,pin:&str)->Result<bool>{
        if !self.verifier.is_empty(){
            if self.verifier.len()!=32||self.salt.is_empty(){return Err(LINK.into())}
            return Ok(pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256,ITERATIONS,self.salt.as_bytes(),pin.as_bytes(),&self.verifier).is_ok())
        }
        let old=self.legacy.as_ref().ok_or(LINK)?;
        // Match the reference only to verify an explicitly entered PIN.
        let digest=format!("{:x}",Sha256::digest(format!("profile:{slot}:{}:{pin}",old.salt)));
        Ok(bool::from(digest.as_bytes().ct_eq(old.digest.as_bytes())))
    }
    fn remember(&mut self,pin:&str)->Result<()>{
        let salt=crate::instance::nonce().map_err(|_|if cfg!(windows) { "Windows couldn't create the profile lock." } else { "Kinno couldn't create the profile lock." })?;
        let mut result=vec![0;32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256,ITERATIONS,salt.as_bytes(),pin.as_bytes(),&mut result);
        self.salt=salt;self.verifier=result;self.legacy=None;Ok(())
    }
    pub fn accepts(&self,a:&Account)->bool{
        self.managed&&!self.owner.is_empty()&&!self.server.is_empty()&&self.owner==a.user&&self.server==a.base
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Intent{Unlock,Save,Remove,Recover}
pub struct Check{
    pub slot:u8,pub identity:Identity,pub intent:Intent,pub locked:bool,
    pub pin:String,pub new_pin:String,pub account:Option<Account>,
}
pub struct Decision{
    slot:u8,prior:Identity,after:Identity,allowed:bool,locked:bool,intent:Intent,
    renewed:Option<Account>,
}
fn digits(pin:&str)->Result<()>{
    if pin.len()!=4||!pin.bytes().all(|d|d.is_ascii_digit()){Err(REQUIRED.into())}else{Ok(())}
}
impl Check{
    pub fn run(self,agent:&ureq::Agent)->Result<Decision>{
        let Self{slot,identity:mut id,intent,locked,pin,new_pin,account}=self;
        if id.remote_index.is_some(){return Err("Open your Kinno profile to verify it online.".into())}
        if id.wait()>0{return Err("Wait before trying this profile again.".into())}
        if locked&&intent!=Intent::Recover{digits(&pin)?}
        if intent==Intent::Save{digits(&new_pin)?}
        if !locked&&intent!=Intent::Save{return Err("This lock has changed. Open the profile again.".into())}
        let prior=id.clone();let mut renewed=None;
        let mut account=account.filter(|a|id.accepts(a));
        if let Some(a)=&mut account&&a.expires_soon(){*a=a.renew(agent)?;renewed=Some(a.clone())}
        if id.managed&&intent!=Intent::Unlock&&account.is_none(){return Err(LINK.into())}
        let mut delay=0;
        let allowed=if let Some(a)=&account{
            let mut data=json!({"p_profile_id":slot});
            let method=match intent{
                Intent::Unlock=>{data["p_pin"]=json!(pin);"verify_profile_pin"}
                Intent::Remove=>{data["p_current_pin"]=json!(pin);"clear_profile_pin"}
                Intent::Recover=>{
                    if pin.is_empty(){return Err("Enter the account password.".into())}
                    data["p_account_password"]=json!(pin);"clear_profile_pin_with_account_password"
                }
                Intent::Save=>{
                    if locked{data["p_current_pin"]=json!(pin)}
                    data["p_pin"]=json!(new_pin);"set_profile_pin"
                }
            };
            let value=a.rpc(agent,method,data)?;
            let value=value.as_array().and_then(|list|list.first()).unwrap_or(&value);
            if intent==Intent::Unlock{
                if value["unlocked"]==true{renewed=Some(a.clone())}
                delay=value["retry_after_seconds"].as_u64().unwrap_or_default();
                value["unlocked"].as_bool().ok_or("Unexpected PIN response. The profile remains locked.")?
            }else if value==false||value["success"]==false||value["unlocked"]==false{false}
            else if value.is_null()||value==true||value["success"]==true||value["unlocked"]==true{true}
            else{return Err("Unexpected account response. Check your profile before trying again.".into())}
        }else{
            if intent==Intent::Recover{return Err(LINK.into())}
            !locked||id.check_local(slot,&pin)?
        };
        let mut stays_locked=locked;
        if allowed{
            id.failures=0;id.until=0;
            match intent{
                Intent::Save=>{id.remember(&new_pin)?;stays_locked=true}
                Intent::Unlock=>if id.legacy.is_some()||account.is_some(){id.remember(&pin)?},
                Intent::Recover|Intent::Remove=>{stays_locked=false;id.verifier.clear();id.salt.clear();id.legacy=None}
            }
        }else{
            if account.is_some()&&intent==Intent::Unlock{id.legacy=None;id.verifier.clear();id.salt.clear();}
            id.failures=id.failures.saturating_add(1);
            if id.failures>=5{delay=delay.max(30);id.failures=0}
            id.until=now().saturating_add(delay.saturating_mul(1000));
        }
        Ok(Decision{slot,prior,after:id,allowed,locked:stays_locked,intent,renewed})
    }
}
impl Decision{
    /// Commit denials as well as successes so a restart preserves backoff.
    pub fn apply(self,d:&mut Data)->Result<bool>{
        let target=d.profiles.iter_mut().find(|p|p.slot==self.slot&&p.identity==self.prior)
            .ok_or("The viewer has changed. Choose a profile again.")?;
        if self.intent!=Intent::Unlock&&self.intent!=Intent::Recover&&(target.slot!=d.active_slot||target.needs_pin()){
            return Err("Open this profile before changing its lock.".into())
        }
        target.identity=self.after;
        if let Some(a)=self.renewed{target.account=Some(a)}
        if self.allowed{
            target.locked=self.locked;target.admitted=self.locked;
            if matches!(self.intent,Intent::Unlock|Intent::Recover){d.switch(self.slot)?}
        }
        Ok(self.allowed)
    }
}
pub fn rename(d:&mut Data,name:&str,colour:&str,reset:bool)->Result<()>{
    let name=name.trim();
    if d.active().needs_pin(){return Err("Unlock this profile first.".into())}
    if name.is_empty()||name.chars().count()>40||name.chars().any(char::is_control){return Err("Enter a name with 1 to 40 characters.".into())}
    if d.profiles.iter().any(|p|p.slot!=d.active_slot&&p.name.to_lowercase()==name.to_lowercase()){return Err("That profile name is in use.".into())}
    let p=d.active_mut();p.name=name.to_owned();
    if COLOURS.iter().any(|(_,v)|colour==*v){p.identity.colour=colour.into()}
    if reset{p.identity.avatar_url.clear();p.identity.avatar_id.clear()}
    Ok(())
}
pub fn share(d:&mut Data,slot:u8,addons:bool,plugins:bool)->Result<()>{
    if d.active_slot!=1||d.active().needs_pin()||slot==1{return Err("Open the primary profile to change sharing.".into())}
    let p=d.profiles.iter_mut().find(|p|p.slot==slot).ok_or("Profile not found.")?;
    if p.identity.remote_index.is_some(){return Err("Account profiles keep their own sources.".into())}
    if p.inherited_addons!=addons||p.inherited_plugins!=plugins{
        p.fetched.clear();p.hits.clear();p.shelves.clear();
        p.inherited_addons=addons;p.inherited_plugins=plugins;
    }
    Ok(())
}


#[cfg(test)]
mod tests{
    use super::*;
    use crate::{storage::Store,model::Addon};
    #[test]
    fn inheritance_requires_primary_and_preserves_private_configuration(){
        let mut d=Data::default();
        d.active_mut().addons.push(Addon{id:"primary".into(),..Default::default()});
        let other=d.add("Other").unwrap();
        d.profiles[1].addons.push(Addon{id:"private".into(),..Default::default()});
        share(&mut d,other,true,false).unwrap();d.switch(other).unwrap();
        assert_eq!(d.addons()[0].id,"primary");
        assert!(share(&mut d,other,false,false).is_err());
        assert!(d.active_mut().update_addons(vec![]).is_err());
        d.switch(1).unwrap();share(&mut d,other,false,false).unwrap();d.switch(other).unwrap();
        assert_eq!(d.addons()[0].id,"private");
    }
    #[test]
    fn local_lock_follows_session_only_and_rejected_attempts_persist(){
        let dir=tempfile::tempdir().unwrap();
        let mut state=Store::open(dir.path()).unwrap();
        let agent=crate::net::client(3);
        let check=|state:&Store,intent,pin:&str,new_pin:&str|Check{
            identity:state.data().active().identity.clone(),locked:state.data().active().locked,
            slot:1,intent,pin:pin.to_owned(),new_pin:new_pin.to_owned(),account:None
        };
        let code=format!("{:04}",now()%10000);
        let valid=check(&state,Intent::Save,"",&code).run(&agent).unwrap();
        assert!(state.edit(|d|valid.apply(d)).unwrap());
        assert!(state.data().active().admitted);
        assert!(check(&state,Intent::Remove,"x","").run(&agent).is_err());
        drop(state);
        let mut state=Store::open(dir.path()).unwrap();
        assert!(state.data().active().needs_pin());
        let other=if code=="0000"{"0001"}else{"0000"};
        for _ in 0..5{
            let decision=check(&state,Intent::Unlock,other,"").run(&agent).unwrap();
            assert!(!state.edit(|d|decision.apply(d)).unwrap());
        }
        let state=Store::open(dir.path()).unwrap();
        assert!(state.data().active().identity.wait()>0);
        assert!(check(&state,Intent::Unlock,&code,"").run(&agent).is_err());
    }
    #[test]
    fn remote_owner_and_lock_dates_are_validated(){
        let invalid=json!({"user_id":"alpha","pin_locked_until":"not a date"});
        assert!(Identity::import(&json!({}),&invalid,1,true,&Legacy::new()).is_err());
        let profile=json!({"user_id":"alpha","pin_locked_until":"2024-01-01T04:00:00+04:00"});
        assert!(Identity::import(&json!({"userId":"beta"}),&profile,1,true,&Legacy::new()).is_err());
        let id=Identity::import(&json!({}),&profile,1,true,&Legacy::new()).unwrap();
        assert_eq!(id.until,1_704_067_200_000);
        assert!(!id.accepts(&Account::default()));
    }
}

