//! One bounded work queue and texture budget per active profile.
use std::{collections::{HashMap,HashSet},sync::{Arc,Condvar,Mutex,mpsc},time::{Duration,Instant},path::{Path,PathBuf}};
use eframe::egui::*;
use kinno_windows::{net,theme::*};
mod frames;
mod cache;
#[cfg(test)]
mod tests;
use frames::Frames;
struct Entry{ambient:Option<TextureHandle>,transparent:bool,tex:Frames<TextureHandle>,dominant:Option<Color32>,used:u64,loaded:Instant,playing:Option<(u64,Instant)>,bytes:usize}
type Reply=(String,Option<Frames<ColorImage>>,Option<ColorImage>);
type WriteBack=(PathBuf,Vec<u8>,u64);
// Overlap slow downloads without accepting more work from a departing grid.
// Pending includes requests in the queue, on workers and awaiting upload.
const WORKERS:usize=6;
const MAX_PENDING:usize=8;

// Bound full-resolution image allocations even while changing viewers.
const MAX_DECODES:usize=4;
static DECODING:Mutex<usize>=Mutex::new(0);
static AVAILABLE:Condvar=Condvar::new();
struct DecodePermit;
impl DecodePermit{
    fn acquire()->Self{
        let count=DECODING.lock().expect("art decoders");
        let mut count=AVAILABLE.wait_while(count,|n|*n>=MAX_DECODES).expect("art decoders");
        *count+=1;
        Self
    }
}
impl Drop for DecodePermit{
    fn drop(&mut self){
        *DECODING.lock().expect("art decoders")-=1;
        AVAILABLE.notify_one();
    }
}
pub struct Art{
    entries:HashMap<String,Entry>,pending:HashSet<String>,
    jobs:mpsc::SyncSender<String>,rx:mpsc::Receiver<Reply>,clock:u64,total:usize
}
impl Art{
    pub fn new(ctx:&Context,store:&kinno_windows::storage::Store)->Self{
        let cache=Arc::new(cache::Cache::new(store.root(),store.data().active()));
        let (jobs,next)=mpsc::sync_channel::<String>(MAX_PENDING);
        let (done,rx)=mpsc::sync_channel(4);
        let next=Arc::new(Mutex::new(next));
        for i in 0..WORKERS{
            let cache=cache.clone();
            let (jobs,out,signal)=(next.clone(),done.clone(),ctx.clone());
            let _=std::thread::Builder::new().name(format!("art-{i}")).spawn(move||{
                let agent=net::client(8);
                loop{
                    let task=jobs.lock().expect("art queue").recv();
                    let Ok(name)=task else{return};
                    let (image,save)=match read(&agent,&name,Some(&cache)){
                        Some((image,save))=>(Some(image),save),
                        None=>(None,None)
                    };
                    let ambient=if name.starts_with("card:"){None}else{
                        image.as_ref().and_then(Frames::first).and_then(frames::ambient)
                    };
                    if out.send((name,image,ambient)).is_err(){break}
                    signal.request_repaint();
                    // Cache maintenance can scan the entire directory. Let the
                    // first painted frame proceed before paying that cost.
                    if let Some((path,bytes,age))=save{cache.save(&path,&bytes,age)}
                }
            });
        }
        Self{entries:HashMap::new(),pending:HashSet::new(),jobs,rx,clock:0,total:0}
    }
    pub fn drain(&mut self,ctx:&Context){
        self.clock+=1;
        for (key,image,ambient) in self.rx.try_iter().take(6){
            self.pending.remove(&key);
            let image=image.unwrap_or_default();
            let size=image.bytes()+ambient.as_ref().map_or(0,|v|v.pixels.len()*4);
            let ambient=ambient.map(|v|ctx.load_texture("Backdrop",v,TextureOptions::LINEAR));
            let dominant=image.first().and_then(frames::dominant);
            let transparent=image.first().is_some_and(|im|im.pixels.iter().step_by((im.pixels.len()/192).max(1)).any(|c|c.a()<40));
            let texture=image.upload(ctx);
            self.total+=size;
            self.entries.insert(key,Entry{ambient,transparent,tex:texture,dominant,used:self.clock,loaded:Instant::now(),playing:None,bytes:size});
        }
        while self.total>72*1024*1024||self.entries.len()>140{
            let oldest=self.entries.iter().min_by_key(|(_,e)|e.used).map(|(k,_)|k.clone()).unwrap();
            self.total-=self.entries.remove(&oldest).unwrap().bytes;
        }
    }
    pub fn load(&mut self,key:&str)->Option<TextureHandle>{
        if key.is_empty(){return None}
        if let Some(entry)=self.entries.get_mut(key){
            entry.used=self.clock;
            if entry.tex.first().is_some()||entry.loaded.elapsed()<Duration::from_secs(45){return entry.tex.first().cloned()}
            self.entries.remove(key);
        }
        if self.pending.len()<MAX_PENDING&&!self.pending.contains(key)&&self.jobs.try_send(key.to_owned()).is_ok(){
            self.pending.insert(key.to_owned());
        }
        None
    }
    // Warming leaves a worker free for visible cards and never pins textures.
    pub fn prepare_card(&mut self,t:&kinno_windows::model::Title,logo:bool){
        let url=kinno_windows::home_preferences::card(t,true,logo).image.unwrap_or(&t.art);
        self.prepare(url,2);
    }
    pub fn can_prepare(&self,limit:usize)->bool{
        self.pending.len()<limit&&self.total<68*1024*1024&&self.entries.len()<135
    }
    pub fn prepare(&mut self,url:&str,limit:usize){
        if !self.can_prepare(limit){return}
        if url.is_empty(){return}
        let key=format!("card:{url}");
        if !self.entries.contains_key(&key){self.load(&key);}
    }
    pub fn title_logo(&mut self,key:&str)->Option<TextureHandle>{
        let tex=self.load(key)?;
        self.entries.get(key)?.transparent.then_some(tex)
    }
    pub fn ambient(&self,p:&Painter,area:Rect,key:&str){
        if let Some(tex)=self.entries.get(key).and_then(|entry|entry.ambient.as_ref()){
            let mut wash=p.clone();
            wash.multiply_opacity(if kinno_windows::focus::contrast(){0.05}else{0.26});
            cover(&wash,tex,area,0);
        }
    }
    pub fn dominant(&mut self,key:&str)->Option<Color32>{
        let _=self.load(key)?;
        self.entries.get(key)?.dominant
    }
    // A hero and a card can use the same URL. Cache them independently
    // so a whole shelf never has to compete for hero-sized textures.
    pub fn card_failed(&self,key:&str)->bool{
        self.failed(&format!("card:{key}"))
    }
    pub fn frame(&mut self,ctx:&Context,key:&str,animate:bool)->Option<TextureHandle>{
        if key.is_empty(){return None}
        let card=format!("card:{key}");
        let still=self.load(&card)?;
        if animate{
            let entry=self.entries.get_mut(&card)?;
            // A finite animation may have been cached long before hover.
            // Start on the first painted frame, restart after leaving the card.
            let (last,start)=entry.playing.get_or_insert_with(||(self.clock,Instant::now()));
            if *last+1<self.clock{*start=Instant::now()}
            *last=self.clock;
            if let Some((texture,wait))=entry.tex.at(start.elapsed()){
                if let Some(wait)=wait{ctx.request_repaint_after(wait)}
                return Some(texture.clone())
            }
        }
        Some(still)
    }
    pub fn failed(&self,key:&str)->bool{
        self.entries.get(key).is_some_and(|e|e.tex.first().is_none()&&e.loaded.elapsed()<Duration::from_secs(45))
    }
    pub fn hero(&mut self,p:&Painter,r:Rect,t:&kinno_windows::model::Title){
        if !r.intersects(p.clip_rect()){return}
        for key in kinno_windows::home_preferences::hero_images(t){
            if self.failed(key){continue}
            self.paint(p,r,key,&t.name,0);
            return
        }
        p.rect_filled(r,0,BG);
    }
    pub fn stats(&self)->(usize,usize,usize){(self.entries.len(),self.pending.len(),self.total)}
    pub fn paint(&mut self,p:&Painter,r:Rect,key:&str,name:&str,radius:u8){
        if !r.intersects(p.clip_rect()){return}
        if let Some(tex)=self.load(key){
            if radius==0&&p.ctx().style().animation_time>0.{
                let opacity=(self.entries[key].loaded.elapsed().as_secs_f32()/0.20).min(1.);
                if opacity<1.{p.ctx().request_repaint()}
                let mut fade=p.clone();fade.multiply_opacity(opacity);cover(&fade,&tex,r,radius)
            }else{cover(p,&tex,r,radius)}
        }
        else if radius==0{
            p.rect_filled(r,0,BG);
        }
        else{Self::placeholder(p,r,name,radius)}
    }
    pub fn placeholder(p:&Painter,r:Rect,name:&str,radius:u8){
            let palette=[Color32::from_rgb(34,55,70),Color32::from_rgb(73,51,48),Color32::from_rgb(27,63,65),Color32::from_rgb(57,54,77)];
            let color=palette[name.bytes().fold(0usize,|a,b|a+b as usize)%palette.len()];
            p.rect_filled(r,radius,color);
            if !name.is_empty()&&r.width()<=72.{
                let initials=name.split_whitespace().take(2).filter_map(|v|v.chars().next()).collect::<String>().to_uppercase();
                p.text(r.center(),Align2::CENTER_CENTER,initials,bold(16.),FG);
            }else if !name.is_empty(){
                let inset=r.shrink(12.);
                paragraph(p,rect(inset.left(),inset.top(),inset.width(),inset.height()*0.7),name,bold((r.width()*0.122).clamp(16.,32.)),FG,3);
            }
    }
}
pub const STUDIO:&[u8]=include_bytes!("../assets/kinno_live_studio.jpg");
pub const ARENA:&[u8]=include_bytes!("../assets/kinno_sports_arena.jpg");
// Metahub issues a permanent redirect to the public TMDB still. Only
// follow that handoff for artwork, with a fresh request and no second hop.
fn still_url(source:&url::Url,location:&str)->Option<url::Url>{
    if source.origin().ascii_serialization()!="https://episodes.metahub.space"||source.query().is_some(){return None}
    let path=location.strip_prefix("https://image.tmdb.org/t/p/")?;
    let (size,file)=path.split_once('/')?;
    if !(size=="original"||size.strip_prefix('w').is_some_and(|w|!w.is_empty()&&w.bytes().all(|b|b.is_ascii_digit()))){return None}
    let (name,ext)=file.rsplit_once('.')?;
    if !matches!(ext,"jpg"|"jpeg"|"png"|"webp")||name.is_empty()||!name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')){return None}
    net::endpoint(location).ok()
}
fn remote(agent:&ureq::Agent,url:&url::Url)->Option<(Vec<u8>,u64)>{
    const LIMIT:u64=10*1024*1024;
    let mut response=agent.get(url.as_str()).call().ok()?;
    let mut age=cache::lifetime(response.headers());
    if matches!(response.status().as_u16(),301|302|307|308){
        let target=still_url(url,response.headers().get("location")?.to_str().ok()?)?;
        response=agent.get(target.as_str()).call().ok()?;
        age=age.min(cache::lifetime(response.headers()));
    }
    net::status(response.status().as_u16()).ok()?;
    Some((response.body_mut().with_config().limit(LIMIT).read_to_vec().ok()?,age))
}
fn read(agent:&ureq::Agent,key:&str,cache:Option<&cache::Cache>)->Option<(Frames<ColorImage>,Option<WriteBack>)>{
    let (card,key)=key.strip_prefix("card:").map_or((false,key),|v|(true,v));
    let (blur,key)=key.strip_prefix("spoiler:").map_or((false,key),|v|(true,v));
    let owned;
    let bytes:&[u8]=match key{
        "fixture:studio"=>STUDIO,"fixture:arena"=>ARENA,
        "fixture:field"=>include_bytes!("../assets/kinno_sports_stadium.png"),
        _=>{
            if let Ok(url)=net::endpoint(key){
                let saved=cache.and_then(|cache|Some((cache,cache.path(&url)?)));
                if let Some((cache,path))=&saved{
                    if let Some(image)=cache.read(path).and_then(|bytes|decode(&bytes,card,blur)){return Some((image,None))}
                    if path.is_file(){let _=std::fs::remove_file(path);}
                }
                let (bytes,age)=remote(agent,&url)?;
                let image=decode(&bytes,card,blur)?;
                let save=saved.filter(|_|cache::cacheable(&bytes,age)).map(|(_,path)|(path,bytes,age));
                return Some((image,save))
            }
            let path=Path::new(key);
            if !path.is_absolute()||!matches!(path.extension()?.to_str()?.to_ascii_lowercase().as_str(),"jpg"|"jpeg"|"webp"|"png")||path.metadata().ok()?.len()>10*1024*1024{return None}
            owned=std::fs::read(path).ok()?;
            &owned
        }
    };
    Some((decode(bytes,card,blur)?,None))
}
fn decode(bytes:&[u8],card:bool,blur:bool)->Option<Frames<ColorImage>>{
    let _permit=DecodePermit::acquire();
    let mut reader=image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits=image::Limits::default();limits.max_image_width=Some(8192);limits.max_image_height=Some(8192);limits.max_alloc=Some(100*1024*1024);reader.limits(limits);
    if !blur&&let Some(frames)=frames::animation(bytes,reader.format()){return Some(frames)}
    let image=reader.decode().ok()?;
    let image=if blur{image.thumbnail(132,88).blur(6.)}else{image};
    let (w,h)=if card{(576,512)}else{(1440,960)};
    let pixels=if image.width()>w||image.height()>h{image.thumbnail(w,h)}else{image};
    let size=[pixels.width() as usize,pixels.height() as usize];
    // Most posters arrive as opaque JPEGs. Skip the full RGBA staging copy.
    let image=if let Some(rgb)=pixels.as_rgb8(){
        ColorImage::from_rgb(size,rgb)
    }else{
        ColorImage::from_rgba_unmultiplied(size,&pixels.into_rgba8())
    };
    Some(Frames::still(image))
}

