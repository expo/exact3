//! The table-work laws (LLP 1190 C9.2): the work one operation causes at the loops that
//! can grow with a table, counted in a development build at sizes tenfold and more apart,
//! each operation against the bound it must obey. Every failure is reported in one run.
use exact_core::table_work::TableCounters;
use exact_core_cost::drive::{notes_reply, notes_turn, rows_op, NotesStep, Op};
use exact_core_cost::*;

/// The bound one counter obeys for one operation.
#[derive(Clone, Copy, Debug)]
pub enum Bound {
    /// At most this many at every size.
    AtMost(u64),
    /// At most `per_row` per row of the list plus `fixed`: a reply's ingestion.
    PerRow { per_row: u64, fixed: u64 },
    /// At each larger size at most 1.25 times its reading at the smallest size.
    Flat,
    /// At most `per` for each node the operation's revisions change, plus `fixed`.
    Changed { per: u64, fixed: u64 },
}

/// The counters in the order the laws name them.
pub const NAMES: [&str; 13] = [
    "rows_rendered",
    "rows_reconciled",
    "bindings_run",
    "keys_compared",
    "sites_projected",
    "entries_compared",
    "commit_reclaims",
    "acknowledgement_visits",
    "bytes_copied",
    "positions_shifted",
    "positions_visited",
    "whole_projections",
    "orders_recomposed",
];
fn field(c: &TableCounters, name: &str) -> u64 {
    match name {
        "rows_rendered" => c.rows_rendered,
        "rows_reconciled" => c.rows_reconciled,
        "bindings_run" => c.bindings_run,
        "keys_compared" => c.keys_compared,
        "sites_projected" => c.sites_projected,
        "entries_compared" => c.entries_compared,
        "commit_reclaims" => c.commit_reclaims,
        "acknowledgement_visits" => c.acknowledgement_visits,
        "bytes_copied" => c.bytes_copied,
        "positions_shifted" => c.positions_shifted,
        "positions_visited" => c.positions_visited,
        "whole_projections" => c.whole_projections,
        "orders_recomposed" => c.orders_recomposed,
        _ => unreachable!("{name}"),
    }
}
fn minus(a: TableCounters, b: TableCounters) -> TableCounters {
    TableCounters {
        rows_rendered: a.rows_rendered - b.rows_rendered,
        rows_reconciled: a.rows_reconciled - b.rows_reconciled,
        bindings_run: a.bindings_run - b.bindings_run,
        keys_compared: a.keys_compared - b.keys_compared,
        sites_projected: a.sites_projected - b.sites_projected,
        entries_compared: a.entries_compared - b.entries_compared,
        commit_reclaims: a.commit_reclaims - b.commit_reclaims,
        acknowledgement_visits: a.acknowledgement_visits - b.acknowledgement_visits,
        bytes_copied: a.bytes_copied - b.bytes_copied,
        positions_shifted: a.positions_shifted - b.positions_shifted,
        positions_visited: a.positions_visited - b.positions_visited,
        whole_projections: a.whole_projections - b.whole_projections,
        orders_recomposed: a.orders_recomposed - b.orders_recomposed,
    }
}

