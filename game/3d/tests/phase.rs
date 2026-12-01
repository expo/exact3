//! The blended phase's work follows change (LLP 1183.007 L7): its order is kept
//! until the camera, a pane or a pane's pose changes; and a view that is gone is
//! released by every producer that kept something under it. Counts at 1,000
//! and 8,000 panes; no device.
#![cfg(not(target_arch = "wasm32"))]
#![cfg(debug_assertions)]

use exact_game_3d::{AlphaMode, Material, MaterialId, Shadows, Shape, ShapeId, Solid, Solids};
use exact_game_3d::{SolidsFault, Sun};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::{
    Changes, Fitted, FrameAt, Pass, Producer, Records, Registrar, RenderFault, Renderer, Reported,
    Role, ViewMath,
};
use exact_gpu_device::{Capabilities, Handle, PresentTarget};
use std::cell::RefCell;
use std::rc::Rc;

/// How many panes, and what moves each tick: nothing but an opaque cube, one
/// pane, or the camera.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Args {
    count: u32,
    moves: u8,
}

const CUBE_MOVES: u8 = 0;
const PANE_MOVES: u8 = 1;
const CAMERA_MOVES: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Pane;

components! { saved: [Pane], resources: [Moves] }

struct Panes;

impl Game for Panes {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(Moves(args.moves));
        let at = |x: f32, y: f32, z: f32| {
            Transform(Pose {
                translation: Vec3::new(x, y, z),
                ..Pose::IDENTITY
            })
        };
        w.spawn(at(0.0, 0.5, 0.0));
        for n in 0..args.count {
            let (column, row) = ((n % 100) as f32, (n / 100) as f32);
            let pane = w.spawn(at(column * 0.3 - 15.0, 0.1 * (n % 7) as f32, -row * 0.3));
            w.insert(pane, Pane);
        }
    }
    fn tick(w: &mut World, _: &Input, args: &Args) {
        let moved = match args.moves {
            CUBE_MOVES => 0,
            PANE_MOVES => 1,
            _ => return,
        };
        w.query::<&mut Transform>()
            .for_each_entity(|entity, mut t| {
                if entity.index == moved {
                    t.0.rotation = Quat::from_axis_angle(Vec3::Y, 0.05) * t.0.rotation;
                    t.0.translation.y += 0.01;
                }
            });
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.4, -1.0, -0.3), 1000.0).shadows(true));
        });
        p.each::<Transform>(w, |entity, _, out| {
            let pane = w.get::<Pane>(entity).is_some();
            out.look(Solid::new(ShapeId(0), MaterialId(pane as u32)));
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        let moves = w.tick().0 as f32 * 0.1;
        let x = match w.resource::<Moves>().0 {
            CAMERA_MOVES => moves,
            _ => 0.0,
        };
        let pose = Pose {
            translation: Vec3::new(x, 3.0, 6.0),
            rotation: Quat::from_axis_angle(Vec3::X, -0.4),
            ..Pose::IDENTITY
        };
        v.camera(Camera::new(pose, Lens::perspective(0.9, 0.1)));
    }
}

/// What moves, for `view`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Moves(u8);

/// The producer, shared with the test so it can read what it keeps.
struct Shared(Rc<RefCell<Solids>>);

impl Producer for Shared {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.borrow_mut().register(r)
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.0.borrow_mut().sync(changes, out)
    }
    fn fit(&mut self, at: &FrameAt, out: &mut Fitted<'_>) {
        self.0.borrow_mut().fit(at, out)
    }
    fn forget_view(&mut self, view: ViewId) {
        self.0.borrow_mut().forget_view(view)
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.0.borrow().draw(role, pass)
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.0.borrow().report(view, out)
    }
}

