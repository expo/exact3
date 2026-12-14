//! Records and the catalogue (LLP 1183.006 B3, B6): what the bake writes reads
//! back, and what it did not write is refused with its code and never panics
//! (§3 law 9), each refusal shown to fail under the seed that breaks it.

#[path = "common/hostile.rs"]
mod hostile;

use exact_game_asset::catalogue::{Catalogue, Cells, Entry, Place};
use exact_game_asset::record::{self, Rect, Sampling};
use hostile::{cases, read};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Counts this thread's allocations, so a lookup can be shown to make none.
struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        // SAFETY: the layout is the caller's, passed through unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[test]
fn a_grid_picture_reads_back_row_by_row() {
    let bytes = hostile::grid();
    let p = record::picture(&bytes).expect("written by the writer");
    assert_eq!((p.width, p.height, p.border, p.frames()), (32, 16, 1, 8));
    assert_eq!(p.sampling, Sampling::Linear);
    let cell = |x, y| Rect {
        name: 0,
        x,
        y,
        w: 6,
        h: 6,
        pivot: [3, 3],
    };
    assert_eq!(p.rect(0), Some(cell(1, 1)));
    assert_eq!(p.rect(5), Some(cell(9, 9)));
    assert_eq!(p.rect(8), None);
    let source: Vec<u8> = (0..32 * 16 * 4).map(|i| (i * 7 % 257) as u8).collect();
    let mut whole = vec![0; p.pixel_bytes()];
    p.pixels_into(&mut whole).expect("sized");
    assert_eq!(whole, source);
    let (mut above, mut row) = (vec![0; 128], vec![0; 128]);
    for y in 0..16 {
        let prior = (y > 0).then_some(&above[..]);
        p.row_into(y, prior, &mut row).expect("a row");
        assert_eq!(row, source[y as usize * 128..][..128]);
        std::mem::swap(&mut above, &mut row);
    }
    assert_eq!(
        p.row_into(16, Some(&above), &mut row),
        Err(exact_game_asset::Refused::Length)
    );
    assert_eq!(
        p.row_into(1, None, &mut row),
        Err(exact_game_asset::Refused::Length)
    );
}

/// A picture of three colours is a palette, row by row through the one row
/// function, and all at once.
#[test]
fn a_palette_picture_reads_back_row_by_row() {
    let bytes = hostile::paletted();
    assert_eq!(
        (bytes[7], bytes[28..32].to_vec(), bytes.len()),
        (1, vec![3, 0, 0, 0], 76)
    );
    let p = record::picture(&bytes).expect("written by the writer");
    let colours = [[200, 10, 10, 255], [0, 0, 0, 0], [10, 10, 200, 128]];
    let source: Vec<u8> = (0..32).flat_map(|i| colours[i * 5 / 7 % 3]).collect();
    let mut whole = vec![0; p.pixel_bytes()];
    p.pixels_into(&mut whole).expect("sized");
    assert_eq!(whole, source);
    let (mut above, mut row) = (vec![0; 32], vec![0; 32]);
    for y in 0..4 {
        let prior = (y > 0).then_some(&above[..]);
        p.row_into(y, prior, &mut row).expect("a row");
        assert_eq!(row, source[y as usize * 32..][..32]);
        std::mem::swap(&mut above, &mut row);
    }
    assert_eq!(
        p.row_into(1, None, &mut row),
        Err(exact_game_asset::Refused::Length)
    );
}

#[test]
fn named_rectangles_and_a_sound_read_back() {
    let bytes = hostile::named();
    let p = record::picture(&bytes).expect("named");
    assert_eq!(p.frames(), 2);
    assert_eq!(p.named(2).map(|r| (r.x, r.pivot)), Some((8, [4, 15])));
    assert_eq!(p.named(3), None);
    let bytes = hostile::stereo();
    let s = record::sound(&bytes).expect("a sound");
    assert_eq!((s.rate, s.channels, s.len(), s.frames()), (48_000, 2, 6, 3));
    let mut out = [0; 6];
    s.samples_into(&mut out).expect("sized");
    assert_eq!(out, [1, -1, 300, -300, i16::MIN, i16::MAX]);
}

