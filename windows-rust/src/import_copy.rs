//! A video import can be large. Cancellation stays responsive during normal
//! navigation, but on orderly exit we wait for incomplete files to be unlinked.
use eframe::egui::Context;
use kinno_windows::storage::{Importer,PreparedImport,Result};
use std::{cell::RefCell,path::PathBuf,sync::{Arc,atomic::{AtomicBool,Ordering},mpsc::{self,Receiver,TryRecvError}},thread::{Builder,JoinHandle}};

thread_local!{
    static STOPPING:RefCell<Vec<JoinHandle<()>>>=const{RefCell::new(Vec::new())};
}
pub struct CopyJob{
    worker:Option<JoinHandle<()>>,
    reply:Receiver<Result<Option<PreparedImport>>>,
    running:Arc<AtomicBool>
}
impl CopyJob{
    pub fn start(ctx:&Context,reader:Importer,path:PathBuf)->Result<Self>{
        let running=Arc::new(AtomicBool::new(true));
        let (sender,reply)=mpsc::sync_channel(1);
        let token=running.clone();
        let ctx=ctx.clone();
        let worker=Builder::new().name("copy-offline-files".into()).spawn(move||{
            let result=reader.prepare(&path,&token);
            if sender.send(result).is_ok(){ctx.request_repaint()}
        }).map_err(|_|"Couldn’t start the import. Try again.")?;
        Ok(Self{worker:Some(worker),running,reply})
    }
    pub fn take(job:&mut Option<Self>)->Option<Result<Option<PreparedImport>>>{
        let reply=match job.as_ref()?.reply.try_recv(){
            Ok(result)=>result,
            Err(TryRecvError::Empty)=>return None,
            Err(TryRecvError::Disconnected)=>Err("The import stopped. Check the folder and try again.".into()),
        };
        *job=None;
        Some(reply)
    }
    pub fn finish(all:bool){
        STOPPING.with_borrow_mut(|workers|{
            for i in (0..workers.len()).rev(){
                if all||workers[i].is_finished(){let _=workers.swap_remove(i).join();}
            }
        })
    }
}
impl Drop for CopyJob{
    fn drop(&mut self){
        self.running.store(false,Ordering::Release);
        if let Some(worker)=self.worker.take(){STOPPING.with_borrow_mut(|jobs|jobs.push(worker))}
    }
}