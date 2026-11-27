//! Generated jobs against the plain model, and the gap cut (§2.1, §2.2, §2.3).
use super::super::table::Table;
use super::super::{Cutter, Families, Limits, Out, Part, Seed, Source};
use super::model::{self, held, key, Job, Key, Log, Random, Row, Run};
use super::tables::{check_stretch, Memory};
use std::collections::{BTreeMap, BTreeSet};

/// The limits scaled down a hundredfold, so a case of a few hundred rows meets both.
const SCALED: Limits = Limits {
    cap: 2_560,
    floor: 530,
};

fn rows(r: &mut Random, families: u64, version: u64) -> Vec<Row> {
    let mut keys = BTreeSet::new();
    for _ in 0..1 + r.below(3) {
        let (family, start) = (r.below(families) as u8, r.below(400));
        let (width, step) = (1 + r.below(300), 1 + r.below(4));
        for n in (start..start + width).step_by(step as usize) {
            if r.below(3) > 0 {
                keys.insert(key(family, n));
            }
        }
    }
    let row = |key| {
        let delete = r.below(7) == 0;
        let size = 10 + r.below(290) as u32;
        Row {
            key,
            version,
            delete,
            raw_bytes: size,
            charge: size,
        }
    };
    keys.into_iter().map(row).collect()
}

/// Rows cut into parts at each family's end and at sizes around both limits.
fn parted(rows: Vec<Row>, r: &mut Random, families: &Families, file: &mut u32) -> Run {
    let target = |r: &mut Random| match r.below(4) {
        0 => 50 + r.below(SCALED.floor),
        1 => SCALED.floor + r.below(SCALED.floor),
        _ => 2 * SCALED.floor + r.below(SCALED.cap - 2 * SCALED.floor),
    };
    let (mut run, mut part, mut bytes, mut most) = (Vec::new(), Vec::<Row>::new(), 0, target(r));
    for row in rows {
        let family = |row: &Row| families.of(&row.key);
        if part
            .first()
            .is_some_and(|f| family(f) != family(&row) || bytes + u64::from(row.charge) > most)
        {
            run.push(held(std::mem::take(&mut part), file));
            (bytes, most) = (0, target(r));
        }
        bytes += u64::from(row.charge);
        part.push(row);
    }
    if !part.is_empty() {
        run.push(held(part, file));
    }
    run
}

#[derive(Default, Debug)]
struct Seen {
    moves: usize,
    rewrites: usize,
    joined: usize,
    split: usize,
}

fn case(r: &mut Random, seed: Seed) -> Result<Seen, String> {
    let count = 1 + r.below(3);
    let families = Families::new((1..count).map(|f| key(f as u8, 0).to_vec()).collect());
    let mut file = 0;
    let log = (r.below(2) == 0).then(|| Log(rows(r, count, 1 << 40)));
    let inputs = usize::from(log.is_none()) + r.below(3) as usize;
    let mut run = |r: &mut Random, version| {
        let rows = rows(r, count, version);
        parted(rows, r, &families, &mut file)
    };
    let inputs: Vec<Run> = (0..inputs).map(|i| run(r, 1 << (30 - i))).collect();
    let lower: Vec<Run> = (0..r.below(3)).map(|i| run(r, 1 << (20 - i))).collect();
    let (inputs, lower): (Vec<&Run>, Vec<&Run>) = (inputs.iter().collect(), lower.iter().collect());
    let job = Job {
        log: log.as_ref(),
        inputs: &inputs,
        lower: &lower,
        families: &families,
        limits: SCALED,
        seed,
    };
    let done = model::run(&job, &mut file);
    check(&job, &done.run, &done.moved, seed)?;
    Ok(Seen {
        moves: done.moved.len(),
        rewrites: done.rewrites,
        joined: done.joined,
        split: done.split,
    })
}

