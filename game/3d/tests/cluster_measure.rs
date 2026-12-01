//! Ignored native CPU readings; elapsed time is never an acceptance bound.
use crate::room;
#[test]
#[ignore]
fn frame_cpu() {
    for lamps in [16, 128, 256] {
        for moving in [0, 8] {
            let (sim, v, mut r) = room::prepare(
                room::Args {
                    lamps,
                    moving,
                    ..room::Args::default()
                },
                room::solids(),
            );
            room::draw(&sim, &v, &mut r, 1.0, true);
            let start = std::time::Instant::now();
            for i in 0..500 {
                let phase = if moving == 0 {
                    1.0
                } else {
                    (i % 100) as f32 / 100.0
                };
                std::hint::black_box(room::draw(&sim, &v, &mut r, phase, false));
            }
            eprintln!(
                "lamps={lamps} moving=1/{moving} frame_cpu_us={:.3}",
                start.elapsed().as_secs_f64() * 1e6 / 500.0
            );
        }
    }
    eprintln!("fragment GPU time unread: device commands expose no timestamp query");
}
