use super::super::{Head, OriginState};
use super::*;

#[test]
fn a_default_order_run_fits_its_rows_and_frontier() {
    use std::mem::size_of;
    let flat = size_of::<(Vec<Value>, Option<String>)>();
    let run = size_of::<Run>();
    println!("default run: {run} bytes, rows and key frontier: {flat} bytes");
    assert!(run <= flat);
}

fn row(key: &str, title: &str) -> Value {
    Value::record(vec![Value::str(key), Value::str(title)])
}

fn shape(limit: usize) -> Shape {
    Shape {
        key: 0,
        limit,
        projected: None,
    }
}

fn base(limit: usize, keys: &[&str]) -> Run {
    let rows = keys.iter().map(|k| row(k, &format!("base {k}"))).collect();
    shape(limit).base(rows, limit)
}

fn listed(run: &Run) -> Vec<(String, String)> {
    listed_rows(&run.rows)
}

fn listed_rows(rows: &[Value]) -> Vec<(String, String)> {
    (rows.iter())
        .map(|r| match r {
            Value::Record(f) => (
                f[0].as_str().unwrap().to_owned(),
                f[1].as_str().unwrap().to_owned(),
            ),
            _ => panic!("a row"),
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    (expected.iter())
        .map(|(k, t)| ((*k).to_owned(), (*t).to_owned()))
        .collect()
}

#[test]
fn each_point_finds_its_keys_place() {
    let s = shape(8);
    let mut run = base(8, &["b", "d"]);
    let steps = [
        Step::Add(row("c", "added")),
        Step::Put(row("d", "put")),
        Step::Remove("b".into()),
        Step::Add(row("a", "first")),
    ];
    let moved = s.apply(&mut run, &steps);
    assert_eq!(
        listed(&run),
        pairs(&[("a", "first"), ("c", "added"), ("d", "put")])
    );
    assert_eq!((moved.entering, moved.changed, moved.leaving), (2, 1, 1));
}

#[test]
fn a_row_moved_past_the_projected_cutoff_can_move_back_in_the_same_edit() {
    let s = Shape {
        projected: Some((
            Order {
                index: 1,
                descending: true,
            },
            &ProjectedOrderLinks::PROJECTED,
        )),
        ..shape(3)
    };
    let mut run = Shape::projected_base(vec![row("b", "za"), row("c", "za"), row("a", "z")], 3);
    assert_eq!(listed(&run), pairs(&[("b", "za"), ("c", "za"), ("a", "z")]));
    let set =
        |key: &str, title| Step::Set(key.into(), vec![(1, Value::str(title))], Made::default());
    let mut after_first = run.clone();
    s.apply(&mut after_first, &[set("b", "v")]);
    assert_eq!(
        listed_rows(after_first.shown(3)),
        pairs(&[("c", "za"), ("a", "z")])
    );
    assert_eq!(
        listed(&after_first),
        pairs(&[("c", "za"), ("a", "z"), ("b", "v")])
    );
    s.apply(&mut run, &[set("b", "v"), set("b", "zz")]);
    assert_eq!(
        listed_rows(run.shown(3)),
        pairs(&[("b", "zz"), ("c", "za"), ("a", "z")])
    );
}

#[test]
fn projected_points_shift_at_most_one_full_window_plus_a_promotion() {
    let s = Shape {
        projected: Some((
            Order {
                index: 1,
                descending: false,
            },
            &ProjectedOrderLinks::PROJECTED,
        )),
        ..shape(MAX_WINDOW)
    };
    let item = |n: usize| {
        let rank = format!("{n:04}");
        Value::record(vec![
            Value::str(&rank),
            Value::str(&rank),
            Value::str("title"),
        ])
    };
    let assert_shifts = |moved: Moved| assert!(moved.shifts <= MAX_WINDOW + 1, "{moved:?}");
    let indices = |run: &Run| -> std::collections::BTreeMap<String, usize> {
        run.rows
            .iter()
            .enumerate()
            .map(|(index, row)| (s.key_of(row).to_owned(), index))
            .collect()
    };
    let shifted = |before: &std::collections::BTreeMap<String, usize>, after: &Run| {
        after
            .rows
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                before
                    .get(s.key_of(row))
                    .is_some_and(|prior| prior != index)
            })
            .count()
    };
    for overflow in [16, 144] {
        let mut run = Shape::projected_base(Vec::new(), MAX_WINDOW);
        for n in 1..=MAX_WINDOW + overflow {
            assert_shifts(s.apply(&mut run, &[Step::Put(item(n))]));
        }
        let before_insert = indices(&run);
        let then = std::time::Instant::now();
        let insert = s.apply(&mut run, &[Step::Put(item(0))]);
        let insert_elapsed = then.elapsed();
        assert_eq!(insert.shifts, shifted(&before_insert, &run));
        assert_shifts(s.apply(&mut run, &[Step::Put(item(MAX_WINDOW + overflow + 1))]));
        let before_remove = indices(&run);
        let then = std::time::Instant::now();
        let remove = s.apply(&mut run, &[Step::Remove("0000".into())]);
        let remove_elapsed = then.elapsed();
        assert_shifts(insert);
        assert_shifts(remove);
        assert_eq!(
            run.shown(MAX_WINDOW),
            (1..=MAX_WINDOW).map(item).collect::<Vec<_>>()
        );
        println!(
            "{overflow} retained beyond the prefix: {} entering shifts in {insert_elapsed:?}, {} leaving shifts in {remove_elapsed:?}",
            insert.shifts,
            remove.shifts,
        );
        assert_eq!(
            insert.shifts, MAX_WINDOW,
            "the entering move must be counted"
        );
        assert_eq!(
            remove.shifts,
            shifted(&before_remove, &run),
            "the leaving move counts each surviving key whose index changed"
        );
        assert_eq!(remove.shifts, MAX_WINDOW + 1);

        let mut expected = run.shown(MAX_WINDOW).to_vec();
        expected[0] = Value::record(vec![
            Value::str("0001"),
            Value::str("0001"),
            Value::str("renamed"),
        ]);
        let edit = Step::Set(
            "0001".into(),
            vec![(2, Value::str("renamed"))],
            Made::default(),
        );
        let then = std::time::Instant::now();
        let renamed = s.apply(&mut run, &[edit]);
        println!(
            "{overflow} retained beyond the prefix: {} title shifts, {:?}",
            renamed.shifts,
            then.elapsed()
        );
        assert_eq!(renamed.shifts, 0, "a title edit keeps its place");
        assert_eq!(run.shown(MAX_WINDOW), expected);
    }
}

