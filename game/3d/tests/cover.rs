//! A cascade covers what reads it (LLP 1183.007 L3): a receiver inside the view
//! and the slice is read inside the cascade's margin, after the snap and its
//! move along its normal, at every size. Drawn on this machine's adapter.
#![cfg(not(target_arch = "wasm32"))]
use crate::stage;

use exact_game_3d::SolidsFault;
use stage::*;

/// A view two metres across from twenty metres up, its one cascade reaching
/// twenty, and a receiver four metres square a centimetre under the camera,
/// facing it. The sun travels at right angles to the slice's near corner at
/// (1, 20, 1) from the slice's middle: that corner lies on the cascade's edge
/// across the sun, and a receiver there moves outward along its normal. A slab
/// eight metres square, outside the view a metre above the camera on the sun's
/// side, shades all of the receiver; with `slab` false there is none.
/// Every pixel of the receiver.
fn ground(size: u32, slab: bool, faults: &[SolidsFault]) -> Option<Vec<f32>> {
    let mut receiver = Item::new(GROUND, WHITE, [0.0, 19.99, 0.0]);
    let mut over = Item::new(GROUND, GREY, [-6.1, 21.0, -4.1]);
    (receiver.scale, over.scale) = ([0.1, 1.0, 0.1], [0.2, 1.0, 0.2]);
    let stage = Stage {
        items: [receiver, over, Item::default(), Item::default()],
        count: 1 + slab as u32,
        height: 20.0,
        sun: [6.0, -1.0, 4.0],
        lux: 1000.0,
        cascades: 1,
        size,
        distance: 20.0,
        metres: 2.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    Some(scene.iter().map(|p| p[0]).collect())
}

/// At 512, 1,024 and 2,048 texels: the most any pixel under the slab reads, as
/// a share of the least the receiver reads without it.
fn shade(faults: &[SolidsFault]) -> Option<Vec<f32>> {
    let mut read = Vec::new();
    for size in [512, 1024, 2048] {
        let lit = ground(size, false, faults)?
            .into_iter()
            .fold(f32::MAX, f32::min);
        let most = ground(size, true, faults)?.into_iter().fold(0.0, f32::max);
        read.push(most / lit);
    }
    eprintln!("under the slab at 512, 1,024 and 2,048 texels the receiver reads at most {read:?} of its light");
    Some(read)
}

#[test]
fn a_receiver_at_a_cascade_s_edge_is_shadowed() {
    let Some(read) = shade(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(read.iter().all(|r| *r < 0.05), "{read:?}");
}

/// The fit padded by a fixed half percent, whatever the size.
#[cfg(debug_assertions)]
#[test]
fn seeded_fixed_padding_is_refused() {
    if let Some(read) = shade(&[SolidsFault::CascadeFixedPadding]) {
        assert!(read.iter().any(|r| *r >= 0.05), "{read:?}");
    }
}
