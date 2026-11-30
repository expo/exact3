use super::{axis, down, game, up};
use exact_game_arena_shooter::{ArenaShooter, Args, Mode, IDENTITY};
use exact_game_core::{data::Hasher, Sim, Tick};
pub const END: u64 = 1080;
pub const MID: u64 = END / 2;
pub fn digest(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

/// Range start, duel start, midpoint, endpoint and save digest, then the four-way endpoint.
pub fn histories(on_load: impl FnOnce(&mut Sim)) -> [u64; 6] {
    let range = game(Mode::Range).hash();
    let mut straight = game(Mode::Duel);
    let initial = straight.hash();
    for _ in 0..2 {
        down(&mut straight, "fire");
        straight.step(MID);
        up(&mut straight, "fire");
    }
    let mut split = game(Mode::Duel);
    assert_eq!(split.hash(), initial);
    down(&mut split, "fire");
    split.step(MID);
    up(&mut split, "fire");
    let middle = split.hash();
    let midway = split.save();
    drop(split);
    let mut restored = Sim::load::<ArenaShooter>(&midway).unwrap();
    assert_eq!(restored.hash(), middle);
    assert_eq!(restored.save(), midway);
    on_load(&mut restored);
    down(&mut restored, "fire");
    restored.step(END - MID);
    up(&mut restored, "fire");
    let mut fresh = game(Mode::Duel);
    assert_eq!(fresh.hash(), initial);
    for _ in 0..2 {
        down(&mut fresh, "fire");
        for _ in 0..MID {
            fresh.step(1);
        }
        up(&mut fresh, "fire");
    }
    let end = straight.hash();
    let saved = straight.save();
    for s in [restored, fresh] {
        assert_eq!(s.tick(), Tick(END));
        assert_eq!(s.hash(), end, "continuation world");
        assert!(s.save() == saved, "continuation save");
    }
    let mut battle = four(FOUR_WAY_SEED);
    for tick in 0..FOUR_WAY_TICKS {
        script(&mut battle, tick);
        battle.step(1);
    }
    [range, initial, middle, end, digest(&saved), battle.hash()]
}

pub const FOUR_WAY_SEED: u64 = 105;
pub const FOUR_WAY_TICKS: u64 = 3600;
pub fn four(seed: u64) -> Sim {
    Sim::new::<ArenaShooter>(
        Args {
            opponents: 3,
            ..Mode::FreeForAll.into()
        },
        seed,
        IDENTITY,
    )
    .unwrap()
}
/// A ten-Hz input script over 120 Hz simulation, including both edges of taps.
pub fn script(s: &mut Sim, tick: u64) {
    if !tick.is_multiple_of(12) {
        return;
    }
    let k = tick / 12;
    axis(
        s,
        "move",
        [[-1., 0.], [1., 0.], [0., 1.]][(k / 7 % 3) as usize],
    );
    axis(s, "look", [if k % 20 < 10 { 0.46 } else { -0.51 }, 0.]);
    for (period, phase, action) in [
        (13, 0, "jump"),
        (17, 5, "slide"),
        (50, 25, "rocket"),
        (50, 30, "rifle"),
    ] {
        if k % period == phase {
            down(s, action);
            up(s, action);
        }
    }
    if k % 17 == 4 {
        down(s, "sprint");
    } else if k % 17 == 7 {
        up(s, "sprint");
    }
    if k.is_multiple_of(4) {
        down(s, "fire");
    } else if k % 4 == 2 {
        up(s, "fire");
    }
}
