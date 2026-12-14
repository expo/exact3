//! Transport measurements for baked pictures and sounds (LLP 1183.006 B3, B5).
//! These run `brotli` and, for PNG compression at zlib level 9, `python3`.
//!
//! `cargo test --release -p exact-game-asset-bake --test transport -- --ignored --nocapture`

mod common;

use common::encode::{adaptive_scanlines, png_of_stream, zlib, Deflate};
use exact_game_asset_bake::png::decode;
use exact_game_asset_bake::{bake, Inputs, Memo, Seeds};
use std::io::Write;
use std::process::{Command, Stdio};

/// A small generator, so the sheets are the same on every run.
struct Mix(u64);

impl Mix {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }
}

/// Eight soft painted frames of 128 pixels: a shaded blob whose edge fades,
/// over a clear ground, with a brush's grain.
fn painted() -> (u32, u32, Vec<u8>) {
    let (w, h) = (512u32, 256u32);
    let mut mix = Mix(7);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for frame in 0..8u32 {
        let (ox, oy) = (frame % 4 * 128, frame / 4 * 128);
        let (cx, cy) = (
            64 + (frame * 5 % 17) as i32 - 8,
            64 + (frame * 3 % 11) as i32 - 5,
        );
        for y in 0..128i32 {
            for x in 0..128i32 {
                let d2 = (x - cx).pow(2) + (y - cy).pow(2);
                let r2 = 50i32.pow(2) + frame as i32 * 40;
                if d2 > r2 + 400 {
                    continue;
                }
                let grain = (mix.next() % 7) as i32 - 3;
                let shade = 255 - (d2 * 140 / r2.max(1)).min(200) + grain;
                let alpha = if d2 <= r2 {
                    255
                } else {
                    255 - (d2 - r2) * 255 / 400
                };
                let at = (((oy + y as u32) * w + ox + x as u32) * 4) as usize;
                let [r, g, b] = [
                    shade * 9 / 10,
                    shade * (60 + x) / 190,
                    shade * (40 + y) / 200 + frame as i32 * 4,
                ];
                rgba[at..at + 4].copy_from_slice(&[r, g, b, alpha].map(|v| v.clamp(0, 255) as u8));
            }
        }
    }
    (w, h, rgba)
}

