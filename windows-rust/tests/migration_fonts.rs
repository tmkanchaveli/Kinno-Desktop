//! Windows-only, synthetic local evidence. No font registration, UI or network.
use kinno_windows::{
    font_import::{self as fonts, Batch, KEY, MAX_BYTES},
    model::{Data, Profile},
    storage::Store,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::tempdir;
#[cfg(windows)]
use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
#[cfg(target_os = "macos")]
#[path = "support/deny_save.rs"]
mod test_store;

const REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");
const FONT: &str = "custom-1fac2e43-7755-4d71-8e2b-ea50f6e30c2a";
const OTHER: &str = "custom-4ba42a51-ce76-4313-ae4f-62404b7341aa";
const FACE: &str = "subtitle_appearance.fontId";
const DISPLAY: &str = "Inter რეგულარული";

fn input(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, data).unwrap();
    path
}
fn copy(root: &Path, slot: u8, data: &[u8]) -> PathBuf {
    root.join("caption-fonts")
        .join(slot.to_string())
        .join(format!("{:x}", Sha256::digest(data)))
}
fn selected(slot: u8) -> Profile {
    let mut p = Profile::new(slot, "Fixture");
    p.settings.insert(FACE.into(), FONT.into());
    p
}
fn source(dir: &Path) -> PathBuf {
    let legacy = dir.join("copied");
    let fonts_dir = legacy.join("subtitle-fonts");
    fs::create_dir_all(&fonts_dir).unwrap();
    input(
        &fonts_dir,
        "fonts.json",
        json!([{"id":FONT,"name":DISPLAY},{"id":OTHER,"name":"Bold"}])
            .to_string()
            .as_bytes(),
    );
    input(&fonts_dir, FONT, REGULAR);
    input(&fonts_dir, OTHER, BOLD);
    legacy
}
fn migrate(
    root: &Path,
    legacy: &Path,
    d: &mut Data,
    repair: Option<&BTreeSet<(u8, String)>>,
) -> Batch {
    let mut batch = Batch::new(root);
    let count = batch
        .import(legacy, d, &AtomicBool::new(true), repair)
        .unwrap();
    assert_eq!(count, batch.count());
    batch
}

#[test]
fn roundtrip_private_activation_and_detach() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let path = input(root, "Inter Regular.TTF", REGULAR);
    let mut p = Profile::new(1, "A");
    let mut batch = Batch::new(root);
    let f = batch.add(&mut p, &path).unwrap();
    assert_eq!((&*f.name, &*f.family), ("Inter Regular", "Inter"));
    assert!(fonts::is_custom(&f.id));
    assert_eq!(batch.add(&mut p, &path).unwrap(), f);
    assert_eq!(batch.count(), 1);
    batch.publish().unwrap();
    assert!(batch.publish().is_err());
    batch.finish();
    assert_eq!(fonts::preview(root, &p, &f.id).unwrap(), REGULAR);
    let mut other = Profile::new(2, "B");
    assert!(fonts::list(&other).unwrap().is_empty());
    assert!(fonts::activate(root, &other, &f.id).is_err());
    other.settings.insert(KEY.into(), p.settings[KEY].clone());
    assert!(fonts::preview(root, &other, &f.id).is_err());
    let playing = fonts::activate(root, &p, &f.id).unwrap();
    let dir = playing.dir().to_owned();
    let files = fs::read_dir(&dir)
        .unwrap()
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read(files[0].path()).unwrap(), REGULAR);
    assert_eq!(playing.family, "Inter");
    let second = fonts::activate(root, &p, &f.id).unwrap();
    assert_ne!(second.dir(), dir);
    // A reader sharing deletion may still be closing while the player exits.
    let shared = fs::File::open(files[0].path()).unwrap();
    drop(playing);
    assert!(!dir.exists());
    drop(shared);
    assert!(second.dir().is_dir());
    let sibling = input(second.dir(), "unrelated.txt", b"keep");
    drop(second);
    assert_eq!(fs::read(&sibling).unwrap(), b"keep");
    let old = p.clone();
    fonts::remove(&mut p, &f.id).unwrap();
    assert!(!p.settings.contains_key(KEY));
    assert!(fonts::preview(root, &p, &f.id).is_err());
    assert_eq!(fonts::preview(root, &old, &f.id).unwrap(), REGULAR);
    let mut again = Batch::new(root);
    assert_eq!(again.add(&mut p, &path).unwrap(), f);
    again.publish().unwrap();
    again.finish();
    assert_eq!(fs::read(path).unwrap(), REGULAR);
}

