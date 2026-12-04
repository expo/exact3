//! Several producers declare depth passes (LLP 1183.007 L3): at a frame, the one
//! that fits its passes has them drawn, whichever was added first, and two that
//! fit at one frame are refused. The example's solids fit their cascades, of
//! 2,048 texels square, when their sun casts. A canopy of the test's own
//! declares one pass of 64 square and fits it when told to. A frame's depth
//! targets show which passes it draws. No device.
#![cfg(not(target_arch = "wasm32"))]
use crate::scene;

use exact_game_2d::{Atlas, Sprites};
use exact_game_core::{Game, Identity, Settings, Sim, Size, View, ViewId};
use exact_game_post::Post;
use exact_game_render_core::{
    Changes, Fitted, FrameAt, Pass, Pipeline, Producer, Records, Registrar, Renderer, Reported,
    Role, ViewMath,
};
use exact_gpu_device::{Capabilities, Command, Format};
use scene::{draw, shadowed_solids, Args, Example, SIZE};
use std::cell::Cell;
use std::rc::Rc;

/// The canopy's one pass.
const PASS: &str = "canopy.0";

const SHADER: &str =
    "@vertex fn canopy_depth(@builtin(vertex_index) v: u32) -> @builtin(position) vec4f {
    return vec4f(0.0, 0.0, 0.5, 1.0);
}
";

/// The canopy's pass's size, which no other target of the frame has.
const SQUARE: u32 = 64;

/// Declares a depth pass and fits it when `fits` says so.
struct Canopy {
    fits: Rc<Cell<bool>>,
}

impl Producer for Canopy {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("canopy");
        r.depth_passes(&[PASS], [SQUARE; 2]);
        r.shader(SHADER);
        r.pipeline(Pipeline::new(Role::DepthOnly, "canopy_depth", &[]).procedural());
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn fit(&mut self, _: &FrameAt, out: &mut Fitted<'_>) {
        if self.fits.get() {
            let mut identity = [0.0; 16];
            (0..4).for_each(|i| identity[i * 5] = 1.0);
            out.camera(0, identity);
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

/// The sides of the square depth targets the first frame of the example makes,
/// shadowed or not, with the solids added before the canopy.
fn drawn<G: Game<Args = Args>>(canopy_fits: bool, first_only: bool) -> Vec<u32> {
    let args = Args {
        count: 4,
        moving: false,
    };
    let mut sim = Sim::new::<G>(args, 1, Identity::default()).unwrap();
    let size = Size {
        width: SIZE[0] as f32,
        height: SIZE[1] as f32,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(shadowed_solids());
    renderer.add(Canopy {
        fits: Rc::new(Cell::new(canopy_fits)),
    });
    renderer.add(Sprites::new(Atlas::flat(1, 1, &[[230, 200, 40, 255]])));
    renderer.add(Post::builtins().lit());
    #[cfg(debug_assertions)]
    if first_only {
        renderer.inject(exact_game_render_core::RenderFault::DepthFirstDeclarerOnly);
    }
    let _ = first_only;
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let frame = draw(&sim, &view, &mut renderer, 1.0, true);
    frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateTexture(_, desc)
                if desc.format == Format::Depth32Float && desc.size.width == desc.size.height =>
            {
                Some(desc.size.width)
            }
            _ => None,
        })
        .collect()
}

/// Under a sun that casts no shadow, the canopy's pass, added second, is the
/// frame's one depth pass.
fn the_second_declarer_draws(first_only: bool) -> Result<(), String> {
    let sides = drawn::<Example<false>>(true, first_only);
    if sides != [SQUARE] {
        return Err(format!(
            "the frame made depth targets of {sides:?}, not its own pass"
        ));
    }
    Ok(())
}

#[test]
fn the_declarer_that_fits_is_drawn_in_its_passes() {
    the_second_declarer_draws(false).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_first_declarer_only_is_refused() {
    let found = the_second_declarer_draws(true).expect_err("the check passed a seeded failure");
    assert!(found.contains("not its own pass"), "{found}");
}

/// The solids' cascades still draw when their sun casts and the canopy fits
/// nothing.
#[test]
fn the_first_declarer_still_draws_when_the_second_fits_nothing() {
    let sides = drawn::<Example<true>>(false, false);
    assert!(
        !sides.is_empty() && sides.iter().all(|side| *side == 2048),
        "the frame made depth targets of {sides:?}"
    );
}

#[test]
#[should_panic(expected = "at most one producer fits its depth passes at a frame")]
fn two_declarers_fitted_at_one_frame_are_refused() {
    drawn::<Example<true>>(true, false);
}
