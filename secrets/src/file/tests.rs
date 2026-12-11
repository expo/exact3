use super::*;
#[cfg(unix)]
use crate::{CredentialLease, LeasedBackend};
#[cfg(unix)]
use std::collections::BTreeSet;

pub(super) fn private_tempdir() -> tempfile::TempDir {
    #[cfg(unix)]
    let temp = {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
    };
    #[cfg(not(unix))]
    let temp = tempfile::tempdir();
    temp.unwrap()
}

#[cfg(unix)]
const OAUTH_DIR: &str = ".oauth~";

#[cfg(unix)]
#[test]
fn seeded_missing_store_delete_requires_the_ancestor_attachment_flush() {
    for (suffix, replacement) in [
        ("store", false),
        ("app/store", false),
        ("app/store", true),
        ("app/inner/store", true),
    ] {
        let temp = private_tempdir();
        let root = temp.path().join(suffix);
        let store = LoggedFileBackend::new(&root, Default::default());
        store.write_typed("token", Some("original")).unwrap();
        let first = temp.path().join(suffix.split('/').next().unwrap());
        fs::rename(&first, temp.path().join("moved")).unwrap();
        if replacement {
            fs::create_dir(&first).unwrap();
            if suffix == "app/inner/store" {
                fs::create_dir(first.join("inner")).unwrap();
            }
        }
        let ancestor = file_identity(&File::open(temp.path()).unwrap()).unwrap();
        let mut flushes = 0;
        let error = store.write_typed_with("token", None, Directory::open, |file| {
            if file_identity(file)? == ancestor {
                flushes += 1;
                return Err(io::Error::other("test ancestor flush refusal"));
            }
            file.sync_all()
        });
        assert!(
            matches!(error, Err(SecretError::DurabilityUnknown(message)) if message.contains("test ancestor flush refusal"))
        );
        assert_eq!(flushes, 1);
        store.write_typed("token", None).unwrap();
        assert_eq!(first.exists(), replacement);
        assert!(!root.exists());
        assert_eq!(
            fs::read_to_string(
                temp.path()
                    .join("moved")
                    .join(suffix.split_once('/').map_or("", |(_, tail)| tail))
                    .join("token")
            )
            .unwrap(),
            "original"
        );
    }
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
#[test]
fn seeded_search_only_root_reads_a_known_secret_without_following_symlinks() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = private_tempdir();
    let root = temp.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    store.write_typed("token", Some("original")).unwrap();
    let token = root.join("token");
    assert_eq!(
        token.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    symlink("token", root.join("link")).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o300)).unwrap();
    let known = store.read_typed("token");
    let linked = store.read_typed("link");
    assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o300);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(known.unwrap().as_deref(), Some("original"));
    assert!(matches!(linked, Err(SecretError::Io(_))));
}

#[cfg(unix)]
#[test]
fn seeded_missing_delete_preserves_owned_directory_mode() {
    use std::os::unix::fs::PermissionsExt;
    let temp = private_tempdir();
    let root = temp.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    store.write_typed("present", Some("original")).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o550)).unwrap();
    store.write_typed("missing", None).unwrap();
    assert_eq!(
        root.metadata().unwrap().permissions().mode() & 0o7777,
        0o550
    );
    assert_eq!(
        store.read_typed("present").unwrap().as_deref(),
        Some("original")
    );
    store.write_typed("present", None).unwrap();
    assert_eq!(store.read_typed("present").unwrap(), None);
}

#[cfg(unix)]
#[test]
fn seeded_chained_symlink_ancestry_flushes_each_hop() {
    use std::os::unix::fs::symlink;
    let root = private_tempdir();
    let application = root.path().join("application");
    let links = root.path().join("links");
    let data = root.path().join("data/account");
    for directory in [&application, &links, &data] {
        fs::create_dir_all(directory).unwrap();
    }
    symlink("../links/active", application.join("current")).unwrap();
    symlink(&data, links.join("active")).unwrap();
    let store = LoggedFileBackend::new(application.join("current/store"), Default::default());
    store.write_typed("token", Some("initial")).unwrap();
    let mut flushed = Vec::new();
    store
        .write_typed_with(
            "token",
            Some("replacement"),
            Directory::open_ancestor,
            |file| {
                file.sync_all()?;
                flushed.push(file_identity(file)?);
                Ok(())
            },
        )
        .unwrap();
    for hop in [&application, &links] {
        assert!(
            flushed.contains(&path_identity(hop).unwrap()),
            "missing alias hop flush for {hop:?}"
        );
    }
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("replacement")
    );
}

#[cfg(unix)]
#[test]
fn seeded_symlink_parent_traversal_flushes_each_detour() {
    use std::{os::unix::fs::symlink, time::Instant};
    for depth in [1, 8] {
        let root = private_tempdir();
        let detour: PathBuf = std::iter::once("detour")
            .chain(std::iter::repeat_n("child", depth))
            .collect();
        fs::create_dir_all(root.path().join(&detour)).unwrap();
        fs::create_dir(root.path().join("store")).unwrap();
        let alias = root.path().join("alias");
        symlink(detour.join("../".repeat(depth + 1)).join("store"), &alias).unwrap();
        let store = LoggedFileBackend::new(alias.join("secrets"), Default::default());
        store.write_typed("token", Some("original")).unwrap();
        let started = Instant::now();
        let mut flushed = Vec::new();
        store
            .write_typed_with(
                "token",
                Some("replacement"),
                Directory::open_ancestor,
                |file| {
                    file.sync_all()?;
                    flushed.push(file_identity(file)?);
                    Ok(())
                },
            )
            .unwrap();
        let canonical = alias.canonicalize().unwrap();
        let mut expected = canonical
            .ancestors()
            .map(|path| path_identity(path).unwrap())
            .collect::<Vec<_>>();
        expected.extend(
            detour
                .ancestors()
                .skip(1)
                .take(depth)
                .map(|path| path_identity(&root.path().join(path)).unwrap()),
        );
        assert!(
            flushed == expected.repeat(2),
            "expected {} directory flushes at depth {depth}, got {}",
            2 * expected.len(),
            flushed.len()
        );
        assert_eq!(
            store.read_typed("token").unwrap().as_deref(),
            Some("replacement")
        );
        println!(
            "detour depth {depth}, {} additional directory flushes, {:?}",
            2 * depth,
            started.elapsed()
        );
    }
}