#[test]
fn rollback_on_failed_save_and_retry() {
    let tmp = tempdir().unwrap();
    let path = input(tmp.path(), "Regular.ttf", REGULAR);
    let mut store = Store::open(&tmp.path().join("preview")).unwrap();
    store
        .edit(|d| {
            d.active_mut()
                .settings
                .insert("unrelated".into(), "safe".into());
            Ok(())
        })
        .unwrap();
    let root = store.root().to_owned();
    let state = root.join("kinno.state");
    let prior = fs::read(&state).unwrap();
    #[cfg(target_os = "macos")]
    let lock = test_store::deny_save(&state);
    #[cfg(windows)]
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&state)
        .unwrap();
    {
        let mut candidate = store.data().clone();
        let mut b = Batch::new(&root);
        b.add(candidate.active_mut(), &path).unwrap();
        b.publish().unwrap();
        assert!(
            store
                .edit(|d| {
                    *d = candidate;
                    Ok(())
                })
                .is_err()
        );
    }
    drop(lock);
    assert_eq!(fs::read(&state).unwrap(), prior);
    assert!(!copy(&root, 1, REGULAR).exists());
    assert!(fonts::list(store.data().active()).unwrap().is_empty());
    let mut candidate = store.data().clone();
    let mut b = Batch::new(&root);
    let id = b.add(candidate.active_mut(), &path).unwrap().id;
    b.publish().unwrap();
    store
        .edit(|d| {
            *d = candidate;
            Ok(())
        })
        .unwrap();
    b.finish();
    let reopened = Store::open(&root).unwrap();
    assert_eq!(
        fonts::preview(&root, reopened.data().active(), &id).unwrap(),
        REGULAR
    );
    assert_eq!(reopened.data().active().settings["unrelated"], "safe");
    let mut b = Batch::new(&root);
    b.add(&mut Profile::new(1, "A"), &path).unwrap();
    b.publish().unwrap();
    drop(b);
    assert_eq!(fs::read(copy(&root, 1, REGULAR)).unwrap(), REGULAR);
}

#[test]
fn exact_migration_never_attaches_unselected_font_or_foreign_index() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = source(root);
    let mut d = Data::default();
    d.profiles[0] = selected(1);
    let mut other = Profile::new(2, "B");
    other.settings.insert(KEY.into(), "forged".into());
    d.profiles.push(other);
    let mut batch = migrate(root, &legacy, &mut d, None);
    assert_eq!(batch.count(), 1);
    batch.publish().unwrap();
    batch.finish();
    let f = fonts::list(d.active()).unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!((&*f[0].id, &*f[0].name), (FONT, DISPLAY));
    assert_eq!(d.active().settings[FACE], FONT);
    assert!(fonts::list(&d.profiles[1]).unwrap().is_empty());
    assert!(!copy(root, 2, REGULAR).exists());
    assert!(!copy(root, 1, BOLD).exists());
    assert_eq!(fonts::preview(root, d.active(), FONT).unwrap(), REGULAR);
    let mut b = Batch::new(root);
    let reimport = b
        .add(d.active_mut(), &input(root, "Alias.TTF", REGULAR))
        .unwrap();
    assert_eq!(reimport, f[0]);
    drop(b);
    assert_eq!(
        fs::read(legacy.join("subtitle-fonts").join(FONT)).unwrap(),
        REGULAR
    );
}

