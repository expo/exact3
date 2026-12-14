use super::*;
use crate::cache::{check_manifest, fast};
use crate::{Component, Manifest, Target};
use std::fs;

#[test]
fn seeded_windows_cache_writer() {
    use crate::cache::{lock, publish, stage, write_tree};
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    assert!(lock_existing(&cache).unwrap().is_none());
    assert!(!cache.exists());
    fs::create_dir(&cache).unwrap();
    let cache = fs::canonicalize(cache).unwrap();
    let guard = lock(&cache).unwrap();
    let contender = open_root(&cache).unwrap().lock_stream().unwrap();
    assert!(matches!(
        contender.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    let tree = stage(&cache, "pin").unwrap();
    let collision = stage(&cache, "pin").unwrap();
    assert_ne!(tree, collision);
    let files = Files::from([
        ("manifest.json".into(), (b"{}".to_vec(), false)),
        ("bin/exact.exe".into(), (b"first".to_vec(), true)),
        ("bin/data".into(), (b"second".to_vec(), false)),
    ]);
    let entry = cache.join("pin");
    write_private(&collision.join("manifest.json"), b"prior").unwrap();
    assert!(write_tree(&collision, "pin", 42, files.clone()).is_err());
    assert_eq!(fs::read(collision.join("manifest.json")).unwrap(), b"prior");
    assert!(!collision.join(".complete.json").exists());
    write_tree(&tree, "pin", 42, files).unwrap();
    assert!(publish(&tree, &entry).unwrap());
    assert!(fast(&entry, "pin").unwrap());
    assert_eq!(fs::read(entry.join("bin/exact.exe")).unwrap(), b"first");
    assert!(matches!(
        contender.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(guard);
    contender.try_lock().unwrap();
}

#[test]
fn seeded_windows_stamp_matches_native_metadata() {
    use std::time::{Duration, UNIX_EPOCH};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = root.join("helper.EXE");
    fs::write(&path, b"abcd").unwrap();
    // Separate the write and change times without waiting for a clock tick.
    let time = UNIX_EPOCH + Duration::new(1_600_000_000, 123_456_700);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    let dir = Directory(directory(CWD, root).unwrap());
    let (kind, write, change) = dir.kind_with_times("helper.EXE").unwrap();
    assert_ne!(write, change);
    let mut files = BTreeMap::new();
    stamps(root, root, &mut files).unwrap();
    let stamp = &files["helper.EXE"];
    assert_eq!(stamp.modified, (1_600_000_000, 123_456_700));
    assert_eq!(stamp.changed, timestamp(change));
    assert_eq!((stamp.device, stamp.inode), kind.identity);
    assert_ne!(stamp.mode & 0o111, 0);
}

#[test]
fn seeded_windows_cache_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("bin")).unwrap();
    let exe = root.join("bin/exact.exe");
    fs::write(&exe, b"abcd").unwrap();
    let mut manifest = Manifest {
        version: 2,
        commit: "a".repeat(40),
        target: Target::WindowsX64.tag().into(),
        component: Component::Core,
        parts: BTreeMap::new(),
        files: BTreeMap::from([(
            "bin/exact.exe".into(),
            crate::File {
                bytes: 4,
                executable: true,
                sha256: crate::digest(b"abcd"),
            },
        )]),
    };
    let bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(root.join("manifest.json"), &bytes).unwrap();
    let files = check_manifest(root, &manifest).unwrap();
    let mut marker = Complete::verified("pin", 42, crate::digest(&bytes), files);
    let at = root.join(".complete.json");
    let save = |m: &Complete| fs::write(&at, serde_json::to_vec(m).unwrap()).unwrap();
    save(&marker);
    assert!(fast(root, "pin").unwrap());
    let canonical = fs::canonicalize(root).unwrap();
    assert_eq!(fs::read(canonical.join("bin/exact.exe")).unwrap(), b"abcd");
    assert!(
        crate::cache::without_archive(&canonical, "pin", &manifest.target)
            .unwrap()
            .is_some()
    );
    let stamp = marker.files.get_mut("bin/exact.exe").unwrap();
    let original = stamp.changed;
    stamp.changed.1 ^= 100;
    save(&marker);
    assert!(!fast(root, "pin").unwrap());
    marker.files.get_mut("bin/exact.exe").unwrap().changed = original;
    save(&marker);
    fs::rename(&exe, root.join("prior")).unwrap();
    fs::write(&exe, b"abcd").unwrap();
    assert_eq!(
        fast(root, "pin").unwrap_err().code,
        "toolchain.manifest-mismatch"
    );
    fs::remove_file(root.join("prior")).unwrap();
    assert!(!fast(root, "pin").unwrap());
    let replaced = check_manifest(root, &manifest).unwrap();
    assert_ne!(
        marker.files["bin/exact.exe"].inode,
        replaced["bin/exact.exe"].inode
    );
    manifest.files.get_mut("bin/exact.exe").unwrap().executable = false;
    assert!(check_manifest(root, &manifest)
        .unwrap_err()
        .reason
        .contains("mode"));
    manifest.component = Component::Browser;
    manifest.target = "any".into();
    fs::create_dir_all(root.join("session/web")).unwrap();
    fs::write(root.join("session/web/helper.mjs"), b"export {}").unwrap();
    manifest.files.insert(
        "session/web/helper.mjs".into(),
        crate::File {
            bytes: 9,
            executable: true,
            sha256: crate::digest(b"export {}"),
        },
    );
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    check_manifest(root, &manifest).unwrap();
    fs::write(&at, b"{").unwrap();
    assert!(!fast(root, "pin").unwrap());
    fs::remove_file(&at).unwrap();
    fs::create_dir(&at).unwrap();
    assert_eq!(
        fast(root, "pin").unwrap_err().code,
        "toolchain.incomplete-cache"
    );
}