/// What every job's output holds, whatever its inputs.
fn check(job: &Job, out: &Run, moved: &[(usize, usize)], seed: Seed) -> Result<(), String> {
    for pair in out.windows(2) {
        let (a, b) = (&pair[0].part, &pair[1].part);
        if a.last >= b.first {
            return Err(format!(
                "output parts {:?}..{:?} and {:?}..{:?} overlap or are out of order",
                a.first, a.last, b.first, b.first
            ));
        }
    }
    let mut found: BTreeMap<Key, model::Row> = BTreeMap::new();
    for h in out {
        for row in h.rows.iter() {
            if found.insert(row.key, *row).is_some() {
                return Err(format!("key {:?} lands in two output parts", row.key));
            }
        }
    }
    let model = model::model(job);
    if let Some((key, row)) = model.iter().find(|(key, row)| found.get(*key) != Some(row)) {
        let got = found.get(key);
        return Err(format!(
            "key {key:?} holds {got:?} where the newest version is {row:?}"
        ));
    }
    if found.len() != model.len() {
        return Err(format!(
            "the output holds {} keys where the inputs merged hold {}",
            found.len(),
            model.len()
        ));
    }
    for &(input, index) in moved {
        let m = &job.inputs[input][index].part;
        let meets =
            |first: &[u8], last: &[u8]| first <= m.last.as_slice() && m.first.as_slice() <= last;
        for (other, run) in job
            .inputs
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != input)
        {
            if let Some(p) = run.iter().find(|h| meets(&h.part.first, &h.part.last)) {
                return Err(format!(
                    "moved part {:?}..{:?} meets part {:?}..{:?} of input {other}",
                    m.first, m.last, p.part.first, p.part.last
                ));
            }
        }
        if let Some(row) = job
            .log
            .iter()
            .flat_map(|l| l.0.iter())
            .find(|r| meets(&r.key, &r.key))
        {
            return Err(format!(
                "moved part {:?}..{:?} meets the log's key {:?}",
                m.first, m.last, row.key
            ));
        }
    }
    let mut small: BTreeMap<usize, usize> = BTreeMap::new();
    for h in out
        .iter()
        .filter(|h| u64::from(h.part.length) < job.limits.floor)
    {
        *small.entry(job.families.of(&h.part.first)).or_default() += 1;
    }
    if let Some((family, n)) = small.into_iter().find(|&(_, n)| n > 1) {
        return Err(format!(
            "family {family} holds {n} parts under the floor in one run"
        ));
    }
    let mut table = Table::new(Memory::default());
    table.seed = seed;
    let root = table
        .rewrite(None, &[], &model::metas(out))
        .map_err(|e| e.to_string())?;
    if let Some(root) = root {
        check_stretch(&mut table, root, out, "output run")?;
    }
    for h in out {
        let rows = &h.rows;
        for row in [&rows[0], &rows[rows.len() / 2], &rows[rows.len() - 1]] {
            let part = root.map(|root| table.lookup(root, &row.key)).transpose();
            let part = part.map_err(|e| e.to_string())?.flatten();
            if part.as_ref() != Some(&h.part) {
                let got = part.map(|p| (p.first, p.last));
                return Err(format!(
                    "a lookup of {:?} finds {got:?} where part {:?}..{:?} holds it",
                    row.key, h.part.first, h.part.last
                ));
            }
        }
    }
    Ok(())
}

fn generated(seed: Seed, cases: usize) -> Result<Seen, String> {
    let (mut r, mut seen) = (Random(0x5eed), Seen::default());
    for at in 0..cases {
        let one = case(&mut r, seed).map_err(|e| format!("case {at}: {e}"))?;
        seen.moves += one.moves;
        seen.rewrites += one.rewrites;
        seen.joined += one.joined;
        seen.split += one.split;
    }
    Ok(seen)
}

const CASES: usize = 3_000;

#[test]
fn generated_jobs_agree_with_the_whole_run_model() {
    let seen = generated(Seed::None, CASES).unwrap();
    println!("{CASES} generated jobs: {seen:?}");
    // Every case is accepted; these floors hold that the cases reach each decision.
    assert!(
        seen.moves >= CASES && seen.rewrites >= CASES / 2,
        "{seen:?}"
    );
    assert!(
        seen.joined >= CASES / 10 && seen.split >= CASES / 20,
        "{seen:?}"
    );
}

fn refused(seed: Seed) {
    let refusal = generated(seed, CASES).expect_err("the seed is refused");
    println!("{seed:?}: {refusal}");
}

#[test]
fn seeded_overlap_by_first_key_only_is_refused() {
    refused(Seed::FirstKeyOnly);
}

#[test]
fn seeded_move_touching_at_one_key_is_refused() {
    refused(Seed::TouchMoves);
}

