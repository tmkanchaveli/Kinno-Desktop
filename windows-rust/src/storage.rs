//! Per-user protected storage, read-only Java import and transactional preview storage.
//! No global store, implicit import, registry, account or cache access.
use std::{collections::BTreeMap, fs::{self,OpenOptions}, path::{Path,PathBuf}, io::{Read,Write}, sync::atomic::{AtomicU64,Ordering}};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use sha2::{Sha256,Digest};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::LocalFree,Security::Cryptography::{CRYPT_INTEGER_BLOB as Blob, CryptProtectData,CryptUnprotectData,CRYPTPROTECT_UI_FORBIDDEN},Storage::FileSystem::{MoveFileExW,MOVEFILE_REPLACE_EXISTING,MOVEFILE_WRITE_THROUGH}};
use crate::model::Data;
use std::{sync::Arc,thread::JoinHandle};
#[cfg(windows)]
use std::ptr;
#[cfg(target_os = "macos")]
use crate::macos::{move_file, vault::{transform, INVALID}};
#[cfg(target_os = "macos")]
pub(crate) use crate::macos::vault::PREFIX;
pub mod discovery;
mod background;
pub use background::Save;

/// Metadata obtained with symlink_metadata must describe the entry itself.
pub fn linked(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        info.file_attributes() & 0x400 != 0
    }
    #[cfg(target_os = "macos")]
    { info.is_symlink() }
}

pub type Properties=BTreeMap<String,String>;
pub type Legacy=BTreeMap<String,Properties>;
pub type Result<T>=std::result::Result<T,String>;
#[cfg(windows)]
pub(crate) const PREFIX:&[u8]=b"dpapi:v1:";
const MAX:u64=64*1024*1024;
#[cfg(windows)]
const INVALID:&str="This file is damaged or belongs to another Windows account. No changes were made.";
const READ:&str="Kinno can't read this file right now. Check access or close other apps using it, then try again. No changes were made.";
const IO:&str="Can't save changes. Check free space and folder permissions, then retry.";
const FILENAME:&str="kinno.state";
// Older previews derived the remote profile from a local slot. Keep the
// last pre-admission state available to them without exposing a new login.
const ACCOUNTS:&str="kinno.viewers";
static NEXT:AtomicU64=AtomicU64::new(1);

