use exact_game_core::{
    Camera, Game, Identity, Insets, Lens, Present, Read, Registration, Settings, Tick, Transform,
    ViewId, ViewTick, World,
};

use exact_game_camera::{Blend, Follow};
use exact_game_core::{components, data, math::Pose};

use exact_game_drift::sprites;
use exact_game_drift::{Args, Body, Drift, SEED};
use exact_game_post::{Post, ViewPost, Vignette};
use exact_game_session::{Origin, Renderer, Session};
use exact_gpu_device::{
    Command, Format, Frame, PresentTarget, ResourceTable, SampleCount, SurfaceId,
};

use exact_gpu_device::{arena, validate};

#[cfg(debug_assertions)]
#[path = "alloc/counter.rs"]
mod counter;
#[cfg(debug_assertions)]
use std::time::Instant;

const VIEW: ViewId = ViewId(0);
const PORTRAIT: [f32; 2] = [80.0, 100.0];
const LANDSCAPE: [f32; 2] = [100.0, 80.0];
const SCALE: f32 = 2.0;
const NOTCH: Insets = Insets {
    top: 59.0,
    right: 0.0,
    bottom: 34.0,
    left: 0.0,
};
const TURNED: Insets = Insets {
    top: 0.0,
    right: 59.0,
    bottom: 21.0,
    left: 59.0,
};
const UNEVEN: Insets = Insets {
    right: 12.0,
    left: 44.0,
    ..TURNED
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct ViewFacts(Tick, Insets, [u32; 2], f32);
components! { looks: [ViewFacts], }

struct ReadFacts<const OVERLAY: bool>;

thread_local! {
    static PORTRAIT_CALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<const OVERLAY: bool> Game for ReadFacts<OVERLAY> {
    type Args = ();
    fn registration() -> Registration {
        let reg = Registration::new().list(list());
        if OVERLAY {
            reg.list(exact_game_2d::list())
        } else {
            reg
        }
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &exact_game_core::Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(read: &Read, view: &mut ViewTick) {
        if view.size_points().width == PORTRAIT[0] {
            PORTRAIT_CALLBACKS.with(|count| count.set(count.get() + 1));
        }
        let facts = ViewFacts(
            read.tick(),
            view.safe_area(),
            view.size_pixels(),
            view.scale(),
        );
        view.instance("facts").look(facts);
        if OVERLAY {
            use exact_game_2d::Sprite;
            use exact_game_core::math::Vec2;
            view.instance("sprite")
                .look(Sprite::cell(0, Vec2::splat(1.0)));
        }
        view.camera(Camera::new(
            Pose::IDENTITY,
            Lens::orthographic(4.0 + facts.1.top / 64.0),
        ));
    }
}

fn facts_session() -> Session {
    facts_session_with::<false>(|_| {})
}

fn facts_session_with<const OVERLAY: bool>(producers: fn(&mut Renderer)) -> Session {
    let mut session = Session::new(1, 0);
    session
        .make(|| {
            Ok(Origin::of::<ReadFacts<OVERLAY>>(
                Identity::default(),
                data::encode(&()),
                1,
                producers,
            ))
        })
        .unwrap();
    session
}

fn facts(session: &Session) -> ViewFacts {
    facts_of(session, VIEW)
}

fn facts_of(session: &Session, id: ViewId) -> ViewFacts {
    *session
        .view(id)
        .unwrap()
        .looks()
        .instances::<ViewFacts>()
        .next()
        .unwrap()
        .1
}

fn check_tick(session: &mut Session, expected: ViewFacts) -> Result<(), String> {
    session.advance(1)?;
    let actual = facts(session);
    if actual != expected {
        return Err(format!(
            "ViewTick received {actual:?}, expected {expected:?}"
        ));
    }
    Ok(())
}

#[cfg(debug_assertions)]
fn inset_only_resizes<const PIXELS: bool>(
    n: u32,
    visit_all: bool,
    scan_geometry: bool,
) -> Result<(usize, usize, usize, u64), String> {
    const CHANGES: usize = 64;
    const VISITS_PER_TURN: usize = 4;
    const ALLOCATIONS_PER_TURN: usize = 40;
    const BYTES_PER_TURN: usize = 8192;

    // A report looks up its grid once. Catch even the eight-view scan.
    const PIXEL_COMPARISONS_PER_TURN: usize = 8;
    const GEOMETRY_PROBES_PER_TURN: u64 = 2;

    fn id(at: u32) -> ViewId {
        ViewId(u32::MAX - at * 1024)
    }
    fn producers<const PIXELS: bool, const N: u32, const SCAN: bool>(r: &mut Renderer) {
        if PIXELS {
            let grid = exact_game_2d::PixelArt::new([16, 8]).integer_scale([9, 19, 29, 255]);
            r.add(sprites().pixel_art(grid.clone()));
            for at in 0..N {
                grid.attach(r, id(at));
            }
        } else {
            r.add(sprites());
        }
        if SCAN {
            r.inject(exact_game_render_core::RenderFault::ScanGeometryScopes);
        }
    }
    let mut session = match (n, scan_geometry) {
        (8, false) => facts_session_with::<true>(producers::<PIXELS, 8, false>),
        (64, false) => facts_session_with::<true>(producers::<PIXELS, 64, false>),
        (8, true) => facts_session_with::<true>(producers::<PIXELS, 8, true>),
        (64, true) => facts_session_with::<true>(producers::<PIXELS, 64, true>),
        _ => unreachable!(),
    };
    let ids: Vec<_> = (0..n).map(id).collect();
    let last = *ids.last().unwrap();
    for (at, &id) in ids.iter().enumerate() {
        let points = if id == last {
            PORTRAIT
        } else {
            [PORTRAIT[0] + at as f32 + 2.0, PORTRAIT[1]]
        };
        session.attach(id, points, SCALE)?;
    }
    session.advance(1)?;
    for &id in &ids {
        session.frame(id, 1.0)?;
    }
    assert!(session.rest(false));
    let serials: Vec<_> = ids
        .iter()
        .map(|&id| session.view(id).unwrap().looks().serial())
        .collect();
    let target = session.target(last)?;
    let (mut visits, mut comparisons, mut allocated, mut bytes) = (0, 0, 0, 0);
    let mut probes = 0;
    let mut peaks = [0; 4];
    let start = Instant::now();
    for change in 1..=CHANGES {
        let before = session.view_visits();
        let pixel_before = session.pixel_view_comparisons();
        let geometry_before = session.geometry_scope_probes();
        let target_before = session.renderer_target_visits();
        let (result, (turn_allocations, turn_bytes)) = counter::measure_with_bytes(|| {
            session.resize_with_safe_area(
                last,
                PORTRAIT,
                SCALE,
                Insets {
                    top: change as f32,
                    ..Insets::default()
                },
            )?;
            let turn = session.live(change as u64)?;
            if visit_all && change == 1 {
                for &id in &ids {
                    if PIXELS {
                        std::hint::black_box(session.report(id, turn.phase)?);
                    } else {
                        std::hint::black_box(session.wants_frame(id)?);
                    }
                }
            }
            assert_eq!((turn.ticks, turn.phase, turn.draw), (0, 1.0, true));
            let (frame, _) = session.frame(last, turn.phase)?;
            assert!(frame
                .commands
                .iter()
                .any(|c| matches!(c, Command::Draw(..))));
            assert_eq!(
                frame
                    .commands
                    .iter()
                    .any(|c| matches!(c, Command::SetViewport(_))),
                PIXELS
            );
            assert!(session.rest(false));
            Ok::<(), String>(())
        });
        result?;
        assert_eq!(
            session.renderer_target_visits(),
            target_before,
            "insets keep the target"
        );
        let turn_probes = session.geometry_scope_probes() - geometry_before;
        if !(1..=GEOMETRY_PROBES_PER_TURN).contains(&turn_probes) {
            return Err(format!(
                "{n} attached views took {turn_probes} geometry scope probes on turn {change}"
            ));
        }
        probes += turn_probes;
        let turn_visits = session.view_visits() - before;
        let turn_comparisons = session.pixel_view_comparisons() - pixel_before;
        let pixel_limit = if PIXELS {
            PIXEL_COMPARISONS_PER_TURN
        } else {
            0
        };
        if turn_comparisons > pixel_limit {
            return Err(format!(
                "{n} attached views exceeded the pixel lookup bound on turn {change}: {turn_comparisons}"
            ));
        }
        if turn_visits > VISITS_PER_TURN {
            return Err(format!(
                "{n} attached views took {turn_visits} view visits on turn {change}"
            ));
        }
        assert!(
            turn_allocations <= ALLOCATIONS_PER_TURN,
            "turn {change} allocated {turn_allocations} times"
        );
        assert!(
            turn_bytes <= BYTES_PER_TURN,
            "turn {change} allocated {turn_bytes} bytes"
        );
        visits += turn_visits;
        comparisons += turn_comparisons;
        allocated += turn_allocations;
        bytes += turn_bytes;
        for (peak, actual) in
            peaks
                .iter_mut()
                .zip([turn_visits, turn_comparisons, turn_allocations, turn_bytes])
        {
            *peak = (*peak).max(actual);
        }
    }
    eprintln!(
        "{n} attached views, {CHANGES} complete inset turns (pixels {PIXELS}): {visits} view visits, {comparisons} pixel key comparisons, {probes} geometry scope probes, {allocated} host allocations, {bytes} allocated bytes, {:?}; maxima {peaks:?}",
        start.elapsed()
    );
    for (&id, serial) in ids.iter().zip(serials) {
        assert_eq!(
            session.view(id)?.looks().serial(),
            serial + if id == last { CHANGES as u64 } else { 0 }
        );
        assert!(!session.wants_frame(id)?);
    }
    assert_eq!(facts_of(&session, last).1.top, CHANGES as f32);
    assert_eq!(session.target(last)?, target);
    assert!(session.made().commands.is_empty());
    let start = Instant::now();
    let before = session.renderer_target_visits();
    for change in 0..CHANGES {
        let visits = session.renderer_target_visits();
        let old = session.target(last)?;
        let points = [
            PORTRAIT[0] + if change % 2 == 0 { 1.0 } else { 0.0 },
            PORTRAIT[1],
        ];
        session.resize(last, points, SCALE)?;
        assert_ne!(session.target(last)?, old);
        let turn = session.live((CHANGES + change + 1) as u64)?;
        assert_eq!((turn.ticks, turn.draw), (0, true));
        let (frame, _) = session.frame(last, turn.phase)?;
        let depth_textures = frame.commands.iter().filter(|command| {
            matches!(command, Command::CreateTexture(_, desc) if desc.format == exact_gpu_device::Format::Depth32Float)
        }).count();
        assert_eq!(depth_textures, 1, "the resized view has its own new depth");
        assert!(session.rest(false));
        // One seat stamp, one retired attachment size, and one admitted size.
        assert_eq!(session.renderer_target_visits() - visits, 3);
    }
    let elapsed = start.elapsed();
    let target_visits = session.renderer_target_visits() - before;
    eprintln!("{n} distinct targets, {CHANGES} pixel-size turns (pixels {PIXELS}): {target_visits} renderer visits, {elapsed:?}");
    Ok((visits, allocated, bytes, probes))
}

#[cfg(debug_assertions)]
#[test]
fn inset_only_resizes_refresh_only_the_changed_view_at_constant_cost() {
    assert_eq!(
        inset_only_resizes::<false>(8, false, false).unwrap(),
        inset_only_resizes::<false>(64, false, false).unwrap()
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_geometry_scope_scan_exceeds_the_per_turn_bound() {
    for n in [8, 64] {
        let expected = format!("{n} attached views took {n} geometry scope probes on turn 1");
        assert_eq!(
            inset_only_resizes::<false>(n, false, true).unwrap_err(),
            expected
        );
        assert_eq!(
            inset_only_resizes::<true>(n, false, true).unwrap_err(),
            expected
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn pixel_inset_turns_bound_lookup_work_with_eight_or_sixty_four_grids() {
    assert_eq!(
        inset_only_resizes::<true>(8, false, false).unwrap(),
        inset_only_resizes::<true>(64, false, false).unwrap(),
    );
    for n in [8, 64] {
        let refusal = inset_only_resizes::<true>(n, true, false).unwrap_err();
        assert!(
            refusal.contains("exceeded the pixel lookup bound"),
            "{refusal}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_all_view_walk_exceeds_the_resize_bound() {
    for n in [8, 64] {
        let refusal = inset_only_resizes::<false>(n, true, false).unwrap_err();
        assert_eq!(
            refusal,
            format!("{n} attached views took {} view visits on turn 1", n + 4)
        );
        eprintln!("{refusal}");
    }
}

fn check_presented_camera(frame: &Frame, camera: Camera) -> Result<(), &'static str> {
    let first_pass = frame
        .commands
        .iter()
        .position(|command| matches!(command, Command::BeginRenderPass(..)))
        .unwrap();
    let globals = frame.commands[..first_pass]
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::WriteBuffer { bytes, .. } => Some(arena(frame, *bytes).unwrap()),
            _ => None,
        })
        .unwrap();
    let expected = exact_game_render_core::ViewMath::of(&camera, [160, 200]);
    let expected: Vec<_> = expected
        .matrix()
        .iter()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    if globals[..64] == expected {
        Ok(())
    } else {
        Err("the pass uses a different camera")
    }
}

#[test]
fn resting_insets_present_the_final_camera_and_leave_other_views_at_rest() {
    let mut session = facts_session();
    let other = ViewId(7);
    for id in [VIEW, other] {
        session.attach(id, PORTRAIT, SCALE).unwrap();
    }
    session.advance(1).unwrap();
    for id in [VIEW, other] {
        session.frame(id, 1.0).unwrap();
    }
    assert!(session.rest(false));
    let untouched = session.view(other).unwrap().looks().serial();
    let was = session.target(VIEW).unwrap();
    session
        .resize_with_safe_area(VIEW, PORTRAIT, SCALE, NOTCH)
        .unwrap();
    assert_eq!(session.target(VIEW).unwrap(), was);
    assert!(!session.nudged());
    assert!(!session.wants_frame(other).unwrap());
    let camera = Camera::new(Pose::IDENTITY, Lens::orthographic(4.0 + NOTCH.top / 64.0));
    let first = session.live(123_000_000).unwrap();
    assert_eq!(first.ticks, 0);
    assert!(first.draw);
    assert_eq!(first.phase, 1.0);
    let (seeded, _) = session.frame(VIEW, 0.0).unwrap();
    assert_eq!(
        check_presented_camera(&seeded, camera),
        Err("the pass uses a different camera")
    );
    assert!(session.wants_frame(VIEW).unwrap());
    let turn = session.live(123_000_001).unwrap();
    assert_eq!(turn.ticks, 0);
    assert!(turn.draw);
    let (frame, _) = session.frame(VIEW, turn.phase).unwrap();
    check_presented_camera(&frame, camera).unwrap();
    assert!(session.rest(false));
    let idle = session.live(999_000_000).unwrap();
    assert_eq!(idle.ticks, 0);
    assert!(!idle.draw);
    assert!(session.rest(false));
    assert_eq!(session.sim().unwrap().tick(), Tick(1));
    assert_eq!(session.view(other).unwrap().looks().serial(), untouched);
}

struct FollowTarget;

impl Game for FollowTarget {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(world: &mut World, _: &()) {
        world.spawn((Transform(Pose::IDENTITY),));
    }
    fn tick(_: &mut World, _: &exact_game_core::Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(read: &Read, view: &mut ViewTick) {
        let target = read
            .query::<&exact_game_core::WorldPose>()
            .iter()
            .next()
            .unwrap()
            .0;
        view.rig(|| Follow::new(target, Lens::orthographic(4.0)));
    }
}

#[test]
fn a_resting_follow_rig_reframes_at_the_same_tick_after_a_left_inset_change() {
    use exact_game_core::math::Vec2;
    let mut session = Session::new(1, 0);
    session
        .make(|| {
            Ok(Origin::of::<FollowTarget>(
                Identity::default(),
                data::encode(&()),
                1,
                |_| {},
            ))
        })
        .unwrap();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session.advance(1).unwrap();
    session.frame(VIEW, 1.0).unwrap();
    assert!(session.rest(false));
    let view = session.view(VIEW).unwrap();
    assert_eq!(view.camera().unwrap().0.lens.shift(), Vec2::ZERO);
    assert!(!view.rig_moving());

    let safe = Insets {
        left: 20.0,
        ..Insets::default()
    };
    session
        .resize_with_safe_area(VIEW, PORTRAIT, SCALE, safe)
        .unwrap();
    // The safe rectangle's centre is ten points to the right of the view centre.
    let shift = Vec2::new(0.25, 0.0);
    let view = session.view(VIEW).unwrap();
    assert_eq!(view.camera().unwrap().0.lens.shift(), shift);
    assert!(!view.rig_moving());
    let turn = session.live(123_000_000).unwrap();
    assert!(turn.draw);
    assert_eq!(turn.ticks, 0);
    let (frame, _) = session.frame(VIEW, turn.phase).unwrap();
    check_presented_camera(
        &frame,
        Camera::new(Pose::IDENTITY, Lens::orthographic(4.0).with_shift(shift)),
    )
    .unwrap();
    assert!(session.rest(false));
}

#[test]
fn view_tick_receives_default_attach_and_updated_insets() {
    let mut default = facts_session();
    default.attach(VIEW, PORTRAIT, SCALE).unwrap();
    check_tick(
        &mut default,
        ViewFacts(Tick(1), Insets::default(), [160, 200], SCALE),
    )
    .unwrap();

    let mut session = facts_session();
    assert_eq!(
        session
            .attach_with_safe_area(VIEW, PORTRAIT, SCALE, NOTCH)
            .unwrap(),
        [160, 200]
    );
    assert_eq!(
        facts(&session),
        ViewFacts(Tick(0), NOTCH, [160, 200], SCALE)
    );
    check_tick(&mut session, ViewFacts(Tick(1), NOTCH, [160, 200], SCALE)).unwrap();
    assert_eq!(
        session
            .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, TURNED)
            .unwrap(),
        [200, 160]
    );
    check_tick(&mut session, ViewFacts(Tick(2), TURNED, [200, 160], SCALE)).unwrap();

    let target = session.target(VIEW).unwrap();
    session.made();
    session
        .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, UNEVEN)
        .unwrap();
    assert!(!session.nudged());
    assert_eq!(
        facts(&session),
        ViewFacts(Tick(2), UNEVEN, [200, 160], SCALE)
    );
    check_tick(&mut session, ViewFacts(Tick(3), UNEVEN, [200, 160], SCALE)).unwrap();
    assert_eq!(session.target(VIEW).unwrap(), target);
    assert!(session.made().commands.is_empty());

    session.resize(VIEW, PORTRAIT, 1.0).unwrap();
    check_tick(&mut session, ViewFacts(Tick(4), UNEVEN, [80, 100], 1.0)).unwrap();

    let mut rebuilt = facts_session();
    rebuilt
        .attach_with_safe_area(VIEW, PORTRAIT, 1.0, UNEVEN)
        .unwrap();
    rebuilt.advance(4).unwrap();
    assert_eq!(facts(&session), facts(&rebuilt));
}

#[test]
fn seeded_drops_safe_area_on_resize() {
    let mut session = facts_session();
    session
        .attach_with_safe_area(VIEW, PORTRAIT, SCALE, NOTCH)
        .unwrap();
    check_tick(&mut session, ViewFacts(Tick(1), NOTCH, [160, 200], SCALE)).unwrap();
    session
        .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, TURNED)
        .unwrap();
    let target = session.target(VIEW).unwrap();
    session.made();
    session
        .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, Insets::default())
        .unwrap();
    assert_eq!(session.target(VIEW).unwrap(), target);
    assert!(session.made().commands.is_empty());
    let why = check_tick(&mut session, ViewFacts(Tick(2), TURNED, [200, 160], SCALE)).unwrap_err();
    eprintln!("{why}");
    assert!(
        why.contains("right: 0.0, bottom: 0.0, left: 0.0")
            && why.contains("right: 59.0, bottom: 21.0, left: 59.0"),
        "{why}"
    );
}

#[test]
fn invalid_view_facts_leave_the_view_and_target_unchanged() {
    let mut session = facts_session();
    for top in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let invalid = Insets { top, ..NOTCH };
        let refusal = session
            .attach_with_safe_area(VIEW, PORTRAIT, SCALE, invalid)
            .unwrap_err();
        assert_eq!(refusal.code(), "E0134");
        assert!(refusal.sentence.contains("finite") && refusal.sentence.contains("nonnegative"));
        assert!(session.view(VIEW).is_err());
        assert!(session.made().commands.is_empty());
    }
    session
        .attach_with_safe_area(VIEW, PORTRAIT, SCALE, NOTCH)
        .unwrap();
    let target @ PresentTarget::Surface { texture, .. } = session.target(VIEW).unwrap() else {
        panic!("surface target")
    };
    assert_eq!(texture.index, 0);
    for bottom in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let invalid = Insets { bottom, ..TURNED };
        let refusal = session
            .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, invalid)
            .unwrap_err();
        assert_eq!(refusal.code(), "E0134");
        assert!(refusal.sentence.contains("finite") && refusal.sentence.contains("nonnegative"));
    }
    let oversize = session.resize_with_safe_area(VIEW, [9000.0, 10.0], SCALE, TURNED);
    assert_eq!(oversize.unwrap_err().code(), "E0106");
    assert_eq!(session.target(VIEW).unwrap(), target);
    check_tick(&mut session, ViewFacts(Tick(1), NOTCH, [160, 200], SCALE)).unwrap();
    assert!(matches!(
        session.made().commands.as_slice(),
        [Command::CreateTexture(_, _)]
    ));
    session
        .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, TURNED)
        .unwrap();
    let PresentTarget::Surface { texture, .. } = session.target(VIEW).unwrap() else {
        panic!("surface target")
    };
    assert_eq!(texture.index, 1);
}