#[test]
fn a_point_the_port_will_refuse_shows_nothing() {
    let s = shape(8);
    let mut run = base(8, &["b"]);
    let steps = [
        Step::Add(row("b", "duplicate")),
        Step::Put(row("z", "absent")),
        Step::Remove("y".into()),
    ];
    let moved = s.apply(&mut run, &steps);
    assert_eq!(listed(&run), pairs(&[("b", "base b")]));
    assert_eq!((moved.entering, moved.changed, moved.leaving), (0, 0, 0));
}

#[test]
fn a_full_run_presents_its_first_rows_and_hides_adds_past_the_base() {
    let s = shape(3);
    let mut run = base(3, &["b", "d", "f"]);
    assert_eq!(
        run.end(),
        Some("f"),
        "a read that filled its limit may have rows past it"
    );
    s.apply(&mut run, &[Step::Add(row("g", "past the end"))]);
    assert_eq!(
        run.rows.len(),
        3,
        "past an open base's end: unknown place, not shown"
    );
    let moved = s.apply(&mut run, &[Step::Add(row("a", "top"))]);
    assert_eq!(
        listed_rows(run.shown(3)),
        pairs(&[("a", "top"), ("b", "base b"), ("d", "base d")])
    );
    assert_eq!(
        run.rows.len(),
        4,
        "the fold keeps the row the list does not show"
    );
    assert_eq!((moved.entering, moved.leaving), (1, 1));
    // Removing the add shows the base's last row again; removing it and adding it back
    // shows it, since its key is on the base's known ground.
    s.apply(
        &mut run,
        &[Step::Remove("a".into()), Step::Remove("f".into())],
    );
    s.apply(&mut run, &[Step::Add(row("f", "back"))]);
    assert_eq!(
        listed_rows(run.shown(3)),
        pairs(&[("b", "base b"), ("d", "base d"), ("f", "back")])
    );
    // A run that held the whole collection shows an add past its last row.
    let mut whole = base(3, &["b"]);
    assert_eq!(whole.end(), None);
    s.apply(&mut whole, &[Step::Add(row("z", "end"))]);
    assert_eq!(listed(&whole), pairs(&[("b", "base b"), ("z", "end")]));
}

