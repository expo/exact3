use super::*;

fn row(key: &str, title: &str) -> Value {
    Value::record(vec![Value::str(key), Value::str(title)])
}

fn shape(limit: usize) -> Shape {
    Shape { key: 0, limit }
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
        run.end.as_deref(),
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
    assert_eq!(whole.end, None);
    s.apply(&mut whole, &[Step::Add(row("z", "end"))]);
    assert_eq!(listed(&whole), pairs(&[("b", "base b"), ("z", "end")]));
}

#[test]
fn folding_point_by_point_equals_folding_from_the_base_and_shares_rows() {
    let s = shape(4);
    let start = base(4, &["b", "d", "f"]);
    let edits: Vec<Vec<Step>> = vec![
        vec![Step::Add(row("a", "one")), Step::Put(row("d", "two"))],
        vec![Step::Remove("f".into())],
        vec![Step::Add(row("c", "three")), Step::Add(row("e", "four"))],
    ];
    let mut run = start.clone();
    for steps in &edits {
        s.apply(&mut run, steps);
    }
    let (folded, _) = s.fold(&start, edits.iter().map(Vec::as_slice));
    assert_eq!(listed(&run), listed(&folded));
    assert!(run
        .rows
        .iter()
        .zip(&folded.rows)
        .all(|(a, b)| crate::compare::same(a, b)));
    let b = &start.rows[0];
    assert!(folded.rows.iter().any(|r| crate::compare::same(r, b)));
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
                    match p % 3 {
                        0 => Step::Add(row(&format!("k{:06}", 2 * at + 1), "added")),
                        1 => Step::Put(row(&keys[at], "put")),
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
                        Step::Remove(k) => k,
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
