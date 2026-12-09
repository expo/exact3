//! Reduce a failing scene to its smallest form, group the reduced scenes
//! by cause, and run a range of seeds on several threads.
use super::awaited;
use super::laws::drawn;
use super::laws::{self, Finding, Law, SLOP};
use super::scene::{outside, Body, Class, Kind, Scene, Solid};
use super::solid::{gap, Frame, Piece};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn finding(law: Law, value: f64, note: &str) -> Finding {
    Finding {
        law,
        tick: 0,
        pair: (0, 0),
        value,
        bound: 0.,
        note: note.into(),
    }
}

/// Run and judge a scene in this process; a panic or a refused build breaks
/// `Law::Sound`, and a step longer than a second is listed as `Law::Slow`.
pub fn check(scene: &Scene) -> Vec<Finding> {
    let began = Instant::now();
    let ran = std::panic::catch_unwind(|| laws::run(scene).map(|t| laws::judge(scene, &t)));
    // Three runs of every tick: the scene, its loaded twin and its rerun.
    let each = began.elapsed().as_secs_f64() / (3 * scene.ticks) as f64;
    match ran {
        Ok(Ok(mut found)) => {
            if each > 1. {
                found.push(finding(Law::Slow, each, ""));
            }
            if scene.advances > 0 && found.iter().any(|f| f.note == "uncertified") {
                // A pair left uncertified is lawful where its budget ended
                // first (D4): a budget of 256 then decides it.
                let mut wider = scene.clone();
                wider.advances = 256;
                let again =
                    std::panic::catch_unwind(|| laws::run(&wider).map(|t| laws::judge(&wider, &t)));
                if let Ok(Ok(all)) = again {
                    found.retain(|f| {
                        f.note != "uncertified"
                            || all.iter().any(|g| g.law == f.law && g.note == f.note)
                    });
                }
            }
            if let Some(held) = found.iter_mut().find(|f| f.law == Law::Held) {
                // A hold that a wider advance budget lifts is the cap at work.
                let mut wider = scene.clone();
                wider.advances = 256;
                let again =
                    std::panic::catch_unwind(|| laws::run(&wider).map(|t| laws::judge(&wider, &t)));
                if matches!(again, Ok(Ok(all)) if all.iter().all(|f| f.law != Law::Held)) {
                    held.law = Law::Cap;
                }
            }
            found
        }
        Ok(Err(text)) if scene.outside && text.starts_with("SweepDomain") => vec![],
        Ok(Err(_)) => vec![finding(
            Law::Sound,
            1.,
            "the scene is refused before its first step",
        )],
        Err(_) => vec![finding(Law::Sound, 1., "a panic")],
    }
}

/// Answer scenes on standard input, one a line, with their findings: the
/// process a wide run can stop when a step does not end.
pub fn serve() {
    use std::io::{BufRead, Write};
    let (input, mut output) = (std::io::stdin(), std::io::stdout());
    for line in input.lock().lines() {
        let scene = Scene::parse(&line.unwrap().replace(';', "\n"));
        for f in check(&scene) {
            let law = Law::ALL.iter().position(|l| *l == f.law).unwrap();
            let (a, b) = f.pair;
            writeln!(
                output,
                "@ {law} {} {a} {b} {:e} {:e} {}",
                f.tick, f.value, f.bound, f.note
            )
            .unwrap();
        }
        writeln!(output, "@ .").unwrap();
        output.flush().unwrap();
    }
}