#[test]
fn detaching_a_view_keeps_other_view_slots_addressable() {
    let mut session = facts_session();
    let last = ViewId(u32::MAX);
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session.attach(last, LANDSCAPE, SCALE).unwrap();
    let target = session.target(last).unwrap();
    assert_eq!(
        session.attach(last, PORTRAIT, SCALE).unwrap_err().code(),
        "E0105"
    );
    session.detach(VIEW).unwrap();
    assert_eq!(session.target(VIEW).unwrap_err().code(), "E0107");
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session
        .resize_with_safe_area(last, LANDSCAPE, SCALE, TURNED)
        .unwrap();
    assert_eq!(session.target(last).unwrap(), target);
    assert_eq!(session.view(last).unwrap().safe_area(), TURNED);
    assert_eq!(session.view(VIEW).unwrap().safe_area(), Insets::default());
}

struct DrawDrift;

impl Game for DrawDrift {
    type Args = Args;

    fn registration() -> Registration {
        Drift::registration().list(exact_game_post::list())
    }
    fn setup(world: &mut World, args: &Args) {
        Drift::setup(world, args);
        let entity = world.query::<&Body>().iter().next().unwrap().0;
        world.insert(entity, Transform(Pose::IDENTITY));
    }
    fn tick(world: &mut World, input: &exact_game_core::Input, args: &Args) {
        Drift::tick(world, input, args);
    }
    fn present(read: &Read, present: &mut Present, settings: &Settings) {
        Drift::present(read, present, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Drift::view(read, view);
        view.post(Vignette {
            strength: 0.25,
            ..Vignette::default()
        });
    }
}

#[derive(Clone, Copy, Debug)]
enum DrawPath {
    Sprites,
    Multisampled,
    Post,
    Lit,
}

impl DrawPath {
    const ALL: [Self; 4] = [Self::Sprites, Self::Multisampled, Self::Post, Self::Lit];

