//! A pointer's pick ray: the session casts it where it admits the pointer, from
//! the camera the view last stepped to, so a press on the beacon's pixels gives
//! the world a ray that meets the beacon and a press beside it one that misses.
//! The beacon's pixels come from a projection written here apart from the ray,
//! which also pins where the browser check samples the beacon on the page.

mod support;

use exact_game_core::math::{tan, Vec3};
use exact_game_core::{InputKind, Lens, PointerPhase, Ray, ViewId};
use exact_game_greybox::*;
use exact_game_session::{At, DeviceEvent, Seed, Session};
use support::*;

/// Where a world point lands on view 0, in points.
fn on_screen(session: &Session, point: Vec3) -> [f64; 2] {
    let (camera, _) = session.view(ViewId(0)).unwrap().camera().unwrap();
    let Lens::Perspective { fov_y, .. } = camera.lens else {
        panic!("the field's lens is a perspective one")
    };
    let pose = camera.pose;
    let local = pose.rotation.inverse().rotate(point - pose.translation);
    let ([w, h], t) = (POINTS, tan(fov_y * 0.5));
    let x = local.x / (-local.z * t * (w / h));
    let y = local.y / (-local.z * t);
    [
        f64::from((x + 1.0) * 0.5 * w),
        f64::from((1.0 - y) * 0.5 * h),
    ]
}

/// The ray the world is given for a press at `at`, in points.
fn ray_at(session: &mut Session, at: [f64; 2]) -> Ray {
    let recording = session.read(|sim| sim.record_inputs()).unwrap();
    let pointer = At {
        view: ViewId(0),
        at,
        origin: [0.0; 2],
        ratio: 1.0,
        phase: PointerPhase::Down,
    };
    session.device(DeviceEvent::Pointer(pointer)).unwrap();
    let queued = session.read(|sim| sim.inputs_queued(0)).unwrap().unwrap();
    drop(recording);
    let mut rays = queued
        .into_iter()
        .filter_map(|(_, event)| match event.kind {
            InputKind::Pointer(pointer) => pointer.ray,
            _ => None,
        });
    rays.next_back().expect("the press carries a ray")
}

/// Whether a ray meets a ball.
fn meets(ray: Ray, centre: Vec3, radius: f64) -> bool {
    let unit = |v: [i32; 3]| v.map(|c| f64::from(c) / 65_536.0);
    let (o, d) = (unit(ray.origin), unit(ray.direction));
    let c = [centre.x, centre.y, centre.z].map(f64::from);
    let to: Vec<f64> = (0..3).map(|i| c[i] - o[i]).collect();
    let along: f64 = (0..3).map(|i| to[i] * d[i]).sum();
    let nearest: f64 = (0..3).map(|i| (to[i] - along * d[i]).powi(2)).sum();
    along > 0.0 && nearest <= radius * radius
}

/// A press on the beacon's centre, and one 60 points to its right.
fn presses(seed: Option<Seed>) -> (bool, bool) {
    let mut session = session(Args::default());
    session.seed = seed;
    run(&mut session, 1);
    let at = on_screen(&session, BEACON_AT);
    let on = meets(ray_at(&mut session, at), BEACON_AT, 0.5);
    let beside = meets(ray_at(&mut session, [at[0] + 60.0, at[1]]), BEACON_AT, 0.5);
    (on, beside)
}

#[test]
fn a_press_on_the_beacon_meets_it_and_one_beside_it_misses() {
    assert_eq!(presses(None), (true, false));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_ray_cast_through_the_rows_upside_down_is_refused() {
    assert_ne!(presses(Some(Seed::RayUpsideDown)), (true, false));
}

/// The beacon's box on view 0, in points, from the camera the view last stepped
/// to: its centre's projection, widened by its radius along the camera's right
/// and up, rounded out to whole points, as `[left, top, width, height]`.
fn beacon_box(session: &Session) -> [u32; 4] {
    let (camera, _) = session.view(ViewId(0)).unwrap().camera().unwrap();
    let [right, up] = [Vec3::X, Vec3::Y].map(|axis| camera.pose.rotation.rotate(axis) * 0.5);
    let at = |point: Vec3| on_screen(session, point);
    let [x, y] = at(BEACON_AT);
    let half = [
        (at(BEACON_AT + right)[0] - x).abs(),
        (y - at(BEACON_AT + up)[1]).abs(),
    ];
    let [left, top] = [(x - half[0]).floor(), (y - half[1]).floor()];
    let [far_x, far_y] = [(x + half[0]).ceil(), (y + half[1]).ceil()];
    [left, top, far_x - left, far_y - top].map(|v| v as u32)
}

/// The page's walk on a field, as the browser check plays it: W from tick 0 to
/// 90, `press` at 91, the glow's rise to tick 133, then D from 133 to 163, which
/// steps the player aside and shows the whole beacon; the beacon's box there and
/// the camera's pose, and the tick.
fn walk_aside(session: &mut Session, press: Option<&str>) -> ([u32; 4], String, u64) {
    key(session, "KeyW", true);
    run(session, 90);
    key(session, "KeyW", false);
    run(session, 1);
    if let Some(code) = press {
        key(session, code, true);
    }
    run(session, 1);
    if let Some(code) = press {
        key(session, code, false);
    }
    run(session, 41);
    key(session, "KeyD", true);
    run(session, 30);
    key(session, "KeyD", false);
    run(session, 1);
    let pose = session.view(ViewId(0)).unwrap().camera().unwrap().0.pose;
    let tick = read(session, |sim| sim.tick().0);
    (beacon_box(session), format!("{pose:?}"), tick)
}

/// Where the browser check (`web/check.mjs`) samples the beacon on the page's
/// canvas (800 by 600 pixels, a pixel a point): its box at tick 164 of the page's
/// walk aside, lit and unlit.
const PAGE_BOX: [u32; 4] = [302, 257, 52, 51];

/// The check compares the beacon lit with it unlit, pixel by pixel, in one box:
/// the field the walk lights and the field Play again starts (a load of the first
/// save), walked by the same keys with nothing pressed at 91, show it there under
/// one camera.
#[test]
fn the_browser_check_samples_the_beacon_where_the_walk_shows_it() {
    let mut session = session(Args::default());
    let first = session.save().unwrap();
    let lit = walk_aside(&mut session, Some("KeyE"));
    assert_eq!(read(&mut session, support::lit), Some(91));
    session.load(&first).unwrap();
    let unlit = walk_aside(&mut session, None);
    assert_eq!(read(&mut session, support::lit), None);
    assert_eq!((lit.0, lit.2), (PAGE_BOX, 164));
    assert_eq!(lit, unlit, "the two fields are seen from one camera");
}
