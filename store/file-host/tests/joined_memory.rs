//! The memory a query's joined value reads hold (LLP 1172.026.004.002.004 §6): a gather
//! holds its answer and no other copy of a value, a value alone is held once, and a range's
//! full window holds its reads, values and gaps, within a quarter more than its 1 MiB, beside
//! its rows; its keys, inline values and reads together within the stated bound, a short
//! joined read included. Peaks are the added live bytes on the calling thread, from the
//! counting allocator.
use super::file_host::NativeDirectory;
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store};
use exact_store_web::Options;

mod measure {
    include!("../../web/tests/measure/mod.rs");

    /// The added live bytes of the measured call so far.
    pub(super) fn live() -> isize {
        ACTIVE.get().expect("inside a measured call").1.bytes
    }
}

fn host() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    NativeDirectory::new(7, options)
}

#[test]
fn a_gather_holds_its_answer_and_no_other_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    // Eight runs of 16 KiB values, interleaved in key order: a gather in key order meets
    // each run before it has taken all of any.
    for stripe in 0..8u8 {
        let puts = (stripe..64).step_by(8);
        let puts = puts.map(|k| Operation::Put(vec![k], vec![k; 16 << 10]));
        h.commit(&Batch::new(puts).unwrap(), Durability::Strict)
            .unwrap();
        while h.maintain().unwrap() {}
    }
    let keys: Vec<[u8; 1]> = (0..64).map(|k| [k]).collect();
    let keys: Vec<&[u8]> = keys.iter().map(|k| k.as_slice()).collect();
    h.get_many(&keys).unwrap();
    let (answer, alloc, _) = measure::measured(1, || h.get_many(&keys).unwrap());
    for (k, value) in answer.iter().enumerate() {
        assert_eq!(value.as_deref(), Some(&[k as u8; 16 << 10][..]));
    }
    // The answer is 1,050,112 bytes. Joined reads copied out of buffers of 128 KiB held
    // 943,360 more; a value read alone holds 7,424 more.
    println!("gather peak {} answer {}", alloc.peak, alloc.bytes);
    assert!(alloc.peak - alloc.bytes <= 16 << 10, "{}", alloc.peak);
}

#[test]
fn a_full_window_holds_at_most_a_quarter_more_than_its_bytes() {
    // At 1 KiB a value, a long range's first six windows hold 1,008 rows; the seventh holds
    // 1,024: 256 with a dead 4 KiB value after each, then 768 that lie end to end.
    const FIRST: u16 = 1008;
    const END: u16 = FIRST + 1024;
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    let put = |k: u16| Operation::Put((2 * k).to_be_bytes().into(), vec![k as u8; 1024]);
    let dead = |k: u16| Operation::Put((2 * k + 1).to_be_bytes().into(), vec![9; 4096]);
    let spaced = (FIRST..END).step_by(4);
    for ops in [
        (0..FIRST).map(put).collect::<Vec<_>>(),
        spaced.clone().flat_map(|k| [put(k), dead(k)]).collect(),
        (FIRST..END)
            .filter(|k| (k - FIRST) % 4 != 0)
            .map(put)
            .collect(),
    ] {
        h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
            .unwrap();
        while h.maintain().unwrap() {}
    }
    let deletes = spaced.map(|k| Operation::Delete((2 * k + 1).to_be_bytes().into()));
    h.commit(&Batch::new(deletes).unwrap(), Durability::Strict)
        .unwrap();
    let range = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    let mut peaks = [0; 2];
    for peak in &mut peaks {
        let ((), alloc, _) = measure::measured(1, || {
            let mut k = 0u16;
            h.range(range, &mut |key, v| {
                assert_eq!((key, v), (&(2 * k).to_be_bytes()[..], &[k as u8; 1024][..]));
                k += 1;
                true
            })
            .unwrap();
            assert_eq!(k, END);
        });
        *peak = alloc.peak;
    }
    // 1,310,720 bytes of reads and the window's 1,024 rows; with gaps uncharged, 2,230,108.
    println!("range peaks {peaks:?}");
    assert!(peaks[1] <= 1_310_720 + (64 << 10), "{peaks:?}");
}