#[test]
fn seeded_next_part_at_a_boundary_key_is_refused() {
    refused(Seed::NextAtBoundary);
}

#[test]
fn seeded_floor_only_with_written_neighbours_is_refused() {
    refused(Seed::FloorOnlyWritten);
}

/// A lower run of three parts; a log of two stretches over its first and last, each
/// above the floor. The flush is cut before the middle part, a merge into the lower run
/// moves the middle part, and a later flush meeting one side moves the other.
fn gap(seed: Seed) -> Result<(), String> {
    let (families, mut file) = (Families::default(), 0);
    let row = |n, version| Row {
        key: key(0, n),
        version,
        delete: false,
        raw_bytes: 200,
        charge: 200,
    };
    let lower: Run = [0, 1000, 2000]
        .map(|start| {
            held(
                (start..start + 1000).map(|n| row(n, 1)).collect(),
                &mut file,
            )
        })
        .to_vec();
    let job = |log: Option<&Log>, inputs: &[&Run], lower: &[&Run], file: &mut u32| {
        let limits = Limits::default();
        let job = Job {
            log,
            inputs,
            lower,
            families: &families,
            limits,
            seed,
        };
        model::run(&job, file)
    };
    let log = Log((100..400).chain(2100..2400).map(|n| row(n, 2)).collect());
    let empty = Run::new();
    let flushed = job(Some(&log), &[], &[&empty, &empty, &lower], &mut file).run;
    let middle = &lower[1].part;
    if let Some(h) = flushed
        .iter()
        .find(|h| h.part.first <= middle.last && middle.first <= h.part.last)
    {
        return Err(format!(
            "flushed part {:?}..{:?} spans the lower run's untouched part",
            h.part.first, h.part.last
        ));
    }
    let merged = job(None, &[&flushed, &lower], &[], &mut file);
    if !merged.moved.contains(&(1, 1)) {
        return Err(format!(
            "a merge into the lower run moves {:?}, not its middle part",
            merged.moved
        ));
    }
    let edit = Log((150..160).map(|n| row(n, 3)).collect());
    let later = job(Some(&edit), &[&flushed], &[&lower], &mut file);
    if later.moved.len() != 1 || flushed.len() != 2 {
        return Err(format!(
            "a flush meeting one side of {} parts moves {:?}",
            flushed.len(),
            later.moved
        ));
    }
    Ok(())
}

#[test]
fn a_gap_cut_keeps_an_untouched_lower_part_out_of_the_output() {
    gap(Seed::None).unwrap();
}

#[test]
fn seeded_no_gap_cut_is_refused() {
    println!(
        "NoGapCut: {}",
        gap(Seed::NoGapCut).expect_err("the seed is refused")
    );
}

/// A lower run of three parts; a log rewriting the run's first key and adding a stretch
/// above it. The first key's part has one neighbour, across the gap the lower run's
/// last two parts leave, and stays a part of its own; a merge into the lower run then
/// moves those two parts.
fn lone(seed: Seed) -> Result<(), String> {
    let (families, mut file) = (Families::default(), 0);
    let row = |n, version| Row {
        key: key(0, n),
        version,
        delete: false,
        raw_bytes: 200,
        charge: 200,
    };
    let lower: Run = [0, 1000, 2000]
        .map(|start| {
            held(
                (start..start + 1000).map(|n| row(n, 1)).collect(),
                &mut file,
            )
        })
        .to_vec();
    let job = |log: Option<&Log>, inputs: &[&Run], lower: &[&Run], file: &mut u32| {
        let job = Job {
            log,
            inputs,
            lower,
            families: &families,
            limits: Limits::default(),
            seed,
        };
        model::run(&job, file)
    };
    let log = Log([0]
        .into_iter()
        .chain(3000..3500)
        .map(|n| row(n, 2))
        .collect());
    let empty = Run::new();
    let flushed = job(Some(&log), &[], &[&empty, &lower], &mut file).run;
    if let Some(h) = flushed.iter().find(|h| h.part.first <= lower[1].part.last) {
        if h.part.last >= lower[1].part.first {
            return Err(format!(
                "a part {:?}..{:?} pairs the rewritten first key across the gap",
                h.part.first, h.part.last
            ));
        }
    }
    let merged = job(None, &[&flushed, &lower], &[], &mut file);
    if !(merged.moved.contains(&(1, 1)) && merged.moved.contains(&(1, 2))) {
        return Err(format!(
            "a merge into the lower run moves {:?}, not its last two parts",
            merged.moved
        ));
    }
    Ok(())
}