/// The operations of the table, each with the law of every counter it names. A counter a
/// law leaves out is reported and not bounded.
pub fn laws(op: &str) -> Vec<(&'static str, Bound)> {
    use Bound::*;
    let selective = |rendered: u64, reconciled: u64, projected: u64| {
        vec![
            ("rows_rendered", AtMost(rendered)),
            ("rows_reconciled", AtMost(reconciled)),
            ("bindings_run", Flat),
            ("sites_projected", AtMost(projected)),
            ("entries_compared", Flat),
            ("acknowledgement_visits", Flat),
            ("bytes_copied", Flat),
            ("positions_shifted", AtMost(0)),
            // A created column's own places, and nothing between or after.
            ("positions_visited", AtMost(projected)),
            ("whole_projections", AtMost(0)),
        ]
    };
    let ingest = PerRow {
        per_row: 2,
        fixed: 16,
    };
    match op {
        // One row's text changes: one row rendered and reconciled, its text node published.
        "press-head" | "press-middle" | "press-tail" => {
            let mut v = selective(1, 1, 2);
            v.push(("keys_compared", AtMost(4)));
            v
        }
        // The open note's column renders again; the list's occurrence is not visited.
        "notes-type" => {
            let mut v = selective(1, 1, 2);
            v.push(("keys_compared", Flat));
            v
        }
        // The detail is pushed: its column is created beside the list's, and the stack's
        // navigation key changes. Back removes the column. Neither visits the list.
        "notes-press" | "notes-back" => {
            let mut v = selective(1, 1, 8);
            v.push(("keys_compared", Flat));
            v
        }
        "reply-equal" => {
            let mut v = selective(0, 0, 0);
            v.push(("keys_compared", ingest));
            v
        }
        // One row's title changes; matching the reply with the rows reads each key. In
        // Notes the list is kept inside the navigation stack's occurrence.
        "reply-one-head" | "reply-one-middle" | "reply-one-tail" | "notes-reply-one" => {
            let mut v = selective(1, 1, 2);
            v.push(("keys_compared", ingest));
            v
        }
        // The rows' parent changes a property: its own record and label, nothing of its
        // children.
        "parent-property" => {
            let mut v = selective(0, 0, 2);
            v.push(("keys_compared", AtMost(4)));
            v
        }
        // A row is added, removed or moved: the region touches that row alone, and the
        // revision is built from the nodes it changes: the row, its parent's child list and
        // the rows whose place or frame the edit moves. A routed plan whose rows carry a
        // navigation key obeys the same laws.
        "insert-head" | "insert-middle" | "insert-tail" => structural(1, 1, 0),
        "remove-head" | "remove-middle" | "remove-tail" => structural(0, 1, 0),
        // The moved row is taken out of the run and placed again: two order edits. The
        // parent keeps its length, so the turn composes its splices again to learn whether
        // its order changed: two edits and the moved row compared.
        "move-head-to-tail" => structural(0, 2, 3),
        _ => match op.strip_prefix("keyed-") {
            Some(op) => laws(op),
            None => vec![],
        },
    }
}

fn structural(rendered: u64, reconciled: u64, recomposed: u64) -> Vec<(&'static str, Bound)> {
    use Bound::*;
    vec![
        ("rows_rendered", AtMost(rendered)),
        ("rows_reconciled", AtMost(reconciled)),
        ("orders_recomposed", AtMost(recomposed)),
        ("bindings_run", Flat),
        (
            "keys_compared",
            PerRow {
                per_row: 2,
                fixed: 16,
            },
        ),
        // Each rebuilt node compares its record and its 13 side tables; a created one is
        // published without comparison; the entries are compared once each.
        ("sites_projected", Changed { per: 1, fixed: 2 }),
        ("entries_compared", Changed { per: 14, fixed: 32 }),
        ("acknowledgement_visits", Flat),
        // The parent's child list is published whole, as the wire carries it, and each
        // republished row with its own child.
        (
            "bytes_copied",
            PerRow {
                per_row: 8,
                fixed: 64,
            },
        ),
        // The items after the edit take new places: a row's two nodes, the row a changed
        // node since the edit moves it.
        ("positions_shifted", Changed { per: 2, fixed: 2 }),
        // The installation reads each run's places and those the length change moves.
        ("positions_visited", Changed { per: 2, fixed: 2 }),
        ("whole_projections", AtMost(0)),
    ]
}

/// One reading: the size, the counters and the nodes the operation's revisions changed.
pub type Reading = (usize, TableCounters, u64);

/// Every failure of `op`'s laws over its readings by size, smallest first.
pub fn refusals(op: &str, readings: &[Reading]) -> Vec<String> {
    let mut out = vec![];
    let (_, base, _) = readings[0];
    for (name, bound) in laws(op) {
        for &(n, c, changed) in readings {
            let v = field(&c, name);
            let ok = match bound {
                Bound::AtMost(k) => v <= k,
                Bound::PerRow { per_row, fixed } => v <= per_row * n as u64 + fixed,
                Bound::Flat => 4 * v <= 5 * field(&base, name).max(4),
                Bound::Changed { per, fixed } => v <= per * changed + fixed,
            };
            if !ok {
                let what = format!("{name} = {v} breaks {bound:?} ({changed} nodes changed)");
                out.push(format!("{op} at {n}: {what}"));
            }
        }
    }
    out
}

/// The counted work of `op` at `n` rows on `plan`, and the nodes its revisions change.
fn counted_rows(plan: &[u8], n: usize, op: Op) -> Reading {
    let decoded = decode(plan);
    let mut readings = vec![];
    let observe = |e: &exact_core_engine::CoreEngine<'_>| readings.push(e.table_work());
    let sample = rows_op(core(&decoded).unwrap(), n, op, observe);
    (n, work(&readings), sample.changed as u64)
}
fn counted_notes(n: usize, step: Option<NotesStep>) -> Reading {
    let decoded = decode(&notes_plan());
    let mut readings = vec![];
    let observe = |e: &exact_core_engine::CoreEngine<'_>| readings.push(e.table_work());
    let sample = match step {
        Some(step) => notes_turn(core(&decoded).unwrap(), n, step, observe),
        None => notes_reply(core(&decoded).unwrap(), n, observe),
    };
    (n, work(&readings), sample.changed as u64)
}
fn work(readings: &[Option<TableCounters>]) -> TableCounters {
    let before = readings[0].unwrap_or_default();
    minus(readings[1].expect("a booted session"), before)
}