#[test]
fn a_run_is_freed_once_its_last_value_was_visited() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    // Two values of 16 KiB end to end, then an inline row.
    let puts = [(0, 16 << 10), (1, 16 << 10), (2, 1)];
    let puts = puts.map(|(k, n)| Operation::Put(vec![k], vec![k; n]));
    h.commit(&Batch::new(puts).unwrap(), Durability::Strict)
        .unwrap();
    while h.maintain().unwrap() {}
    let range = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: 3,
        reverse: false,
    };
    h.range(range, &mut |_, _| true).unwrap();
    let mut live = [0isize; 3];
    let ((), alloc, _) = measure::measured(1, || {
        h.range(range, &mut |k, v| {
            live[usize::from(k[0])] = measure::live();
            assert_eq!(v[0], k[0]);
            true
        })
        .unwrap()
    });
    // The 32 KiB run both values were lent from is freed before the inline row's visit.
    println!("live at each visit {live:?}");
    assert!(live[2] + (32 << 10) <= live[1], "{live:?}");
    assert_eq!(alloc.bytes, 0);
}

fn write(h: &mut super::file_host::Handle, ops: Vec<Operation>) {
    h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
        .unwrap();
    while h.maintain().unwrap() {}
}

/// A key of `len` bytes that sorts by `n`.
fn key(n: u16, len: usize) -> Vec<u8> {
    let mut k = vec![37; len];
    k[..2].copy_from_slice(&n.to_be_bytes());
    k
}

fn everything() -> Range<'static> {
    Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    }
}

/// The most a range's window holds at once (LLP 1172.026.004.002.004 §6), for any layout
/// the format admits: 1 MiB of keys; 1 MiB of inline values; its reads, values apart and the
/// gaps joined between them, a quarter more than 1 MiB, the one value read alone after a
/// short read in place of the read that failed; 56 bytes a row slot for 4,096 rows; and
/// 148 bytes for each of at most 1,024 values apart: its pointer (20), the reference to it
/// (16), its place in the plan (24) and, where it begins an extent, the extent, its clone,
/// its state (24 each) and two counts (8 each).
const WINDOW_PEAK: isize = 3 * (1 << 20) + (1 << 18) + 56 * 4096 + 148 * 1024;

/// The query's own heap beside its window: the cursors over its parts and the blocks it
/// decodes, on a warm store.
const QUERY: isize = 32 << 10;

/// Cuts the value file that holds `pattern` last to end `past` bytes after its start.
fn cut(directory: &NativeDirectory, path: &std::path::Path, pattern: &[u8], past: u64) {
    let (file, end) = std::fs::read_dir(directory.active(path).unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with('r'))
        .find_map(|e| {
            let data = std::fs::read(e.path()).unwrap();
            let at = data.windows(pattern.len()).rposition(|w| w == pattern)?;
            let file = std::fs::OpenOptions::new().write(true).open(e.path());
            Some((file.unwrap(), at as u64 + past))
        })
        .unwrap();
    file.set_len(end).unwrap();
}

/// Eight rows of values from 16 KiB doubling to 1 MiB: a long range's windows reach 1 MiB
/// and 4,096 rows after them.
fn ramp(h: &mut super::file_host::Handle) {
    let ops =
        (0..8u16).map(|k| Operation::Put(key(k, 2), vec![k as u8; (16384 << k).min(1 << 20)]));
    write(h, ops.collect());
}

#[test]
fn a_value_alone_in_its_window_is_held_once() {
    const LONG: usize = 3 << 20;
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    let batch = Batch::new([Operation::Put(vec![1], vec![39; LONG])]).unwrap();
    let (_, saved, _) = measure::measured(1, || h.commit(&batch, Durability::Strict).unwrap());
    // The encoded record and one copy, plus framing and fixed costs.
    let peak = saved.peak;
    assert!(peak <= (2 * LONG + (64 << 10)) as isize, "{peak}");
    while h.maintain().unwrap() {}
    h.range(everything(), &mut |_, _| true).unwrap();
    let ((), alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |_, v| {
            assert_eq!(v.len(), LONG);
            false
        })
        .unwrap()
    });
    // One buffer of the value's length; a second, unused, would double it.
    assert!(alloc.peak <= (LONG + (64 << 10)) as isize, "{}", alloc.peak);
    let (answer, alloc, _) = measure::measured(1, || h.get_many(&[&[1]]).unwrap());
    assert_eq!(answer[0].as_ref().map(Vec::len), Some(LONG));
    assert!(alloc.peak - alloc.bytes <= 16 << 10, "{}", alloc.peak);
}