/// Point by point and from the base, a fold shows equal rows and shares every row no point
/// changed: an add's or put's row is the step's own object, and a set that changes nothing
/// keeps the row it names, the base's or a put's (LLP 1203.001 §3); a set that changed its
/// row keeps the row it made when its row did not change since. `apply` applies one edit's
/// steps point by point; `refold` folds the edits again from the base.
fn shares_rows(
    apply: impl Fn(Shape, &mut Run, &[Step]) -> Moved,
    refold: impl Fn(Shape, &Run, &[Vec<Step>]) -> Run,
) -> Result<(), String> {
    let s = shape(8);
    let start = base(8, &["b", "d", "f"]);
    let put = row("d", "two");
    let edits: Vec<Vec<Step>> = vec![
        vec![Step::Add(row("a", "one")), Step::Put(put.clone())],
        vec![Step::Remove("f".into()), set("a", &[(1, "five")])],
        vec![Step::Add(row("c", "three")), Step::Add(row("e", "four"))],
        vec![set("b", &[(1, "base b")]), set("d", &[(1, "two")])],
    ];
    let mut run = start.clone();
    let mut changed = 0;
    for steps in &edits {
        changed += apply(s, &mut run, steps).changed;
    }
    let folded = refold(s, &start, &edits);
    if listed(&run) != listed(&folded) {
        return Err(format!(
            "{:?} point by point, {:?} folded",
            listed(&run),
            listed(&folded)
        ));
    }
    // Nothing changed between the runs: every row is one object in both, "a" too, which
    // a set changed.
    for (a, b) in run.rows.iter().zip(&folded.rows) {
        if !exact_core_eval::same(a, b) {
            return Err(format!("{} is two objects", s.key_of(a)));
        }
    }
    let kept = |of: &Value| folded.rows.iter().any(|f| same(f, of));
    if !kept(&start.rows[0]) || !kept(&put) {
        return Err("a set that changes nothing replaced the row it names".into());
    }
    if changed != 2 {
        return Err(format!(
            "{changed} rows changed in view, not the put's and the set's"
        ));
    }
    Ok(())
}

fn folded(s: Shape, start: &Run, edits: &[Vec<Step>]) -> Run {
    s.fold(start, edits.iter().map(Vec::as_slice)).0
}

#[test]
fn folding_point_by_point_equals_folding_from_the_base_and_shares_rows() {
    shares_rows(|s, run, steps| s.apply(run, steps), folded).unwrap();
}

/// Seed: a fold again whose sets forget the rows they made, merging into a new row.
#[test]
fn seeded_refold_whose_sets_make_new_rows_is_refused() {
    let forgetting = |s: Shape, start: &Run, edits: &[Vec<Step>]| {
        let fresh = |step: &Step| match step {
            Step::Set(key, fields, _) => Step::Set(key.clone(), fields.clone(), Made::default()),
            step => step.clone(),
        };
        let edits: Vec<Vec<Step>> = (edits.iter())
            .map(|steps| steps.iter().map(fresh).collect())
            .collect();
        folded(s, start, &edits)
    };
    let error = shares_rows(|s, run, steps| s.apply(run, steps), forgetting).unwrap_err();
    assert_eq!(error, "a is two objects");
}

/// One press sets a's title and then a missing key; a second sets b's. The first is
/// refused and folded out: b's row is the object shown before the refusal.
#[test]
fn folding_out_a_refused_edit_keeps_the_row_object_of_another_pending_set() {
    let s = shape(8);
    let start = base(8, &["a", "b"]);
    let first = vec![set("a", &[(1, "A")]), set("z", &[(1, "missing")])];
    let second = vec![set("b", &[(1, "B")])];
    let mut shown = start.clone();
    s.apply(&mut shown, &first);
    s.apply(&mut shown, &second);
    let refolded = folded(s, &start, std::slice::from_ref(&second));
    assert_eq!(listed(&refolded), pairs(&[("a", "base a"), ("b", "B")]));
    assert!(
        same(&start.rows[0], &refolded.rows[0]),
        "a is not the base's row"
    );
    assert!(same(&shown.rows[1], &refolded.rows[1]), "b is a new object");
}

