//! How two pictures of one size differ, and the refusal of one drawn on the
//! Metal executor that is not the reference's byte for byte. Shared by the
//! host's checks and by the checks of the games that open its window
//! (`pictures/tests/both.rs`).
#![allow(dead_code)]

/// How two pictures of one size differ: how many pixels, the largest difference
/// of one channel, the box that holds every differing pixel (left, top, right and
/// bottom, each inclusive), and the first of them with its two colours.
#[derive(Debug, PartialEq)]
pub struct Differs {
    pub pixels: usize,
    pub largest: u8,
    pub within: [u32; 4],
    pub first: ([u32; 2], [u8; 4], [u8; 4]),
}

/// What differs between two RGBA pictures of `width` by `height` pixels, or
/// nothing; refuses a picture that is not that size.
pub fn differs(
    ours: &[u8],
    theirs: &[u8],
    [width, height]: [u32; 2],
) -> Result<Option<Differs>, String> {
    let bytes = (width * height * 4) as usize;
    if ours.len() != bytes || theirs.len() != bytes {
        return Err(format!(
            "the pictures are {} and {} bytes, and {width}x{height} pixels are {bytes}",
            ours.len(),
            theirs.len()
        ));
    }
    let mut found: Option<Differs> = None;
    let pairs = ours.chunks_exact(4).zip(theirs.chunks_exact(4));
    for (at, (a, b)) in pairs.enumerate().filter(|(_, (a, b))| a != b) {
        let (x, y) = (at as u32 % width, at as u32 / width);
        let (a, b): ([u8; 4], [u8; 4]) = (a.try_into().unwrap(), b.try_into().unwrap());
        let by = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        let d = found.get_or_insert(Differs {
            pixels: 0,
            largest: 0,
            within: [x, y, x, y],
            first: ([x, y], a, b),
        });
        let [left, top, right, bottom] = d.within;
        d.within = [left.min(x), top.min(y), right.max(x), bottom.max(y)];
        (d.pixels, d.largest) = (d.pixels + 1, d.largest.max(by));
    }
    Ok(found)
}

/// Refuses a picture drawn on the Metal executor that is not the reference's,
/// byte for byte: it counts the pixels that differ and says how far and where.
pub fn the_references(
    what: &str,
    metal: &[u8],
    reference: &[u8],
    size: [u32; 2],
) -> Result<(), String> {
    let Some(d) = differs(metal, reference, size).map_err(|e| format!("{what}: {e}"))? else {
        return Ok(());
    };
    let ([x, y], ours, theirs) = d.first;
    let [left, top, right, bottom] = d.within;
    Err(format!(
        "{what}: {} of {} pixels differ, by at most {} in a channel, within x {left}..={right} and y {top}..={bottom}; the first at ({x}, {y}) is {ours:?} on Metal and {theirs:?} on the reference",
        d.pixels,
        size[0] * size[1],
        d.largest
    ))
}