#[test]
fn a_mixed_window_holds_its_keys_its_rows_and_its_reads_within_the_bound() {
    // After seven rows that take a long range's windows to 1 MiB, 1,025 rows: 1,024 keys of
    // 1,023 B and a last of 1,024 B, 1 MiB of keys; 257 values of 1,024 B apart, the first
    // 256 each followed by a dead value (255 of 4 KiB, the last of 3 KiB); then 767 inline
    // values of 1,023 B and one of 767 B, 785,408 B. One window holds all 1,025 rows, and
    // its values apart and gaps are one joined read of 1,310,720 B.
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    let front = (0..7u16).map(|k| Operation::Put(key(k, 2), vec![k as u8; 16384 << k]));
    write(&mut h, front.collect());
    let mut ops = vec![];
    for i in 0..1025u16 {
        let n = match i {
            0..257 => 1024,
            1024 => 767,
            _ => 1023,
        };
        let len = if i == 1024 { 1024 } else { 1023 };
        ops.push(Operation::Put(key(100 + 2 * i, len), vec![i as u8; n]));
        if i < 256 {
            let dead = if i == 255 { 3072 } else { 4096 };
            ops.push(Operation::Put(key(101 + 2 * i, 2), vec![29; dead]));
        }
    }
    write(&mut h, ops);
    write(
        &mut h,
        (0..256)
            .map(|i| Operation::Delete(key(101 + 2 * i, 2)))
            .collect(),
    );
    h.range(everything(), &mut |_, _| true).unwrap();
    let (mut rows, mut keys, mut inline, mut live) = (0, 0, 0, [0; 2]);
    let ((), alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |k, v| {
            if k.len() > 2 {
                assert!(v.iter().all(|&b| b == rows as u8));
                keys += k.len();
                inline += if v.len() < 1024 { v.len() } else { 0 };
                match rows {
                    0 => live[0] = measure::live(),
                    1024 => live[1] = measure::live(),
                    _ => {}
                }
                rows += 1;
            }
            true
        })
        .unwrap()
    });
    assert_eq!((rows, keys, inline), (1025, 1 << 20, 785_408));
    assert_eq!(alloc.largest, 1_310_720, "the joined read");
    println!(
        "mixed window: peak {}, live at its first row {} and its last {}",
        alloc.peak, live[0], live[1]
    );
    // At its first visit the window holds its keys, its inline values and its read; at its
    // last, still its keys: a row that closed a window of its own would hold none.
    assert!(live[0] >= (1 << 20) + 785_408 + 1_310_720, "{live:?}");
    assert!(live[1] >= (1 << 20) + 785_408, "{live:?}");
    assert!(alloc.peak <= WINDOW_PEAK, "{}", alloc.peak);
}

