//! Shared Windows request limits. Keep raw URLs, bodies and headers out of
//! UI errors, including diagnostics for malformed responses.
use std::{net::IpAddr,time::Duration};
use crate::storage::Result;
use url::{Url,Host};
static ISOLATED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
/// The capture harness may connect only to an explicit loopback fixture.
pub fn isolate(){ISOLATED.store(true,std::sync::atomic::Ordering::Release)}
pub fn isolated()->bool{ISOLATED.load(std::sync::atomic::Ordering::Acquire)}
pub fn endpoint(raw:&str)->Result<Url>{
    let error="Use an HTTPS address or a local server address.";
    if raw.len()>8192||raw.chars().any(char::is_control){return Err(error.into())}
    let url=Url::parse(raw).map_err(|_|error)?;
    if url.host().is_none()||!url.username().is_empty()||url.password().is_some()||url.fragment().is_some(){return Err(error.into())}
    if url.scheme()!="https"&&!(url.scheme()=="http"&&local(&url)){return Err(error.into())}
    if ISOLATED.load(std::sync::atomic::Ordering::Acquire)&&!matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())&&!matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback())&&url.host_str()!=Some("localhost"){return Err("This review requires a loopback server.".into())}
    Ok(url)
}
pub fn local(url:&Url)->bool{
    match url.host(){
        Some(Host::Domain(name))=>name=="localhost"||name.ends_with(".local"),
        Some(Host::Ipv4(ip))=>ip.is_loopback()||ip.is_private(),
        Some(Host::Ipv6(ip))=>ip.is_loopback()||ip.is_unique_local()||matches!(ip.to_canonical(),IpAddr::V4(v4) if v4.is_loopback()||v4.is_private()),
        _=>false
    }
}
#[cfg(windows)]
pub const USER_AGENT: &str = "Kinno/Windows";
#[cfg(target_os = "macos")]
pub const USER_AGENT: &str = "Kinno/macOS";
pub fn client(seconds:u64)->ureq::Agent{
    ureq::Agent::new_with_config(ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(seconds)))
        .timeout_connect(Some(Duration::from_secs(seconds.min(6))))
        .timeout_per_read(Some(Duration::from_secs(seconds.min(12))))
        .max_redirects(0).http_status_as_error(false).user_agent(crate::net::USER_AGENT).build())
}
pub fn status(code:u16)->Result<()>{
    match code{
        200..=299=>Ok(()),
        401|403=>Err("Access denied. Check the account or reconnect this service.".into()),
        404=>Err("The provider could not find this item.".into()),
        429=>Err("This service is busy. Try again later.".into()),
        300..=399=>Err("The server redirected the request. Check its address.".into()),
        _=>Err(format!("The service returned HTTP {code}. Try again."))
    }
}
pub fn failure(e:ureq::Error)->String{
    match e{ureq::Error::Timeout(_)=>"The service took too long. Try again.",_=>"Can't reach the service. Check your connection and try again."}.into()
}
pub fn bytes(agent:&ureq::Agent,url:&Url,limit:u64)->Result<Vec<u8>>{
    let mut res=agent.get(url.as_str()).call().map_err(failure)?;
    status(res.status().as_u16())?;
    res.body_mut().with_config().limit(limit).read_to_vec().map_err(|_|"The response is incomplete or too large.".into())
}
pub fn json(agent:&ureq::Agent,url:&Url)->Result<serde_json::Value>{
    serde_json::from_slice(&bytes(agent,url,8*1024*1024)?).map_err(|_|"This provider returned invalid data.".into())
}