/// A child process that checks scenes, stopped and started again when one
/// does not end in time.
pub struct Checker {
    child: std::process::Child,
    input: std::process::ChildStdin,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Checker {
    pub fn start() -> Checker {
        use std::io::BufRead;
        use std::process::Stdio;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "drawn::serve", "--nocapture"])
            .env("DRAWN_SERVE", "1")
            .env_remove("DRAWN_SEEDS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (send, lines) = std::sync::mpsc::channel();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Some(answer) = line.strip_prefix("@ ") {
                    if send.send(answer.to_string()).is_err() {
                        break;
                    }
                }
            }
        });
        Checker {
            input: child.stdin.take().unwrap(),
            child,
            lines,
        }
    }
    /// The scene's findings; a scene that does not answer within `limit`
    /// seconds is `Law::Slow`, stopped, and one that ends the process `Law::Sound`.
    pub fn ask(&mut self, scene: &Scene, limit: u64) -> Vec<Finding> {
        use std::io::Write;
        use std::sync::mpsc::RecvTimeoutError;
        let sent = writeln!(
            self.input,
            "{}",
            scene.to_string().trim_end().replace('\n', ";")
        );
        let mut found = Vec::new();
        let failed = loop {
            if sent.is_err() {
                break RecvTimeoutError::Disconnected;
            }
            match self.lines.recv_timeout(Duration::from_secs(limit)) {
                Ok(line) if line == "." => return found,
                Ok(line) => {
                    let t: Vec<&str> = line.splitn(7, ' ').collect();
                    found.push(Finding {
                        law: Law::ALL[t[0].parse::<usize>().unwrap()],
                        tick: t[1].parse().unwrap(),
                        pair: (t[2].parse().unwrap(), t[3].parse().unwrap()),
                        value: t[4].parse().unwrap(),
                        bound: t[5].parse().unwrap(),
                        note: t.get(6).unwrap_or(&"").to_string(),
                    });
                }
                Err(e) => break e,
            }
        };
        let _ = self.child.kill();
        let _ = self.child.wait();
        *self = Checker::start();
        match failed {
            RecvTimeoutError::Timeout => vec![finding(Law::Slow, limit as f64, awaited::STOPPED)],
            RecvTimeoutError::Disconnected => vec![finding(Law::Sound, 1., "the process ended")],
        }
    }
}

impl Drop for Checker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn coarse(x: f32, grid: f32) -> f32 {
    (x / grid).round() * grid
}

/// Every scene one edit simpler than this one.
fn simpler(scene: &Scene) -> Vec<Scene> {
    let mut out = Vec::new();
    let mut offer = |edit: &dyn Fn(&mut Scene)| {
        let mut s = scene.clone();
        edit(&mut s);
        if s != *scene {
            out.push(s);
        }
    };
    if scene.bodies.len() > 1 {
        for i in (0..scene.bodies.len()).rev() {
            offer(&|s| drop(s.bodies.remove(i)));
        }
    }
    offer(&|s| s.ticks = 1);
    offer(&|s| s.ticks = (s.ticks - 1).max(1));
    offer(&|s| s.origin = [0.; 3]);
    offer(&|s| s.origin[1] = 0.);
    offer(&|s| s.friction = 0.);
    offer(&|s| s.substeps = 1);
    offer(&|s| s.advances = 16);
    for i in 0..scene.bodies.len() {
        offer(&|s| s.bodies[i].spin = 0.);
        offer(&|s| (s.bodies[i].turn, s.bodies[i].axis) = (0., 0));
        offer(&|s| s.bodies[i].swept = false);
        offer(&|s| s.bodies[i].v = [0.; 3]);
        offer(&|s| {
            let b = &mut s.bodies[i];
            if b.kind == Kind::Prescribed && !b.moving() {
                (b.kind, b.swept) = (Kind::Fixed, false);
            }
        });
        offer(&|s| {
            let b = &mut s.bodies[i];
            b.solid = match b.solid.clone() {
                Solid::Compound(s) => Solid::Box([s, s * 0.5, s]),
                Solid::Capsule(r, _) => Solid::Round(r),
                Solid::Box(h) if h.iter().all(|x| *x >= 0.005) => Solid::Box([0.5; 3]),
                Solid::Round(_) => Solid::Round(0.25),
                Solid::Terrain(mut p) if !scene.spatial && p.len() > 4 => {
                    p.remove(2);
                    Solid::Terrain(p)
                }
                other => other,
            }
        });
        for c in 0..3 {
            offer(&|s| s.bodies[i].v[c] = 0.);
            offer(&|s| s.bodies[i].v[c] = coarse(s.bodies[i].v[c], 1.));
            offer(&|s| s.bodies[i].at[c] = 0.);
            offer(&|s| s.bodies[i].at[c] = coarse(s.bodies[i].at[c], 0.25));
        }
    }
    out
}

fn size(scene: &Scene) -> (usize, usize) {
    (scene.bodies.len(), scene.to_string().len())
}

