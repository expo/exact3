//! A generator of query shapes, and a judge of every refusal they meet
//! through the fallback (LLP 1183.005 P2): `WorldPose` falls back to
//! `Transform`, so a read of one holds the other. Each program is drawn from a
//! seed, which replays it (`SHAPES_REPLAY=<seed>`): a world of entities with
//! every mix of four columns, and one access alone or one run inside another
//! at each row it visits. Accesses are queries of every shape (`table.rs`)
//! with zero to four filters, run each way a query runs, and `get`,
//! `require`, `require_mut`, pages and a watch. The judge compares with the
//! program run with the hold checks off, which only a development build can do.
#![cfg(debug_assertions)]

mod judge;
mod table;
mod world;

use judge::{attempt, by_terms, coded, judge, rows, tried, ByTerms, Row, Verdict};
use std::collections::BTreeMap;
use table::{Kind, Shape, Way};
use world::{Access, Col, Program, Step, Target, World, COLS, INNER, OUTER};

/// A seeded source of choices.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    /// A column, the two the fallback joins drawn three times as often as
    /// `Node` and the unrelated column.
    fn col(&mut self) -> Col {
        COLS[[0, 0, 0, 1, 1, 1, 2, 2, 3][self.below(9)]]
    }
}

fn world(rng: &mut Rng) -> World {
    let rows = 64;
    let n = match rng.chance(10) {
        true => 65 + rng.below(80),
        false => 1 + rng.below(24),
    };
    World {
        rows,
        own: (0..n).map(|_| rng.below(16) as u8).collect(),
    }
}

fn query(rng: &mut Rng, shapes: &[Shape]) -> Access {
    let shape = rng.below(shapes.len());
    let filters = (0..rng.below(5))
        .map(|_| (rng.col(), rng.chance(50)))
        .collect();
    let ways = [Way::Each, Way::Entity, Way::Iter, Way::Run];
    let way = ways[rng.below(if shapes[shape].runs.is_some() { 4 } else { 3 })];
    Access::Query {
        shape,
        filters,
        way,
    }
}

/// An access of one row: of the row the outer access is at, where it gives one.
fn target(rng: &mut Rng, world: &World, current: bool) -> Target {
    match current && rng.chance(60) {
        true => Target::Current,
        false => Target::Fixed(rng.below(world.own.len()) as u32),
    }
}

fn outer(rng: &mut Rng, world: &World, shapes: &[Shape]) -> Access {
    let (col, at) = (rng.col(), target(rng, world, false));
    match rng.below(10) {
        0 => Access::Get { col, at },
        1 => Access::RequireMut { col, at },
        2 => Access::Pages { col },
        _ => query(rng, shapes),
    }
}

fn inner(rng: &mut Rng, world: &World, shapes: &[Shape], outer: &Access) -> Access {
    let current = match outer {
        Access::Query { way, .. } => *way != Way::Each,
        Access::Pages { .. } => false,
        _ => true,
    };
    let (col, at) = (rng.col(), target(rng, world, current));
    let watch = cfg!(debug_assertions) as usize;
    match rng.below(9 + watch) {
        0 => Access::Get { col, at },
        1 => Access::Require { col, at },
        2 | 3 => Access::RequireMut { col, at },
        4 => Access::Pages { col },
        9 => Access::Watch { col, at },
        _ => query(rng, shapes),
    }
}

fn alone(access: Access, delta: u32) -> Program {
    vec![Step {
        access,
        delta,
        inner: None,
        deferred: false,
    }]
}

/// A program of the seed: an access alone where its own holds refuse it, so a
/// refused program has one refusal; else one run inside it that runs alone.
fn program(seed: u64, shapes: &[Shape]) -> (World, Program) {
    let mut rng = Rng(seed);
    let world = world(&mut rng);
    let first = outer(&mut rng, &world, shapes);
    let mut p = alone(first.clone(), OUTER);
    if attempt(&world, shapes, &p, false).is_err() || rng.chance(10) {
        return (world, p);
    }
    let second = inner(&mut rng, &world, shapes, &first);
    if attempt(&world, shapes, &alone(second.clone(), INNER), false).is_ok() {
        p[0].inner = Some((second, INNER));
    }
    (world, p)
}

fn term(&(k, c): &(Kind, Col)) -> String {
    match k {
        Kind::Ref => format!("&{c:?}"),
        Kind::Mut => format!("&mut {c:?}"),
        Kind::Opt => format!("Option<&{c:?}>"),
    }
}

fn says(shapes: &[Shape], a: &Access) -> String {
    match a {
        Access::Query {
            shape,
            filters,
            way,
        } => {
            let terms: Vec<_> = shapes[*shape].terms.iter().map(term).collect();
            let filters: String = filters
                .iter()
                .map(|(c, out)| format!(".{}::<{c:?}>()", if *out { "without" } else { "with" }))
                .collect();
            format!("query::<({})>(){filters} {way:?}", terms.join(", "))
        }
        other => format!("{other:?}"),
    }
}

