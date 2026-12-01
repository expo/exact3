//! Wall time for one fixed tick. Refill and inspection happen outside each sample.
mod support;
use exact_game_arena_shooter::{
    round::Round,
    weapons::{self, Rocket},
    ArenaShooter, Mode, IDENTITY,
};
use exact_game_core::{
    math::{self, Vec3},
    Sim,
};
use std::time::Instant;

fn fill(sim: &mut Sim, serial: &mut u32) {
    sim.edit(|w| {
        let flying: Vec<_> = w
            .query::<&Rocket>()
            .iter()
            .map(|(e, r)| (e, r.owner))
            .collect();
        for &(e, _) in flying
            .iter()
            .filter(|(_, owner)| *owner == 31)
            .take(flying.len().saturating_sub(100))
        {
            w.despawn(e);
        }
        for _ in flying.len()..100 {
            *serial += 1;
            let angle = *serial as f32 * 2.399;
            let dir = Vec3::new(
                math::cos(angle),
                0.35 + 0.3 * math::sin(*serial as f32),
                math::sin(angle),
            )
            .normalize_or_zero();
            weapons::spawn_rocket(w, 31, Vec3::new(0., 3.5, 0.) + dir * 3.2, dir * 12.);
        }
        assert_eq!(w.query::<&Rocket>().iter().count(), 100);
    });
}
#[test]
#[ignore = "optimized tick measurement"]
fn eight_fighters_over_a_thousand_ticks() {
    for rockets in [false, true] {
        let mut s = Sim::new::<ArenaShooter>(Mode::FreeForAll.into(), 11, IDENTITY).unwrap();
        support::down(&mut s, "fire");
        let mut samples = Vec::with_capacity(1000);
        let mut serial = 0;
        let mut frozen = 0;
        for i in 0..1120 {
            if rockets {
                fill(&mut s, &mut serial);
            }
            if i >= 120 && s.world().resource::<Round>().winner.is_some() {
                frozen += 1;
            }
            let start = Instant::now();
            s.step(1);
            let ns = start.elapsed().as_nanos();
            if i >= 120 {
                samples.push(ns);
            }
        }
        samples.sort_unstable();
        let median = (samples[499] + samples[500]) as f64 / 2000.;
        println!(
            "eight fighters, {}: median {median:.2} us, worst {:.2} us, {frozen} held ticks",
            if rockets {
                "100 rockets"
            } else {
                "ordinary fire"
            },
            samples[999] as f64 / 1000.
        );
    }
}
