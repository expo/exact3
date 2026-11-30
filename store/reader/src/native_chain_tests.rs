use super::*;
use alloc::vec;
use std::println;

const STORE: [u8; 16] = [7; 16];

fn ids(file: u64) -> [u8; 24] {
    let mut ids = [0; 24];
    ids[..16].copy_from_slice(&STORE);
    ids[16..].copy_from_slice(&file.to_le_bytes());
    ids
}

/// A frame's bytes laid from `at`, each later unit it reaches beginning with eight zeros.
#[allow(clippy::too_many_arguments)]
fn lay(
    log: &mut Vec<u8>,
    at: usize,
    tag: &[u8; 8],
    ids: &[u8; 24],
    session: u64,
    origin: usize,
    offset: usize,
    data: &[u8],
) -> usize {
    let mut h = tag.to_vec();
    h.extend(ids);
    h.extend(session.to_le_bytes());
    h.extend((origin as u64).to_le_bytes());
    h.extend(
        (if offset == usize::MAX {
            u64::MAX
        } else {
            offset as u64
        })
        .to_le_bytes(),
    );
    h.extend((data.len() as u32).to_le_bytes());
    let sum = crc32(&[&h, data]);
    h.extend(sum.to_le_bytes());
    h.extend(data);
    let mut pos = at;
    for &byte in &h {
        if pos != at && pos.is_multiple_of(UNIT) {
            pos += 8;
        }
        if log.len() < pos + 1 {
            log.resize(pos + 1, 0);
        }
        log[pos] = byte;
        pos += 1;
    }
    pos
}

fn first_unit(ids: &[u8; 24]) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend([VERSION, 0, LOG, 12]);
    let sum = crc(&b);
    b.extend(sum.to_le_bytes());
    b.resize(36, 0);
    b.extend(ids);
    b.resize(UNIT - 4, 0);
    let sum = crc32(&[&b]);
    b.extend(sum.to_le_bytes());
    b
}

/// The first segment and its own replica, in an otherwise empty group.
fn begin(log: &mut Vec<u8>, ids: &[u8; 24], session: u64) -> usize {
    let mut data = vec![0; HOST];
    data[0] = SEGMENT;
    data[8..16].copy_from_slice(&(UNIT as u64).to_le_bytes());
    data[24..28].copy_from_slice(&2u32.to_le_bytes());
    data[32..68].copy_from_slice(&engine_unit(1, 1)[..36]);
    lay(log, UNIT, FIRST, ids, session, UNIT, usize::MAX, &data);
    data[1] = 1;
    lay(log, 2 * UNIT, FIRST, ids, session, UNIT, usize::MAX, &data);
    log.resize(5 * UNIT, 0);
    5 * UNIT
}

fn unpacked(log: &[u8], ids: &[u8; 24], chain: Chain) -> Result<Vec<u8>, Outcome> {
    let (segments, _) = unpack_log(log, ids, UNIT, None, chain)?;
    let [segment] = segments
        .try_into()
        .map_err(|_| Outcome::CannotRecover(Rule::Sequence))?;
    let Segment { view, .. } = segment;
    Ok(view)
}

/// One format 1 record around `fill`: its length and the length's complement, the rest of
/// its prefix, `fill` and its sum, as a group frame's data must be.
fn record(fill: &[u8]) -> Vec<u8> {
    let length = fill.len() as u32;
    let mut b = length.to_le_bytes().to_vec();
    b.extend((!length).to_le_bytes());
    b.resize(28, 0);
    b.extend(fill);
    b.extend([0; 4]);
    b
}

/// A copied group of one frame at `place` and its copy; the place after them.
fn copied(
    log: &mut Vec<u8>,
    ids: &[u8; 24],
    session: u64,
    place: usize,
    offset: usize,
    data: &[u8],
) -> usize {
    let end = lay(log, place, FIRST, ids, session, place, offset, data);
    let copy = end.next_multiple_of(UNIT);
    let end = lay(log, copy, FIRST, ids, session, place, offset, data);
    end.next_multiple_of(UNIT)
}

/// Session A's group at unit 1, then session B's at the place after A's copy, with no
/// floor between, and the same with a floor between.
fn sessions(floor: bool) -> Vec<u8> {
    let ids = ids(9);
    let mut log = first_unit(&ids);
    let a = record(&[b'a'; 100]);
    let at = begin(&mut log, &ids, 0xA);
    let mut place = copied(&mut log, &ids, 0xA, at, UNIT, &a);
    if floor {
        let length = UNIT + a.len();
        lay(&mut log, place, FLOOR, &ids, 0xA, place, length, &[]);
        lay(&mut log, place + UNIT, FLOOR, &ids, 0xA, place, length, &[]);
        place += 2 * UNIT;
    }
    copied(&mut log, &ids, 0xB, place, 2 * UNIT, &record(b"stale-b"));
    log.resize(log.len().next_multiple_of(UNIT), 0);
    log
}

fn holds(view: &Result<Vec<u8>, Outcome>, text: &[u8]) -> bool {
    view.as_ref()
        .is_ok_and(|v| v.windows(text.len()).any(|w| w == text))
}

