//! This host's frames against the images exact2's CPU painter drew of the same pages
//! (`painted/tests/pixels/images.toml` says how each was drawn). The images come from
//! outside this host and outside the scene: a frame that repeats a mistake of either
//! still differs from them.
//!
//! exact2 antialiases an edge and this host does not, so the comparison is of what both
//! must agree on. Where exact2 drew a flat colour, one that fills a region of its image,
//! this host draws that colour. Where exact2 blended an edge, this host draws one of the
//! flat colours beside it.
use exact_linux::{Frame, Host};
use std::collections::HashMap;
use std::path::PathBuf;

const PAGES: [&str; 6] = [
    "border",
    "overlap",
    "clip",
    "round-clip",
    "hidden",
    "dashed",
];

/// Pages this host cannot draw as exact2 drew them, and what it lacks. A listed page
/// must differ; one that matches while listed fails until its entry is removed.
const AWAITED: [(&str, &str); 2] = [
    (
        "hidden",
        "`overflow=\"hidden\"` on a box that does not scroll publishes no clip",
    ),
    (
        "dashed",
        "a dashed border is drawn solid: the host does not break a side into dashes",
    ),
];

/// A colour that fills this many pixels of exact2's image is flat; a blend along an
/// edge repeats far less.
const FLAT: usize = 16;
/// Two blends of the same colours may round one step apart in each of two stages.
const ROUNDING: i32 = 2;

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../painted/tests/pixels")
}

/// exact2's image of `page` at one device pixel a point, as `0xFFRRGGBB` pixels.
fn image(page: &str) -> (u32, u32, Vec<u32>) {
    let file = std::fs::File::open(directory().join(format!("{page}-1x.png"))).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    let pixel =
        |p: &[u8]| 0xff00_0000 | u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]);
    let pixels = bytes[..info.buffer_size()].chunks(4).map(pixel).collect();
    (info.width, info.height, pixels)
}

fn source(page: &str) -> String {
    std::fs::read_to_string(directory().join(format!("{page}.contract"))).unwrap()
}

fn painted(source: &str, size: (u32, u32)) -> Frame {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    let mut host: Host = Host::boot(plan, "/", (), (), size).unwrap();
    host.frame().unwrap().clone()
}

fn close(a: u32, b: u32) -> bool {
    (0..3).all(|c| ((a >> (8 * c) & 0xff) as i32 - (b >> (8 * c) & 0xff) as i32).abs() <= ROUNDING)
}

/// Where a frame painted from `source` disagrees with exact2's image of `page`.
fn disagreements(source: &str, page: &str) -> Vec<(u32, u32)> {
    let (width, height, theirs) = image(page);
    let frame = painted(source, (width, height));
    let mut counts = HashMap::new();
    for pixel in &theirs {
        *counts.entry(*pixel).or_insert(0usize) += 1;
    }
    let flat = |pixel: u32| counts[&pixel] >= FLAT;
    let at = |x: u32, y: u32| theirs[(y * width + x) as usize];
    let mut out = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (mine, drawn) = (frame.pixels[(y * width + x) as usize], at(x, y));
            let beside = || {
                let columns = x.saturating_sub(1)..=(x + 1).min(width - 1);
                let rows = y.saturating_sub(1)..=(y + 1).min(height - 1);
                rows.flat_map(move |r| columns.clone().map(move |c| (c, r)))
            };
            let agrees = match flat(drawn) {
                true => close(mine, drawn),
                false => beside().any(|(c, r)| flat(at(c, r)) && close(mine, at(c, r))),
            };
            if !agrees {
                out.push((x, y));
            }
        }
    }
    out
}

#[test]
fn frames_agree_with_exact2s_cpu_painter() {
    for page in PAGES {
        let differ = disagreements(&source(page), page);
        match AWAITED.iter().find(|(awaited, _)| *awaited == page) {
            Some((_, lacks)) => assert!(
                !differ.is_empty(),
                "`{page}` now agrees with exact2's image; remove its awaited entry ({lacks})"
            ),
            None => assert!(
                differ.is_empty(),
                "`{page}` differs from exact2's image at {} pixels, first at {:?}",
                differ.len(),
                differ[0]
            ),
        }
    }
}

/// Each page drawn with one thing changed must be refused against the image of the page
/// as written: a border one pixel wider, a colour made opaque, a clip taken away, and a
/// corner squared.
#[test]
fn seeded_a_page_drawn_differently_is_refused() {
    let seeds = [
        ("border", "border-top-width=4", "border-top-width=5"),
        ("border", "border-left-width=10", "border-left-width=9"),
        ("overlap", "#2f6f9fb3", "#2f6f9fff"),
        ("overlap", "margin-left=24", "margin-left=25"),
        ("clip", "scroll width=40", "box width=40"),
        ("round-clip", "border-radius=16", "border-radius=0"),
    ];
    for (page, written, seeded) in seeds {
        let page_source = source(page);
        assert!(page_source.contains(written), "`{page}` holds `{written}`");
        let differ = disagreements(&page_source.replace(written, seeded), page);
        assert!(
            !differ.is_empty(),
            "`{page}` with `{seeded}` for `{written}` was not refused"
        );
    }
}

/// A denser display is given each pixel as a square of its own (D12): no pixel of the
/// frame is blended with its neighbour.
#[test]
fn a_denser_display_shows_each_pixel_as_a_square() {
    let frame = painted(&source("round-clip"), (200, 120));
    let dense = frame.scaled(3);
    assert_eq!((dense.width, dense.height), (600, 360));
    for y in 0..360 {
        for x in 0..600 {
            assert_eq!(dense.pixel(x, y), frame.pixel(x / 3, y / 3), "at {x}, {y}");
        }
    }
    assert_eq!(frame.scaled(1).pixels, frame.pixels);
}
