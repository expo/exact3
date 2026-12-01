#![forbid(unsafe_code)]

mod ledger;

use exact_store_api::{Bound, Durability, Range, Refusal, Store, StoreDirectory};
#[cfg(not(any(feature = "powercut-native", feature = "powercut-sqlite")))]
use exact_store_file_host::Directory;
#[cfg(not(feature = "powercut-sqlite"))]
use exact_store_file_host::Handle;
#[cfg(all(feature = "powercut-native", not(feature = "powercut-sqlite")))]
use exact_store_file_host::NativeDirectory as Directory;
#[cfg(not(feature = "powercut-sqlite"))]
use exact_store_reader::Outcome;
#[cfg(feature = "powercut-sqlite")]
use exact_store_sqlite::{Sqlite as Handle, SqliteDirectory as Directory};
use ledger::{batch, Edit, Ledger, Rows};
use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[cfg(feature = "powercut-sqlite")]
fn directory() -> Directory {
    Directory
}

#[cfg(not(feature = "powercut-sqlite"))]
fn directory() -> Directory {
    let options = exact_store_web::Options {
        freeze_bytes: 64 * 1024,
        slice_bytes: 16 * 1024,
        ..Default::default()
    };
    #[cfg(feature = "powercut-native")]
    return Directory::new(1, options);
    #[cfg(not(feature = "powercut-native"))]
    Directory::with_options(options)
}

fn receipt(record: &str) -> Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{record}")?;
    stdout.flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer != "ok\n" {
        return Err("external recording was not confirmed".into());
    }
    Ok(())
}

fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn edits(seq: u32, state: &mut u64) -> Vec<Edit> {
    let word = random(state);
    let mut edits = vec![Edit {
        key: 0,
        value: Some(([701, 3073, 4801, 8192][(word % 4) as usize], u64::from(seq))),
    }];
    if seq % 3 != 0 {
        let word = random(state);
        edits.push(Edit {
            key: seq % 79 + 1,
            value: Some((if seq % 5 == 0 { 4801 } else { 711 }, word)),
        });
        if seq % 4 == 0 {
            edits.push(Edit {
                key: (seq + 77) % 79 + 1,
                value: None,
            });
        }
    }
    edits
}

fn rest(store: &mut Handle) -> Result<()> {
    for _ in 0..4096 {
        if !store.maintain()? {
            return Ok(());
        }
    }
    Err("maintenance still owes work after 4096 slices".into())
}

fn open(directory: &Directory, path: &Path, epoch: u64) -> Result<Handle> {
    receipt(&format!("O {epoch}"))?;
    let store = directory.open(path, epoch)?;
    receipt(&format!("o {epoch}"))?;
    Ok(store)
}

fn write(path: &Path, mut state: u64, commits: u32, relaxed_control: bool) -> Result<()> {
    if state == 0 || commits < 6 {
        return Err("write requires a nonzero seed and at least six commits".into());
    }
    let directory = directory();
    #[cfg(all(feature = "powercut-native", not(feature = "powercut-sqlite")))]
    let mut store = {
        receipt("O 1")?;
        let h = directory.create(path, 1, 1)?;
        receipt("o 1")?;
        h
    };
    #[cfg(any(not(feature = "powercut-native"), feature = "powercut-sqlite"))]
    let mut store = open(&directory, path, 1)?;
    for seq in 1..=commits {
        if seq == commits / 3 || seq == 2 * (commits / 3) {
            rest(&mut store)?;
            directory.close(store)?;
            if seq == commits / 3 {
                store = open(&directory, path, 2)?;
            } else {
                receipt("D")?;
                directory.destroy(path)?;
                receipt("d")?;
                store = open(&directory, path, 3)?;
            }
        }
        let edits = edits(seq, &mut state);
        let content = edits
            .iter()
            .map(Edit::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let (class, durability) = if relaxed_control {
            ('S', Durability::Relaxed)
        } else if seq % 4 == 1 || [commits / 3 - 1, 2 * (commits / 3) - 1, commits].contains(&seq) {
            ('S', Durability::Strict)
        } else {
            ('R', Durability::Relaxed)
        };
        receipt(&format!("S {seq} {class} {content}"))?;
        let result = store.commit(&batch(&edits), durability);
        match result {
            Ok(()) => receipt(&format!("A {seq}"))?,
            Err(error) => {
                receipt(&format!("X {seq} {error:?}"))?;
                return Err(error.into());
            }
        }
        store.maintain()?;
    }
    rest(&mut store)?;
    directory.close(store)?;
    Ok(())
}

#[cfg(all(feature = "powercut-native", not(feature = "powercut-sqlite")))]
fn independent(path: &Path) -> Result<Outcome> {
    let selector = match fs::read(path.join("selector")) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Outcome::CannotRecover(exact_store_reader::Rule::Missing))
        }
        Err(e) => return Err(e.into()),
    };
    let Some(name) = exact_store_reader::native_directory(1, &selector) else {
        return Ok(Outcome::CannotRecover(exact_store_reader::Rule::Manifest));
    };
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(path.join(name))? {
        let e = entry?;
        files.insert(
            e.file_name()
                .into_string()
                .map_err(|_| "invalid file name")?,
            fs::read(e.path())?,
        );
    }
    Ok(exact_store_reader::read_native(1, &selector, &files))
}

