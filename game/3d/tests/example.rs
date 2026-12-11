//! The example drawn on this machine's adapter: its first picture against the one
//! kept (`example.hex`), within LLP 1183 D14's band. With `LIT3D_RECORD` set, it
//! writes its encoded frames and pictures there for the page's comparison; with
//! `LIT3D_KEEP`, it keeps its first picture as the reference.
#![cfg(not(target_arch = "wasm32"))]
use crate::device;
use crate::scene;

use exact_gpu_device::Frame;

/// The largest difference of a channel between two pictures of one frame.
const BAND: u8 = 2;
const KEPT: &str = include_str!("example.hex");
/// The shadowed example's first picture.
const SHADOWED: &str = include_str!("shadowed.hex");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let digit = |d: u8| (d as char).to_digit(16).unwrap() as u8;
    digits
        .chunks(2)
        .map(|p| digit(p[0]) << 4 | digit(p[1]))
        .collect()
}

/// How far a picture is from a kept one, by the largest channel difference.
fn from_kept(picture: &[u8], kept: &str) -> u8 {
    let kept = unhex(kept);
    assert_eq!(kept.len(), picture.len(), "the kept picture's size");
    let pixels = picture.iter().zip(&kept);
    pixels.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// Each example's two frames on a device of their own, since each is a
/// renderer's.
fn pictures(frames: &[Frame]) -> Option<Vec<Vec<u8>>> {
    let mut pictures = Vec::new();
    for pair in frames.chunks(2) {
        pictures.extend(device::draw(&mut device::device()?, pair));
    }
    Some(pictures)
}

#[test]
fn the_example_is_its_kept_picture() {
    let frames = scene::frames();
    let Some(pictures) = pictures(&frames) else {
        return eprintln!("not run: no adapter");
    };
    assert_eq!(pictures.len(), 8);
    assert!(
        from_kept(&pictures[4], KEPT) <= BAND,
        "a zero cell disables the grid"
    );
    // At this row the thin X = 0 line falls between the two centre samples.
    // Filtering darkens both, leaving their neighbours unchanged.
    for x in 30..=33 {
        let red = (36 * scene::SIZE[0] as usize + x) * 4;
        let (plain, grid) = (pictures[4][red], pictures[6][red]);
        if matches!(x, 31 | 32) {
            assert!(plain.saturating_sub(grid) > BAND, "missing line at x={x}");
        } else {
            assert!(plain.abs_diff(grid) <= BAND, "line too wide at x={x}");
        }
    }
    if std::env::var_os("LIT3D_KEEP").is_some() {
        for (n, name) in [(0, "example"), (2, "shadowed")] {
            let lines: Vec<String> = pictures[n].chunks(48).map(hex).collect();
            let path = format!("{}/tests/{name}.hex", env!("CARGO_MANIFEST_DIR"));
            std::fs::write(path, lines.join("\n") + "\n").unwrap();
        }
    }
    if let Ok(path) = std::env::var("LIT3D_RECORD") {
        let rows: Vec<String> = frames
            .iter()
            .zip(&pictures)
            .map(|(frame, picture)| {
                let frame = hex(&exact_gpu_device::encode(frame));
                format!("{{\"frame\":\"{frame}\",\"picture\":\"{}\"}}", hex(picture))
            })
            .collect();
        std::fs::write(path, format!("[{}]", rows.join(","))).unwrap();
    }
    let band = from_kept(&pictures[0], KEPT);
    assert!(
        band <= BAND,
        "the first picture is {band} from the kept one"
    );
    let band = from_kept(&pictures[2], SHADOWED);
    assert!(
        band <= BAND,
        "the shadowed example's first picture is {band} from the kept one"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_shading_change_is_refused_by_the_kept_picture() {
    let mut solids = scene::solids();
    solids.inject(exact_game_3d::SolidsFault::SkyLinear);
    let Some(pictures) = pictures(&scene::frames_with(solids)) else {
        return;
    };
    let band = from_kept(&pictures[0], KEPT);
    eprintln!("seeded: the first picture is {band} from the kept one");
    assert!(band > BAND);
}

/// How far the shadowed example's first picture is from the kept one, with a
/// seeded fault.
#[cfg(debug_assertions)]
fn shadowed_band(fault: exact_game_3d::SolidsFault) -> Option<u8> {
    let mut solids = scene::shadowed_solids();
    solids.inject(fault);
    let pictures = pictures(&scene::frames_of::<true>(solids))?;
    let band = from_kept(&pictures[0], SHADOWED);
    eprintln!("seeded {fault:?}: the shadowed picture is {band} from the kept one");
    Some(band)
}

/// The casters' depth bias keeps curved solids from shadowing themselves at
/// their edges: the shadowed picture without it is refused.
#[cfg(debug_assertions)]
#[test]
fn seeded_casters_unbiased_are_refused_by_the_kept_picture() {
    if let Some(band) = shadowed_band(exact_game_3d::SolidsFault::CastersUnbiased) {
        assert!(band > BAND);
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_receiver_unmoved_is_refused_by_the_kept_picture() {
    if let Some(band) = shadowed_band(exact_game_3d::SolidsFault::ReceiverUnmoved) {
        assert!(band > BAND);
    }
}

/// The frames a host draws, the same from one build to the next: two builds of
/// the example agree byte for byte.
#[test]
fn the_example_frames_are_a_function_of_the_example() {
    let encode = |frames: Vec<Frame>| frames.iter().map(exact_gpu_device::encode).collect();
    let (a, b): (Vec<Vec<u8>>, Vec<Vec<u8>>) = (encode(scene::frames()), encode(scene::frames()));
    assert_eq!(a, b);
}
