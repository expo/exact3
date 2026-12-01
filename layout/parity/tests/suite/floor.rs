use std::{collections::BTreeSet, fs, path::Path};

pub fn changes<'a>(
    recorded: impl IntoIterator<Item = &'a str>,
    current: impl IntoIterator<Item = &'a str>,
    refresh: bool,
) -> Vec<String> {
    let recorded: BTreeSet<_> = recorded.into_iter().collect();
    let current: BTreeSet<_> = current.into_iter().collect();
    let mut failures: Vec<_> = recorded
        .difference(&current)
        .map(|id| format!("previous match lost: {id}"))
        .collect();
    if !refresh {
        failures.extend(
            current
                .difference(&recorded)
                .map(|id| format!("new match requires refresh: {id}")),
        );
    }
    failures
}

/// The live ledger, read from disk: never a copy compiled into the test.
pub fn live(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// Validates the live floor and replaces it as one operation. An exclusive
/// lock on the ledger's directory is held from reading the file on disk,
/// through checking that every match it records still matches, to the
/// replacement; a second refresh waits, then validates the file the first
/// wrote. Returns each lost match by name, and writes nothing then.
pub fn refresh(
    path: &Path,
    matched: impl Fn(&str) -> Vec<String>,
    current: &[&str],
    contents: &str,
) -> Result<(), Vec<String>> {
    refresh_checked(path, matched, current, contents, |_, _| Vec::new())
}

pub fn refresh_checked(
    path: &Path,
    matched: impl Fn(&str) -> Vec<String>,
    current: &[&str],
    contents: &str,
    validate: impl FnOnce(&str, &str) -> Vec<String>,
) -> Result<(), Vec<String>> {
    let directory = path.parent().expect("a ledger lives in a directory");
    let lock = fs::File::open(directory)
        .unwrap_or_else(|error| panic!("open {}: {error}", directory.display()));
    lock.lock()
        .unwrap_or_else(|error| panic!("lock {}: {error}", directory.display()));
    let disk = live(path);
    let recorded = matched(&disk);
    let mut lost = changes(
        recorded.iter().map(String::as_str),
        current.iter().copied(),
        true,
    );
    lost.extend(validate(&disk, contents));
    if !lost.is_empty() {
        return Err(lost);
    }
    write(path, contents);
    Ok(())
}

pub fn write(path: &Path, contents: &str) {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    if let Err(error) = fs::write(&temp, contents).and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        panic!("write {}: {error}", path.display());
    }
}

/// Seed: two refreshes that read the same old floor. The second waits for
/// the first's lock, then validates the file the first wrote, and refuses
/// the match the first added and it lacks.
#[test]
fn concurrent_refreshes_validate_the_file_on_disk() {
    let directory = std::env::temp_dir().join(format!("floor-refresh-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("ledger.tsv");
    fs::write(&path, "a\n").unwrap();
    let matched = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    let barrier = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            let lock = fs::File::open(&directory).unwrap();
            lock.lock().unwrap();
            barrier.wait();
            // The second refresh is waiting on the lock while this one
            // validates and writes.
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(lock);
            refresh(&path, matched, &["a", "b"], "a\nb\n")
        });
        let second = scope.spawn(|| {
            barrier.wait();
            refresh(&path, matched, &["a"], "a\n")
        });
        (first.join().unwrap(), second.join().unwrap())
    });
    let on_disk = live(&path);
    fs::remove_dir_all(&directory).unwrap();
    // Whichever ran second saw the other's file: either the second lost "b",
    // or the first ran after the second and kept both.
    match (&first, &second) {
        (Ok(()), Err(lost)) => {
            assert_eq!(lost, &["previous match lost: b"]);
            assert_eq!(on_disk, "a\nb\n");
        }
        (Ok(()), Ok(())) => assert_eq!(on_disk, "a\nb\n"),
        other => panic!("{other:?}"),
    }
}