#[cfg(unix)]
#[test]
fn seeded_ordinary_read_refuses_leaf_symlinks() {
    use std::os::unix::fs::symlink;
    let temp = private_tempdir();
    let store = LoggedFileBackend::new(temp.path().join("store"), Default::default());
    store.write_typed("token", Some("original")).unwrap();
    let unrelated = temp.path().join("unrelated");
    fs::write(&unrelated, "unrelated").unwrap();
    fs::remove_file(store.dir.join("token")).unwrap();
    symlink(&unrelated, store.dir.join("token")).unwrap();
    assert!(matches!(store.read_typed("token"), Err(SecretError::Io(_))));
}

#[cfg(unix)]
#[test]
fn seeded_ordinary_read_stays_with_the_pinned_root() {
    let temp = private_tempdir();
    let store = LoggedFileBackend::new(temp.path().join("store"), Default::default());
    store.write_typed("token", Some("original")).unwrap();
    let value = store
        .read_typed_with("token", |path| {
            let pinned = Directory::open(path)?;
            fs::rename(path, temp.path().join("moved"))?;
            fs::create_dir(path)?;
            fs::write(path.join("token"), "unrelated")?;
            Ok(pinned)
        })
        .unwrap();
    assert_eq!(value.as_deref(), Some("original"));
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("unrelated")
    );
}

#[cfg(unix)]
#[test]
fn seeded_ordinary_read_refuses_leaf_symlink_after_pinning_root() {
    use std::os::unix::fs::symlink;
    let temp = private_tempdir();
    let store = LoggedFileBackend::new(temp.path().join("store"), Default::default());
    store.write_typed("token", Some("original")).unwrap();
    let unrelated = temp.path().join("unrelated");
    fs::write(&unrelated, "unrelated").unwrap();
    let result = store.read_typed_with("token", |path| {
        let pinned = Directory::open(path)?;
        fs::remove_file(path.join("token"))?;
        symlink(&unrelated, path.join("token"))?;
        Ok(pinned)
    });
    assert!(matches!(result, Err(SecretError::Io(_))));
}

#[cfg(unix)]
#[test]
fn seeded_ordinary_store_follows_parent_symlinks_only() {
    use std::os::unix::fs::symlink;
    let temp = private_tempdir();
    let parent = temp.path().join("parent");
    let alias = temp.path().join("alias");
    fs::create_dir(&parent).unwrap();
    symlink(&parent, &alias).unwrap();
    let store = LoggedFileBackend::new(alias.join("store"), Default::default());
    store.write_typed("token", Some("original")).unwrap();
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("original")
    );
    store.write_typed("token", None).unwrap();
    assert_eq!(store.read_typed("token").unwrap(), None);
    assert!(!parent.join("store/token").exists());
    symlink(parent.join("store"), parent.join("linked_store")).unwrap();
    for path in ["linked_store", "linked_store/"] {
        let linked = LoggedFileBackend::new(alias.join(path), Default::default());
        assert!(linked.read_typed("token").is_err());
        assert!(linked.write_typed("token", Some("replacement")).is_err());
        assert!(linked.write_typed("token", None).is_err());
    }
}

#[test]
fn seeded_staged_metadata_flush_precedes_the_installation_decision() {
    refused_metadata_install(false, false);
    refused_metadata_install(false, true);
    refused_metadata_install(true, false);
}

fn refused_metadata_install(unlink_eio: bool, sync_eio: bool) {
    use std::cell::Cell;
    let temp = private_tempdir();
    let directory = Directory::open(temp.path()).unwrap();
    let metadata = temp.path().join("session");
    let stage = temp.path().join("stage");
    fs::write(&metadata, "previous").unwrap();
    let expired = Cell::new(false);
    let checked = Cell::new(false);
    let cleanup = Cell::new(false);
    let installed = write_file(
        &directory,
        "session",
        Some("replacement"),
        || Ok(("stage", directory.open_stage("stage")?)),
        |stage| {
            assert!(checked.get());
            if unlink_eio {
                return Err(io::Error::from_raw_os_error(5));
            }
            directory.remove(stage)
        },
        |file| {
            if file.metadata()?.is_dir() {
                assert!(checked.get());
                assert!(!stage.exists());
                assert!(!cleanup.replace(true));
                if sync_eio {
                    return Err(io::Error::from_raw_os_error(5));
                }
                return file.sync_all();
            }
            assert_eq!(fs::read_to_string(&stage)?, "replacement");
            file.sync_all()?;
            expired.set(true);
            Ok(())
        },
        |_| {
            assert!(!checked.replace(true));
            assert_eq!(fs::read_to_string(&metadata).unwrap(), "previous");
            Ok(!expired.get())
        },
    )
    .unwrap();
    assert!(checked.get());
    assert_eq!(cleanup.get(), !unlink_eio);
    assert!(!installed);
    assert_eq!(stage.exists(), unlink_eio);
    assert_eq!(fs::read_to_string(metadata).unwrap(), "previous");
}

