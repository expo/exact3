//! The game's hostless test: the first tick, a scenario from arguments to a pin,
//! mood cycling, a save loaded back, and the drive `game prove` runs natively and
//! as wasm32 (`examples/drive.rs`).
use exact_game_core::{Player, Read, Sim};
use exact_game_scenario::{
    Condition, ConditionValue, Expect, JournalRange, Pin, PlayerStart, Scenario, Start, Step,
    ViewStart,
};
use exact_game_starter_3d::{
    Args, Courtyard, Mood, Rover, SkyMood, TheGame, GLIDE, IDENTITY, SEED,
};

/// Arguments whose stride the explorer takes six ticks to cover.
const FAR: Args = Args {
    paused: false,
    stride: 48,
};

fn start(args: Args) -> Start {
    Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(
            Player(0),
            &["left", "right", "forward", "back", "mood"],
        ))
        .view(ViewStart::new(0, 960.0, 540.0, 1.0))
}

/// Whether one tick has run and took the explorer one glide to rest.
fn moved_in_one_tick(read: &Read) -> ConditionValue {
    let rover = read.query::<&Rover>().iter().next().map(|(_, r)| *r);
    let rover = rover.expect("the explorer");
    let tick = read.tick().0;
    let holds = tick == 1 && rover.x == -24 + GLIDE && rover.x == rover.target_x;
    let seen = format!("tick {tick}, x {}, target {}", rover.x, rover.target_x);
    ConditionValue::new(holds, seen)
}

/// The first tick: a press moves the explorer, and the explorer tells its host,
/// before a second tick runs.
pub fn first_tick(args: Args) -> Scenario {
    let moved = Condition::new("one tick took the explorer to rest", moved_in_one_tick);
    Scenario::new(
        "the first tick moves the explorer and tells its host",
        start(args),
    )
    .step(Step::press(Player(0), "right"))
    .expect(Expect::world(moved))
    .expect(Expect::message("arrived", 1, JournalRange::SinceLastStep))
}

/// Whether the explorer has come to rest away from its starting column.
fn at_rest(read: &Read) -> ConditionValue {
    let rover = read.query::<&Rover>().iter().next().map(|(_, r)| *r);
    let rover = rover.expect("the explorer");
    let rests = rover.x != -24 && rover.x == rover.target_x && rover.z == rover.target_z;
    ConditionValue::new(rests, format!("({}, {})", rover.x, rover.z))
}

/// A pin: the world's hash and the digest of what it emitted, at the tick the line
/// before it reached. `Pin::default()` records both in the report to paste here.
fn pin(world: u64, emitted: u64) -> Expect {
    Expect::pin(Pin {
        world: Some(world),
        emitted: Some(emitted),
        state: None,
    })
}

/// From arguments with a far stride: a press sends the explorer one stride to the
/// right; it glides there, comes to rest and tells the host once.
pub fn scenario() -> Scenario {
    Scenario::new("a press sends the explorer one stride", start(FAR))
        .step(Step::press(Player(0), "right"))
        .step(Step::wait(
            Condition::new("the explorer is at rest", at_rest),
            30,
        ))
        .expect(Expect::message("arrived", 1, JournalRange::SinceTicks(30)))
        .step(Step::save_load())
        .expect(pin(0x14a8_b7c7_837b_3ff9, 0xdb37_71db_f289_c6d0))
}

/// What `game prove` runs: fixed steps and pins, since a drive that runs on another
/// architecture cannot wait on a condition.
pub fn drive() -> Scenario {
    Scenario::new(
        "the explorer crosses the courtyard and cycles the lighting mood",
        start(FAR),
    )
    .step(Step::press(Player(0), "right"))
    .step(Step::advance(8))
    .expect(pin(0x7c16_5303_de59_a2b8, 0xdb37_71db_f289_c6d0))
    .step(Step::press(Player(0), "mood"))
    .step(Step::hold(Player(0), "forward", 4))
    .step(Step::advance(32))
    .expect(pin(0x7594_7075_117d_d4d0, 0x44cf_9b8f_2b1e_3269))
}

#[test]
fn the_first_tick_moves_the_explorer_and_tells_its_host() {
    assert_eq!(i32::from(Args::default().stride), GLIDE);
    first_tick(Args::default())
        .expect(pin(0xa201_e2ee_8655_8f8f, 0x531d_a834_8e39_248b))
        .run::<TheGame>()
        .assert();
}

/// The check is seen to fail: a stride of several glides moves the explorer in the
/// first tick and tells its host nothing until a later one.
#[test]
fn seeded_a_far_stride_tells_nothing_in_the_first_tick() {
    let report = first_tick(FAR).run::<TheGame>();
    assert!(!report.passed(), "an explorer still gliding passed");
}

#[test]
fn a_press_sends_the_explorer_one_stride() {
    scenario().run::<TheGame>().assert();
}

#[test]
fn the_drive_plays_to_its_pins() {
    drive().run::<Courtyard<false>>().assert();
    drive().run::<Courtyard<true>>().assert();
}