/// Seed: a set that makes a new row whatever it names (the merge always allocating).
#[test]
fn seeded_set_that_always_allocates_is_refused() {
    let always_allocating = |s: Shape, run: &mut Run, steps: &[Step]| {
        let mut moved = Moved::default();
        for step in steps {
            let step = match step {
                Step::Set(key, fields, _) => match run.rows.iter().find(|r| s.key_of(r) == key) {
                    Some(Value::Record(items)) => {
                        let mut items = items.to_vec();
                        for (place, value) in fields {
                            items[*place as usize] = value.clone();
                        }
                        Step::Put(Value::record(items))
                    }
                    _ => step.clone(),
                },
                step => step.clone(),
            };
            moved.changed += s.apply(run, &[step]).changed;
        }
        moved
    };
    let error = shares_rows(always_allocating, folded).unwrap_err();
    assert!(error.contains("is two objects"), "{error}");
}

#[test]
fn folding_out_a_refused_edit_shows_the_surviving_values() {
    let s = shape(4);
    let start = base(4, &["k"]);
    let first = vec![Step::Put(row("k", "first"))];
    let second = vec![Step::Put(row("k", "second"))];
    let (without_second, _) = s.fold(&start, [first.as_slice()]);
    assert_eq!(listed(&without_second), pairs(&[("k", "first")]));
    let (without_first, _) = s.fold(&start, [second.as_slice()]);
    assert_eq!(listed(&without_first), pairs(&[("k", "second")]));
}

/// The rows a fold may read: one binary search per point.
fn bound(limit: usize, points: usize) -> usize {
    points * ((usize::BITS - limit.leading_zeros()) as usize + 1)
}

/// The fold's law: folding `edits` (at most eight of at most eight points) over a full
/// base reads at most one binary search's rows per point, whatever the base's size.
fn within_law(
    limit: usize,
    fold: impl Fn(Shape, &Run, &[Vec<Step>]) -> (Run, Moved),
) -> Result<Moved, String> {
    let keys: Vec<String> = (0..limit).map(|i| format!("k{:06}", 2 * i)).collect();
    let start = shape(limit).base(keys.iter().map(|k| row(k, "base")).collect(), limit);
    let edits: Vec<Vec<Step>> = (0..8)
        .map(|e| {
            (0..8)
                .map(|p| {
                    let at = (e * 8 + p) * limit / 64;
                    match p % 4 {
                        0 => Step::Add(row(&format!("k{:06}", 2 * at + 1), "added")),
                        1 => Step::Put(row(&keys[at], "put")),
                        2 => Step::Set(
                            keys[at].clone(),
                            vec![(1, Value::str("set"))],
                            Default::default(),
                        ),
                        _ => Step::Remove(keys[at].clone()),
                    }
                })
                .collect()
        })
        .collect();
    let (run, moved) = fold(shape(limit), &start, &edits);
    let (reference, _) = shape(limit).fold(&start, edits.iter().map(Vec::as_slice));
    if listed(&run) != listed(&reference) {
        return Err("the run differs from the fold's".into());
    }
    if moved.probes > bound(limit, 64) {
        return Err(format!(
            "{} rows read for 64 points at {limit}, over {}",
            moved.probes,
            bound(limit, 64)
        ));
    }
    Ok(moved)
}

#[test]
fn the_fold_reads_one_search_per_point_at_two_sizes() {
    for limit in [32, 256] {
        let moved = within_law(limit, |s, base, edits| {
            s.fold(base, edits.iter().map(Vec::as_slice))
        })
        .unwrap();
        println!("fold at {limit}: {moved:?}");
        assert!(moved.entering > 0 && moved.changed > 0 && moved.leaving > 0);
    }
}

