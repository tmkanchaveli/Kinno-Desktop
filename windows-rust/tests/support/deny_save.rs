//! Deny publication to a test store while preserving the previous readable file.
//! All callers use a disposable directory owned by the test process.
use std::path::Path;

#[cfg(windows)]
pub fn deny_save(path: impl AsRef<Path>) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .unwrap()
}

#[cfg(target_os = "macos")]
pub struct Restore(std::fs::File, std::fs::Permissions);

#[cfg(target_os = "macos")]
impl Drop for Restore {
    fn drop(&mut self) {
        self.0.set_permissions(self.1.clone()).unwrap();
    }
}

#[cfg(target_os = "macos")]
pub fn deny_save(path: impl AsRef<Path>) -> Restore {
    use std::{
        fs::{File, Permissions},
        os::unix::fs::PermissionsExt,
    };
    let path = path.as_ref();
    assert!(path.is_file());
    assert!(
        path.canonicalize()
            .unwrap()
            .starts_with(std::env::temp_dir().canonicalize().unwrap())
    );
    let folder = File::open(path.parent().unwrap()).unwrap();
    let original = folder.metadata().unwrap().permissions();
    folder
        .set_permissions(Permissions::from_mode(0o500))
        .unwrap();
    Restore(folder, original)
}