#[test]
fn a_session_changes_only_at_unit_one_or_after_a_floor() {
    let ids = ids(9);
    let sound = unpacked(&sessions(false), &ids, Chain::Sound);
    assert!(holds(&sound, &[b'a'; 100]), "{sound:?}");
    assert!(
        !holds(&sound, b"stale-b"),
        "the sound chain took a stale group"
    );
    assert_eq!(sound.as_ref().map(Vec::len), Ok(UNIT + 132));
    let after = unpacked(&sessions(true), &ids, Chain::Sound);
    assert!(
        holds(&after, b"stale-b"),
        "a session after a floor is refused: {after:?}"
    );
    // The seed: a chain that admits a change of session anywhere but after a floor.
    let seeded = unpacked(&sessions(false), &ids, Chain::AnySession);
    assert!(
        holds(&seeded, b"stale-b"),
        "the seeded chain must accept the stale group: {seeded:?}"
    );
    println!(
        "seed: a chain that admits a change of session anywhere but after a floor accepts a stale group ({} view bytes, sound {})",
        seeded.map_or(0, |v| v.len()),
        UNIT + 132
    );
}

fn selector() -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend([2, 0, SELECTOR, 0]);
    let sum = crc(&b);
    b.extend(sum.to_le_bytes());
    b.extend(7u128.to_le_bytes());
    b.extend(STORE);
    b.extend(2u32.to_le_bytes());
    b.resize(60, 0);
    let sum = crc32(&[&b]);
    b.extend(sum.to_le_bytes());
    b
}

fn slot(kind: u8, store: [u8; 16], generation: u64, root: u64) -> Vec<u8> {
    let mut b = MAGIC.to_vec();
    b.extend([VERSION, 0, kind, 0]);
    let sum = crc(&b);
    b.extend(sum.to_le_bytes());
    b.extend(store);
    b.extend(generation.to_le_bytes());
    b.extend(1u64.to_le_bytes());
    // The next file number and the flags.
    b.extend(3u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.resize(96, 0); // No frozen segment.
    b.extend(2u32.to_le_bytes()); // Live segment number.
    b.extend(2u32.to_le_bytes()); // Log file.
    b.extend(6u64.to_le_bytes()); // File identity.
    b.extend((UNIT as u64).to_le_bytes()); // Frame.
    b.extend(1u64.to_le_bytes()); // First commit.
    b.extend(1u64.to_le_bytes()); // Segment epoch.
    b.extend(0u64.to_le_bytes()); // Frozen file end.
    b.extend(0u64.to_le_bytes()); // Last run commit.
    if kind == HEAD {
        b.extend(root.to_le_bytes());
        b.extend(0u64.to_le_bytes());
        b.extend(8192u64.to_le_bytes());
    }
    b.resize(UNIT - 4, 0);
    let sum = crc32(&[&b]);
    b.extend(sum.to_le_bytes());
    b
}

/// One root of generation 1 and four head slots, two holding `heads`.
fn slots(heads: [Vec<u8>; 2]) -> Vec<u8> {
    let mut b = slot(ROOT, STORE, 1, 0);
    b.resize(3 * UNIT, 0);
    for h in heads {
        b.extend(h);
    }
    b.resize(SLOTS * UNIT, 0);
    b
}

fn head(generation: u64, root: u64) -> Vec<u8> {
    slot(HEAD, STORE, generation, root)
}

#[test]
fn heads_are_read_in_either_slot_and_two_of_one_generation_refused() {
    let s = selector();
    let read = |heads| {
        let mut image = Image::new();
        image.insert("0".into(), slots(heads));
        read_native(7, &s, &image)
    };
    let twins = [head(3, 1), head(3, 1)];
    assert_eq!(native_head(&s, &slots(twins.clone())), None);
    assert_eq!(read(twins), Outcome::CannotRecover(Rule::Manifest));
    for heads in [[head(5, 1), head(4, 1)], [head(4, 1), head(5, 1)]] {
        assert_eq!(
            native_head(&s, &slots(heads.clone())).map(|h| h.generation),
            Some(5)
        );
        // Past the heads, the open goes on to the log the root names.
        assert_eq!(read(heads), Outcome::CannotRecover(Rule::Missing));
    }
    let ignored = [slot(HEAD, [8; 16], 9, 1), slot(HEAD, STORE, u64::MAX, 1)];
    assert_eq!(native_head(&s, &slots(ignored.clone())), None);
    assert_eq!(read(ignored), Outcome::CannotRecover(Rule::Missing));
    let above = [head(2, 2), head(1, 1)];
    assert_eq!(read(above), Outcome::CannotRecover(Rule::Manifest));
}

/// One record a frame (§6): a group whose frame holds ten zero bytes past its record, in
/// its primary and its copy, is not read.
#[test]
fn a_frame_holding_more_than_its_record_is_not_read() {
    let ids = ids(9);
    let mut log = first_unit(&ids);
    let mut data = record(&[b'a'; 100]);
    data.extend([0; 10]);
    let at = begin(&mut log, &ids, 0xA);
    copied(&mut log, &ids, 0xA, at, UNIT, &data);
    log.resize(log.len().next_multiple_of(UNIT), 0);
    let view = unpacked(&log, &ids, Chain::Sound);
    assert!(!holds(&view, &[b'a'; 100]), "{view:?}");
    let mut log = first_unit(&ids);
    let at = begin(&mut log, &ids, 0xA);
    copied(&mut log, &ids, 0xA, at, UNIT, &record(&[b'a'; 100]));
    assert!(holds(&unpacked(&log, &ids, Chain::Sound), &[b'a'; 100]));
}