#[cfg(unix)]
fn open(path: impl Into<PathBuf>) -> OAuthFileStore {
    LoggedFileBackend::new(path, Default::default())
        .file_oauth_store()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn seeded_parent_sync_eio_requires_a_fresh_write_to_flush_the_links() {
    use std::os::unix::fs::MetadataExt;
    let temp = private_tempdir();
    let base = temp.path();
    let outer = base.join("outer");
    let root = outer.join("secrets");
    let oauth = root.join(OAUTH_DIR);

    let identity = |meta: fs::Metadata| (meta.dev(), meta.ino());
    assert!(create_private_dir(&oauth, &mut |parent| {
        let current = identity(parent.metadata()?);
        if outer
            .metadata()
            .is_ok_and(|outer| identity(outer) == current)
        {
            return Err(io::Error::from_raw_os_error(5));
        }
        parent.sync_all()
    })
    .is_err());
    assert!(outer.is_dir());
    assert!(
        root.is_dir(),
        "the next writer must confirm the pending link"
    );
    assert!(!oauth.exists());

    let mut synced = Vec::new();
    create_private_dir(&oauth, &mut |parent| {
        parent.sync_all()?;
        synced.push(identity(parent.metadata()?));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        synced,
        [outer.as_path(), root.as_path()].map(|path| identity(path.metadata().unwrap()))
    );
    create_private_dir(&root, &mut |_| {
        panic!("existing ancestors must not be synced")
    })
    .unwrap();
    let backend = open(root);
    let lease = backend.lease().unwrap();
    lease
        .write_credential("session", Some("committed"))
        .unwrap();
    assert_eq!(
        lease.read_credential("session").unwrap().as_deref(),
        Some("committed")
    );
}

#[cfg(unix)]
#[test]
fn seeded_first_ordinary_write_requires_an_existing_parent_link_to_be_flushed() {
    use std::os::unix::fs::MetadataExt;
    let temp = private_tempdir();
    let root = temp.path().join("store");
    fs::create_dir(&root).unwrap();
    let parent = temp.path().metadata().unwrap();
    let matches_parent = |directory: &File| {
        let meta = directory.metadata().unwrap();
        (meta.dev(), meta.ino()) == (parent.dev(), parent.ino())
    };
    let store = LoggedFileBackend::new(&root, Default::default());
    assert!(matches!(
        store.write_typed_with("ordinary", Some("value"), Directory::open, |directory| {
            assert!(matches_parent(directory));
            Err(io::Error::other("test parent flush failure"))
        }),
        Err(SecretError::Io(_))
    ));
    assert!(fs::read_dir(&root).unwrap().next().is_none());
    let mut flushed = 0;
    store
        .write_typed_with("ordinary", Some("value"), Directory::open, |directory| {
            directory.sync_all()?;
            if matches_parent(directory) {
                assert_eq!(root.join("ordinary").exists(), flushed > 0);
                flushed += 1;
            }
            Ok(())
        })
        .unwrap();
    let moved = temp.path().join("moved");
    fs::rename(&root, &moved).unwrap();
    File::open(temp.path()).unwrap().sync_all().unwrap();
    fs::rename(&moved, &root).unwrap();
    let clone = store.clone();
    assert!(matches!(
        clone.write_typed_with("second", Some("value"), Directory::open, |directory| {
            assert!(matches_parent(directory));
            Err(io::Error::other("test reattached parent flush failure"))
        }),
        Err(SecretError::Io(message)) if message.contains("reattached parent")
    ));
    assert!(!root.join("second").exists());
    clone
        .write_typed_with("second", Some("value"), Directory::open, |directory| {
            directory.sync_all()?;
            flushed += usize::from(matches_parent(directory));
            Ok(())
        })
        .unwrap();
    assert_eq!(flushed, 4);
    assert_eq!(
        store.read_typed("ordinary").unwrap().as_deref(),
        Some("value")
    );
    assert_eq!(
        store.read_typed("second").unwrap().as_deref(),
        Some("value")
    );
}

#[cfg(unix)]
#[test]
fn ordinary_delete_recovers_an_owned_directory_without_read_permission() {
    use std::os::unix::fs::PermissionsExt;
    let temp = private_tempdir();
    let root = temp.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    for mode in [0o300, 0o000] {
        store.write_typed("token", Some("original")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        store.write_typed("token", None).unwrap();
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(store.read_typed("token").unwrap(), None);
    }
}

#[cfg(unix)]
#[test]
fn ordinary_write_recovers_an_owned_directory_without_read_permission() {
    use std::os::unix::fs::PermissionsExt;
    let temp = private_tempdir();
    let root = temp.path().join("store");
    fs::create_dir(&root).unwrap();
    let store = LoggedFileBackend::new(&root, Default::default());
    for mode in [0o300, 0o000] {
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        // geteuid reports whether the open is subject to ordinary owner access checks.
        if unsafe { libc::geteuid() } != 0 {
            assert!(
                matches!(Directory::open(&root), Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
            );
        }
        store.write_typed(".token", Some("app-fixture")).unwrap();
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            store.read_typed(".token").unwrap().as_deref(),
            Some("app-fixture")
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }

    // Keep this exhaustive so an ordinary backend cannot gain OAuth state.
    let LoggedFileBackend { dir, journal } = store;
    assert_eq!(dir, root);
    assert_eq!(journal.lock().unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn seeded_unopenable_containing_directory_refuses_the_first_write() {
    use std::os::unix::fs::PermissionsExt;
    let temp = private_tempdir();
    let base = temp.path().join("base");
    fs::create_dir(&base).unwrap();
    let root = base.join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o300)).unwrap();
    let denied = matches!(open_directory(temp.path()), Err(error)
        if error.kind() == io::ErrorKind::PermissionDenied);
    let result = store.write_typed("token", Some("refused"));
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    if denied {
        assert!(matches!(result, Err(SecretError::Io(_))));
        assert!(!root.exists());
    }
    store.write_typed("token", Some("confirmed")).unwrap();
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("confirmed")
    );
}

#[cfg(unix)]
#[test]
fn ordinary_write_refuses_a_directory_swap_before_installation() {
    for (name, value) in [("write", Some("committed")), ("delete", None)] {
        let parent = private_tempdir();
        let root = parent.path().join("store");
        let moved = parent.path().join("moved");
        fs::create_dir(&root).unwrap();
        fs::write(root.join(name), "original").unwrap();
        let store = LoggedFileBackend::new(&root, Default::default());
        let mut swapped = false;
        let result = store.write_typed_with(name, value, Directory::open, |parent| {
            if !swapped {
                fs::rename(&root, &moved)?;
                fs::create_dir(&root)?;
                fs::write(root.join(name), "replacement")?;
                swapped = true;
            }
            parent.sync_all()
        });
        assert!(
            matches!(result, Err(SecretError::Io(message)) if message.contains("directory moved"))
        );
        assert_eq!(
            Directory::open(&moved)
                .unwrap()
                .read(name)
                .unwrap()
                .as_deref(),
            Some("original")
        );
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), "replacement");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }
}

#[cfg(unix)]
#[test]
fn ordinary_write_refuses_to_create_under_a_write_and_search_only_parent() {
    use std::os::unix::fs::PermissionsExt;
    let parent = private_tempdir();
    let root = parent.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o300)).unwrap();
    let can_read = open_directory(parent.path()).is_ok();
    let attempts = [
        store.write_typed("token", Some("first")),
        store.write_typed("token", Some("second")),
    ];
    let created = root.exists();
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    if !can_read {
        assert!(attempts
            .into_iter()
            .all(|result| matches!(result, Err(SecretError::Io(_)))));
        assert!(!created, "a refused parent open left a directory behind");
    }
    store.write_typed("token", Some("confirmed")).unwrap();
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("confirmed")
    );
}