#[test]
fn the_fold_law_refuses_a_fold_that_rescans_every_edit_per_row() {
    // The seed: for each row of the base, every admitted edit's points are scanned for its
    // key, then the points are applied.
    let rescanning = |s: Shape, base: &Run, edits: &[Vec<Step>]| {
        let mut probes = 0;
        for row in &base.rows {
            for steps in edits {
                for step in steps {
                    probes += 1;
                    let key = match step {
                        Step::Add(r) | Step::Put(r) => s.key_of(r),
                        Step::Set(k, ..) | Step::Remove(k) => k,
                    };
                    let _ = key == s.key_of(row);
                }
            }
        }
        let (run, mut moved) = s.fold(base, edits.iter().map(Vec::as_slice));
        moved.probes += probes;
        (run, moved)
    };
    let refused = within_law(256, rescanning).unwrap_err();
    assert!(refused.contains("rows read for 64 points"), "{refused}");
}

fn note(key: &str, title: &str, body: &str) -> Value {
    Value::record(vec![Value::str(key), Value::str(title), Value::str(body)])
}

fn set(key: &str, fields: &[(u32, &str)]) -> Step {
    let fields = fields
        .iter()
        .map(|(place, v)| (*place, Value::str(v)))
        .collect();
    Step::Set(key.into(), fields, Default::default())
}

#[test]
fn a_set_shows_the_merged_row_and_a_refused_set_folds_out() {
    let s = shape(2);
    let start = s.base(vec![note("a", "title", "body"), note("c", "c", "c")], 2);
    let edit = vec![set("a", &[(1, "renamed")]), set("b", &[(1, "absent")])];
    let (run, moved) = s.fold(&start, [edit.as_slice()]);
    assert_eq!(run.rows[0], note("a", "renamed", "body"), "the others stay");
    assert_eq!(
        run.rows[1..],
        start.rows[1..],
        "an absent key shows nothing"
    );
    assert_eq!((moved.entering, moved.changed, moved.leaving), (0, 1, 0));
    let past = vec![set("d", &[(2, "past the end")])];
    assert_eq!(s.fold(&start, [past.as_slice()]).0.rows, start.rows);
    // The port refuses the edit: the run is folded again without it, as it was.
    let (refolded, _) = s.fold(&start, std::iter::empty());
    assert_eq!(refolded.rows, start.rows);
}

/// Generated steps over a run that holds the whole collection, against a sorted map that
/// states each point's rule on its own: add inserts an absent key, put replaces a present
/// row, set changes a present row's named fields, remove takes it out.
fn folds_as_the_model_states(apply: impl Fn(Shape, &mut Run, Step)) -> Result<usize, String> {
    use std::collections::BTreeMap;
    let s = shape(64);
    let mut run = s.base(vec![], 64);
    let mut model: BTreeMap<String, [String; 3]> = BTreeMap::new();
    let (mut bits, mut sets) = (7u64, 0);
    for _ in 0..2_000 {
        bits = bits
            .rotate_right(3)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(1);
        let key = ["a", "b", "c", "d", "e"][(bits % 5) as usize];
        let value = format!("v{}", bits >> 40 & 7);
        let step = match bits >> 20 & 3 {
            0 => {
                let slot = model.entry(key.into());
                if let std::collections::btree_map::Entry::Vacant(v) = slot {
                    v.insert([key.into(), value.clone(), "body".into()]);
                }
                Step::Add(note(key, &value, "body"))
            }
            1 => {
                if let Some(row) = model.get_mut(key) {
                    *row = [key.into(), value.clone(), "put".into()];
                }
                Step::Put(note(key, &value, "put"))
            }
            2 => {
                let place = 1 + (bits >> 30 & 1) as usize;
                if let Some(row) = model.get_mut(key) {
                    row[place].clone_from(&value);
                    sets += 1;
                }
                set(key, &[(place as u32, &value)])
            }
            _ => {
                model.remove(key);
                Step::Remove(key.into())
            }
        };
        apply(s, &mut run, step);
        let expected: Vec<Value> = (model.values()).map(|[k, t, b]| note(k, t, b)).collect();
        if run.rows != expected {
            let (folded, stated) = (listed3(&run.rows), listed3(&expected));
            return Err(format!("{folded:?} folded, {stated:?} stated"));
        }
    }
    Ok(sets)
}

