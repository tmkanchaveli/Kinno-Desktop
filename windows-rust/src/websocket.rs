//! Synchronous, native Windows WebSocket transport. One sending thread and
//! one receiving thread share an upgraded handle. All WinHTTP calls run off UI.
use std::{ffi::c_void,ptr,sync::{Arc,mpsc::{sync_channel,SyncSender,Receiver}},thread,time::{Duration,Instant}};
use windows_sys::Win32::Networking::WinHttp::*;
use serde_json::{Value,json};
use eframe::egui::Context;
use crate::{net,storage::Result};

const FAILED:&str="The live connection closed. Reconnect to catch up.";
const LIMIT:usize=512*1024;
struct Handle(*mut c_void);
impl Handle{
    fn new(h:*mut c_void)->Result<Self>{if h.is_null(){Err(FAILED.into())}else{Ok(Self(h))}}
}
impl Drop for Handle{
    fn drop(&mut self){
        // SAFETY: a non-null handle is created once and destroyed by its unique owner.
        unsafe{WinHttpCloseHandle(self.0);}
    }
}
struct Socket{ws:Handle,_connection:Handle,_session:Handle}
// SAFETY: WinHTTP handles are usable from worker threads. Only the writer sends
// or shuts down, and only the reader receives. Arc retains all parent handles
// until both workers finish, in child-to-parent field drop order.
unsafe impl Send for Socket{}
unsafe impl Sync for Socket{}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain([0]).collect()}
impl Socket{
    fn open(raw:&str)->Result<Self>{
        let url=net::endpoint(raw)?;
        let domain=wide(url.host_str().ok_or(FAILED)?.trim_matches(['[',']']));
        let port=url.port_or_known_default().ok_or(FAILED)?;
        let path=wide(&url[url::Position::BeforePath..]);
        let flags=if url.scheme()=="https"{WINHTTP_FLAG_SECURE}else{0};
        let access=if net::local(&url){WINHTTP_ACCESS_TYPE_NO_PROXY}else{WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY};
        // SAFETY: buffers and their NUL terminators live through the synchronous
        // calls. No async callback captures stack memory. No cert exceptions.
        unsafe{
            let session=Handle::new(WinHttpOpen(wide("Kinno/Windows").as_ptr(),access,ptr::null(),ptr::null(),0))?;
            if WinHttpSetTimeouts(session.0,5000,6000,5000,12000)==0{return Err(FAILED.into())}
            let connection=Handle::new(WinHttpConnect(session.0,domain.as_ptr(),port,0))?;
            let request=Handle::new(WinHttpOpenRequest(connection.0,wide("GET").as_ptr(),path.as_ptr(),ptr::null(),ptr::null(),ptr::null(),flags))?;
            let disabled=WINHTTP_DISABLE_REDIRECTS|WINHTTP_DISABLE_COOKIES|WINHTTP_DISABLE_AUTHENTICATION;
            if WinHttpSetOption(request.0,WINHTTP_OPTION_DISABLE_FEATURE,(&disabled as *const u32).cast(),4)==0||
              WinHttpSetOption(request.0,WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET,ptr::null(),0)==0||
              WinHttpSendRequest(request.0,ptr::null(),0,ptr::null(),0,0,0)==0||
              WinHttpReceiveResponse(request.0,ptr::null_mut())==0{return Err(FAILED.into())}
            let(mut status,mut len)=(0u32,4u32);
            if WinHttpQueryHeaders(request.0,WINHTTP_QUERY_STATUS_CODE|WINHTTP_QUERY_FLAG_NUMBER,ptr::null(),(&mut status as *mut u32).cast(),&mut len,ptr::null_mut())==0||status!=101{return Err(FAILED.into())}
            let ws=Handle::new(WinHttpWebSocketCompleteUpgrade(request.0,0))?;
            let timeout=2000u32;
            WinHttpSetOption(ws.0,WINHTTP_OPTION_WEB_SOCKET_CLOSE_TIMEOUT,(&timeout as *const u32).cast(),4);
            Ok(Self{ws,_connection:connection,_session:session})
        }
    }
    fn send(&self,value:&Value)->Result<()>{
        let bytes=serde_json::to_vec(value).map_err(|_|FAILED)?;
        if bytes.len()>LIMIT{return Err(FAILED.into())}
        // SAFETY: serialized UTF-8 stays valid throughout the synchronous send.
        if unsafe{WinHttpWebSocketSend(self.ws.0,WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,bytes.as_ptr().cast(),bytes.len()as u32)}!=0{return Err(FAILED.into())}
        Ok(())
    }
    fn read(&self)->Result<Value>{
        let mut buf=[0u8;16384];let mut message=vec![];
        loop{
            let(mut len,mut kind)=(0u32,0);
            // SAFETY: the receive buffer and both output arguments remain
            // exclusively writable. Fragment and total lengths are bounded.
            if unsafe{WinHttpWebSocketReceive(self.ws.0,buf.as_mut_ptr().cast(),buf.len()as u32,&mut len,&mut kind)}!=0||len as usize>buf.len()||message.len()+len as usize>LIMIT{return Err(FAILED.into())}
            message.extend_from_slice(&buf[..len as usize]);
            match kind{
                WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE=>continue,
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE=>return serde_json::from_slice(&message).map_err(|_|FAILED.into()),
                _=>return Err(FAILED.into())
            }
        }
    }
    fn shutdown(&self){
        // SAFETY: called from the sole writer. There is no pending write.
        unsafe{WinHttpWebSocketShutdown(self.ws.0,1000,ptr::null(),0);}
    }
}
pub struct Channel{
    out:SyncSender<Value>,pub incoming:Receiver<Value>,topic:String,
}
impl Channel{
    pub fn connect(ctx:&Context,address:String,topic:String,join:Value)->Self{
        let (out,commands)=sync_channel::<Value>(64);
        let (tx,incoming)=sync_channel::<Value>(100);
        let signal=ctx.clone();let room=topic.clone();
        let _=thread::Builder::new().name("party-channel".into()).spawn(move||{
            let run=||->Result<()>{
                let socket=Arc::new(Socket::open(&address)?);
                socket.send(&json!({"topic":room,"event":"phx_join","payload":join,"ref":"1","join_ref":"1"}))?;
                let read=socket.clone();let wake=signal.clone();
                let (done,closed)=sync_channel::<()>(1);
                let reader=thread::Builder::new().name("party-receive".into()).spawn(move||{
                    let _done=done;
                    while let Ok(next)=read.read(){
                        if tx.try_send(next).is_err(){break}
                        wake.request_repaint()
                    }
                    wake.request_repaint()
                }).map_err(|_|FAILED)?;
                let mut heartbeat=Instant::now();let mut seq=1u64;
                loop{
                    if closed.try_recv().is_err_and(|e|e==std::sync::mpsc::TryRecvError::Disconnected){break}
                    let mut msg=if heartbeat.elapsed()>=Duration::from_secs(15){
                        heartbeat=Instant::now();json!({"topic":"phoenix","event":"heartbeat","payload":{}})
                    }else{match commands.recv_timeout(Duration::from_millis(150)){
                        Ok(msg)=>msg,Err(std::sync::mpsc::RecvTimeoutError::Timeout)=>continue,
                        Err(_)=>{let _=socket.send(&json!({"topic":room,"event":"phx_leave","payload":{},"ref":(seq+1).to_string(),"join_ref":"1"}));break}
                    }};
                    seq+=1;msg["ref"]=Value::from(seq.to_string());
                    if socket.send(&msg).is_err(){break}
                }
                socket.shutdown();
                // A non-responsive peer must not hold up an app close. The reader
                // owns an Arc and can finish independently of this sender.
                if reader.is_finished(){let _=reader.join();}
                Ok(())
            };
            let _=run();signal.request_repaint()
        });
        Self{out,incoming,topic}
    }
    pub fn send(&self,event:&str,payload:Value)->Result<()>{
        self.out.try_send(json!({"topic":self.topic,"event":event,"payload":payload,"join_ref":"1"})).map_err(|_|FAILED.into())
    }
    pub fn broadcast(&self,event:&str,payload:Value)->Result<()>{
        self.send("broadcast",json!({"type":"broadcast","event":event,"payload":payload}))
    }
    pub fn presence(&self,data:Value)->Result<()>{
        self.send("presence",json!({"type":"presence","event":"track","payload":data}))
    }
}