#[test]
fn seeded_ordinary_parent_open_refusal_never_confirms_or_creates_the_store() {
    let parent = private_tempdir();
    let root = parent.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    for exists in [false, true] {
        if exists {
            fs::create_dir(&root).unwrap();
        }
        for _ in 0..2 {
            let result = store.write_typed_with(
                "token",
                Some("refused"),
                |path| {
                    assert_eq!(path, parent.path());
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "fixture parent open refusal",
                    ))
                },
                File::sync_all,
            );
            assert!(
                matches!(result, Err(SecretError::Io(message)) if message.contains("fixture parent open refusal"))
            );
            assert_eq!(root.exists(), exists);
            assert!(!root.join("token").exists());
        }
    }
    store.write_typed("token", Some("confirmed")).unwrap();
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("confirmed")
    );
}

#[cfg(unix)]
#[test]
fn seeded_permission_repair_refuses_a_symlink_to_an_owned_store() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = private_tempdir();
    let target = temp.path().join("target");
    let link = temp.path().join("link");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o300)).unwrap();
    symlink(&target, &link).unwrap();
    for path in [link.clone(), link.join("")] {
        let store = LoggedFileBackend::new(path, Default::default());
        assert!(matches!(
            store.write_typed("token", Some("refused")),
            Err(SecretError::Io(_))
        ));
        assert!(matches!(store.read_typed("token"), Err(SecretError::Io(_))));
        assert!(matches!(
            store.file_oauth_store().unwrap().lease(),
            Err(SecretError::Io(_))
        ));
    }
    assert_eq!(
        target.metadata().unwrap().permissions().mode() & 0o777,
        0o300
    );
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(fs::read_dir(&target).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn relative_root_stays_pinned_between_metadata_read_and_tombstone_write() {
    const CHILD: &str = "EXACT_TEST_RELATIVE_SECRET_STORE";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file::tests::relative_root_stays_pinned_between_metadata_read_and_tombstone_write",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }

    let temp = private_tempdir();
    let roots = ["original", "other"].map(|name| temp.path().join(name));
    let relative = "secrets";
    for root in &roots {
        fs::create_dir(root).unwrap();
        std::env::set_current_dir(root).unwrap();
        let backend = open(relative);
        let lease = backend.lease().unwrap();
        lease.write_credential("session", Some("login")).unwrap();
        lease
            .write_credential("refresh", Some("fixture-refresh"))
            .unwrap();
    }
    std::env::set_current_dir(&roots[0]).unwrap();
    let backend = open(relative);
    let lease = backend.lease().unwrap();
    assert_eq!(
        lease.read_credential("session").unwrap().as_deref(),
        Some("login")
    );
    std::env::set_current_dir(&roots[1]).unwrap();
    lease
        .write_credential("session", Some("tombstone"))
        .unwrap();
    lease.write_credential("refresh", None).unwrap();

    let [original, other] = roots.map(|path| path.join(relative).join(OAUTH_DIR));
    assert_eq!(
        read_file(&original.join("session")).unwrap().as_deref(),
        Some("tombstone")
    );
    assert!(read_file(&original.join("refresh")).unwrap().is_none());
    assert_eq!(
        read_file(&other.join("session")).unwrap().as_deref(),
        Some("login")
    );
    assert_eq!(
        read_file(&other.join("refresh")).unwrap().as_deref(),
        Some("fixture-refresh")
    );
    std::env::set_current_dir(temp.path()).unwrap();
}

#[cfg(unix)]
#[test]
fn seeded_held_lease_reads_the_open_directory_but_refuses_detached_writes() {
    let root = private_tempdir();
    let backend = open(root.path());
    let oauth = root.path().join(OAUTH_DIR);
    let moved = root.path().join("moved");
    let lease = backend.lease().unwrap();
    lease.write_credential("session", Some("login")).unwrap();
    lease.write_credential("refresh", Some("original")).unwrap();
    assert_eq!(
        lease.read_credential("session").unwrap().as_deref(),
        Some("login")
    );

    fs::rename(&oauth, &moved).unwrap();
    fs::create_dir(&oauth).unwrap();
    fs::write(oauth.join("session"), "replacement").unwrap();
    fs::write(oauth.join("refresh"), "replacement-refresh").unwrap();
    assert_eq!(
        lease.read_credential("session").unwrap().as_deref(),
        Some("login")
    );
    for result in [
        lease.write_credential("session", Some("tombstone")),
        lease.write_credential("refresh", None),
    ] {
        assert!(
            matches!(result, Err(SecretError::Io(message)) if message.contains("directory moved"))
        );
    }
    assert_eq!(fs::read_to_string(moved.join("session")).unwrap(), "login");
    assert_eq!(
        fs::read_to_string(moved.join("refresh")).unwrap(),
        "original"
    );
    assert!(!moved.join(".staging~").exists());
    assert_eq!(
        fs::read_to_string(oauth.join("session")).unwrap(),
        "replacement"
    );
    assert_eq!(
        fs::read_to_string(oauth.join("refresh")).unwrap(),
        "replacement-refresh"
    );
    assert_eq!(fs::read_dir(&oauth).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn seeded_refused_rename_leaves_no_oauth_staging_file() {
    let root = private_tempdir();
    let backend = open(root.path());
    let lease = backend.lease().unwrap();
    let oauth = root.path().join(OAUTH_DIR);
    fs::create_dir(oauth.join("session")).unwrap();
    assert!(matches!(
        lease.write_credential("session", Some("refused")),
        Err(SecretError::Io(_))
    ));
    let names = |dir| {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(names(root.path()), BTreeSet::from([OAUTH_DIR.into()]));
    assert_eq!(
        names(&oauth),
        BTreeSet::from([".lease~".into(), "session".into()])
    );
}

#[cfg(unix)]
#[test]
fn seeded_absent_ordinary_delete_preserves_private_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let actual = [0o557, 0o570, 0o550, 0o300].map(|mode| {
        let temp = private_tempdir();
        let root = temp.path().join("store");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("other"), "unrelated").unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        let store = LoggedFileBackend::new(&root, Default::default());
        let deleted = store.write_typed("missing", None);
        let actual = root.metadata().unwrap().permissions().mode() & 0o7777;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        deleted.unwrap();
        assert_eq!(fs::read_to_string(root.join("other")).unwrap(), "unrelated");
        actual
    });
    assert_eq!(actual, [0o700, 0o700, 0o550, 0o300]);
}

#[cfg(unix)]
#[test]
fn seeded_ordinary_write_requires_postinstall_ancestry_confirmation() {
    let temp = private_tempdir();
    let parent = temp.path().join("parent");
    let moved = temp.path().join("moved");
    let root = parent.join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    store.write_typed("token", Some("original")).unwrap();
    let identity = path_identity(&parent).unwrap();
    let result = store.write_typed_with("token", Some("replacement"), open_parent, |file| {
        if file_identity(file)? == identity
            && fs::read_to_string(root.join("token"))? == "replacement"
        {
            fs::rename(&parent, &moved)?;
            return Err(io::Error::other("test post-install ancestry flush refusal"));
        }
        file.sync_all()
    });
    assert!(
        matches!(result, Err(SecretError::DurabilityUnknown(message)) if message.contains("test post-install ancestry flush refusal"))
    );
    assert_eq!(
        fs::read_to_string(moved.join("store/token")).unwrap(),
        "replacement"
    );
    assert!(!root.exists());
    fs::rename(moved, parent).unwrap();
    store.write_typed("token", Some("replacement")).unwrap();
    assert_eq!(
        store.read_typed("token").unwrap().as_deref(),
        Some("replacement")
    );
}

#[cfg(any(unix, windows))]
#[test]
fn seeded_missing_key_delete_confirms_the_directory_that_lost_the_entry() {
    let temp = private_tempdir();
    let path = temp.path().join("store");
    let store = LoggedFileBackend::new(&path, Default::default());
    #[cfg(unix)]
    let directory = &path;
    #[cfg(windows)]
    let directory = temp.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        store.write_typed("token", Some("present")).unwrap();
        fs::remove_file(path.join("token")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o300)).unwrap();
    }
    let identity = path_identity(directory).unwrap();
    let mut flushes = 0;
    let result = store.write_typed_with("token", None, open_parent, |file| {
        if file_identity(file)? == identity {
            flushes += 1;
            return Err(io::Error::other("test directory flush refusal"));
        }
        file.sync_all()
    });
    assert!(
        matches!(result, Err(SecretError::DurabilityUnknown(message)) if message.contains("test directory flush refusal"))
    );
    assert_eq!(flushes, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        store.write_typed("token", None).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o300);
        assert_eq!(store.read_typed("token").unwrap(), None);
    }
}

