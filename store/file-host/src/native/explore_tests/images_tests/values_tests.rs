//! The image mutator's value files (LLP 1172.026.004.002.002 §2.7): the bytes a pointer
//! names moved, a value file's values from another store of the same shape, a value file
//! cut short, and a file's kind swapped in its header, in the root's entry, or in both.
use super::*;

/// A run file's kind, at byte 16 of its header: 1 for values.
const KIND: usize = 16;
/// A root's run-file entries, 28 bytes each after their count; an entry's published end
/// is at 12 and carries the kind in its top bit.
const ENTRIES: usize = 196;
const ENTRY: usize = 28;

/// Each value file's mutants, and each file's kind swapped.
pub(super) fn value_mutants(base: &Base, push: &mut dyn FnMut(String, String, Image)) {
    let image = &base.image;
    // A staged spare is empty until its first use writes its header: it has no kind.
    let runs: Vec<&String> = (files(image).iter())
        .filter(|n| file_role(n) == "run" && image[*n].len() >= 64)
        .map(|n| image.get_key_value(n).unwrap().0)
        .collect();
    let leaf = |name: &str| name.rsplit('/').next().unwrap().to_owned();
    for &name in &runs {
        let b = &image[name];
        let values = b.len() > UNIT && b[KIND] == 1;
        if values {
            // Each value shifted one byte on: every pointer names bytes not its value's.
            let mut m = image.clone();
            m.get_mut(name).unwrap()[UNIT..].rotate_right(1);
            push(
                "value file's values moved".into(),
                format!("{name} values moved one byte"),
                m,
            );
            let twin = base.twin.get(&(active(&base.twin) + &leaf(name)));
            if let Some(twin) = twin.filter(|t| t.len() == b.len()) {
                let mut m = image.clone();
                m.get_mut(name).unwrap()[UNIT..].copy_from_slice(&twin[UNIT..]);
                push(
                    "value file's values from another store of the same shape".into(),
                    format!("{name} values from the twin"),
                    m,
                );
            }
            for (at, len) in [("its header", UNIT), ("half", UNIT + (b.len() - UNIT) / 2)] {
                let mut m = image.clone();
                m.get_mut(name).unwrap().truncate(len);
                push(
                    "value file cut short".into(),
                    format!("{name} cut to {at}"),
                    m,
                );
            }
        }
        // The kind swapped in the file's header, in the root's entry, and in both.
        let number: u32 = leaf(name)[1..].parse().unwrap();
        for (where_, header, entry) in [
            ("header", true, false),
            ("root entry", false, true),
            ("header and root entry", true, true),
        ] {
            let mut m = image.clone();
            if header {
                let f = m.get_mut(name).unwrap();
                f[KIND] ^= 1;
                let sum = crc32(&[&f[..60]]);
                f[60..64].copy_from_slice(&sum.to_le_bytes());
            }
            if entry && !swap_entry(&mut m, number) {
                continue;
            }
            let kind = if values {
                "value file"
            } else {
                "file of parts"
            };
            push(
                format!("{kind}'s kind swapped in its {where_}"),
                format!("{name} kind swapped in {where_}"),
                m,
            );
        }
    }
}

/// Flips the kind in each root slot's entry for run file `number`, resealing each slot;
/// whether any root lists it inline.
fn swap_entry(image: &mut Image, number: u32) -> bool {
    let slots = active(image) + "0";
    let f = image.get_mut(&slots).unwrap();
    let mut found = false;
    for root in 0..3 {
        let slot = &mut f[root * UNIT..(root + 1) * UNIT];
        let count = u32::from_le_bytes(slot[ENTRIES - 4..ENTRIES].try_into().unwrap());
        let entries = (0..count as usize).map(|i| ENTRIES + i * ENTRY);
        let entry = entries
            .take_while(|at| at + ENTRY <= UNIT - 4)
            .find(|&at| u32::from_le_bytes(slot[at..at + 4].try_into().unwrap()) == number);
        if let Some(at) = entry {
            slot[at + 12 + 7] ^= 0x80;
            let sum = crc32(&[&slot[..UNIT - 4]]);
            slot[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
            found = true;
        }
    }
    found
}
