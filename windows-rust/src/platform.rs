use std::path::{Path,PathBuf};
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::UI::{Controls::Dialogs::*,WindowsAndMessaging::*,Input::KeyboardAndMouse::GetActiveWindow};
use kinno_windows::{instance,storage::{Result,checked_root}};
#[cfg(windows)]
mod layout;
#[cfg(target_os = "macos")]
#[path = "platform/macos.rs"]
mod layout;
#[cfg(target_os = "macos")]
pub use layout::{message, pick, pick_caption_font, pick_playlist, reduced_motion, open_https, owns_callback};
#[cfg(windows)]
pub fn message(error:&str){
    let text=error.encode_utf16().chain([0]).collect::<Vec<_>>();
    let title="Kinno for Windows".encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: Windows copies the two null-terminated strings during the call.
    unsafe{MessageBoxW(ptr::null_mut(),text.as_ptr(),title.as_ptr(),MB_OK|MB_ICONWARNING);}
}
#[cfg(windows)]
pub fn pick(subtitle:bool)->Result<Option<PathBuf>>{
    let filter=if subtitle{"Subtitle files\0*.srt;*.ass;*.ssa;*.vtt;*.sub\0All files\0*.*\0\0"}else{"Media files\0*.mkv;*.mp4;*.m4v;*.webm;*.mov;*.avi;*.mpg;*.ts;*.m2ts;*.flac;*.mp3;*.m3u8\0All files\0*.*\0\0"};
    dialog(filter)
}
#[cfg(windows)]
pub fn pick_caption_font()->Result<Option<PathBuf>>{
    dialog("Caption fonts\0*.ttf;*.otf\0\0")
}
#[cfg(windows)]
pub fn pick_playlist()->Result<Option<PathBuf>>{
    dialog("Channel playlists\0*.m3u;*.m3u8\0All files\0*.*\0\0")
}
#[cfg(windows)]
fn dialog(filter:&str)->Result<Option<PathBuf>>{
    let filter=filter.encode_utf16().collect::<Vec<_>>();
    let mut value=vec![0u16;32768];
    // SAFETY: the owner belongs to this thread. The dialog borrows our buffers
    // synchronously, and receives a UTF-16 element count, not a byte length.
    unsafe{
        let mut config=OPENFILENAMEW{lStructSize:size_of::<OPENFILENAMEW>() as u32,hwndOwner:GetActiveWindow(),
            lpstrFile:value.as_mut_ptr(),nMaxFile:value.len() as u32,lpstrFilter:filter.as_ptr(),
            Flags:OFN_EXPLORER|OFN_FILEMUSTEXIST|OFN_PATHMUSTEXIST|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT,..Default::default()};
        if GetOpenFileNameW(&mut config)==0{
            return if CommDlgExtendedError()==0{Ok(None)}else{Err("Windows couldn't open the file picker. Drop a file into the window.".into())}
        }
    }
    let n=value.iter().position(|v|*v==0).unwrap_or(value.len());
    String::from_utf16(&value[..n]).map(|s|Some(PathBuf::from(s))).map_err(|_|"Windows returned an unreadable path.".into())
}
// The ZIP and separate preview launcher keep their existing storage contract.
#[cfg(windows)]
fn preview_data(exe:&Path)->PathBuf {
    exe.with_file_name("Kinno Preview Data")
}