#[test]
fn malformed_and_oversize_inputs_do_not_create_candidates() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut p = Profile::new(1, "A");
    for bad in [
        "custom-../../unsafe",
        "custom-000000000000000000000000000000000000",
        "custom-0000000G-0000-0000-0000-000000000000",
        "custom-",
    ] {
        assert!(!fonts::is_custom(bad));
    }
    let mut overlap = REGULAR.to_vec();
    overlap.copy_within(20..24, 36);
    let mut damaged = REGULAR.to_vec();
    damaged[12_345] ^= 1;
    let mut overflow = REGULAR.to_vec();
    overflow[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut oversized = REGULAR.to_vec();
    oversized.resize(MAX_BYTES + 1, 0);
    let mut b = Batch::new(root);
    for bad in [
        &[][..],
        b"OTTOabcdefgh",
        b"ttcfabcdefgh",
        &REGULAR[..256],
        &overlap,
        &damaged,
        &overflow,
        &oversized,
    ] {
        assert!(b.add(&mut p, &input(root, "broken.otf", bad)).is_err());
    }
    assert!(b.add(&mut p, &input(root, "wrong.woff", REGULAR)).is_err());
    assert!(
        b.add(&mut p, Path::new(r"\\server-not-used\share\font.ttf"))
            .is_err()
    );
    assert!(b.add(&mut p, Path::new(r"Z:relative.ttf")).is_err());
    assert_eq!(b.count(), 0);
    assert!(!p.settings.contains_key(KEY));
    assert!(!root.join("caption-fonts").exists());
    // Padding is outside every sfnt record. Exactly 10 MiB is still allowed.
    oversized.truncate(MAX_BYTES);
    let path = input(root, "At limit.ttf", &oversized);
    let font = b.add(&mut p, &path).unwrap();
    b.publish().unwrap();
    b.finish();
    assert_eq!(fonts::preview(root, &p, &font.id).unwrap().len(), MAX_BYTES);
}

#[cfg(windows)]
#[test]
fn locked_files_hardlinks_and_content_collisions_fail_closed() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut p = Profile::new(1, "A");
    let font = input(root, "Inter.ttf", REGULAR);
    let locked = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&font)
        .unwrap();
    assert!(Batch::new(root).add(&mut p, &font).is_err());
    drop(locked);
    fs::hard_link(&font, root.join("same-file.ttf")).unwrap();
    assert!(Batch::new(root).add(&mut p, &font).is_err());
    let single = input(root, "single.ttf", REGULAR);
    let path = copy(root, 1, REGULAR);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, BOLD).unwrap();
    assert!(Batch::new(root).add(&mut p, &single).is_err());
    assert_eq!(fs::read(&path).unwrap(), BOLD);
    assert!(!p.settings.contains_key(KEY));
    fs::rename(&path, root.join("preserved")).unwrap();
    let mut b = Batch::new(root);
    let face = b.add(&mut p, &single).unwrap();
    b.publish().unwrap();
    b.finish();
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(fonts::preview(root, &p, &face.id).is_err());
    assert!(Batch::new(root).add(&mut p.clone(), &single).is_err());
    drop(lock);
    fs::write(&path, BOLD).unwrap();
    assert!(fonts::preview(root, &p, &face.id).is_err());
    assert!(fonts::activate(root, &p, &face.id).is_err());
    assert_eq!(fs::read(&single).unwrap(), REGULAR);
}

#[cfg(windows)]
#[test]
fn rejects_junction_in_source_or_private_directory() {
    use std::{os::windows::process::CommandExt, process::Command};
    let tmp = tempdir().unwrap();
    let external = tmp.path().join("other");
    let root = tmp.path().join("preview");
    fs::create_dir(&external).unwrap();
    fs::create_dir(&root).unwrap();
    let font = input(&external, "Example.ttf", REGULAR);
    let alias = root.join("caption-fonts");
    // New-Item creates a directory junction on NTFS without a privileged
    // symlink grant. Only disposable fixture paths are passed to PowerShell.
    let result=Command::new("powershell.exe").creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command",
               "New-Item -ItemType Junction -Path $env:FONT_ALIAS -Target $env:FONT_FIXTURE -ErrorAction Stop | Out-Null"])
        .env("FONT_ALIAS",&alias).env("FONT_FIXTURE",&external).status().unwrap();
    assert!(result.success());
    let mut p = Profile::new(1, "A");
    assert!(Batch::new(&root).add(&mut p, &font).is_err());
    assert_eq!(fs::read_dir(&external).unwrap().count(), 1);
    let indirect = root.join("indirect");
    fs::rename(&alias, &indirect).unwrap();
    assert!(
        Batch::new(&root)
            .add(&mut p, &indirect.join("Example.ttf"))
            .is_err()
    );
    assert!(!p.settings.contains_key(KEY));
    assert_eq!(fs::read(&font).unwrap(), REGULAR);
    fs::remove_dir(&indirect).unwrap();
}

