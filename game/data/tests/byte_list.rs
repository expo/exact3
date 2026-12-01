//! A byte list decodes as one copy: what it reads, and what it refuses where, is
//! what the loop every other list shares gives a list of one-byte items.

use exact_game_data::{decode, DecodeError, Reader};

/// A count, then `bytes` bytes.
fn list(count: u32, bytes: u8) -> Vec<u8> {
    [
        count.to_le_bytes().as_slice(),
        &(0..bytes).collect::<Vec<_>>(),
    ]
    .concat()
}

/// The first bytes on which `ours` reads otherwise than a list of `i8`, which the
/// shared loop reads: no count, part of one, an empty list, a whole one, one byte
/// short, one byte over, and counts past every byte.
fn first_difference(ours: fn(&[u8]) -> Result<Vec<u8>, DecodeError>) -> Option<Vec<u8>> {
    let cases = [
        vec![],
        vec![1, 0],
        list(0, 0),
        list(3, 3),
        list(3, 2),
        list(3, 4),
        list(255, 255),
        list(u32::MAX, 5),
    ];
    let shared =
        |bytes: &[u8]| decode::<Vec<i8>>(bytes).map(|l| l.iter().map(|b| *b as u8).collect());
    cases.into_iter().find(|bytes| ours(bytes) != shared(bytes))
}

#[test]
fn a_byte_list_reads_and_refuses_as_the_shared_loop_does() {
    assert_eq!(first_difference(decode::<Vec<u8>>), None);
}

#[test]
fn seeded_byte_list_whose_count_is_not_bounded_is_refused() {
    let unbounded = |bytes: &[u8]| {
        let mut r = Reader::new(bytes);
        let n = r.u32()? as usize;
        let out = r.take(n)?.to_vec();
        r.finish()?;
        Ok(out)
    };
    assert_eq!(first_difference(unbounded), Some(list(3, 2)));
}