#[test]
fn packed_sound_reads_separate_channel_histories_and_byte_planes() {
    // Each lane crosses the sign boundary. The two final frames also depend
    // on the oldest sample in the three-sample history.
    let mut bytes = b"EXAR\x02\x02\x02\x01\x80\xbb\0\0\x0a\0\0\0".to_vec();
    bytes.extend([2, 1, 82, 81, 254, 255, 251, 2, 182, 185]);
    bytes.extend([0, 0, 2, 2, 248, 248, 248, 249, 253, 253]);
    let mut out = [0; 10];
    let before = ALLOCATIONS.with(Cell::get);
    let s = record::sound(&bytes).expect("packed stereo");
    s.samples_into(&mut out).expect("sized");
    assert_eq!(ALLOCATIONS.with(Cell::get), before);
    assert_eq!((s.rate, s.channels, s.frames()), (48_000, 2, 5));
    assert_eq!(out, [1, -1, 300, -300, i16::MIN, i16::MAX, -1, 1, 4, -3]);
    assert_eq!(record::write_packed_sound(s.rate, 2, &out), bytes);
}

#[test]
fn packed_pcm_preserves_every_sample_and_the_mixer_bank() {
    use exact_game_audio::{Audio, Samples, Source};

    let values: Vec<_> = (i16::MIN..=i16::MAX).map(i16::reverse_bits).collect();
    for (channels, rate) in [(1, 12_000), (2, 48_000)] {
        let bank = |pcm: &[i16]| {
            let samples = match channels {
                1 => Samples::mono(rate, pcm),
                _ => Samples::stereo(rate, pcm),
            };
            Audio::new().sound("cue", Source::Samples(samples)).encode()
        };
        for frames in [1, 2, 3, values.len() / channels as usize] {
            let pcm = &values[..frames * channels as usize];
            let bytes = record::write_packed_sound(rate, channels, pcm);
            let sound = record::sound(&bytes).unwrap();
            assert_eq!((sound.rate, sound.frames()), (rate, frames as u32));
            let mut out = vec![0; sound.len()];
            sound.samples_into(&mut out).unwrap();
            assert_eq!(out, pcm);
            let replay = Audio::decode(&bank(&out)).unwrap();
            assert_eq!(replay.encode(), bank(pcm));
        }
    }
}

#[test]
fn malformed_packed_sounds_and_wrong_output_sizes_are_refused_before_writing() {
    use exact_game_asset::Refused;

    let bytes = record::write_packed_sound(12_000, 2, &[0, -1, 2, 3]);
    for (at, value, why) in [
        (6, 0, Refused::Field),
        (6, 3, Refused::Field),
        (7, 2, Refused::Field),
        (12, 0, Refused::Empty),
        (12, 3, Refused::Samples),
        (12, 2, Refused::Length),
        (12, 6, Refused::Length),
    ] {
        let mut bad = bytes.clone();
        bad[at] = value;
        assert_eq!(record::sound(&bad).err(), Some(why));
    }
    let mut bad = bytes.clone();
    bad[8..12].fill(0);
    assert_eq!(record::sound(&bad).err(), Some(Refused::Empty));
    let mut bad = bytes.clone();
    // A 32-bit byte count would wrap to the size of this four-sample body.
    bad[15] = 0x80;
    assert_eq!(record::sound(&bad).err(), Some(Refused::Length));
    let sound = record::sound(&bytes).unwrap();
    for n in [3, 5] {
        let mut out = [42; 5];
        assert_eq!(sound.samples_into(&mut out[..n]), Err(Refused::Length));
        assert_eq!(out, [42; 5]);
    }
}

