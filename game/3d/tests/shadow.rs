//! The sun's shadows (LLP 1183.007 L3, laws 6 and 9), and what a pose's scale
//! does to a solid: drawn on this machine's adapter, read from the float scene.
#![cfg(not(target_arch = "wasm32"))]
use crate::stage;

use exact_game_3d::{Shadows, Solids, SolidsFault};
use exact_game_core::math::Vec3;
use exact_game_render_core::RenderFault;
use stage::*;
use std::f32::consts::FRAC_PI_2;

const LUX: f32 = 1000.0;

/// The ground and a tall block on it, with a cube beside, under a slanting sun
/// through one cascade of 64 texels reaching 20 metres: a texel is about two
/// pixels. The camera, ten metres up, moves a metre (four pixels) a tick.
fn swimming_stage() -> Stage {
    let mut tall = Item::new(CUBE, GREY, [0.0, 1.5, 0.0]);
    tall.scale = [1.0, 3.0, 1.0];
    Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            tall,
            Item::new(CUBE, GREY, [3.0, 0.5, -2.0]),
            Item::default(),
        ],
        count: 3,
        height: 10.0,
        step: 1.0,
        sun: [1.0, -1.5, 0.4],
        lux: LUX,
        cascades: 1,
        size: 64,
        distance: 20.0,
        ..Stage::default()
    }
}

/// How far, as a share of the brightest value, any pixel of the ground strays
/// from where it was when the camera stood a whole number of pixels back: over
/// twelve frames a quarter tick apart, the camera moving a pixel between each.
fn swim(faults: &[SolidsFault]) -> Option<f32> {
    let phases = [0.0, 0.25, 0.5, 0.75];
    let scenes = scenes(swimming_stage(), faults, &[], 2, &phases)?;
    let side = SIDE as usize;
    let bright = scenes[0].iter().map(|p| p[0]).fold(0.0, f32::max);
    let mut worst = 0.0f32;
    for (moved, scene) in scenes.iter().enumerate() {
        for y in 0..side {
            for x in 0..side - moved {
                let (now, then) = (scene[y * side + x][0], scenes[0][y * side + x + moved][0]);
                worst = worst.max((now - then).abs() / bright);
            }
        }
    }
    eprintln!("the ground strays by {worst} of {bright} as the camera moves");
    Some(worst)
}

/// Law 6: a still scene under a still sun keeps its shadow's pixels where they
/// are as the camera moves within a tick and across snaps, within a hundredth
/// of the brightest value (half precision and the comparison's filter).
const STILL: f32 = 0.01;