    fn mount(self, format: Format) -> Session {
        let mut session = Session::new(1, 0);
        let producers: fn(&mut Renderer) = match self {
            Self::Post => |renderer| {
                renderer.add(sprites());
                renderer.add(Post::builtins());
            },
            Self::Lit => |renderer| {
                renderer.add(sprites());
                renderer.add(Post::builtins().lit());
                renderer.light(VIEW);
            },
            _ => |renderer| renderer.add(sprites()),
        };
        session
            .make_with_format(
                format,
                || {
                    Ok(Origin::of::<DrawDrift>(
                        Identity::default(),
                        data::encode(&Args {
                            bodies: 4,
                            ..Args::default()
                        }),
                        SEED,
                        producers,
                    ))
                },
                |generation, lifetime| {
                    let make_renderer = if matches!(self, Self::Post | Self::Lit) {
                        Renderer::for_post
                    } else {
                        Renderer::new
                    };
                    let mut renderer = make_renderer(Default::default(), generation, lifetime);
                    if matches!(self, Self::Multisampled | Self::Lit) {
                        renderer.msaa(SampleCount::Four);
                    }
                    renderer
                },
            )
            .unwrap();
        session.attach(VIEW, PORTRAIT, SCALE).unwrap();
        session
    }
}

fn table(generation: u32) -> ResourceTable {
    let mut table = ResourceTable::new(generation, Default::default());
    table.attach(SurfaceId(VIEW.0));
    table
}

/// Checks the presented texture and the pipelines actually selected in its passes.
fn check_format(frame: &Frame, format: Format) -> Result<(), String> {
    let Some(PresentTarget::Surface { texture, .. }) = frame.picture() else {
        return Err("frame has no surface picture".into());
    };
    let descriptors = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::CreateTexture(handle, desc) if handle == texture => Some(desc.format),
            _ => None,
        })
        .collect::<Vec<_>>();
    if descriptors != [format] {
        return Err(format!(
            "presented texture has {descriptors:?}, expected [{format:?}]"
        ));
    }
    let view = frame
        .commands
        .iter()
        .find_map(|command| match command {
            Command::CreateTextureView(view, parent) if parent == texture => Some(*view),
            _ => None,
        })
        .ok_or("no view of the presented texture")?;
    let mut draws_to_picture = false;
    let mut pipelines = 0;
    for command in &frame.commands {
        match command {
            Command::BeginRenderPass(pass) => {
                draws_to_picture = pass
                    .colors
                    .iter()
                    .any(|c| c.view == view || c.resolve == Some(view));
            }
            Command::EndRenderPass => draws_to_picture = false,
            Command::SetPipeline(pipeline) if draws_to_picture => {
                let targets = frame
                    .commands
                    .iter()
                    .find_map(|c| match c {
                        Command::CreateRenderPipeline(handle, desc) if handle == pipeline => {
                            Some(&desc.targets)
                        }
                        _ => None,
                    })
                    .ok_or("no descriptor for the pipeline drawing to the picture")?;
                if targets.len() != 1 || targets[0].format != format {
                    return Err(format!(
                        "pipeline targeting the picture declares {targets:?}, expected {format:?}"
                    ));
                }
                pipelines += 1;
            }
            _ => {}
        }
    }
    if pipelines == 0 {
        return Err("no pipeline drew to the picture".into());
    }
    Ok(())
}

