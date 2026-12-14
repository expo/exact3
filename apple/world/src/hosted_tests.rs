//! Checks of the hosted world (LLP 1187.000 A5, A10, A12, A14), each with the
//! seed it refuses.
use super::*;
use exact_game_core::{components, Data, Input as CoreInput, Registration, World as CoreWorld};
use exact_game_host::Counts;
use exact_gpu_device::{SubmissionId, SurfaceId};

/// Behaviours broken on purpose, each refused by the check beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Seed {
    #[default]
    None,
    /// Run one tick a frame, whatever is due.
    OneTick,
    /// Ignore a skipped present.
    IgnoreSkip,
    /// Load a save whatever identity wrote it.
    AnyIdentity,
    /// Leave keys and contacts the simulation holds held.
    KeepHeld,
    /// Place input against when the last due tick falls, not when the
    /// frame thread took the update.
    PlaceFromLastTick,
    /// End an absence without counting it.
    ForgetAbsence,
    /// Mount without reading the save the session's store holds.
    IgnoreStore,
    /// End the frame thread without marking the session ended.
    SilentEnd,
}

const ID: Identity = Identity {
    logic: 7,
    content: 1,
};
const MS: u64 = 1_000_000;
const T0: u64 = 1_000 * MS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
struct Tally {
    ticks: u64,
    value: u32,
    taps: u32,
    first_tap: u64,
    second_tap: u64,
    /// Whether `jump` was held in the latest tick.
    jump_held: bool,
    cancels: u32,
    /// The absence the latest tick was told, in milliseconds.
    away: u64,
}

components! {
    saved: [Tally],
}

/// A 60 Hz game that counts `inc` commands and records the tick of each tap.
struct Tallies;

impl Game for Tallies {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(world: &mut CoreWorld, _: &()) {
        world.spawn(Tally::default());
    }
    fn tick(world: &mut CoreWorld, input: &CoreInput, _: &()) {
        let incs = input
            .messages()
            .iter()
            .filter(|m| m.topic == "cmd" && m.value::<String>().is_ok_and(|t| t == "inc"))
            .count() as u32;
        let taps = input
            .player(Player(0))
            .pointers()
            .filter(|p| p.phase == PointerPhase::Down)
            .count();
        let cancels = input
            .player(Player(0))
            .pointers()
            .filter(|p| p.phase == PointerPhase::Cancel)
            .count() as u32;
        let jump_held = input.player(Player(0)).held("jump");
        let away = input
            .messages()
            .iter()
            .filter(|m| m.topic == "away")
            .filter_map(|m| m.value::<u64>().ok())
            .sum();
        world.query::<&mut Tally>().for_each(|mut t| {
            t.jump_held = jump_held;
            t.cancels += cancels;
            t.away = away;
            for _ in 0..taps {
                if t.taps == 0 {
                    t.first_tap = t.ticks;
                } else {
                    t.second_tap = t.ticks;
                }
                t.taps += 1;
            }
            t.value += incs;
            t.ticks += 1;
        });
    }
}

fn tally(sim: &Sim) -> Tally {
    let mut out = Tally::default();
    sim.world().query::<&Tally>().for_each(|t| out = *t);
    out
}

struct Json;

impl WorldSurface for Json {
    fn command_topic(&self) -> &str {
        "cmd"
    }
    fn record(&mut self, sim: &Sim) -> Option<String> {
        Some(format!("{{\"value\":{}}}", tally(sim).value))
    }
    fn absence_topic(&self) -> Option<&str> {
        Some("away")
    }
}

fn world(seed: Seed) -> HostedWorld<Json> {
    let mut w = HostedWorld::new::<Tallies>(
        (),
        1,
        ID,
        Json,
        Arc::default(),
        Arc::default(),
        Arc::new(|| {}),
    )
    .unwrap();
    w.seed = seed;
    w
}

fn sides(seed: Seed) -> Sides {
    let mut sides = Sides::new(Arc::new(|| {}));
    sides.seed = seed;
    sides
}

/// The world a mount of `identity` at wall time `at` makes from `kept`.
fn made_as(kept: &[u8], identity: Identity, at: WallTime, seed: Seed) -> Made<AppleDeviceEvent> {
    HostedWorld::make::<Tallies>((), 1, identity, Json, sides(seed), Some(kept), at).unwrap()
}

