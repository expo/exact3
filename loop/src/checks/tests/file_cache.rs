use super::super::file_cache::FileCache;
use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

const IDENTITY: &str = "fixture";

fn generated(range: std::ops::Range<usize>) -> Inputs {
    range
        .map(|index| {
            let (suffix, bytes): (&str, &[u8]) = match index % 40 {
                0 => ("", b"\0"),
                1 => (".png", b"\0"),
                _ => (".rs", b"// checked source\n"),
            };
            let name = format!("inputs/{index:05}{suffix}");
            let input = inputs::Input::fixture(&name, Ok(bytes.to_vec()));
            (name, input)
        })
        .collect()
}

fn scope(cache: &Path) -> PathBuf {
    cache.join("file-checks").join(inputs::digest([IDENTITY.as_bytes(), b"absent"]))
}

fn entries(cache: &Path) -> BTreeMap<String, u64> {
    fs::read_dir(scope(cache))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name().into_string().unwrap(), entry.metadata().unwrap().ino())
        })
        .collect()
}

fn run(inputs: &Inputs, cache: Option<&Path>) -> CheckReport {
    inspect(inputs, None, cache, IDENTITY).unwrap()
}

fn counted_run(inputs: &Inputs, cache: &Path) -> (CheckReport, usize) {
    let mut publications = 0;
    let report =
        inspect_inner(inputs, None, Some(cache), IDENTITY, Some(&mut publications)).unwrap();
    (report, publications)
}

fn expected_report(size: usize) -> CheckReport {
    let findings: Vec<_> = (0..size)
        .step_by(40)
        .map(|index| CheckFinding {
            file: format!("inputs/{index:05}"),
            line: 1,
            category: "unrecognized-nul".into(),
            command: "scripts/gate check".into(),
            fix: None,
            append: None,
        })
        .collect();
    let binary = (1..size).step_by(40).count();
    CheckReport {
        schema: 1,
        budgets: None,
        reused: false,
        exemptions: Vec::new(),
        passed: false,
        wall_ms: 0,
        unchecked: ["people", "frameworks", "private-references", "private-design"]
            .map(str::to_string)
            .into(),
        by_category: BTreeMap::from([("unrecognized-nul".into(), findings.len())]),
        by_directory: BTreeMap::from([("inputs".into(), findings.len())]),
        files_checked: size,
        files_reused: 0,
        binary_unchecked: BTreeMap::from([("inputs".into(), binary)]),
        source_files: size - findings.len() - binary,
        generators_checked: 0,
        findings,
    }
}

fn same_report(mut actual: CheckReport, expected: &CheckReport, reused: usize) {
    assert_eq!(actual.files_reused, reused);
    actual.files_reused = 0;
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap(),
        "full fixture report differs"
    );
}

fn write_bound(size: usize, writes: usize) -> Result<(), String> {
    let bound = size.div_ceil(2_000);
    if writes <= bound {
        Ok(())
    } else {
        Err(format!("{size} fresh inputs published {writes} packs, bound is {bound}"))
    }
}

#[test]
fn cold_scope_packs_keep_every_report_field() {
    for size in [3_000, 375] {
        let cache = tempfile::tempdir().unwrap();
        let inputs = generated(0..size);
        let expected = expected_report(size);
        same_report(run(&inputs, None), &expected, 0);
        let start = Instant::now();
        let (report, publications) = counted_run(&inputs, cache.path());
        same_report(report, &expected, 0);
        eprintln!("{size} fresh inputs published {publications} packs in {:?}", start.elapsed());
        assert_eq!(write_bound(size, publications), Ok(()));
        assert_eq!(publications, size.div_ceil(2_000));
        let entries = entries(cache.path());
        assert_eq!(entries.len(), publications);
        assert!(entries.keys().all(|name| name.starts_with("pack-")));
    }
}

#[test]
fn warm_scope_reuses_all_results_without_writing() {
    let cache = tempfile::tempdir().unwrap();
    let inputs = generated(0..3_000);
    run(&inputs, Some(cache.path()));
    let before = entries(cache.path());
    let (report, publications) = counted_run(&inputs, cache.path());
    same_report(report, &expected_report(3_000), 3_000);
    assert_eq!(publications, 0);
    assert_eq!(entries(cache.path()), before);
}

#[test]
#[should_panic(expected = "full fixture report differs")]
fn fixture_report_rejects_a_wrong_source_count() {
    let mut report = run(&generated(0..3), None);
    report.source_files = 0;
    same_report(report, &expected_report(3), 0);
}

#[test]
fn repeated_publications_to_one_name_exceed_the_write_bound() {
    let cache = tempfile::tempdir().unwrap();
    let directory = scope(cache.path());
    let mut opened = FileCache::open(directory).unwrap();
    for _ in 0..2 {
        opened.record("fixture", CheckReport::default()).unwrap();
        opened.flush().unwrap();
    }
    assert_eq!(entries(cache.path()).len(), 1);
    assert_eq!(
        write_bound(1, opened.publications).unwrap_err(),
        "1 fresh inputs published 2 packs, bound is 1"
    );
}