#[test]
fn seeded_file_activation_records_the_backend_without_an_unobserved_probe() {
    let root = private_tempdir();
    let store = LoggedFileBackend::new(root.path(), Default::default());
    let journal = store.journal();
    let entries = journal.lock().unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].contains("0600 files"));
    assert!(!entries[0].contains("Secret Service unavailable"));
}

#[test]
fn seeded_new_store_directories_flush_their_parents() {
    for suffix in ["store", "app/store", "app/inner/store"] {
        let temp = private_tempdir();
        let root = temp.path().join(suffix);
        let created: Vec<_> = root
            .ancestors()
            .take_while(|path| *path != temp.path())
            .map(Path::to_path_buf)
            .collect();
        let store = LoggedFileBackend::new(&root, Default::default());
        let mut recorded = vec![false; created.len()];
        store
            .write_typed_with("token", Some("value"), open_parent, |file| {
                let flushed = file_identity(file)?;
                // Each parent flushes its new directory before anything is created inside it.
                let mut inside = root.join("token");
                for (directory, recorded) in created.iter().zip(&mut recorded) {
                    let parent = directory.parent().ok_or_else(missing_parent)?;
                    *recorded |= check_entry(directory, true)?
                        && !inside.exists()
                        && path_identity(parent)? == flushed;
                    inside = directory.clone();
                }
                file.sync_all()
            })
            .unwrap();
        assert!(recorded.iter().all(|recorded| *recorded), "{suffix}");

        let temp = private_tempdir();
        let root = temp.path().join(suffix);
        let first = temp.path().join(suffix.split('/').next().unwrap());
        let base = path_identity(temp.path()).unwrap();
        let store = LoggedFileBackend::new(&root, Default::default());
        let result = store.write_typed_with("token", Some("value"), open_parent, |file| {
            if first.exists() && file_identity(file)? == base {
                return Err(io::Error::other("test new directory flush refusal"));
            }
            file.sync_all()
        });
        assert!(
            matches!(result, Err(SecretError::DurabilityUnknown(message)) if message.contains("test new directory flush refusal"))
        );
        assert!(first.is_dir());
        assert!(!root.join("token").exists());
        store.write_typed("token", Some("value")).unwrap();
        assert_eq!(store.read_typed("token").unwrap().as_deref(), Some("value"));
    }
}

