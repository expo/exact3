use sha2::{Digest, Sha256};

#[derive(Default, Debug)]
pub(super) struct Work {
    pub bytes: usize,
    pub hashes: usize,
}
fn hash(bytes: &[u8], work: &mut Work) -> [u8; 32] {
    work.bytes += bytes.len();
    work.hashes += 1;
    Sha256::digest(bytes).into()
}
// A checked design replacement preserves sites and choices. Bind their envelope to its
// publication only after checking the old binding and checksum; the runner checks structure.
// For B retained metadata bytes and O/N old/new publication bytes: four hashes and
// at most 3B + O + N byte operations, including the copy and two digest writes.
// The listener also loads the metadata and encodes both plans, for 4B + 2O + 2N.
pub(super) fn bind(
    table: &[u8],
    old: &[u8],
    new: &[u8],
    excess: bool,
) -> Result<(Vec<u8>, Work), String> {
    let fix = "development selections are corrupt or stale; rebuild the development bundle";
    if table.len() < 68 || !matches!(table.get(..4), Some(b"XST\x01" | b"XST\x02")) {
        return Err(fix.into());
    }
    let end = table.len() - 32;
    let mut work = Work::default();
    if table[4..36] != hash(old, &mut work) || table[end..] != hash(&table[..end], &mut work) {
        return Err(fix.into());
    }
    let mut bound = table.to_vec();
    work.bytes += table.len();
    bound[4..36].copy_from_slice(&hash(new, &mut work));
    work.bytes += 32;
    if excess {
        let _ = hash(&bound[..end], &mut work);
    }
    let checksum = hash(&bound[..end], &mut work);
    bound[end..].copy_from_slice(&checksum);
    work.bytes += 32;
    Ok((bound, work))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn table(plan: &[u8], size: usize) -> Vec<u8> {
        let mut b = b"XST\x02".to_vec();
        b.extend(Sha256::digest(plan));
        b.extend(0u32.to_le_bytes());
        b.extend(serde_json::to_vec(&serde_json::json!({"padding":"x".repeat(size)})).unwrap());
        b.extend(Sha256::digest(&b));
        b
    }
    #[test]
    fn checked_metadata_rebinding_has_a_counted_bound_and_refuses_excess_work() {
        let mut accepted = 0;
        for size in [256, 8192] {
            let (old, new) = (vec![1; size], vec![2; size]);
            let table = table(&old, size);
            let accepts = |b: &[u8]| exact_style::SelectionTable::read(b, &new).is_ok();
            let listener = crate::Listener {
                selections: Some(table.clone()),
                ..Default::default()
            };
            let started = std::time::Instant::now();
            let (bound, work) = listener.bound_selections(&old, &new, false).unwrap();
            let ceiling = 4 * table.len() + 2 * old.len() + 2 * new.len();
            assert!(accepts(&bound));
            accepted += 1;
            assert!(!accepts(&table));
            assert!(work.bytes <= ceiling && work.hashes == 4);
            eprintln!(
                "metadata {size}: {work:?}, bound {ceiling}, {:?}",
                started.elapsed()
            );
            let (_, excess) = listener.bound_selections(&old, &new, true).unwrap();
            assert!(excess.bytes > ceiling && excess.hashes > 4);
            for at in [0, 4, 45, table.len() - 1] {
                let mut corrupt = table.clone();
                corrupt[at] ^= 1;
                assert!(bind(&corrupt, &old, &new, false).is_err());
            }
        }
        assert_eq!(accepted, 2);
    }
}