#[cfg(windows)]
fn transform(bytes:&[u8],encrypt:bool)->Result<Vec<u8>>{
    let input=Blob{cbData:bytes.len().try_into().map_err(|_|INVALID)?,pbData:bytes.as_ptr().cast_mut()};
    let mut out=Blob::default();
    // SAFETY: DPAPI reads the slice for the duration of this call, owns its output,
    // and is invoked with neither optional entropy nor interactive prompts.
    unsafe{
        let ok=if encrypt{
            CryptProtectData(&input,ptr::null(),ptr::null(),ptr::null(),ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut out)
        }else{
            CryptUnprotectData(&input,ptr::null_mut(),ptr::null(),ptr::null(),ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut out)
        };
        if ok==0{return Err(if encrypt{IO}else{INVALID}.into())}
        let result=if out.pbData.is_null(){Vec::new()}else{
            let n=out.cbData as usize;
            let copy=std::slice::from_raw_parts(out.pbData,n).to_vec();
            ptr::write_bytes(out.pbData,0,n);
            LocalFree(out.pbData.cast());
            copy
        };
        Ok(result)
    }
}
pub(crate) fn protect(raw:&[u8])->Result<Vec<u8>>{
    let bytes=transform(raw,true)?;
    let mut out=PREFIX.to_vec();
    out.extend_from_slice(STANDARD.encode(bytes).as_bytes());Ok(out)
}
pub(crate) fn unprotect(bytes:&[u8])->Result<Vec<u8>>{
    let encoded=bytes.strip_prefix(PREFIX).ok_or(INVALID)?;
    let envelope=STANDARD.decode(encoded).map_err(|_|INVALID)?;
    transform(&envelope,false)
}
pub fn replace(src:&Path,dst:&Path)->Result<()>{move_file(src,dst,true)}
pub(crate) fn publish_new(src:&Path,dst:&Path)->Result<()>{move_file(src,dst,false)}
#[cfg(windows)]
fn move_file(src:&Path,dst:&Path,replace:bool)->Result<()>{
    use std::os::windows::ffi::OsStrExt;
    let wide=|p:&Path|p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a,b)=(wide(src),wide(dst));
    // SAFETY: paths are stable, null-terminated UTF-16 for this call. We never allow
    // a copy/delete fallback across filesystems.
    let flags=if replace{MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH}else{MOVEFILE_WRITE_THROUGH};
    if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),flags)}==0{Err(IO.into())}else{Ok(())}
}
fn bounded(p:&Path)->Result<Vec<u8>>{
    let meta=p.symlink_metadata().map_err(|_|READ)?;
    if !meta.is_file()||meta.len()>MAX{return Err(INVALID.into())}
    let mut bytes=Vec::new();
    #[cfg(windows)]
    let file=fs::File::open(p);
    #[cfg(target_os = "macos")]
    let file=crate::macos::open_local(p,false);
    file.map_err(|_|READ)?.take(MAX+1).read_to_end(&mut bytes).map_err(|_|READ)?;
    if bytes.len() as u64>MAX{return Err(INVALID.into())}
    Ok(bytes)
}
fn atomic(path:&Path,contents:&[u8],verify:impl FnOnce(&[u8])->Result<()>)->Result<()>{
    if contents.len() as u64>MAX{return Err("The data file exceeds the safe size limit.".into())}
    let temp=path.with_file_name(format!(".stage-{}-{}-{}",std::process::id(),crate::model::now(),NEXT.fetch_add(1,Ordering::Relaxed)));
    let mut create=OpenOptions::new();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        create.mode(0o600).custom_flags(libc::O_NOFOLLOW_ANY);
    }
    let mut file=create.write(true).create_new(true).open(&temp).map_err(|_|IO)?;
    let result=(||{
        file.write_all(contents).and_then(|_|file.sync_all()).map_err(|_|IO)?;
        drop(file);
        let check=bounded(&temp)?;
        if check!=contents{return Err(IO.into())}
        verify(&check)?;
        replace(&temp,path)
    })();
    if result.is_err(){let _=fs::remove_file(temp);}
    result
}
/// Resolve the nearest existing ancestor before creating a directory. A
/// preview path under the original client must not even leave an empty folder.
fn destination(path:&Path)->Result<PathBuf>{
    let absolute=std::path::absolute(path).map_err(|_|IO)?;
    for prefix in absolute.ancestors(){
        if !prefix.try_exists().map_err(|_|IO)?{continue}
        let mut real=prefix.canonicalize().map_err(|_|IO)?;
        let tail=absolute.strip_prefix(prefix).map_err(|_|IO)?;
        if tail.components().any(|v|!matches!(v,std::path::Component::Normal(_))){return Err(IO.into())}
        if !tail.as_os_str().is_empty(){real.push(tail)}
        return Ok(real)
    }
    Err(IO.into())
}
fn separate(path:&Path,roots:&[PathBuf])->Result<()>{
    let original="The existing client owns this directory.";
    if path.file_name().is_none_or(|s|s.eq_ignore_ascii_case("NuvioFork")){
        return Err("Use an isolated preview folder.".into())
    }
    for root in roots{
        let legacy=destination(&root.join("NuvioFork"))?;
        if path.ancestors().any(|p|p.as_os_str().eq_ignore_ascii_case(legacy.as_os_str())){
            return Err(original.into())
        }
    }
    Ok(())
}
fn under(root:&Path,locations:&[PathBuf])->Result<PathBuf>{
    if !root.is_absolute(){return Err("Choose an absolute preview folder.".into())}
    let intended=destination(root)?;
    separate(&intended,locations)?;
    #[cfg(windows)]
    fs::create_dir_all(root).map_err(|_|IO)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(root).map_err(|_|IO)?;
    }
    let p=root.canonicalize().map_err(|_|IO)?;
    separate(&p,locations)?;
    if !p.as_os_str().eq_ignore_ascii_case(intended.as_os_str()){return Err(IO.into())}
    Ok(p)
}
pub fn checked_root(path:&Path)->Result<PathBuf>{
    #[cfg(target_os = "macos")]
    let roots=crate::macos::legacy_locations()?;
    #[cfg(windows)]
    let roots=["APPDATA","LOCALAPPDATA"].into_iter().filter_map(std::env::var_os).map(PathBuf::from).collect::<Vec<_>>();
    let root=under(path,&roots)?;
    #[cfg(target_os = "macos")]
    crate::macos::check_data_directory(&root)?;
    Ok(root)
}
/// The only changes a periodic save may publish. No URLs, headers or UI state.
pub struct PlaybackSave {
    pub slot: u8,
    pub volume: i32,
    pub position: Option<(String, crate::model::Progress)>,
    pub release: Option<(String, crate::selection::Release)>,
}