#[test]
fn a_bundle_preserves_a_packed_sound_and_refuses_every_short_prefix() {
    use exact_game_asset::{catalogue, model_picture::Encoding, AssetBundle, AssetFamily, Refused};
    use exact_game_core::data::Hasher;

    let pcm = [1, -1, 300, -300, i16::MIN, i16::MAX];
    let record = record::write_packed_sound(48_000, 2, &pcm);
    let mut hasher = Hasher::new();
    hasher.bytes(&record);
    let entry = Entry {
        digest: hasher.finish(),
        bytes: record.len() as u32,
        ..hostile::entries().0[2]
    };
    let bundle = AssetBundle {
        families: vec![AssetFamily {
            encoding: Encoding::Rgba8,
            catalogue: catalogue::write(0, [0, 0], &[entry], &[]),
        }],
        records: vec![(entry.digest, record)],
    };
    let mut bytes = bundle.encode().unwrap();
    assert_eq!(AssetBundle::decode(&bytes).unwrap(), bundle);
    for n in 0..bytes.len() {
        assert_eq!(AssetBundle::decode(&bytes[..n]), Err(Refused::Short), "{n}");
    }
    bytes.push(0);
    assert_eq!(AssetBundle::decode(&bytes), Err(Refused::Length));
}

#[test]
fn every_hostile_record_is_refused_with_its_code() {
    for case in cases() {
        let got = std::panic::catch_unwind(|| read(case.what, &case.bytes));
        assert_eq!(got.ok(), Some(Err(case.refused)), "{}", case.name);
    }
}

/// The digest of every case's verdict, which `--example asset_refusals_wasm`
/// gives as wasm (run under Bun, LANE-REPORT): the reader a page links refuses
/// alike.
#[test]
fn the_verdicts_are_pinned() {
    assert_eq!(hostile::verdicts(), 0x76b7_b943_5bb4_430a);
}