fn solids(faults: &[SolidsFault]) -> Rc<RefCell<Solids>> {
    let mut solids = Solids::new();
    solids.shape(Shape::cuboid(Vec3::splat(0.1)));
    solids.material(Material::new([0.8; 3]));
    let mut pane = Material::new([0.2, 0.4, 0.8]);
    pane.base[3] = 0.5;
    solids.material(pane.alpha(AlphaMode::Blended).double_sided(true));
    solids.shadows(Shadows::new().size(256));
    solids.panes();
    for fault in faults {
        solids.inject(*fault);
    }
    Rc::new(RefCell::new(solids))
}

fn renderer(solids: &Rc<RefCell<Solids>>, render: &[RenderFault]) -> Renderer {
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(Shared(solids.clone()));
    renderer.add(Post::builtins().lit());
    for fault in render {
        renderer.inject(*fault);
    }
    renderer
}

fn view(id: u32) -> View {
    let size = Size {
        width: 64.0,
        height: 48.0,
    };
    View::new(ViewId(id), size, 1.0).lit()
}

fn draw(sim: &Sim, view: &View, renderer: &mut Renderer, phase: f32) {
    renderer.frame(
        sim,
        view,
        phase,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
}

/// What a tick and two frames after it cost the blended phase, once its first
/// order is made: records visited to order them, sorts, and the batches
/// compared, spans visited and allocations made to find whether an order holds.
fn work(count: u32, moves: u8, render: &[RenderFault]) -> [u64; 5] {
    let args = Args { count, moves };
    let mut sim = Sim::new::<Panes>(args, 1, Identity::default()).unwrap();
    let mut view = view(0);
    let solids = solids(&[]);
    let mut renderer = renderer(&solids, render);
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    draw(&sim, &view, &mut renderer, 1.0);
    let before = renderer.blended_work();
    let admissions = renderer.counters().drawn_pose_admissions;
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    draw(&sim, &view, &mut renderer, 0.5);
    draw(&sim, &view, &mut renderer, 1.0);
    let after = renderer.blended_work();
    assert_eq!(renderer.counters().drawn_pose_admissions - admissions, 0);
    [0, 1, 3, 4, 5].map(|n| after[n] - before[n])
}

/// The most batches the two frames may compare: the panes are one batch of
/// the scene pass, and a pass has at most two deferred batches.
const COMPARED: u64 = 4;

/// Only an opaque cube moves: the frames are drawn and the panes' order is
/// kept, at both sizes. Finding that it holds visits no record and no span,
/// sorts nothing and allocates nothing, and compares the same few batches at
/// both sizes.
fn kept(render: &[RenderFault]) -> Result<(), String> {
    let reads = [1_000, 8_000].map(|count| work(count, CUBE_MOVES, render));
    eprintln!("ordered, sorts, compared, spans, allocations at 1,000 and 8,000: {reads:?}");
    let still = |[ordered, sorts, compared, spans, allocations]: [u64; 5]| {
        [ordered, sorts, spans, allocations] == [0; 4] && compared <= COMPARED
    };
    match reads.iter().all(|read| still(*read)) && reads[0][2] == reads[1][2] {
        true => Ok(()),
        false => Err(format!("{reads:?}")),
    }
}

#[test]
fn the_panes_order_is_kept_while_something_else_moves() {
    kept(&[]).unwrap();
}

#[test]
fn seeded_order_made_at_every_frame_is_refused() {
    let refused = kept(&[RenderFault::BlendedEachFrame]).unwrap_err();
    eprintln!("seeded: {refused}");
}

#[test]
fn seeded_spans_cloned_to_find_whether_the_order_holds_are_refused() {
    let refused = kept(&[RenderFault::BlendedSpansCloned]).unwrap_err();
    eprintln!("seeded: {refused}");
}

/// A pane moves, or the camera: each frame between the ticks orders the panes
/// again, once, visiting each.
#[test]
fn a_moved_pane_or_camera_orders_them_again_at_each_frame() {
    for count in [1_000, 8_000] {
        for moves in [PANE_MOVES, CAMERA_MOVES] {
            let work = work(count, moves, &[]);
            assert_eq!(work[..2], [2 * count as u64, 2], "{count}, {moves}");
        }
    }
}

/// Two views drawn; then, with the producer's revision set two short of its
/// limit when `near` is, a pane moves and only the first view is drawn, after
/// each of four ticks: the orders the blended phase keeps. The moved pane
/// advances the revision once a frame, so it passes its limit.
fn across_the_limit(near: bool, render: &[RenderFault]) -> u64 {
    let args = Args {
        count: 10,
        moves: PANE_MOVES,
    };
    let mut sim = Sim::new::<Panes>(args, 1, Identity::default()).unwrap();
    let (mut a, mut b) = (view(0), view(1));
    let solids = solids(&[]);
    let mut renderer = renderer(&solids, render);
    renderer.advance(&mut sim, &mut [&mut a, &mut b], 1, &Settings::default());
    draw(&sim, &a, &mut renderer, 1.0);
    draw(&sim, &b, &mut renderer, 1.0);
    if near {
        renderer.inject(RenderFault::RevisionNearItsLimit);
    }
    for _ in 0..4 {
        renderer.advance(&mut sim, &mut [&mut a, &mut b], 1, &Settings::default());
        draw(&sim, &a, &mut renderer, 1.0);
    }
    let kept = renderer.blended_work()[2];
    eprintln!("near the limit {near}: {kept} orders kept");
    kept
}

/// A revision that wraps drops every order kept under it, the second view's
/// too; one that does not leaves the second view's to its next frame.
#[test]
fn a_revision_that_wraps_drops_what_was_kept_under_it() {
    assert_eq!(
        [across_the_limit(true, &[]), across_the_limit(false, &[])],
        [1, 2]
    );
}

#[test]
fn seeded_order_kept_across_a_wrap_is_refused() {
    assert_eq!(
        across_the_limit(true, &[RenderFault::BlendedKeptAcrossWrap]),
        2
    );
}

/// A hundred views made, drawn and forgotten: what the producer and the
/// blended phase keep afterwards.
fn retained(faults: &[SolidsFault]) -> (usize, u64) {
    let args = Args {
        count: 10,
        moves: CUBE_MOVES,
    };
    let mut sim = Sim::new::<Panes>(args, 1, Identity::default()).unwrap();
    let solids = solids(faults);
    let mut renderer = renderer(&solids, &[]);
    for id in 0..100 {
        let mut view = view(id);
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        draw(&sim, &view, &mut renderer, 1.0);
        renderer.forget(ViewId(id));
    }
    let kept = (solids.borrow().kept(), renderer.blended_work()[2]);
    eprintln!("after a hundred views, the fits and orders kept: {kept:?}");
    kept
}

#[test]
fn a_forgotten_view_is_released() {
    assert_eq!(retained(&[]), (0, 0));
}

#[test]
fn seeded_fits_kept_are_refused() {
    assert_ne!(retained(&[SolidsFault::FitsKept]).0, 0);
}

#[test]
fn seeded_view_kept_is_refused() {
    let args = Args {
        count: 10,
        moves: CUBE_MOVES,
    };
    let mut sim = Sim::new::<Panes>(args, 1, Identity::default()).unwrap();
    let solids = solids(&[]);
    let mut renderer = renderer(&solids, &[RenderFault::ForgetKeeps]);
    for id in 0..100 {
        let mut view = view(id);
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        draw(&sim, &view, &mut renderer, 1.0);
        renderer.forget(ViewId(id));
    }
    let kept = (solids.borrow().kept(), renderer.blended_work()[2]);
    eprintln!("seeded: after a hundred views, the fits and orders kept: {kept:?}");
    assert_eq!(kept, (100, 100));
}

#[test]
fn deferred_rebuilds_admit_no_endpoints() {
    for n in [8, 64] {
        for moves in [CUBE_MOVES, PANE_MOVES, CAMERA_MOVES] {
            let counts = work(n, moves, &[]);
            assert_eq!(
                counts[0],
                if moves == CUBE_MOVES {
                    0
                } else {
                    2 * u64::from(n)
                }
            );
        }
    }
}
