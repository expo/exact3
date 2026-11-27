use super::*;

fn ids(session: u64) -> Ids {
    Ids {
        store: 0x5107e,
        file: 0xf11e,
        session,
    }
}
fn first() -> Vec<u8> {
    let mut b = crate::format::header(2).to_vec();
    b.resize(UNIT, 0);
    log_first(&b, 0x5107e, 0xf11e).unwrap()
}
/// One record, as the engine frames it: its length in the first four bytes.
fn record(fill: u8) -> Vec<u8> {
    let mut r = 24u32.to_le_bytes().to_vec();
    r.resize(24, fill);
    r
}
fn put(log: &mut Vec<u8>, at: u64, bytes: &[u8]) {
    let end = at as usize + bytes.len();
    if log.len() < end {
        log.resize(end, 0);
    }
    log[at as usize..end].copy_from_slice(bytes);
}
/// Session A's copied strict group at unit 1, then a group of session B written at the
/// place after A's copy with no floor between: a session that never began there.
fn stale() -> Vec<u8> {
    let mut log = first();
    let mut a = Group::new(ids(1));
    let (at, bytes) = a.append(UNIT as u64, &record(b'a'));
    put(&mut log, at, &bytes);
    let (at, bytes) = a.barrier().unwrap();
    put(&mut log, at, &bytes);
    let mut b = Group::at(ids(2), a.end);
    let (at, bytes) = b.append(2 * UNIT as u64, &record(b'b'));
    put(&mut log, at, &bytes);
    let (at, bytes) = b.barrier().unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(UNIT) + UNIT, 0);
    log
}

/// O2 sessions: a change of session anywhere but after a floor ends the chain; the
/// seeded chain that admits it accepts a stale group.
#[test]
fn a_session_begins_only_at_unit_one_or_after_a_floor() {
    let log = stale();
    let sound = replay(&log, &ids(0)).unwrap();
    assert_eq!(
        sound.records.len(),
        1,
        "the stale group is not this chain's"
    );
    let seeded = replay_by(&log, &ids(0), Chain::SessionAnywhere).unwrap();
    assert_eq!(
        seeded.records.len(),
        2,
        "the seeded chain must accept the stale group"
    );
    println!("seed: a chain that admits a change of session anywhere accepted a stale group");
}

/// After a floor any session may begin; a floor follows a group of its session, and the
/// floor's copy stands in for its damaged unit.
#[test]
fn a_floor_begins_a_session_and_its_copy_stands_in() {
    let mut log = first();
    let mut a = Group::new(ids(1));
    let data = vec![7u8; COPY_LIMIT + 10];
    let mut rec = ((COPY_LIMIT + 10) as u32).to_le_bytes().to_vec();
    rec.extend(&data[4..]);
    let (at, bytes) = a.append(UNIT as u64, &rec);
    put(&mut log, at, &bytes);
    assert!(a.barrier().is_none(), "a group over 64 KiB has no copy");
    a.settled();
    assert!(a.owes());
    let logical = (UNIT + rec.len()) as u64;
    let (at, bytes) = a.floor(logical).unwrap();
    put(&mut log, at, &bytes);
    let mut b = Group::at(ids(2), a.end);
    let (at, bytes) = b.append(logical.next_multiple_of(UNIT as u64), &record(b'b'));
    put(&mut log, at, &bytes);
    let (at, bytes) = b.barrier().unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(UNIT), 0);
    assert_eq!(replay(&log, &ids(0)).unwrap().records.len(), 2);
    let floor = log.windows(8).position(|w| w == FLOOR).unwrap();
    log[floor + 100] ^= 1;
    log[floor..floor + 8].fill(0);
    assert_eq!(
        replay(&log, &ids(0)).unwrap().records.len(),
        2,
        "the copy stands in"
    );
}

