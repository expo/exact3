use exact_game_core::data;
use exact_game_lantern_field::{start, Args, LanternField};
use exact_game_web::Session;
use std::time::Instant;

#[test]
#[ignore = "records paired release timings"]
fn measure() {
    let args = Args {
        moths: 400,
        ..Args::default()
    };
    let mut sim = start(args, 44);
    sim.step(60);
    let started = Instant::now();
    sim.step(600);
    let tick_ns = started.elapsed().as_nanos() / 600;

    let mut session = Session::new(1, 1);
    session.bytes = data::encode(&args);
    session.bytes.extend(44u64.to_le_bytes());
    assert_eq!(session.make::<LanternField>(), 0, "{}", session.message);
    assert_eq!(
        session.attach(0, 640.0, 360.0, 1.0),
        0,
        "{}",
        session.message
    );
    assert_eq!(session.advance(60), 0, "{}", session.message);
    let started = Instant::now();
    for _ in 0..600 {
        assert_eq!(session.advance(1), 0, "{}", session.message);
        assert_eq!(session.frame(0, 1.0), 0, "{}", session.message);
    }
    let frame_ns = started.elapsed().as_nanos() / 600;
    println!("tick_ns={tick_ns} frame_ns={frame_ns}");
}

/// The page's start: a renderer as the page makes it, and every producer
/// registered on it, nine times; each run's nanoseconds.
#[test]
#[ignore = "records paired release timings"]
fn measure_start() {
    use exact_game_web::WebGame;
    let runs: Vec<String> = (0..9)
        .map(|_| {
            let started = Instant::now();
            let mut renderer = LanternField::renderer(1, 1);
            LanternField::producers(&mut renderer);
            let ns = started.elapsed().as_nanos();
            drop(std::hint::black_box(renderer));
            ns.to_string()
        })
        .collect();
    println!("start-lantern-field {}", runs.join(" "));
}