#[cfg(not(any(feature = "powercut-native", feature = "powercut-sqlite")))]
fn independent(path: &Path) -> Result<Outcome> {
    use std::io::Read;

    let mut files = std::collections::BTreeMap::new();
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(exact_store_reader::Outcome::New)
        }
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let bytes = match name.as_str() {
            "selector" | "store.sqlite" => Vec::new(),
            "selector.stage" | "store.sqlite-new" if entry.file_type()?.is_file() => {
                let mut bytes = Vec::new();
                fs::File::open(entry.path())?
                    .take(100)
                    .read_to_end(&mut bytes)?;
                bytes
            }
            n if n.parse::<u32>().is_ok() => fs::read(entry.path())?,
            n if entry.file_type()?.is_dir() => {
                let incarnation = n.strip_suffix(".stage").unwrap_or(n);
                if incarnation.len() != 32
                    || !incarnation
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                {
                    continue;
                }
                for file in fs::read_dir(entry.path())? {
                    let file = file?;
                    let Ok(leaf) = file.file_name().into_string() else {
                        continue;
                    };
                    if !file.file_type()?.is_file() || !(leaf == "0" || leaf.starts_with('l')) {
                        continue;
                    }
                    let limit = if leaf == "0" { 7 * 4096 } else { 16 };
                    let mut bytes = Vec::new();
                    fs::File::open(file.path())?
                        .take(limit)
                        .read_to_end(&mut bytes)?;
                    files.insert(format!("{name}/{leaf}"), bytes);
                }
                continue;
            }
            _ => continue,
        };
        files.insert(name, bytes);
    }
    Ok(exact_store_reader::read_numbered_directory(files))
}

fn rows(store: &Handle) -> std::result::Result<Rows, Refusal> {
    let mut rows = Rows::new();
    store.range(
        Range {
            lo: Bound::Unbounded,
            hi: Bound::Unbounded,
            limit: usize::MAX,
            reverse: false,
        },
        &mut |key, value| {
            rows.insert(key.to_vec(), value.to_vec());
            true
        },
    )?;
    Ok(rows)
}

fn damage(error: &Refusal) -> bool {
    matches!(
        error,
        Refusal::CannotRecover(_)
            | Refusal::UnsupportedFormat { .. }
            | Refusal::DifferentStoreKind { .. }
            | Refusal::NotAByteStore
    )
}

#[cfg(not(feature = "powercut-sqlite"))]
fn check_epoch(path: &Path, epoch: u64) {
    if epoch > 0 {
        match directory().open(path, epoch - 1) {
            Err(Refusal::Superseded { recorded, .. }) if recorded == epoch => {}
            Err(error) => println!("FINDING host-epoch reader={epoch} host={error:?}"),
            Ok(_) => println!("FINDING host-epoch reader={epoch} host=accepted-stale-writer"),
        }
    }
}

#[cfg(not(feature = "powercut-sqlite"))]
fn inspect(path: &Path, ledger: &Ledger) -> Result<()> {
    #[cfg(feature = "powercut-native")]
    if !path.join("selector").try_exists()? && ledger.before_first_creation() {
        if !matches!(directory().open(path, 0), Err(Refusal::CannotRecover(_))) {
            println!("FINDING reopen missing-selector-opened");
        } else {
            println!("ABSENT creation has no published selector");
        }
        return Ok(());
    }
    let (expected, epoch, commit) = match independent(path)? {
        Outcome::New => (Rows::new(), 0, 0),
        Outcome::Store(read) => (
            read.rows.into_iter().collect(),
            read.epoch,
            read.last_commit,
        ),
        refused => {
            let open = match directory().open(path, 0) {
                Err(Refusal::Superseded { recorded, .. }) => directory().open(path, recorded),
                result => result,
            };
            match open {
                Err(error) if damage(&error) => {
                    println!("FINDING damage reader={refused:?} host={error:?}");
                }
                Err(error) => println!("FINDING reopen reader={refused:?} host={error:?}"),
                Ok(_) => println!("FINDING reader-disagreement reader={refused:?} host=opened"),
            }
            return Ok(());
        }
    };

    match directory().open(path, epoch).and_then(|store| rows(&store)) {
        Ok(actual) if actual == expected => {
            let agreed = match independent(path)? {
                Outcome::Store(read) => {
                    read.epoch == epoch
                        && read.last_commit == commit
                        && actual
                            .iter()
                            .eq(read.rows.iter().map(|(key, val)| (key, val)))
                }
                _ => false,
            };
            if agreed {
                check_epoch(path, epoch);
            } else {
                println!("FINDING reader-disagreement repair-changed-the-recovered-state");
            }
        }
        Ok(_) => println!("FINDING reader-disagreement reader_rows={}", expected.len()),
        Err(error) if damage(&error) => println!("FINDING damage host={error:?} reader=opened"),
        Err(error) => println!("FINDING reopen host={error:?} reader=opened"),
    }
    for kind in ledger.verify(&expected, epoch, commit) {
        println!(
            "FINDING {kind} epoch={epoch} last_commit={commit} rows={}",
            expected.len()
        );
    }
    println!("STATE {epoch} {commit} {}", expected.len());
    Ok(())
}

