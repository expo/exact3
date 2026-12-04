use super::{next_sequence, Ledger, LedgerEntry};
use std::fs::{self, File};

fn sample_entry(seq: u64, root_version: u64) -> LedgerEntry {
    LedgerEntry {
        sequence: seq,
        root_version,
        channel: "stable".into(),
        issued_at: 1_800_000_000 + seq,
        target: "aarch64-apple-darwin".into(),
        commit: "a".repeat(40),
        record_sha256: "b".repeat(64),
        core_sha256: "c".repeat(64),
        targets_sha256: format!("{seq:064x}"),
    }
}

#[test]
fn sequence_starts_at_one_and_cannot_wrap() {
    assert_eq!(next_sequence(0).unwrap(), 1);
    assert_eq!(next_sequence(u64::MAX - 1).unwrap(), u64::MAX);
    assert_eq!(
        next_sequence(u64::MAX).unwrap_err().code,
        "toolchain.sequence-exhausted"
    );
}

#[test]
fn seeded_ledger_refuses_root_version_rollback_and_sequence_gaps() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("targets.der.ledger");
    fs::write(&path, b"").unwrap();
    let home = File::open(tmp.path()).unwrap();
    let mut ledger = Ledger::load(&path).unwrap();
    ledger.append(&path, &home, &sample_entry(1, 2)).unwrap();
    ledger.append(&path, &home, &sample_entry(2, 2)).unwrap();

    let reloaded = Ledger::load(&path).unwrap();
    assert_eq!(reloaded.entries.len(), 2);
    assert_eq!(reloaded.last().unwrap().root_version, 2);

    // Seeded root_version rollback in persisted ledger must be refused on load.
    let mut bad_bytes = reloaded.bytes().to_vec();
    bad_bytes.extend_from_slice(&serde_json::to_vec(&sample_entry(3, 1)).unwrap());
    bad_bytes.push(b'\n');
    fs::write(&path, &bad_bytes).unwrap();
    assert_eq!(
        Ledger::load(&path).unwrap_err().code,
        "toolchain.ledger-invalid"
    );

    // Seeded sequence gap must be refused on load.
    let mut gap_bytes = reloaded.bytes().to_vec();
    gap_bytes.extend_from_slice(&serde_json::to_vec(&sample_entry(4, 2)).unwrap());
    gap_bytes.push(b'\n');
    fs::write(&path, &gap_bytes).unwrap();
    assert_eq!(
        Ledger::load(&path).unwrap_err().code,
        "toolchain.ledger-invalid"
    );
}
