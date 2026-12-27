//! A small shared pool. Replacing a ticket cancels queued work and also
//! disconnects any in-flight reply from its old route and profile.
use std::sync::{Arc,Mutex,mpsc::{sync_channel,Receiver,SyncSender,TryRecvError},atomic::{AtomicBool,Ordering}};
use crate::{net,storage::Result};
use eframe::egui::Context;

pub type Work = Box<dyn FnOnce(&ureq::Agent)+Send>;
#[derive(Clone)]
pub struct Pool{queue:SyncSender<Work>}
impl Pool{
    pub fn start()->Self{
        let (queue,next)=sync_channel::<Work>(40);
        let next=Arc::new(Mutex::new(next));
        for i in 0..5{
            let next=next.clone();
            let _=std::thread::Builder::new().name(format!("catalog-{i}")).spawn(move||{
                let agent=net::client(14);
                loop{
                    let task=next.lock().expect("work queue").recv();
                    match task{Ok(f)=>f(&agent),Err(_)=>break}
                }
            });
        }
        Self{queue}
    }
    pub fn submit<T:Send+'static>(&self,ctx:&Context,f:impl FnOnce(&ureq::Agent,&AtomicBool)->Result<T>+Send+'static)->Ticket<T>{
        let (tx,rx)=sync_channel(1);
        let signal=ctx.clone();
        let alive=Arc::new(AtomicBool::new(true));let token=alive.clone();
        let failed=self.queue.try_send(Box::new(move|agent|{
            if !token.load(Ordering::Acquire){return}
            let reply=f(agent,&token);
            if tx.send(reply).is_ok(){signal.request_repaint()}
        })).is_err();
        Ticket{rx,alive,failed}
    }
}
pub struct Ticket<T>{rx:Receiver<Result<T>>,alive:Arc<AtomicBool>,failed:bool}
impl<T> Ticket<T>{
    pub fn take(task:&mut Option<Self>)->Option<Result<T>>{
        let next=task.as_ref()?.poll()?;
        *task=None;
        Some(next)
    }
    /// Poll a ticket held inside an application state enum.
    pub fn poll(&self)->Option<Result<T>>{
        let next=match self.rx.try_recv(){
            Ok(data)=>data,
            Err(TryRecvError::Empty)=>return None,
            Err(TryRecvError::Disconnected)=>Err(if self.failed{"Several tasks are waiting. Try again shortly."}else{"The task stopped unexpectedly. Try again."}.into())
        };
        Some(next)
    }
}
impl<T> Drop for Ticket<T>{
    fn drop(&mut self){self.alive.store(false,Ordering::Release)}
}
pub fn check(alive:&AtomicBool)->Result<()>{
    if alive.load(Ordering::Acquire){Ok(())}else{Err("Cancelled.".into())}
}
