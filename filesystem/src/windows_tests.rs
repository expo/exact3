// @ref LLP 1030.002 D4 — these run without symlink privilege or Developer Mode.
use super::tests::{Fixture, TOKEN};
use super::*;
use std::fs;
use std::path::Path;
use std::process::Command;

fn junction(target: &Path, link: &Path) {
    // Paths travel through environment values, never parsed PowerShell source.
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "New-Item -ItemType Junction -Path $env:EXACT_TEST_JUNCTION_LINK -Value $env:EXACT_TEST_JUNCTION_TARGET -ErrorAction Stop | Out-Null"])
        .env("EXACT_TEST_JUNCTION_TARGET", target)
        .env("EXACT_TEST_JUNCTION_LINK", link)
        .output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn seeded_cache_stream_lock_follows_the_directory() {
    let f = Fixture::new();
    let dir = f.dir("cache");
    let first = dir.lock_stream().unwrap();
    first.lock().unwrap();
    assert_eq!(identity(&first).unwrap(), identity(&dir.0).unwrap());
    fs::rename(f.path("cache"), f.path("moved")).unwrap();
    let other = f.dir("moved").lock_stream().unwrap();
    assert!(matches!(
        other.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    let replacement = f.dir("cache").lock_stream().unwrap();
    replacement.try_lock().unwrap();
    drop(first);
    other.try_lock().unwrap();
    assert!(dir.names().unwrap().is_empty());
    fs::remove_dir(f.path("cache")).unwrap();
}

#[test]
fn seeded_private_cache_creation() {
    let f = Fixture::new();
    let root = f.dir("cache");
    let dir = root.private_child("stage").unwrap();
    assert_eq!(
        root.private_child("stage").err().unwrap().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    dir.private_file("marker").unwrap();
    assert!(dir.private_file("marker").is_err());
    let verify = r#"
        $acl = Get-Acl -LiteralPath $env:EXACT_TEST_PATH -ErrorAction Stop
        $sid = [Security.Principal.SecurityIdentifier]
        $user = [Security.Principal.WindowsIdentity]::GetCurrent().User
        $rules = $acl.GetAccessRules($true, $true, $sid)
        if (!$acl.AreAccessRulesProtected -or $acl.GetOwner($sid) -ne $user -or
            $rules.Count -ne 1 -or $rules[0].IdentityReference -ne $user -or
            $rules[0].AccessControlType -ne 'Allow' -or
            $rules[0].FileSystemRights -ne 'FullControl') { throw $acl.Sddl }
    "#;
    for path in ["cache/stage", "cache/stage/marker"] {
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", verify])
            .env("EXACT_TEST_PATH", f.path(path))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn seeded_file_change_with_restored_write_time() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, SetFileInformationByHandle, FILE_BASIC_INFO,
    };
    let f = Fixture::new();
    let dir = f.dir("cache");
    let path = f.path("cache/file");
    fs::write(&path, b"abcd").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    // Two writes can fall in one clock tick. Seed a distinct prior status time.
    let file = fs::File::options().write(true).open(&path).unwrap();
    let basic = FILE_BASIC_INFO {
        ChangeTime: 116444736000000000,
        ..Default::default()
    };
    // SAFETY: the live file and initialized FileBasicInfo buffer outlive the call.
    assert_ne!(
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_ref(&basic).cast(),
                std::mem::size_of_val(&basic) as u32,
            )
        },
        0
    );
    drop(file);
    let (before, write, change) = dir.kind_with_times("file").unwrap();
    assert_eq!(change, basic.ChangeTime);
    fs::write(&path, b"efgh").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let (after, restored, changed) = dir.kind_with_times("file").unwrap();
    assert_eq!(before.identity, after.identity);
    assert_eq!(before.len, after.len);
    assert_eq!(write, restored);
    assert_ne!(change, changed);
    junction(&f.path("cache"), &f.path("cache/loop"));
    assert!(dir.kind_with_times("loop").is_err());
}

#[test]
fn unicode_tree_copy_and_immutable_bytes() {
    let f = Fixture::new();
    let root = f.dir("café assets");
    let (dir, leaf) = root.parent("textures 雪/été.bin", true).unwrap();
    dir.write(&leaf, b"\0\x01\xffpixels", true, TOKEN).unwrap();
    assert_eq!(
        dir.write(&leaf, b"\0\x01\xffpixels", true, TOKEN).unwrap(),
        "present"
    );
    assert!(dir.write(&leaf, b"other", true, TOKEN).is_err());
    let tree = operate(&root, &json!({"op":"tree"}), None).unwrap();
    assert_eq!(
        tree["textures 雪/été.bin"],
        STANDARD.encode(b"\0\x01\xffpixels")
    );
    operate(
        &root,
        &json!({"op":"copy", "target":f.path("copied café"), "token":TOKEN}),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::read(f.path("copied café/textures 雪/été.bin")).unwrap(),
        b"\0\x01\xffpixels"
    );
    assert_eq!(dir.names().unwrap(), vec!["été.bin"]);
    assert_eq!(dir.names().unwrap(), vec!["été.bin"]);
}

#[test]
fn directory_enumeration_crosses_buffers_and_restarts() {
    let f = Fixture::new();
    let root = f.dir("many files");
    let expected: Vec<_> = (0..600)
        .map(|index| format!("{index:04}-{}.bin", "雪".repeat(60)))
        .collect();
    for name in &expected {
        fs::write(f.path("many files").join(name), b"payload").unwrap();
    }
    // More than two 64 KiB native enumeration buffers, with variable UTF-16 names.
    assert_eq!(root.names().unwrap(), expected);
    assert_eq!(root.names().unwrap(), expected);
}

#[test]
fn invalid_windows_names_fail_before_io() {
    let f = Fixture::new();
    let root = f.dir("root");
    for name in [
        "", ".", "..", "a/b", "a\\b", "a:stream", "name.", "name ", "NUL", "con.txt", "COM1",
        "lpt²", "a\0b",
    ] {
        assert!(root.read(name).is_err(), "read {name:?}");
        assert!(
            root.write(name, b"wrong", false, TOKEN).is_err(),
            "write {name:?}"
        );
    }
    for path in ["../escape", "/root", "a//b", "a/NUL", "a/./b", "a\0b"] {
        assert!(root.parent(path, true).is_err(), "parent {path:?}");
    }
    assert!(root.names().unwrap().is_empty());
    for path in [
        "C:relative",
        "\\\\server\\share",
        "\\\\?\\UNC\\server\\share",
        "\\\\.\\C:\\",
        "\\\\?\\Volume{00000000-0000-0000-0000-000000000000}\\",
    ] {
        assert!(Directory::root(path, false).is_err(), "{path:?}");
    }
}

#[test]
fn a_verbatim_drive_root_is_the_drive_path() {
    let f = Fixture::new();
    f.dir("root")
        .write("value", b"bytes", false, TOKEN)
        .unwrap();
    let canonical = fs::canonicalize(f.path("root")).unwrap();
    let verbatim = canonical.to_str().unwrap();
    assert!(verbatim.starts_with("\\\\?\\"), "{verbatim}");
    assert_eq!(
        Directory::root(verbatim, false)
            .unwrap()
            .read("value")
            .unwrap(),
        b"bytes"
    );
    for path in [
        format!("{verbatim}\\.\\"),
        format!("{verbatim}\\..\\root"),
        format!("{verbatim}/nested"),
    ] {
        assert!(Directory::root(&path, false).is_err(), "{path:?}");
    }
}

#[test]
fn seeded_confined_origin_uses_the_held_root_and_only_missing_names_are_absent() {
    use std::io::{ErrorKind, Read};
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let root = f.dir("origin");
    f.dir("origin/trust");
    fs::write(f.path("origin/trust/雪.txt"), b"held").unwrap();
    fs::rename(f.path("origin"), f.path("old")).unwrap();
    f.dir("origin/trust");
    fs::write(f.path("origin/trust/雪.txt"), b"replacement").unwrap();
    let open = |name: &str| directory::open_confined(&root.0, Path::new(name));
    let mut bytes = Vec::new();
    open(r"trust\雪.txt")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"held");
    let file = open("trust/雪.txt").unwrap();
    assert_eq!(
        directory::open_confined(&file, Path::new("child"))
            .unwrap_err()
            .kind(),
        ErrorKind::Other
    );
    drop(file);
    for missing in ["trust/missing", "missing/page"] {
        assert_eq!(open(missing).unwrap_err().kind(), ErrorKind::NotFound);
    }
    junction(&f.path("origin/trust"), &f.path("old/link"));
    for bad in [
        "link/雪.txt",
        "link",
        "trust",
        "../origin/trust/雪.txt",
        r"C:\absent",
        "missing/../page",
        "missing/NUL",
        "trust/雪.txt:stream",
        "trust/雪.txt/child",
    ] {
        assert_ne!(open(bad).unwrap_err().kind(), ErrorKind::NotFound, "{bad}");
    }
    let _busy = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(f.path("old/trust/雪.txt"))
        .unwrap();
    assert_ne!(
        open("trust/雪.txt").unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn junctions_are_refused_at_root_intermediate_and_leaf() {
    let f = Fixture::new();
    let root = f.dir("assets");
    let outside = f.dir("outside");
    outside.write("secret", b"private", false, TOKEN).unwrap();
    junction(&f.path("outside"), &f.path("assets/linked"));
    assert!(Directory::root(f.path("assets/linked").to_str().unwrap(), false).is_err());
    assert!(root.parent("linked/secret", false).is_err());
    assert!(root.read("linked").is_err());
    assert!(root.write("linked", b"wrong", false, TOKEN).is_err());
    assert!(operate(&root, &json!({"op":"tree"}), None).is_err());
    assert_eq!(outside.read("secret").unwrap(), b"private");
}

#[test]
fn held_parent_survives_rename_and_junction_replacement() {
    let f = Fixture::new();
    let root = f.dir("root");
    let outside = f.dir("outside");
    outside.write("secret", b"private", false, TOKEN).unwrap();
    let (parent, leaf) = root.parent("nested/value", true).unwrap();
    fs::rename(f.path("root/nested"), f.path("root/held")).unwrap();
    junction(&f.path("outside"), &f.path("root/nested"));
    parent.write(&leaf, b"public", false, TOKEN).unwrap();
    assert_eq!(parent.names().unwrap(), vec!["value"]);
    assert_eq!(fs::read(f.path("root/held/value")).unwrap(), b"public");
    assert!(root.parent("nested/secret", false).is_err());
    assert!(!f.path("outside/value").exists());
}

#[test]
fn final_file_replaced_by_junction_refuses_read_and_commit() {
    let f = Fixture::new();
    let root = f.dir("root");
    let outside = f.dir("outside");
    outside.write("secret", b"private", false, TOKEN).unwrap();
    root.write("value", b"original", false, TOKEN).unwrap();
    let result = root.write_checked("value", b"candidate", false, TOKEN, || {
        fs::remove_file(f.path("root/value"))?;
        junction(&f.path("outside"), &f.path("root/value"));
        assert!(root.read("value").is_err());
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(outside.read("secret").unwrap(), b"private");
    assert_eq!(root.names().unwrap(), vec!["value"]);
}

#[test]
fn locks_exclude_replaced_owners_and_durable_heads_refuse() {
    let f = Fixture::new();
    let root = f.dir("root");
    let lock = Lock::acquire(&root, ".retained/.lock", TOKEN).unwrap();
    assert!(lock.verify(&root).is_ok());
    assert!(Lock::acquire(&root, ".retained/.lock", TOKEN).is_err());
    fs::rename(f.path("root/.retained/.lock"), f.path("root/old-lock")).unwrap();
    let successor = Lock::acquire(&root, ".retained/.lock", "successor").unwrap();
    assert!(lock.verify(&root).is_err());
    drop(lock);
    assert!(successor.verify(&root).is_ok());
    let error = operate(&root, &json!({"op":"head"}), None).unwrap_err();
    assert!(error.to_string().contains("not qualified on Windows"));
    drop(successor);
    let lock = Lock::acquire(&root, ".retained/.lock", TOKEN).unwrap();
    match fs::rename(f.path("root/.retained"), f.path("root/old-dir")) {
        Ok(()) => {
            let _other = Lock::acquire(&root, ".retained/.lock", TOKEN).unwrap();
            assert!(lock.verify(&root).is_err());
        }
        // NTFS can refuse renaming a directory with an open locked child.
        Err(error) => {
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert!(lock.verify(&root).is_ok());
        }
    }
}

#[test]
fn resident_reads_reopen_roots_and_disallow_mutations() {
    let f = Fixture::new();
    f.dir("root")
        .write("value", b"first", false, TOKEN)
        .unwrap();
    let request = json!({"op":"get", "root":f.path("root"), "path":"value"});
    assert_eq!(read_request(&request).unwrap(), STANDARD.encode("first"));
    fs::rename(f.path("root"), f.path("old")).unwrap();
    f.dir("root")
        .write("value", b"second", false, TOKEN)
        .unwrap();
    assert_eq!(read_request(&request).unwrap(), STANDARD.encode("second"));
    assert!(read_request(&json!({"op":"put"})).is_err());
}