#[test]
fn seeded_missing_store_delete_reports_a_concurrent_store_as_definite() {
    let temp = private_tempdir();
    let root = temp.path().join("store");
    let store = LoggedFileBackend::new(&root, Default::default());
    let mut created = false;
    let result = store.write_typed_with("token", None, open_parent, |file| {
        if !created {
            created = true;
            fs::create_dir(&root)?;
            fs::write(root.join("token"), "concurrent")?;
        }
        file.sync_all()
    });
    assert!(created);
    assert!(matches!(result, Err(SecretError::Io(message)) if message.contains("directory moved")));
    assert_eq!(
        fs::read_to_string(root.join("token")).unwrap(),
        "concurrent"
    );
}

#[cfg(unix)]
#[test]
fn seeded_exposure_marker_replaces_entries_another_writer_could_remove() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    for occupant in ["symlink", "hardlink", "directory", "readable"] {
        let source = private_tempdir();
        let destination = private_tempdir();
        let path = source.path().join(OAUTH_DIR);
        let store = open(source.path());
        let held = store.lease().unwrap();
        held.write_credential("session", Some("original")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o770)).unwrap();
        // Stand in for an entry another writer planted where the marker belongs.
        let marker = path.join(".exposed~");
        match occupant {
            "symlink" => symlink("session", &marker).unwrap(),
            "hardlink" => {
                fs::write(path.join("planted"), "").unwrap();
                fs::set_permissions(path.join("planted"), fs::Permissions::from_mode(0o600))
                    .unwrap();
                fs::hard_link(path.join("planted"), &marker).unwrap();
            }
            "directory" => {
                fs::create_dir(&marker).unwrap();
                fs::write(marker.join("kept"), "").unwrap();
            }
            _ => {
                fs::write(&marker, "").unwrap();
                fs::set_permissions(&marker, fs::Permissions::from_mode(0o644)).unwrap();
            }
        }
        let planted = fs::symlink_metadata(&marker).unwrap();
        let planted = (planted.dev(), planted.ino());
        assert!(
            matches!(open(source.path()).lease(), Err(SecretError::Io(message)) if message.contains("exposed credential directory"))
        );
        let recorded = fs::symlink_metadata(&marker).unwrap();
        assert!(recorded.is_file(), "{occupant}");
        assert_ne!((recorded.dev(), recorded.ino()), planted);
        // geteuid takes no arguments and returns the process's effective user ID.
        let owner = unsafe { libc::geteuid() };
        assert_eq!(
            (recorded.uid(), recorded.nlink(), recorded.mode() & 0o7777),
            (owner, 1, 0o600)
        );
        assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o1770);

        // The planter may remove its own entries; the owner's marker must remain.
        for entry in fs::read_dir(&path).unwrap() {
            let entry = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&entry).unwrap();
            if (metadata.dev(), metadata.ino()) == planted {
                if metadata.is_dir() {
                    fs::remove_dir_all(entry).unwrap();
                } else {
                    fs::remove_file(entry).unwrap();
                }
            }
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        for record in fs::read_dir(source.path()).unwrap() {
            let record = record.unwrap();
            if record
                .file_name()
                .to_string_lossy()
                .starts_with(".oauth-exposed~")
            {
                fs::remove_file(record.path()).unwrap();
            }
        }
        let moved = destination.path().join(OAUTH_DIR);
        fs::rename(&path, &moved).unwrap();
        assert!(
            matches!(open(destination.path()).lease(), Err(SecretError::Io(message)) if message.contains("exposed credential directory"))
        );
        assert!(
            matches!(held.read_credential("session"), Err(SecretError::Io(message)) if message.contains("exposed credential directory"))
        );
        assert_eq!(
            fs::read_to_string(moved.join("session")).unwrap(),
            "original"
        );
    }
}

#[cfg(unix)]
#[test]
fn seeded_interrupted_exposure_recording_refuses_planted_credentials() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for reopen in [false, true] {
        let temp = private_tempdir();
        let path = temp.path().join(OAUTH_DIR);
        let store = open(temp.path());
        let held = store.lease().unwrap();
        held.write_credential("session", Some("original")).unwrap();
        // Recording stopped at its sticky working mode, before any marker, around a planted session.
        let planted = path.join("planted");
        fs::write(&planted, "planted").unwrap();
        fs::set_permissions(&planted, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(&planted, path.join("session")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o1700)).unwrap();
        let refused = if reopen {
            drop(held);
            open(temp.path()).lease().map(drop)
        } else {
            held.read_credential("session").map(drop)
        };
        assert!(
            matches!(refused, Err(SecretError::Io(message)) if message.contains("exposed credential directory")),
            "{reopen}"
        );
        assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o1700);
        assert!(fs::symlink_metadata(path.join(".exposed~"))
            .unwrap()
            .is_file());
        assert_eq!(fs::read_to_string(path.join("session")).unwrap(), "planted");
    }
}