/// Shrink a scene while it still breaks the law in the same way, one edit
/// at a time, asking `check` for each candidate's findings.
pub fn reduce(
    scene: &Scene,
    law: Law,
    check: &mut dyn FnMut(&Scene) -> Vec<Finding>,
) -> Option<(Scene, Finding)> {
    let first = check(scene).into_iter().find(|f| f.law == law)?;
    let mut best = (scene.clone(), first);
    // An edit may not sink one solid into another where none began so.
    let began_deep = deep_start(scene);
    let (mut runs, began) = (0, Instant::now());
    'again: loop {
        for candidate in simpler(&best.0) {
            if !began_deep && deep_start(&candidate) {
                continue;
            }
            runs += 1;
            if runs > 400 || began.elapsed() > Duration::from_secs(30) {
                break 'again;
            }
            let same = |f: &Finding| f.law == law && f.note == best.1.note;
            if let Some(found) = check(&candidate).into_iter().find(same) {
                best = (candidate, found);
                continue 'again;
            }
        }
        break;
    }
    Some(best)
}

fn first_frames(scene: &Scene) -> Vec<Frame> {
    scene
        .bodies
        .iter()
        .map(|b| laws::frame(&laws::first_pose(scene, b)))
        .collect()
}

fn deep_start(scene: &Scene) -> bool {
    laws::deep(scene, &first_frames(scene))
}

fn touches(pieces: &[Vec<Piece>], i: usize, j: usize, planar: bool) -> bool {
    pieces[i].iter().any(|p| {
        pieces[j]
            .iter()
            .any(|q| gap(p, q, [0.; 3], planar).0 <= SLOP)
    })
}

/// The cells of the product a scene draws, one for each body of a drawn kind.
pub fn cells(scene: &Scene) -> Vec<[u8; 9]> {
    let pieces: Vec<Vec<Piece>> = scene
        .bodies
        .iter()
        .zip(first_frames(scene))
        .map(|(b, f)| b.solid.pieces(&f, scene.spatial))
        .collect();
    let planar = !scene.spatial;
    let n = scene.bodies.len();
    let carried: Vec<bool> = (0..n)
        .map(|i| {
            scene.bodies[i].kind == Kind::Dynamic
                && (0..n).any(|j| {
                    let o = &scene.bodies[j];
                    j != i
                        && o.kind == Kind::Prescribed
                        && o.moving()
                        && touches(&pieces, i, j, planar)
                })
        })
        .collect();
    let mut out = Vec::new();
    for (i, b) in scene.bodies.iter().enumerate() {
        let kind = match (b.kind, b.swept) {
            (Kind::Dynamic, true) => 0,
            (Kind::Prescribed, true) => 1,
            (Kind::Fixed, _) => 2,
            _ => continue,
        };
        let motion = if carried[i] {
            4
        } else if b.kind == Kind::Fixed || !b.moving() {
            0
        } else if b.spin != 0. {
            2
        } else if b.kind == Kind::Prescribed {
            3
        } else {
            1
        };
        let others = (0..n).filter(|j| *j != i);
        let state = if others.clone().any(|j| carried[j]) {
            2
        } else if others.clone().any(|j| scene.bodies[j].moving()) {
            1
        } else {
            0
        };
        let fast = b.v.iter().fold(0f32, |m, x| m.max(x.abs()));
        let speed = if !b.moving() || fast < 1. {
            0
        } else if fast < 1000. {
            1
        } else {
            2
        };
        out.push([
            kind,
            b.solid.class(scene.spatial) as u8,
            motion,
            (n - 1).min(3) as u8,
            state,
            (scene.origin != [0.; 3]) as u8,
            speed,
            (scene.advances == 0) as u8,
            (scene.substeps == 4) as u8,
        ]);
    }
    out
}

fn tag(scene: &Scene, b: &Body) -> String {
    let kind = ["fixed", "prescribed", "dynamic"][b.kind as usize];
    let class = match b.solid.class(scene.spatial) {
        Class::Round | Class::Capsule => "round",
        Class::Box | Class::Compound => "box",
        Class::Plate => "plate",
        Class::Chain => "chain",
        Class::Mesh => "mesh",
    };
    let motion = match (b.moving(), b.spin != 0.) {
        (false, _) => "",
        (true, false) => " moving",
        (true, true) => " spinning",
    };
    let swept = if b.swept { " swept" } else { "" };
    format!("{kind}{swept} {class}{motion}")
}

