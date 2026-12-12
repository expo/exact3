//! The PNG decoder: every colour type and depth it accepts, under every filter
//! and every kind of deflate block, decodes to the pixels the file was made
//! from; files a zlib other than this crate's compressed decode alike; and a
//! hostile file is refused with a sentence, never a panic or an allocation past
//! what its data holds.

mod common;

use common::encode::{chunk, png, zlib, Deflate, Png};
use exact_game_asset_bake::png::{decode, Image};
use exact_game_asset_bake::Seeds;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Tracks this thread's bytes held and the most it held.
struct Peak;

thread_local! {
    static HELD: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

unsafe impl GlobalAlloc for Peak {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HELD.with(|h| {
            let (now, peak) = h.get();
            h.set((now + layout.size(), peak.max(now + layout.size())));
        });
        // SAFETY: the layout is the caller's, passed through unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HELD.with(|h| h.set((h.get().0.saturating_sub(layout.size()), h.get().1)));
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static PEAK: Peak = Peak;

const W: u32 = 13;
const H: u32 = 11;

/// A sample of channel `c` at `(x, y)`, below `2^depth`.
fn sample(x: u32, y: u32, c: u32, depth: u8) -> u16 {
    let v = x.wrapping_mul(7919) ^ y.wrapping_mul(104_729) ^ c.wrapping_mul(1_000_003);
    (v % (1u32 << depth)) as u16
}

fn to8(v: u16, depth: u8) -> u8 {
    let max = (1u32 << depth) - 1;
    ((u32::from(v) * 255 + max / 2) / max) as u8
}

/// A file of `colour` at `depth`, and the pixels it was made from.
fn made(colour: u8, depth: u8, deflate: Deflate, transparent: bool) -> (Vec<u8>, Vec<u8>) {
    let n = common::encode::channels(colour);
    let palette: Vec<[u8; 3]> = (0..(1u32 << depth.min(8)) as usize)
        .map(|i| [i as u8, (i * 3) as u8, 255 - i as u8])
        .collect();
    let palette = if colour == 3 { palette } else { Vec::new() };
    let mut samples = Vec::new();
    for y in 0..H {
        for x in 0..W {
            (0..n as u32).for_each(|c| samples.push(sample(x, y, c, depth)));
        }
    }
    let key: Vec<u16> = samples[..n].to_vec();
    let trns: Option<Vec<u8>> = match (transparent, colour) {
        (false, _) | (_, 4 | 6) => None,
        (true, 3) => Some(
            (0..palette.len())
                .map(|i| (i * 37 % 256) as u8)
                .take(palette.len() - 1)
                .collect(),
        ),
        (true, _) => Some(key.iter().flat_map(|k| k.to_be_bytes()).collect()),
    };
    let mut rgba = Vec::new();
    for px in samples.chunks(n) {
        let keyed = trns.is_some() && colour != 3 && px == &key[..];
        let opaque = if keyed { 0 } else { 255 };
        let g = to8(px[0], depth);
        rgba.extend(match colour {
            0 => [g, g, g, opaque],
            4 => [g, g, g, to8(px[1], depth)],
            2 => [g, to8(px[1], depth), to8(px[2], depth), opaque],
            6 => [g, to8(px[1], depth), to8(px[2], depth), to8(px[3], depth)],
            _ => {
                let i = px[0] as usize;
                let alpha = trns.as_ref().and_then(|t| t.get(i).copied()).unwrap_or(255);
                [palette[i][0], palette[i][1], palette[i][2], alpha]
            }
        });
    }
    let file = png(&Png {
        width: W,
        height: H,
        colour,
        depth,
        samples: &samples,
        palette: &palette,
        trns: trns.as_deref(),
        deflate,
    });
    (file, rgba)
}

const ACCEPTED: [(u8, &[u8]); 5] = [
    (0, &[1, 2, 4, 8, 16]),
    (2, &[8, 16]),
    (3, &[1, 2, 4, 8]),
    (4, &[8, 16]),
    (6, &[8, 16]),
];

#[test]
fn every_colour_type_and_depth_decodes_to_the_pixels_it_was_made_from() {
    let mut files = 0;
    for (colour, depths) in ACCEPTED {
        for depth in depths {
            for deflate in [Deflate::Stored, Deflate::Fixed, Deflate::Dynamic] {
                for transparent in [false, true] {
                    let (file, rgba) = made(colour, *depth, deflate, transparent);
                    let got = decode(&file, Seeds::default());
                    let want = Image {
                        width: W,
                        height: H,
                        rgba,
                    };
                    assert_eq!(
                        got,
                        Ok(want),
                        "colour {colour}, depth {depth}, {deflate:?}, {transparent}"
                    );
                    files += 1;
                }
            }
        }
    }
    assert_eq!(files, 15 * 3 * 2);
}

/// Files whose streams another zlib wrote, at its strongest setting (dynamic
/// blocks, long matches): made by `tests/files/make.py`, from the same samples.
#[test]
fn files_another_zlib_compressed_decode_alike() {
    for (name, colour, depth) in [
        ("rgba8", 6, 8),
        ("grey16", 0, 16),
        ("palette4", 3, 4),
        ("greyalpha8", 4, 8),
    ] {
        let file = std::fs::read(format!(
            "{}/tests/files/{name}.png",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("the fixture");
        let (_, rgba) = made(colour, depth, Deflate::Stored, false);
        assert_eq!(
            decode(&file, Seeds::default()).map(|i| i.rgba),
            Ok(rgba),
            "{name}"
        );
    }
}

/// `file` with the chunk at `at` (its length's offset) given new data, its
/// length and checksum rewritten.
fn rechunk(file: &[u8], at: usize, data: &[u8]) -> Vec<u8> {
    let len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let kind: [u8; 4] = file[at + 4..at + 8].try_into().unwrap();
    [&file[..at], &chunk(&kind, data)[..], &file[at + 12 + len..]].concat()
}

/// Where each chunk of `kind` starts.
fn chunks(file: &[u8], kind: &[u8; 4]) -> Vec<usize> {
    let (mut at, mut out) = (8, Vec::new());
    while at + 8 <= file.len() {
        if &file[at + 4..at + 8] == kind {
            out.push(at);
        }
        at += 12 + u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    }
    out
}

/// A file whose one `IDAT` holds `stream`.
fn with_stream(header: [u32; 2], colour: u8, stream: &[u8]) -> Vec<u8> {
    let mut ihdr = header[0].to_be_bytes().to_vec();
    ihdr.extend(header[1].to_be_bytes());
    ihdr.extend([8, colour, 0, 0, 0]);
    let sig = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    [
        &sig[..],
        &chunk(b"IHDR", &ihdr),
        &chunk(b"IDAT", stream),
        &chunk(b"IEND", &[]),
    ]
    .concat()
}

fn hostile() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let (good, _) = made(6, 8, Deflate::Dynamic, false);
    let text = chunks(&good, b"tEXt")[0];
    let mut bad_crc = good.clone();
    bad_crc[text + 10] ^= 1;
    let rows = vec![0u8; (W as usize * 4 + 1) * H as usize];
    let stream = zlib(&rows, Deflate::Fixed);
    let mut bad_adler = stream.clone();
    *bad_adler.last_mut().unwrap() ^= 1;
    let mut lies = good.clone();
    let idat = chunks(&lies, b"IDAT")[0];
    lies[idat..idat + 4].copy_from_slice(&0x7000_0000u32.to_be_bytes());
    let interlaced = {
        let mut ihdr = good[16..29].to_vec();
        ihdr[12] = 1;
        rechunk(&good, 8, &ihdr)
    };
    let filtered = zlib(&[[7u8].as_slice(), &[0; 52]].concat(), Deflate::Stored);
    vec![
        ("a bad checksum", bad_crc, "checksum is not its data's"),
        (
            "a bad stream checksum",
            with_stream([W, H], 6, &bad_adler),
            "checksum is not its data's",
        ),
        (
            "a truncated stream",
            with_stream([W, H], 6, &stream[..stream.len() / 2]),
            "ends before its pixels do",
        ),
        (
            "a truncated file",
            good[..good.len() / 2].to_vec(),
            "runs past the end",
        ),
        ("a length that lies", lies, "runs past the end"),
        (
            "a zero width",
            with_stream([0, H], 6, &zlib(&vec![0; H as usize], Deflate::Stored)),
            "zero width or height",
        ),
        (
            "a size whose product overflows",
            with_stream([u32::MAX, u32::MAX], 6, &stream),
            "more than the 16,384-pixel square",
        ),
        (
            "a stream longer than its pixels",
            with_stream([W, H - 1], 6, &stream),
            "holds more than its pixels",
        ),
        ("an interlaced file", interlaced, "interlacing off"),
        (
            "a filter PNG does not define",
            with_stream([13, 1], 6, &filtered),
            "filter type 7",
        ),
        ("no signature", b"GIF89a".to_vec(), "not a PNG file"),
        (
            "no end",
            good[..good.len() - 12].to_vec(),
            "ends before its last chunk",
        ),
    ]
}

#[test]
fn every_hostile_file_is_refused_with_a_sentence() {
    for (name, file, sentence) in hostile() {
        let got = std::panic::catch_unwind(|| decode(&file, Seeds::default()));
        match got {
            Ok(Err(why)) => assert!(why.contains(sentence), "{name}: {why}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

/// A file that claims the largest picture it may and holds a few bytes holds
/// no more than they inflate to.
#[test]
fn a_large_claim_holds_only_what_its_data_inflates_to() {
    let stream = zlib(&[0u8; 64], Deflate::Fixed);
    let file = with_stream([16_384, 16_384], 6, &stream);
    HELD.with(|h| h.set((h.get().0, h.get().0)));
    let got = decode(&file, Seeds::default());
    let peak = HELD.with(|h| h.get().1 - h.get().0);
    assert!(got.is_err_and(|e| e.contains("ends before its pixels do")));
    assert!(peak < 1 << 16, "held {peak} bytes");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_checksums_and_dimensions_are_refused() {
    use exact_game_asset_bake::Seed;
    let cases = hostile();
    for (name, seed) in [
        ("a bad checksum", Seed::ChecksumsUnchecked),
        ("a bad stream checksum", Seed::ChecksumsUnchecked),
        ("a zero width", Seed::ZeroDimension),
    ] {
        let (_, file, _) = cases.iter().find(|c| c.0 == name).expect("a case");
        assert!(
            decode(file, Seeds::seeded(seed)).is_ok(),
            "{name} still refused under {seed:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_sixteen_bits_cut_to_their_high_byte_are_refused() {
    use exact_game_asset_bake::Seed;
    let (file, rgba) = made(6, 16, Deflate::Dynamic, false);
    let got = decode(&file, Seeds::seeded(Seed::SixteenTruncated)).map(|i| i.rgba);
    assert_ne!(got, Ok(rgba));
}

#[test]
fn a_small_texture_needs_at_most_two_complete_chains() {
    let file = common::encode::rgba_png(2, 1, &[0, 0, 0, 0, 255, 255, 255, 255]);
    let start = HELD.with(|h| h.get().0);
    HELD.with(|h| h.set((start, start)));
    let record = exact_game_asset_bake::model_picture::bake(&file, true, Seeds::default()).unwrap();
    let peak = HELD.with(|h| h.get().1 - start);
    assert!(peak <= 2 * record.len(), "held {peak} bytes");
}
