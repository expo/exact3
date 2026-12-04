//! A scenario that records from a world whose starting save would carry its capsule over
//! the replay's byte limit is refused as its outcome, naming E0958, before any line runs.
use exact_game_core::*;
use exact_game_replay::MAX_CAPSULE_BYTES;
use exact_game_scenario::*;

/// A game whose one resource holds as many bytes as its arguments say.
struct Heavy;
#[derive(Clone, Data)]
struct Ballast(#[data(owned)] Vec<u8>);
components! { resources: [Ballast] }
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

/// Stated before the run: a world of one byte over the limit is refused with E0958 and
/// every line reads refused; one well under it records and replays.
#[test]
fn a_recording_from_a_world_over_the_limit_is_the_scenarios_refusal() {
    let run = |len: usize| {
        Scenario::new(
            "oversized",
            Start::new(&(len as u32), 1, Identity::default()),
        )
        .step(Step::advance(2))
        .step(Step::record_replay())
        .run::<Heavy>()
    };
    let over = run(MAX_CAPSULE_BYTES + 1);
    let why = over.outcome().refusal().unwrap_or_default();
    assert!(why.contains("E0958"), "{over}");
    assert!(
        over.lines().iter().all(|l| l.status == Status::Refused),
        "{over}"
    );
    run(1 << 10).assert();
}