#[test]
fn a_window_whose_joined_read_reads_short_stays_within_the_bound() {
    // A full window of 1 KiB keys: a value of 983,040 B and 64 of 1 KiB, each behind a dead
    // 4 KiB value, the rest empty; the file ends one byte inside the last value, so the
    // joined read reads short while its values are read alone.
    let dir = tempfile::tempdir().unwrap();
    let directory = host();
    let mut h = directory.create(dir.path(), 11, 1).unwrap();
    let front = (0..7u16).map(|k| Operation::Put(key(k, 2), vec![k as u8; 16384 << k]));
    write(&mut h, front.collect());
    let mut ops = vec![];
    for i in 0..=64u16 {
        let n = if i == 0 { 983_040 } else { 1024 };
        ops.push(Operation::Put(
            key(100 + 32 * i, 1024),
            vec![100 + i as u8; n],
        ));
        if i < 64 {
            ops.push(Operation::Put(key(101 + 32 * i, 2), vec![44; 4096]));
            for j in 0..if i < 63 { 15 } else { 14 } {
                ops.push(Operation::Put(key(102 + 32 * i + j, 1024), vec![]));
            }
        }
    }
    write(&mut h, ops);
    write(
        &mut h,
        (0..64)
            .map(|i| Operation::Delete(key(101 + 32 * i, 2)))
            .collect(),
    );
    h.range(everything(), &mut |_, _| true).unwrap();
    let active = directory.active(dir.path()).unwrap();
    let (file, end) = std::fs::read_dir(active)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with('r'))
        .find_map(|e| {
            let data = std::fs::read(e.path()).unwrap();
            let at = data.windows(1024).rposition(|w| w == [164; 1024])?;
            let file = std::fs::OpenOptions::new().write(true).open(e.path());
            Some((file.unwrap(), at as u64 + 1023))
        })
        .unwrap();
    file.set_len(end).unwrap();
    let mut visits = 0;
    let (reply, alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |_, _| {
            visits += 1;
            true
        })
    });
    assert!(reply.is_err());
    assert_eq!(visits, 7 + 1023);
    assert_eq!(alloc.largest, 1_310_720, "the joined read");
    println!(
        "short read beside a full window of keys: peak {}",
        alloc.peak
    );
    assert!(alloc.peak <= WINDOW_PEAK, "{}", alloc.peak);
}

#[test]
fn a_full_window_of_long_keys_holds_its_keys_and_its_read() {
    // 1,008 rows, then 64 values each behind a dead 4 KiB value and 960 end to end; keys and
    // values of 1 KiB. A long range's seventh window holds 1 MiB of keys and reads 1,310,720.
    const FIRST: u16 = 1008;
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    let put = |k: u16| Operation::Put(key(2 * k, 1024), vec![k as u8; 1024]);
    let dead = |k: u16| Operation::Put(key(2 * k + 1, 2), vec![9; 4096]);
    let spaced = FIRST..FIRST + 64;
    write(&mut h, (0..FIRST).map(put).collect());
    write(
        &mut h,
        spaced.clone().flat_map(|k| [put(k), dead(k)]).collect(),
    );
    write(&mut h, (FIRST + 64..FIRST + 1024).map(put).collect());
    write(
        &mut h,
        spaced
            .map(|k| Operation::Delete(key(2 * k + 1, 2)))
            .collect(),
    );
    let mut peaks = [0; 2];
    for peak in &mut peaks {
        let ((), alloc, _) = measure::measured(1, || {
            let mut k = 0u16;
            h.range(everything(), &mut |_, v| {
                assert_eq!(v, &[k as u8; 1024][..]);
                k += 1;
                true
            })
            .unwrap();
            assert_eq!(k, FIRST + 1024);
        });
        assert_eq!(alloc.largest, 1_310_720, "the joined read");
        *peak = alloc.peak;
    }
    println!("full window of long keys: peaks {peaks:?}");
    assert!(peaks[1] <= WINDOW_PEAK, "{peaks:?}");
}

#[test]
fn a_short_joined_read_is_freed_before_its_first_value_is_visited() {
    // Seven values, 16 KiB doubling, take a long range's windows to 1 MiB; then a value of
    // 983,040 B and 64 values of 1 KiB, each behind a dead 4 KiB value: one joined read of
    // 1,310,720 B. The file ends one byte inside the last value.
    let dir = tempfile::tempdir().unwrap();
    let directory = host();
    let mut h = directory.create(dir.path(), 11, 1).unwrap();
    let front = (0..7u16).map(|k| Operation::Put(key(k, 2), vec![k as u8; 16384 << k]));
    write(&mut h, front.collect());
    let mut ops = vec![];
    for i in 0..=64u16 {
        let n = if i == 0 { 983_040 } else { 1024 };
        ops.push(Operation::Put(key(100 + 2 * i, 2), vec![100 + i as u8; n]));
        if i < 64 {
            ops.push(Operation::Put(key(101 + 2 * i, 2), vec![44; 4096]));
        }
    }
    write(&mut h, ops);
    let deletes = (0..64).map(|i| Operation::Delete(key(101 + 2 * i, 2)));
    write(&mut h, deletes.collect());
    h.range(everything(), &mut |_, _| true).unwrap();
    let active = directory.active(dir.path()).unwrap();
    let (file, end) = std::fs::read_dir(active)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with('r'))
        .find_map(|e| {
            let data = std::fs::read(e.path()).unwrap();
            let at = data.windows(1024).rposition(|w| w == [164; 1024])?;
            let file = std::fs::OpenOptions::new().write(true).open(e.path());
            Some((file.unwrap(), at as u64 + 1023))
        })
        .unwrap();
    file.set_len(end).unwrap();
    let mut live = vec![];
    let (reply, alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |k, _| {
            if u16::from_be_bytes([k[0], k[1]]) >= 100 {
                live.push(measure::live());
            }
            true
        })
    });
    assert!(reply.is_err());
    assert_eq!(live.len(), 64);
    assert_eq!(alloc.largest, 1_310_720, "the joined read");
    println!(
        "short joined read: peak {} live at the first visit {}",
        alloc.peak, live[0]
    );
    // The joined read's 1,310,720 B is freed before its first value, 983,040 B, is read
    // alone: the two are never held at once.
    assert!(live[0] < 1_310_720, "{live:?}");
    assert!(alloc.peak < 1_310_720 + 983_040, "{}", alloc.peak);
}

