use super::*;
use crate::platform::{Start, callback_command};
use std::os::windows::process::CommandExt;
use tempfile::{TempDir, tempdir};

struct Fixture {
    dir: TempDir,
    programs: PathBuf,
    exe: PathBuf,
    local: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let programs = dir.path().join("Program Files");
        let exe = programs.join(r"Kinno\Kinno.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"test image only").unwrap();
        let local = dir.path().join(r"მარიამ 旅行\Local");
        fs::create_dir_all(&local).unwrap();
        Self {
            dir,
            programs,
            exe,
            local,
        }
    }
    fn home(&self) -> PathBuf {
        self.local.join("Kinno Windows")
    }
    fn data(&self) -> PathBuf {
        self.home().join("Data")
    }
    fn launch(&self) -> Result<PathBuf> {
        resolve(&self.exe, &self.programs, || Ok(self.local.clone()), true)
    }
    fn owns(&self, root: &Path) -> bool {
        matches(&self.exe, root, &self.programs, || Ok(self.local.clone()))
    }
    fn clean_program(&self) {
        assert_eq!(fs::read_dir(self.exe.parent().unwrap()).unwrap().count(), 1);
        assert_eq!(fs::read(&self.exe).unwrap(), b"test image only");
    }
}

#[test]
fn installed_first_launch_repair_reopen_and_account_isolation() {
    let f = Fixture::new();
    let legacy = f.local.join("NuvioFork");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("untouched.properties"), b"name=synthetic").unwrap();
    assert!(!f.owns(&f.data()));
    assert!(!f.home().exists());
    // The enclosing private folder could survive an interrupted first launch.
    create_directory(&f.home(), PRIVATE).unwrap();
    let root = Start::options(["--muted".into()].into_iter(), || f.launch())
        .unwrap()
        .data;
    assert_eq!(root, f.data().canonicalize().unwrap());
    assert!(f.owns(&root));
    assert!(!f.home().join("Data.instance").exists());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    fs::write(root.join("kinno.state"), b"synthetic profile").unwrap();
    fs::write(&f.exe, b"replacement bytes").unwrap();
    let other = f.dir.path().join("Other Local");
    fs::create_dir(&other).unwrap();
    let other_root = resolve(&f.exe, &f.programs, || Ok(other), true).unwrap();
    assert_ne!(root, other_root);
    assert!(!f.owns(&other_root));
    assert_eq!(fs::read_dir(&other_root).unwrap().count(), 0);
    assert_eq!(f.launch().unwrap(), root);
    assert_eq!(
        fs::read(root.join("kinno.state")).unwrap(),
        b"synthetic profile"
    );
    assert_eq!(
        fs::read(legacy.join("untouched.properties")).unwrap(),
        b"name=synthetic"
    );
    assert_eq!(fs::read_dir(f.exe.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn invalid_installation_fails_closed_without_local_or_adjacent_fallback() {
    let f = Fixture::new();
    for local in [
        f.local.join("missing"),
        f.local.join("NuvioFork"),
        f.programs.clone(),
        f.programs.join("Kinno"),
        f.dir.path().to_owned(),
        PathBuf::from("relative"),
    ] {
        assert!(resolve(&f.exe, &f.programs, || Ok(local), true).is_err());
    }
    assert!(resolve(&f.exe, &f.programs, || Err("missing".into()), true).is_err());
    assert!(!f.home().exists());
    assert!(!f.local.join("missing").exists());
    assert!(!f.local.join("NuvioFork").exists());
    f.clean_program();
    fs::write(f.home(), b"block").unwrap();
    assert!(f.launch().is_err());
    assert_eq!(fs::read(f.home()).unwrap(), b"block");
    f.clean_program();
}

#[test]
fn only_exact_installed_executable_qualifies() {
    let f = Fixture::new();
    for alt in [
        r"Kinno\Kinno.old.exe",
        r"Kinno\bin\Kinno.exe",
        r"Kinno Backup\Kinno.exe",
        r"Kinno.exe",
        r"Other\Kinno.exe",
    ] {
        let file = f.programs.join(alt);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"other").unwrap();
        assert!(resolve(&file, &f.programs, || panic!("wrong root"), true).is_err());
        assert!(!file.with_file_name("Kinno Preview Data").exists());
    }
    assert!(!f.home().exists());
    assert!(
        resolve(
            &f.programs.join(r"Kinno\missing.exe"),
            &f.programs,
            || panic!(),
            true
        )
        .is_err()
    );
    assert!(resolve(&f.exe, &PathBuf::from(""), || panic!(), true).is_err());
    let local = f.launch().unwrap();
    let alias = f.programs.join(r"kinno\kinno.exe");
    let found = resolve(&alias, &f.programs, || Ok(f.local.clone()), true);
    if alias.canonicalize().ok() == f.exe.canonicalize().ok() {
        assert_eq!(found.unwrap(), local);
    } else {
        assert!(found.is_err());
    }
    let copy = f.dir.path().join(r"Program Files Backup\Kinno\Kinno.exe");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::write(&copy, b"other").unwrap();
    assert!(!matches(&copy, &local, &f.programs, || panic!()));
    assert!(!copy.with_file_name("Kinno Preview Data").exists());
    let adjacent = resolve(
        &copy,
        &f.programs,
        || panic!("portable resolved user data"),
        true,
    )
    .unwrap();
    assert_eq!(
        adjacent,
        copy.with_file_name("Kinno Preview Data")
            .canonicalize()
            .unwrap()
    );
    assert!(!f.owns(&adjacent));
    assert!(!matches(&copy, &adjacent, &f.programs, || panic!()));
}

#[test]
fn exact_command_and_canonical_owner_are_both_required() {
    let f = Fixture::new();
    let data = f.launch().unwrap();
    assert!(f.owns(&data));
    // PathBuf::join normalizes dots on verbatim Windows paths.
    let mut alias = data.as_os_str().to_os_string();
    alias.push(r"\.");
    assert!(!f.owns(Path::new(&alias)));
    let exe = f.exe.display();
    assert!(callback_command(&f.exe, &format!("\"{exe}\" \"%1\"")));
    for bad in [
        format!("\"{exe}\" --data other \"%1\""),
        format!("\"{exe}\" \"%1\" extra"),
        format!(" \"{exe}\" \"%1\""),
        format!("\"{exe}\" %1"),
        format!("\"{exe}\" \"%1\"\n"),
    ] {
        assert!(!callback_command(&f.exe, &bad));
    }
    let backup = f.dir.path().join("renamed");
    fs::rename(f.data(), &backup).unwrap();
    assert!(!f.owns(&data));
    assert!(!f.data().exists());
    assert!(backup.is_dir());
}

#[test]
fn only_real_fixed_components_can_reach_the_default() {
    for text in [
        r"",
        r"C:",
        r"C:\",
        r"C:relative",
        r"C:\dir\.\data",
        r"C:\dir\..\data",
        r"C:\dir\file:stream",
        r"\\?\UNC\server\share",
        r"\\remote\c$\Programs",
        r"\\.\C:\dir",
        r"C:\foo.\file",
        r"C:\foo \bar",
        r"C:\foo\\bar",
        r"\\?\GLOBALROOT\Device\volume\file",
        r"C:/dir/file",
        "C:\\test\0data",
    ] {
        assert!(disk(Path::new(text)).is_err(), "{text}");
    }
    let f = Fixture::new();
    assert_eq!(
        resolve(
            &f.exe.canonicalize().unwrap(),
            &f.programs.canonicalize().unwrap(),
            || f.local.canonicalize().map_err(|_| INVALID.into()),
            true
        )
        .unwrap(),
        f.data().canonicalize().unwrap()
    );
    let other = f.dir.path().join("other");
    fs::hard_link(&f.exe, &other).unwrap();
    assert!(f.launch().is_err());
    assert!(!f.owns(&f.data().canonicalize().unwrap()));
}

#[test]
fn state_and_ipc_cannot_alias_foreign_files() {
    for relative in [
        r"Data\kinno.state",
        r"Data.instance\owner.lock",
        r"Data.instance\endpoint",
    ] {
        let f = Fixture::new();
        let root = f.launch().unwrap();
        let foreign = f.dir.path().join("not-owned");
        fs::write(&foreign, b"original").unwrap();
        let name = f.home().join(relative);
        fs::create_dir_all(name.parent().unwrap()).unwrap();
        fs::hard_link(&foreign, &name).unwrap();
        assert!(!f.owns(&root));
        assert!(f.launch().is_err());
        assert_eq!(fs::read(foreign).unwrap(), b"original");
        f.clean_program();
    }
}

#[test]
fn denied_creation_and_existing_read_only_data_never_redirect() {
    const DENY_WRITE: &str = "D:P(D;;0x6;;;WD)(A;OICI;FA;;;OW)";
    let f = Fixture::new();
    create_directory(&f.home(), DENY_WRITE).unwrap();
    assert!(f.launch().is_err());
    assert!(!f.data().exists());
    f.clean_program();
    let g = Fixture::new();
    create_directory(&g.home(), PRIVATE).unwrap();
    create_directory(&g.data(), DENY_WRITE).unwrap();
    assert!(g.launch().is_err());
    assert_eq!(fs::read_dir(g.data()).unwrap().count(), 0);
    g.clean_program();
    // Resolving a callback checks the existing owner. It never creates,
    // grants permissions or acquires a write handle.
    assert!(g.owns(&g.data().canonicalize().unwrap()));
}

#[test]
fn concurrent_first_launch_and_busy_ipc_keep_a_single_stable_root() {
    let f = Fixture::new();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    f.launch().unwrap()
                })
            })
            .collect();
        let roots: Vec<_> = workers.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(roots.iter().all(|p| *p == f.data().canonicalize().unwrap()));
    });
    let instance = f.home().join("Data.instance");
    create_directory(&instance, PRIVATE).unwrap();
    let lock = File::options()
        .write(true)
        .create_new(true)
        .open(instance.join("owner.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    fs::write(instance.join("endpoint"), b"synthetic").unwrap();
    let root = f.launch().unwrap();
    assert!(f.owns(&root));
    assert_eq!(fs::read(instance.join("endpoint")).unwrap(), b"synthetic");
    assert!(
        File::open(instance.join("owner.lock"))
            .unwrap()
            .try_lock()
            .is_err()
    );
    f.clean_program();
}

#[test]
fn explicit_data_review_and_fixture_skip_all_default_resolution() {
    let f = Fixture::new();
    let review = f.dir.path().join("Test Run");
    let data = review.join("review-data");
    let root = data.to_str().unwrap();
    let explicit =
        Start::options(["--data", root].into_iter().map(String::from), || panic!()).unwrap();
    assert_eq!(explicit.data, data.canonicalize().unwrap());
    let args = [
        "--review",
        review.to_str().unwrap(),
        "--data",
        root,
        "--fixture",
        "stub",
        "--scale",
        "1.5",
        "--size",
        "830x560",
    ];
    let options = Start::options(args.into_iter().map(String::from), || panic!()).unwrap();
    assert_eq!(options.review, Some(review.canonicalize().unwrap()));
    assert_eq!(options.scale, Some(1.5));
    assert_eq!(options.width, 830.);
    for args in [
        vec!["--review", "here"],
        vec!["--fixture", "here"],
        vec!["--data"],
    ] {
        assert!(Start::options(args.into_iter().map(String::from), || panic!()).is_err());
    }
    assert!(!f.home().exists());
    f.clean_program();
}

#[test]
fn junctions_are_rejected_before_writing_through_them() {
    let f = Fixture::new();
    let target = f.dir.path().join("Foreign");
    fs::create_dir(&target).unwrap();
    let alt = f.dir.path().join("Alias");
    // A directory junction needs no symlink privilege or registry change.
    // Use only fresh fixture paths, passed as values without string expansion.
    let status=std::process::Command::new("powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command",
               "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:KINNO_TEST_ALIAS -Target $env:KINNO_TEST_TARGET | Out-Null"])
        .env("KINNO_TEST_ALIAS",&alt).env("KINNO_TEST_TARGET",&target)
        .status().unwrap();
    assert!(status.success());
    assert!(resolve(&f.exe, &f.programs, || Ok(alt.clone()), true).is_err());
    fs::rename(&alt, f.home()).unwrap();
    assert!(f.launch().is_err());
    fs::rename(f.home(), &alt).unwrap();
    create_directory(&f.home(), PRIVATE).unwrap();
    fs::rename(&alt, f.data()).unwrap();
    assert!(f.launch().is_err());
    fs::rename(f.data(), f.home().join("Data.instance")).unwrap();
    assert!(f.launch().is_err());
    assert!(!f.data().exists());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    // A different parent name must not turn the same redirected image
    // into a portable launch, even outside the known program directory.
    fs::write(target.join("Kinno.exe"), b"test image only").unwrap();
    let invalid_exe = f.home().join(r"Data.instance\Kinno.exe");
    assert!(resolve(&invalid_exe, &f.programs, || panic!(), true).is_err());
    assert!(!target.join("Kinno Preview Data").exists());
    f.clean_program();
}
