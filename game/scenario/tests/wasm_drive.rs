//! `drive_exports!` runs a portable drive behind exports a game writes no
//! `unsafe` for: the pins it gives are the drive's own, and a drive it cannot run
//! is refused with its reason. Natively here; `game/scenario/tests/wasm_drive.mjs`
//! runs the same exports as wasm, many drives in one instance and a length the
//! instance cannot hold, and `game/scripts/architectures` reads them.
#![forbid(unsafe_code)]

use exact_game_core::*;
use exact_game_scenario::*;

/// A count each tick adds to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Count(pub u64);

components! { resources: [Count], }

struct Counter;

impl Game for Counter {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Count(0));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        w.resource_mut::<Count>().0 += 1;
    }
}

exact_game_scenario::drive_exports!(Counter);

fn encoded() -> Vec<u8> {
    Scenario::new("count", Start::new(&(), 5, Identity::default()))
        .step(Step::advance(3))
        .expect(Expect::pin(Pin::default()))
        .step(Step::advance(4))
        .expect(Expect::pin(Pin::default()))
        .drive()
        .unwrap()
        .encode()
}

/// The pins the exports give for `bytes`, or the refusal's text; the buffer is
/// released either way.
fn exported(bytes: &[u8]) -> Result<Vec<u64>, String> {
    let mut buffer = exact_scenario_drive_buffer(bytes.len() as u32);
    assert_eq!(
        exact_scenario_drive_input(&mut buffer),
        buffer.input.as_mut_ptr()
    );
    buffer.input.copy_from_slice(bytes);
    let result = match exact_scenario_drive_run(&mut buffer) {
        u32::MAX => {
            let len = exact_scenario_drive_refusal_len(&mut buffer) as usize;
            assert_eq!(
                exact_scenario_drive_refusal(&mut buffer),
                buffer.refusal.as_ptr()
            );
            Err(String::from_utf8(buffer.refusal[..len].to_vec()).unwrap())
        }
        n => {
            assert_eq!(exact_scenario_drive_pins(&mut buffer), buffer.pins.as_ptr());
            Ok(buffer.pins[..3 * n as usize].to_vec())
        }
    };
    exact_scenario_drive_release(buffer);
    result
}

#[test]
fn the_exports_give_the_drives_own_pins() {
    let bytes = encoded();
    let pins: Vec<u64> = drive::<Counter>(&bytes)
        .unwrap()
        .iter()
        .flat_map(|h| [h.tick.0, h.world, h.emitted])
        .collect();
    assert_eq!(pins.len(), 6);
    assert_eq!(exported(&bytes), Ok(pins));
}

#[test]
fn seeded_a_drive_cut_short_is_refused_with_its_reason() {
    let bytes = encoded();
    let refused = exported(&bytes[..bytes.len() - 1]).unwrap_err();
    assert!(!refused.is_empty());
}

fn pins(hashes: &[DriveHash]) -> Vec<[u64; 3]> {
    hashes
        .iter()
        .map(|h| [h.tick.0, h.world, h.emitted])
        .collect()
}

/// A drive saved and loaded back at its start and at each pin, and one started again
/// in a process that already ran it, give the pins of the uninterrupted one.
#[test]
fn the_three_histories_give_one_drives_pins() {
    let bytes = encoded();
    let uninterrupted = pins(&drive::<Counter>(&bytes).unwrap());
    assert_eq!(uninterrupted.len(), 2);
    for history in History::ALL {
        let ran = drive_history::<Counter>(&bytes, history).unwrap();
        assert_eq!(pins(&ran), uninterrupted, "{}", history.name());
        assert_eq!(History::named(history.name()), Some(history));
    }
    assert_eq!(History::named("run"), None);
}

/// The check is seen to fail: a load that changes what it loads gives the loaded
/// history other pins from the first, and the other two histories never load.
#[test]
fn seeded_a_loaded_continuation_corrupted_gives_other_pins() {
    let bytes = encoded();
    let corrupt = |save: &[u8]| {
        let mut sim = Sim::load::<Counter>(save).map_err(|error| error.to_string())?;
        sim.edit(|world| world.resource_mut::<Count>().0 += 100);
        Ok(sim)
    };
    let uninterrupted = pins(&drive::<Counter>(&bytes).unwrap());
    let loaded = drive_history_with::<Counter>(&bytes, History::Loaded, &corrupt).unwrap();
    let ticks = |pins: &[[u64; 3]]| pins.iter().map(|pin| pin[0]).collect::<Vec<_>>();
    assert_eq!(ticks(&pins(&loaded)), ticks(&uninterrupted));
    assert_ne!(pins(&loaded)[0][1], uninterrupted[0][1], "the first pin");
    for history in [History::Uninterrupted, History::Restarted] {
        let ran = drive_history_with::<Counter>(&bytes, history, &corrupt).unwrap();
        assert_eq!(pins(&ran), uninterrupted, "{}", history.name());
    }
    let refused = |_: &[u8]| Err("no such save".to_owned());
    let error = drive_history_with::<Counter>(&bytes, History::Loaded, &refused).unwrap_err();
    assert_eq!(
        error,
        "the save made at tick 0 did not load back: no such save"
    );
}

/// What a tick reads from outside its world.
static OUTSIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A game that keeps state outside its world, which no save holds and no start clears.
struct Leaky;

impl Game for Leaky {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Count(0));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let outside = OUTSIDE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        w.resource_mut::<Count>().0 += outside;
    }
}

/// The check is seen to fail: a world started again in a process that already ran
/// the drive gives other pins where a tick reads what the first run left behind.
#[test]
fn seeded_state_outside_the_world_gives_a_restart_other_pins() {
    let bytes = encoded();
    let first = pins(&drive_history::<Leaky>(&bytes, History::Uninterrupted).unwrap());
    let restarted = pins(&drive_history::<Leaky>(&bytes, History::Restarted).unwrap());
    assert_ne!(restarted, first);
}

/// The exports run the history the host names by its number, and a number that
/// names none is refused with the three it could be.
#[test]
fn the_exports_run_the_history_named() {
    let bytes = encoded();
    let uninterrupted: Vec<u64> = pins(&drive::<Counter>(&bytes).unwrap()).concat();
    for number in [0, 1, 2, 7] {
        let mut buffer = exact_scenario_drive_buffer(bytes.len() as u32);
        buffer.input.copy_from_slice(&bytes);
        exact_scenario_drive_history(&mut buffer, number);
        let ran = exact_scenario_drive_run(&mut buffer);
        if number == 7 {
            assert_eq!(ran, u32::MAX);
            let refusal = String::from_utf8(buffer.refusal.clone()).unwrap();
            assert!(refusal.starts_with("the history is none of 0 (uninterrupted), 1 (loaded)"));
        } else {
            assert_eq!(buffer.pins, uninterrupted, "history {number}");
        }
        exact_scenario_drive_release(buffer);
    }
}