fn shaders(frame: &Frame) -> Vec<&[u8]> {
    frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::CreateShaderModule(_, source, _) => Some(arena(frame, *source).unwrap()),
            _ => None,
        })
        .collect()
}

#[test]
fn target_and_pipelines_use_the_mount_format() {
    for path in DrawPath::ALL {
        let [rgba, bgra] = [Format::Rgba8Unorm, Format::Bgra8Unorm].map(|format| {
            let mut session = path.mount(format);
            let mut device = table(1);
            let (first, _) = session.frame(VIEW, 1.0).unwrap();
            check_format(&first, format).unwrap_or_else(|why| panic!("{path:?}: {why}"));
            device.commit(validate(&first, &device).unwrap());

            session.resize(VIEW, LANDSCAPE, SCALE).unwrap();
            let (resized, _) = session.frame(VIEW, 1.0).unwrap();
            let Some(PresentTarget::Surface { texture, .. }) = resized.picture() else {
                panic!("surface picture")
            };
            assert!(resized.commands.iter().any(|c| matches!(c,
                Command::CreateTexture(handle, desc) if handle == texture && desc.format == format
            )));
            device.commit(validate(&resized, &device).unwrap());

            session.rebuild(2).unwrap();
            let (rebuilt, _) = session.frame(VIEW, 1.0).unwrap();
            check_format(&rebuilt, format).unwrap();
            validate(&rebuilt, &table(2)).unwrap();
            first
        });
        assert!(!shaders(&rgba).is_empty());
        assert_eq!(shaders(&rgba), shaders(&bgra), "{path:?}");
    }
}