/// 128 sprites of 16 pixels in twelve colours with hard edges, over a clear
/// ground.
fn pixel_art() -> (u32, u32, Vec<u8>) {
    let (w, h) = (256u32, 128u32);
    let palette: Vec<[u8; 4]> = (0..12u8)
        .map(|i| [i * 21, 255 - i * 19, (u32::from(i) * 67 % 255) as u8, 255])
        .collect();
    let mut mix = Mix(11);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for cell in 0..128u32 {
        let (ox, oy) = (cell % 16 * 16, cell / 16 * 16);
        for y in 2..14u32 {
            let half = 2 + (mix.next() % 5);
            for x in 8 - half..8 + half {
                let colour = palette[((y / 3 + x / 4 + cell) % 12) as usize];
                let at = (((oy + y) * w + ox + x) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(&colour);
            }
        }
    }
    (w, h, rgba)
}

/// The bytes `bytes` compress to under `brotli -q 11`, or none.
fn brotli(bytes: &[u8]) -> Option<usize> {
    let mut child = Command::new("brotli")
        .args(["-q", "11", "-c"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(bytes).ok()?;
    let result = child.wait_with_output().ok()?;
    result.status.success().then_some(result.stdout.len())
}

/// Compare a chord and low-level noise. Time only the one-time decode into
/// an existing buffer. The timings are observations and have no pass threshold.
#[test]
#[ignore = "requires the brotli command"]
fn packed_pcm_under_brotli() {
    use exact_game_asset::record;
    use exact_game_core::math::sin;
    use std::{hint::black_box, time::Instant};

    let chord: Vec<_> = (0..48_000)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / 48_000.0;
            ((sin(220.0 * t) + sin(277.0 * t) + sin(330.0 * t)) * 8000.0) as i16
        })
        .collect();
    let mut mix = Mix(17);
    let hiss = (0..48_000).map(|_| (mix.next() as i16) >> 5).collect();
    for (name, pcm) in [("chord", chord), ("hiss", hiss)] {
        let measure = |bytes: Vec<u8>| {
            let size = brotli(&bytes).expect("run brotli -q 11");
            let sound = record::sound(&bytes).unwrap();
            let mut out = vec![0; sound.len()];
            let start = Instant::now();
            for _ in 0..100 {
                sound.samples_into(black_box(&mut out)).unwrap();
            }
            let elapsed = start.elapsed() / 100;
            assert_eq!(out, pcm);
            (size, elapsed)
        };
        let raw = measure(record::write_sound(48_000, 1, &pcm));
        let packed = measure(record::write_packed_sound(48_000, 1, &pcm));
        println!("{name} (Brotli bytes, decode time) raw {raw:?}, packed {packed:?}");
        if name == "chord" {
            assert!(packed.0 < raw.0);
        }
    }
}

/// `bytes` under Python's zlib at level 9, or none.
fn zlib9(bytes: &[u8]) -> Option<Vec<u8>> {
    let script =
        "import sys, zlib; sys.stdout.buffer.write(zlib.compress(sys.stdin.buffer.read(), 9))";
    let mut child = Command::new("python3")
        .args(["-I", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(bytes).ok()?;
    Some(child.wait_with_output().ok()?.stdout)
}

#[test]
#[ignore]
fn records_under_brotli_against_their_png_files() {
    for (name, (w, h, rgba), settings) in [
        ("painted", painted(), "grid 4 2\nfilter linear\n"),
        ("pixel art", pixel_art(), "grid 16 8\nfilter nearest\n"),
    ] {
        let scanlines = adaptive_scanlines(w, &rgba);
        let ours = png_of_stream(w, h, &zlib(&scanlines, Deflate::Dynamic));
        let theirs = zlib9(&scanlines).map(|s| png_of_stream(w, h, &s));
        let png = theirs.clone().unwrap_or(ours.clone());
        assert_eq!(decode(&png, Seeds::default()).expect("decodes").rgba, rgba);
        let files = vec![
            ("sheet.png".to_string(), png.clone()),
            ("sheet.png.import".to_string(), settings.as_bytes().to_vec()),
        ];
        let declared = vec![common::game::declared("sheet.png", 1, &[], 1)];
        let inputs = Inputs {
            root: "assets".into(),
            files,
            declared,
            named: Vec::new(),
            hz: 60,
        };
        let baked = bake(&inputs, &Memo::default(), Seeds::default()).expect("baked");
        let record = &baked.records[0].1;
        let (r, p) = (brotli(record), brotli(&png));
        // What the record's pixels would be under PNG's five filters instead.
        let laid = exact_game_asset::record::picture(record).expect("a record");
        let mut px = vec![0; laid.pixel_bytes()];
        laid.pixels_into(&mut px).expect("sized");
        let five = brotli(&adaptive_scanlines(laid.width, &px));
        let plain = brotli(&px);
        let of = |n: Option<usize>, d: Option<usize>| match (n, d) {
            (Some(n), Some(d)) => n as f64 / d as f64,
            _ => f64::NAN,
        };
        println!(
            "{name}: {w}x{h}; png {} bytes (zlib 9: {}), png under brotli {p:?}; record coding {}, {} bytes, under brotli {r:?}; record/png {:.3}, record/(png under brotli) {:.3}; its pixels by the five filters under brotli {five:?}, /png {:.3}; its pixels uncoded under brotli {plain:?}, /png {:.3}",
            ours.len(),
            theirs.as_ref().map_or(0, |t| t.len()),
            record[7],
            record.len(),
            of(r, Some(png.len())),
            of(r, p),
            of(five, Some(png.len())),
            of(plain, Some(png.len())),
        );
        if let Some(indexed) = indexed_png(w, h, &rgba) {
            let i = brotli(&indexed);
            println!(
                "{name}: as an indexed PNG (zlib 9, no row filter) {} bytes, under brotli {i:?}; record/indexed png {:.3}",
                indexed.len(),
                of(r, Some(indexed.len())),
            );
        }
    }
}

/// `rgba` as an indexed PNG (colour type 3, eight bits, every row unfiltered),
/// compressed by zlib at level 9: what a painting program writes for a picture
/// of at most 256 colours. None for more, or without `python3`.
fn indexed_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let palette = exact_game_asset::record::palette(rgba)?;
    let mut sorted: Vec<([u8; 4], u8)> = palette.iter().copied().zip(0..=255).collect();
    sorted.sort_unstable();
    let mut rows = Vec::new();
    for row in rgba.chunks_exact(w as usize * 4) {
        rows.push(0);
        for p in row.chunks_exact(4) {
            rows.push(sorted[sorted.binary_search_by(|s| s.0[..].cmp(p)).ok()?].1);
        }
    }
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 3, 0, 0, 0]);
    let plte: Vec<u8> = palette.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
    let trns: Vec<u8> = palette.iter().map(|c| c[3]).collect();
    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    for (kind, data) in [
        (b"IHDR", ihdr),
        (b"PLTE", plte),
        (b"tRNS", trns),
        (b"IDAT", zlib9(&rows)?),
        (b"IEND", Vec::new()),
    ] {
        out.extend(common::encode::chunk(kind, &data));
    }
    Some(out)
}