fn ready(made: Made<AppleDeviceEvent>) -> Box<dyn World<AppleDeviceEvent>> {
    match made {
        Made::Ready { world, .. } => world,
        Made::SetAside { why, .. } => panic!("a whole envelope was set aside: {}", why.0),
    }
}

fn key(name: &str, down: bool, at: u64) -> Input<'static, AppleDeviceEvent> {
    Input::Device {
        at: HostTime(at),
        event: AppleDeviceEvent::Action {
            name: name.into(),
            down,
        },
    }
}

/// The tally a world's record cannot show: its first save's, read back.
fn saved_tally(w: &mut dyn World<AppleDeviceEvent>) -> Tally {
    let bytes = w.save(WallTime(1)).unwrap();
    tally(&Envelope::read::<Tallies>(&bytes, ID, false).unwrap().sim)
}

fn frame(w: &mut dyn World<AppleDeviceEvent>, target: u64) -> FrameAnswer {
    let clock = FrameClock {
        began: HostTime(target - 4 * MS),
        target: HostTime(target),
        period: 16_666_667,
    };
    let mut out = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    w.frame(clock, &mut out).unwrap()
}

fn down(at: u64) -> Input<'static, AppleDeviceEvent> {
    Input::Device {
        at: HostTime(at),
        event: AppleDeviceEvent::Pointer {
            phase: PointerPhase::Down,
            at: [1.0, 1.0],
        },
    }
}

fn made(kept: &[u8]) -> Made<AppleDeviceEvent> {
    made_as(kept, ID, WallTime(0), Seed::None)
}

/// Two samples 17 ms apart, taken by a frame two ticks after the last,
/// land on the two ticks their stamps choose (A5).
fn samples_land_on_their_ticks(seed: Seed) -> Result<(), String> {
    let mut w = world(seed);
    frame(&mut w, T0);
    w.admit(down(T0 + 5 * MS)).unwrap();
    w.admit(down(T0 + 22 * MS)).unwrap();
    let answer = frame(&mut w, T0 + 33_400_000);
    let t = tally(&w.sim);
    if answer.inputs.admitted != 2 || t.taps != 2 {
        return Err(format!("{t:?}, {:?}", answer.inputs));
    }
    if t.second_tap != t.first_tap + 1 {
        return Err(format!("the samples ran on ticks {t:?}"));
    }
    Ok(())
}

#[test]
fn coalesced_samples_land_on_their_own_ticks() {
    samples_land_on_their_ticks(Seed::None).unwrap();
}

#[test]
fn seeded_one_tick_a_frame_is_refused() {
    let why = samples_land_on_their_ticks(Seed::OneTick).unwrap_err();
    assert!(why.starts_with("the samples ran on ticks"), "{why}");
}

/// A skipped present is drawn again on the next frame, with no tick and no
/// input run again (A10), for either form of the reply.
fn skipped_present_is_redrawn(seed: Seed, body: ReplyBody) -> Result<(), String> {
    let mut w = world(seed);
    if frame(&mut w, T0).picture.is_none() {
        return Err("the first frame drew nothing".into());
    }
    let tick = w.sim.tick();
    if frame(&mut w, T0 + 17 * MS).picture.is_some() {
        return Err("a frame with nothing owed drew".into());
    }
    w.replies(&[Reply {
        submission: SubmissionId(1),
        generation: 1,
        body,
    }]);
    let again = frame(&mut w, T0 + 34 * MS);
    if again.picture.is_none() {
        return Err("the owed picture was not drawn again".into());
    }
    if w.sim.tick() != tick || again.inputs != Counts::default() {
        return Err("the redraw ticked or counted input again".into());
    }
    Ok(())
}

#[test]
fn a_skipped_present_redraws_the_owed_picture_without_ticking() {
    for body in [
        ReplyBody::PresentSkipped {
            surface: SurfaceId(1),
        },
        ReplyBody::Presentation(Presentation::PresentSkipped),
    ] {
        skipped_present_is_redrawn(Seed::None, body).unwrap();
    }
}

