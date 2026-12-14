//! End-to-end virtualized list row replacement pair tests on `CoreEngine` (`LLP 1251.000`).
//! Runs under both default incremental `CoreEngine::delta` (`not(exact_native)`) and
//! `--cfg exact_native` (`CoreEngine::walk_native`).
use exact_core_engine::{CoreEngine, HostInputs, RowPairConfig};
use exact_engine_api::{
    Acknowledgement, Engine, Event, Metrics, StyledPlatform, Verdict, Viewport,
};
use exact_scene::{Observation, Observed, Phase, Snapshot, Table};
use std::collections::BTreeSet;

const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 240.,
    font: 16.,
};

fn host() -> HostInputs {
    struct Grid;
    impl StyledPlatform for Grid {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            let size = r.runs[0].style.font_size;
            Metrics::new((text.len() as f32) * (size / 2.), size, size * 0.75)
        }
    }
    HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(Grid),
        column: exact_core_plan::StyleColumn::Web,
    }
}

fn enable_pairs(engine: &mut CoreEngine) {
    engine.set_row_pairs(Some(RowPairConfig::DEFAULT));
}

fn ack_of(h: exact_scene::Header) -> Acknowledgement {
    Acknowledgement::new(h.session, h.revision, h.generation)
}

fn scroll_node_id(snapshot: &Snapshot) -> u32 {
    snapshot
        .tables()
        .items
        .iter()
        .find(|i| i.node.flags & exact_scene::flag::SCROLLS != 0)
        .expect("virtualized list scroll node")
        .node
        .node
}

