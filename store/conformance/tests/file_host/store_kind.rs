use exact_store_api::{Epoch, Refusal, StoreDirectory, StoreKind};
use exact_store_conformance::next::{files, read_row, write_row};
use exact_store_file_host::{Directory, NativeDirectory};
use exact_store_sqlite::SqliteDirectory;
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Numbered,
    Native,
    Database,
}

const KINDS: [Kind; 3] = [Kind::Numbered, Kind::Native, Kind::Database];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Open,
    Next,
    Create,
    Destroy,
}

type Create<D> = fn(&D, &Path) -> Result<<D as StoreDirectory>::Handle, Refusal>;

fn attempt<D: StoreDirectory>(
    directory: &D,
    path: &Path,
    call: Call,
    create: Option<Create<D>>,
    on_return: impl FnOnce(),
) -> Result<Option<Epoch>, Refusal> {
    let opened = match call {
        Call::Open => directory.open(path, 1).map(|handle| (handle, 1)),
        Call::Next => directory.open_next(path),
        Call::Create => create.unwrap()(directory, path).map(|handle| (handle, 1)),
        Call::Destroy => {
            let result = directory.destroy(path);
            on_return();
            return result.map(|()| None);
        }
    };
    on_return();
    opened.map(|(handle, epoch)| {
        directory.close(handle).unwrap();
        Some(epoch)
    })
}

impl Kind {
    fn found(self) -> StoreKind {
        match self {
            Self::Numbered => StoreKind::NumberedFiles,
            Self::Native => StoreKind::NativeFileDirectory,
            Self::Database => StoreKind::Sqlite,
        }
    }

    fn refusal(self) -> Refusal {
        Refusal::DifferentStoreKind {
            found: self.found(),
        }
    }

    fn attempt(
        self,
        path: &Path,
        call: Call,
        on_return: impl FnOnce(),
    ) -> Result<Option<Epoch>, Refusal> {
        match self {
            Self::Numbered => attempt(&Directory::default(), path, call, None, on_return),
            Self::Native => attempt(
                &NativeDirectory::new(7, Default::default()),
                path,
                call,
                Some(|directory, path| directory.create(path, 0, 1)),
                on_return,
            ),
            Self::Database => attempt(&SqliteDirectory, path, call, None, on_return),
        }
    }