#[test]
fn a_window_of_values_apart_however_short_stays_within_the_bound() {
    // The format admits a value apart of any length. After the ramp, 4,096 rows of 256 B
    // keys whose values lie apart: one of 1,044,481 B, then 4,095 of one byte, each followed
    // by a dead value, the first 64 of 4 KiB and the rest of one byte. A window holds at
    // most 1,024 values apart, so its pointers, plan and extents stay within their figure;
    // then the file ends inside the joined read, which is freed before the value it held is
    // read alone.
    const FIRST: usize = (1 << 20) - 4096 + 1;
    let dir = tempfile::tempdir().unwrap();
    let directory = host();
    let mut h = directory.create(dir.path(), 11, 1).unwrap();
    ramp(&mut h);
    exact_store_web::native::runs::write_apart_at(1);
    let (mut ops, mut deletes) = (vec![], vec![]);
    for i in 0..4096u16 {
        let mut value = vec![31; if i == 0 { FIRST } else { 1 }];
        if i == 0 {
            value[FIRST - 6..].copy_from_slice(&[21, 22, 23, 24, 25, 26]);
        }
        ops.push(Operation::Put(key(100 + 2 * i, 256), value));
        if i < 4095 {
            let dead = if i < 64 { 4096 } else { 1 };
            ops.push(Operation::Put(key(101 + 2 * i, 2), vec![44; dead]));
            deletes.push(Operation::Delete(key(101 + 2 * i, 2)));
        }
    }
    write(&mut h, ops);
    write(&mut h, deletes);
    exact_store_web::native::runs::write_apart_at(0);
    let mut peaks = [0; 2];
    for (pass, peak) in peaks.iter_mut().enumerate() {
        if pass == 1 {
            // Past the large value's last six bytes, the 64 gaps and 63 one-byte values.
            let pattern = [21, 22, 23, 24, 25, 26, 44, 44];
            cut(&directory, dir.path(), &pattern, 6 + 64 * 4096 + 63);
        }
        h.range(everything(), &mut |_, _| true).ok();
        let mut visits = 0;
        let (reply, alloc, _) = measure::measured(1, || {
            h.range(everything(), &mut |k, v| {
                if k.len() == 256 {
                    assert_eq!(v.len(), if visits == 0 { FIRST } else { 1 });
                    visits += 1;
                }
                true
            })
        });
        assert_eq!(reply.is_err(), pass == 1);
        assert_eq!(visits, if pass == 1 { 64 } else { 4096 });
        *peak = alloc.peak;
    }
    println!(
        "values apart of one byte: peaks whole {} short {}",
        peaks[0], peaks[1]
    );
    assert!(peaks.iter().all(|&peak| peak <= WINDOW_PEAK), "{peaks:?}");
}

