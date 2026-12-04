//! A rollback's recording holds at most the capsule's byte limit: a confirmation that would
//! carry it over is refused before the simulation confirms anything, and what it holds
//! finishes, decodes and replays.
use super::*;
use crate::Fault;
use exact_game_core::*;

#[derive(Clone, Data)]
struct Ballast(#[data(owned)] Vec<u8>);
components! { resources: [Ballast] }
/// A game whose one resource holds as many bytes as its arguments say.
struct Heavy;
impl Game for Heavy {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(world: &mut World, len: &u32) {
        let mut out = vec![0u8; *len as usize];
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        for chunk in out.chunks_mut(8) {
            s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            let bytes = z.to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        world.insert_resource(Ballast(out));
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}

/// A world of `Heavy` whose recording starts `room` bytes under the limit.
fn heavy(room: usize) -> Sim {
    let small = Sim::new::<Heavy>(0, 9, Identity::default()).unwrap();
    let base = Recorder::start(&small, 1)
        .unwrap()
        .finish()
        .unwrap()
        .encode()
        .len();
    let len = MAX_CAPSULE_BYTES - base - room;
    Sim::new::<Heavy>(len as u32, 9, Identity::default()).unwrap()
}

/// Stated before the run: a rollback recording 600 bytes under the limit, hashed every tick
/// (60 bytes a tick) and confirmed a tick behind, is refused at the confirmation that would
/// carry it over, with E0957, leaving the simulation confirmed where it was; it then
/// finishes at its last confirmed tick, and that capsule decodes and replays to its end.
fn confirmed(fault: Fault) -> Result<u64, String> {
    let mut rollback = Rollback::recording(heavy(600), 8, 1).map_err(|e| e.to_string())?;
    rollback.fault = fault;
    for t in 1..64 {
        rollback.advance([]).map_err(|e| e.to_string())?;
        let before = rollback.sim().confirmed_through();
        if let Err(e) = rollback.confirm(Tick(t - 1)) {
            let after = rollback.sim().confirmed_through();
            if e.code() != "E0957" || after != before {
                return Err(format!(
                    "{} refused, confirmed {before:?} then {after:?}",
                    e.code()
                ));
            }
            let capsule = rollback.into_capsule().map_err(|e| e.to_string())?;
            let read = Capsule::decode(&capsule.encode()).map_err(|e| e.to_string())?;
            let mut replay = Replay::open::<Heavy>(&read, Identity::default()).unwrap();
            replay.step_to(read.end_tick()).map_err(|e| e.to_string())?;
            return Ok(read.end_tick().0);
        }
    }
    Err("no confirmation refused in 64".into())
}

#[test]
fn a_rollback_recording_over_the_limit_is_refused_before_it_confirms() {
    assert_eq!(confirmed(Fault::None), Ok(10));
}

/// The seed: a confirmation that confirms the simulation before it measures the recording.
#[cfg(debug_assertions)]
#[test]
fn seeded_confirmation_before_the_budget_is_refused() {
    assert!(confirmed(Fault::ConfirmBeforeBudget).is_err());
}