/// What a reduced scene is grouped under: its law and what the finding
/// says of it, whether a thin solid is named, and whether the reduction
/// could give it neither near coordinates nor the default advances; then,
/// within the cause, the bodies the finding names and what stands beside them.
pub fn cause(scene: &Scene, f: &Finding) -> (String, String) {
    let n = scene.bodies.len();
    let of = [f.pair.0.min(n - 1), f.pair.1.min(n - 1)];
    let mut named = vec![tag(scene, &scene.bodies[of[0]])];
    if of[1] != of[0] {
        named.push(tag(scene, &scene.bodies[of[1]]));
    }
    named.sort();
    let rest: BTreeSet<String> = (0..n)
        .filter(|i| !of.contains(i))
        .map(|i| tag(scene, &scene.bodies[i]))
        .collect();
    let mut text = format!("{:?}", f.law);
    if !f.note.is_empty() {
        write!(text, " ({})", f.note).unwrap();
    }
    let thin = of.iter().any(|i| {
        let class = scene.bodies[*i].solid.class(scene.spatial);
        matches!(class, Class::Plate | Class::Chain | Class::Mesh)
    });
    for (on, word) in [
        (thin, "a plate, chain or mesh"),
        (scene.advances == 0, "no advances"),
        (scene.origin != [0.; 3], "far"),
    ] {
        if on {
            write!(text, "; {word}").unwrap();
        }
    }
    let mut bodies = named.join(" and ");
    if !rest.is_empty() {
        let rest: Vec<String> = rest.into_iter().collect();
        write!(bodies, "; beside {}", rest.join(", ")).unwrap();
    }
    (text, bodies)
}

struct Group {
    scenes: u64,
    seeds: Vec<u64>,
    /// How many scenes of the cause reduce to each set of bodies.
    bodies: BTreeMap<String, u64>,
    smallest: Scene,
    finding: Finding,
}

