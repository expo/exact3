//! The oracles against seeded defects, the structural revisions the generator found
//! wrong, and the work of the cases it found, by size.
use super::*;

/// The work of one counted span.
pub(super) fn minus(a: TableCounters, b: TableCounters) -> TableCounters {
    TableCounters {
        rows_rendered: a.rows_rendered - b.rows_rendered,
        rows_reconciled: a.rows_reconciled - b.rows_reconciled,
        bindings_run: a.bindings_run - b.bindings_run,
        keys_compared: a.keys_compared - b.keys_compared,
        rows_visited: a.rows_visited - b.rows_visited,
        window_item_comparisons: a.window_item_comparisons - b.window_item_comparisons,
        ports_visited: a.ports_visited - b.ports_visited,
        port_schedule_entries: a.port_schedule_entries - b.port_schedule_entries,
        port_subscriber_entries: a.port_subscriber_entries - b.port_subscriber_entries,
        port_subscriber_cells: a.port_subscriber_cells - b.port_subscriber_cells,
        port_registry_entries: a.port_registry_entries - b.port_registry_entries,
        sites_projected: a.sites_projected - b.sites_projected,
        pending_projected: a.pending_projected - b.pending_projected,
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

/// The plans the seeded defects run on: flat, routed, sized to content and refusing.
const MATRIX: [Variant; 4] = [Variant::Rows, Variant::Keyed, Variant::Wide, Variant::Trap];

/// The oracle each defect seeded in the revision builder and the publisher's kept
/// projection is claimed for, run alone, must refuse it.
#[test]
fn each_oracle_refuses_its_seeded_defect() {
    let claimed: [(&str, &[&str]); 12] = [
        ("unshifted", &["state"]),
        ("rebuild-siblings", &["cost"]),
        // Records out of the comparison's order apply to the same scene: only the bytes
        // differ.
        ("unordered", &["revision"]),
        ("full-projection", &["cost"]),
        ("drop-row", &["state"]),
        ("refusal-drops-projection", &["refusal"]),
        // A removed row's entry left in the published-row index.
        ("stale-index", &["state"]),
        ("refusal-forgets-root", &["refusal"]),
        ("spent-drops-projection", &["refusal"]),
        ("misnumbered", &["revision"]),
        // The fresh session publishes its first rows by a whole projection, so it does not
        // share a defect of the builder that both sessions would otherwise run.
        ("drop-fresh-side", &["state"]),
        // An idle or blocked take that projects anyway.
        ("blocked-walk", &["cost"]),
    ];
    let mut missed = vec![];
    for (defect, oracles) in claimed {
        // The cost oracle reads counters only development builds keep.
        let oracles: Vec<&str> = (oracles.iter().copied())
            .filter(|&o| o != "cost" || cfg!(debug_assertions))
            .collect();
        let mut caught = vec![];
        for oracle in oracles.iter().copied() {
            let config = Config {
                oracles: [oracle].into_iter().collect(),
                defect: Some(defect),
            };
            let (report, ..) = campaign(&MATRIX, 3, 200, 7, &config, false);
            if !report.is_empty() {
                caught.push(oracle);
            }
        }
        println!("SEED {defect} caught by {caught:?}");
        for o in &oracles {
            if !caught.contains(o) {
                missed.push(format!("{defect} is not refused by {o}"));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// On the routed plan, a navigation that keeps the URL and entries projected before it is
/// refused by the state oracle: the fresh session brought to the committed router projects
/// them anew.
#[test]
fn a_stale_route_projection_is_refused() {
    let config = Config {
        oracles: ["state"].into_iter().collect(),
        defect: Some("stale-route"),
    };
    let (report, ..) = campaign(&[Variant::Routed], 3, 200, 7, &config, false);
    assert!(!report.is_empty(), "the stale route projection passes");
    let clean = Config {
        oracles: ["state"].into_iter().collect(),
        defect: None,
    };
    let (report, ..) = campaign(&[Variant::Routed], 3, 200, 7, &clean, false);
    assert!(report.is_empty(), "{report:?}");
}

/// On the routed plan, a Back that answers Accepted and leaves the router is refused: the
/// stack a fresh session is brought to is computed from the inputs, not read from the
/// session under test.
#[test]
fn an_inert_back_is_refused() {
    let config = Config {
        oracles: ["state"].into_iter().collect(),
        defect: Some("inert-back"),
    };
    let (report, ..) = campaign(&[Variant::Routed], 3, 200, 7, &config, false);
    assert!(!report.is_empty(), "the inert Back passes");
}

/// A first list reply, settled: the fresh session publishes the rows by a whole projection,
/// so a builder that leaves the created rows' side rows out of both sessions' revisions is
/// refused by the state oracle alone.
#[test]
fn the_first_rows_are_held_to_a_whole_projection() {
    let plan = contract::compile(&source(Variant::Rows)).unwrap();
    let config = Config {
        oracles: ["state"].into_iter().collect(),
        defect: Some("drop-fresh-side"),
    };
    let rows = vec![(1, "a".to_string()), (2, "b".to_string())];
    let steps = [Step::List(0, rows, "first"), Step::Settle];
    let found = replay(Variant::Rows, &plan, &steps, &config);
    assert!(!found.is_empty(), "the dropped side rows pass");
}

/// The oracle each defect is claimed for refuses it on Notes: a spent capability's reply goes
/// through the refusal check, and the cost probe numbers no node, so a builder that numbers
/// created rows out of the walk's order is seen.
#[test]
fn each_notes_oracle_refuses_its_seeded_defect() {
    let claimed = [
        ("spent-drops-projection", "refusal"),
        ("misnumbered", "revision"),
        ("stale-index", "state"),
    ];
    let mut missed = vec![];
    for (defect, oracle) in claimed {
        let config = Config {
            oracles: [oracle].into_iter().collect(),
            defect: Some(defect),
        };
        let (report, ..) = notes::campaign(3, 200, 7, &config, false);
        println!(
            "SEED notes {defect} caught by {oracle}: {}",
            !report.is_empty()
        );
        if report.is_empty() {
            missed.push(format!("{defect} is not refused by {oracle} on Notes"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// One short generated sequence on every plan with every oracle: the blocking pass.
/// `EXACT_FUZZ_DEFECT` seeds it as it seeds a campaign.
#[test]
fn a_short_generated_pass_on_every_plan() {
    let steps = env("EXACT_FUZZ_STEPS", 16) as usize;
    let base = env("EXACT_FUZZ_SEED", 5);
    let config = Config::default();
    actions::campaign(base, 1, steps);
    let (mut report, _, _) = campaign(&VARIANTS, 1, steps, base, &config, false);
    let (notes, ..) = notes::campaign(1, steps, base, &config, false);
    report.extend(notes);
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// The count changes a child text while the child's key and position stand.
#[test]
fn pressing_one_counter_compares_its_child_once() {
    let config = Config {
        oracles: ORACLES.into_iter().collect(),
        defect: None,
    };
    for variant in [Variant::Rows, Variant::Keyed] {
        let plan = contract::compile(&source(variant)).unwrap();
        let mut live = Live::new(&plan, variant, &config);
        let rows = vec![(11, "First".into()), (12, "Second".into())];
        for step in [
            Step::List(0, rows, "first"),
            Step::Settle,
            Step::Press(11),
            Step::Settle,
        ] {
            assert!(live.run(&step), "{variant:?} {step:?} {:?}", live.failures);
        }
        assert_eq!(live.model.counts.get(&11), Some(&1));
    }
}

/// A nested plan's group kept between two inserted groups while a row joins it, and a
/// one-row group moved past a large one: each revision's work at each size.
#[test]
#[ignore = "a probe"]
fn probe_nested_sizes() {
    let plan = contract::compile(&source(Variant::Nested)).unwrap();
    for k in [10i64, 100, 1000] {
        for case in ["kept-between", "move-past", "move-and-append"] {
            let mut live = Live::new(&plan, Variant::Nested, &Config::default());
            // Group 0 holds k rows; group 1 one row.
            let big: Vec<Row> = (1..=k).map(|i| (4 * i, format!("r {i}"))).collect();
            let first = match case {
                "kept-between" => big.clone(),
                _ => [vec![(1, "a".to_string())], big.clone()].concat(),
            };
            live.run(&Step::List(0, first, "probe"));
            live.run(&Step::Settle);
            let next = match case {
                // Group 3 before, group 1 after, and a row at the end of group 0.
                "kept-between" => [
                    vec![(3, "c".to_string())],
                    big.clone(),
                    vec![(4 * (k + 1), "new".to_string()), (1, "a".to_string())],
                ]
                .concat(),
                "move-past" => [big.clone(), vec![(1, "a".to_string())]].concat(),
                // Group 0 moves before group 1 and a row joins its end.
                _ => [
                    big.clone(),
                    vec![(4 * (k + 1), "new".to_string()), (1, "a".to_string())],
                ]
                .concat(),
            };
            live.run(&Step::Refresh);
            live.run(&Step::Patched(0));
            live.run(&Step::List(0, next, "probe"));
            let before = live.table();
            live.run(&Step::Take);
            let w = minus(live.table(), before);
            let c = live.held.as_ref().map_or(0, changed);
            println!(
                "PROBE nested {case} k {k}: changed {c} sites {} entries {} whole {} shifted {}",
                w.sites_projected, w.entries_compared, w.whole_projections, w.positions_shifted
            );
            live.run(&Step::Settle);
            for f in live.failures.iter().filter(|f| f.oracle != "cost") {
                let d: String = f.detail.chars().take(240).collect();
                println!("PROBE   {} {d}", f.oracle);
            }
        }
    }
}

/// The two structural revisions the generator found built out of preorder by a builder
/// that held a kept child inside its parent's splice: a group kept between two inserted
/// groups while a row joins its end, and a group moved before another while a row joins
/// its end. Each revision equals the whole projection's comparison and the kept projection
/// a rebuild's, and is built from the change, with no whole projection.
fn nested_runs(defect: Option<&'static str>) -> Vec<String> {
    let plan = contract::compile(&source(Variant::Nested)).unwrap();
    let k = 10;
    let big: Vec<Row> = (1..=k).map(|i| (4 * i, format!("r {i}"))).collect();
    let joined = (4 * (k + 1), "new".to_string());
    let cases = [
        (
            big.clone(),
            [
                vec![(3, "c".into())],
                big.clone(),
                vec![joined.clone(), (1, "a".into())],
            ]
            .concat(),
        ),
        (
            [vec![(1, "a".into())], big.clone()].concat(),
            [big.clone(), vec![joined.clone(), (1, "a".into())]].concat(),
        ),
    ];
    let config = Config {
        defect,
        ..Config::default()
    };
    let mut found = vec![];
    for (first, next) in cases {
        let mut live = Live::new(&plan, Variant::Nested, &config);
        for step in [
            Step::List(0, first, "first"),
            Step::Settle,
            Step::Refresh,
            Step::Patched(0),
            Step::List(0, next, "next"),
        ] {
            live.run(&step);
        }
        let before = live.table();
        live.run(&Step::Take);
        let whole = minus(live.table(), before).whole_projections;
        live.run(&Step::Settle);
        found.extend(live.failures.iter().map(|f| format!("{f:?}")));
        if whole > 0 {
            found.push(format!("the take after the reply walks: whole {whole}"));
        }
    }
    found
}

#[test]
fn nested_runs_inside_a_kept_or_moved_group_keep_the_preorder() {
    let found = nested_runs(None);
    assert!(found.is_empty(), "{found:#?}");
    // A builder that splices each parent's children as one run walks both: counted in
    // development builds only.
    let seeded = nested_runs(Some("one-splice"));
    let walks = seeded.iter().any(|f| f.contains("walks"));
    assert!(walks || !cfg!(debug_assertions), "{seeded:#?}");
}

/// A reply that puts a new row before each of n published rows splits their parent into n
/// runs: the installation moves each item once, so the places it reads or moves stay within
/// twice the items published. Counted in development builds only.
#[cfg(debug_assertions)]
#[test]
fn a_parent_split_into_many_runs_installs_in_one_pass() {
    let plan = contract::compile(&source(Variant::Rows)).unwrap();
    let mut over = vec![];
    for n in [10i64, 1000] {
        let mut live = Live::new(&plan, Variant::Rows, &Config::default());
        let rows: Vec<Row> = (1..=n).map(|i| (2 * i, format!("r {i}"))).collect();
        live.run(&Step::List(0, rows.clone(), "first"));
        live.run(&Step::Settle);
        let between = (rows.iter())
            .flat_map(|r| [(2 * r.0 - 1, "x".to_string()), r.clone()])
            .collect();
        for step in [Step::Refresh, Step::Patched(0), Step::List(0, between, "x")] {
            live.run(&step);
        }
        let before = live.table();
        live.run(&Step::Take);
        let w = minus(live.table(), before);
        let items = live
            .host
            .engine
            .view
            .last
            .as_ref()
            .map_or(0, |l| l.tables.items.len()) as u64;
        println!(
            "SPLIT n {n}: items {items} visited {} whole {}",
            w.positions_visited, w.whole_projections
        );
        live.run(&Step::Settle);
        over.extend(live.failures.iter().map(|f| format!("n {n}: {f:?}")));
        if w.whole_projections > 0 || w.positions_visited > 2 * items {
            over.push(format!("n {n}: {items} items, {w:?}"));
        }
    }
    assert!(over.is_empty(), "{over:#?}");
}

/// The time to take a structural revision that moves the head row to the tail of 10,000.
#[test]
#[ignore = "a probe"]
fn probe_move_head_to_tail_time() {
    let plan = contract::compile(&source(Variant::Rows)).unwrap();
    let n = 10_000i64;
    let mut best = u128::MAX;
    for _ in 0..5 {
        let mut live = Live::new(
            &plan,
            Variant::Rows,
            &Config {
                oracles: BTreeSet::new(),
                defect: None,
            },
        );
        let rows: Vec<Row> = (1..=n).map(|i| (i, format!("r {i}"))).collect();
        live.run(&Step::List(0, rows.clone(), "probe"));
        live.run(&Step::Settle);
        let mut moved = rows[1..].to_vec();
        moved.push(rows[0].clone());
        live.run(&Step::Refresh);
        live.run(&Step::Patched(0));
        live.run(&Step::List(0, moved, "probe"));
        let t = std::time::Instant::now();
        live.run(&Step::Take);
        best = best.min(t.elapsed().as_micros());
    }
    println!("PROBE move-head-to-tail at {n}: take {best} us");
}

use exact_schema::StyleId;

struct Frozen<const FIELD: u16>;
impl<const FIELD: u16> Frozen<FIELD> {
    const STYLES: exact_core_plan::StyleUnit = exact_core_plan::StyleUnit {
        borders: Some(exact_core_plan::read_border),
        grid: None,
        typography: None,
        insets: None,
        parse: Self::parse,
        ..*exact_core_link::DYNAMIC.styles.unwrap()
    };

    fn parse(
        p: &Plan,
        b: &exact_plan::BindingsRow,
        v: &exact_plan::Value,
    ) -> Option<exact_core_plan::Declaration> {
        use exact_plan::Value;
        let fixed;
        let v = if b.id == FIELD && exact_core_plan::literal_value(p, b).is_none() {
            fixed = match StyleId::from_bit(FIELD.into())? {
                StyleId::Width => Value::Number(64.),
                StyleId::BackgroundColor => Value::str("transparent"),
                StyleId::BoxShadow => Value::str("none"),
                StyleId::TintColor => Value::str("currentcolor"),
                StyleId::TextColor => Value::str("light-dark(#335577, #aabbcc)"),
                _ => unreachable!(),
            };
            &fixed
        } else {
            v
        };
        exact_core_link::parse_style(p, b, v)
    }
}

#[test]
fn the_fresh_box_refuses_each_frozen_style_rule_on_its_own_edit() {
    let p = contract::compile(&source(Variant::Styled)).unwrap();
    let config = Config {
        oracles: ["state"].into_iter().collect(),
        defect: None,
    };
    for (edge, styles) in [
        ("width", &Frozen::<{ StyleId::Width as u16 }>::STYLES),
        (
            "background",
            &Frozen::<{ StyleId::BackgroundColor as u16 }>::STYLES,
        ),
        (
            "shadow layers",
            &Frozen::<{ StyleId::BoxShadow as u16 }>::STYLES,
        ),
        ("tint", &Frozen::<{ StyleId::TintColor as u16 }>::STYLES),
        (
            "scoped ink",
            &Frozen::<{ StyleId::TextColor as u16 }>::STYLES,
        ),
    ] {
        for seeded in [false, true] {
            let links = if seeded {
                styles
            } else {
                exact_core_link::DYNAMIC.styles.unwrap()
            };
            let mut live = Live::with_styles(&p, Variant::Styled, &config, links);
            live.run(&Step::List(0, vec![(1, "one".into())], "row"));
            live.run(&Step::Settle);
            assert!(live.failures.is_empty(), "{edge}: {:?}", live.failures);
            live.run(&if edge == "scoped ink" {
                Step::Press(1)
            } else {
                Step::Relabel
            });
            live.run(&Step::Settle);
            assert_eq!(
                live.failures
                    .iter()
                    .any(|f| f.oracle == "state"
                        && f.detail == format!("cold build differs at {edge}")),
                seeded,
                "{edge}: {:?}",
                live.failures
            );
            if !seeded {
                assert!(live.failures.is_empty(), "{:?}", live.failures);
            }
        }
    }
}

#[test]
fn a_closed_theme_choice_uses_its_own_document_in_each_fresh_session() {
    let dir = tempfile::tempdir().unwrap();
    let src = source(Variant::Styled)
        .replace("\"#ace\" : \"transparent\"", "\"paper\" : \"transparent\"");
    let entry = dir.path().join("app.contract");
    std::fs::write(&entry, src).unwrap();
    for hex in ["#aaccee", "#aacc33"] {
        std::fs::write(
            dir.path().join("app.forma"),
            format!("forma palette\n\ntheme\n  paper = {hex}  scheme=fixed\n"),
        )
        .unwrap();
        let plan = contract::compile_path(&entry).unwrap();
        let found = replay(
            Variant::Styled,
            &plan,
            &[Step::Settle, Step::Relabel, Step::Settle],
            &Config::default(),
        );
        assert!(found.is_empty(), "{hex}: {found:?}");
    }
}

pub(super) fn style_difference(live: &CoreEngine, cold: &CoreEngine) -> Option<&'static str> {
    let read = |engine: &CoreEngine| {
        let s = engine.session.as_ref().unwrap();
        let id = s.target("box").unwrap();
        let reader = s.reader();
        let rows: Vec<_> = (0..reader.len())
            .filter_map(|i| reader.node_at(i))
            .collect();
        let row = rows.iter().find(|r| r.id == id).unwrap();
        let decl = exact_core_plan::mount_order(&engine.plan, exact_core_link::DYNAMIC.regions)
            [id.slot as usize];
        let p = s.style_reader().paint(decl.0, row, [40., 20.]).unwrap();
        let mut ink: Vec<_> = rows
            .iter()
            .filter(|r| r.text != "")
            .filter_map(|r| {
                r.layout.as_ref().map(|l| {
                    (
                        r.text.try_string().unwrap(),
                        l.color,
                        l.dark,
                        l.text.role_ink(),
                    )
                })
            })
            .collect();
        ink.sort_unstable();
        (
            s.core().computed_style(id).unwrap().width,
            p.background,
            p.shadows.to_vec(),
            p.tint,
            ink,
        )
    };
    let a = read(live);
    let b = read(cold);
    [
        (a.0 != b.0, "width"),
        (a.1 != b.1, "background"),
        (a.2 != b.2, "shadow layers"),
        (a.3 != b.3, "tint"),
        (
            a.4.iter().map(|r| &r.0).eq(b.4.iter().map(|r| &r.0)) && a.4 != b.4,
            "scoped ink",
        ),
    ]
    .into_iter()
    .find_map(|(diff, edge)| diff.then_some(edge))
}
