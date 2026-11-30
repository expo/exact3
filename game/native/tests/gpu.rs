//! The native host's checks drawn on this machine's GPU with no window (items 2,
//! 3, 7 and 8 of its acceptance). Where the machine has no adapter, each test says
//! it is not run, by name. Each `seeded_` test is a failure a check refuses.
#![cfg(not(target_arch = "wasm32"))]
mod bundle;
mod common;
#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
mod on_metal {
    use super::*;
    use exact_game_native::metal::{Metal, MetalScreen};
    use std::sync::OnceLock;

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

    impl Tested for Metal {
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

// The same checks with the same expectations on the Metal executor, from the
// games' bundles baked here (`xcrun metal`), with no shader source compiled: and
// each picture is the reference's, byte for byte.
#[cfg(target_os = "macos")]
mod metal {
    use super::*;
    use exact_game_native::metal::Metal;

    const BAKES: &str = "bakes the games' Metal shaders with xcrun metal";

    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_two_the_fixtures_picture_is_its_report_and_the_reference_picture() {
        let _ = BAKES;
        let metal = two::<Metal>().unwrap();
        let reference = two::<Wgpu>().unwrap();
        assert!(
            metal == reference,
            "Lantern Field on Metal is not the reference's picture"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_two_a_target_made_in_points_is_refused() {
        drift_picture::<Metal>(Some(Seed::TargetInPoints)).unwrap_err();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_two_a_screenshot_upside_down_is_refused() {
        refused(
            drift_picture::<Metal>(Some(Seed::ScreenshotFlipped)),
            "not the picture",
        );
    }

    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_three_two_held_runs_of_one_script_draw_the_same_frames_and_screenshots() {
        repeats::<Metal>(None).unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_three_a_phase_from_the_wall_clock_is_refused() {
        refused(repeats::<Metal>(Some(Seed::WallPhase)), "different frames");
    }

    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_eight_a_lost_device_recovers_and_draws_the_same_picture() {
        loss::<Metal>(Trouble::Loss, None).unwrap();
    }

    /// The GPU cannot run a frame's command buffer: Metal replies its fault and
    /// then the lost device, and the game recovers and draws the same picture.
    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_eight_a_command_buffer_the_gpu_could_not_run_recovers_and_draws_the_same_picture() {
        loss::<Metal>(Trouble::CommandBufferFails, None).unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_eight_a_recovery_without_a_rebuild_is_refused() {
        refused(
            loss::<Metal>(Trouble::Loss, Some(Seed::RebuildSkipped)),
            "stale generation",
        );
    }

    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_a_device_lost_at_the_acquire_draws_the_same_picture_once() {
        lost_at_acquire::<Metal>(true, None).unwrap();
        lost_at_acquire::<Metal>(false, None).unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_a_device_lost_at_the_acquire_that_stops_the_world_or_skips_the_rebuild_is_refused(
    ) {
        let seed = Some(Seed::AcquireLossStops);
        refused(lost_at_acquire::<Metal>(true, seed), "the device is lost");
        refused(lost_at_acquire::<Metal>(false, seed), "the device is lost");
        let seed = Some(Seed::RebuildSkipped);
        refused(lost_at_acquire::<Metal>(true, seed), "stale generation");
    }

    /// Wharf as its example starts it, from `bundle` where one is given.
    fn wharf(bundle: Option<&[u8]>) -> Options<exact_game_wharf::WharfGame> {
        let start = exact_game_native::Start::new(exact_game_wharf::IDENTITY, Default::default());
        let start = start.seed(1).producers(exact_game_wharf::producers);
        let start = match bundle {
            Some(bundle) => start.shaders(bundle.to_vec()),
            None => start,
        };
        Options {
            title: "Wharf",
            start,
            bindings: Some(keys::bindings()),
            size: keys::SIZE,
        }
    }

    /// The keys of Wharf's pinned run (`fixtures/wharf/tests/hashes`): six
    /// crates dropped, the crane moved between them.
    const WHARF: &str = "10 key Space down
10 key Space up
60 key ArrowRight down
70 key ArrowRight up
130 key Space down
130 key Space up
200 key ArrowLeft down
212 key ArrowLeft up
290 key Space down
290 key Space up
340 key ArrowRight down
346 key ArrowRight up
400 key Space down
400 key Space up
560 key Space down
560 key Space up
700 key Space down
700 key Space up
";

    /// A held run of `ticks` ticks through the lines of `script` up to its end.
    fn scripted(script: &str, ticks: u64) -> Command {
        let input = scratch("script.txt");
        let within = |line: &&str| {
            let at = line.split(' ').next().and_then(|at| at.parse::<u64>().ok());
            at.is_some_and(|at| at <= ticks)
        };
        let lines: Vec<&str> = script.lines().filter(within).collect();
        std::fs::write(&input, lines.join("\n") + "\n").unwrap();
        Command {
            input: Some(input),
            ..held(ticks)
        }
    }

    /// One picture on both executors: what a held `command` leaves drawn on the
    /// Metal executor, from the game's bundle, and on the reference, from its
    /// text. `seed` changes the Metal picture as a wrong pixel would.
    fn on_both<G: Game>(
        what: &str,
        keyed: &Options<G>,
        plain: &Options<G>,
        command: &Command,
        seed: impl Fn(&mut [u8]),
    ) -> Result<u64, String> {
        // A screenshot asked for is what makes a held run draw on a device.
        let shot = |name: &str| Command {
            screenshot: Some(scratch(name)),
            ..command.clone()
        };
        let (_, metal) = held::run_with::<Metal, G>(keyed, &shot("metal.png"))?;
        let (_, reference) = held::run_with::<Wgpu, G>(plain, &shot("reference.png"))?;
        let size = metal.report.pixels;
        ensure!(
            size == reference.report.pixels && metal.hash == reference.hash,
            "{what}: the two runs are not one world at one size"
        );
        let mut picture = metal.picture.ok_or("no picture on Metal")?;
        seed(&mut picture);
        let reference = reference.picture.ok_or("no picture on the reference")?;
        the_references(what, &picture, &reference, size)?;
        println!("{what}: {}x{} pixels, equal bytes", size[0], size[1]);
        Ok(metal.hash)
    }

    /// Every picture this crate's checks hold, and the picture of each game
    /// whose window its examples open, drawn on the Metal executor and on the
    /// reference on this Mac: the fixture at the sizes and scales the checks draw
    /// it, through its script's resize and change of scale, moving and at rest;
    /// Lantern Field at its first tick, its bundle's last and its pin; and Wharf
    /// through its pinned run. Equal bytes, or each difference counted and placed.
    /// A game that depends on this host is drawn from a package of its own
    /// (`pictures/tests/both.rs`): as a dependency of these checks it would give
    /// every example built without the wgpu screen that screen again
    /// (`tests/links.rs`).
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_every_picture_is_the_references_byte_for_byte() {
        let same = |_: &mut [u8]| {};
        let mut failures = vec![];
        let mut check = |held: Result<u64, String>| failures.extend(held.err());
        let (keyed, plain) = (
            Metal::drift(DriftArgs::default()),
            drift(DriftArgs::default()),
        );
        let dense = Command {
            size: Some([272.0, 272.0]),
            scale: Some(2.0),
            ..held(60)
        };
        let what = "drift after 60 ticks at 272x272 points and scale 2";
        check(on_both(what, &keyed, &plain, &dense, same));
        for ticks in [0, 30, 45, 60] {
            let scripted = scripted(SCRIPT, ticks);
            let what = format!("drift's script after {ticks} ticks");
            check(on_both(&what, &keyed, &plain, &scripted, same));
        }
        for ticks in [1, 8, 20] {
            let what = format!("drift moving after {ticks} ticks at 544x544");
            check(on_both(&what, &keyed, &plain, &held(ticks), same));
        }
        let rest = DriftArgs {
            rest: true,
            ..DriftArgs::default()
        };
        let what = "drift at rest at 544x544";
        check(on_both(
            what,
            &Metal::drift(rest),
            &drift(rest),
            &held(30),
            same,
        ));
        let (keyed, plain) = (Metal::lantern(), lantern());
        for ticks in [1, 60, 600] {
            let what = format!("Lantern Field after {ticks} ticks");
            let hash = on_both(&what, &keyed, &plain, &held(ticks), same);
            if ticks == 600 && hash.as_ref().is_ok_and(|hash| *hash != LANTERN_PIN) {
                failures.push(format!("{what}: its hash is not its pin"));
            }
            failures.extend(hash.err());
        }
        let bundle = super::bundle::bundle(&wharf(None), exact_game_wharf::producers, 60, "wharf");
        let (keyed, plain) = (wharf(Some(&bundle)), wharf(None));
        for ticks in [60, 450, 900] {
            let scripted = scripted(WHARF, ticks);
            let what = format!("Wharf's pinned run after {ticks} ticks");
            let hash = on_both(&what, &keyed, &plain, &scripted, same);
            if ticks == 900 && hash.as_ref().is_ok_and(|hash| *hash != WHARF_PIN) {
                failures.push(format!("{what}: its hash is not its pin"));
            }
            failures.extend(hash.err());
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// One draw of a scripted run, read back: its tick, its stated phase, its
    /// frame's digest, and the view's pixels with their picture.
    struct Draw {
        at: (u64, f32, u64),
        size: [u32; 2],
        picture: Vec<u8>,
    }

    /// The fixture's held run of sixty ticks over the script, driven here as
    /// the host drives a held run, with every draw read back: the script's at
    /// its tick and stated phase, then the last at phase 1. It is the host's
    /// run: `held::run_with` over the same script leaves the same frames, the
    /// same last picture and the same world.
    fn every_draw<E: Tested>() -> Result<Vec<Draw>, String> {
        let options = E::drift(DriftArgs::default());
        let mut session = options.start.session(None)?;
        session.attach(VIEW, options.size, 1.0)?;
        let display = E::offscreen(session.pixels(options.size, 1.0)?)?;
        let mut world = World::new(session, options.bindings.clone(), Box::new(display))?;
        world.shaders(E::drift_bundle().as_deref())?;
        world.arrive()?;
        world.resume(vec![])?;
        let (mut draws, end) = (vec![], 60);
        let mut draw = |world: &mut World, phase: f32| -> Check {
            let (tick, mut digest) = (world.sim().tick().0, 0);
            let shown = world.draw(phase, true, &mut |frame| digest = held::digest(frame))?;
            let Shown::Done(Some(picture)) = shown else {
                return Err(format!("the draw at tick {tick} was {shown:?}"));
            };
            let size = world.session.report(VIEW, phase)?.pixels;
            draws.push(Draw {
                at: (tick, phase, digest),
                size,
                picture,
            });
            Ok(())
        };
        let mut lines = held::script(SCRIPT)?.into_iter().peekable();
        loop {
            let now = world.sim().tick().0;
            while let Some((_, line)) = lines.next_if(|(at, _)| *at == now) {
                match line {
                    held::Line::Draw(phase) => draw(&mut world, phase)?,
                    held::Line::Event(event) => world.apply(event).and_then(|()| world.follow())?,
                    held::Line::Args(_) => return Err("the script gives no arguments".into()),
                }
            }
            if now >= end {
                break;
            }
            let next = lines.peek().map_or(end, |(at, _)| (*at).min(end));
            world.session.advance(next - now)?;
        }
        draw(&mut world, 1.0)?;
        let hash = world.session.hash()?;
        // The host's own run of the script.
        let input = scratch("every-draw.txt");
        std::fs::write(&input, SCRIPT).unwrap();
        let command = Command {
            input: Some(input),
            screenshot: Some(scratch("every-draw.png")),
            ..held(end)
        };
        let (_, hosts) = held::run_with::<E, _>(&options, &command)?;
        let frames: Vec<_> = draws.iter().map(|draw| draw.at).collect();
        let last = draws.last().map(|draw| &draw.picture);
        ensure!(
            hosts.frames == frames && hosts.picture.as_ref() == last && hosts.hash == hash,
            "the run driven here drew {frames:?} and the host's held run {:?}",
            hosts.frames
        );
        Ok(draws)
    }

    /// Every draw of the Metal executor's run is the reference's at the same
    /// tick and phase, byte for byte; or each difference counted and placed.
    fn every_draw_is_the_references(metal: &[Draw], reference: &[Draw]) -> Result<usize, String> {
        ensure!(
            metal.len() == reference.len(),
            "the two runs drew {} and {} times",
            metal.len(),
            reference.len()
        );
        for (ours, theirs) in metal.iter().zip(reference) {
            let (tick, phase, _) = ours.at;
            let what = format!("drift's script, the draw at tick {tick} and phase {phase}");
            // A frame's digest is its executor's: one sends keys, one text.
            let stated = |draw: &Draw| (draw.at.0, draw.at.1, draw.size);
            ensure!(
                stated(ours) == stated(theirs),
                "{what}: the reference drew {:?}",
                stated(theirs)
            );
            the_references(&what, &ours.picture, &theirs.picture, ours.size)?;
            let [width, height] = ours.size;
            println!("{what}: {width}x{height} pixels, equal bytes");
        }
        Ok(metal.len())
    }

    /// Each draw of the fixture's scripted run, read back on both executors and
    /// compared at its stated phase: the draws at phases 0.5, 0.25 and 0.75 at
    /// ticks 0, 30 and 45, across the script's resize and change of scale, and
    /// the last.
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_every_draw_of_a_scripted_run_is_the_references_byte_for_byte() {
        let (metal, reference) = (
            every_draw::<Metal>().unwrap(),
            every_draw::<Wgpu>().unwrap(),
        );
        let stated: Vec<_> = metal.iter().map(|draw| (draw.at.0, draw.at.1)).collect();
        assert_eq!(stated, [(0, 0.5), (30, 0.25), (45, 0.75), (60, 1.0)]);
        let compared = every_draw_is_the_references(&metal, &reference).unwrap();
        println!("{compared} draws of one scripted run compared, each at its stated phase");
    }

    /// A comparison of the scripted run's draws refuses one channel of one
    /// pixel off by one in an intermediate draw, the one at tick 30 and phase
    /// 0.25, naming the draw and placing the pixel.
    fn refuses_an_intermediate_draw(
        compare: impl Fn(&[Draw], &[Draw]) -> Result<usize, String>,
    ) -> Check {
        let (mut metal, reference) = (every_draw::<Metal>()?, every_draw::<Wgpu>()?);
        compare(&metal, &reference)?;
        ensure!(
            metal[1].size == [400, 300],
            "the draw at tick 30 is {:?}",
            metal[1].size
        );
        metal[1].picture[4 * (10 * 400 + 7) + 1] ^= 1;
        let wanted = "the draw at tick 30 and phase 0.25: 1 of 120000 pixels differ, by at most 1 in a channel, within x 7..=7 and y 10..=10; the first at (7, 10)";
        match compare(&metal, &reference) {
            Err(refusal) if refusal.contains(wanted) => Ok(()),
            other => Err(format!("a pixel off in an intermediate draw was {other:?}")),
        }
    }

    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_an_intermediate_draw_one_channel_off_in_one_pixel_is_refused() {
        refuses_an_intermediate_draw(every_draw_is_the_references).unwrap();
    }

    /// The comparison that reads back the last draw alone passes that pixel.
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_a_comparison_of_the_last_draw_alone_is_refused() {
        let last = |metal: &[Draw], reference: &[Draw]| {
            let at = metal.len() - 1;
            every_draw_is_the_references(&metal[at..], &reference[at..])
        };
        let refusal = refuses_an_intermediate_draw(last).unwrap_err();
        assert!(
            refusal.contains("an intermediate draw was Ok(1)"),
            "{refusal}"
        );
    }

    /// Wharf's world hash after its pinned run, as its window's check pins it.
    const WHARF_PIN: u64 = 0xbf30_b379_2595_af52;

    /// One channel of one pixel off by one on Metal is refused, counted and placed.
    #[test]
    #[ignore = "bakes the games' Metal shaders with xcrun metal"]
    fn metal_seeded_a_picture_one_channel_off_in_one_pixel_is_refused() {
        let (keyed, plain) = (
            Metal::drift(DriftArgs::default()),
            drift(DriftArgs::default()),
        );
        let off = |picture: &mut [u8]| picture[4 * (10 * 544 + 7) + 1] ^= 1;
        let refusal = on_both("drift", &keyed, &plain, &held(8), off).unwrap_err();
        let wanted = "1 of 295936 pixels differ, by at most 1 in a channel, within x 7..=7 and y 10..=10; the first at (7, 10)";
        assert!(refusal.contains(wanted), "{refusal}");
    }
}