/// An index past the palette in the last row refuses the record when it is
/// opened, so a drawer that uploads rows as it decodes them never meets a
/// refusal after a row is written.
#[test]
fn an_index_past_the_palette_is_refused_when_the_record_is_opened() {
    let case = cases().into_iter().find(|c| c.name == "palette index");
    let whole = hostile::paletted();
    assert_eq!(whole[44 + 31], 1, "the last row's last index");
    let last = [&whole[..44 + 31], &[3]].concat();
    for bytes in [case.expect("the case").bytes, last] {
        let opened = record::picture(&bytes).map(drop);
        assert_eq!(opened, Err(exact_game_asset::Refused::Index));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_each_broken_check_is_refused() {
    use exact_game_asset::record::{picture_seeded, sound_seeded};
    use hostile::What;
    let mut seeded = 0;
    for case in cases() {
        let Some(seed) = case.seed else { continue };
        let got = std::panic::catch_unwind(|| match case.what {
            What::Picture => picture_seeded(&case.bytes, seed).and_then(hostile::rows),
            What::Sound => sound_seeded(&case.bytes, seed).map(drop),
            What::Catalogue => Catalogue::read_seeded(&case.bytes, seed).map(drop),
        });
        let refused_alike = matches!(got, Ok(Err(e)) if e == case.refused);
        assert!(!refused_alike, "{} still refused under {seed:?}", case.name);
        seeded += 1;
    }
    assert_eq!(seeded, 16);
}

#[test]
fn the_catalogue_finds_each_row_by_binary_search_and_allocates_nothing() {
    let bytes = hostile::catalogue();
    let c = Catalogue::read(&bytes).expect("written by the writer");
    assert_eq!((c.len(), c.layer, c.pools), (3, 64, [1, 1]));
    let before = ALLOCATIONS.with(Cell::get);
    let grid = c.find(10).expect("the grid");
    let named = c.find(20).expect("the named");
    let sound = c.find(30).expect("the sound");
    let found = [c.find(0), c.find(15), c.find(u64::MAX)];
    let rects = [c.rect(&grid, 7), c.named(&named, 6), c.rect(&named, 2)];
    let after = ALLOCATIONS.with(Cell::get);
    assert_eq!(after, before, "a lookup allocated");
    assert_eq!(found, [None; 3]);
    assert_eq!(
        (grid.place, grid.cells),
        (Place::Linear, Cells::Grid([4, 2]))
    );
    assert_eq!(rects[0].map(|r| [r.x, r.y, r.w, r.h]), Some([25, 9, 6, 6]));
    assert_eq!(rects[1].map(|r| [r.x, r.y]), Some([8, 16]));
    assert_eq!(rects[2], None);
    assert_eq!(
        (sound.size, sound.cells),
        ([6, 2], Cells::Sound { rate: 48_000 })
    );
}

/// The named picture's entry from one catalogue, as it is and with its first
/// rectangle moved to the end of the index range, looked up in a catalogue of a
/// sound alone, which has no rectangle table, and in its own.
fn foreign(read: impl Fn(&[u8]) -> Catalogue<'_>) -> Vec<Option<Rect>> {
    let home = hostile::catalogue();
    let named = read(&home).find(20).expect("the named");
    let far = Entry {
        cells: Cells::Rects {
            first: u32::MAX,
            count: 2,
        },
        ..named
    };
    let (entries, _) = hostile::entries();
    let alone = exact_game_asset::catalogue::write(64, [0, 0], &entries[2..], &[]);
    let (alone, home) = (read(&alone), read(&home));
    let mut out = Vec::new();
    for c in [alone, home] {
        for e in [named, far]
            .iter()
            .filter(|e| c.len() == 1 || e.cells != named.cells)
        {
            out.extend([c.rect(e, 0), c.rect(e, 1), c.named(e, 5)]);
        }
    }
    out
}

#[test]
fn an_entry_from_another_catalogue_finds_no_rectangle_and_never_panics() {
    let got = std::panic::catch_unwind(|| foreign(|b| Catalogue::read(b).expect("read")));
    assert_eq!(got.ok(), Some(vec![None; 9]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_rectangle_index_taken_unchecked_is_refused() {
    use exact_game_asset::record::ReadSeed;
    let got = std::panic::catch_unwind(|| {
        foreign(|b| Catalogue::read_seeded(b, ReadSeed::RectsUnchecked).expect("read"))
    });
    assert_ne!(got.ok(), Some(vec![None; 9]));
}

/// A catalogue of `n` sounds, handles `10, 20, ...`.
#[cfg(debug_assertions)]
fn sounds(n: u64) -> Vec<u8> {
    let (entries, _) = hostile::entries();
    let rows: Vec<Entry> = (1..=n)
        .map(|i| Entry {
            handle: i * 10,
            ..entries[2]
        })
        .collect();
    exact_game_asset::catalogue::write(64, [0, 0], &rows, &[])
}

/// The most handles one lookup compares, over every row's handle and one
/// absent beside each.
#[cfg(debug_assertions)]
fn most_compared(c: &Catalogue, n: u64) -> u64 {
    let mut most = 0;
    for h in (1..=n).flat_map(|i| [i * 10, i * 10 + 5]) {
        let mut compared = 0;
        let found = c.find_counted(h, &mut compared);
        assert_eq!(found.map(|e| e.handle), (h % 10 == 0).then_some(h));
        most = most.max(compared);
    }
    most
}

/// The bound, stated before the run: a lookup compares at most
/// `floor(log2 n) + 1` handles, 7 at 100 rows and 10 at 800.
#[cfg(debug_assertions)]
#[test]
fn a_lookup_compares_logarithmically_many_handles() {
    for n in [100, 800] {
        let bytes = sounds(n);
        let c = Catalogue::read(&bytes).expect("read");
        let bound = u64::from(n.ilog2()) + 1;
        assert!(most_compared(&c, n) <= bound, "at {n}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_linear_scan_is_refused() {
    use exact_game_asset::record::ReadSeed;
    let bytes = sounds(800);
    let c = Catalogue::read_seeded(&bytes, ReadSeed::LinearScan).expect("read");
    assert!(most_compared(&c, 800) > 10);
}
