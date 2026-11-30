use super::*;

#[cfg(unix)]
#[path = "cut_image.rs"]
mod cut_image;

#[test]
fn seeded_interrupted_open_discards_staging_file() {
    const DIRECTORY: &str = "EXACT_STORE_INTERRUPTED_DIR";
    const STAGE: &str = "EXACT_STORE_INTERRUPTED_STAGE";
    const EXCLUSIVE: &str = "EXACT_STORE_INTERRUPTED_EXCLUSIVE";
    if let (Some(dir), Ok(stop)) = (std::env::var_os(DIRECTORY), std::env::var(STAGE)) {
        let exclusive = std::env::var_os(EXCLUSIVE).unwrap() == "yes";
        let _ = opening::open(Path::new(&dir), 9, exclusive, |stage| {
            if stage == stop {
                std::process::exit(42);
            }
        });
        panic!("open did not reach the requested stop {stop}");
    }

    let stages = ["created", "uncommitted", "committed", "closed", "renamed"];
    #[cfg(unix)]
    let mut foreign_failures = Vec::new();
    for (exclusive, stage) in [false, true]
        .into_iter()
        .flat_map(|exclusive| stages.map(|stage| (exclusive, stage)))
    {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("p");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    module_path!(),
                    "::seeded_interrupted_open_discards_staging_file"
                )
                .trim_start_matches("exact_store_sqlite::"),
            ])
            .env(DIRECTORY, &dir)
            .env(STAGE, stage)
            .env(EXCLUSIVE, if exclusive { "yes" } else { "no" })
            .output()
            .unwrap();
        assert_eq!(status.status.code(), Some(42), "{stage}: {status:?}");
        assert_eq!(dir.join(FILE).exists(), stage == "renamed", "{stage}");
        for sidecar in SIDECARS {
            assert!(!dir.join(sidecar).exists(), "{stage}: {sidecar}");
        }
        #[cfg(unix)]
        {
            use exact_store_api::StoreKind;
            use exact_store_file_host::{Directory, NativeDirectory};
            let snapshot = cut_image::snapshot(temp.path());
            let expected =
                matches!(stage, "committed" | "closed" | "renamed").then_some(StoreKind::Sqlite);
            let labels = [
                (
                    "numbered",
                    cut_image::check_next(&snapshot, &Directory::default(), "p", expected),
                ),
                (
                    "native",
                    cut_image::check_next(
                        &snapshot,
                        &NativeDirectory::new(7, Default::default()),
                        "p",
                        expected,
                    ),
                ),
            ];
            for (kind, answer) in labels {
                if let Err(error) = answer {
                    foreign_failures
                        .push(format!("{stage}, exclusive {exclusive}, {kind}: {error}"));
                }
            }
            println!("SQLite cut {stage}, exclusive {exclusive}: {expected:?}");
        }
        let epoch = if stage == "renamed" { 9 } else { 1 };
        let store = exclusive::open_mode(exclusive, &dir, epoch).unwrap();
        assert_eq!(store.get(&[1]), Ok(None));
        SqliteDirectory.close(store).unwrap();
        for name in STAGED {
            assert!(!dir.join(name).exists(), "{stage}: {name}");
        }
    }

    #[cfg(unix)]
    assert!(
        foreign_failures.is_empty(),
        "{}",
        foreign_failures.join("\n")
    );

    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let dir = temp.path();
    for name in STAGED {
        fs::write(dir.join(name), []).unwrap();
    }
    let store = SqliteDirectory.open(dir, 1).unwrap();
    SqliteDirectory.close(store).unwrap();
    assert!(STAGED.into_iter().all(|name| !dir.join(name).exists()));
}
