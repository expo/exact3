//! The game's hostless test: the first tick, a scenario from arguments to a pin, a save
//! loaded back, and the drive `game prove` runs natively and as wasm32
//! (`examples/drive.rs`).
use exact_game_core::{Player, Read, Sim};
use exact_game_scenario::{
    Condition, ConditionValue, Expect, JournalRange, Pin, PlayerStart, Scenario, Start, Step,
    ViewStart,
};
use exact_game_starter_2d::{Args, Marker, TheGame, GLIDE, IDENTITY, SEED};

/// Arguments whose stride the marker takes eight ticks to cover.
const FAR: Args = Args {
    paused: false,
    stride: 32,
};

fn start(args: Args) -> Start {
    Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(Player(0), &["left", "right"]))
        .view(ViewStart::new(0, 640.0, 360.0, 1.0))
}

/// Whether one tick has run and took the marker one glide, to rest.
fn moved_in_one_tick(read: &Read) -> ConditionValue {
    let marker = read.query::<&Marker>().iter().next().map(|(_, m)| *m);
    let marker = marker.expect("the marker");
    let tick = read.tick().0;
    let holds = tick == 1 && marker.at == GLIDE && marker.at == marker.target;
    let seen = format!("tick {tick}, at {}, going to {}", marker.at, marker.target);
    ConditionValue::new(holds, seen)
}

/// The first tick: a press moves the marker, and the marker tells its host, before
/// a second tick runs.
pub fn first_tick(args: Args) -> Scenario {
    let moved = Condition::new("one tick took the marker to rest", moved_in_one_tick);
    Scenario::new(
        "the first tick moves the marker and tells its host",
        start(args),
    )
    .step(Step::press(Player(0), "right"))
    .expect(Expect::world(moved))
    .expect(Expect::message("arrived", 1, JournalRange::SinceLastStep))
}

/// Whether the marker has come to rest away from the centre, and where it is.
fn at_rest(read: &Read) -> ConditionValue {
    let marker = read.query::<&Marker>().iter().next().map(|(_, m)| *m);
    let marker = marker.expect("the marker");
    let rests = marker.at != 0 && marker.at == marker.target;
    ConditionValue::new(rests, marker.at.to_string())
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

/// From arguments with a far stride: a press sends the marker one stride to the
/// right; it glides there, comes to rest and tells the host once.
pub fn scenario() -> Scenario {
    Scenario::new("a press sends the marker one stride", start(FAR))
        .step(Step::press(Player(0), "right"))
        .step(Step::wait(
            Condition::new("the marker is at rest", at_rest),
            30,
        ))
        .expect(Expect::message("arrived", 1, JournalRange::SinceTicks(30)))
        .step(Step::save_load())
        .expect(pin(0xbee6_1c87_bbb4_77fb, 0xe78f_fa6b_c917_e2cd))
}

/// What `game prove` runs: fixed steps and pins, since a drive that runs on another
/// architecture cannot wait on a condition.
pub fn drive() -> Scenario {
    Scenario::new(
        "the marker goes right and comes back past the centre",
        start(FAR),
    )
    .step(Step::press(Player(0), "right"))
    .step(Step::advance(10))
    .expect(pin(0x25cc_586d_945b_8e6f, 0xe78f_fa6b_c917_e2cd))
    .step(Step::hold(Player(0), "left", 6))
    .step(Step::advance(60))
    .expect(pin(0x95f3_9fcf_7244_0ada, 0x522d_47a1_7c3d_196f))
}

#[test]
fn the_first_tick_moves_the_marker_and_tells_its_host() {
    assert_eq!(i32::from(Args::default().stride), GLIDE);
    let pinned =
        first_tick(Args::default()).expect(pin(0x8d7d_529f_6b18_54ef, 0x0f16_6f68_9f47_a8a7));
    pinned.run::<TheGame>().assert();
}

/// The check is seen to fail: a stride of several glides moves the marker in the
/// first tick and tells its host nothing until a later one.
#[test]
fn seeded_a_far_stride_tells_nothing_in_the_first_tick() {
    let report = first_tick(FAR).run::<TheGame>();
    assert!(!report.passed(), "a marker still gliding passed");
}

#[test]
fn a_press_sends_the_marker_one_stride() {
    scenario().run::<TheGame>().assert();
}

#[test]
fn the_drive_plays_to_its_pins() {
    drive().run::<TheGame>().assert();
}

#[test]
fn a_save_loads_back_to_an_equal_hash() {
    let mut sim = Sim::new::<TheGame>(Args::default(), SEED, IDENTITY).unwrap();
    sim.step(30);
    let loaded = Sim::load::<TheGame>(&sim.save()).unwrap();
    assert_eq!(loaded.hash(), sim.hash());
}

#[test]
fn the_track_frames_the_marker_at_the_start_and_both_stops() {
    use exact_game_core::{data, InputEvent, InputKind, Owner, Size, View, ViewId};
    use exact_game_render_core::Seen;
    use exact_game_starter_2d::REACH;
    use exact_game_web::WebGame;

    let track_key = data::encode(&"track".to_owned());
    let is_track = |s: &Seen| matches!(&s.owner, Owner::Instance { key, .. } if **key == track_key);
    for (width, height) in [(960.0, 540.0), (390.0, 844.0)] {
        for action in ["left", "right"] {
            let mut sim = Sim::new::<TheGame>(Args::default(), SEED, IDENTITY).unwrap();
            let mut view = View::new(ViewId(0), Size { width, height }, 1.0);
            let mut renderer = TheGame::renderer(Default::default(), 0, 1);
            TheGame::producers(&mut renderer);
            sim.input(InputEvent {
                at: sim.tick(),
                player: Player(0),
                kind: InputKind::Pressed(action.into()),
            })
            .unwrap();

            for ticks in [0, (REACH / GLIDE) as u64] {
                renderer.advance(&mut sim, &mut [&mut view], ticks, &Default::default());
                let mut report = renderer.report(&sim, &view, 1.0);
                let marker = report
                    .seen
                    .iter()
                    .find(|s| matches!(s.owner, Owner::Entity(_)))
                    .unwrap()
                    .placed;
                let [left, top, right, bottom] = marker.rect;
                let centre = (left + right) * 0.5;
                match (ticks, action) {
                    (0, _) => assert!((centre - width * 0.5).abs() < 1.0),
                    (_, "left") => assert!(centre < width * 0.25),
                    _ => assert!(centre > width * 0.75),
                }
                let frames_marker = |s: &Seen| {
                    let [x1, y1, x2, y2] = s.placed.rect;
                    let track = x1 >= 1.0 && x2 <= width - 1.0 && x2 - x1 > width * 0.5;
                    let centred = (y1 + y2 - height).abs() < 1.0;
                    let surrounds = x1 < left && right < x2 && y1 < top && bottom < y2;
                    track && centred && surrounds && s.placed.tint != marker.tint
                };
                assert!(
                    report.seen.iter().any(frames_marker),
                    "{action} at tick {ticks}, {width}x{height}"
                );
                // Remove only the track, leaving its shadow and the marker in place.
                report.seen.retain(|s| !is_track(s));
                assert!(!report.seen.iter().any(frames_marker));
            }
        }
    }
}

/// The check is seen to fail: a pin one bit off is refused on its own line.
#[test]
fn seeded_moved_pin_is_refused() {
    let moved = scenario().expect(pin(0xbee6_1c87_bbb4_77fa, 0xe78f_fa6b_c917_e2cd));
    let report = moved.run::<TheGame>();
    assert!(!report.passed(), "a moved pin passed");
}

/// The check is seen to fail: a marker that never tells its host is refused.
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