#[test]
fn unsupported_formats_are_refused_before_making_a_world() {
    for format in [
        Format::Depth32Float,
        Format::Rgba8UnormSrgb,
        Format::Bgra8UnormSrgb,
        Format::Rgba16Float,
        Format::R8Unorm,
    ] {
        let mut session = Session::new(1, 0);
        let refusal = session
            .make_with_format(
                format,
                || panic!("unsupported format reached the game"),
                |generation, lifetime| Renderer::new(Default::default(), generation, lifetime),
            )
            .unwrap_err();
        assert!(
            refusal.sentence.contains(&format!("{format:?}")),
            "{refusal}"
        );
        assert!(!session.poisoned());
        assert!(session.sim().is_none());
        assert!(session.made().commands.is_empty());
    }
}

#[test]
fn an_aborted_mount_commits_no_format_and_a_mounted_format_stays_fixed() {
    let mut session = Session::new(1, 0);
    let renderer = |generation, lifetime| Renderer::new(Default::default(), generation, lifetime);
    let refusal = session
        .make_with_format(
            Format::Bgra8Unorm,
            || Err(exact_game_session::refusal::world_absent()),
            renderer,
        )
        .unwrap_err();
    assert_eq!(refusal.code(), "E0100");
    assert!(session.sim().is_none());
    assert!(session.made().commands.is_empty());

    session
        .make(|| {
            Ok(Origin::of::<DrawDrift>(
                Identity::default(),
                data::encode(&Args::default()),
                SEED,
                |r| r.add(sprites()),
            ))
        })
        .unwrap();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    let target = session.target(VIEW).unwrap();
    let refusal = session
        .make_with_format(
            Format::Bgra8Unorm,
            || panic!("world already made"),
            renderer,
        )
        .unwrap_err();
    assert_eq!(refusal.code(), "E0102");
    assert!(!session.poisoned());
    assert_eq!(session.target(VIEW).unwrap(), target);
    let (frame, _) = session.frame(VIEW, 1.0).unwrap();
    check_format(&frame, Format::Rgba8Unorm).unwrap();
    validate(&frame, &table(1)).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_made_world_selects_its_mount_format_after_restoring_a_save() {
    let make = || {
        let mut session = Session::new(1, 0);
        session
            .make(|| {
                Ok(Origin::of::<DrawDrift>(
                    Identity::default(),
                    data::encode(&Args::default()),
                    SEED,
                    |r| r.add(sprites()),
                ))
            })
            .unwrap();
        session
    };
    let mut previous = make();
    previous.advance(3).unwrap();
    let saved = previous.save().unwrap();
    let hash = previous.hash().unwrap();
    let mut session = make();
    assert_ne!(session.hash().unwrap(), hash);
    session.load(&saved).unwrap();
    assert_eq!(session.hash().unwrap(), hash);
    assert!(session.made().commands.is_empty());
    session.set_target_format(Format::Depth32Float).unwrap_err();
    session.set_target_format(Format::Bgra8Unorm).unwrap();
    session.set_target_format(Format::Rgba8Unorm).unwrap_err();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    let target = session.target(VIEW).unwrap();
    session.set_target_format(Format::Rgba8Unorm).unwrap_err();
    assert_eq!(session.target(VIEW).unwrap(), target);
    let (frame, _) = session.frame(VIEW, 1.0).unwrap();
    check_format(&frame, Format::Bgra8Unorm).unwrap();
    validate(&frame, &table(1)).unwrap();
    assert_eq!(session.hash().unwrap(), hash);

    session.rebuild(2).unwrap();
    session.set_target_format(Format::Bgra8Unorm).unwrap();
    session.set_target_format(Format::Rgba8Unorm).unwrap_err();
    let (frame, _) = session.frame(VIEW, 1.0).unwrap();
    check_format(&frame, Format::Bgra8Unorm).unwrap();
    validate(&frame, &table(2)).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_first_target_fixes_the_default_format_even_after_detach() {
    let mut session = facts_session();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session.set_target_format(Format::Bgra8Unorm).unwrap_err();
    session.detach(VIEW).unwrap();
    session.rebuild(2).unwrap();
    session.set_target_format(Format::Bgra8Unorm).unwrap_err();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    assert!(matches!(
        session.made().commands.as_slice(),
        [Command::CreateTexture(_, desc)] if desc.format == Format::Rgba8Unorm
    ));
}

#[test]
fn a_producer_callback_cannot_replace_the_explicit_mount_format() {
    let mut session = Session::new(1, 0);
    session
        .make_with_format(
            Format::Bgra8Unorm,
            || {
                Ok(Origin::of::<DrawDrift>(
                    Identity::default(),
                    data::encode(&Args::default()),
                    SEED,
                    |r| {
                        assert_eq!(r.target_format(), Format::Bgra8Unorm);
                        r.set_target_format(Format::Rgba8Unorm).unwrap_err();
                        assert_eq!(r.target_format(), Format::Bgra8Unorm);
                        r.add(sprites());
                    },
                ))
            },
            |generation, lifetime| Renderer::new(Default::default(), generation, lifetime),
        )
        .unwrap();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    let (frame, _) = session.frame(VIEW, 1.0).unwrap();
    check_format(&frame, Format::Bgra8Unorm).unwrap();
    validate(&frame, &table(1)).unwrap();
}

#[test]
fn seeded_hardcodes_rgba8_target() {
    let mut session = DrawPath::Sprites.mount(Format::Bgra8Unorm);
    let (mut frame, _) = session.frame(VIEW, 1.0).unwrap();
    let Some(PresentTarget::Surface { texture, .. }) = frame.picture().cloned() else {
        panic!("surface picture")
    };
    let Ok([desc]) = <[_; 1]>::try_from(
        frame
            .commands
            .iter_mut()
            .filter_map(|c| match c {
                Command::CreateTexture(handle, desc) if *handle == texture => Some(desc),
                _ => None,
            })
            .collect::<Vec<_>>(),
    ) else {
        panic!("one presented texture")
    };
    desc.format = Format::Rgba8Unorm;
    let why = check_format(&frame, Format::Bgra8Unorm).unwrap_err();
    eprintln!("{why}");
    assert_eq!(
        why,
        "presented texture has [Rgba8Unorm], expected [Bgra8Unorm]"
    );
    let refusal = validate(&frame, &table(1)).unwrap_err();
    assert!(
        refusal.reason.contains("pipeline attachment mismatch"),
        "{refusal:?}"
    );
}

/// Each warm frame, with or without one safe-area change, may allocate zero
/// device resources and rebuild zero pipelines. Frame delivery owns its command buffer.
#[cfg(debug_assertions)]
fn warm_frames(
    path: DrawPath,
    format: Format,
    n: u32,
    rebuild: bool,
) -> Result<Vec<usize>, String> {
    let mut session = path.mount(format);
    let mut device = table(1);
    let (warm, _) = session.frame(VIEW, 1.0)?;
    device.commit(validate(&warm, &device).map_err(|why| format!("{why:?}"))?);
    let mut host_allocations = Vec::with_capacity(n as usize);
    let start = Instant::now();
    for at in 0..n {
        let insets = if at % 2 == 0 { NOTCH } else { TURNED };
        session.resize_with_safe_area(VIEW, PORTRAIT, SCALE, insets)?;
        session.advance(1)?;
        if rebuild {
            session.rebuild(at + 2)?;
        }
        let (drawn, allocations) = counter::measure(|| session.frame(VIEW, 1.0));
        host_allocations.push(allocations);
        let (frame, _) = drawn?;
        if frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::CreateRenderPipeline(..)))
        {
            return Err(format!("warm frame {} rebuilt a pipeline", at + 1));
        }
        if frame
            .commands
            .iter()
            .any(|c| exact_gpu_device::create_key(c).is_some())
        {
            return Err(format!("warm frame {} allocated a device resource", at + 1));
        }
        device.commit(validate(&frame, &device).map_err(|why| format!("{why:?}"))?);
    }
    eprintln!(
        "{path:?} {format:?}, {n} warm frames: {} host allocations, 0 device allocations, 0 pipeline rebuilds, {:?}",
        host_allocations.iter().sum::<usize>(),
        start.elapsed()
    );
    Ok(host_allocations)
}

