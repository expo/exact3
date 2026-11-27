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

fn readings() -> [Reading; 3] {
    let mut frames = [[[None; 2]; 2]; 3];
    let mut launches = [[None; 3]; 3];
    for line in include_str!("../admission.tsv").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let process = fields[1].parse::<usize>().unwrap() - 1;
        for load in &fields[3..5] {
            let load = triple(load);
            assert!(
                load[0] <= 40.,
                "unqualified load in process {}",
                process + 1
            );
        }
        match fields.as_slice() {
            [
                "frame",
                _,
                workload,
                _,
                _,
                ratio,
                metal_cpu,
                metal_wall,
                metal_off,
                wgpu_cpu,
                wgpu_wall,
                wgpu_off,
            ] => {
                for spread in [
                    ratio, metal_cpu, metal_wall, metal_off, wgpu_cpu, wgpu_wall, wgpu_off,
                ] {
                    let [median, min, max] = triple(spread);
                    assert!(min <= median && median <= max, "{spread}");
                }
                let slot = match *workload {
                    "heavy" => 0,
                    "steady" => 1,
                    _ => panic!("unknown frame workload {workload}"),
                };
                let [cpu, wall] = [[metal_cpu, wgpu_cpu], [metal_wall, wgpu_wall]]
                    .map(|pair| pair.map(|s| triple(s)[0]));
                assert!(frames[process][slot][0].replace(cpu).is_none(), "{line}");
                assert!(frames[process][slot][1].replace(wall).is_none(), "{line}");
            }
            ["launch", _, mode, _, _, time] => {
                let slot = match *mode {
                    "cold" => 0,
                    "wgpu" => 1,
                    "warm" => 2,
                    _ => panic!("unknown launch mode {mode}"),
                };
                assert!(
                    launches[process][slot].replace(number(time)).is_none(),
                    "{line}"
                );
            }
            _ => panic!("malformed admission record: {line}"),
        }
    }
    std::array::from_fn(|i| Reading {
        heavy_cpu: frames[i][0][0].expect("heavy CPU"),
        steady_cpu: frames[i][1][0].expect("steady CPU"),
        steady_wall: frames[i][1][1].expect("steady wall"),
        cold: [
            launches[i][0].expect("cold Metal"),
            launches[i][1].expect("cold control"),
        ],
        warm_metal: launches[i][2].expect("warm Metal"),
    })
}

fn number(text: &str) -> f64 {
    let value = text.parse::<f64>().unwrap();
    assert!(value.is_finite() && value >= 0.0, "{text}");
    value
}

fn triple(text: &str) -> [f64; 3] {
    text.split(',')
        .map(number)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[test]
fn admission_record_has_three_complete_processes() {
    for reading in readings() {
        let _ = misses(reading);
    }
}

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
    let failures: Vec<_> = readings()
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