fn sizes() -> Vec<usize> {
    std::env::var("EXACT_CORE_COST_SIZES")
        .map(|v| v.split(',').map(|n| n.parse().unwrap()).collect())
        .unwrap_or(vec![10, 1_000, 10_000])
}

/// Each Rows operation, on the Rows plan and, for the structural ones, on its routed
/// variant whose rows carry navigation keys, and Notes' press to the detail, typed character,
/// Back and one-row reply, at 10, 1,000 and 10,000 rows, every counter printed and every law
/// checked.
#[test]
#[ignore = "development counters over the table's operations at 10, 1,000 and 10,000 rows"]
fn table_work_obeys_its_laws() {
    assert!(cfg!(debug_assertions), "counting is development-only");
    let sizes = sizes();
    let mut failures = vec![];
    let src = include_str!("../../cost/src/rows.contract");
    let rows = exact_engine_cost::rows_plan();
    let keyed = contract::compile(&keyed_source(src)).unwrap().encode();
    let parent = contract::compile(&parent_source(src)).unwrap().encode();
    let mut ops: Vec<(String, &[u8], usize)> = vec![];
    for (i, op) in Op::matrix(10).iter().enumerate() {
        let name = op.name(10);
        if matches!(op, Op::Insert(_) | Op::Remove(_) | Op::Move) {
            ops.push((format!("keyed-{name}"), &keyed, i));
        }
        ops.push((name, &rows, i));
    }
    for (name, plan, i) in &ops {
        let readings: Vec<Reading> = (sizes.iter())
            .map(|&n| counted_rows(plan, n, Op::matrix(n)[*i]))
            .collect();
        failures.extend(report(name, &readings));
    }
    let readings: Vec<Reading> = (sizes.iter())
        .map(|&n| counted_rows(&parent, n, Op::Parent))
        .collect();
    failures.extend(report("parent-property", &readings));
    let notes = [
        ("notes-press", Some(NotesStep::Press)),
        ("notes-type", Some(NotesStep::Type)),
        ("notes-back", Some(NotesStep::Back)),
        ("notes-reply-one", None),
    ];
    for (op, step) in notes {
        let readings: Vec<Reading> = sizes.iter().map(|&n| counted_notes(n, step)).collect();
        failures.extend(report(op, &readings));
    }
    for f in &failures {
        println!("LAW {f}");
    }
    assert!(failures.is_empty(), "{} laws fail", failures.len());
}

/// Print each reading of `op` and return its laws' failures.
fn report(op: &str, readings: &[Reading]) -> Vec<String> {
    for &(n, c, changed) in readings {
        println!("TABLE {} changed {changed}", line(n, op, &c));
    }
    refusals(op, readings)
}

fn line(n: usize, op: &str, c: &TableCounters) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("n".into(), n.into());
    m.insert("op".into(), op.into());
    for name in NAMES {
        m.insert(name.into(), field(c, name).into());
    }
    m.into()
}