fn describe(shapes: &[Shape], p: &Program) -> String {
    let step = &p[0];
    match &step.inner {
        None => says(shapes, &step.access),
        Some((a, _)) => format!("{} > {}", says(shapes, &step.access), says(shapes, a)),
    }
}

/// The generator's run: the named programs where asked, and the seeds
/// `first..first + n`, each judged; the verdicts by cause, each with its count
/// and one program that replays it (a named one has no seed).
struct Tally {
    by: BTreeMap<String, BTreeMap<String, (usize, u64, String)>>,
    failed: usize,
}

fn tally(first: u64, n: u64, named: bool) -> Tally {
    let shapes = table::shapes();
    let (by, rows): (ByTerms, Vec<Row>) = (by_terms(&shapes), rows());
    quiet(true);
    let mut t = Tally {
        by: BTreeMap::new(),
        failed: 0,
    };
    let named = match named {
        true => self::named(&by),
        false => Vec::new(),
    };
    let seeded = (first..first + n).map(|seed| (seed, program(seed, &shapes)));
    for (seed, (world, p)) in named.into_iter().map(|p| (u64::MAX, p)).chain(seeded) {
        let verdict = judge(&world, &shapes, &by, &rows, &p);
        let key = match &verdict {
            Verdict::Ran => "ran".to_string(),
            Verdict::Plain => "refused, not through the fallback".to_string(),
            Verdict::Holds(code) => format!("holds: {code}"),
            Verdict::Fails(why) => format!("FAILS: {why}"),
            Verdict::Stray(code) => {
                format!("FAILS: {code} where no hold came through the fallback")
            }
        };
        t.failed += key.starts_with("FAILS") as usize;
        let group = t.by.entry(key).or_default();
        let entry = group
            .entry(class(&shapes, &p))
            .or_insert((0, seed, describe(&shapes, &p)));
        entry.0 += 1;
    }
    quiet(false);
    t
}

thread_local! {
    /// Whether this thread's panics are refusals the generator catches.
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Silences the panics this thread catches while it judges, and no other.
fn quiet(on: bool) {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let shown = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(|q| q.get()) {
                shown(info)
            }
        }));
    });
    QUIET.with(|q| q.set(on));
}

fn report(t: &Tally) -> String {
    let mut lines = Vec::new();
    for (key, classes) in &t.by {
        let n: usize = classes.values().map(|c| c.0).sum();
        lines.push(format!("{n:>6}  {key}"));
        if key.starts_with("FAILS") {
            for (class, (n, seed, p)) in classes {
                let seed = match *seed {
                    u64::MAX => "named".to_string(),
                    seed => format!("SHAPES_REPLAY={seed}"),
                };
                lines.push(format!("{n:>10}  {class}\n            {seed}  {p}"));
            }
        }
    }
    lines.join("\n")
}

/// A program's accesses, by what each reads and writes.
fn class(shapes: &[Shape], p: &Program) -> String {
    let one = |a: &Access| match a {
        Access::Query { shape, filters, .. } => {
            let terms = &shapes[*shape].terms;
            let has = |k: Kind, c: Col| terms.contains(&(k, c));
            let mut says = vec!["query"];
            if has(Kind::Ref, Col::Transform) || has(Kind::Opt, Col::Transform) {
                says.push("reading Transform");
            }
            if has(Kind::Ref, Col::WorldPose) || has(Kind::Opt, Col::WorldPose) {
                says.push("reading WorldPose");
            }
            if filters.iter().any(|f| f.0 == Col::WorldPose) {
                says.push("filtered on WorldPose");
            }
            if has(Kind::Mut, Col::Transform) {
                says.push("writing Transform");
            }
            if filters.len() == 4 {
                says.push("with four filters");
            }
            says.join(" ")
        }
        Access::Get { col, .. } => format!("get {col:?}"),
        Access::Require { col, .. } => format!("require {col:?}"),
        Access::RequireMut { col, .. } => format!("require_mut {col:?}"),
        Access::Pages { col } => format!("pages {col:?}"),
        Access::Watch { col, .. } => format!("watch {col:?}"),
    };
    let step = &p[0];
    match &step.inner {
        None => one(&step.access),
        Some((a, _)) => format!("{} > {}", one(&step.access), one(a)),
    }
}

fn replayed() -> Option<u64> {
    std::env::var("SHAPES_REPLAY")
        .ok()
        .map(|s| s.parse().expect("a seed"))
}