#[test]
fn low_power_keeps_the_courtyard_and_grade_with_fewer_passes() {
    use exact_game_core::{Settings, Size, View, ViewId};
    use exact_game_render_core::{LookReport, RenderCounters};
    use exact_game_web::{Capabilities, WebGame};
    use exact_gpu_device::{Command, Format, Handle, PresentTarget};

    fn frame<G: WebGame<Args = Args>>() -> (LookReport, RenderCounters, Vec<u32>, usize) {
        let mut sim = Sim::new::<G>(Args::default(), SEED, IDENTITY).unwrap();
        let mut renderer = G::renderer(Capabilities(0), 1, 1);
        G::producers(&mut renderer);
        let size = Size {
            width: 960.0,
            height: 540.0,
        };
        let mut view = View::new(ViewId(0), size, 1.0).lit();
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let target = PresentTarget::SharedTexture(Handle::new(1, 1));
        let frame = renderer.frame(&sim, &view, 1.0, target);
        let mut textures = 0;
        let mut shadows = Vec::new();
        for command in &frame.commands {
            if let Command::CreateTexture(_, d) = command {
                textures += 1;
                // Only the sun maps are square depth targets in this landscape view.
                if d.format == Format::Depth32Float && d.size.width == d.size.height {
                    shadows.push(d.size.width);
                }
            }
        }
        let work = renderer.counters();
        eprintln!(
            "{shadows:?} shadows, {} passes, {} draws, {textures} textures",
            work.passes, work.draws
        );
        (renderer.report(&sim, &view, 1.0), work, shadows, textures)
    }

    let ((high, full, high_maps, high_textures), (low, reduced, low_maps, low_textures)) =
        match option_env!("EXACT_3D_QUALITY") {
            Some("low") => (frame::<Courtyard<false>>(), frame::<TheGame>()),
            _ => (frame::<TheGame>(), frame::<Courtyard<true>>()),
        };
    assert_eq!(high_maps, [1024; 3]);
    assert_eq!(low_maps, [512; 2]);
    let names = |report: &LookReport| report.effects.iter().map(|e| e.name).collect::<Vec<_>>();
    assert_eq!(
        names(&high),
        [
            "ambient-occlusion",
            "contact-shadows",
            "grade",
            "bloom",
            "tone-map",
            "vignette"
        ]
    );
    assert_eq!(names(&low), ["grade", "tone-map", "vignette"]);
    assert!(!high.seen.is_empty());
    assert_eq!(low.seen.len(), high.seen.len());
    // Internal pose slots can change with the registered looks.
    for (a, b) in low.seen.iter().zip(&high.seen) {
        assert_eq!((&a.owner, &a.placed), (&b.owner, &b.placed));
    }
    assert_eq!(low.effects[0], high.effects[2]);
    assert_eq!(low.effects[1..], high.effects[4..]);
    // Seed the original full stack into the same budget the low-power frame must meet.
    let fits = |work: RenderCounters, textures| work.passes <= 7 && textures <= 9;
    assert!(!fits(full, high_textures));
    assert!(fits(reduced, low_textures));
    assert!(reduced.draws < full.draws);
    assert!(low_textures < high_textures);
}

#[test]
fn mood_action_cycles_all_four_lighting_presets() {
    let is_day = Condition::new("mood moved to Day", |read| {
        let mood = read.resource::<SkyMood>().mood;
        ConditionValue::new(mood == Mood::Day, format!("{mood:?}"))
    });
    let is_golden = Condition::new("mood wrapped back to GoldenHour", |read| {
        let mood = read.resource::<SkyMood>().mood;
        ConditionValue::new(mood == Mood::GoldenHour, format!("{mood:?}"))
    });
    Scenario::new(
        "cycling mood wraps through all four presets",
        start(Args::default()),
    )
    .step(Step::press(Player(0), "mood"))
    .expect(Expect::world(is_day))
    .expect(Expect::message("mood", 1, JournalRange::SinceLastStep))
    .step(Step::press(Player(0), "mood"))
    .step(Step::press(Player(0), "mood"))
    .step(Step::press(Player(0), "mood"))
    .expect(Expect::world(is_golden))
    .run::<TheGame>()
    .assert();
}

#[test]
fn a_save_loads_back_to_an_equal_hash() {
    let mut sim = Sim::new::<TheGame>(Args::default(), SEED, IDENTITY).unwrap();
    sim.step(30);
    let loaded = Sim::load::<TheGame>(&sim.save()).unwrap();
    assert_eq!(loaded.hash(), sim.hash());
}

/// The check is seen to fail: a pin one bit off is refused on its own line.
#[test]
fn seeded_moved_pin_is_refused() {
    let moved = scenario().expect(pin(0x14a8_b7c7_837b_3ff8, 0xdb37_71db_f289_c6d0));
    let report = moved.run::<TheGame>();
    assert!(!report.passed(), "a moved pin passed");
}

/// The check is seen to fail: an explorer that never tells its host is refused.
#[test]
fn seeded_missing_message_is_refused() {
    let silent = Scenario::new("no press, no arrival", start(Args::default()))
        .step(Step::advance(30))
        .expect(Expect::message("arrived", 1, JournalRange::SinceTicks(30)));
    assert!(
        !silent.run::<TheGame>().passed(),
        "an absent message passed"
    );
}
