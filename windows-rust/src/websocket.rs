//! Shared channel protocol. Blocking transport work stays off the UI thread.
use std::{sync::{Arc,mpsc::{sync_channel,SyncSender,Receiver}},thread,time::{Duration,Instant}};
#[cfg(windows)]
mod winhttp;
#[cfg(windows)]
use winhttp::Socket;
#[cfg(any(test, target_os = "macos"))]
mod darwin;
#[cfg(target_os = "macos")]
use darwin::Socket;
use serde_json::{Value,json};
use eframe::egui::Context;
use crate::{net,storage::Result};

const FAILED:&str="The live connection closed. Reconnect to catch up.";
const LIMIT:usize=512*1024;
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