/// The programs the first reading of this design named, judged with every
/// sample: a reused hold of `Transform`, a writer that can write no row told
/// to use two passes, and a filter advised past the limit.
fn named(by: &ByTerms) -> Vec<(World, Program)> {
    let world = World {
        rows: 64,
        own: vec![1, 3, 5, 7, 9, 13, 4, 2],
    };
    let q = |terms: &[(Kind, Col)], filters: &[(Col, bool)], way| Access::Query {
        shape: by[&terms.to_vec()],
        filters: filters.to_vec(),
        way,
    };
    let (t, w, n) = (Col::Transform, Col::WorldPose, Col::Node);
    let reused = q(&[(Kind::Ref, t), (Kind::Ref, w)], &[], Way::Entity);
    let mut first = alone(reused, OUTER);
    let write = Access::RequireMut {
        col: t,
        at: Target::Current,
    };
    first[0].inner = Some((write, INNER));
    let empty = q(&[(Kind::Mut, t), (Kind::Opt, w)], &[(w, true)], Way::Each);
    let writer = q(&[(Kind::Mut, t), (Kind::Ref, n)], &[], Way::Each);
    let four = [
        (t, false),
        (Col::Unrelated, false),
        (Col::Unrelated, false),
        (t, false),
    ];
    let mut third = alone(writer, OUTER);
    third[0].inner = Some((q(&[(Kind::Ref, w)], &four, Way::Each), INNER));
    vec![
        (world.clone(), first),
        (world.clone(), alone(empty, OUTER)),
        (world, third),
    ]
}

/// The programs of the blocking sample.
const SAMPLE: u64 = 4000;

/// The blocking sample: every refusal it meets through the fallback is a row,
/// names both columns, and its advice runs and writes what was meant.
#[test]
fn every_refusal_through_the_fallback_is_a_row_whose_advice_writes_what_was_meant() {
    if let Some(seed) = replayed() {
        let shapes = table::shapes();
        let (world, p) = program(seed, &shapes);
        println!("{world:?}\n{}", describe(&shapes, &p));
        println!("refused: {:?}", attempt(&world, &shapes, &p, false).err());
    }
    let t = match replayed() {
        Some(seed) => tally(seed, 1, false),
        None => tally(0, SAMPLE, true),
    };
    println!("{}", report(&t));
    assert_eq!(t.failed, 0, "\n{}", report(&t));
}

/// The wide run, hourly: `SHAPES_PROGRAMS` seeds (two hundred thousand unless
/// set) from where the sample ends.
#[test]
#[ignore = "the wide run, hourly"]
fn wide() {
    let n = std::env::var("SHAPES_PROGRAMS").map_or(200_000, |s| s.parse().expect("a count"));
    let t = tally(1_000_000, n, false);
    println!("{}", report(&t));
    assert_eq!(t.failed, 0, "\n{}", report(&t));
}

/// Seeded: the judge refuses a refusal that is no row, one that names
/// `Transform` alone, and advice that runs past the filter limit, is refused
/// again, or writes other rows than were meant.
#[test]
fn seeded_the_judge_refuses_each_way_a_refusal_can_fail() {
    let shapes = table::shapes();
    let (by, rows) = (by_terms(&shapes), rows());
    let named = named(&by);
    quiet(true);
    let no_rows = judge(&named[0].0, &shapes, &by, &[], &named[0].1);
    let once = "`Transform` of entity 0v0 cannot be written while `Transform` is read: \
                `Transform` falls back to `Transform`, so its read holds `Transform` too; \
                copy what the read gives out of it and write after the read ends";
    let once = coded(&rows, once).map(|c| (c.read, c.held));
    let (world, p) = &named[2];
    let meant = attempt(world, &shapes, p, true).unwrap();
    let mut fifth = p.clone();
    if let Some((Access::Query { filters, .. }, _)) = &mut fifth[0].inner {
        filters.push((Col::Node, true));
    }
    let past = tried(world, &shapes, &rows, &fifth, &meant);
    let (world, p) = &named[1];
    let meant = attempt(world, &shapes, p, true).unwrap();
    let Access::Query { filters, way, .. } = &p[0].access else {
        unreachable!("a query")
    };
    let second = |filters: Vec<(Col, bool)>| {
        let shape = by[&vec![(Kind::Mut, Col::Transform)]];
        let access = Access::Query {
            shape,
            filters,
            way: *way,
        };
        alone(access, OUTER)
    };
    let kept = tried(world, &shapes, &rows, &second(filters.clone()), &meant);
    let dropped = tried(world, &shapes, &rows, &second(Vec::new()), &meant);
    quiet(false);
    assert!(
        matches!(&no_rows, Verdict::Fails(why) if why.starts_with("uncoded")),
        "{no_rows:?}"
    );
    // A row that names one column twice is a row, and its names are not the
    // two the judge asks for.
    let twice = ("Transform".to_string(), "Transform".to_string());
    assert_eq!(once, Some(twice));
    assert_eq!(past, Err("panics: a fifth filter".into()));
    assert_eq!(kept, Err("is refused again, E0525".into()));
    assert_eq!(dropped, Err("writes other rows than were meant".into()));
}