fn listed3(rows: &[Value]) -> Vec<Vec<String>> {
    let text = |f: &Value| f.as_str().unwrap_or_default().to_owned();
    (rows.iter())
        .map(|r| match r {
            Value::Record(f) => f.iter().map(text).collect(),
            _ => vec![],
        })
        .collect()
}

#[test]
fn generated_steps_fold_as_the_map_model_states() {
    let sets = folds_as_the_model_states(|s, run, step| {
        s.apply(run, &[step]);
    })
    .unwrap();
    assert!(sets >= 200, "{sets} sets of a present row");
}

#[test]
fn seeded_set_folded_as_a_put_with_defaults_is_refused() {
    let error = folds_as_the_model_states(|s, run, step| {
        let step = match step {
            Step::Set(key, fields, _) => {
                let mut row = vec![Value::str(&key), Value::str(""), Value::str("")];
                for (place, value) in fields {
                    row[place as usize] = value;
                }
                Step::Put(Value::record(row))
            }
            step => step,
        };
        s.apply(run, &[step]);
    })
    .unwrap_err();
    assert!(error.contains("folded"), "{error}");
    println!("{error}");
}

/// An origin state over `base`, its edits admitted in order with the head each was posted
/// at (none: not posted yet), presenting their fold.
fn admitted_over(s: Shape, base: Vec<Value>, edits: &[(Vec<Step>, Option<u64>)]) -> OriginState {
    use super::super::{Admitted, Draws, Op};
    use exact_plan::collection::Declaration;
    use exact_plan::{FieldsId, RegionsId, SlotsId, TypesId};
    let declaration = Declaration {
        name: "notes".into(),
        shape: TypesId(0),
        key: FieldsId(0),
        authority: 0,
        order: vec![],
        region: RegionsId(0),
        pitch: 48.,
        pending: SlotsId(0),
        current: SlotsId(1),
        failure: SlotsId(2),
        sites: Default::default(),
        entities: vec![],
        served: None,
    };
    let replay = Draws::Replay(Default::default());
    let mut state = OriginState::new(
        declaration,
        SlotsId(3),
        0,
        Default::default(),
        384.,
        1,
        replay,
    );
    state.base = s.base(base, 8);
    let steps = edits.iter().map(|(steps, _)| steps.as_slice());
    state.presented = s.fold(&state.base, steps).0;
    for (counter, (steps, posted)) in (1..).zip(edits) {
        state.admitted.push(Admitted {
            op: Op { epoch: 1, counter },
            points: vec![],
            steps: steps.clone(),
            named: vec![],
            posted: posted.map(|seq| Head { seq, last_op: None }),
            committed: posted.is_some(),
            covered: false,
        });
    }
    state
}

/// A committed window that holds a row a set showed keeps the object the list shows
/// (LLP 1203.001 §3): the fold and the reconciliation each merge, and the reconciliation
/// takes the row the set made when the committed one equals it.
#[test]
fn a_window_that_holds_a_shown_set_keeps_the_shown_row() {
    let s = shape(8);
    let rows = vec![note("a", "title", "body"), note("b", "b", "b")];
    let steps = vec![set("a", &[(1, "renamed")]), set("b", &[(2, "b")])];
    let state = admitted_over(s, rows, &[(steps, Some(0))]);
    let committed = vec![note("a", "renamed", "body"), note("b", "b", "b")];
    let window = state.based(head(1), &committed);
    let held = |at: usize| same(&window.rows[at], &state.presented.rows[at]);
    assert!(held(0), "the set's row is replaced by an equal one");
    assert!(held(1) && same(&window.rows[1], &state.base.rows[1]));
}

fn head(seq: u64) -> Head {
    Head { seq, last_op: None }
}