#[cfg(unix)]
#[test]
fn seeded_refused_writable_reopen_skips_only_a_permission_denied_flush() {
    use std::os::unix::fs::PermissionsExt;
    let temp = private_tempdir();
    let locked = temp.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // The operating system refuses this reopen, as Windows refuses writing to a volume root.
    // geteuid reports whether the open is subject to ordinary owner access checks.
    let open_locked = || match unsafe { libc::geteuid() } {
        0 => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        _ => Directory::open(&locked),
    };
    let mut flushed = Vec::new();
    let mut flush = |writable| {
        flush_writable(writable, &mut |file: &File| {
            flushed.push(file_identity(file)?);
            Ok(())
        })
    };
    assert!(flush(open_locked()).is_ok());
    let missing = flush(Directory::open(&temp.path().join("missing")));
    assert!(matches!(missing, Err(error) if error.kind() == io::ErrorKind::NotFound));
    flush(Directory::open(temp.path())).unwrap();
    assert!(flushed == [path_identity(temp.path()).unwrap()]);

    let mut refuse =
        |_: &File| -> io::Result<()> { Err(io::Error::other("test reopened flush refusal")) };
    let failed = flushing(&mut refuse, |mut sync| {
        flush_writable(Directory::open(temp.path()), &mut sync)
    });
    assert!(
        matches!(failed, Err(SecretError::DurabilityUnknown(message)) if message.contains("test reopened flush refusal"))
    );
    let definite = flushing(&mut File::sync_all, |mut sync| {
        flush_writable(Directory::open(&temp.path().join("missing")), &mut sync)
    });
    assert!(matches!(definite, Err(SecretError::Io(_))));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
thread_local! {
    /// Writable reopens this test thread refuses, as Windows refuses one to a volume root.
    static REFUSED_REOPENS: std::cell::RefCell<Vec<(FileIdentity, io::ErrorKind)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(unix)]
pub(super) fn reopen(directory: &Directory) -> io::Result<&Directory> {
    let identity = file_identity(directory.file())?;
    REFUSED_REOPENS.with_borrow(|refused| {
        match refused.iter().find(|(refused, _)| *refused == identity) {
            Some(&(_, kind)) => Err(io::Error::new(kind, "test writable reopen refusal")),
            None => Ok(directory),
        }
    })
}

/// Runs `step` while this thread refuses the writable reopen of each directory listed.
#[cfg(unix)]
fn refusing_reopens<T>(refused: &[(&Path, io::ErrorKind)], step: impl FnOnce() -> T) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            REFUSED_REOPENS.take();
        }
    }
    let _clear = Clear;
    REFUSED_REOPENS.set(
        refused
            .iter()
            .map(|&(path, kind)| (path_identity(path).unwrap(), kind))
            .collect(),
    );
    step()
}

#[cfg(unix)]
#[test]
fn seeded_refused_reopen_refuses_a_new_entry_before_adding_it() {
    use io::ErrorKind::{NotFound, PermissionDenied};
    let write = |root: &Path, refused: &[(&Path, io::ErrorKind)]| {
        let store = LoggedFileBackend::new(root, Default::default());
        let mut flushed = Vec::new();
        let result = refusing_reopens(refused, || {
            store.write_typed_with("token", Some("value"), open_parent, |file| {
                flushed.push(file_identity(file)?);
                file.sync_all()
            })
        });
        (result, flushed)
    };
    let refusal = "test writable reopen refusal";
    let definite =
        |result| matches!(result, Err(SecretError::Io(message)) if message.contains(refusal));

    // The new store's parent, and the new ancestor's parent, would each gain an entry. A
    // refusal that persists across retries refuses each of them before anything is created.
    for suffix in ["store", "app/store"] {
        let temp = private_tempdir();
        let root = temp.path().join(suffix);
        let first = temp.path().join(suffix.split('/').next().unwrap());
        for kind in [PermissionDenied, PermissionDenied, NotFound] {
            assert!(definite(write(&root, &[(temp.path(), kind)]).0), "{suffix}");
            assert!(!first.exists(), "{suffix}");
        }
        let (result, flushed) = write(&root, &[]);
        result.unwrap();
        assert!(flushed.contains(&path_identity(temp.path()).unwrap()));
        assert_eq!(fs::read_to_string(root.join("token")).unwrap(), "value");
    }

    let temp = private_tempdir();
    let root = temp.path().join("store");
    let base = temp.path().parent().unwrap();
    // The new store's grandparent gains no entry, so its refused reopen goes unflushed.
    write(&root, &[(base, PermissionDenied)]).0.unwrap();
    // A later write adds nothing to the store's parent, which then goes unflushed too.
    fs::write(root.join("token"), "previous").unwrap();
    let (result, flushed) = write(&root, &[(temp.path(), PermissionDenied)]);
    result.unwrap();
    assert!(!flushed.contains(&path_identity(temp.path()).unwrap()));
    assert_eq!(fs::read_to_string(root.join("token")).unwrap(), "value");
    // Any other refused reopen fails definitely.
    fs::write(root.join("token"), "previous").unwrap();
    assert!(definite(write(&root, &[(temp.path(), NotFound)]).0));
    assert_eq!(fs::read_to_string(root.join("token")).unwrap(), "previous");

    // A lease refuses its new store root the same way, and leaves no directory behind.
    let missing = temp.path().join("lease");
    for _ in 0..2 {
        let leased = refusing_reopens(&[(temp.path(), PermissionDenied)], || {
            open(&missing).lease().map(drop)
        });
        assert!(definite(leased));
        assert!(!missing.exists());
    }
    open(&missing).lease().map(drop).unwrap();
}

#[test]
fn seeded_trailing_parent_step_store_paths_are_refused() {
    let temp = private_tempdir();
    let existing = temp.path().join("existing");
    fs::create_dir(&existing).unwrap();
    let definite = |result: Result<(), SecretError>| match result {
        Err(SecretError::Io(message)) => message.contains("requires a directory name"),
        _ => false,
    };
    let parent_store = LoggedFileBackend::new(temp.path(), Default::default());
    parent_store.write_typed("token", Some("value")).unwrap();

    for suffix in ["missing/..", "existing/.."] {
        let root = temp.path().join(suffix);
        let refused = LoggedFileBackend::new(&root, Default::default());
        assert!(definite(refused.read_typed("token").map(drop)), "{suffix}");
        assert!(
            definite(refused.write_typed("token", Some("x"))),
            "{suffix}"
        );
        assert!(definite(refused.write_typed("token", None)), "{suffix}");
        assert!(!temp.path().join("missing").exists(), "{suffix}");
    }
    assert_eq!(
        parent_store.read_typed("token").unwrap().as_deref(),
        Some("value")
    );
}