#[cfg(test)]
mod episode_stills{
    use super::*;
    #[test]
    fn only_public_image_handoff(){
        let from=net::endpoint("https://episodes.metahub.space/tt1234567/1/1/w780.jpg").unwrap();
        let ok="https://image.tmdb.org/t/p/w780/valid_01-test.jpg";
        assert_eq!(still_url(&from,ok).unwrap().as_str(),ok);
        for bad in ["http://image.tmdb.org/t/p/w780/test.jpg","https://image.tmdb.org.test/t/p/w780/test.jpg",
            "https://image.tmdb.org/t/p/w780/test.jpg?x=1","https://image.tmdb.org/t/p/w780/../test.jpg",
            "http://127.0.0.1:8080/a.jpg","https://image.tmdb.org/t/p/w780/not-an-image.json"]{
            assert!(still_url(&from,bad).is_none())
        }
        for bad in ["https://episodes.metahub.space.invalid/a.jpg","https://episodes.metahub.space:444/a.jpg","https://provider.test/still.jpg"]{
            assert!(still_url(&net::endpoint(bad).unwrap(),ok).is_none())
        }
    }
    #[test]
    #[ignore="public episode artwork only, no personal state"]
    fn public_stills_decode(){
        let agent=net::client(8);
        let t=kinno_windows::tmdb::starter::details(&agent,"series","tt33043892").unwrap();
        let mut seen=std::collections::HashSet::new();
        for n in 1..=6{
            let ep=t.episodes.iter().find(|e|e.season==2&&e.number==n).unwrap();
            let (frame,_)=read(&agent,&ep.art,None).expect("missing episode image");
            let img=frame.first().unwrap();
            assert!(img.width()>300&&img.height()>160);
            assert!(seen.insert(img.pixels.iter().step_by(307).copied().collect::<Vec<_>>()));
            println!("S2 E{n} decoded {} x {}",img.width(),img.height());
        }
    }
}