fn post_scroll(engine: &mut CoreEngine, snapshot: &Snapshot, list_id: u32, offset: f64) {
    let h = snapshot.header;
    let node_gen = snapshot.item(list_id).unwrap().node.generation;
    let value = offset.to_string().into_bytes();
    let record = Observation {
        session: h.session,
        revision: h.revision,
        generation: h.generation,
        node: list_id,
        node_generation: node_gen,
        interaction: 0,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    assert_eq!(
        engine.post(Event::Observed { record, value }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
}

fn press_button(engine: &mut CoreEngine, snapshot: &Snapshot, label: &str) {
    let h = snapshot.header;
    let id = snapshot
        .tables()
        .items
        .iter()
        .find(|i| {
            i.node.flags & exact_scene::flag::PRESSABLE != 0
                && snapshot.name(i.node.node).as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("missing button {label:?}"))
        .node
        .node;
    let gen = snapshot.item(id).unwrap().node.generation;
    assert_eq!(
        engine.post(Event::Shown {
            revision: h.revision,
            generation: gen,
            input: Box::new(Event::Press { node: id }),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
}

fn assert_valid_replaces(held: &Snapshot, rev: &exact_scene::Revision) {
    let removed: BTreeSet<u32> = rev
        .removals
        .iter()
        .filter(|r| r.table == Table::Node as u32)
        .map(|r| r.key as u32)
        .collect();
    let created: BTreeSet<u32> = rev.nodes.iter().map(|n| n.node).collect();
    let mut seen_from = BTreeSet::new();
    let mut seen_node = BTreeSet::new();
    for pair in &rev.replaces {
        assert!(
            held.item(pair.from).is_some(),
            "pair.from {} must exist in held snapshot",
            pair.from
        );
        assert!(
            removed.contains(&pair.from),
            "pair.from {} must be removed in rev",
            pair.from
        );
        assert!(
            created.contains(&pair.node),
            "pair.node {} must be created in rev",
            pair.node
        );
        assert!(
            seen_from.insert(pair.from),
            "duplicate pair.from {}",
            pair.from
        );
        assert!(
            seen_node.insert(pair.node),
            "duplicate pair.node {}",
            pair.node
        );
        assert_eq!(
            held.role(pair.from),
            Some(exact_scene::Role::Listitem),
            "pair.from {} must be a listitem wrapper, not a spacer",
            pair.from
        );
    }
}

const LIST_SWAP_APP: &str = r#"component App:
  state tab = 0
  state rowsA: number[] = range(100)
  state rowsB: number[] = range(100)
  action swap:
    tab = tab == 0 ? 1 : 0
  view:
    column width=320 height=240:
      button "Swap" press=swap height=32
      list virtualized=true height=96 width=320 estimated-item-height=32:
        for i in (tab == 0 ? rowsA : rowsB) key=`${tab}-${i}`:
          column height=32:
            text `Tab ${tab} Row ${i}` height=16
            text `Sub ${i}` height=16
"#;

#[test]
fn core_engine_scroll_and_full_list_swap_emit_pairs_only_when_opted_in() {
    let plan = contract::compile(LIST_SWAP_APP).unwrap();

    // 1. Default (opt-out): emits zero replaces on both scroll and full-list swap.
    let mut off = CoreEngine::new(&plan, 1, host()).unwrap();
    assert_eq!(off.open("/").unwrap(), "/");
    let mut snap_off = Snapshot::default();
    let whole_off = off.take_revision().unwrap().unwrap();
    assert!(whole_off.replaces.is_empty());
    snap_off.apply(&whole_off).unwrap();
    assert_eq!(off.acknowledge(ack_of(whole_off.header)), Verdict::Accepted);

    let list_id = scroll_node_id(&snap_off);
    post_scroll(&mut off, &snap_off, list_id, 640.0);
    let scroll_off = off.take_revision().unwrap().unwrap();
    assert_eq!(scroll_off.header.whole, 0);
    assert!(
        scroll_off.replaces.is_empty(),
        "opt-out engine must emit 0 pairs"
    );
    snap_off.apply(&scroll_off).unwrap();
    assert_eq!(
        off.acknowledge(ack_of(scroll_off.header)),
        Verdict::Accepted
    );

    // 2. Opt-in: scroll advance AND full-list swap emit valid 1:1 row pairs, while
    //    stripping `replaces` matches the opt-out revision byte-for-byte.
    let mut on = CoreEngine::new(&plan, 1, host()).unwrap();
    on.set_row_pairs(Some(RowPairConfig {
        collect: |held, positions, numbers, parents, revision| {
            let rows = positions.expect("match against the held projection's row index");
            let removed = revision
                .removals
                .iter()
                .filter(|r| r.table == Table::Node as u32)
                .map(|r| r.key as u32);
            for id in parents.iter().copied().chain(removed) {
                let index = rows.index(numbers.id(id).unwrap()).unwrap();
                assert_eq!(held.items[index].node.node, id);
            }
            let collect = RowPairConfig::DEFAULT.collect;
            let pairs = collect(held, positions, numbers, parents, revision);
            assert_eq!(pairs, collect(held, None, numbers, parents, revision));
            pairs
        },
    }));
    assert_eq!(on.open("/").unwrap(), "/");
    let mut snap_on = Snapshot::default();
    let whole_on = on.take_revision().unwrap().unwrap();
    assert!(
        whole_on.replaces.is_empty(),
        "whole revision must carry 0 pairs"
    );
    snap_on.apply(&whole_on).unwrap();
    assert_eq!(on.acknowledge(ack_of(whole_on.header)), Verdict::Accepted);

    let list_id_on = scroll_node_id(&snap_on);
    post_scroll(&mut on, &snap_on, list_id_on, 640.0);
    let scroll_on = on.take_revision().unwrap().unwrap();
    assert_eq!(scroll_on.header.whole, 0);
    assert!(
        !scroll_on.replaces.is_empty(),
        "opt-in scroll must emit row pairs"
    );
    assert_valid_replaces(&snap_on, &scroll_on);

    // Revision minus `replaces` and session-unique `generation` must equal the opt-out
    // revision byte-for-byte.
    let mut stripped = scroll_on.clone();
    stripped.replaces.clear();
    stripped.header.generation = scroll_off.header.generation;
    assert_eq!(
        serde_json::to_vec(&stripped).unwrap(),
        serde_json::to_vec(&scroll_off).unwrap(),
        "pairing must not alter any non-replaces revision byte"
    );

    snap_on.apply(&scroll_on).unwrap();
    assert_eq!(on.acknowledge(ack_of(scroll_on.header)), Verdict::Accepted);

    // Full-list tab swap replaces every mounted row.
    press_button(&mut on, &snap_on, "Swap");
    let swap_rev = on.take_revision().unwrap().unwrap();
    assert_eq!(swap_rev.header.whole, 0);
    assert!(
        swap_rev.replaces.len() >= 5,
        "full-list swap should pair every mounted row, got {}",
        swap_rev.replaces.len()
    );
    assert_valid_replaces(&snap_on, &swap_rev);
    snap_on.apply(&swap_rev).unwrap();
    assert_eq!(on.acknowledge(ack_of(swap_rev.header)), Verdict::Accepted);
}

const FIELD_LIST_APP: &str = r#"component App:
  state rows: number[] = range(100)
  view:
    column width=320 height=240:
      list virtualized=true height=96 width=320 estimated-item-height=32:
        for row in rows key=row:
          row height=32 width=320:
            input aria-label=`Field ${row + 1}` placeholder="Search..." width=140 height=30
            text `Row ${row + 1}` height=16
"#;

#[test]
fn core_engine_never_pairs_rows_containing_input_fields() {
    let plan = contract::compile(FIELD_LIST_APP).unwrap();
    let mut engine = CoreEngine::new(&plan, 2, host()).unwrap();
    enable_pairs(&mut engine);
    assert_eq!(engine.open("/").unwrap(), "/");
    let mut snap = Snapshot::default();
    let whole = engine.take_revision().unwrap().unwrap();
    snap.apply(&whole).unwrap();
    assert_eq!(engine.acknowledge(ack_of(whole.header)), Verdict::Accepted);

    let list_id = scroll_node_id(&snap);
    post_scroll(&mut engine, &snap, list_id, 640.0);
    let delta = engine.take_revision().unwrap().unwrap();
    assert_eq!(delta.header.whole, 0);
    assert!(!delta.removals.is_empty(), "scroll must swap rows");
    assert!(
        delta.replaces.is_empty(),
        "rows containing Kind::Field must never be paired, got {:?}",
        delta.replaces
    );
}

const SHOP_CONDITIONAL_APP: &str = r#"component App:
  state tab = 0
  state rowsA: number[] = range(100)
  state rowsB: number[] = range(100)
  action swap:
    tab = tab == 0 ? 1 : 0
  view:
    column width=320 height=240:
      button "Swap" press=swap height=32
      list virtualized=true height=96 width=320 estimated-item-height=32:
        for i in (tab == 0 ? rowsA : rowsB) key=`${tab}-${i}`:
          row height=32:
            button height=32 width=160:
              text `L ${i}` height=16
              row height=16:
                text "$10" height=16
                if (tab == 0 ? i % 2 == 0 : i % 2 == 1):
                  text "$15" height=16
            button height=32 width=160:
              text `R ${i}` height=16
              row height=16:
                text "$20" height=16
                if (tab == 0 ? i % 2 == 1 : i % 2 == 0):
                  text "$25" height=16
"#;

#[test]
fn core_engine_pass2_pairs_symmetric_conditional_sale_rows() {
    let plan = contract::compile(SHOP_CONDITIONAL_APP).unwrap();
    let mut engine = CoreEngine::new(&plan, 3, host()).unwrap();
    enable_pairs(&mut engine);
    assert_eq!(engine.open("/").unwrap(), "/");
    let mut snap = Snapshot::default();
    let whole = engine.take_revision().unwrap().unwrap();
    snap.apply(&whole).unwrap();
    assert_eq!(engine.acknowledge(ack_of(whole.header)), Verdict::Accepted);

    // Swap tabs so every mounted row switches `(sale, regular)` <-> `(regular, sale)`,
    // exercising Pass 2 on real `CoreEngine` revisions.
    press_button(&mut engine, &snap, "Swap");
    let delta = engine.take_revision().unwrap().unwrap();
    assert_eq!(delta.header.whole, 0);
    assert!(
        delta.replaces.len() >= 5,
        "alternating conditional-sale rows must pair via Pass 1 or Pass 2 (got {}, removals={}, nodes={})",
        delta.replaces.len(),
        delta.removals.len(),
        delta.nodes.len()
    );
    assert_valid_replaces(&snap, &delta);
    snap.apply(&delta).unwrap();
    assert_eq!(engine.acknowledge(ack_of(delta.header)), Verdict::Accepted);

    // Also verify scrolling deep into the list pairs every swapped row.
    let list_id = scroll_node_id(&snap);
    post_scroll(&mut engine, &snap, list_id, 640.0);
    let scrolled = engine.take_revision().unwrap().unwrap();
    assert_eq!(scrolled.header.whole, 0);
    assert!(
        scrolled.replaces.len() >= 5,
        "scrolling conditional-sale rows must pair every swapped row, got {}",
        scrolled.replaces.len()
    );
    assert_valid_replaces(&snap, &scrolled);
}

#[test]
#[ignore = "hostless micro-benchmark measuring row-pair overhead vs opt-out"]
fn bench_row_pairs_overhead_scroll_and_swap() {
    use std::time::Instant;
    let plan = contract::compile(LIST_SWAP_APP).unwrap();
    let measure = |paired: bool| -> (f64, f64, usize, usize) {
        let mut engine = CoreEngine::new(&plan, 99, host()).unwrap();
        if paired {
            enable_pairs(&mut engine);
        }
        engine.open("/").unwrap();
        let mut snap = Snapshot::default();
        let whole = engine.take_revision().unwrap().unwrap();
        snap.apply(&whole).unwrap();
        assert_eq!(engine.acknowledge(ack_of(whole.header)), Verdict::Accepted);
        let list_id = scroll_node_id(&snap);

        // 1. 60 single-row scroll steps (32px each, alternating forward and backward).
        let mut scroll_pairs = 0usize;
        let t0 = Instant::now();
        for step in 1..=60 {
            let offset = (step as f64) * 32.0;
            post_scroll(&mut engine, &snap, list_id, offset);
            if let Some(rev) = engine.take_revision().unwrap() {
                scroll_pairs += rev.replaces.len();
                snap.apply(&rev).unwrap();
                assert_eq!(engine.acknowledge(ack_of(rev.header)), Verdict::Accepted);
            }
        }
        let scroll_us = t0.elapsed().as_secs_f64() * 1e6 / 60.0;

        // 2. 40 full-window tab swaps.
        let mut swap_pairs = 0usize;
        let t1 = Instant::now();
        for _ in 0..40 {
            press_button(&mut engine, &snap, "Swap");
            let rev = engine.take_revision().unwrap().unwrap();
            swap_pairs += rev.replaces.len();
            snap.apply(&rev).unwrap();
            assert_eq!(engine.acknowledge(ack_of(rev.header)), Verdict::Accepted);
        }
        let swap_us = t1.elapsed().as_secs_f64() * 1e6 / 40.0;
        (scroll_us, swap_us, scroll_pairs, swap_pairs)
    };

    // Warmup both paths, then run alternating A/B/A/B rounds for unbiased timing.
    let _ = measure(false);
    let _ = measure(true);
    let mut off_scrolls = Vec::new();
    let mut on_scrolls = Vec::new();
    let mut off_swaps = Vec::new();
    let mut on_swaps = Vec::new();
    let (mut on_sp, mut on_swp) = (0, 0);
    for _ in 0..5 {
        let (os, osw, osp, oswp) = measure(false);
        assert_eq!((osp, oswp), (0, 0));
        let (ns, nsw, nsp, nswp) = measure(true);
        off_scrolls.push(os);
        off_swaps.push(osw);
        on_scrolls.push(ns);
        on_swaps.push(nsw);
        on_sp = nsp;
        on_swp = nswp;
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let (off_s, on_s) = (median(off_scrolls), median(on_scrolls));
    let (off_w, on_w) = (median(off_swaps), median(on_swaps));
    eprintln!(
        "Hostless release bench (5x AB median; 60 scroll steps, 40 full swaps):\n  opt-out: scroll={off_s:.1}us/step (pairs=0), swap={off_w:.1}us/swap (pairs=0)\n  opt-in:  scroll={on_s:.1}us/step (pairs={on_sp}, delta={:+.1}us), swap={on_w:.1}us/swap (pairs={on_swp}, delta={:+.1}us)",
        on_s - off_s,
        on_w - off_w
    );
    assert!(on_sp > 0 && on_swp > 0);
}