/// The tree's binary64 replay judge, read as a black box on the published
/// poses of a scene: the excess it reports over the slop, if it is built.
fn second_opinion(scene: &Scene) -> Option<String> {
    let judge = std::env::var_os("DRAWN_JUDGE")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let target = std::env::var_os("CARGO_TARGET_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")
                });
            let mut found: Vec<_> = std::fs::read_dir(target.join("sweep-replay"))
                .ok()?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("judge-"))
                })
                .collect();
            found.sort();
            found.pop()
        })?;
    let trace = laws::run(scene).ok()?;
    let mut geo = String::new();
    let seven = |p: &exact_game_core::math::Pose| {
        let (t, q) = (p.translation, p.rotation);
        [t.x, t.y, t.z, q.w, q.x, q.y, q.z]
            .map(|x| format!(" {x:e}"))
            .concat()
    };
    let mut order = Vec::new();
    for (i, b) in scene.bodies.iter().enumerate() {
        if matches!(b.solid, Solid::Terrain(_)) {
            let frame = laws::frame(&trace.shots[0].poses[i]);
            for piece in b.solid.pieces(&frame, scene.spatial) {
                let super::solid::Form::Face(points, _) = &piece.form else {
                    continue;
                };
                let p: Vec<_> = points.iter().map(|p| piece.at.place(*p)).collect();
                let line = |t: [[f64; 3]; 3]| {
                    let all: Vec<String> = t
                        .iter()
                        .flatten()
                        .map(|x| format!("{:e}", *x as f32))
                        .collect();
                    format!("T {}\n", all.join(" "))
                };
                if p.len() == 3 {
                    geo += &line([p[0], p[1], p[2]]);
                } else {
                    let z = |p: [f64; 3], z: f64| [p[0], p[1], z];
                    let v = [z(p[0], -10.), z(p[0], 10.), z(p[1], 10.), z(p[1], -10.)];
                    geo += &line([v[0], v[1], v[2]]);
                    geo += &line([v[0], v[2], v[3]]);
                }
            }
            continue;
        }
        order.push(i);
    }
    let mut solids = String::new();
    for &i in &order {
        writeln!(solids, "S {}{}", i, seven(&trace.shots[0].poses[i])).unwrap();
        for (form, at) in scene.bodies[i].solid.parts() {
            let (kind, h) = match form {
                Ok((r, 0.)) => (0, [r, 0., 0.]),
                Ok((r, h)) => (1, [r, h, 0.]),
                Err(h) => (2, h),
            };
            writeln!(
                solids,
                "G {kind} {:e} {:e} {:e} {:e} {:e} {:e} 1 0 0 0",
                h[0], h[1], h[2], at[0], at[1], at[2]
            )
            .unwrap();
        }
    }
    let mut bin = Vec::new();
    for shot in &trace.shots[1..] {
        bin.extend(2u32.to_le_bytes());
        for &i in &order {
            let (t, q) = (shot.poses[i].translation, shot.poses[i].rotation);
            for x in [t.x, t.y, t.z, q.w, q.x, q.y, q.z] {
                bin.extend(x.to_le_bytes());
            }
        }
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stem = std::env::temp_dir().join(format!(
        "drawn-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(stem.with_extension("geo"), solids + &geo).ok()?;
    std::fs::write(stem.with_extension("bin"), bin).ok()?;
    let output = std::process::Command::new(judge).arg(&stem).output().ok()?;
    let _ = std::fs::remove_file(stem.with_extension("geo"));
    let _ = std::fs::remove_file(stem.with_extension("bin"));
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let fields: Vec<&str> = text.split_whitespace().collect();
    (fields.len() >= 4).then(|| format!("excess {} at tick {}", fields[2], fields[3]))
}

/// Run every seed of the range, reduce what fails and print the grouped
/// list; with the seeds of the scenes breaking a law by awaited cause, and
/// the part of the range that ran.
pub fn wide(
    spatial: bool,
    seeds: std::ops::Range<u64>,
    threads: usize,
    seconds: u64,
    beyond: bool,
) -> (String, awaited::Counts, std::ops::Range<u64>) {
    let started = Instant::now();
    // The admitted draw, or the same scene with its subject outside the domain.
    let draw = |spatial: bool, seed: u64| {
        let scene = drawn(spatial, seed);
        if beyond {
            outside(scene, seed)
        } else {
            scene
        }
    };
    let next = AtomicU64::new(seeds.start);
    let failed = Mutex::new(Vec::<(u64, Law, String, &'static str)>::new());
    let covered = Mutex::new(BTreeSet::<[u8; 9]>::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut checker = Checker::start();
                loop {
                    let from = next.fetch_add(64, Ordering::Relaxed);
                    if from >= seeds.end || started.elapsed() > Duration::from_secs(seconds) {
                        // Give back what was not run, so the printed range is what ran.
                        next.fetch_min(from, Ordering::Relaxed);
                        break;
                    }
                    let (mut found, mut seen) = (Vec::new(), BTreeSet::new());
                    for seed in from..(from + 64).min(seeds.end) {
                        let scene = draw(spatial, seed);
                        seen.extend(cells(&scene));
                        // A scene stopped for time loses its other findings
                        // and fails the recorded row: the limit is far above
                        // any scene's.
                        found.extend(checker.ask(&scene, 120).into_iter().map(|f| {
                            let cause = awaited::cause(&scene, &f);
                            (seed, f.law, f.note, cause)
                        }));
                    }
                    failed.lock().unwrap().extend(found);
                    covered.lock().unwrap().extend(seen);
                }
            });
        }
    });
    let ran = seeds.start..next.load(Ordering::Relaxed).min(seeds.end);
    eprintln!(
        "drawn: {} scenes in {:?}",
        ran.end - ran.start,
        started.elapsed()
    );
    let mut failed = failed.into_inner().unwrap();
    failed.retain(|(seed, ..)| ran.contains(seed));
    failed.sort();
    let mut by_law = BTreeMap::<Law, Vec<u64>>::new();
    let mut by_note = BTreeMap::<(Law, &str), u64>::new();
    let mut by_cause = BTreeMap::<&str, Vec<u64>>::new();
    for (seed, law, note, cause) in &failed {
        by_law.entry(*law).or_default().push(*seed);
        *by_note.entry((*law, note)).or_default() += 1;
        if awaited::counted(*law, note) {
            by_cause.entry(cause).or_default().push(*seed);
        }
    }
    // Reduce the first scenes of each law, in seed order, on the same threads.
    let each: usize = std::env::var("DRAWN_EACH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240);
    let work: Vec<(u64, Law)> = by_law
        .iter()
        .filter(|(law, _)| **law != Law::Slow)
        .flat_map(|(law, seeds)| seeds.iter().take(each).map(|s| (*s, *law)))
        .collect();
    let at = AtomicU64::new(0);
    let reduced = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut checker = Checker::start();
                loop {
                    let i = at.fetch_add(1, Ordering::Relaxed) as usize;
                    let Some(&(seed, law)) = work.get(i) else {
                        break;
                    };
                    let scene = draw(spatial, seed);
                    if let Some((scene, finding)) = reduce(&scene, law, &mut |s| checker.ask(s, 10))
                    {
                        reduced.lock().unwrap().push((seed, scene, finding));
                    }
                }
            });
        }
    });
    let mut reduced = reduced.into_inner().unwrap();
    eprintln!(
        "drawn: {} reduced by {:?}",
        reduced.len(),
        started.elapsed()
    );
    reduced.sort_by_key(|a| (a.0, a.2.law));
    let mut groups = BTreeMap::<(Law, String), Group>::new();
    for (seed, scene, finding) in reduced {
        let (cause, bodies) = cause(&scene, &finding);
        let group = groups.entry((finding.law, cause)).or_insert_with(|| Group {
            scenes: 0,
            seeds: Vec::new(),
            bodies: BTreeMap::new(),
            smallest: scene.clone(),
            finding: finding.clone(),
        });
        group.scenes += 1;
        *group.bodies.entry(bodies).or_default() += 1;
        if group.seeds.len() < 4 {
            group.seeds.push(seed);
        }
        if size(&scene) < size(&group.smallest) {
            (group.smallest, group.finding) = (scene, finding);
        }
    }
    let mut out = String::new();
    let tier = match (spatial, beyond) {
        (false, false) => "planar",
        (true, false) => "spatial",
        (false, true) => "planar outside the domain",
        (true, true) => "spatial outside the domain",
    };
    writeln!(
        out,
        "== {tier}: seeds {}..{}, {} scenes, {} cells of the product drawn, {} scenes break a law",
        ran.start,
        ran.end,
        ran.end - ran.start,
        covered.into_inner().unwrap().len(),
        failed.iter().map(|f| f.0).collect::<BTreeSet<_>>().len()
    )
    .unwrap();
    for (law, seeds) in &by_law {
        let (states, question) = law.states();
        let word = if question { "" } else { "law: " };
        writeln!(
            out,
            "\n-- {law:?} ({} scenes; {} reduced) {word}{states}",
            seeds.len(),
            seeds.len().min(each)
        )
        .unwrap();
        let notes: Vec<String> = by_note
            .iter()
            .filter(|((l, note), _)| l == law && !note.is_empty())
            .map(|((_, note), count)| format!("{count} {note}"))
            .collect();
        if !notes.is_empty() {
            writeln!(out, "  of every scene: {}", notes.join(" | ")).unwrap();
        }
        if *law == Law::Slow {
            let first: Vec<u64> = seeds.iter().take(8).copied().collect();
            writeln!(
                out,
                "  not reduced; seeds {first:?}\n      {}",
                draw(spatial, seeds[0])
                    .to_string()
                    .replace('\n', "\n      ")
            )
            .unwrap();
        }
        let mut of_law: Vec<_> = groups.iter().filter(|(k, _)| k.0 == *law).collect();
        of_law.sort_by(|a, b| b.1.scenes.cmp(&a.1.scenes).then(a.0.cmp(b.0)));
        for ((_, cause), group) in of_law {
            let f = &group.finding;
            writeln!(
                out,
                "  {} x {cause}\n    seeds {:?}; smallest: tick {}, bodies {:?}, value {:e} against {:e}",
                group.scenes, group.seeds, f.tick, f.pair, f.value, f.bound
            )
            .unwrap();
            if matches!(law, Law::Depth | Law::Through) {
                let opinion = second_opinion(&group.smallest);
                let opinion = opinion.unwrap_or_else(|| "not built or not answered".into());
                writeln!(
                    out,
                    "    the tree's binary64 judge on the published poses: {opinion}"
                )
                .unwrap();
            }
            for line in group.smallest.to_string().lines() {
                writeln!(out, "      {line}").unwrap();
            }
            let mut bodies: Vec<_> = group.bodies.iter().collect();
            bodies.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let most: Vec<String> = bodies
                .iter()
                .take(5)
                .map(|(b, n)| format!("{n} x {b}"))
                .collect();
            writeln!(
                out,
                "    of {} sets of bodies: {}",
                bodies.len(),
                most.join(" | ")
            )
            .unwrap();
        }
    }
    writeln!(out, "\n-- by awaited cause").unwrap();
    for (cause, seeds) in &by_cause {
        let first: Vec<u64> = seeds.iter().take(8).copied().collect();
        writeln!(out, "  {cause}: {} scenes; seeds {first:?}", seeds.len()).unwrap();
    }
    let counts = by_cause
        .into_iter()
        .map(|(cause, mut seeds)| {
            seeds.dedup();
            (cause.to_string(), seeds)
        })
        .collect();
    (out, counts, ran)
}