#[test]
fn malformed_private_metadata_never_becomes_a_path() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut p = selected(1);
    let sentinel = input(root, "outside", b"untouched");
    for value in [
        json!({"slot":1,"entries":[{"digest":"../../outside","font":{"name":"x","family":"Inter","id":FONT}}]}),
        json!({"slot":1,"entries":[],"future":true}),
        json!({"slot":2,"entries":[]}),
    ] {
        p.settings.insert(KEY.into(), value.to_string());
        let before = p.clone();
        assert!(fonts::list(&p).is_err());
        assert!(fonts::remove(&mut p, FONT).is_err());
        assert!(fonts::preview(root, &p, FONT).is_err());
        assert!(p == before);
    }
    assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
}

#[test]
fn optional_missing_bad_or_ambiguous_copies_preserve_unrelated_settings() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = source(root);
    let dir = legacy.join("subtitle-fonts");
    let mut d = Data::default();
    d.profiles[0] = selected(1);
    d.active_mut().settings.insert("newer".into(), "yes".into());
    let before = d.clone();
    for index in [
        "{".to_string(),
        json!([{"id":FONT,"name":"x"},{"id":FONT,"name":"y"}]).to_string(),
        json!([{"id":"../outside","name":"x"}]).to_string(),
    ] {
        input(&dir, "fonts.json", index.as_bytes());
        assert_eq!(migrate(root, &legacy, &mut d, None).count(), 0);
        assert!(d == before);
    }
    input(
        &dir,
        "fonts.json",
        json!([{"id":FONT,"name":DISPLAY}]).to_string().as_bytes(),
    );
    input(&dir, FONT, b"unsupported");
    assert_eq!(migrate(root, &legacy, &mut d, None).count(), 0);
    assert_eq!(migrate(root, &root.join("absent"), &mut d, None).count(), 0);
    assert!(d == before);
    assert!(fonts::missing(root, d.active()).contains(FONT));
}

#[test]
fn repair_checks_slot_identity_selection_and_existing_digest() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = source(root);
    let mut target = selected(1);
    target.settings.insert("newer".into(), "preserve".into());
    let ids = fonts::missing(root, &target)
        .into_iter()
        .map(|id| (1, id))
        .collect();
    let mut d = Data {
        profiles: vec![selected(1), selected(2)],
        ..Default::default()
    };
    let mut b = migrate(root, &legacy, &mut d, Some(&ids));
    assert_eq!(b.count(), 1);
    assert_eq!(
        fonts::merge_repaired(root, &mut target, &d.profiles[1]).unwrap(),
        0
    );
    assert!(fonts::merge_repaired(root, &mut selected(2), d.active()).is_err());
    assert!(fonts::merge_repaired(root, &mut Profile::new(1, "A"), d.active()).is_err());
    assert_eq!(
        fonts::merge_repaired(root, &mut target, d.active()).unwrap(),
        1
    );
    assert_eq!(target.settings["newer"], "preserve");
    b.publish().unwrap();
    b.finish();
    assert!(fonts::missing(root, &target).is_empty());
    assert!(fonts::merge_repaired(root, &mut target, d.active()).is_err());
    // Simulate a lost private payload without touching legacy files.
    fs::rename(copy(root, 1, REGULAR), root.join("lost")).unwrap();
    let mut replacement = Data::default();
    replacement.profiles[0] = selected(1);
    let swapped = root.join("different-copy");
    fs::create_dir(&swapped).unwrap();
    let changed = source(&swapped);
    input(&changed.join("subtitle-fonts"), FONT, BOLD);
    let wrong = migrate(root, &changed, &mut replacement, Some(&ids));
    assert!(fonts::merge_repaired(root, &mut target, replacement.active()).is_err());
    drop(wrong);
    let mut correct = migrate(root, &legacy, &mut replacement, Some(&ids));
    assert_eq!(
        fonts::merge_repaired(root, &mut target, replacement.active()).unwrap(),
        1
    );
    correct.publish().unwrap();
    correct.finish();
    assert_eq!(fonts::preview(root, &target, FONT).unwrap(), REGULAR);
}