#[test]
fn a_still_shadow_stands_still_as_the_camera_moves() {
    let Some(worst) = swim(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(worst <= STILL, "{worst}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_cascade_unsnapped_is_refused() {
    if let Some(worst) = swim(&[SolidsFault::CascadeUnsnapped]) {
        assert!(worst > STILL, "{worst}");
    }
}

/// A pole twenty metres tall, twenty metres left of a camera that sees eight
/// either side, under a sun travelling right and down: how many pixels of the
/// ground on the left half of the row through it are in its shadow.
fn outside(faults: &[SolidsFault]) -> Option<usize> {
    let mut pole = Item::new(CUBE, GREY, [-20.0, 10.0, 0.0]);
    pole.scale = [0.5, 20.0, 0.5];
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            pole,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        sun: [1.0, -1.0, 0.0],
        lux: LUX,
        cascades: 1,
        size: 256,
        distance: 20.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let side = SIDE as usize;
    let row = &scene[side / 2 * side..side / 2 * side + side];
    let lit = row[side - 1][0];
    let dark = row[..side / 2].iter().filter(|p| p[0] < lit * 0.5).count();
    eprintln!(
        "{dark} of {} pixels in the pole's shadow; lit reads {lit}",
        side / 2
    );
    Some(dark)
}

#[test]
fn a_caster_outside_the_view_shadows_what_is_inside() {
    let Some(dark) = outside(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(dark >= 28, "{dark}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_cascade_at_the_view_is_refused() {
    if let Some(dark) = outside(&[SolidsFault::CascadeAtTheView]) {
        assert!(dark < 28, "{dark}");
    }
}

/// A flat thing four metres up and three to the left of a camera above, under a
/// sun travelling right and down: its shadow falls four metres right. Reads the
/// ground at each point's shadow, as a share of the lit ground's value.
fn shadow_of(item: Item, points: &[Vec3], faults: &[SolidsFault]) -> Option<Vec<f32>> {
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            item,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        sun: [1.0, -1.0, 0.0],
        lux: LUX,
        cascades: 1,
        size: 512,
        distance: 20.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let side = SIDE as usize;
    let lit = scene[side * side - 1][0];
    let sun = Vec3::new(1.0, -1.0, 0.0);
    let read = points.iter().map(|p| {
        let (x, y) = pixel(on_ground(*p, sun), 0.0);
        scene[y * side + x][0] / lit
    });
    Some(read.collect())
}

/// A leaf lying flat: the point a quarter of the way from its transparent
/// corner to its far one, and the point three quarters of the way.
fn leaf(faults: &[SolidsFault]) -> Option<Vec<f32>> {
    let mut leaf = Item::new(LEAF, CUT, [-3.0, 4.0, 1.8]);
    leaf.turn = -FRAC_PI_2;
    // Its local (x, y) is (x - 3, 4, 1.8 - y) in the world.
    let at = |x: f32, y: f32| Vec3::new(x - 3.0, 4.0, 1.8 - y);
    let read = shadow_of(leaf, &[at(-0.9, 0.9), at(0.9, 2.7)], faults)?;
    eprintln!("the leaf's cut corner and its body cast {read:?} of the light");
    Some(read)
}

/// Law 9: a cut-out casts its own shape: light where it is cut, shadow where it
/// is kept.
#[test]
fn a_cut_out_casts_its_shape() {
    let Some(read) = leaf(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(read[0] > 0.95 && read[1] < 0.05, "{read:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_cut_out_whole_in_depth_is_refused() {
    if let Some(read) = leaf(&[SolidsFault::CutOutWholeInDepth]) {
        assert!(read[0] < 0.95, "{read:?}");
    }
}

/// A pane four metres up: the ground where its shadow would fall.
fn pane(faults: &[SolidsFault]) -> Option<f32> {
    let pane = Item::new(PANE, RED_PANE, [-3.0, 4.0, 0.0]);
    let read = shadow_of(pane, &[Vec3::new(-3.0, 4.0, 0.0)], faults)?;
    eprintln!("behind the pane, the ground has {read:?} of the light");
    Some(read[0])
}

/// Law 9: a blended pane casts no shadow; what is behind it is lit.
#[test]
fn a_pane_casts_no_shadow() {
    let Some(read) = pane(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(read > 0.99, "{read}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_pane_in_a_cascade_is_refused() {
    if let Some(read) = pane(&[SolidsFault::PaneCasts]) {
        assert!(read < 0.99, "{read}");
    }
}

/// A red pane two metres up and a blue one a metre up, each giving off a
/// thousand and covering half, over nothing: the middle of the view, from above
/// and from below, as red and blue.
fn panes(render: &[RenderFault]) -> Option<[[f32; 2]; 2]> {
    let mut red = Item::new(PANE, RED_PANE, [0.0, 2.0, 0.0]);
    let mut blue = Item::new(PANE, BLUE_PANE, [0.0, 1.0, 0.0]);
    (red.scale, blue.scale) = ([2.0, 1.0, 2.0], [2.0, 1.0, 2.0]);
    let side = SIDE as usize;
    let mut read = [[0.0; 2]; 2];
    for (below, read) in [false, true].into_iter().zip(&mut read) {
        let stage = Stage {
            items: [red, blue, Item::default(), Item::default()],
            count: 2,
            below,
            height: 10.0,
            ..Stage::default()
        };
        let scene = scenes(stage, &[], render, 0, &[1.0])?.remove(0);
        let [r, _, b] = scene[side / 2 * side + side / 2];
        *read = [r, b];
    }
    eprintln!("from above and from below, red and blue read {read:?}");
    Some(read)
}

/// Law 9: two panes draw in the right order from both sides: the nearer covers
/// the farther, a half over a half, so the nearer reads 500 and the farther 250.
#[test]
fn two_panes_draw_in_order_from_both_sides() {
    let Some(read) = panes(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert_eq!(read, [[500.0, 250.0], [250.0, 500.0]]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_panes_in_submission_order_are_refused() {
    if let Some(read) = panes(&[RenderFault::BlendedUnsorted]) {
        assert_ne!(read, [[500.0, 250.0], [250.0, 500.0]]);
    }
}

/// The ground flattened to no height (scale (1, 0, 1)) under the sun straight
/// down: the middle of the view.
fn flattened(faults: &[SolidsFault]) -> Option<f32> {
    let mut ground = Item::new(GROUND, WHITE, [0.0; 3]);
    ground.scale = [1.0, 0.0, 1.0];
    let stage = Stage {
        items: [ground, Item::default(), Item::default(), Item::default()],
        count: 1,
        height: 10.0,
        sun: [0.0, -1.0, 0.0],
        lux: LUX,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let side = SIDE as usize;
    let read = scene[side / 2 * side + side / 2][0];
    eprintln!("the flattened ground reads {read}");
    Some(read)
}

/// The shading model's value for a white, rough dielectric facing the sun
/// (`light.rs`): 1,000 (0.96 0.96 + 0.01) / pi, within four half-precision
/// steps.
fn reads_the_model(read: f32) -> bool {
    (read - LUX * (0.96 * 0.96 + 0.01) / std::f32::consts::PI).abs() <= 4.0 * 0.25
}

/// A solid flattened along an axis keeps a finite normal, and is lit as its
/// unflattened self.
#[test]
fn a_flattened_solid_is_lit_by_a_finite_normal() {
    let Some(read) = flattened(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(reads_the_model(read), "{read}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_normal_over_scale_is_refused() {
    if let Some(read) = flattened(&[SolidsFault::NormalOverScale]) {
        assert!(!reads_the_model(read), "{read}");
    }
}

/// The ground alone under a sun low over it, through one cascade: the least
/// and the most any pixel reads, as shares of the most. A surface does not
/// shadow itself (no acne): every pixel reads the same.
fn grazing(faults: &[SolidsFault], elevation: f32) -> Option<f32> {
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            Item::default(),
            Item::default(),
            Item::default(),
        ],
        count: 1,
        height: 10.0,
        sun: [1.0, -elevation, 0.3],
        lux: LUX,
        cascades: 1,
        size: 256,
        distance: 20.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let most = scene.iter().map(|p| p[0]).fold(0.0, f32::max);
    let least = scene.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    eprintln!("under a sun of elevation {elevation}, the ground reads {least} to {most}");
    Some(least / most)
}

#[test]
fn a_surface_under_a_low_sun_does_not_shadow_itself() {
    for elevation in [1.0, 0.3, 0.1, 0.05] {
        let Some(read) = grazing(&[], elevation) else {
            return eprintln!("not run: no adapter");
        };
        assert!(read > 0.999, "{elevation}: {read}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_receiver_unmoved_and_casters_unbiased_are_refused() {
    let both = [SolidsFault::ReceiverUnmoved, SolidsFault::CastersUnbiased];
    let reads = [1.0, 0.3, 0.1, 0.05].map(|e| grazing(&both, e));
    if reads[0].is_some() {
        assert!(
            reads.iter().flatten().any(|read| *read < 0.999),
            "{reads:?}"
        );
    }
}

/// A grey block that declines to cast, four metres up: the ground where its
/// shadow would fall.
fn declined_cast(faults: &[SolidsFault]) -> Option<f32> {
    let block = Item::new(CUBE, GREY_NO_CAST, [-3.0, 4.0, 0.0]);
    let read = shadow_of(block, &[Vec3::new(-3.0, 3.5, 0.0)], faults)?;
    eprintln!("under a block that casts nothing, the ground has {read:?} of the light");
    Some(read[0])
}

/// A material that declines to cast casts nothing (LLP 1183.007 L3).
#[test]
fn a_material_that_declines_casts_no_shadow() {
    let Some(read) = declined_cast(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(read > 0.99, "{read}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_declined_cast_drawn_is_refused() {
    if let Some(read) = declined_cast(&[SolidsFault::DeclinedCasts]) {
        assert!(read < 0.99, "{read}");
    }
}

/// A ground that declines the sun's shadow, under a block four metres up: the
/// ground where the shadow falls, as a share of the lit ground's value.
fn declined_receive(faults: &[SolidsFault]) -> Option<f32> {
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE_NO_SHADE, [0.0; 3]),
            Item::new(CUBE, GREY, [-3.0, 4.0, 0.0]),
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        sun: [1.0, -1.0, 0.0],
        lux: LUX,
        cascades: 1,
        size: 512,
        distance: 20.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let side = SIDE as usize;
    let lit = scene[side * side - 1][0];
    let (x, y) = pixel(
        on_ground(Vec3::new(-3.0, 3.5, 0.0), Vec3::new(1.0, -1.0, 0.0)),
        0.0,
    );
    let read = scene[y * side + x][0] / lit;
    eprintln!("a ground that declines shadow has {read} of the light under the block");
    Some(read)
}

/// A material that declines the sun's shadow is lit inside it.
#[test]
fn a_material_that_declines_receives_no_shadow() {
    let Some(read) = declined_receive(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(read > 0.99, "{read}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_declined_receive_shaded_is_refused() {
    if let Some(read) = declined_receive(&[SolidsFault::DeclinedReceives]) {
        assert!(read < 0.99, "{read}");
    }
}

/// The cascade's texel, for one cascade of 64 texels reaching twenty metres
/// from ten metres above a view sixteen across: the sphere about the slice,
/// of radius √228, widened by the fit's room of five texels and rounded up to
/// a sixteenth of a metre, is 17.9375 either side; a texel is a 32nd of that.
const TEXEL: f32 = 17.9375 / 32.0;

/// A slab outside the view, 8.5 metres up with its edge at x = -8.5, under a
/// sun travelling down and along x at 45 degrees: its shadow's edge falls on
/// the ground at x = 0, which in the cascade is a texel's edge. The ground's
/// light along the middle row, as a share of the lit ground's, and the share
/// the filter gives: four comparisons half a texel either side of where the
/// ground is read, each bilinear. The ground is read 2.2071 texels up its
/// normal: 1.5607 texels across the sun.
fn at_an_edge(faults: &[SolidsFault]) -> Option<Vec<(f32, f32)>> {
    let slab = Item::new(GROUND, GREY, [-28.5, 8.5, 0.0]);
    let stage = Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            slab,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        sun: [1.0, -1.0, 0.0],
        lux: LUX,
        cascades: 1,
        size: 64,
        distance: 20.0,
        ..Stage::default()
    };
    let scene = scenes(stage, faults, &[], 0, &[1.0])?.remove(0);
    let side = SIDE as usize;
    let row = &scene[side / 2 * side..side / 2 * side + side];
    let lit = row[side - 1][0];
    let per = METRES / side as f32;
    let read = (20..44).map(|column| {
        let x = (column as f32 + 0.5) * per - METRES * 0.5;
        let across = x / std::f32::consts::SQRT_2 / TEXEL + 1.5607;
        (row[column][0] / lit, (0.5 + 0.5 * across).clamp(0.0, 1.0))
    });
    Some(read.collect())
}

/// The shadow's edge is filtered as four bilinear comparisons half a texel
/// either side, to within a part in fifty: a sampler that compares depth with
/// linear filtering.
#[test]
fn a_shadow_s_edge_at_a_texel_s_edge_is_filtered() {
    let Some(read) = at_an_edge(&[]) else {
        return eprintln!("not run: no adapter");
    };
    eprintln!("read and the filter's share across the edge: {read:?}");
    assert!(read.iter().all(|(r, f)| (r - f).abs() < 0.02), "{read:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_shadow_unfiltered_is_refused() {
    if let Some(read) = at_an_edge(&[SolidsFault::ShadowUnfiltered]) {
        assert!(read.iter().any(|(r, f)| (r - f).abs() >= 0.02), "{read:?}");
    }
}

#[test]
fn shadow_capacity_refusals_keep_a_code_without_float_values() {
    for shadows in [
        Shadows::new().cascades(0),
        Shadows::new().cascades(4),
        Shadows::new().size(15),
        Shadows::new().distance(0.0),
        Shadows::new().distance(f32::NAN),
    ] {
        let refused = std::panic::catch_unwind(|| Solids::new().shadows(shadows)).unwrap_err();
        let text = refused
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| refused.downcast_ref::<String>().map(String::as_str));
        assert_eq!(text, Some("A-shadow-cascades"));
    }
}