impl PlaybackSave {
    pub fn apply(&self, data: &mut Data) -> Result<()> {
        use crate::prefs::Key::Volume;
        if data.active_slot != self.slot || data.active().needs_pin() {
            return Err("The active profile changed. Progress was kept separate.".into());
        }
        if Volume.number(data) != self.volume {
            Volume.set(data, Some(&self.volume.to_string()))?;
        }
        let profile = data.active_mut();
        if let Some((key, entry)) = &self.release {
            profile.binge_groups.insert(key.clone(), entry.clone());
        }
        if let Some((key, progress)) = &self.position {
            profile.record(key, progress.clone());
        }
        Ok(())
    }
}

fn persist(root: &Path, next: &Data) -> Result<()> {
    next.validate()?;
    let raw = serde_json::to_vec(next).map_err(|_| IO)?;
    let sealed = protect(&raw)?;
    let separate = next.profiles.iter().any(|p| p.identity.remote_index.is_some())
        || root.join(ACCOUNTS).try_exists().map_err(|_| IO)?;
    atomic(&root.join(if separate { ACCOUNTS } else { FILENAME }), &sealed, |bytes| {
        if unprotect(bytes)? != raw { return Err(INVALID.into()); }
        Ok(())
    })
}

pub struct Store {
    root: PathBuf,
    data: Arc<Data>,
    pending: Option<JoinHandle<Result<PlaybackSave>>>,
    writing: Option<JoinHandle<background::Commit>>,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.finish_checkpoint();
    }
}
impl Store{
    pub fn open(root:&Path)->Result<Self>{
        let root=checked_root(root)?;
        let account_file=root.join(ACCOUNTS);
        let file=if account_file.try_exists().map_err(|_|READ)?{account_file}else{root.join(FILENAME)};
        let mut data=if file.try_exists().map_err(|_|READ)?{
            let raw=unprotect(&bounded(&file)?)?;
            if !serde_json::from_slice::<serde_json::Value>(&raw).is_ok_and(|v|v.get("schema").and_then(|x|x.as_u64())==Some(1)&&v.get("profiles").is_some()){
                return Err("This Kinno data version cannot be opened. The original is untouched.".into())
            }
            serde_json::from_slice(&raw).map_err(|_|INVALID)?
        }else{Data::default()};
        for p in &mut data.profiles{
            // A cached Home can open before any provider refresh.
            p.shelves.retain(|s|s.source!="collection"||crate::sets::on_home(&s.catalog));
            crate::tmdb::project_language(&mut p.settings);crate::appearance::project(&mut p.settings);crate::prefs::project_segments(&mut p.settings)
        }
        // Early native previews used one PC override. Lift it once into
        // existing profiles, preserving any explicit imported priority.
        if let Some(v)=data.device.get("windows_decoder")
            &&let Some(value)=match v.as_str(){"hw"=>Some("0"),"auto"=>Some("1"),"sw"=>Some("2"),_=>None}{
            for p in &mut data.profiles{p.settings.entry("decoder_priority".into()).or_insert_with(||value.into());}
            data.device.remove("windows_decoder");
        }
        crate::customization::project(&mut data);
        data.validate()?;crate::downloads::restore(&root,&mut data)?; Ok(Self{root,data:Arc::new(data),pending:None,writing:None})
    }
    pub fn data(&self)->&Data{&self.data}
    // A future air date can pass while catalog metadata is still cached.
    // Media servers also use this flag for missing files. Only their own
    // library refresh can declare those available.
    pub fn refresh_air_dates(&mut self,at:u64){
        let aired=|ep:&crate::model::Episode|ep.unavailable&&crate::providers::release_time(&ep.released).is_some_and(|ms|ms<=at);
        if !self.data.active().titles.iter().any(|t|t.server.is_none()&&t.episodes.iter().any(aired)){return}
        for title in &mut self.transient().active_mut().titles{
            if title.server.is_none(){
                for ep in &mut title.episodes{
                    if aired(ep){ep.unavailable=false}
                }
            }
        }
    }
    /// A selected Home row is disposable cache. Include it on the next normal
    /// save instead of forcing a synchronous profile write on every tab change.
    pub fn cache_home_row(&mut self,section:crate::tmdb::Section,batch:crate::tmdb::Page){
        let p=self.transient().active_mut();
        crate::tmdb::apply(p,section,1,batch);
        crate::providers::prune(p);
    }
    pub fn retain_routes<'a>(&mut self,keys:impl Iterator<Item=&'a str>+Clone){
        if !self.data.active().open_titles.iter().map(String::as_str).eq(keys.clone()){
            self.transient().active_mut().open_titles=keys.map(str::to_owned).collect();
        }
    }
    // Pending title links belong to the active view and are replaced by
    // the normal metadata lookup. Never overwrite an existing saved title.
    pub fn link_title(&mut self,title:crate::model::Title){
        let viewer=self.transient().active_mut();
        if !viewer.titles.iter().any(|t|t.key()==title.key()){viewer.add_title(title)}
    }
    pub fn results(&mut self,hits:Vec<crate::model::Title>){self.transient().active_mut().hits=hits}
    pub fn streams(&mut self,key:String,items:Vec<crate::model::Source>){
        // Signed URLs and proxy headers from a lookup never enter durable preferences.
        let fetched=&mut self.transient().active_mut().fetched;
        fetched.clear();fetched.insert(key,items);
    }
    pub fn root(&self)->&Path{&self.root}
    /// Take a shared view in constant time. Cloning the library, encryption,
    /// flush, readback and dropping the large copy all belong to the worker.
    pub fn checkpoint(&mut self, change: PlaybackSave) -> Result<()> {
        if !self.poll_checkpoint()? { return Ok(()); }
        let data = Arc::clone(&self.data);
        let root = self.root.clone();
        self.pending = Some(std::thread::Builder::new().name("save-progress".into()).spawn(move || {
            let mut next = (*data).clone();
            change.apply(&mut next)?;
            if next != *data { persist(&root, &next)?; }
            Ok(change)
        }).map_err(|_| IO)?);
        Ok(())
    }

    /// Never wait on the paint path. Only one checkpoint can be in flight.
    pub fn poll_checkpoint(&mut self) -> Result<bool> {
        if !self.poll_save() { return Ok(false); }
        if self.pending.as_ref().is_some_and(|task| !task.is_finished()) { return Ok(false); }
        self.finish_checkpoint()?;
        Ok(true)
    }

    pub fn finish_checkpoint(&mut self) -> Result<()> {
        self.finish_save();
        if let Some(task) = self.pending.take() {
            // All persistent edits wait here. Preserve any new transient search,
            // navigation and stream data instead of replacing the UI snapshot.
            let change = task.join().map_err(|_| IO)??;
            change.apply(Arc::make_mut(&mut self.data))?;
        }
        Ok(())
    }

    pub fn edit<T>(&mut self,change:impl FnOnce(&mut Data)->Result<T>)->Result<T>{
        self.finish_checkpoint()?;
        let (next,result)=background::prepare(&self.root,&self.data,change)?;
        self.publish(next);
        Ok(result)
    }
    pub fn admit(&mut self,admission:crate::service::viewers::Admission)->Result<u8>{
        let root=self.root.clone();
        let (slot,receipts)=self.edit(|d|{
            let slot=admission.apply(d)?;
            let discovery=discovery::receive(&root,d.active_mut());
            let providers=discovery::receive_providers(&root,d.active_mut());
            if providers.is_some(){crate::providers::project_rows(d)}
            Ok((slot,[discovery,providers]))
        })?;
        if receipts[1].is_some(){discovery::record_partial(&root,self.data.active())}
        for receipt in receipts.into_iter().flatten(){receipt.finalize()}
        Ok(slot)
    }
    pub fn importer(&self)->Importer{
        Importer{root:self.root.clone(),previous:self.data.import_id.clone(),fresh:*self.data==Data::default(),
            missing_fonts:self.data.profiles.iter().filter(|_|self.data.import_id.is_some())
                .flat_map(|p|crate::font_import::missing(&self.root,p).into_iter().map(move|id|(p.slot,id))).collect(),
            missing:self.data.profiles.iter().flat_map(|p|&p.downloads).filter(|d|d.repairable()).map(|i|i.id.clone()).collect()}
    }
    pub fn import(&mut self,source:&Path)->Result<usize>{
        let next=self.importer().prepare(source,&std::sync::atomic::AtomicBool::new(true))?;
        self.commit(next)
    }
    pub fn commit(&mut self,ready:Option<PreparedImport>)->Result<usize>{
        self.finish_checkpoint()?;
        let Some(PreparedImport{root,next,repair,mut media,mut fonts})=ready else{return Ok(self.data.profiles.len())};
        let changed="The preview has changed. Check your copy and try again.";
        if root!=self.root{return Err(changed.into())}
        let candidate=if repair{
            if self.data.import_id!=next.import_id{return Err(changed.into())}
            let mut updated=(*self.data).clone();
            for source in next.profiles{
                if source.downloads.is_empty()&&!source.settings.contains_key(crate::font_import::KEY){continue}
                let target=updated.profiles.iter_mut().find(|p|p.slot==source.slot).ok_or(changed)?;
                crate::font_import::merge_repaired(&self.root,target,&source)?;
                for replacement in source.downloads{
                    let existing=target.downloads.iter_mut().find(|j|j.id==replacement.id&&j.repairable()).ok_or(changed)?;
                    if existing.key!=replacement.key||existing.episode!=replacement.episode||existing.source!=replacement.source{return Err(changed.into())}
                    *existing=replacement;
                }
            }
            updated
        }else{
            if *self.data!=Data::default(){return Err("The preview has changed. Import into a fresh folder.".into())}
            next
        };
        let count=candidate.profiles.len();
        fonts.publish()?;
        media.publish()?;
        self.edit(|data|{*data=candidate;Ok(())})?;
        media.accept();
        fonts.finish();
        Ok(count)
    }
}
pub struct PreparedImport{root:PathBuf,next:Data,repair:bool,media:crate::downloads::Batch,fonts:crate::font_import::Batch}
impl PreparedImport{pub fn repair_count(&self)->Option<usize>{
    self.repair.then(||self.next.profiles.iter().map(|p|p.downloads.len()).sum::<usize>()+self.fonts.count())
}}
pub struct Importer{root:PathBuf,previous:Option<String>,fresh:bool,missing:std::collections::BTreeSet<String>,missing_fonts:std::collections::BTreeSet<(u8,String)>}
impl Importer{
    pub fn prepare(&self,source:&Path,alive:&std::sync::atomic::AtomicBool)->Result<Option<PreparedImport>>{
        crate::tasks::check(alive)?;
        let dir=source.canonicalize().map_err(|_|"Choose a readable folder with copied legacy preferences.")?;
        if self.root.starts_with(&dir)||dir.starts_with(&self.root){return Err("Import from a separate copy.".into())}
        #[cfg(target_os = "macos")]
        for base in crate::macos::legacy_locations()? {
            if base.join("NuvioFork").canonicalize().is_ok_and(|legacy| dir.starts_with(legacy)) {
                return Err("Make a separate copy before importing.".into())
            }
        }
        #[cfg(windows)]
        for var in ["APPDATA","LOCALAPPDATA"]{
            if let Some(path)=std::env::var_os(var)
                && let Ok(real)=PathBuf::from(path).join("NuvioFork").canonicalize()
                && dir.starts_with(real){return Err("Make a separate copy before importing.".into())}
        }
        let mut legacy=Legacy::new();let mut total=0u64;
        for item in fs::read_dir(&dir).map_err(|_|INVALID)?{
            crate::tasks::check(alive)?;
            let path=item.map_err(|_|INVALID)?.path();
            if path.extension().and_then(|e|e.to_str())!=Some("properties"){continue}
            let name=path.file_stem().and_then(|n|n.to_str()).ok_or(INVALID)?;
            if name.starts_with('.')||name=="local"||name=="gradle"{continue}
            let bytes=bounded(&path)?;total+=bytes.len() as u64;
            if total>MAX || legacy.len()>=512{return Err("The import is too large.".into())}
            let decoded=if bytes.starts_with(PREFIX){
                let text=String::from_utf8(unprotect(&bytes)?).map_err(|_|INVALID)?;
                text.chars().map(|c|u8::try_from(c as u32).map_err(|_|INVALID)).collect::<std::result::Result<Vec<_>,_>>()?
            }else if bytes.starts_with(b"dpapi:") || bytes.starts_with(b"keychain:"){return Err(INVALID.into())}else{bytes};
            legacy.insert(name.to_string(),parse_properties(&decoded)?);
        }
        if legacy.is_empty() || !legacy.keys().any(|k|k.starts_with("nuvio_")){return Err("No Kinno settings found in that folder.".into())}
        let fingerprint=format!("{:x}",Sha256::digest(serde_json::to_vec(&legacy).map_err(|_|INVALID)?));
        let repair=self.previous.as_deref()==Some(&fingerprint);
        if repair&&self.missing.is_empty()&&self.missing_fonts.is_empty(){return Ok(None)}
        if !repair&&!self.fresh{return Err("Choose a fresh preview folder. This one already has viewing data or settings.".into())}
        let mut next=Data::from_legacy(legacy)?;
        let mut fonts=crate::font_import::Batch::new(&self.root);
        fonts.import(&dir,&mut next,alive,repair.then_some(&self.missing_fonts))?;
        let mut media=crate::downloads::Batch::new(&self.root);
        crate::downloads::import(&mut media,&dir,&mut next,&fingerprint,alive,repair.then_some(&self.missing))?;
        if repair&&fonts.count()==0&&next.profiles.iter().all(|p|p.downloads.is_empty()){return Ok(None)}
        next.import_id=Some(fingerprint);
        next.validate()?;
        crate::tasks::check(alive)?;
        Ok(Some(PreparedImport{root:self.root.clone(),next,repair,media,fonts}))
    }
}
/// Only regenerable, same-user caches. Malformed or stale data is a cache
/// miss and cannot affect the committed profile.
pub(crate) fn read_cache<T:serde::de::DeserializeOwned>(path:&Path)->Option<T>{
    serde_json::from_slice(&unprotect(&bounded(path).ok()?).ok()?).ok()
}
pub(crate) fn write_cache<T:serde::Serialize>(path:&Path,value:&T)->Result<()>{
    let bytes=serde_json::to_vec(value).map_err(|_|IO)?;
    if bytes.len() as u64>MAX{return Err(IO.into())}
    let sealed=protect(&bytes)?;
    atomic(path,&sealed,|staged|if unprotect(staged)?==bytes{Ok(())}else{Err(IO.into())})
}
fn unescape(input:&[u8])->Result<String>{
    let mut units=Vec::new();
    let mut it=input.iter().copied();
    while let Some(b)=it.next(){
        if b!=b'\\'{units.push(b as u16);continue}
        match it.next(){
            Some(b'u')=>{
                let mut x=0;
                for _ in 0..4{x=x*16+(it.next().ok_or(INVALID)? as char).to_digit(16).ok_or(INVALID)? as u16}
                units.push(x)
            },
            Some(b't')=>units.push(9),Some(b'r')=>units.push(13),Some(b'n')=>units.push(10),Some(b'f')=>units.push(12),
            Some(b)=>units.push(b as u16),None=>break
        }
    }
    String::from_utf16(&units).map_err(|_|INVALID.into())
}
pub fn parse_properties(input:&[u8])->Result<Properties>{
    fn blank(b:u8)->bool{matches!(b,b' '|b'\t'|12)}
    let mut map=Properties::new();
    let mut logical=vec![];
    let mut start=0;
    while start<input.len(){
        let end=input[start..].iter().position(|b|matches!(b,b'\r'|b'\n')).map_or(input.len(),|i|i+start);
        let line=&input[start..end];
        start=end+1;
        if input.get(end)==Some(&b'\r')&&input.get(start)==Some(&b'\n'){start+=1}
        let line=&line[line.iter().take_while(|&&b|blank(b)).count()..];
        if logical.is_empty()&&matches!(line.first(),None|Some(b'#'|b'!')){continue}
        logical.extend_from_slice(line);
        if logical.iter().rev().take_while(|&&b|b==b'\\').count()%2!=0{
            logical.pop();if start<input.len(){continue}
        }
        let mut i=0;
        while i<logical.len()&&!blank(logical[i])&&!matches!(logical[i],b'='|b':'){
            i+=if logical[i]==b'\\'{2}else{1}
        }
        let key=unescape(&logical[..i])?;
        while i<logical.len()&&blank(logical[i]){i+=1}
        if matches!(logical.get(i),Some(b'='|b':')){i+=1}
        while i<logical.len()&&blank(logical[i]){i+=1}
        map.insert(key,unescape(&logical[i..])?);logical.clear();
    }
    Ok(map)
}