#[cfg(debug_assertions)]
#[test]
fn warm_frames_keep_device_resources_when_only_insets_change() {
    for path in DrawPath::ALL {
        for n in [8, 64] {
            let rgba = warm_frames(path, Format::Rgba8Unorm, n, false).unwrap();
            let bgra = warm_frames(path, Format::Bgra8Unorm, n, false).unwrap();
            assert_eq!(bgra, rgba, "{path:?}, {n} warm frames");
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_per_frame_pipeline_rebuild() {
    let why = warm_frames(DrawPath::Sprites, Format::Bgra8Unorm, 8, true).unwrap_err();
    eprintln!("{why}");
    assert_eq!(why, "warm frame 1 rebuilt a pipeline");
}

fn check_resting_rotation(extra_callback: bool) -> Result<(), &'static str> {
    let mut session = facts_session();
    let other = ViewId(7);
    for id in [VIEW, other] {
        session.attach(id, PORTRAIT, SCALE).unwrap();
    }
    session.advance(1).unwrap();
    for id in [VIEW, other] {
        session.frame(id, 1.0).unwrap();
    }
    assert!(session.rest(false));
    let untouched = session.view(other).unwrap().looks().serial();
    PORTRAIT_CALLBACKS.with(|count| count.set(0));
    let previous_target = session.target(VIEW).unwrap();
    session
        .resize_with_safe_area(VIEW, LANDSCAPE, SCALE, UNEVEN)
        .unwrap();
    assert_ne!(session.target(VIEW).unwrap(), previous_target);
    assert_eq!(
        facts(&session),
        ViewFacts(Tick(1), UNEVEN, [200, 160], SCALE)
    );
    if extra_callback {
        let mut unchanged = exact_game_core::View::new(
            other,
            exact_game_core::Size {
                width: PORTRAIT[0],
                height: PORTRAIT[1],
            },
            SCALE,
        );
        session
            .read(|sim| sim.view(&mut unchanged, &Settings::default()))
            .unwrap();
    }
    let turn = session.live(123_000_000).unwrap();
    assert!(turn.draw);
    assert_eq!((turn.ticks, turn.phase), (0, 1.0));
    let (frame, _) = session.frame(VIEW, turn.phase).unwrap();
    assert!(frame.commands.iter().any(|command| matches!(command,
        Command::CreateTexture(_, desc) if desc.size.width == 200 && desc.size.height == 160
    )));
    assert!(session.rest(false));
    assert!(!session.wants_frame(other).unwrap());
    assert_eq!(session.view(other).unwrap().looks().serial(), untouched);
    PORTRAIT_CALLBACKS.with(|count| {
        (count.get() == 0)
            .then_some(())
            .ok_or("the untouched view callback ran")
    })
}

#[test]
fn resting_rotation_refreshes_only_the_rotated_view_through_the_next_rest() {
    check_resting_rotation(false).unwrap();
    assert_eq!(
        check_resting_rotation(true),
        Err("the untouched view callback ran")
    );
}

struct TickCamera;

impl Game for TickCamera {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &exact_game_core::Input, _: &()) {}
    fn view(read: &Read, view: &mut ViewTick) {
        let mut pose = Pose::IDENTITY;
        pose.translation.x = read.tick().0 as f32;
        view.camera(Camera::new(pose, Lens::orthographic(4.0)));
    }
}

fn tick_camera_session() -> Session {
    let mut session = Session::new(1, 0);
    session
        .make(|| {
            Ok(Origin::of::<TickCamera>(
                Identity::default(),
                vec![],
                1,
                |_| {},
            ))
        })
        .unwrap();
    session
}

fn check_explicit_advance(final_phase: bool) -> Result<(), &'static str> {
    let mut session = tick_camera_session();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session.advance(1).unwrap();
    session.frame(VIEW, 1.0).unwrap();
    assert!(session.rest(false));
    session.advance(1).unwrap();
    let turn = session.live(123_000_000).unwrap();
    assert!(turn.draw);
    assert_eq!(turn.ticks, 0);
    let phase = if final_phase { 1.0 } else { turn.phase };
    let (frame, _) = session.frame(VIEW, phase).unwrap();
    let mut previous = Pose::IDENTITY;
    previous.translation.x = 1.0;
    check_presented_camera(&frame, Camera::new(previous, Lens::orthographic(4.0)))?;
    assert_eq!(phase, 0.0);
    assert!(!session.rest(false));
    Ok(())
}