#[test]
fn refusal_after_first_pack_leaves_two_thousand_reusable_results() {
    let cache = tempfile::tempdir().unwrap();
    let mut inputs = generated(0..3_000);
    let (name, input) = inputs.iter_mut().nth(2_000).unwrap();
    let original =
        std::mem::replace(input, inputs::Input::fixture(name, Err("fixture stopped".into())));
    let name = name.clone();
    assert_eq!(
        inspect(&inputs, None, Some(cache.path()), IDENTITY).unwrap_err(),
        "fixture stopped"
    );
    let checkpoint = entries(cache.path());
    inputs.insert(name, original);
    let expected = expected_report(3_000);
    same_report(run(&inputs, Some(cache.path())), &expected, 2_000);
    assert_eq!(checkpoint.len(), 1, "one flush must survive the refusal");
    let resumed = entries(cache.path());
    assert_eq!(resumed.len(), 2);
    assert!(checkpoint.iter().all(|(name, inode)| resumed.get(name) == Some(inode)));
}

fn write_loose(cache: &Path, inputs: &Inputs) {
    fs::create_dir_all(scope(cache)).unwrap();
    let patterns = Patterns::load(None).unwrap();
    for (name, input) in inputs {
        let report = inspect_file(name, input, &patterns, &Table::default()).unwrap();
        crate::write_json(&scope(cache).join(format!("{}.json", input.fingerprint)), &report)
            .unwrap();
    }
}

#[test]
fn legacy_results_are_served_beside_fresh_packs() {
    let cache = tempfile::tempdir().unwrap();
    write_loose(cache.path(), &generated(0..2));
    let before = entries(cache.path());
    let inputs = generated(0..4);
    let expected = expected_report(4);
    same_report(run(&inputs, Some(cache.path())), &expected, 2);
    let mixed = entries(cache.path());
    assert!(before.iter().all(|(name, inode)| mixed.get(name) == Some(inode)));
    assert_eq!(mixed.keys().filter(|name| name.starts_with("pack-")).count(), 1);
    assert_eq!(mixed.len(), 3);
    same_report(run(&inputs, Some(cache.path())), &expected, 4);
    assert_eq!(entries(cache.path()), mixed);
}

#[test]
fn forty_small_runs_keep_all_results_in_at_most_thirty_three_packs() {
    let cache = tempfile::tempdir().unwrap();
    for index in 0..40 {
        let report = run(&generated(index..index + 1), Some(cache.path()));
        assert_eq!(report.files_reused, 0);
    }
    let before = entries(cache.path());
    let inputs = generated(0..40);
    let expected = expected_report(40);
    same_report(run(&inputs, Some(cache.path())), &expected, 40);
    assert_eq!(entries(cache.path()), before);
    assert!(before.len() <= 33, "40 runs left {} entries", before.len());
    assert!(before.keys().all(|name| name.starts_with("pack-")));
}

#[test]
fn truncated_pack_is_a_cache_miss() {
    let cache = tempfile::tempdir().unwrap();
    let inputs = generated(0..2);
    let expected = expected_report(2);
    same_report(run(&inputs, Some(cache.path())), &expected, 0);
    let entries = entries(cache.path());
    let name = entries.keys().next().unwrap();
    let path = scope(cache.path()).join(name);
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    same_report(run(&inputs, Some(cache.path())), &expected, 0);
    same_report(run(&inputs, Some(cache.path())), &expected, 2);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn parseable_pack_under_a_different_digest_is_a_cache_miss() {
    let cache = tempfile::tempdir().unwrap();
    let inputs = generated(0..2);
    let expected = expected_report(2);
    same_report(run(&inputs, Some(cache.path())), &expected, 0);
    let directory = scope(cache.path());
    let entries = entries(cache.path());
    let name = entries.keys().next().unwrap();
    let wrong_name = format!("pack-{:064x}.json", 0);
    assert_ne!(name, &wrong_name);
    fs::rename(directory.join(name), directory.join(wrong_name)).unwrap();
    same_report(run(&inputs, Some(cache.path())), &expected, 0);
    same_report(run(&inputs, Some(cache.path())), &expected, 2);
}

#[test]
fn compaction_preserves_a_pack_repaired_after_the_listing() {
    let cache = tempfile::tempdir().unwrap();
    let inputs = generated(0..34);
    let patterns = Patterns::load(None).unwrap();
    let table = Table::default();
    let mut reports = inputs.iter().map(|(name, input)| {
        (&input.fingerprint, inspect_file(name, input, &patterns, &table).unwrap())
    });
    let directory = scope(cache.path());
    let mut initial = FileCache::open(directory.clone()).unwrap();
    for (fingerprint, report) in reports.by_ref().take(31) {
        initial.record(fingerprint, report).unwrap();
        initial.flush().unwrap();
    }
    let before = entries(cache.path());
    assert_eq!(before.len(), 31);
    let path = directory.join(before.keys().next().unwrap());
    let good = fs::read(&path).unwrap();
    fs::write(&path, b"{").unwrap();
    let malformed_path = directory.join(format!("pack-{:x}.json", Sha256::digest(b"{")));
    fs::write(&malformed_path, b"{").unwrap();

    let mut opened = FileCache::open(directory).unwrap();
    let publisher = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
    fs::write(publisher.path(), &good).unwrap();
    publisher.persist(&path).unwrap();
    for (fingerprint, report) in reports {
        opened.record(fingerprint, report).unwrap();
        opened.flush().unwrap();
    }

    assert!(path.exists(), "compaction unlinked the concurrently repaired pack");
    assert_eq!(fs::read(path).unwrap(), good);
    assert_eq!(fs::read(malformed_path).unwrap(), b"{");
    assert_eq!(entries(cache.path()).len(), 3, "the read packs were compacted");
    same_report(run(&inputs, Some(cache.path())), &expected_report(34), 34);
}