#[cfg(test)]
mod tests{
    use super::*;
    use tempfile::tempdir;
    #[test]fn premiere_becomes_playable_without_rewriting_missing_media(){
        use crate::model::{Title,Episode};
        let dir=tempdir().unwrap();
        let mut store=Store::open(dir.path()).unwrap();
        let title=Title{episodes:["2027-01-02","2027-01-03",""].map(|day|Episode{
            unavailable:true,released:day.into(),..Default::default()
        }).to_vec(),..Default::default()};
        Arc::make_mut(&mut store.data).active_mut().titles=vec![title.clone(),Title{server:Some(Default::default()),..title}];
        let at=crate::providers::release_time("2027-01-02").unwrap();
        store.refresh_air_dates(at-1);
        assert!(store.data().active().titles[0].episodes[0].unavailable);
        store.refresh_air_dates(at);
        let titles=&store.data().active().titles;
        assert!(!titles[0].episodes[0].unavailable);
        assert!(titles[0].episodes[1..].iter().chain(&titles[1].episodes).all(|e|e.unavailable));
    }
    #[test]fn preview_never_creates_the_original_tree(){
        let scratch=tempdir().unwrap();
        let parent=scratch.path().join("Roaming");
        let roots=[parent.clone()];
        let nested=parent.join("nUvIoFoRk").join("child");
        assert!(under(&nested,&roots).is_err());
        assert!(!parent.exists());
        fs::create_dir_all(parent.join("NuvioFork")).unwrap();
        assert!(under(&nested,&roots).is_err());
        assert!(!nested.exists());
        assert!(under(&parent.join("Preview"),&roots).is_ok());
    }
    #[test]fn java_escapes(){
        let p=parse_properties(b"# x\r\n field\\ name \\:x=tr\\\r\n   ue\nemoji:\\uD83D\\uDCFA\nx\\:\\==a\\tb\n").unwrap();
        assert_eq!(p["field name"],":x=true");assert_eq!(p["emoji"],"📺");assert_eq!(p["x:="],"a\tb");
        assert!(parse_properties(b"v=\\uFF").is_err());
    }
    #[test]fn protected_roundtrip_and_tamper(){
        let x=protect(b"synthetic").unwrap();assert!(x.starts_with(PREFIX));
        assert!(!x.windows(9).any(|v|v==b"synthetic"));assert_eq!(unprotect(&x).unwrap(),b"synthetic");
        let mut bad=x;bad.truncate(bad.len()-8);assert!(unprotect(&bad).is_err());
    }
    #[test]fn interrupted_stage_keeps_original(){
        let dir=tempdir().unwrap();let path=dir.path().join("before");
        fs::write(&path,b"original").unwrap();
        assert!(atomic(&path,b"staged",|_|Err("interrupt".into())).is_err());
        assert_eq!(fs::read(&path).unwrap(),b"original");assert_eq!(fs::read_dir(dir.path()).unwrap().count(),1);
    }
    fn progress_save(seconds: f64) -> PlaybackSave {
        PlaybackSave {
            slot: 1, volume: 83, release: None,
            position: Some(("movie:sample|ep".into(),
                crate::model::Progress::from_playback(seconds,Some(240.),false,"source".into()).unwrap())),
        }
    }
    #[test]
    fn checkpoint_is_ordered_before_final_save_and_switch() {
        let root=tempdir().unwrap();
        let mut store=Store::open(root.path()).unwrap();
        store.edit(|d|d.add("Viewer B")).unwrap();
        store.checkpoint(progress_save(33.)).unwrap();
        store.edit(|d|progress_save(47.).apply(d)).unwrap();
        store.checkpoint(progress_save(61.)).unwrap();
        store.edit(|d|d.switch(2)).unwrap();
        drop(store);
        let read=Store::open(root.path()).unwrap();
        assert_eq!(read.data().active_slot,2);
        assert!(read.data().active().progress.is_empty());
        assert_eq!(read.data().profiles[0].progress["movie:sample|ep"].position_ms,61000);
        assert!(read.data().profiles[0].pending.contains("movie:sample|ep"));
    }
    #[test]
    fn failed_checkpoint_keeps_last_saved_position_and_identical_retry_works() {
        for file in [FILENAME, ACCOUNTS] {
            let root=tempdir().unwrap();
            let mut store=Store::open(root.path()).unwrap();
            store.edit(|d|progress_save(17.).apply(d)).unwrap();
            let dest=root.path().join(file);
            if file==ACCOUNTS {fs::copy(root.path().join(FILENAME), &dest).unwrap();}
            let before=fs::read(&dest).unwrap();
            let hold=crate::test_store::deny_save(&dest);
            store.checkpoint(progress_save(28.)).unwrap();
            assert!(store.finish_checkpoint().is_err());
            assert_eq!(store.data().active().progress["movie:sample|ep"].position_ms,17000);
            assert_eq!(fs::read(&dest).unwrap(),before);
            drop(hold);
            store.edit(|d|progress_save(28.).apply(d)).unwrap();
            let read=Store::open(root.path()).unwrap();
            assert_eq!(read.data().active().progress["movie:sample|ep"].position_ms,28000);
            if file==ACCOUNTS {assert_eq!(fs::read(root.path().join(FILENAME)).unwrap(),before);}
        }
    }
    #[test]
    fn checkpoint_preserves_newer_transient_results_and_drains_on_drop() {
        let root=tempdir().unwrap();
        let mut store=Store::open(root.path()).unwrap();
        store.checkpoint(progress_save(24.)).unwrap();
        store.retain_routes(["movie:sample"].into_iter());
        store.finish_checkpoint().unwrap();
        assert_eq!(store.data().active().open_titles, ["movie:sample"]);
        store.checkpoint(progress_save(233.)).unwrap();
        drop(store);
        let read=Store::open(root.path()).unwrap();
        assert!(read.data().active().progress["movie:sample|ep"].completed);
        assert!(read.data().active().open_titles.is_empty());
    }
    #[test]fn read_only_import_and_scoped_edit(){
        let tmp=tempdir().unwrap();
        let legacy=tmp.path().join("old");fs::create_dir(&legacy).unwrap();
        let root=tmp.path().join("new");
        let profile=br#"profiles={"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"Alex"},{"profile_index":2,"name":"Sam","uses_primary_addons":true}]}"#;
        let file=legacy.join("nuvio_profiles.properties");
        let original=protect(profile).unwrap();fs::write(&file,&original).unwrap();
        fs::write(legacy.join("nuvio_live_tv.properties"),b"navigation_enabled_1=false\nnavigation_enabled_2=true\nunknown=v1\n").unwrap();
        let mut store=Store::open(&root).unwrap();
        assert_eq!(store.import(&legacy).unwrap(),2);
        let state=root.join(FILENAME);let before=fs::read(&state).unwrap();
        assert_eq!(store.import(&legacy).unwrap(),2);assert_eq!(fs::read(&state).unwrap(),before);
        assert_eq!(store.data().active().settings["navigation_enabled"],"false");
        let hold=crate::test_store::deny_save(&state);
        let change=|d:&mut Data|{d.active_mut().settings.insert("navigation_enabled".into(),"true".into());Ok(())};
        assert!(store.edit(change).is_err());assert_eq!(store.data().active().settings["navigation_enabled"],"false");
        drop(hold);
        store.edit(change).unwrap();store.edit(|d|d.switch(2)).unwrap();
        assert_eq!(store.data().active().settings["navigation_enabled"],"true");
        assert!(store.data().active().inherited_addons);
        store.edit(|d|d.switch(1)).unwrap();
        let mut store=Store::open(&root).unwrap();
        assert_eq!(store.data().active().settings["navigation_enabled"],"true");
        store.edit(|d|{d.active_mut().settings.insert("navigation_enabled".into(),"false".into());Ok(())}).unwrap();
        assert_eq!(Store::open(&root).unwrap().data().active().settings["navigation_enabled"],"false");
        assert_eq!(store.data().legacy["nuvio_live_tv"]["unknown"],"v1");assert_eq!(fs::read(file).unwrap(),original);
    }
    #[cfg(windows)]
    #[test]fn busy_store_reopens_without_falling_back_or_claiming_damage(){
        use std::os::windows::fs::OpenOptionsExt;
        let temp=tempdir().unwrap();
        for name in [FILENAME,ACCOUNTS]{
            let path=temp.path().join(name);
            let data=protect(&serde_json::to_vec(&Data::default()).unwrap()).unwrap();
            fs::write(&path,&data).unwrap();
            let hold=OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            assert_eq!(Store::open(temp.path()).err().as_deref(),Some(READ));
            drop(hold);
            assert!(Store::open(temp.path()).is_ok());
            assert_eq!(fs::read(path).unwrap(),data);
        }
    }
    #[test]
    fn foreign_vault_and_newer_envelopes_are_never_plaintext_imports() {
        let tmp=tempdir().unwrap();
        let input=tmp.path().join("copy");
        fs::create_dir(&input).unwrap();
        let mut store=Store::open(&tmp.path().join("store")).unwrap();
        for bad in ["dpapi:v1:!", "keychain:v1:!", "keychain:v2:anything", "dpapi:v2:anything"] {
            let path=input.join("nuvio_profiles.properties");
            fs::write(&path, bad).unwrap();
            assert_eq!(store.import(&input).err().as_deref(),Some(INVALID));
            assert_eq!(fs::read_to_string(path).unwrap(),bad);
        }
    }
    #[test]fn unreadable_store_never_replaced(){
        let tmp=tempdir().unwrap();let bad=b"dpapi:v1:!!!!";let state=tmp.path().join(FILENAME);fs::write(&state,bad).unwrap();
        assert_eq!(Store::open(tmp.path()).err().as_deref(),Some(INVALID));assert_eq!(fs::read(state).unwrap(),bad);
    }
}
