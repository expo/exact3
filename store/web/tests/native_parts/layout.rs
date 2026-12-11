//! The root slot's run-file list (LLP 1172.026.004.002.000 §2.6): 28 bytes a file, each with
//! its identity, and the count of files a slot holds.
use super::super::super::runs::{Layout, RunFile};
use super::super::super::{
    crc32, fits, layout_slot_bytes, read_layout, read_slot, Slot, SLOT_FILES, UNIT,
};

fn layout(files: usize) -> Layout {
    let file = |n: usize| RunFile {
        number: 2 + n as u32,
        id: 0x5eed_0000_0000_0000 | n as u64,
        end: 4096 * (n as u64 + 2),
        referenced: 4096 * n as u64,
        values: n % 3 == 0,
    };
    Layout {
        store: 7,
        files: (0..files).map(file).collect(),
        commit: 9,
        ..Layout::default()
    }
}

fn slot() -> Slot {
    Slot {
        store: 7,
        generation: 3,
        next: 6,
        logs: [0, 4],
        files: [0, 4],
        frames: [0, UNIT as u64],
        firsts: [0, 1],
        ids: [0, 5],
        commit: 9,
        root: 3,
        ..Slot::default()
    }
}

#[test]
fn a_slot_holds_136_run_files_with_their_identities() {
    assert_eq!(SLOT_FILES, 136);
    let full = layout(SLOT_FILES);
    for head in [false, true] {
        let b = layout_slot_bytes(slot(), head, &full);
        assert_eq!(b.len(), 4096);
        assert!(read_slot(&b, head).is_some(), "head {head}");
    }
    assert_eq!(
        read_layout(&layout_slot_bytes(slot(), false, &full)),
        Some(full)
    );
}

#[test]
fn a_list_of_137_run_files_is_refused() {
    // A layout of 137 inline files is not written; a slot whose count says 137, sealed,
    // is not read.
    assert!(!fits(&layout(SLOT_FILES + 1)));
    let mut b = layout_slot_bytes(slot(), true, &layout(SLOT_FILES));
    // A head's layout begins at byte 184; its count of run files follows six table roots.
    let count = 184 + 96;
    b[count..count + 4].copy_from_slice(&(SLOT_FILES as u32 + 1).to_le_bytes());
    let sum = crc32(&[&b[..4092]]);
    b[4092..].copy_from_slice(&sum.to_le_bytes());
    assert!(read_slot(&b, true).is_none());
    b[count..count + 4].copy_from_slice(&(SLOT_FILES as u32).to_le_bytes());
    let sum = crc32(&[&b[..4092]]);
    b[4092..].copy_from_slice(&sum.to_le_bytes());
    assert!(read_slot(&b, true).is_some());
}

#[test]
fn unhydrated_overflow_head_layout_round_trips_without_panic() {
    use super::super::super::{head_layout, parts::table::Ref, runs::list::Tree};

    let mut full = layout(70);
    full.list = Tree {
        root: Some(Ref {
            file: 9,
            offset: 4096,
            checksum: 0x1234_5678,
        }),
        count: 100,
        levels: Vec::new(),
    };
    let encoded = layout_slot_bytes(slot(), true, &full);
    assert!(read_slot(&encoded, true).is_some());
    let decoded = head_layout(&encoded).expect("head layout decodes");
    assert_eq!(decoded.files.len(), 70);
    assert_eq!(decoded.list.count, 100);
    assert_eq!(decoded.list.root, full.list.root);
    let reencoded = layout_slot_bytes(slot(), true, &decoded);
    assert_eq!(reencoded, encoded);
}
