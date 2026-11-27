//! The root slot's run-file list (LLP 1172.026.004.002.000 §2.6): 28 bytes a file, each with
//! its identity, and the count of files a slot holds.
use super::super::super::runs::{Layout, RunFile};
use super::super::super::{layout_slot_bytes, read_layout, read_slot, Slot, SLOT_FILES};

fn layout(files: usize) -> Layout {
    let file = |n: usize| RunFile {
        number: 2 + n as u32,
        id: 0x5eed_0000_0000_0000 | n as u64,
        end: 4096 * (n as u64 + 2),
        referenced: 4096 * n as u64,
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
        manifest: 2,
        manifest_id: 1,
        logs: [0, 4],
        ids: [0, 5],
        commit: 9,
        root: 3,
        ..Slot::default()
    }
}

#[test]
fn a_slot_holds_138_run_files_with_their_identities() {
    assert_eq!(SLOT_FILES, 138);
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
fn a_list_of_139_run_files_is_refused() {
    let over = layout(SLOT_FILES + 1);
    let b = layout_slot_bytes(slot(), true, &over);
    assert!(read_slot(&b, true).is_none());
}
