//! Recheck formerly refused turns against complete browser geometry.
use super::{attribution, corpus, departures, engine, generated, Case, Outcome};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[path = "admission_disputes.rs"]
mod disputes;

fn ordinals(source: &str) -> BTreeSet<usize> {
    let mut turns = BTreeSet::new();
    if source != "-" {
        for item in source.split(',') {
            let (lo, hi) = item.split_once('-').unwrap_or((item, item));
            let (lo, hi) = (lo.parse().unwrap(), hi.parse().unwrap());
            assert!(lo <= hi && (lo..=hi).all(|t| turns.insert(t)), "{source}");
        }
    }
    turns
}

struct Observation {
    differences: Vec<String>,
    divided: bool,
    wrong_fragments: bool,
    unresolved: Vec<String>,
    boxes: HashMap<u32, attribution::Measured>,
    solved: engine::Solved,
}

fn observation(browser: &mut attribution::Browser, case: &Case) -> Result<Observation, Outcome> {
    observe_page(browser, case, case)
}

fn observe_page(
    browser: &mut attribution::Browser,
    case: &Case,
    page: &Case,
) -> Result<Observation, Outcome> {
    let solved = engine::solved(case)?;
    let measured = browser.measure(&[departures::page(page)]).unwrap();
    let ids = case.nodes.iter().map(|n| n.id).collect::<Vec<_>>();
    let mut errors = super::document::check(page, &measured[0]);
    let comparison = attribution::compare(
        &ids,
        &measured[0],
        &attribution::solver_values(&solved),
        &solved.scrollers,
        attribution::Side::Solver,
        "solver",
    );
    errors.extend(comparison.disagreements);
    let wrong_fragments = errors.iter().any(|e| {
        e.split_once(' ').is_some_and(|(_, field)| {
            field.starts_with("fragment ") || field.starts_with("fragments ")
        })
    });
    Ok(Observation {
        differences: errors,
        divided: measured[0].values().any(|b| b.rects > 1) || !solved.pieces.is_empty(),
        wrong_fragments,
        unresolved: comparison.unresolved,
        boxes: measured.into_iter().next().unwrap(),
        solved,
    })
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_admission() {
    let inventory = corpus::inventory();
    let mut browser = attribution::Browser::start().unwrap();
    check_populated_static_column(&inventory, &mut browser);
    paragraph_limit_witness(&mut browser);
    supported_neighbors(&inventory, &mut browser);
    let path = super::ledger_path().with_file_name("admission-disputes.tsv");
    let refresh = std::env::var("EXACT_ADMISSION_REFRESH").as_deref() == Ok("1");
    let _lock = refresh.then(|| {
        let dir = std::fs::File::open(path.parent().unwrap()).unwrap();
        dir.lock().unwrap();
        dir
    });
    let source = super::floor::live(&path);
    let mut record = disputes::Record::read(&source);
    let mut rejected_captures = 0;
    let mut failures = Vec::new();
    let mut former_clamps = [0; 4];
    let mut refusals = BTreeMap::<String, usize>::new();
    let mut replay = generated::Replay::default();
    let clamps = super::clamp_verdicts::load();
    let mut cases = BTreeSet::new();
    let (mut worlds, mut captures, mut admitted, mut agrees) = (0, 0, 0, 0);
    let (mut divided, mut wrong_fragments) = (0, 0);
    let (mut unmeasured, mut unmeasured_worlds) = (0, 0);
    for line in include_str!("../../admission-controls.tsv").lines().skip(1) {
        let (id, rest) = line.split_once('\t').unwrap();
        let (source, scope) = rest.split_once('\t').unwrap();
        assert!(cases.insert(id), "repeated case {id}");
        let old = ordinals(source);
        let mut turns = old.clone();
        captures += old.len();
        let (family, seed, rounds, baseline) = attribution::world(id, &inventory).unwrap();
        match scope {
            "world" => {
                worlds += 1;
                let reading = replay.run(
                    (family, seed, rounds, baseline),
                    false,
                    clamps.get(id),
                    None,
                );
                if let Outcome::Differs(detail) = &reading.outcome {
                    turns.insert(attribution::difference_turn(detail).unwrap());
                } else if reading.outcome == Outcome::Matched {
                    turns.insert(0);
                }
            }
            "turns-only" => assert!(!turns.is_empty(), "{id}: give the refused turns"),
            _ => panic!("{id}: unknown admission scope {scope}"),
        }
        let mut seen = HashMap::new();
        generated::walk(family, seed, rounds, baseline, |turn, case, _| {
            if !turns.remove(&turn) {
                return;
            }
            let measured = seen
                .entry(case.nodes.clone())
                .or_insert_with(|| observation(&mut browser, case));
            let world = id
                .strip_prefix("layout_equality/size_cache.rs/")
                .unwrap_or(id);
            if record.was_clamp_partial(world, turn) {
                let class = match &*measured {
                    Err(_) => 3,
                    Ok(o) if !o.differences.is_empty() => 2,
                    Ok(o) if !o.unresolved.is_empty() => 1,
                    Ok(_) => 0,
                };
                former_clamps[class] += 1;
            }
            match measured {
                Ok(o) => {
                    divided += usize::from(o.divided);
                    wrong_fragments += usize::from(o.wrong_fragments);
                    let world = id
                        .strip_prefix("layout_equality/size_cache.rs/")
                        .unwrap_or(id);
                    if let Err(reason) = record.compare(world, turn, case, o, &mut browser) {
                        failures.push(format!("{id} turn {turn}: {reason}"));
                    }
                    if complete_agreement(&o.differences, &o.unresolved) {
                        admitted += usize::from(old.contains(&turn));
                        agrees += 1;
                    } else if o.differences.is_empty() {
                        unmeasured += usize::from(old.contains(&turn));
                        unmeasured_worlds += 1;
                    }
                }
                Err(Outcome::Unsupported(reason)) => {
                    rejected_captures += usize::from(old.contains(&turn));
                    *refusals.entry(reason.clone()).or_default() += 1
                }
                Err(error) => failures.push(format!("{id} turn {turn}: {error:?}")),
            }
        });
        assert!(turns.is_empty(), "{id}: missing turns {turns:?}");
    }
    record.check_coverage(
        [admitted, agrees],
        [unmeasured, unmeasured_worlds],
        refresh,
        &mut failures,
    );
    record.check_refusals(&refusals, &mut failures);
    let (partial, defects) = record.finish(refresh, &mut failures);
    eprintln!("{partial} partial, {unmeasured} unmeasured ({unmeasured_worlds} including worlds), {defects} published disagreements, {rejected_captures} refused, {} unexpected, {admitted} of {captures} formerly refused turns agree, {agrees} agree including world observations, refusals {refusals:?}", failures.len());
    eprintln!("{divided} observations have a divided box, {wrong_fragments} disagree on fragment count or geometry");
    eprintln!(
        "formerly partial clamp turns, complete/unmeasured/differing/refused: {former_clamps:?}"
    );
    for failure in &failures {
        eprintln!("{failure}");
    }
    assert_eq!((cases.len(), worlds, captures), (2344, 314, 40518));
    assert!(
        rejected_captures <= 38_447,
        "{rejected_captures} formerly refused turns refused again"
    );
    assert_eq!(
        admitted + unmeasured + partial + defects + rejected_captures,
        captures
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    if refresh {
        let updated = record.updated(&source, &refusals);
        if updated != source {
            super::floor::write(&path, &updated);
        }
    }
}

fn complete_agreement(differences: &[String], unresolved: &[String]) -> bool {
    differences.is_empty() && unresolved.is_empty()
}

#[test]
fn an_unmeasured_field_cannot_count_as_agreement() {
    assert!(complete_agreement(&[], &[]));
    for field in [
        "#1 overflow origin",
        "#1 scrollport (fragmented)",
        "#1 position (no client rectangle)",
    ] {
        assert!(!complete_agreement(&[], &[field.to_owned()]));
    }
}

fn paragraph_limit_witness(browser: &mut attribution::Browser) {
    let mut case = generated::document_case();
    case.nodes = vec![
        super::Node::view(1, None, String::new()),
        super::Node {
            id: 18,
            parent: Some(1),
            kind: "Text".into(),
            css: "width:30.5px;line-clamp:1".into(),
            text: "San Jose".into(),
        },
    ];
    let product = super::replaced_inputs::Encoding::Web.apply(case);
    let measured = browser.measure(&[departures::page(&product)]).unwrap();
    let solved = engine::solved(&product).unwrap();
    assert_eq!(solved.nodes[&18].0[3], 19.203125);
    assert_eq!(measured[0][&18].frame.unwrap()[3], 19.203125);
    assert!(observation(browser, &product)
        .unwrap()
        .differences
        .is_empty());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn populated_static_column_in_the_first_track() {
    let mut browser = attribution::Browser::start().unwrap();
    check_populated_static_column(&corpus::inventory(), &mut browser);
}

fn check_populated_static_column(inventory: &[corpus::Entry], browser: &mut attribution::Browser) {
    let (mut required, mut refused, mut agrees) = (0, 0, 0);
    let mut differences = Vec::new();
    for (family, seed, turns, first_track) in [
        ("multicol", 0xd6, 20..=20, Some(20..=20)),
        ("multicol", 0x1ae, 3..=4, Some(3..=3)),
        ("multicol", 0x1d6, 0..=5, None),
        ("panes", 0x13e, 0..=20, Some(10..=20)),
    ] {
        for mode in ["baseline", "geometry"] {
            let id = format!("layout_equality/size_cache.rs/{family}/{seed:08x}/{mode}");
            let (family, seed, rounds, baseline) = attribution::world(&id, inventory).unwrap();
            generated::walk(family, seed, rounds, baseline, |turn, case, _| {
                if !turns.contains(&turn) {
                    return;
                }
                let result = observation(browser, case).map(|o| o.differences);
                if first_track.as_ref().is_some_and(|r| r.contains(&turn)) {
                    required += 1;
                    assert_eq!(result, Ok(Vec::new()), "{id} turn {turn}");
                }
                match result {
                    Ok(errors) if errors.is_empty() => agrees += 1,
                    Err(Outcome::Unsupported(_)) => refused += 1,
                    other => differences.push(format!("{id} turn {turn}: {other:?}")),
                }
            });
        }
    }
    eprintln!(
        "Populated static columns: {agrees} agree, {refused} refuse, {} disagree",
        differences.len()
    );
    assert_eq!((required, agrees + refused + differences.len()), (26, 60));
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// These complete browser readings share a sizing or fragmentation condition
/// with a disputed page. Each still has a supported continuation.
fn supported_neighbors(inventory: &[corpus::Entry], browser: &mut attribution::Browser) {
    for (seed, turn) in [
        (0x145, 29),
        (0x1b7, 22),
        (0x6e, 20),
        (0x1, 9),
        (0x14b, 28),
        (0x121, 13),
    ] {
        let id = format!("layout_equality/size_cache.rs/multicol/{seed:08x}/baseline");
        let (family, seed, rounds, baseline) = attribution::world(&id, inventory).unwrap();
        generated::walk_to(family, seed, rounds, baseline, turn, |case| {
            let o = observation(browser, case).unwrap();
            assert!(
                complete_agreement(&o.differences, &o.unresolved),
                "{id} turn {turn}: {:?} {:?}",
                o.differences,
                o.unresolved
            );
        });
    }
}