/// Two sets pending on one key, the first of its title and the second of its body; a
/// window that holds only the first. The list shows the same row objects after the read:
/// none is made again, and the read probes the shown rows no more than one without sets.
#[test]
fn a_window_that_holds_the_first_of_two_sets_keeps_the_shown_row() {
    let s = shape(8);
    let rows = || vec![note("a", "title", "body"), note("b", "b", "b")];
    let (first, second) = (set("a", &[(1, "T")]), set("a", &[(2, "B")]));
    let edits = [(vec![first], Some(0)), (vec![second], None)];
    let state = admitted_over(s, rows(), &edits);
    assert_eq!(state.presented.rows[0], note("a", "T", "B"));
    let committed = vec![note("a", "T", "body"), note("b", "b", "b")];
    let window = state.based(head(1), &committed);
    // The runner folds its own admitted steps again over the window.
    let (shown, _) = s.fold(&window, [state.admitted[1].steps.as_slice()]);
    let made = (0..2).filter(|&at| !same(&shown.rows[at], &state.presented.rows[at]));
    assert_eq!(made.count(), 0, "rows the list shows as new objects");
    // A window over the same rows that holds no pending set probes as many rows.
    let plain = admitted_over(s, rows(), &[]);
    plain.based(head(1), &rows());
    assert_eq!(state.counts().diffed, plain.counts().diffed, "probes");
}

/// The sets the worker's check posts through the port (`worker_tests`,
/// `sets_change_the_field_at_their_place`) fold to the rows the store holds after each:
/// the field at the set's place changes and no other.
#[test]
fn a_set_of_one_place_folds_as_the_store_holds_it() {
    let s = shape(8);
    let mut run = s.base(vec![note("a", "title", "body")], 8);
    s.apply(&mut run, &[set("a", &[(1, "renamed")])]);
    assert_eq!(run.rows, [note("a", "renamed", "body")]);
    s.apply(&mut run, &[set("a", &[(2, "rewritten")])]);
    assert_eq!(run.rows, [note("a", "renamed", "rewritten")]);
}

#[cfg(debug_assertions)]
#[test]
fn the_stamp_work_bound_refuses_a_full_scan_with_the_right_stamp() {
    use super::super::{Field, Point};

    let check =
        |count, stamp: fn(&OriginState, &mut [Point], &Run, usize) -> Result<(), &'static str>| {
            let state = admitted_over(shape(8), Vec::new(), &[]);
            let run = Run::whole(
                (1..=count)
                    .rev()
                    .map(|stamp| Value::record(vec![Value::Number(stamp as f64)]))
                    .collect(),
            );
            let mut points = [Point::Add(vec![Field::Number(0.)])];
            stamp(&state, &mut points, &run, 0).unwrap();
            let Point::Add(fields) = &points[0] else {
                unreachable!()
            };
            assert!(matches!(fields[0], Field::Number(value) if value == (count as f64).next_up()));
            let counts = state.counts();
            assert_eq!(counts.stamped_points, 1);
            (counts.stamp_floor_reads == 1)
                .then_some(())
                .ok_or(counts.stamp_floor_reads)
        };
    let full_scan = |state: &OriginState, points: &mut [Point], run: &Run, field| {
        state.stamp_rows(points, &run.rows, field, f64::NEG_INFINITY)
    };
    let leading = |state: &OriginState, points: &mut [Point], run: &Run, field| {
        state.stamp_rows(points, run.shown(1), field, f64::NEG_INFINITY)
    };
    for count in [1, 8] {
        assert_eq!(check(count, leading), Ok(()));
    }
    assert_eq!(check(1, full_scan), Ok(()));
    assert_eq!(check(8, full_scan), Err(8));
}

#[test]
fn a_staged_refusal_pair_beside_the_journal_fails_the_layout_bound() {
    use super::super::{AdmissionJournal, Named, Point, Staged};
    use std::mem::size_of;
    // The layout that carried a stamp refusal on every staged record, flat origins too.
    #[allow(dead_code)]
    struct Seeded {
        points: Vec<Point>,
        named: Vec<Named>,
        refusal: Option<(&'static str, &'static str)>,
        journal: AdmissionJournal,
        steps: Vec<Step>,
        run: Option<Run>,
    }
    #[allow(dead_code)]
    struct Unstamped {
        points: Vec<Point>,
        named: Vec<Named>,
        admit: bool,
        journal: Option<String>,
        steps: Vec<Step>,
        run: Option<Run>,
    }
    println!(
        "staged {} B, seeded {} B",
        size_of::<Staged>(),
        size_of::<Seeded>()
    );
    assert_eq!(size_of::<Staged>(), size_of::<Unstamped>());
    assert!(size_of::<Seeded>() > size_of::<Unstamped>());
}
