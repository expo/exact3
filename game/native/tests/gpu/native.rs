use super::*;
#[cfg(target_os = "macos")]
use exact_game_native::metal::Metal as Native;
#[cfg(target_os = "linux")]
use exact_game_native::vulkan::Vulkan as Native;

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn two_the_fixtures_picture_is_its_report_and_the_reference_picture() {
    let native = two::<Native>().unwrap();
    let reference = two::<Wgpu>().unwrap();
    assert!(
        native == reference,
        "Lantern Field on the native executor is not the reference's picture"
    );
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_two_a_target_made_in_points_is_refused() {
    drift_picture::<Native>(Some(Seed::TargetInPoints)).unwrap_err();
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_two_a_screenshot_upside_down_is_refused() {
    refused(
        drift_picture::<Native>(Some(Seed::ScreenshotFlipped)),
        "not the picture",
    );
}

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn three_two_held_runs_of_one_script_draw_the_same_frames_and_screenshots() {
    repeats::<Native>(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_three_a_phase_from_the_wall_clock_is_refused() {
    refused(repeats::<Native>(Some(Seed::WallPhase)), "different frames");
}

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn eight_a_lost_device_recovers_and_draws_the_same_picture() {
    loss::<Native>(Trouble::Loss, None).unwrap();
}

/// The GPU cannot run a frame's command buffer: Metal replies its fault and
/// then the lost device, and the game recovers and draws the same picture.
#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
#[cfg(target_os = "macos")]
fn eight_a_command_buffer_the_gpu_could_not_run_recovers_and_draws_the_same_picture() {
    loss::<Native>(Trouble::CommandBufferFails, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_eight_a_recovery_without_a_rebuild_is_refused() {
    refused(
        loss::<Native>(Trouble::Loss, Some(Seed::RebuildSkipped)),
        "stale generation",
    );
}

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn a_device_lost_at_the_acquire_draws_the_same_picture_once() {
    lost_at_acquire::<Native>(true, None).unwrap();
    lost_at_acquire::<Native>(false, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_a_device_lost_at_the_acquire_that_stops_the_world_or_skips_the_rebuild_is_refused() {
    let seed = Some(Seed::AcquireLossStops);
    refused(lost_at_acquire::<Native>(true, seed), "the device is lost");
    refused(lost_at_acquire::<Native>(false, seed), "the device is lost");
    let seed = Some(Seed::RebuildSkipped);
    refused(lost_at_acquire::<Native>(true, seed), "stale generation");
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
/// native executor, from the game's bundle, and on the reference, from its
/// text. `seed` changes the native picture as a wrong pixel would.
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
    let (_, native) = held::run_with::<Native, G>(keyed, &shot("native.png"))?;
    let (_, reference) = held::run_with::<Wgpu, G>(plain, &shot("reference.png"))?;
    let size = native.report.pixels;
    ensure!(
        size == reference.report.pixels && native.hash == reference.hash,
        "{what}: the two runs are not one world at one size"
    );
    let mut picture = native.picture.ok_or("no picture on the native executor")?;
    seed(&mut picture);
    let reference = reference.picture.ok_or("no picture on the reference")?;
    the_references(what, &picture, &reference, size)?;
    println!("{what}: {}x{} pixels, equal bytes", size[0], size[1]);
    Ok(native.hash)
}

/// Every picture this crate's checks hold, and the picture of each game
/// whose window its examples open, drawn on the native executor and on the
/// reference on the same device: the fixture at the sizes and scales the checks draw
/// it, through its script's resize and change of scale, moving and at rest;
/// Lantern Field at its first tick, its bundle's last and its pin; and Wharf
/// through its pinned run. Equal bytes, or each difference counted and placed.
/// A game that depends on this host is drawn from a package of its own
/// (`pictures/tests/both.rs`): as a dependency of these checks it would give
/// every example built without the wgpu screen that screen again
/// (`tests/links.rs`).
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn every_picture_is_the_references_byte_for_byte() {
    let same = |_: &mut [u8]| {};
    let mut failures = vec![];
    let mut check = |held: Result<u64, String>| failures.extend(held.err());
    let (keyed, plain) = (
        Native::drift(DriftArgs::default()),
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
        &Native::drift(rest),
        &drift(rest),
        &held(30),
        same,
    ));
    let (keyed, plain) = (Native::lantern(), lantern());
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

/// Every draw of the native executor's run is the reference's at the same
/// tick and phase, byte for byte; or each difference counted and placed.
fn every_draw_is_the_references(native: &[Draw], reference: &[Draw]) -> Result<usize, String> {
    ensure!(
        native.len() == reference.len(),
        "the two runs drew {} and {} times",
        native.len(),
        reference.len()
    );
    for (ours, theirs) in native.iter().zip(reference) {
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
    Ok(native.len())
}

/// Each draw of the fixture's scripted run, read back on both executors and
/// compared at its stated phase: the draws at phases 0.5, 0.25 and 0.75 at
/// ticks 0, 30 and 45, across the script's resize and change of scale, and
/// the last.
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn every_draw_of_a_scripted_run_is_the_references_byte_for_byte() {
    let (native, reference) = (
        every_draw::<Native>().unwrap(),
        every_draw::<Wgpu>().unwrap(),
    );
    let stated: Vec<_> = native.iter().map(|draw| (draw.at.0, draw.at.1)).collect();
    assert_eq!(stated, [(0, 0.5), (30, 0.25), (45, 0.75), (60, 1.0)]);
    let compared = every_draw_is_the_references(&native, &reference).unwrap();
    println!("{compared} draws of one scripted run compared, each at its stated phase");
}

/// A comparison of the scripted run's draws refuses one channel of one
/// pixel off by one in an intermediate draw, the one at tick 30 and phase
/// 0.25, naming the draw and placing the pixel.
fn refuses_an_intermediate_draw(
    compare: impl Fn(&[Draw], &[Draw]) -> Result<usize, String>,
) -> Check {
    let (mut native, reference) = (every_draw::<Native>()?, every_draw::<Wgpu>()?);
    compare(&native, &reference)?;
    ensure!(
        native[1].size == [400, 300],
        "the draw at tick 30 is {:?}",
        native[1].size
    );
    native[1].picture[4 * (10 * 400 + 7) + 1] ^= 1;
    let wanted = "the draw at tick 30 and phase 0.25: 1 of 120000 pixels differ, by at most 1 in a channel, within x 7..=7 and y 10..=10; the first at (7, 10)";
    match compare(&native, &reference) {
        Err(refusal) if refusal.contains(wanted) => Ok(()),
        other => Err(format!("a pixel off in an intermediate draw was {other:?}")),
    }
}

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_an_intermediate_draw_one_channel_off_in_one_pixel_is_refused() {
    refuses_an_intermediate_draw(every_draw_is_the_references).unwrap();
}

/// The comparison that reads back the last draw alone passes that pixel.
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_a_comparison_of_the_last_draw_alone_is_refused() {
    let last = |native: &[Draw], reference: &[Draw]| {
        let at = native.len() - 1;
        every_draw_is_the_references(&native[at..], &reference[at..])
    };
    let refusal = refuses_an_intermediate_draw(last).unwrap_err();
    assert!(
        refusal.contains("an intermediate draw was Ok(1)"),
        "{refusal}"
    );
}

/// Wharf's world hash after its pinned run, as its window's check pins it.
const WHARF_PIN: u64 = 0xbf30_b379_2595_af52;

/// One channel of one pixel off by one on the native executor is refused, counted and placed.
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_a_picture_one_channel_off_in_one_pixel_is_refused() {
    let (keyed, plain) = (
        Native::drift(DriftArgs::default()),
        drift(DriftArgs::default()),
    );
    let off = |picture: &mut [u8]| picture[4 * (10 * 544 + 7) + 1] ^= 1;
    let refusal = on_both("drift", &keyed, &plain, &held(8), off).unwrap_err();
    let wanted = "1 of 295936 pixels differ, by at most 1 in a channel, within x 7..=7 and y 10..=10; the first at (7, 10)";
    assert!(refusal.contains(wanted), "{refusal}");
}