#[test]
fn a_value_longer_than_the_window_is_held_without_the_slots_before_it() {
    // A window of 4,096 rows, one of them a value apart, then a value of 4,128,735 B: the
    // window that holds it alone holds no slots the full window grew.
    const LONG: usize = 4_128_735;
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    ramp(&mut h);
    let rows = (0..4096u16).map(|i| {
        let n = if i == 0 { 1024 } else { 0 };
        Operation::Put(key(100 + i, 256), vec![17; n])
    });
    write(&mut h, rows.collect());
    write(&mut h, vec![Operation::Put(vec![255], vec![235; LONG])]);
    h.range(everything(), &mut |_, _| true).unwrap();
    let mut live = 0;
    let ((), alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |k, v| {
            if k == [255] {
                assert_eq!(v, &[235; LONG][..]);
                live = measure::live();
            }
            true
        })
        .unwrap()
    });
    println!(
        "a value alone after a full window: live {live} peak {}",
        alloc.peak
    );
    // The value, its row and the query's own heap; the 4,096 slots would add 229,376.
    assert!(live <= LONG as isize + QUERY, "{live}");
    assert!(live <= 4 << 20, "{live}");
}

#[test]
fn a_gather_frees_each_value_of_a_short_run_before_it_is_read_alone() {
    // Two values end to end fill a gather's 1 MiB window, and the file ends one byte inside
    // the second: the run reads short, the first is read alone in place of its partial
    // bytes, and the second, read alone, is refused.
    let dir = tempfile::tempdir().unwrap();
    let directory = host();
    let mut h = directory.create(dir.path(), 11, 1).unwrap();
    let puts = [(1u8, 1_047_552), (2, 1024)];
    write(
        &mut h,
        puts.map(|(k, n)| Operation::Put(vec![k], vec![k + 60; n]))
            .into(),
    );
    cut(&directory, dir.path(), &[62; 1024], 1023);
    let keys: [&[u8]; 2] = [&[1], &[2]];
    assert!(h.get_many(&keys).is_err());
    let (reply, alloc, _) = measure::measured(1, || h.get_many(&keys));
    assert!(reply.is_err());
    println!("a gather's short run: peak {}", alloc.peak);
    // The window's answers, 1 MiB; the partial first value beside its replacement would
    // add 1,047,552.
    assert!(alloc.peak <= (1 << 20) + QUERY, "{}", alloc.peak);
}

#[test]
fn a_window_holds_at_most_1024_values_apart() {
    // After the ramp, 4,096 rows of 256 B keys, 1 MiB: three in four hold a value of one
    // byte apart, each followed by a dead value (the first 319 of 4 KiB, the rest of one
    // byte), and every fourth an inline value of 1,020 B, 1,044,480 B in all. Without its
    // cap of 1,024 values apart, one window would hold all of them and 3,072 values apart:
    // its keys, inline values and reads at their bounds, and 454,656 B of bookkeeping for
    // values apart where the bound has 151,552.
    let dir = tempfile::tempdir().unwrap();
    let mut h = host().create(dir.path(), 11, 1).unwrap();
    ramp(&mut h);
    let (mut apart, mut inline, mut deletes) = (vec![], vec![], vec![]);
    let mut dead = 0;
    for i in 0..4096u16 {
        if i % 4 == 3 {
            inline.push(Operation::Put(key(100 + 2 * i, 256), vec![7; 1020]));
            continue;
        }
        apart.push(Operation::Put(key(100 + 2 * i, 256), vec![8]));
        let n = if dead < 319 { 4096 } else { 1 };
        apart.push(Operation::Put(key(101 + 2 * i, 2), vec![9; n]));
        deletes.push(Operation::Delete(key(101 + 2 * i, 2)));
        dead += 1;
    }
    exact_store_web::native::runs::write_apart_at(1);
    write(&mut h, apart);
    exact_store_web::native::runs::write_apart_at(0);
    write(&mut h, inline);
    write(&mut h, deletes);
    h.range(everything(), &mut |_, _| true).unwrap();
    let mut rows = 0;
    let ((), alloc, _) = measure::measured(1, || {
        h.range(everything(), &mut |k, v| {
            if k.len() == 256 {
                assert_eq!(v.len(), if rows % 4 == 3 { 1020 } else { 1 });
                rows += 1;
            }
            true
        })
        .unwrap()
    });
    assert_eq!(rows, 4096);
    println!(
        "values apart of one byte among inline rows: peak {}",
        alloc.peak
    );
    assert!(alloc.peak <= WINDOW_PEAK, "{}", alloc.peak);
}
