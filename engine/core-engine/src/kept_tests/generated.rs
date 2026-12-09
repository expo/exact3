//! Generated edit schedules: keyed groups, each a parent of keyed items, whose states are
//! drawn so that one turn moves a group and inserts or removes items under it, changes the
//! items of two and three groups at once, and creates nodes in slots an acknowledged
//! removal freed. Some takes are refused by the scene's change after their numbers were
//! staged, and retried. Every revision built from the delta is compared byte for byte with
//! the whole comparison, and the installed host numbers with the ones a whole projection
//! issues from the numbers held before the take (see `compare_publication`).
use super::*;

const GROUPS: [&str; 4] = ["g1", "g2", "g3", "g4"];
const ITEMS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
const STATES: usize = 10;

/// A state: the groups in order, each with its items in order.
type State = Vec<(usize, Vec<usize>)>;

/// A small deterministic generator.
struct Draw(u64);
impl Draw {
    fn next(&mut self, n: usize) -> usize {
        self.0 = (self.0.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

/// The next state: one to three edits of `s`, each a group moved, a group added or
/// removed, an item inserted, removed or moved, chosen so that a move and an edit under
/// the moved group often land in one turn.
fn edit(s: &State, d: &mut Draw) -> State {
    let mut s = s.clone();
    for _ in 0..1 + d.next(3) {
        match d.next(6) {
            0 if s.len() > 1 => {
                let (a, b) = (d.next(s.len()), d.next(s.len()));
                let g = s.remove(a);
                s.insert(b.min(s.len()), g);
            }
            1 if s.len() < GROUPS.len() => {
                let free: Vec<usize> = (0..GROUPS.len())
                    .filter(|g| !s.iter().any(|(h, _)| h == g))
                    .collect();
                let g = free[d.next(free.len())];
                let at = d.next(s.len() + 1);
                s.insert(at, (g, vec![d.next(ITEMS.len())]));
            }
            2 if s.len() > 1 => {
                s.remove(d.next(s.len()));
            }
            _ if !s.is_empty() => {
                let g = d.next(s.len());
                let items = &mut s[g].1;
                match d.next(3) {
                    0 if items.len() < ITEMS.len() => {
                        let free: Vec<usize> =
                            (0..ITEMS.len()).filter(|i| !items.contains(i)).collect();
                        let i = free[d.next(free.len())];
                        let at = d.next(items.len() + 1);
                        items.insert(at, i);
                    }
                    1 if !items.is_empty() => {
                        items.remove(d.next(items.len()));
                    }
                    _ if items.len() > 1 => {
                        let i = items.remove(d.next(items.len()));
                        let at = d.next(items.len() + 1);
                        items.insert(at, i);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    s
}

/// The plan's source for `states`, with `step` initially `initial`.
fn source(states: &[State], initial: &str) -> String {
    let list = |names: &mut dyn Iterator<Item = &str>| {
        let quoted: Vec<String> = names.map(|n| format!("\"{n}\"")).collect();
        format!("[{}]", quoted.join(", "))
    };
    let mut groups = "[]".to_string();
    let mut items = "[]".to_string();
    for (k, state) in states.iter().enumerate().rev() {
        let names = list(&mut state.iter().map(|(g, _)| GROUPS[*g]));
        groups = format!("(step == \"{k}\" ? {names} : {groups})");
        let mut by_group = "[]".to_string();
        for (g, held) in state.iter().rev() {
            let names = list(&mut held.iter().map(|i| ITEMS[*i]));
            by_group = format!("(g == \"{}\" ? {names} : {by_group})", GROUPS[*g]);
        }
        items = format!("(step == \"{k}\" ? {by_group} : {items})");
    }
    head(initial)
        + &format!(
            "      view\n        for g in {groups} key=g\n          view\n            text g\n            for item in {items} key=item\n              button press=pick(`${{g}}:${{item}}`) testId=`row-${{g}}-${{item}}`\n                text `${{g}}:${{item}}`\n"
        )
}

/// One generated schedule's states, the walk through them, and the refused takes.
fn drawn(seed: u64) -> (Vec<State>, Vec<usize>, Vec<usize>) {
    let mut d = Draw(seed);
    let mut states = vec![vec![(0, vec![0, 1, 2]), (1, vec![3, 4]), (2, vec![5])]];
    while states.len() < STATES {
        let next = edit(states.last().unwrap(), &mut d);
        states.push(next);
    }
    let mut walk: Vec<usize> = (0..STATES).collect();
    walk.extend((0..8).map(|_| d.next(STATES)));
    let refused_takes = (1..walk.len()).filter(|_| d.next(4) == 0).collect();
    (states, walk, refused_takes)
}

/// One generated schedule.
fn schedule(seed: u64) -> Schedule {
    let (states, walk, refused_takes) = drawn(seed);
    const NAMES: [&str; STATES] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    Schedule {
        name: "generated",
        source: Box::new(move |initial| source(&states, initial)),
        steps: walk.into_iter().map(|i| (NAMES[i], false)).collect(),
        press: "row-g1-a",
        rows_only: 0,
        refused_takes,
    }
}

/// The kinds of turn a schedule takes, from its states: a group moved while items under it
/// are inserted or removed; items changed under two and under three groups at once; items
/// created after an earlier turn removed some, so that freed slots are reused; and a take
/// the scene's change refuses.
#[derive(Default, Debug)]
struct Kinds {
    moved_and_edited: usize,
    two_parents: usize,
    three_parents: usize,
    reused: usize,
    refused: usize,
}

fn kinds(seed: u64, k: &mut Kinds) {
    let (states, walk, refused) = drawn(seed);
    let mut removed_before = false;
    for w in walk.windows(2) {
        let (a, b) = (&states[w[0]], &states[w[1]]);
        let order = |s: &State| -> Vec<usize> {
            let kept: Vec<usize> = s.iter().map(|(g, _)| *g).collect();
            kept.into_iter()
                .filter(|g| a.iter().any(|(h, _)| h == g) && b.iter().any(|(h, _)| h == g))
                .collect()
        };
        let (before, after) = (order(a), order(b));
        let moved: Vec<usize> = (after.iter().enumerate())
            .filter(|&(i, g)| before.get(i) != Some(g))
            .map(|(_, &g)| g)
            .collect();
        let items = |s: &State, g: usize| s.iter().find(|(h, _)| *h == g).map(|(_, i)| i.clone());
        let changed: Vec<usize> = (after.iter())
            .copied()
            .filter(|&g| items(a, g) != items(b, g))
            .collect();
        let count = |s: &State| s.iter().map(|(_, i)| i.len() + 1).sum::<usize>();
        let removes = a
            .iter()
            .any(|(g, i)| items(b, *g).is_none_or(|j| i.iter().any(|x| !j.contains(x))));
        let creates = b
            .iter()
            .any(|(g, i)| items(a, *g).is_none_or(|j| i.iter().any(|x| !j.contains(x))));
        k.moved_and_edited += usize::from(moved.iter().any(|g| changed.contains(g)));
        k.two_parents += usize::from(changed.len() >= 2);
        k.three_parents += usize::from(changed.len() >= 3);
        k.reused += usize::from(creates && removed_before);
        removed_before |= removes || count(b) < count(a);
    }
    // A native catalogue's producer has no change to refuse (see `run_inner`).
    if cfg!(not(exact_native)) {
        k.refused += refused.len();
    }
}

/// How many schedules the check generates, and the fewest revisions built from the delta
/// it must compare: a check whose turns all fell back to the whole projection compares
/// nothing.
const SCHEDULES: u64 = 32;
const FLOOR: usize = 600;
/// The fewest turns of each kind the schedules draw.
const KINDS: usize = 20;

#[test]
fn generated_edits_built_from_the_delta_equal_the_comparison() {
    let mut failures = vec![];
    let (mut turns, mut checked) = (0, 0);
    for seed in 0..SCHEDULES {
        let s = schedule(seed);
        turns += s.steps.len() - 1;
        let found =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_counted(&s, Seed::None)));
        match found {
            Ok((n, found)) => {
                checked += n;
                failures.extend(found.into_iter().map(|f| format!("seed {seed}: {f}")));
            }
            Err(e) => failures.push(format!("seed {seed}: panicked: {}", panic_text(&e))),
        }
    }
    let mut k = Kinds::default();
    (0..SCHEDULES).for_each(|seed| kinds(seed, &mut k));
    eprintln!("{turns} generated turns, {checked} revisions built from the delta compared, {k:?}");
    if cfg!(not(exact_native)) && checked < FLOOR {
        failures.push(format!("{checked} revisions compared, at least {FLOOR}"));
    }
    // A generator that stopped drawing a kind of turn would check it no more.
    let drawn = [
        k.moved_and_edited,
        k.two_parents,
        k.three_parents,
        k.reused,
        if cfg!(exact_native) { KINDS } else { k.refused },
    ];
    if drawn.iter().any(|&n| n < KINDS) {
        failures.push(format!("{k:?}: each kind at least {KINDS} turns"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The generated check refuses a structural revision built out of the comparison's order.
#[cfg(not(exact_native))]
#[test]
fn the_generated_check_refuses_its_seed() {
    let (_, found) = run_counted(&schedule(0), Seed::Unordered);
    assert!(
        found.iter().any(|f| f.contains("built from rows")),
        "{found:#?}"
    );
}

/// A schedule through `states` in order, with no refused take.
fn named(name: &'static str, states: Vec<State>) -> Schedule {
    const NAMES: [&str; STATES] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    let steps = (0..states.len()).map(|i| (NAMES[i], false)).collect();
    Schedule {
        name,
        source: Box::new(move |initial| source(&states, initial)),
        steps,
        press: "row-g1-a",
        rows_only: 0,
        refused_takes: vec![],
    }
}

/// Two scenes a byte comparison taken after installation missed: two groups swapped while
/// an item is appended to the one that moves first, so the insertion starts at the end of
/// the moved run; and two groups whose slot order is not their order on the page, each
/// given one item after an acknowledged removal freed two slots, so the walk issues the
/// reused slots' numbers to the earlier group's child first.
#[test]
fn a_move_with_an_insertion_and_reused_numbers_equal_the_comparison() {
    let (a, b, c, d, e, f) = (0, 1, 2, 3, 4, 5);
    let appended = named(
        "moved-and-appended",
        vec![
            vec![(0, vec![a, b]), (1, vec![c])],
            vec![(1, vec![c, d]), (0, vec![a, b])],
        ],
    );
    let reused = named(
        "reused-numbers",
        vec![
            vec![(1, vec![c, d]), (2, vec![e])],
            vec![(0, vec![a]), (1, vec![c, d]), (2, vec![e])],
            vec![(0, vec![a]), (1, vec![c])],
            vec![(0, vec![a, b]), (1, vec![c, f])],
        ],
    );
    let mut failures = vec![];
    for s in [appended, reused] {
        let (checked, found) = run_counted(&s, Seed::None);
        failures.extend(found);
        if cfg!(not(exact_native)) && checked == 0 {
            failures.push(format!("{}: nothing built from the delta", s.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Two equal-length edits under two parents with `between` unchanged rows between them: the
/// installation visits each edit's run and nothing between, at 8 and 64 rows between.
#[cfg(all(not(exact_native), debug_assertions))]
#[test]
fn two_equal_edits_visit_only_their_runs() {
    let mut visited = vec![];
    for between in [8, 64] {
        let middle: Vec<String> = (0..between).map(|i| format!("\"m{i}\"")).collect();
        let middle = middle.join(", ");
        let source = move |initial: &str| {
            head(initial)
                + &format!(
                    "      view\n        for g in [\"g1\", \"g2\", \"g3\"] key=g\n          view\n            for item in (g == \"g2\" ? [{middle}] : step == \"1\" ? (g == \"g1\" ? [\"b\"] : [\"d\"]) : (g == \"g1\" ? [\"a\"] : [\"c\"])) key=item\n              text item\n"
                )
        };
        let plan = contract::compile(&source("0")).unwrap();
        let mut live = booted(&plan);
        live.engine.tests.check = Some((0, vec![]));
        let before = live.engine.table_work().unwrap();
        assert!(live.apply(&Op::Type("go", "1".into())).contains("Accepted"));
        settle(&mut live).unwrap();
        let after = live.engine.table_work().unwrap();
        let (checked, found) = live.engine.tests.check.take().unwrap();
        assert!(found.is_empty(), "{found:#?}");
        assert_eq!(checked, 1, "one revision built from the delta");
        assert_eq!(after.whole_projections, before.whole_projections);
        visited.push(after.positions_visited - before.positions_visited);
    }
    println!("positions visited at 8 and 64 rows between: {visited:?}");
    assert_eq!(visited[0], visited[1], "{visited:?}");
}