/// O5: a log body of another store or another file under this log's first unit reads
/// as no records; the seeded frame test that ignores identities reads them.
#[test]
fn frames_of_another_store_or_file_are_not_this_logs() {
    let mut log = first();
    let mut a = Group::new(ids(1));
    let (at, bytes) = a.append(UNIT as u64, &record(b'a'));
    put(&mut log, at, &bytes);
    let (at, bytes) = a.barrier().unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(UNIT), 0);
    assert_eq!(replay(&log, &ids(0)).unwrap().records.len(), 1);
    for other in [
        Ids {
            store: 0x07e2,
            ..ids(0)
        },
        Ids {
            file: 0xf12e,
            ..ids(0)
        },
    ] {
        // The other log's own first unit, this log's body after it.
        let mut b = crate::format::header(2).to_vec();
        b.resize(UNIT, 0);
        let mut spliced = log_first(&b, other.store, other.file).unwrap();
        spliced.extend(&log[UNIT..]);
        let read = replay(&spliced, &other).unwrap();
        assert_eq!(read.records.len(), 0, "another log's frames were read");
        let seeded = replay_by(&spliced, &other, Chain::ForeignFrames).unwrap();
        assert_eq!(seeded.records.len(), 1, "the seeded test must read them");
    }
    println!("seed: a frame test that ignores identities read another store's and file's frames");
}

/// Floor debt: damage inside an uncopied group that a later group's barrier witnesses is
/// refused, never read short.
#[test]
fn damage_in_an_uncopied_group_a_later_group_witnesses_is_refused() {
    let mut log = first();
    let mut a = Group::new(ids(1));
    let mut rec = ((COPY_LIMIT + 10) as u32).to_le_bytes().to_vec();
    rec.resize(COPY_LIMIT + 10, 9);
    let (at, bytes) = a.append(UNIT as u64, &rec);
    put(&mut log, at, &bytes);
    a.barrier();
    a.settled();
    let logical = (UNIT + rec.len()) as u64;
    let (at, bytes) = a.append(logical.next_multiple_of(UNIT as u64), &record(b'c'));
    put(&mut log, at, &bytes);
    let (at, bytes) = a.barrier().unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(UNIT), 0);
    assert_eq!(replay(&log, &ids(0)).unwrap().records.len(), 2);
    log[5 * UNIT + 100] ^= 1;
    assert!(replay(&log, &ids(0)).is_err(), "damage read short");
    let seeded = replay_by(&log, &ids(0), Chain::NoWitness).unwrap();
    assert_eq!(seeded.records.len(), 0, "the seeded chain must read short");
    println!("seed: a chain that ends quietly at damage read the log short, 0 records of 2");
    let cut = log[..6 * UNIT].to_vec();
    let kept = replay(&cut, &ids(0));
    assert!(kept.is_ok(), "a cut that keeps a prefix is a torn tail");
}

/// A frame may begin within its header's tag of a unit's end: its tag continues after the
/// unit's continuation word, and the chain reads it, in an open group and a copied one.
#[test]
fn a_frame_whose_tag_straddles_a_unit_boundary_is_read() {
    for before in 1..8 {
        for strict in [false, true] {
            let mut log = first();
            let mut a = Group::new(ids(1));
            // The first frame ends `before` bytes short of unit 2.
            let n = 2 * UNIT - before - UNIT - FRAME;
            let mut big = (n as u32).to_le_bytes().to_vec();
            big.resize(n, 7);
            let mut logical = UNIT as u64;
            for r in [big, record(b'b'), record(b'c')] {
                let (at, bytes) = a.append(logical, &r);
                put(&mut log, at, &bytes);
                logical += r.len() as u64;
            }
            if strict {
                let (at, bytes) = a.barrier().unwrap();
                put(&mut log, at, &bytes);
            }
            log.resize(log.len().next_multiple_of(UNIT), 0);
            let read = replay(&log, &ids(0)).unwrap();
            assert_eq!(read.records.len(), 3, "{before} bytes before the boundary");
        }
    }
}