#[test]
fn an_explicit_advance_leaves_the_new_camera_tick_unsettled() {
    check_explicit_advance(false).unwrap();
    assert_eq!(
        check_explicit_advance(true),
        Err("the pass uses a different camera")
    );
}

#[test]
fn a_phase_zero_frame_wakes_a_settled_view_without_revisiting_its_peer() {
    let mut session = tick_camera_session();
    let other = ViewId(7);
    for id in [VIEW, other] {
        session.attach(id, PORTRAIT, SCALE).unwrap();
    }
    session.advance(2).unwrap();
    for id in [VIEW, other] {
        session.frame(id, 1.0).unwrap();
    }
    assert!(session.rest(false));
    let (frame, _) = session.frame(VIEW, 0.0).unwrap();
    let mut pose = Pose::IDENTITY;
    pose.translation.x = 1.0;
    check_presented_camera(&frame, Camera::new(pose, Lens::orthographic(4.0))).unwrap();
    assert!(session.wants_frame(VIEW).unwrap());
    assert!(!session.wants_frame(other).unwrap());
    let turn = session.live(123_000_000).unwrap();
    assert!(turn.draw, "the phase-zero frame owes a redraw");
    assert_eq!((turn.ticks, turn.phase), (0, 1.0));
    assert!(!session.rest(false));
    let (frame, _) = session.frame(VIEW, turn.phase).unwrap();
    pose.translation.x = 2.0;
    check_presented_camera(&frame, Camera::new(pose, Lens::orthographic(4.0))).unwrap();
    assert!(session.rest(false));
    assert!(!session.live(123_000_001).unwrap().draw);
}