#[test]
fn seeded_an_ignored_skip_is_refused() {
    let body = ReplyBody::PresentSkipped {
        surface: SurfaceId(1),
    };
    assert_eq!(
        skipped_present_is_redrawn(Seed::IgnoreSkip, body),
        Err("the owed picture was not drawn again".into())
    );
}

#[test]
fn a_waiting_post_is_saved_and_replays_on_the_restored_first_tick() {
    let mut w = world(Seed::None);
    frame(&mut w, T0);
    w.admit(Input::Post {
        at: HostTime(T0 + MS),
        text: "\u{1}origin:tool\u{1}inc",
    })
    .unwrap();
    w.state(Event::Interrupt, WallTime(77)).unwrap();
    let saved = w.save(WallTime(78)).unwrap();
    let read = Envelope::read::<Tallies>(&saved, ID, false).unwrap();
    assert_eq!(read.absent_since, Some(WallTime(77)));
    assert_eq!(tally(&read.sim).ticks, 1);
    let Made::Ready {
        mut world,
        occupancy,
    } = made(&saved)
    else {
        panic!("a whole envelope was set aside");
    };
    assert_eq!(occupancy.entries, 1);
    let answer = frame(world.as_mut(), T0 + 100 * MS);
    assert_eq!(answer.inputs.admitted, 0, "a carried post owes no stamp");
    assert_eq!(answer.occupancy.entries, 0);
    let mut out = String::new();
    world.record(&mut out).unwrap();
    assert_eq!(out, r#"{"_origin":"tool","value":1}"#);
}

#[test]
fn a_refused_envelope_is_set_aside_beside_a_fresh_world() {
    let mut w = world(Seed::None);
    frame(&mut w, T0);
    let saved = w.save(WallTime(5)).unwrap();
    let mut version = saved.clone();
    version[4] = 9;
    let mut longer = saved.clone();
    longer.push(0);
    let shorter = saved[..saved.len() - 1].to_vec();
    for bad in [b"nope".to_vec(), version, longer, shorter] {
        match made(&bad) {
            Made::SetAside { why, occupancy, .. } => {
                assert!(why.0.contains("set aside"), "{}", why.0);
                assert_eq!(occupancy.entries, 0);
            }
            Made::Ready { .. } => panic!("a refused envelope was taken"),
        }
    }
}

/// At 60 Hz, with the previous target T, the next T + 33.4 ms and the
/// update taken at T + 29.4 ms, a sample at T + 15 ms is less than a tick
/// older than the taking: it lands on the second of the two due ticks (A5).
/// Answers the tick it ran on.
fn tick_of_a_sample(seed: Seed) -> u64 {
    let mut w = world(seed);
    frame(&mut w, T0);
    w.admit(down(T0 + 15 * MS)).unwrap();
    frame(&mut w, T0 + 33_400_000);
    let t = tally(&w.sim);
    assert_eq!((t.taps, t.ticks), (1, 3), "two ticks ran after the first");
    t.first_tap
}

#[test]
fn a_sample_is_placed_against_when_the_update_was_taken() {
    assert_eq!(tick_of_a_sample(Seed::None), 2);
}

#[test]
fn seeded_placement_against_the_last_due_tick_is_refused() {
    assert_eq!(tick_of_a_sample(Seed::PlaceFromLastTick), 1);
}

#[test]
fn focus_edges_gate_device_samples_in_timestamp_order() {
    let mut w = world(Seed::None);
    frame(&mut w, T0);
    w.admit(down(T0 + MS)).unwrap();
    w.admit(Input::Focus {
        at: HostTime(T0 + 2 * MS),
        focused: false,
    })
    .unwrap();
    w.admit(down(T0 + 3 * MS)).unwrap();
    w.admit(key("jump", true, T0 + 4 * MS)).unwrap();
    frame(&mut w, T0 + 17 * MS);
    let lost = tally(&w.sim);
    w.admit(Input::Focus {
        at: HostTime(T0 + 20 * MS),
        focused: true,
    })
    .unwrap();
    w.admit(down(T0 + 21 * MS)).unwrap();
    w.admit(key("jump", true, T0 + 22 * MS)).unwrap();
    frame(&mut w, T0 + 34 * MS);
    let gained = tally(&w.sim);
    assert_eq!((lost.taps, lost.cancels, lost.jump_held), (1, 1, false));
    assert_eq!(
        (gained.taps, gained.cancels, gained.jump_held),
        (2, 1, true)
    );
}

/// The restored and the live world both release held input on their first
/// resumed tick, even when the host has no new samples to deliver.
fn holds_after_suspension(seed: Seed) -> [(bool, u32); 2] {
    let mut w = world(seed);
    frame(&mut w, T0);
    w.admit(key("jump", true, T0 + MS)).unwrap();
    w.admit(down(T0 + 2 * MS)).unwrap();
    frame(&mut w, T0 + 17 * MS);
    assert!(tally(&w.sim).jump_held, "the press ran");
    let saved = w.save(WallTime(5)).unwrap();
    let mut restored = ready(made_as(&saved, ID, WallTime(6), Seed::None));
    frame(restored.as_mut(), T0 + 100 * MS);
    let after = saved_tally(restored.as_mut());

    let mut live = world(seed);
    frame(&mut live, T0);
    live.admit(key("jump", true, T0 + MS)).unwrap();
    live.admit(down(T0 + 2 * MS)).unwrap();
    frame(&mut live, T0 + 17 * MS);
    live.state(Event::Interrupt, WallTime(5)).unwrap();
    live.state(Event::Restore, WallTime(6)).unwrap();
    let resumed = frame(&mut live, T0 + 50 * MS);
    assert_eq!(resumed.next, Next::Rest);
    [after, tally(&live.sim)].map(|t| (t.jump_held, t.cancels))
}

#[test]
fn a_held_key_and_contact_do_not_survive_a_suspension() {
    assert_eq!(holds_after_suspension(Seed::None), [(false, 1); 2]);
}

#[test]
fn seeded_holds_kept_through_a_save_and_an_interruption_are_refused() {
    assert_eq!(holds_after_suspension(Seed::KeepHeld), [(true, 0); 2]);
}

/// A save another identity wrote is set aside beside a fresh world, whose
/// first tick starts from nothing.
fn another_identity(seed: Seed) -> Result<(), String> {
    let mut w = world(Seed::None);
    frame(&mut w, T0);
    w.admit(Input::Post {
        at: HostTime(T0 + MS),
        text: "inc",
    })
    .unwrap();
    frame(&mut w, T0 + 17 * MS);
    let saved = w.save(WallTime(5)).unwrap();
    let other = Identity {
        logic: ID.logic + 1,
        ..ID
    };
    match made_as(&saved, other, WallTime(6), seed) {
        Made::SetAside { why, mut fresh, .. } => {
            if !why.0.contains("does not continue") {
                return Err(why.0);
            }
            frame(fresh.as_mut(), T0 + 100 * MS);
            let t = saved_tally_as(fresh.as_mut(), other);
            (t.value == 0 && t.ticks == 1)
                .then_some(())
                .ok_or_else(|| format!("the fresh world is {t:?}"))
        }
        Made::Ready { .. } => Err("a save of another identity mounted live".into()),
    }
}

fn saved_tally_as(w: &mut dyn World<AppleDeviceEvent>, identity: Identity) -> Tally {
    let bytes = w.save(WallTime(1)).unwrap();
    tally(
        &Envelope::read::<Tallies>(&bytes, identity, false)
            .unwrap()
            .sim,
    )
}

#[test]
fn a_save_of_another_identity_is_set_aside() {
    another_identity(Seed::None).unwrap();
}

#[test]
fn seeded_a_save_loaded_whatever_its_identity_is_refused() {
    assert_eq!(
        another_identity(Seed::AnyIdentity),
        Err("a save of another identity mounted live".into())
    );
}

/// Hide at 10, interrupt at 12, show at 20 and restore at 30 (milliseconds
/// of wall time) are one absence of 20 ms. Answers what the first tick
/// after it and the next were told.
fn told_after_an_overlap(seed: Seed) -> (u64, u64) {
    let mut w = world(seed);
    frame(&mut w, T0);
    for (event, ms) in [
        (Event::Hide, 10),
        (Event::Interrupt, 12),
        (Event::Show, 20),
        (Event::Restore, 30),
    ] {
        w.state(event, WallTime(ms * MS)).unwrap();
    }
    frame(&mut w, T0 + 100 * MS);
    let first = tally(&w.sim).away;
    w.admit(Input::Post {
        at: HostTime(T0 + 101 * MS),
        text: "inc",
    })
    .unwrap();
    frame(&mut w, T0 + 117 * MS);
    (first, tally(&w.sim).away)
}

#[test]
fn an_overlapping_absence_is_told_once_on_the_next_tick() {
    assert_eq!(told_after_an_overlap(Seed::None), (20, 0));
}

#[test]
fn seeded_an_absence_ended_uncounted_is_refused() {
    assert_eq!(told_after_an_overlap(Seed::ForgetAbsence), (0, 0));
}

/// One save taken while hidden since 10 ms, and one taken after a hide at
/// 10 and a show at 25 before any tick: a mount at 45 ms tells its first
/// tick 35 and 15. Answers what each was told.
fn told_after_a_restore(seed: Seed) -> [u64; 2] {
    let mut hidden = world(Seed::None);
    frame(&mut hidden, T0);
    hidden.state(Event::Hide, WallTime(10 * MS)).unwrap();
    let open = hidden.save(WallTime(11 * MS)).unwrap();
    let mut back = world(Seed::None);
    frame(&mut back, T0);
    back.state(Event::Hide, WallTime(10 * MS)).unwrap();
    back.state(Event::Show, WallTime(25 * MS)).unwrap();
    let untold = back.save(WallTime(26 * MS)).unwrap();
    [open, untold].map(|bytes| {
        let mut w = ready(made_as(&bytes, ID, WallTime(45 * MS), seed));
        frame(w.as_mut(), T0 + 100 * MS);
        saved_tally(w.as_mut()).away
    })
}

#[test]
fn a_restored_save_tells_the_absence_it_carried() {
    assert_eq!(told_after_a_restore(Seed::None), [35, 15]);
}

#[test]
fn seeded_a_restored_open_absence_ended_uncounted_is_refused() {
    assert_eq!(told_after_a_restore(Seed::ForgetAbsence), [0, 15]);
}

#[test]
fn the_kept_origin_leads_the_record() {
    assert_eq!(with_origin("{}", Origin::Tool), r#"{"_origin":"tool"}"#);
    assert_eq!(
        with_origin(r#" { "a":1}"#, Origin::Wake),
        r#"{"_origin":"wake","a":1}"#
    );
    assert_eq!(with_origin(r#"{"a":1}"#, Origin::App), r#"{"a":1}"#);
}

#[cfg(exact_game_two_contacts)]
#[test]
fn losing_focus_cancels_each_queued_contact_at_its_last_position() {
    use exact_game_core::ContactSlot::{First, Second};
    use PointerPhase::{Cancel, Down, Move};
    let mut w = world(Seed::None);
    frame(&mut w, T0);
    let _recording = w.sim.record_inputs();
    let contact = |time, slot, phase, x| Input::Device {
        at: HostTime(T0 + time * MS),
        event: AppleDeviceEvent::Contact {
            slot,
            phase,
            at: [x, 1.],
        },
    };
    for sample in [
        contact(1, First, Down, 10.),
        contact(2, Second, Down, 20.),
        contact(3, First, Move, 30.),
        contact(4, Second, Move, 40.),
        Input::Focus {
            at: HostTime(T0 + 5 * MS),
            focused: false,
        },
        contact(6, Second, Down, 50.),
    ] {
        w.admit(sample).unwrap();
    }
    frame(&mut w, T0 + 17 * MS);
    let samples: Vec<_> = w
        .sim
        .inputs_queued(0)
        .unwrap()
        .into_iter()
        .filter_map(|(_, e)| {
            let InputKind::Contact(slot, pointer) = e.kind else {
                return None;
            };
            Some((slot, pointer.phase, pointer.position[0]))
        })
        .collect();
    assert_eq!(
        samples,
        [
            (First, Down, 640),
            (Second, Down, 1280),
            (First, Move, 1920),
            (Second, Move, 2560),
            (First, Cancel, 1920),
            (Second, Cancel, 2560),
        ]
    );
    assert!(w.sim.contact_cancellations().is_empty());
}
