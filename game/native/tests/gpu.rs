//! The native host's checks drawn on this machine's GPU with no window (items 2,
//! 3, 7 and 8 of its acceptance). Where the machine has no adapter, each test says
//! it is not run, by name. Each `seeded_` test is a failure a check refuses.
#![cfg(not(target_arch = "wasm32"))]
mod bundle;
mod common;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "../examples/support/wharf_keys.rs"]
mod keys;
mod pictures;

use common::*;
use exact_game_core::Game;
use exact_game_native::{
    held, Command, Display, Event, Executor, Gpu, Next, Options, Screen, Seed, Shown, Wgpu, World,
    VIEW,
};
use exact_gpu_device::Frame;
use pictures::{differs, the_references, Differs};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Check = Result<(), String>;

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let error = check.expect_err("the seeded failure was not refused");
    assert!(error.contains(why), "refused for another reason: {error}");
}

/// The tolerance, stated before the run: for each sprite colour, the pixels read
/// back are within 2 % of the pixels the report gives it, plus half its
/// rectangles' perimeter, plus 8.
fn agrees(picture: &[u8], drawn: &held::Drawn, colours: &[[u8; 4]]) -> Check {
    let [width, height] = drawn.report.pixels;
    ensure!(
        picture.len() == (width * height * 4) as usize,
        "the picture is not the view's size {width}x{height}"
    );
    let mut counts = BTreeMap::new();
    for pixel in picture.chunks_exact(4) {
        *counts
            .entry([pixel[0], pixel[1], pixel[2], pixel[3]])
            .or_insert(0i64) += 1;
    }
    let areas = common::areas(&drawn.report);
    let mut seen = 0;
    for colour in colours {
        let (reported, perimeter) = areas.get(colour).map_or((0, 0.0), |(p, q)| (*p as i64, *q));
        let read = counts.get(colour).copied().unwrap_or(0);
        let band = 0.02 * reported as f32 + perimeter / 2.0 + 8.0;
        let within = ((read - reported).abs() as f32) <= band;
        ensure!(
            within,
            "colour {colour:?}: {read} pixels drawn, the report gives {reported} (band {band})"
        );
        seen += i64::from(reported > 0);
    }
    ensure!(seen >= 1, "the report shows {seen} of the sprite colours");
    Ok(())
}

#[test]
fn two_pictures_that_differ_are_counted_and_placed() {
    let size = [5, 4];
    let reference: Vec<u8> = (0..5 * 4 * 4).map(|b| b as u8).collect();
    assert_eq!(differs(&reference, &reference, size), Ok(None));
    the_references("the same picture", &reference, &reference, size).unwrap();
    let mut metal = reference.clone();
    // Pixels (3, 1), (1, 2) and (4, 3): one channel off by 1, by 7 and by 100.
    for (x, y, channel, by) in [(3, 1, 0, 1), (1, 2, 2, 7), (4, 3, 3, 100)] {
        let at = (y * 5 + x) * 4 + channel;
        metal[at] = metal[at].wrapping_add(by);
    }
    let first = ([3, 1], [33, 33, 34, 35], [32, 33, 34, 35]);
    let wanted = Differs {
        pixels: 3,
        largest: 100,
        within: [1, 1, 4, 3],
        first,
    };
    assert_eq!(differs(&metal, &reference, size), Ok(Some(wanted)));
    let refusal = the_references("a picture", &metal, &reference, size).unwrap_err();
    assert!(
        refusal.contains("3 of 20 pixels differ, by at most 100")
            && refusal.contains("x 1..=4 and y 1..=3")
            && refusal.contains("the first at (3, 1)"),
        "{refusal}"
    );
    let refusal = differs(&metal[4..], &reference, size).unwrap_err();
    assert!(refusal.contains("76 and 80 bytes"), "{refusal}");
}

/// An executor these checks run on, and how a game's start is given what it
/// needs there: on one that compiles no source, the game's shader bundle.
trait Tested: Executor<Screen: Lose> {
    fn drift(args: DriftArgs) -> Options<exact_game_web_fixture::Drift>;
    fn lantern() -> Options<exact_game_lantern_field::LanternField>;
    /// Drift's bundle, for a world a check makes itself.
    fn drift_bundle() -> Option<Vec<u8>>;
}

/// The trouble a check makes a device's display meet before a present.
trait Lose: Screen + Sized {
    fn trouble(gpu: &mut Gpu<Self>, trouble: Trouble) -> Check;
}