struct BlendTarget<const EXTRA_STEP: bool = false>;

impl<const EXTRA_STEP: bool> Game for BlendTarget<EXTRA_STEP> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(world: &mut World, args: &()) {
        FollowTarget::setup(world, args);
    }
    fn tick(_: &mut World, _: &exact_game_core::Input, _: &()) {}
    fn view(read: &Read, view: &mut ViewTick) {
        let target = read
            .query::<&exact_game_core::WorldPose>()
            .iter()
            .next()
            .unwrap()
            .0;
        let follow = || Follow::new(target, Lens::orthographic(4.0));
        view.rig(|| {
            Blend::between(
                follow(),
                follow().offset(exact_game_core::math::Vec3::new(4.0, 0.0, 0.0)),
                4,
                exact_game_core::Curve::Linear,
            )
        });
        if EXTRA_STEP && view.safe_area().left == 8.0 {
            use exact_game_core::{Rect, Rig, RigTick};
            let size = view.size_points();
            let at = RigTick::new(
                read.tick(),
                size,
                Rect {
                    x: 8.0,
                    y: 0.0,
                    width: size.width - 8.0,
                    height: size.height,
                },
                Settings::default(),
            );
            let shot = view.rig::<Blend>(|| unreachable!()).step(read, &at);
            view.camera(shot.camera);
        }
    }
}

fn blend_session<const EXTRA_STEP: bool>() -> Session {
    let mut session = Session::new(1, 0);
    session
        .make(|| {
            Ok(Origin::of::<BlendTarget<EXTRA_STEP>>(
                Identity::default(),
                vec![],
                1,
                |_| {},
            ))
        })
        .unwrap();
    session.attach(VIEW, PORTRAIT, SCALE).unwrap();
    session
}

fn check_blend_elapsed<const EXTRA_STEP: bool>() -> Result<(), &'static str> {
    let mut session = blend_session::<EXTRA_STEP>();
    let camera = |session: &Session| *session.view(VIEW).unwrap().camera().unwrap().0;
    assert_eq!(camera(&session).pose.translation.x, 1.0);
    for (points, left) in [
        (PORTRAIT, 8.0),
        (LANDSCAPE, 10.0),
        (PORTRAIT, 16.0),
        (LANDSCAPE, 20.0),
    ] {
        let safe = Insets {
            left,
            ..Insets::default()
        };
        session
            .resize_with_safe_area(VIEW, points, SCALE, safe)
            .unwrap();
        assert_eq!(session.sim().unwrap().tick(), Tick(0));
        if camera(&session).pose.translation.x != 1.0 {
            return Err("geometry consumed blend time");
        }
        assert!((camera(&session).lens.shift().x - left / points[0]).abs() < 1e-6);
        assert!(session.view(VIEW).unwrap().rig_moving());
    }
    for elapsed in 2..=4 {
        session.advance(1).unwrap();
        assert_eq!(camera(&session).pose.translation.x, elapsed as f32);
        assert_eq!(session.view(VIEW).unwrap().rig_moving(), elapsed < 4);
    }
    Ok(())
}

#[test]
fn repeated_insets_and_sizes_leave_four_tick_blend_elapsed_unchanged() {
    check_blend_elapsed::<false>().unwrap();
    assert_eq!(
        check_blend_elapsed::<true>(),
        Err("geometry consumed blend time")
    );
}

#[test]
fn same_tick_insets_preserve_the_previous_tick_for_fractional_draws() {
    let mut session = blend_session::<false>();
    session.advance(1).unwrap();
    let (frame, _) = session.frame(VIEW, 0.5).unwrap();
    let mut pose = Pose::IDENTITY;
    pose.translation.x = 1.5;
    check_presented_camera(&frame, Camera::new(pose, Lens::orthographic(4.0))).unwrap();
    session
        .resize_with_safe_area(
            VIEW,
            PORTRAIT,
            SCALE,
            Insets {
                left: 20.0,
                ..Insets::default()
            },
        )
        .unwrap();
    let (now, before) = session.view(VIEW).unwrap().camera().unwrap();
    assert_eq!(now.pose.translation.x, 2.0);
    assert_eq!(before.unwrap().pose.translation.x, 1.0);
    let lens = Lens::orthographic(4.0).with_shift(exact_game_core::math::Vec2::new(0.125, 0.0));
    let (frame, _) = session.frame(VIEW, 0.5).unwrap();
    check_presented_camera(&frame, Camera::new(pose, lens)).unwrap();
}

#[test]
fn collapsing_the_safe_rect_holds_the_current_blend_shot() {
    let mut session = blend_session::<false>();
    session.advance(1).unwrap();
    session
        .resize_with_safe_area(
            VIEW,
            PORTRAIT,
            SCALE,
            Insets {
                left: PORTRAIT[0],
                ..Insets::default()
            },
        )
        .unwrap();
    assert_eq!(session.sim().unwrap().tick(), Tick(1));
    let (now, _) = session.view(VIEW).unwrap().camera().unwrap();
    assert_eq!(now.pose.translation.x, 2.0);
    // The held camera does not move; reopening recomputes the blend's motion.
    assert!(!session.view(VIEW).unwrap().rig_moving());
    session
        .resize_with_safe_area(VIEW, PORTRAIT, SCALE, Insets::default())
        .unwrap();
    assert!(session.view(VIEW).unwrap().rig_moving());
    assert_eq!(
        session
            .view(VIEW)
            .unwrap()
            .camera()
            .unwrap()
            .0
            .pose
            .translation
            .x,
        2.0
    );
    session.advance(1).unwrap();
    assert_eq!(
        session
            .view(VIEW)
            .unwrap()
            .camera()
            .unwrap()
            .0
            .pose
            .translation
            .x,
        3.0
    );
}

#[path = "mount/view_retirement.rs"]
mod view_retirement;

#[cfg(not(target_arch = "wasm32"))]
#[path = "mount/timed.rs"]
mod timed;