#[cfg(unix)]
#[test]
fn seeded_parent_step_store_paths_fail_before_creating_anything() {
    use std::os::unix::fs::symlink;
    let temp = private_tempdir();
    let existing = temp.path().join("existing");
    fs::create_dir(&existing).unwrap();
    let definite = |result: Result<(), SecretError>| match result {
        Err(SecretError::Io(message)) => message.contains("requires a directory name"),
        _ => false,
    };
    // A store whose path does not end in its name is refused when it is made, before a lease.
    let lease = |root: &Path| {
        let store = LoggedFileBackend::new(root, Default::default()).file_oauth_store()?;
        store.lease().map(drop)
    };
    // A store path that ends in `..`, or whose parent does while the directory before that `..`
    // is missing, fails the same way on every retry and creates nothing.
    for suffix in ["missing/..", "missing/../store", "existing/.."] {
        let root = temp.path().join(suffix);
        for call in 0..2 {
            let store = LoggedFileBackend::new(&root, Default::default());
            assert!(
                definite(store.write_typed("token", Some("value"))),
                "{suffix} {call}"
            );
            assert!(!temp.path().join("missing").exists(), "{suffix} {call}");
            assert!(definite(lease(&root)), "{suffix} {call}");
            assert!(!temp.path().join("missing").exists(), "{suffix} {call}");
        }
    }
    let entries = fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name());
    assert_eq!(entries.collect::<Vec<_>>(), ["existing"]);
    assert_eq!(fs::read_dir(&existing).unwrap().count(), 0);

    // A path that reaches a written, leased store only through a final `..` is refused for
    // reads, writes and leases, after a plain directory or one reached through a link.
    let store = temp.path().join("store");
    for root in [temp.path(), store.as_path()] {
        let backend = LoggedFileBackend::new(root, Default::default());
        backend.write_typed("token", Some("value")).unwrap();
        drop(open(root).lease().unwrap());
    }
    fs::create_dir(store.join("sub")).unwrap();
    symlink(&store, temp.path().join("linked_store")).unwrap();
    for suffix in ["existing/..", "linked_store/sub/.."] {
        let root = temp.path().join(suffix);
        // The path does reach the store, its token and its OAuth directory.
        assert_eq!(fs::read_to_string(root.join("token")).unwrap(), "value");
        assert!(root.join(OAUTH_DIR).is_dir(), "{suffix}");
        let refused = LoggedFileBackend::new(&root, Default::default());
        assert!(definite(refused.read_typed("token").map(drop)), "{suffix}");
        assert!(definite(refused.write_typed("token", None)), "{suffix}");
        assert!(definite(lease(&root)), "{suffix}");
    }
    for root in [temp.path(), store.as_path()] {
        let backend = LoggedFileBackend::new(root, Default::default());
        assert_eq!(
            backend.read_typed("token").unwrap().as_deref(),
            Some("value")
        );
    }
}

#[cfg(unix)]
#[test]
fn a_file_flight_excludes_every_handle_apart_from_the_lease_until_it_drops() {
    let temp = private_tempdir();
    let root = temp.path().join("secrets");
    let (first, second) = (open(&root), open(&root));
    first
        .lease()
        .unwrap()
        .write_credential("auth.session", Some("x"))
        .unwrap();
    let flight = first.try_flight("auth.flight.a").unwrap();
    // A handle opened on its own over the same directory finds the flight held.
    assert_eq!(
        second.try_flight("auth.flight.a").err(),
        Some(SecretError::Busy)
    );
    assert!(second.try_flight("auth.flight.b").is_ok());
    // The lease and the flight never wait for each other.
    let lease = second.try_lease().unwrap();
    assert_eq!(
        first.try_flight("auth.flight.a").err(),
        Some(SecretError::Busy)
    );
    drop(flight);
    let again = second.try_flight("auth.flight.a").unwrap();
    drop((lease, again));
    assert!(first.try_flight("auth.flight.a").is_ok());
    assert_eq!(
        second.try_flight("../escape").err().map(|e| e.prefix()),
        Some("secret EINVAL: ")
    );
}

#[cfg(unix)]
#[test]
fn try_flight_checks_parent_and_leaf_hardening_and_prunes_superseded_revisions() {
    use std::os::unix::fs::PermissionsExt;

    let temp = private_tempdir();
    let root = temp.path().join("secrets");
    let store = open(&root);
    store
        .lease()
        .unwrap()
        .write_credential("auth.session", Some("x"))
        .unwrap();

    // Superseded revision flight files for the same binding are pruned when a newer revision runs.
    drop(store.try_flight("auth.flight.0123456789abcdef.r1").unwrap());
    drop(store.try_flight("auth.flight.0123456789abcdef.r2").unwrap());
    assert!(root
        .join(".flight-auth.flight.0123456789abcdef.r2~")
        .exists());
    assert!(!root
        .join(".flight-auth.flight.0123456789abcdef.r1~")
        .exists());

    // An actively held older revision flight is NOT deleted while held.
    let held_r2 = store.try_flight("auth.flight.0123456789abcdef.r2").unwrap();
    drop(store.try_flight("auth.flight.0123456789abcdef.r3").unwrap());
    assert!(root
        .join(".flight-auth.flight.0123456789abcdef.r2~")
        .exists());
    drop(held_r2);
    drop(store.try_flight("auth.flight.0123456789abcdef.r4").unwrap());
    assert!(!root
        .join(".flight-auth.flight.0123456789abcdef.r2~")
        .exists());
    assert!(!root
        .join(".flight-auth.flight.0123456789abcdef.r3~")
        .exists());
    assert!(root
        .join(".flight-auth.flight.0123456789abcdef.r4~")
        .exists());

    // Pre-existing permissive flight leaf (mode 0644) is refused.
    let bad_leaf = root.join(".flight-auth.flight.badmode~");
    fs::write(&bad_leaf, b"").unwrap();
    fs::set_permissions(&bad_leaf, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.try_flight("auth.flight.badmode").is_err());

    // Hard-linked flight leaf (nlink > 1) is refused.
    let linked_a = root.join(".flight-auth.flight.linked~");
    let linked_b = root.join("other-link");
    fs::write(&linked_a, b"").unwrap();
    fs::set_permissions(&linked_a, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&linked_a, &linked_b).unwrap();
    assert!(store.try_flight("auth.flight.linked").is_err());

    // Group-writable root directory fails parent hardening check.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o720)).unwrap();
    assert!(store.try_flight("auth.flight.parentcheck").is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
}
