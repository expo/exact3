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
/// One record of eight bytes of entries, within a unit of the engine's view.
fn record(fill: u8) -> Vec<u8> {
    record_of(UNIT as u64, 8, fill)
}
/// One record of `entries` bytes at `logical`, as the engine frames it: its length and the
/// length's complement, the rest of its prefix, the entries and its sum, with the engine's
/// zero word at each later unit boundary of its view.
fn record_of(logical: u64, entries: usize, fill: u8) -> Vec<u8> {
    let mut plain = (entries as u32).to_le_bytes().to_vec();
    plain.extend((!(entries as u32)).to_le_bytes());
    plain.resize(28, 0);
    plain.resize(28 + entries, fill);
    plain.extend([0; 4]);
    let mut out = Vec::new();
    for b in plain {
        if !out.is_empty() && (logical as usize + out.len()).is_multiple_of(UNIT) {
            out.extend([0; 8]);
        }
        out.push(b);
    }
    out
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
    let rec = record_of(UNIT as u64, COPY_LIMIT + 10, 7);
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
    let rec = record_of(UNIT as u64, COPY_LIMIT + 10, 9);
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
            let mut logical = UNIT as u64;
            for (entries, fill) in [(n - 32, 7), (8, b'b'), (8, b'c')] {
                let r = record_of(logical, entries, fill);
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

/// One record a frame (§6): a group frame whose data holds ten zero bytes past its record
/// is not a frame of the log, in its primary and its copy; a seeded reading that takes a
/// frame of any length reads it.
#[test]
fn a_frame_holding_more_than_its_record_is_not_read() {
    let mut log = first();
    let mut g = Group::new(ids(1));
    let mut data = record(b'a');
    data.extend([0; 10]);
    let (at, bytes) = g.append(UNIT as u64, &data);
    put(&mut log, at, &bytes);
    let (at, bytes) = g.barrier().unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(UNIT), 0);
    let records = |chain| replay_by(&log, &ids(1), chain).map(|r| r.records.len());
    assert!(records(Chain::Sound).is_ok_and(|n| n == 0));
    assert!(records(Chain::AnyLength).is_ok_and(|n| n == 1));
    println!("seed: a reading that takes any frame length replays the padded record");
}

/// A log of `groups` groups of one session, every eighth uncopied (twenty records of 4,000
/// bytes, 80 KB) and the rest copied (four records of 1,000 bytes), then a floor, in a
/// 1 MiB step; the records' bytes.
fn groups_of(groups: usize) -> (Vec<u8>, usize) {
    let mut log = first();
    let mut g = Group::new(ids(9));
    let (mut logical, mut records) = (UNIT as u64, 0);
    for k in 0..groups {
        logical = logical.next_multiple_of(UNIT as u64);
        let (count, entries) = if k % 8 == 7 { (20, 4_000) } else { (4, 1_000) };
        for _ in 0..count {
            let r = record_of(logical, entries, k as u8);
            let (at, bytes) = g.append(logical, &r);
            put(&mut log, at, &bytes);
            (logical, records) = (logical + r.len() as u64, records + r.len());
        }
        if let Some((at, bytes)) = g.barrier() {
            put(&mut log, at, &bytes);
        }
        g.settled();
    }
    let (at, bytes) = g.close(logical).unwrap();
    put(&mut log, at, &bytes);
    log.resize(log.len().next_multiple_of(1 << 20), 0);
    (log, records)
}

/// The bytes a replay sums by CRC-32 against the bytes of the log up to its chain's end:
/// each stored frame, primary and copy, is summed once, at 8 and at 64 groups.
fn summed_once(chain: Chain) -> Result<String, String> {
    let mut out = Vec::new();
    for groups in [8, 64] {
        let (log, records) = groups_of(groups);
        crate::native::take_crc32_bytes();
        let start = std::time::Instant::now();
        let r = replay_by(&log, &ids(0), chain).map_err(|e| format!("{e:?}"))?;
        let (summed, time) = (crate::native::take_crc32_bytes(), start.elapsed());
        assert_eq!(r.records.len(), groups / 8 * 20 + (groups - groups / 8) * 4);
        assert!(r.fresh && r.zero);
        let reading = format!(
            "{groups} groups: {records} B of records, chain end {}, CRC-32 {summed} B, {time:?}",
            r.end
        );
        if summed > r.end as u64 {
            return Err(format!("summed more than the stored frames: {reading}"));
        }
        out.push(reading);
    }
    Ok(out.join("; "))
}

#[test]
fn a_replay_sums_each_stored_frame_once() {
    println!("{}", summed_once(Chain::Sound).unwrap());
    let refusal = summed_once(Chain::CopyTwice).unwrap_err();
    assert!(refusal.starts_with("summed more"), "{refusal}");
    println!("seed: {refusal}");
}