    fn check(self, live: bool, cases: &[(Self, Call)]) -> Vec<String> {
        match self {
            Self::Numbered => check(&Directory::default(), self, live, cases),
            Self::Native => check(
                &NativeDirectory::new(7, Default::default()),
                self,
                live,
                cases,
            ),
            Self::Database => check(&SqliteDirectory, self, live, cases),
        }
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

#[test]
fn foreign_admission_refuses_without_a_write() {
    let mut failures = Vec::new();
    let mut count = 0;
    for first in KINDS {
        let cases: Vec<_> = KINDS
            .into_iter()
            .filter(|&second| second != first)
            .flat_map(|second| {
                [Call::Open, Call::Next, Call::Create]
                    .into_iter()
                    .filter(move |&call| call != Call::Create || second == Kind::Native)
                    .map(move |call| (second, call))
            })
            .collect();
        for live in [false, true] {
            failures.extend(first.check(live, &cases));
            count += cases.len();
        }
    }
    assert_eq!(count, 28);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn foreign_destroy_refuses_without_a_write() {
    let mut failures = Vec::new();
    for first in KINDS {
        let cases: Vec<_> = KINDS
            .into_iter()
            .filter(|&second| second != first)
            .map(|second| (second, Call::Destroy))
            .collect();
        failures.extend(first.check(false, &cases));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check(
    directory: &impl StoreDirectory,
    first: Kind,
    live: bool,
    mut cases: &[(Kind, Call)],
) -> Vec<String> {
    let mut failures = Vec::new();
    while let Some((first_case, remaining)) = cases.split_first() {
        let root = temp();
        let parent = root.path();
        let path = parent.join("partition");
        let (mut writer, epoch) = directory.open_next(&path).unwrap();
        assert_eq!(epoch, 1);
        write_row(&mut writer);
        let writer = if live {
            Some(writer)
        } else {
            directory.close(writer).unwrap();
            None
        };

        let mut before = files(parent);
        for &(second, call) in std::iter::once(first_case).chain(remaining) {
            let mut returned = None;
            let answer = second.attempt(&path, call, || returned = Some(files(parent)));
            let same_on_return = returned.as_ref() == Some(&before);
            let same_after_close = if answer.is_err() {
                same_on_return
            } else {
                files(parent) == before
            };
            if let Some(writer) = &writer {
                read_row(writer);
            }
            if answer != Err(first.refusal()) || !same_on_return || !same_after_close {
                failures.push(format!(
                    "{first:?} -> {second:?}, live={live}, {call:?}: {answer:?}, image unchanged on return {same_on_return}, after close {same_after_close}"
                ));
            }
            cases = &cases[1..];
            if !same_on_return || !same_after_close {
                break;
            }
            if live && !cases.is_empty() {
                before = files(parent);
            }
        }
        if let Some(writer) = writer {
            directory.close(writer).unwrap();
        }
        let reopened = directory.open(&path, epoch).unwrap();
        read_row(&reopened);
        directory.close(reopened).unwrap();
    }
    failures
}

#[test]
fn independent_readers_of_foreign_directories() {
    use exact_store_reader::{
        read_native, read_native_moving, read_native_synced, read_numbered_directory, Outcome, Rule,
    };

    let mut failures = Vec::new();
    for owner in KINDS {
        let root = temp();
        let path = root.path().join("partition");
        assert_eq!(owner.attempt(&path, Call::Next, || {}), Ok(Some(1)));
        let image = files(&path)
            .into_iter()
            .filter_map(|(name, bytes)| {
                Some((
                    name.strip_prefix(&path)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .to_owned(),
                    bytes?,
                ))
            })
            .collect::<std::collections::BTreeMap<_, _>>();

        let selector = image.get("selector").map_or(&[][..], Vec::as_slice);
        if owner != Kind::Native {
            let missing = Outcome::CannotRecover(Rule::Missing);
            assert_eq!(read_native(7, selector, &image), missing, "{owner:?}");
            assert_eq!(
                read_native_synced(7, selector, &image),
                missing,
                "{owner:?}"
            );
            assert_eq!(
                read_native_moving(7, selector, 2, || image.clone()),
                missing,
                "{owner:?}"
            );
        }
        let before = files(root.path());
        let outcome = read_numbered_directory(image);
        if owner == Kind::Numbered {
            assert!(matches!(outcome, Outcome::Store(store) if store.epoch == 1));
        } else {
            let wanted = Outcome::DifferentStoreKind {
                found: owner.found(),
            };
            if outcome != wanted {
                failures.push(format!(
                    "numbered reader of {owner:?}: {outcome:?}, wanted {wanted:?}"
                ));
            }
        }
        assert_eq!(files(root.path()), before);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn own_kind_plain_paths_and_reset_epochs() {
    for kind in KINDS {
        for call in [Call::Open, Call::Next, Call::Create, Call::Destroy] {
            if call == Call::Create && kind != Kind::Native {
                continue;
            }
            let root = temp();
            let path = root.path().join("partition");
            fs::create_dir(&path).unwrap();
            let answer = kind.attempt(&path, call, || {});
            match (kind, call) {
                (Kind::Native, Call::Open | Call::Destroy) => {
                    assert!(
                        matches!(answer, Err(Refusal::CannotRecover(_))),
                        "{answer:?}"
                    );
                }
                (_, Call::Destroy) => {
                    assert_eq!(answer, Ok(None));
                    assert_eq!(kind.attempt(&path, Call::Next, || {}), Ok(Some(1)));
                }
                _ => assert_eq!(answer, Ok(Some(1))),
            }
        }
        let root = temp();
        let path = root.path().join("partition");
        assert_eq!(kind.attempt(&path, Call::Next, || {}), Ok(Some(1)));
        assert_eq!(kind.attempt(&path, Call::Open, || {}), Ok(Some(1)));
        assert_eq!(kind.attempt(&path, Call::Next, || {}), Ok(Some(2)));
        if kind == Kind::Native {
            let answer = kind.attempt(&path, Call::Create, || {});
            assert!(
                matches!(answer, Err(Refusal::CannotRecover(_))),
                "{answer:?}"
            );
        }
        assert_eq!(kind.attempt(&path, Call::Destroy, || {}), Ok(None));
        if kind != Kind::Database {
            let before = files(root.path());
            assert_eq!(
                Kind::Database.attempt(&path, Call::Next, || {}),
                Err(kind.refusal())
            );
            assert_eq!(files(root.path()), before);
        }
        assert_eq!(kind.attempt(&path, Call::Next, || {}), Ok(Some(1)));
    }
}

#[test]
fn lease_files_after_destroy_can_be_reused_at_epoch_one() {
    for (former, lease) in [
        (Kind::Numbered, ".writer"),
        (Kind::Database, "store.sqlite-lock"),
    ] {
        for next in KINDS {
            let root = temp();
            let path = root.path().join("partition");
            assert_eq!(former.attempt(&path, Call::Next, || {}), Ok(Some(1)));
            assert_eq!(former.attempt(&path, Call::Destroy, || {}), Ok(None));
            assert!(path.join(lease).is_file());
            if former == Kind::Numbered {
                // A numbered destroy publishes an epoch-zero store. Keep its lease alone.
                for entry in fs::read_dir(&path).unwrap() {
                    let entry = entry.unwrap();
                    if entry.file_name() != lease {
                        fs::remove_file(entry.path()).unwrap();
                    }
                }
            }
            assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
            assert_eq!(next.attempt(&path, Call::Next, || {}), Ok(Some(1)));
            assert!(path.join(lease).is_file());
            if former != next {
                let before = files(root.path());
                assert_eq!(
                    former.attempt(&path, Call::Next, || {}),
                    Err(next.refusal())
                );
                assert_eq!(files(root.path()), before);
            }
        }
    }
}

#[test]
fn foreign_markers_match_the_owners_files() {
    for (owner, marker, staged) in [
        (Kind::Numbered, "0", None),
        (Kind::Numbered, "1", None),
        (Kind::Native, "selector", Some("selector.stage")),
        (Kind::Database, "store.sqlite", Some("store.sqlite-new")),
    ] {
        let root = temp();
        let path = root.path().join("partition");
        // A strict commit puts a checked header in both numbered slots.
        match owner {
            Kind::Numbered => {
                let dir = Directory::default();
                let (mut handle, _) = dir.open_next(&path).unwrap();
                write_row(&mut handle);
                dir.close(handle).unwrap();
            }
            _ => assert_eq!(owner.attempt(&path, Call::Next, || {}), Ok(Some(1))),
        }
        let bytes = fs::read(path.join(marker)).unwrap();
        assert!(!bytes.is_empty());
        let text = owner.refusal().to_string();
        assert!(text.contains(&owner.found().to_string()));
        assert!(text.ends_with("Open it with that kind of store."));
        for name in [Some(marker), staged].into_iter().flatten() {
            for other in KINDS.into_iter().filter(|&kind| kind != owner) {
                let root = temp();
                let path = root.path().join("partition");
                fs::create_dir(&path).unwrap();
                fs::write(path.join(name), &bytes).unwrap();
                let before = files(root.path());
                assert_eq!(
                    other.attempt(&path, Call::Next, || {}),
                    Err(owner.refusal()),
                    "{name}"
                );
                assert_eq!(files(root.path()), before, "{name}");
            }
        }
    }
}

#[test]
fn staged_names_require_proof_of_the_store_kind() {
    for kind in KINDS {
        let root = temp();
        fs::create_dir(root.path().join("partition.stage")).unwrap();
        assert_eq!(
            kind.attempt(&root.path().join("partition"), Call::Next, || {}),
            Ok(Some(1))
        );
    }
    for (name, damaged) in [
        ("selector.stage", &b"torn selector"[..]),
        ("store.sqlite-new", &b"SQLite format 3\0"[..]),
    ] {
        for kind in KINDS {
            let root = temp();
            let path = root.path().join("partition");
            fs::create_dir(&path).unwrap();
            fs::create_dir(root.path().join("partition.stage")).unwrap();
            fs::create_dir(path.join("cafecafecafecafecafecafecafecafe.stage")).unwrap();
            fs::write(path.join(name), damaged).unwrap();
            let answer = kind.attempt(&path, Call::Next, || {});
            if kind == Kind::Database && name == "store.sqlite-new" {
                assert_eq!(answer, Err(Refusal::NotAByteStore));
            } else {
                assert_eq!(answer, Ok(Some(1)), "{kind:?}, {name}");
            }
        }
    }
}

mod race;