pub struct Start{
    pub data:PathBuf,pub review:Option<PathBuf>,pub fixture:Option<PathBuf>,pub file:Option<PathBuf>,pub links:Vec<String>,
    pub width:f32,pub height:f32,pub scale:Option<f32>,pub muted:bool
}
impl Start{
    pub fn parse()->Result<Self>{
        Self::options(std::env::args().skip(1), layout::default_root)
    }
    fn options(mut args:impl Iterator<Item=String>, default:impl FnOnce()->Result<PathBuf>)->Result<Self>{
        let mut data=None;let mut review=None;let mut fixture=None;let mut file=None;let mut links=Vec::new();
        let mut width=1180.;let mut height=760.;let mut scale=None;let mut muted=false;
        let invalid="Check the launch options and try again.";
        while let Some(arg)=args.next(){
            match arg.as_str(){
                "--data"=>data=Some(PathBuf::from(args.next().ok_or(invalid)?)),
                "--review"=>review=Some(PathBuf::from(args.next().ok_or(invalid)?)),
                "--fixture"=>fixture=Some(PathBuf::from(args.next().ok_or(invalid)?)),
                "--muted"=>muted=true,
                "--scale"=>{let v=args.next().ok_or(invalid)?.parse::<f32>().map_err(|_|invalid)?;if !(1.0..=2.0).contains(&v){return Err(invalid.into())}scale=Some(v);}
                "--size"=>{
                    let val=args.next().ok_or(invalid)?;let (w,h)=val.split_once('x').ok_or(invalid)?;
                    width=w.parse::<f32>().map_err(|_|invalid)?;height=h.parse::<f32>().map_err(|_|invalid)?;
                    if !(390.0..=8192.).contains(&width)||!(320.0..=8192.).contains(&height){return Err(invalid.into())}
                }
                _ if instance::normalize(&arg).is_some()=>links.push(arg.trim().into()),
                _ if !arg.starts_with('-')&&Path::new(&arg).is_file()&&file.is_none()=>file=Some(PathBuf::from(arg)),
                _=>return Err(invalid.into())
            }
        }
        let data=if let Some(root)=data{checked_root(&root)?}
            else if review.is_none()&&fixture.is_none(){default()?}
            else{return Err("Use a separate test data directory.".into())};
        if let Some(dir)=review.as_mut(){
            *dir=dir.canonicalize().map_err(|_|invalid)?;
            if data.parent()!=Some(dir.as_path())||data.file_name()!=Some(std::ffi::OsStr::new("review-data"))||!links.is_empty(){
                return Err("The review requires dedicated test storage.".into())
            }
            // Test-only handoff through a private anonymous pipe. No simulated
            // credential-bearing argument may enter command lines or traces.
            if std::env::var("KINNO_CALLBACK_REVIEW").as_deref()==Ok("1"){
                use std::io::Read;
                if file.is_some()||std::env::var("KINNO_TRACKER_FIXTURE").ok()
                    .and_then(|s|s.parse::<u16>().ok()).is_none_or(|port|port<1024){return Err(invalid.into())}
                let mut callback=String::new();
                std::io::stdin().take(16385).read_to_string(&mut callback).map_err(|_|invalid)?;
                if callback.len()>16384||!callback.is_ascii()||!matches!(instance::route(&callback),Ok(instance::Route::Callback(_))){
                    return Err(invalid.into())
                }
                links.push(callback);
            }
        }else if fixture.is_some()||scale.is_some(){return Err(invalid.into())}
        Ok(Self{data,review,fixture,file,links,width,height,scale,muted})
    }
}