#[test]
fn a_lone_small_part_keeps_the_gap_cut() {
    lone(Seed::None).unwrap();
}

#[test]
fn seeded_lone_crossing_a_gap_is_refused() {
    println!(
        "LoneCrossesGap: {}",
        lone(Seed::LoneCrossesGap).expect_err("the seed is refused")
    );
}

fn repacked_pairs(seed: Option<usize>) -> Result<(), String> {
    let families = Families::new(vec![key(1, 0).to_vec()]);
    let limits = Limits::default();
    let older_key = key(1, 3).to_vec();
    let older = [Part {
        first: older_key.clone(),
        last: older_key,
        ..Part::default()
    }];
    let lower = [&[][..], &[][..], older.as_slice()];
    let mut cut = Cutter::new(limits, &families, &lower);
    for (pair, lengths) in [[26_996, 27_291], [26_996, 27_291], [261_880, 288]]
        .into_iter()
        .enumerate()
    {
        for (index, length) in lengths.into_iter().enumerate() {
            let family = u8::from(pair == 2);
            let key = key(
                family,
                if family == 0 {
                    (2 * pair + index) as u64
                } else {
                    2 * index as u64
                },
            )
            .to_vec();
            let part = Part {
                first: key.clone(),
                last: key,
                length: length
                    - if seed == Some(pair) && index == 1 {
                        60
                    } else {
                        0
                    },
                rows: 1,
                ..Part::default()
            };
            cut.moved(pair, index, &part);
        }
    }
    cut.finish();
    for (pair, (sum, repacked, split)) in [
        (54_287, 54_227, None),
        (54_287, 54_227, None),
        (262_168, 262_108, Some(131_084)),
    ]
    .into_iter()
    .enumerate()
    {
        let boundary = if split.is_some() {
            limits.cap
        } else {
            limits.floor
        };
        assert!(repacked < boundary && sum > boundary);
        assert!(
            sum - repacked <= 128,
            "the fixture must meet the encoder budget"
        );
        let expected = Out::Write {
            from: vec![Source::Part(pair, 0), Source::Part(pair, 1)],
            split,
        };
        let actual = cut.take();
        if actual.as_ref() != Some(&expected) {
            return Err(format!(
                "pair {pair}: a charge of {sum} repacks to {repacked}, expected {expected:?}, got {actual:?}"
            ));
        }
    }
    assert_eq!(cut.take(), None);
    Ok(())
}

#[test]
fn the_floor_and_cap_use_the_sum_before_repacking() {
    repacked_pairs(None).unwrap();
}

#[test]
fn seeded_repacked_length_feedback_is_refused() {
    for (pair, reason) in [
        (0, "a charge of 54287 repacks to 54227"),
        (2, "a charge of 262168 repacks to 262108"),
    ] {
        let refusal = repacked_pairs(Some(pair)).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
        println!("{refusal}");
    }
}

fn writer_split(seed: Seed) -> Result<(), String> {
    let log = Log((0..1_348)
        .map(|n| Row {
            key: key(0, n),
            version: 1,
            delete: false,
            raw_bytes: 210,
            charge: 212,
        })
        .collect());
    let job = Job {
        log: Some(&log),
        inputs: &[],
        lower: &[],
        families: &Families::default(),
        limits: Limits::default(),
        seed,
    };
    let done = model::run(&job, &mut 0);
    assert_eq!(done.split, 1, "the capped part takes its small neighbour");
    let counts: Vec<_> = done.run.iter().map(|h| h.rows.len()).collect();
    if counts != [674, 674] {
        return Err(format!(
            "the writer splits at half the cumulative charge of 285,776 bytes: got {counts:?}, expected [674, 674]"
        ));
    }
    Ok(())
}

#[test]
fn the_writer_starts_the_second_part_at_the_cumulative_charge() {
    writer_split(Seed::None).unwrap();
}

#[test]
fn seeded_a_split_applied_to_raw_bytes_is_refused() {
    let refusal = writer_split(Seed::SplitRawBytes).unwrap_err();
    assert!(
        refusal.contains("got [681, 667], expected [674, 674]"),
        "{refusal}"
    );
    println!("{refusal}");
}