#[test]
fn cancellation_and_abandoned_prepared_copies() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = source(root);
    let mut d = Data::default();
    d.profiles[0] = selected(1);
    let alive = AtomicBool::new(false);
    let mut b = Batch::new(root);
    assert!(b.import(&legacy, &mut d, &alive, None).is_err());
    alive.store(true, Ordering::Release);
    assert_eq!(b.import(&legacy, &mut d, &alive, None).unwrap(), 1);
    drop(b);
    assert!(!copy(root, 1, REGULAR).exists());
    assert_eq!(
        fs::read(legacy.join("subtitle-fonts").join(FONT)).unwrap(),
        REGULAR
    );
}

#[test]
fn preview_bytes_layout_in_headless_egui_without_fallback() {
    use eframe::egui::{Color32, Context, FontData, FontDefinitions, FontFamily, FontId};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut p = Profile::new(1, "Fixture");
    let mut batch = Batch::new(root);
    let source = input(root, "Normal.ttf", REGULAR);
    let (font, bytes) = batch.add_preview(&mut p, &source).unwrap();
    assert_eq!(bytes, REGULAR);
    fs::write(&source, BOLD).unwrap();
    batch.publish().unwrap();
    batch.finish();
    assert_eq!(fonts::preview(root, &p, &font.id).unwrap(), bytes);
    let ctx = Context::default();
    let mut defs = FontDefinitions::default();
    let only = FontFamily::Name("Test face".into());
    defs.font_data
        .insert(font.id.clone(), FontData::from_owned(bytes).into());
    defs.families.insert(only.clone(), vec![font.id.clone()]);
    ctx.set_fonts(defs);
    let _ = ctx.run(Default::default(), |ctx| {
        let id = FontId::new(24., only.clone());
        ctx.fonts_mut(|faces| {
            assert!(faces.has_glyph(&id, 'M'));
            let galley = faces.layout_no_wrap("Morning".into(), id, Color32::WHITE);
            assert!(galley.size().x > 35. && galley.size().y > 12.);
            assert_eq!(galley.rows.len(), 1);
        });
    });
}

#[test]
fn process_exit_releases_only_unpublished_reservation() {
    use std::{env, process};
    const MARK: &str = "KINNO_FONT_UNPUBLISHED_FIXTURE";
    if let Some(path) = env::var_os(MARK) {
        let root = PathBuf::from(path);
        assert_eq!(root.parent(), Some(env::temp_dir().as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("kinno-unpublished-test-")
        );
        let mut p = Profile::new(1, "Fixture");
        let mut batch = Batch::new(&root);
        batch.add(&mut p, &root.join("Original.ttf")).unwrap();
        assert_eq!(batch.count(), 1);
        process::exit(29);
    }
    let tmp = tempfile::Builder::new()
        .prefix("kinno-unpublished-test-")
        .tempdir()
        .unwrap();
    let root = tmp.path();
    let original = input(root, "Original.ttf", REGULAR);
    let slot = root.join("caption-fonts/1");
    fs::create_dir_all(&slot).unwrap();
    let sibling = input(&slot, "unrelated", b"keep");
    let status = process::Command::new(env::current_exe().unwrap())
        .env(MARK, root)
        .args([
            "--exact",
            "process_exit_releases_only_unpublished_reservation",
        ])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(29));
    assert_eq!(fs::read_dir(&slot).unwrap().count(), 1);
    assert_eq!(fs::read(&sibling).unwrap(), b"keep");
    assert_eq!(fs::read(&original).unwrap(), REGULAR);
}
