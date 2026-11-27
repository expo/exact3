//! LLP 1187 §3 and §8. The hourly instrument takes readings without judging them.
#[derive(Clone, Copy)]
struct Reading {
    // Pairs are Metal and wgpu. Frame values are in microseconds, launch in milliseconds.
    heavy_cpu: [f64; 2],
    steady_cpu: [f64; 2],
    steady_wall: [f64; 2],
    cold: [f64; 2],
    warm_metal: f64,
}

const RECORDED: [Reading; 3] = [
    Reading {
        heavy_cpu: [294.16004, 249.65328],
        steady_cpu: [16.31836, 64.94412],
        steady_wall: [46.92826, 67.23580],
        cold: [204.367333, 383.585250],
        warm_metal: 0.969584,
    },
    Reading {
        heavy_cpu: [300.49914, 255.05002],
        steady_cpu: [17.45846, 67.16664],
        steady_wall: [56.80494, 69.95168],
        cold: [201.372000, 379.896375],
        warm_metal: 0.922708,
    },
    Reading {
        heavy_cpu: [301.07248, 252.62828],
        steady_cpu: [16.79592, 67.04676],
        steady_wall: [57.44744, 72.45418],
        cold: [211.910458, 365.428375],
        warm_metal: 1.007291,
    },
];

fn misses(reading: Reading) -> Vec<(&'static str, f64, f64)> {
    [
        ("2,000-draw CPU (us)", reading.heavy_cpu, 0.85),
        ("steady CPU (us)", reading.steady_cpu, 1.05),
        ("steady wall (us)", reading.steady_wall, 1.0),
        ("cold pipelines (ms)", reading.cold, 0.5),
        (
            "warm pipelines (ms)",
            [reading.warm_metal, reading.cold[0]],
            0.5,
        ),
    ]
    .into_iter()
    .filter_map(|(bar, [metal, control], factor)| {
        assert!(
            metal.is_finite() && metal > 0.0 && control.is_finite() && control > 0.0,
            "missing or invalid {bar} reading"
        );
        let limit = control * factor;
        (metal > limit).then_some((bar, metal, limit))
    })
    .collect()
}

#[test]
#[ignore = "awaited in gpu/metal/awaited.toml"]
fn admission_bars() {
    let failures: Vec<_> = RECORDED
        .into_iter()
        .enumerate()
        .flat_map(|(i, reading)| {
            misses(reading)
                .into_iter()
                .map(move |(bar, actual, limit)| {
                    format!("process {}: {bar} {actual:.5} exceeds {limit:.5}", i + 1)
                })
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_readings_over_each_admission_threshold_are_refused() {
    let at_limit = Reading {
        heavy_cpu: [85., 100.],
        steady_cpu: [105., 100.],
        steady_wall: [100., 100.],
        cold: [50., 100.],
        warm_metal: 25.,
    };
    assert!(misses(at_limit).is_empty());
    for (bar, cross) in [
        (
            "2,000-draw CPU (us)",
            (|r: &mut Reading| r.heavy_cpu[0] += 1.) as fn(&mut Reading),
        ),
        ("steady CPU (us)", |r: &mut Reading| r.steady_cpu[0] += 1.),
        ("steady wall (us)", |r: &mut Reading| r.steady_wall[0] += 1.),
        ("cold pipelines (ms)", |r: &mut Reading| r.cold[0] += 1.),
        ("warm pipelines (ms)", |r: &mut Reading| r.warm_metal += 1.),
    ] {
        let mut over = at_limit;
        cross(&mut over);
        let refused = misses(over);
        let [(actual, value, limit)] = refused.as_slice() else {
            panic!("{bar}: expected exactly one named miss, got {refused:?}");
        };
        assert_eq!((*actual, value - limit), (bar, 1.));
        eprintln!("{bar} refused: {value} > {limit}");
    }
}