pub fn installed(root:&Path)->bool{
    std::env::current_exe().is_ok_and(|exe|layout::matches_default(&exe,root))
}
pub fn external(raw:&str)->Result<url::Url>{
    const BAD:&str="This link needs a valid HTTPS address.";
    let u=url::Url::parse(raw).map_err(|_|BAD)?;
    if u.scheme()!="https"||u.host().is_none()||!u.username().is_empty()||u.password().is_some()
        ||raw.len()>8192||raw.chars().any(char::is_control){return Err(BAD.into())}
    Ok(u)
}
#[cfg(windows)]
pub fn reduced_motion()->bool{
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW,SPI_GETCLIENTAREAANIMATION};
    let mut enabled=1i32;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the supplied address.
    let ok=unsafe{SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION,0,(&mut enabled as *mut i32).cast(),0)};
    ok!=0&&enabled==0
}
pub fn direct_video(raw:&str)->bool{
    let Ok(url)=kinno_windows::net::endpoint(raw)else{return false};
    let path=url.path().to_ascii_lowercase();
    [".mkv",".mp4",".webm",".mov",".m3u8",".mpd"].iter().any(|ext|path.ends_with(ext))
}
/// Only called after an explicit confirmation. Don't pass a web address
/// through cmd.exe or a command-line string. Review builds never open it.
#[cfg(windows)]
pub fn open_https(raw:&str)->Result<()>{
    use windows_sys::Win32::{System::Com::{CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED},UI::Shell::ShellExecuteW};
    let u=external(raw)?;
    if kinno_windows::net::isolated(){return Err("Link checked. The review keeps external apps closed.".into())}
    let target=u.as_str().encode_utf16().chain([0]).collect::<Vec<_>>();
    let action="open".encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: both UTF-16 buffers are terminated and live through the
    // synchronous shell call. Balance only successful COM initialization.
    let code=unsafe{
        let init=CoInitializeEx(ptr::null(),COINIT_APARTMENTTHREADED as u32);
        let result=ShellExecuteW(GetActiveWindow(),action.as_ptr(),target.as_ptr(),ptr::null(),ptr::null(),SW_SHOWNORMAL)as isize;
        if init>=0{CoUninitialize()}
        result
    };
    if code<=32{Err("Windows couldn’t open the link. Check the default browser.".into())}else{Ok(())}
}
#[test]
fn handoff_requires_an_https_destination(){
    for raw in ["javascript:alert(1)","file://C:/test","http://example.org/","https://example.org@example.net","https://example.org/\n"]{assert!(external(raw).is_err())}
    assert_eq!(external("https://www.youtube.com/watch?v=test").unwrap().host_str(),Some("www.youtube.com"));
    assert!(direct_video("https://example.org/previews/Motion.mp4?ticket=abc"));
    assert!(!direct_video("https://example.org/page?name=file.mp4"));
}

/// A browser approval should return to this executable and storage owner.
/// A portable preview running alongside a registered client cannot assume
/// ownership of that client's links. Query the open verb without changing it.
#[cfg(windows)]
pub fn owns_callback(root:&Path,scheme:&str)->bool{
    use windows_sys::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL,ASSOCSTR_COMMAND,AssocQueryStringW};
    if !matches!(scheme,"nuvio"|"nuviofork"){return false}
    if kinno_windows::net::isolated(){return crate::trackers::fixture().is_ok()}
    let Ok(exe)=std::env::current_exe()else{return false};
    if !layout::matches_default(&exe,root){return false}
    let query=scheme.encode_utf16().chain([0]).collect::<Vec<_>>();
    let verb="open".encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut buf=vec![0u16;32768];
    let mut n=buf.len() as u32;
    // SAFETY: the two NUL-terminated inputs and sized mutable buffer are
    // valid for this synchronous Windows association query.
    let status=unsafe{AssocQueryStringW(ASSOCF_IS_PROTOCOL,ASSOCSTR_COMMAND,query.as_ptr(),verb.as_ptr(),buf.as_mut_ptr(),&mut n)};
    let Some(len)=buf.iter().position(|c|*c==0)else{return false};
    status==0&&String::from_utf16(&buf[..len]).is_ok_and(|cmd|callback_command(&exe,&cmd))
}
#[cfg(windows)]
fn callback_command(exe:&Path,command:&str)->bool{
    exe.to_str().is_some_and(|path|command.eq_ignore_ascii_case(&format!("\"{path}\" \"%1\"")))
}
#[test]
#[cfg(windows)]
fn no_browser_callback_if_owned_by_a_different_client(){
    let exe=Path::new(r"C:\Apps\Kinno 2\kinno.exe");
    assert!(callback_command(exe,r#""C:\Apps\Kinno 2\Kinno.exe" "%1""#));
    for other in [r#""C:\Apps\Kinno\Kinno.exe" "%1""#,r#""C:\Apps\Kinno 2\kinno.exe" --data other "%1""#,r#""C:\Apps\Kinno 2\kinno.exe" %1"#]{
        assert!(!callback_command(exe,other))
    }
}