/// The laws refuse readings that grow with the list: a press that renders every row, a
/// reply that compares every entry again, an acknowledgement that releases the scene.
#[test]
fn the_laws_refuse_each_seeded_excess() {
    let small = TableCounters {
        rows_rendered: 1,
        rows_reconciled: 1,
        bindings_run: 6,
        keys_compared: 2,
        sites_projected: 1,
        entries_compared: 9,
        commit_reclaims: 0,
        acknowledgement_visits: 9,
        bytes_copied: 900,
        positions_shifted: 0,
        positions_visited: 0,
        whole_projections: 0,
        orders_recomposed: 0,
    };
    let readings = |large: TableCounters| vec![(10, small, 2), (10_000, large, 2)];
    assert!(refusals("press-head", &readings(small)).is_empty());
    let seeds = [
        (
            "rows_rendered",
            TableCounters {
                rows_rendered: 10_000,
                ..small
            },
        ),
        (
            "rows_reconciled",
            TableCounters {
                rows_reconciled: 10_000,
                ..small
            },
        ),
        (
            "bindings_run",
            TableCounters {
                bindings_run: 60_000,
                ..small
            },
        ),
        (
            "keys_compared",
            TableCounters {
                keys_compared: 20_000,
                ..small
            },
        ),
        (
            "sites_projected",
            TableCounters {
                sites_projected: 10_000,
                ..small
            },
        ),
        (
            "entries_compared",
            TableCounters {
                entries_compared: 9_000,
                ..small
            },
        ),
        (
            "acknowledgement_visits",
            TableCounters {
                acknowledgement_visits: 9_000,
                ..small
            },
        ),
        (
            "bytes_copied",
            TableCounters {
                bytes_copied: 900_000,
                ..small
            },
        ),
        (
            "positions_shifted",
            TableCounters {
                positions_shifted: 1,
                ..small
            },
        ),
        (
            "positions_visited",
            TableCounters {
                positions_visited: 10_000,
                ..small
            },
        ),
        (
            "whole_projections",
            TableCounters {
                whole_projections: 1,
                ..small
            },
        ),
    ];
    for (name, large) in seeds {
        let refused = refusals("press-head", &readings(large));
        assert_eq!(refused.len(), 1, "{name}: {refused:?}");
        assert!(refused[0].contains(name), "{refused:?}");
    }
    let reply = |keys| TableCounters {
        keys_compared: keys,
        ..small
    };
    assert!(refusals("reply-one-head", &readings(reply(20_016))).is_empty());
    assert_eq!(
        refusals("reply-one-head", &readings(reply(30_000))).len(),
        1
    );
    // A structural revision built from the whole projection: a tail insert at 10,000 rows
    // that changes six nodes and projects and compares every site.
    let edit = |c: TableCounters| {
        let small = TableCounters {
            bytes_copied: 4 * 11,
            ..c
        };
        vec![(10, small, 6), (10_000, c, 6)]
    };
    let insert = TableCounters {
        sites_projected: 6,
        entries_compared: 24,
        bytes_copied: 4 * 10_001,
        ..small
    };
    assert!(refusals("insert-tail", &edit(insert)).is_empty());
    let whole = TableCounters {
        sites_projected: 20_005,
        entries_compared: 60_011,
        ..insert
    };
    let refused = refusals("keyed-insert-tail", &edit(whole));
    assert_eq!(refused.len(), 4, "{refused:?}");
    // A move whose turn composes its parent's splices a second time over.
    let moved = TableCounters {
        rows_rendered: 0,
        orders_recomposed: 3,
        ..insert
    };
    let kept = refusals("move-head-to-tail", &edit(moved));
    assert!(kept.is_empty(), "{kept:?}");
    let again = TableCounters {
        orders_recomposed: 6,
        ..moved
    };
    let refused = refusals("move-head-to-tail", &edit(again));
    assert!(
        !refused.is_empty() && refused.iter().all(|r| r.contains("orders_recomposed")),
        "{refused:?}"
    );
    // The press to the detail rebuilt from the whole projection.
    let press = TableCounters {
        sites_projected: 20_006,
        entries_compared: 100_016,
        ..small
    };
    let refused = refusals("notes-press", &readings(press));
    assert!(
        refused.iter().any(|r| r.contains("sites_projected")),
        "{refused:?}"
    );
    assert!(
        refused.iter().any(|r| r.contains("entries_compared")),
        "{refused:?}"
    );
}

/// The Rows plan with a second region beside its rows, so that the region is no longer the
/// root's only content and every turn renders it whole: the press laws refuse it.
fn whole_region_plan() -> Vec<u8> {
    let src = include_str!("../../cost/src/rows.contract");
    let rows = "      for item in list key=item.id\n        Counter(item=item)\n";
    assert_eq!(src.matches(rows).count(), 1, "the row loop is the anchor");
    let seeded = format!("{rows}      if true\n        text \"seeded\"\n");
    contract::compile(&src.replace(rows, &seeded))
        .unwrap()
        .encode()
}

#[test]
#[ignore = "development counters; the seeded plan renders its region whole"]
fn the_laws_refuse_a_region_rendered_whole() {
    assert!(cfg!(debug_assertions), "counting is development-only");
    let plan = whole_region_plan();
    let decoded = decode(&plan);
    let mut readings = vec![];
    for n in [10, 1_000] {
        let mut seen = vec![];
        let observe = |e: &exact_core_engine::CoreEngine<'_>| seen.push(e.table_work());
        rows_op(core(&decoded).unwrap(), n, Op::Press(0), observe);
        readings.push((n, work(&seen), 0));
    }
    let refused = refusals("press-head", &readings);
    println!("SEED {refused:?}");
    assert!(
        refused.iter().any(|r| r.contains("rows_rendered")),
        "{refused:?}"
    );
    assert!(
        refused.iter().any(|r| r.contains("rows_reconciled")),
        "{refused:?}"
    );
}
