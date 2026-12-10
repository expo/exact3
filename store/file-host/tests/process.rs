#![cfg(unix)]

use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal, Store, StoreDirectory};
use exact_store_file_host::Directory;
use exact_store_reader::Outcome;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

fn directory() -> Directory {
    Directory::with_options(exact_store_web::Options {
        freeze_bytes: 12 * 1024,
        slice_bytes: 4096,
        ..Default::default()
    })
}

type Rows = Vec<(Vec<u8>, Vec<u8>)>;

fn pair(seq: u32) -> Rows {
    let mut first = seq.to_be_bytes().to_vec();
    first.push(1);
    let mut second = first.clone();
    second[4] = 2;
    let value = seq.to_le_bytes().repeat(if seq == 1 { 2_048 } else { 160 });
    vec![(first, value.clone()), (second, value)]
}

fn verify(rows: &Rows, strict: u32) -> Result<(), &'static str> {
    if !rows.len().is_multiple_of(2) {
        return Err("a batch recovered only one row");
    }
    let commits = rows.len() / 2;
    if commits < strict as usize {
        return Err("an acknowledged strict batch is missing");
    }
    for (i, rows) in rows.chunks_exact(2).enumerate() {
        if rows != pair(i as u32 + 1) {
            return Err("recovery does not contain a whole ordered prefix");
        }
    }
    Ok(())
}

fn recovered(path: &Path, strict: u32) {
    let files = fs::read_dir(path)
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            let number = entry.file_name().to_str()?.parse().ok()?;
            Some((number, fs::read(entry.path()).unwrap()))
        })
        .collect();
    let Outcome::Store(read) = exact_store_reader::read(&files) else {
        panic!("independent reader refused after process death")
    };
    assert_eq!(read.epoch, 1);
    verify(&read.rows, strict).unwrap();
    let store = directory().open(path, 1).unwrap();
    let mut reopened = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                reopened.push((key.to_vec(), value.to_vec()));
                true
            },
        )
        .unwrap();
    assert_eq!(read.rows, reopened);
}

#[test]
fn writer_child() {
    let Ok(path) = std::env::var("EXACT_FILE_HOST_CHILD") else {
        return;
    };
    let mut store = directory().open(Path::new(&path), 1).unwrap();
    let mut stdout = std::io::stdout().lock();
    let mut record = |line: &str| {
        writeln!(stdout, "{line}").unwrap();
        stdout.flush().unwrap();
    };
    for seq in 1.. {
        let durability = if seq % 4 == 1 {
            Durability::Strict
        } else {
            Durability::Relaxed
        };
        let batch = Batch::new(
            pair(seq)
                .into_iter()
                .map(|(key, value)| Operation::Put(key, value)),
        )
        .unwrap();
        store.commit(&batch, durability).unwrap();
        if durability == Durability::Strict {
            record(&format!("STRICT {seq}"));
        }
        let more = store.maintain().unwrap();
        if more {
            record("MAINTENANCE");
        }
    }
}

#[test]
#[ignore = "1,000 child processes"]
fn process_death() {
    let tmp = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let mut rng = 0x15b9_6f1c_a62c_3b79_u64;
    let mut strict_total = 0;
    let mut relaxed_tail = 0;
    for attempt in 0..1_000 {
        let path = tmp.path().join(attempt.to_string());
        let mut child = Command::new(&executable)
            .args(["--exact", "writer_child", "--nocapture"])
            .env("EXACT_FILE_HOST_CHILD", &path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                stdout.read_line(&mut line).unwrap(),
                0,
                "child exited before its first maintenance slice"
            );
            if line.trim_end() == "MAINTENANCE" {
                break;
            }
        }
        let overlapping_open = (attempt == 0).then(|| directory().open(&path, 2));
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        std::thread::sleep(Duration::from_micros(rng % 30_000));
        child.kill().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(9));
        if let Some(open) = overlapping_open {
            assert!(
                matches!(open, Err(Refusal::Busy)),
                "the live child excludes a new writer"
            );
        }
        let mut strict = 1_u32;
        loop {
            line.clear();
            if stdout.read_line(&mut line).unwrap() == 0 {
                break;
            }
            if let Some(seq) = line
                .strip_suffix('\n')
                .and_then(|line| line.strip_prefix("STRICT "))
            {
                strict = seq.parse().unwrap();
            }
        }
        strict_total += strict.div_ceil(4);
        recovered(&path, strict);
        let store = directory().open(&path, 1).unwrap();
        relaxed_tail += usize::from(store.get(&pair(strict + 1)[0].0).unwrap().is_some());
        drop(store);
        fs::remove_dir_all(path).unwrap();
        if (attempt + 1) % 100 == 0 {
            println!("{} SIGKILLs verified", attempt + 1);
        }
    }
    assert!(relaxed_tail > 0);
    println!("1,000 SIGKILLs, {strict_total} strict acknowledgements, 1,000 runs with active maintenance, {relaxed_tail} surviving relaxed tails");
}

#[test]
fn seeded_recovery_predicate_refuses_loss_and_tears() {
    let rows = pair(1);
    assert_eq!(
        verify(&rows, 2),
        Err("an acknowledged strict batch is missing")
    );
    assert_eq!(
        verify(&vec![rows[0].clone()], 1),
        Err("a batch recovered only one row")
    );
}