#[cfg(feature = "powercut-sqlite")]
fn inspect(path: &Path, ledger: &Ledger) -> Result<()> {
    let mut files = Vec::new();
    match fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries {
                files.push(entry?.file_name().to_string_lossy().into_owned());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    files.sort_unstable();
    let directory = directory();
    let start = std::time::Instant::now();
    // A stale open reports the recorded epoch without claiming a new one.
    let mut epoch = 0;
    let opened = match directory.open(path, epoch) {
        Err(Refusal::Superseded { recorded, .. }) => {
            epoch = recorded;
            directory.open(path, epoch)
        }
        result => result,
    };
    println!("OPEN {} {}", start.elapsed().as_micros(), files.join(","));
    match opened.and_then(|store| rows(&store)) {
        Ok(actual) => {
            let seq = actual
                .get(&0u32.to_be_bytes()[..])
                .and_then(|value| value.get(..8)?.try_into().ok())
                .map(u64::from_le_bytes)
                .unwrap_or(0);
            for kind in ledger.verify_rows(&actual, epoch) {
                println!(
                    "FINDING {kind} epoch={epoch} recovered_seq={seq} rows={}",
                    actual.len()
                );
            }
            println!("STATE {epoch} {seq} {}", actual.len());
        }
        Err(error) if damage(&error) => println!("FINDING damage host={error:?}"),
        Err(error) => println!("FINDING reopen host={error:?}"),
    }
    Ok(())
}

#[cfg(feature = "powercut-sqlite")]
fn advance(path: &Path) -> Result<()> {
    let directory = directory();
    let (mut store, epoch) = directory.open_next(path)?;
    let batch = continuation_batch();
    store.commit(&batch, Durability::Strict)?;
    rest(&mut store)?;
    let actual = rows(&store)?;
    directory.close(store)?;
    let reopened = directory.open(path, epoch)?;
    if rows(&reopened)? != actual
        || actual.get(&u32::MAX.to_be_bytes()[..]).map(Vec::as_slice)
            != batch.entries().next().expect("one edit").1
    {
        return Err("new value or settled state differs after continuation".into());
    }
    directory.close(reopened)?;
    println!("ADVANCED");
    Ok(())
}

fn continuation_batch() -> exact_store_api::Batch {
    batch(&[Edit {
        key: u32::MAX,
        value: Some((4097, 0x51d)),
    }])
}

#[cfg(not(feature = "powercut-sqlite"))]
fn advance(path: &Path) -> Result<()> {
    let directory = directory();
    let epoch = match independent(path)? {
        Outcome::New => 0,
        Outcome::Store(read) => read.epoch,
        refused => return Err(format!("independent reader after recovery: {refused:?}").into()),
    };
    let mut store = directory.open(path, epoch.checked_add(1).ok_or("epoch exhausted")?)?;
    let batch = continuation_batch();
    store.commit(&batch, Durability::Strict)?;
    rest(&mut store)?;
    let actual = rows(&store)?;
    directory.close(store)?;
    let Outcome::Store(read) = independent(path)? else {
        return Err("independent reader refused after continuation".into());
    };
    if read.epoch != epoch + 1
        || !actual
            .iter()
            .eq(read.rows.iter().map(|(key, val)| (key, val)))
        || actual.get(&u32::MAX.to_be_bytes()[..]).map(Vec::as_slice)
            != batch.entries().next().expect("one edit").1
    {
        return Err("new value or settled state differs after continuation".into());
    }
    println!("ADVANCED");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [op, path, seed, count] if op == "write" || op == "write-relaxed" => {
            write(Path::new(path), seed.parse()?, count.parse()?, op == "write-relaxed")
        }
        [op, path, ledger, records] if op == "inspect" => {
            let records: usize = records.parse()?;
            let book = fs::read_to_string(ledger)?;
            let lines: Vec<_> = book.lines().take(records).collect();
            if lines.len() != records {
                return Err("cut refers to more externally recorded lines than exist".into());
            }
            let ledger = Ledger::parse(&lines.join("\n")).ok_or("invalid external recording")?;
            inspect(Path::new(path), &ledger)
        }
        [op, path] if op == "advance" => advance(Path::new(path)),
        #[cfg(not(feature = "powercut-sqlite"))]
        [op, path] if op == "live-logs" => {
            if let Outcome::Store(read) = independent(Path::new(path))? {
                for number in read.logs {
                    println!("{number}");
                }
            }
            Ok(())
        }
        _ => Err("use write or write-relaxed DIRECTORY SEED COMMITS, inspect DIRECTORY LEDGER RECORDS, advance DIRECTORY, or live-logs DIRECTORY".into()),
    }
}