impl Lose for exact_gpu_wgpu::WgpuDevice {
    fn trouble(gpu: &mut Gpu<Self>, trouble: Trouble) -> Check {
        match trouble {
            Trouble::Loss => gpu.device().simulate_loss(),
            Trouble::LossFailingOnce => {
                gpu.lose_physically();
                #[cfg(debug_assertions)]
                gpu.device().fail_recovery_once();
            }
            Trouble::CommandBufferFails => {
                return Err(
                    "a command buffer is failed on the Metal executor; fix: run it there".into(),
                )
            }
            Trouble::Nothing => {}
        }
        Ok(())
    }
}

impl Tested for Wgpu {
    fn drift(args: DriftArgs) -> Options<exact_game_web_fixture::Drift> {
        drift(args)
    }
    fn drift_bundle() -> Option<Vec<u8>> {
        None
    }
    fn lantern() -> Options<exact_game_lantern_field::LanternField> {
        lantern()
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod on_native {
    use super::*;
    #[cfg(target_os = "macos")]
    use exact_game_native::metal::{Metal as Native, MetalScreen};
    #[cfg(target_os = "linux")]
    use exact_game_native::vulkan::{Vulkan as Native, VulkanScreen};
    use std::sync::OnceLock;

    #[cfg(target_os = "linux")]
    impl Lose for VulkanScreen {
        fn trouble(gpu: &mut Gpu<Self>, trouble: Trouble) -> Check {
            match trouble {
                Trouble::Loss => gpu.device().simulate_loss(),
                Trouble::Nothing => (),
                _ => return Err("this fault belongs to another executor".into()),
            }
            Ok(())
        }
    }

    #[cfg(target_os = "macos")]
    impl Lose for MetalScreen {
        fn trouble(gpu: &mut Gpu<Self>, trouble: Trouble) -> Check {
            match trouble {
                Trouble::Loss => gpu.device().simulate_loss(),
                Trouble::LossFailingOnce => {
                    return Err("a forced recovery failure is wgpu's; fix: run it there".into())
                }
                #[cfg(debug_assertions)]
                Trouble::CommandBufferFails => gpu.device().device_mut().fail_next_command_buffer(),
                #[cfg(not(debug_assertions))]
                Trouble::CommandBufferFails => {
                    return Err(
                        "a command buffer is failed in a development build; fix: run it there"
                            .into(),
                    )
                }
                Trouble::Nothing => {}
            }
            Ok(())
        }
    }

    fn drift_bundle() -> &'static [u8] {
        static BUNDLE: OnceLock<Vec<u8>> = OnceLock::new();
        BUNDLE.get_or_init(|| {
            super::bundle::bundle(&drift(DriftArgs::default()), drift_producers, 60, "drift")
        })
    }

    impl Tested for Native {
        fn drift(args: DriftArgs) -> Options<exact_game_web_fixture::Drift> {
            let options = drift(args);
            let start = options.start.shaders(drift_bundle().to_vec());
            Options { start, ..options }
        }
        fn drift_bundle() -> Option<Vec<u8>> {
            Some(drift_bundle().to_vec())
        }
        fn lantern() -> Options<exact_game_lantern_field::LanternField> {
            static BUNDLE: OnceLock<Vec<u8>> = OnceLock::new();
            let producers: fn(&mut exact_game_native::Renderer) =
                |r| r.add(exact_game_lantern_field::sprites());
            let bundle =
                BUNDLE.get_or_init(|| super::bundle::bundle(&lantern(), producers, 60, "lantern"));
            let options = lantern();
            let start = options.start.shaders(bundle.clone());
            Options { start, ..options }
        }
    }
}

/// Runs a held command, then writes its screenshot, and reads both back.
fn picture<E: Executor, G: Game>(
    options: &Options<G>,
    command: &Command,
    colours: &[[u8; 4]],
) -> Result<held::Drawn, String> {
    let (mut world, drawn) = held::run_with::<E, G>(options, command)?;
    held::write(command, &mut world, &drawn)?;
    let picture = drawn.picture.clone().ok_or("no picture was read back")?;
    agrees(&picture, &drawn, colours)?;
    let (size, shot) = unpng(&std::fs::read(command.screenshot.as_ref().unwrap()).unwrap());
    ensure!(
        size == drawn.report.pixels && shot == picture,
        "the screenshot is not the picture"
    );
    Ok(drawn)
}

fn drift_picture<E: Tested>(seed: Option<Seed>) -> Check {
    let screenshot = Some(scratch(&format!("drift-{seed:?}.png")));
    let command = Command {
        screenshot,
        size: Some([272.0, 272.0]),
        scale: Some(2.0),
        seed,
        ..held(60)
    };
    picture::<E, _>(
        &E::drift(DriftArgs::default()),
        &command,
        &exact_game_drift::COLOURS,
    )
    .map(drop)
}

#[test]
fn seeded_held_shader_refusal_points_into_the_producers_own_wgsl() {
    use exact_game_render_core::*;

    struct Ripples;
    impl Producer for Ripples {
        fn register(&mut self, r: &mut Registrar<'_>) {
            r.name("device lost overlay\r\nrain-ripples");
            r.displayed_tick();
            r.shader(
                "@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.0); }
@fragment fn f() -> @location(0) vec4f {
    /*水🌊*/ let active = true;
    return vec4f(0.0);
}",
            );
            r.pipeline(Pipeline::new(Role::Color, "v", &[]).fragment("f"));
        }
        fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
        fn draw(&self, _: Role, _: &mut Pass<'_>) {}
        fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
    }

    if !adapter("seeded_held_shader_refusal_points_into_the_producers_own_wgsl") {
        return;
    }
    let mut options = drift(DriftArgs::default());
    options.start = options.start.producers(|renderer| {
        drift_producers(renderer);
        renderer.add(Ripples);
    });
    let command = Command {
        report: Some("report.json".into()),
        ..held(1)
    };
    let Err(reason) = held::run(&options, &command) else {
        panic!("held accepted a reserved identifier");
    };
    let summary = reason.lines().last().unwrap();
    for detail in [
        "the device refuses command",
        r"device lost overlay\r\nrain-ripples:3:16",
        "active",
        "reserved",
        "fix:",
    ] {
        assert!(summary.contains(detail), "{reason}");
    }
    assert!(!reason.contains("descriptor"), "{reason}");
}

/// The report's painter bounds a layer's depth as the GPU does: a look on the near
/// plane stays on it, tied with the layers above, and every layer ties on the far one.
#[test]
fn the_report_paints_a_layer_on_a_plane_where_the_gpu_draws_it() {
    for layer in [1, 5, 127, 200] {
        assert_eq!(depth_2d(1.0, layer), 1.0, "layer {layer} on the near plane");
        assert_eq!(depth_2d(0.0, layer), 0.0, "layer {layer} on the far plane");
        assert!(depth_2d(0.5, layer) > depth_2d(0.5, layer - 1).min(0.5));
    }
    assert!(
        depth_2d(1.0, -1) < 1.0,
        "a negative layer leaves the near plane"
    );
    assert!(
        depth_2d(1.5, 1) > 1.5,
        "a look past the near plane stays past it"
    );
}

#[test]
fn two_the_fixtures_picture_is_its_report_and_the_screenshot_is_that_picture() {
    if adapter("two_the_fixtures_picture_is_its_report_and_the_screenshot_is_that_picture") {
        two::<Wgpu>().unwrap();
    }
}

/// Drift's and Lantern Field's pictures; returns Lantern Field's.
fn two<E: Tested>() -> Result<Vec<u8>, String> {
    drift_picture::<E>(None)?;
    let screenshot = Some(scratch("lantern.png"));
    let colours = [
        [90, 170, 220, 255],
        [255, 205, 75, 255],
        [65, 58, 72, 255],
        [205, 190, 215, 255],
    ];
    let command = Command {
        screenshot,
        ..held(600)
    };
    let drawn = picture::<E, _>(&E::lantern(), &command, &colours)?;
    ensure!(
        drawn.hash == LANTERN_PIN,
        "Lantern Field's hash is {}",
        drawn.hash
    );
    drawn.picture.ok_or_else(|| "no picture".into())
}

#[cfg(debug_assertions)]
#[test]
fn seeded_two_a_target_made_in_points_is_refused() {
    if adapter("seeded_two_a_target_made_in_points_is_refused") {
        drift_picture::<Wgpu>(Some(Seed::TargetInPoints)).unwrap_err();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_two_a_screenshot_upside_down_is_refused() {
    if adapter("seeded_two_a_screenshot_upside_down_is_refused") {
        refused(
            drift_picture::<Wgpu>(Some(Seed::ScreenshotFlipped)),
            "not the picture",
        );
    }
}

// 3. Pictures repeat; 7. the picture follows a resize and a scale change.

const SCRIPT: &str = "0 draw 0.5
10 key KeyD down
20 pointer 100 80 down
22 pointer 100 80 up
25 key KeyD up
30 size 400x300 1
30 draw 0.25
40 size 400x300 2
45 draw 0.75
";

fn repeats<E: Tested>(seed: Option<Seed>) -> Check {
    let input = scratch("repeat.txt");
    std::fs::write(&input, SCRIPT).unwrap();
    let mut runs = vec![];
    for run in 0..2 {
        let screenshot = scratch(&format!("repeat-{run}-{seed:?}.png"));
        let command = Command {
            input: Some(input.clone()),
            screenshot: Some(screenshot.clone()),
            seed,
            ..held(60)
        };
        let drawn = picture::<E, _>(
            &E::drift(DriftArgs::default()),
            &command,
            &exact_game_drift::COLOURS,
        )?;
        ensure!(
            drawn.report.pixels == [800, 600],
            "after the script the view is {:?} pixels",
            drawn.report.pixels
        );
        runs.push((drawn.frames, std::fs::read(screenshot).unwrap()));
    }
    ensure!(
        runs[0].0 == runs[1].0,
        "two runs of one script drew different frames: {:?} and {:?}",
        runs[0].0,
        runs[1].0
    );
    ensure!(
        runs[0].1 == runs[1].1,
        "two runs of one script wrote different screenshots"
    );
    Ok(())
}

#[test]
fn three_two_held_runs_of_one_script_draw_the_same_frames_and_screenshots() {
    if adapter("three_two_held_runs_of_one_script_draw_the_same_frames_and_screenshots") {
        repeats::<Wgpu>(None).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_three_a_phase_from_the_wall_clock_is_refused() {
    if adapter("seeded_three_a_phase_from_the_wall_clock_is_refused") {
        refused(repeats::<Wgpu>(Some(Seed::WallPhase)), "different frames");
    }
}

// 8. Loss and recovery; a lost surface; a recovery that fails once.

/// What goes wrong at the next present.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trouble {
    Nothing,
    /// The device is lost, as a test can lose it.
    Loss,
    /// The device is lost as a driver loses it, and the first recovery fails.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    LossFailingOnce,
    /// The GPU cannot run the frame's command buffer, and the device is lost.
    #[cfg_attr(not(all(target_os = "macos", debug_assertions)), allow(dead_code))]
    CommandBufferFails,
}

/// The GPU display, with every presented picture read back and trouble on request.
struct Lossy<D: Screen = exact_gpu_wgpu::WgpuDevice> {
    gpu: Gpu<D>,
    trouble: Arc<Mutex<Trouble>>,
    pictures: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl<D: Screen + Lose> Display for Lossy<D> {
    fn compiles_source(&self) -> bool {
        self.gpu.compiles_source()
    }
    fn register_shaders(&mut self, manifest: &[u8]) -> Result<(), String> {
        self.gpu.register_shaders(manifest)
    }
    fn show(&mut self, frame: Frame, _: bool) -> Result<Shown, String> {
        let presents = frame
            .commands
            .iter()
            .any(|c| matches!(c, exact_gpu_device::Command::Present { .. }));
        let mut trouble = self.trouble.lock().unwrap();
        let trouble = match presents {
            true => std::mem::replace(&mut *trouble, Trouble::Nothing),
            false => Trouble::Nothing,
        };
        D::trouble(&mut self.gpu, trouble)?;
        let shown = self.gpu.show(frame, true)?;
        match shown {
            Shown::Done(Some(picture)) => {
                self.pictures.lock().unwrap().push(picture);
                Ok(Shown::Done(None))
            }
            shown => Ok(shown),
        }
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        self.gpu.resize(pixels)
    }
    fn paced(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        self.gpu.describe()
    }
}

fn loss<E: Tested>(trouble: Trouble, seed: Option<Seed>) -> Check {
    let options = E::drift(DriftArgs {
        rest: true,
        ..DriftArgs::default()
    });
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    let (cause, pictures) = (
        Arc::new(Mutex::new(Trouble::Nothing)),
        Arc::new(Mutex::new(vec![])),
    );
    let mut gpu = E::offscreen([544, 544])?;
    gpu.seed = seed;
    let display = Lossy {
        gpu,
        trouble: cause.clone(),
        pictures: pictures.clone(),
    };
    let mut world = World::new(session, options.bindings, Box::new(display))?.seeded(seed);
    world.shaders(E::drift_bundle().as_deref())?;
    let (mut now, step) = (Duration::ZERO, Duration::from_nanos(16_666_667));
    let mut settle = |world: &mut World| -> Check {
        for _ in 0..60 {
            now += step;
            if world.turn(now)? == Next::Wait {
                return Ok(());
            }
        }
        Err("the world did not come to rest".into())
    };
    settle(&mut world)?;
    let before = pictures
        .lock()
        .unwrap()
        .last()
        .cloned()
        .ok_or("nothing was drawn")?;
    *cause.lock().unwrap() = trouble;
    world.apply(Event::Size([544, 544], 1.0))?;
    let drawn = pictures.lock().unwrap().len();
    settle(&mut world)?;
    let after = pictures.lock().unwrap();
    ensure!(
        after.len() > drawn,
        "no picture returned after the {trouble:?}"
    );
    ensure!(
        after.last() == Some(&before),
        "the picture after the {trouble:?} differs from the one before"
    );
    Ok(())
}

#[test]
fn eight_a_lost_device_recovers_and_draws_the_same_picture() {
    if adapter("eight_a_lost_device_recovers_and_draws_the_same_picture") {
        loss::<Wgpu>(Trouble::Loss, None).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_eight_a_recovery_without_a_rebuild_is_refused() {
    if adapter("seeded_eight_a_recovery_without_a_rebuild_is_refused") {
        refused(
            loss::<Wgpu>(Trouble::Loss, Some(Seed::RebuildSkipped)),
            "stale generation",
        );
    }
}

/// A forced recovery failure is a development build's alone.
#[cfg(debug_assertions)]
#[test]
fn a_recovery_that_fails_once_is_tried_again_and_draws_the_same_picture() {
    let test = "a_recovery_that_fails_once_is_tried_again_and_draws_the_same_picture";
    if adapter(test) {
        loss::<Wgpu>(Trouble::LossFailingOnce, None).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_recovery_that_gives_up_at_its_first_failure_is_refused() {
    if adapter("seeded_a_recovery_that_gives_up_at_its_first_failure_is_refused") {
        refused(
            loss::<Wgpu>(Trouble::LossFailingOnce, Some(Seed::RecoveryGivesUp)),
            "forced recovery failure",
        );
    }
}

// A device lost at a wait for the display, before the turn reads input, is
// recovered by the turn's draw, and the picture after it is the one an unbroken
// run shows at the same time, shown once.

/// Each picture shown, and when.
type Pictures = Vec<(Duration, Vec<u8>)>;

/// The GPU display, read back at every present, whose device is lost at the
/// `lose_at`-th acquire.
struct AtAcquire<D: Screen = exact_gpu_wgpu::WgpuDevice> {
    gpu: Gpu<D>,
    lose_at: u32,
    now: Now,
    pictures: Arc<Mutex<Pictures>>,
}

impl<D: Screen + Lose> Display for AtAcquire<D> {
    fn compiles_source(&self) -> bool {
        self.gpu.compiles_source()
    }
    fn register_shaders(&mut self, manifest: &[u8]) -> Result<(), String> {
        self.gpu.register_shaders(manifest)
    }
    fn show(&mut self, frame: Frame, _: bool) -> Result<Shown, String> {
        match self.gpu.show(frame, true)? {
            Shown::Done(Some(picture)) => {
                let now = *self.now.lock().unwrap();
                self.pictures.lock().unwrap().push((now, picture));
                Ok(Shown::Done(None))
            }
            shown => Ok(shown),
        }
    }
    fn ready(&mut self) -> Result<bool, String> {
        self.gpu.ready()
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        self.gpu.resize(pixels)
    }
    fn paced(&self) -> bool {
        false
    }
    fn acquire(&mut self) -> Result<exact_gpu_wgpu::Presented, String> {
        self.lose_at = self.lose_at.saturating_sub(1);
        if self.lose_at == 1 {
            D::trouble(&mut self.gpu, Trouble::Loss)?;
        }
        self.gpu.acquire()
    }
    fn release(&mut self) -> Result<(), String> {
        self.gpu.release()
    }
    fn configured(&self) -> u64 {
        self.gpu.configured()
    }
    fn describe(&self) -> String {
        self.gpu.describe()
    }
}

/// The pictures a world shows in 0.4 s at 50 frames a second, its device lost
/// at the `lose_at`-th acquire (none at 0).
fn pictures<E: Tested>(rest: bool, lose_at: u32, seed: Option<Seed>) -> Result<Pictures, String> {
    let options = E::drift(DriftArgs {
        rest,
        ..DriftArgs::default()
    });
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    let time = Simulated::new(Duration::from_millis(400), vec![]);
    let mut gpu = E::offscreen([544, 544])?;
    gpu.seed = seed;
    let pictures = Arc::new(Mutex::new(vec![]));
    let display = AtAcquire {
        gpu,
        lose_at: lose_at + 1,
        now: time.now.clone(),
        pictures: pictures.clone(),
    };
    let mut world = World::new(session, options.bindings, Box::new(display))?.seeded(seed);
    world.shaders(E::drift_bundle().as_deref())?;
    world.apply(Event::Period(Duration::from_millis(20)))?;
    world.session.advance(1)?;
    let (_events, rx) = std::sync::mpsc::channel();
    match world.run_by(rx, time) {
        exact_game_native::Note::Closed(_) => {}
        note => return Err(format!("the world ended with {note:?}")),
    }
    let pictures = std::mem::take(&mut *pictures.lock().unwrap());
    Ok(pictures)
}

/// At rest, the run lost shows its first picture and the same repaint, once;
/// moving, it shows the unbroken run's pictures at the same times, less the one
/// its recovering turn did not show.
fn lost_at_acquire<E: Tested>(rest: bool, seed: Option<Seed>) -> Check {
    let unbroken = pictures::<E>(rest, 0, seed)?;
    let lost = pictures::<E>(rest, [6, 2][usize::from(rest)], seed)?;
    let (shown, want) = (lost.len(), [unbroken.len() - 1, 2][usize::from(rest)]);
    ensure!(
        shown == want,
        "the run whose device was lost at an acquire showed {shown} pictures, not {want}"
    );
    for (at, picture) in &lost {
        let same = match rest {
            true => Some(&unbroken[0]),
            false => unbroken.iter().find(|u| u.0 == *at),
        };
        ensure!(
            same.is_some_and(|u| u.1 == *picture),
            "the picture shown at {at:?} after the device was lost differs from the unbroken run's"
        );
    }
    Ok(())
}

#[test]
fn a_device_lost_at_the_acquire_draws_the_same_picture_once() {
    if adapter("a_device_lost_at_the_acquire_draws_the_same_picture_once") {
        lost_at_acquire::<Wgpu>(true, None).unwrap();
        lost_at_acquire::<Wgpu>(false, None).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_device_lost_at_the_acquire_that_stops_the_world_or_skips_the_rebuild_is_refused() {
    let test =
        "seeded_a_device_lost_at_the_acquire_that_stops_the_world_or_skips_the_rebuild_is_refused";
    if adapter(test) {
        let seed = Some(Seed::AcquireLossStops);
        refused(lost_at_acquire::<Wgpu>(true, seed), "the device is lost");
        refused(lost_at_acquire::<Wgpu>(false, seed), "the device is lost");
        let seed = Some(Seed::RebuildSkipped);
        refused(lost_at_acquire::<Wgpu>(true, seed), "stale generation");
    }
}

// 15 (of the fixes). Only a missing adapter skips a GPU test.

#[test]
fn a_device_that_cannot_be_made_where_an_adapter_is_fails_rather_than_skips() {
    let test = "a_device_that_cannot_be_made_where_an_adapter_is_fails_rather_than_skips";
    if gpu_adapter().is_none() {
        return eprintln!("NOT RUN: {test}: this machine has no adapter");
    }
    let made = std::panic::catch_unwind(|| {
        gpu_or_skip(test, || {
            Err("device request refused; fix: lower requirements".into())
        })
    });
    assert!(
        made.is_err(),
        "a device error was taken for a missing adapter"
    );
}

// The same assertions run on the native executor each platform supplies.
#[cfg(target_os = "macos")]
#[path = "gpu/native.rs"]
mod metal_checks;
#[cfg(target_os = "linux")]
#[path = "gpu/native.rs"]
mod vulkan_checks;
