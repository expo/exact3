#[path = "support/dom_focus.rs"]
#[allow(dead_code)]
mod dom_focus;
use dom_focus::{
    DomFocusExt, FocusHistory, FocusOrder, FocusQuery, NodeFocusExt, RoleStep, RoleStop,
};
use exact_engine_api::host_seams::web_runtime::{
    DomOp as Op, WebDom as Kernel, WebEvent, WebRunner as Runner,
};
use exact_scene::dom::{FocusMembers, FocusPolicy, SceneDom};
use exact_scene::{Acknowledgement, Facts, Producer};
use exact_scene_focus::{
    find, Applied, Arrow, Direction, Key, Publication, Publisher, Query, Snapshot, Target,
};
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::{PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId, RoleAxis, RoleKeys, ROLE_KEYS};
use exact_style_api::css::{StyleProps, StyleValue};
use exact_style_api::{Direction as CssDirection, Display, StyleId, StyleMask, Visibility};
use std::time::Instant;

#[path = "publication/fixture.rs"]
mod fixture;
use fixture::{boot, id};

fn prop(id: u32, prop: PropId, value: impl Into<PropValue>) -> Op {
    Op::SetProp { id, prop, value: value.into() }
}

fn key(kernel: &Kernel, id: u32) -> Key {
    u64::from(id) | (u64::from(kernel.node(id).unwrap().key.generation) << 32)
}

fn ack(p: &Publication) -> Acknowledgement {
    let h = p.scene.header;
    Acknowledgement::new(h.session, h.revision, h.generation)
}

fn page(controls: usize, tabs: usize, selected: usize, vertical: bool, rank: i64) -> Runner<()> {
    let mut source = format!(
        "component App\n  view\n    column testId=\"outlet\"\n      column testId=\"page\"\n        button \"Rank\" testId=\"rank\" tabindex={rank}\n        row role=\"toolbar\" testId=\"tools\"\n          button \"Before\" testId=\"before\"\n          row role=\"tablist\" testId=\"tabs\" aria-orientation=\"{}\"\n",
        if vertical { "vertical" } else { "horizontal" },
    );
    for i in 0..tabs {
        source += &format!(
            "            button \"Tab {i}\" role=\"tab\" testId=\"tab{i}\" aria-selected={}\n",
            i == selected,
        );
    }
    source +=
        "          button \"After\" testId=\"after\"\n        button \"Last\" testId=\"last\"\n";
    for i in 0..controls {
        source += &format!("        button \"Control {i}\"\n");
    }
    source += "      column testId=\"sheet\"\n        button \"Done\" testId=\"done\"\n";
    boot(&source)
}

fn tab_ids(kernel: &Kernel) -> Vec<u32> {
    kernel.node(id(kernel, "tabs")).unwrap().children()
}

fn first(kernel: &Kernel, facts: &Facts<'_>) -> Publication {
    Publisher::new(7, 1).unwrap().publish(kernel, facts).unwrap().unwrap()
}

type VisitStack = Vec<(u64, String)>;

fn selected_state(kernel: &mut Kernel) -> (VisitStack, VisitStack) {
    let (outlet, page, sheet) = (id(kernel, "outlet"), id(kernel, "page"), id(kernel, "sheet"));
    kernel
        .commit(&[
            prop(outlet, PropId::NavigationBack, "back"),
            prop(page, PropId::NavigationKey, "1"),
            prop(page, PropId::NavigationPresentation, ""),
            prop(sheet, PropId::NavigationKey, "2"),
            prop(sheet, PropId::NavigationPresentation, "modal"),
        ])
        .unwrap();
    let home = vec![(1, "/".to_owned())];
    let mut covered = home.clone();
    covered.push((2, "/sheet".to_owned()));
    (home, covered)
}

fn changes(kernel: &Kernel) -> [Vec<Op>; 6] {
    let rank = id(kernel, "rank");
    let tabs = id(kernel, "tabs");
    let mut members = tab_ids(kernel);
    const INSERTED: u32 = 100_000;
    members.insert(1, INSERTED);
    let mut hidden = StyleProps::default();
    hidden.set_dynamic(StyleId::Display, &StyleValue::Text("none".into())).unwrap();
    [
        vec![prop(rank, PropId::TabIndex, PropValue::Int(7))],
        vec![
            prop(id(kernel, "tab0"), PropId::AccessibilitySelected, false),
            prop(id(kernel, "tab2"), PropId::AccessibilitySelected, true),
        ],
        vec![
            Op::CreateView { id: INSERTED, node_type: NodeType::Pressable },
            prop(INSERTED, PropId::AccessibilityRole, "tab"),
            Op::SetChildren { id: tabs, children: members },
        ],
        vec![Op::DestroyView { id: INSERTED }],
        vec![Op::SetStyle { id: tabs, patch: Box::new(hidden) }],
        vec![prop(rank, PropId::Inert, true)],
    ]
}

fn initial(runner: &mut Runner<()>) -> (Publisher, Applied, VisitStack, VisitStack) {
    let (home, covered) = selected_state(runner.kernel_mut());
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let r = publisher
        .publish(runner.kernel(), &Facts { visits: &home, ..Facts::default() })
        .unwrap()
        .unwrap();
    applied.apply(&r).unwrap();
    publisher.acknowledge(&ack(&r)).unwrap();
    (publisher, applied, home, covered)
}

fn rank_deactivation(applied: &Applied, owner: Key) -> Result<(), &'static str> {
    let scope = applied.scope().unwrap();
    if applied.rank_position(scope, owner).is_some() || scope.ranks != 0 {
        return Err("a rank survived deactivation");
    }
    Ok(())
}

fn member_removal(
    applied: &mut Applied,
    publication: &Publication,
    owner: Key,
) -> Result<(), String> {
    applied.apply(publication)?;
    if applied.node(owner).and_then(|node| node.composite).map(|group| group.len) != Some(5) {
        return Err("member removal left stale order".into());
    }
    Ok(())
}

#[test]
fn updates_are_sparse_and_keep_the_active_kernel_entry() {
    for count in [8, 64, 512] {
        let mut runner = page(count, 5, 0, false, 2);
        let (mut publisher, mut applied, home, covered) = initial(&mut runner);
        for (turn, (ops, max_bytes)) in changes(runner.kernel())
            .into_iter()
            .zip([32, 40, 48, 40, 0, 0])
            .chain([(vec![], 0)])
            .enumerate()
        {
            runner.kernel_mut().commit(&ops).unwrap();
            let kernel = runner.kernel();
            let cover = turn == 6;
            let facts = Facts { visits: if cover { &covered } else { &home }, ..Facts::default() };
            let start = Instant::now();
            let publication = publisher
                .publish(kernel, &facts)
                .unwrap()
                .unwrap_or_else(|| panic!("turn {turn} published nothing"));
            let produce = start.elapsed();
            let started_apply = Instant::now();
            if turn == 3 {
                member_removal(&mut applied, &publication, key(kernel, id(kernel, "tabs")))
                    .unwrap();
            } else {
                applied.apply(&publication).unwrap();
            }
            let apply = started_apply.elapsed();
            publisher.acknowledge(&ack(&publication)).unwrap();
            assert!(
                publication.focus.len() <= max_bytes,
                "{turn}: {} focus bytes, cap {max_bytes}",
                publication.focus.len()
            );

            assert_eq!(
                applied.scope().unwrap().root,
                key(kernel, id(kernel, if cover { "sheet" } else { "page" }))
            );
            if turn == 0 {
                assert_eq!(applied.node(key(kernel, id(kernel, "rank"))).unwrap().tab_index, 7);
            }
            if turn == 5 {
                rank_deactivation(&applied, key(kernel, id(kernel, "rank"))).unwrap();
            }
            eprintln!(
                "{count} controls, update {turn}: {} focus bytes, {} total, produce {produce:?}, apply {apply:?}",
                publication.focus.len(),
                publication.scene.size() + publication.focus.len(),
            );
            #[cfg(debug_assertions)]
            if cover {
                assert_eq!(
                    applied.rank_work(),
                    [1, 1, 0, 1],
                    "scope selection touched retained ranks"
                );
            }
            #[cfg(debug_assertions)]
            if turn == 0 || turn == 5 {
                rank_bound(&applied).unwrap();
            }
        }

        let before = applied.scope().unwrap();
        let kernel = runner.kernel_mut();
        let rank = id(kernel, "rank");
        assert!(kernel
            .commit(&[
                prop(rank, PropId::TabIndex, PropValue::Int(17)),
                Op::SetChildren { id: rank, children: vec![rank] },
            ])
            .is_err());
        let facts = Facts { visits: &covered, ..Facts::default() };
        assert!(publisher.publish(kernel, &facts).unwrap().is_none());
        assert_eq!(applied.scope().unwrap().root, before.root);
        assert_eq!(applied.node(key(kernel, rank)).unwrap().tab_index, 7);
    }
}

#[cfg(debug_assertions)]
fn rank_bound(applied: &Applied) -> Result<(), &'static str> {
    let [reads, probes, changes, edges] = applied.rank_work();
    eprintln!(
        "rank maintenance: {reads} receipts, {probes} interval probes, {changes} index operations, {edges} structural edges"
    );
    // A single edit reaches at most two source intervals. The fixture's
    // labels have three edges, so two labels and a scope path cost at most 9.
    if reads == 0 || reads > 2 || probes > 2 * reads || changes == 0 || changes > 4 || edges > 9 {
        return Err("rank work exceeds one changed rank");
    }
    Ok(())
}

#[test]
fn button_projection_matches_the_base_publication() {
    let mut runner = boot("component App\n  view\n    button \"Press\" testId=\"button\"\n");
    let mut control = Producer::new(7, 1).unwrap();
    let mut available = Publisher::new(7, 1).unwrap();
    for turn in 0..4 {
        if turn != 0 {
            let kernel = runner.kernel_mut();
            let button = id(kernel, "button");
            kernel
                .commit(&[prop(button, PropId::AccessibilityLabel, format!("Press {turn}"))])
                .unwrap();
        }
        let facts = Facts::default();
        let reference = control.publish(runner.kernel(), &facts).unwrap().unwrap();
        let publication = available.publish(runner.kernel(), &facts).unwrap().unwrap();
        assert_eq!(button_bytes(&reference, &publication), Ok(()));
        let shown = ack(&publication);
        control.acknowledge(&shown).unwrap();
        available.acknowledge(&shown).unwrap();
    }
}

fn button_bytes(
    reference: &exact_scene::Revision,
    publication: &Publication,
) -> Result<(), &'static str> {
    let expected = serde_json::to_vec(reference).unwrap();
    let mut actual = serde_json::to_vec(&publication.scene).unwrap();
    actual.extend(&publication.focus);
    if actual != expected || publication.focus_extent != 0 {
        return Err("a fact changed the button-only publication");
    }
    Ok(())
}

#[test]
fn seeded_no_fact_changes_the_whole_button_publication() {
    let ordinary = boot("component App\n  view\n    button \"Press\"\n");
    let ranked = boot("component App\n  view\n    button \"Press\" tabindex=2\n");
    let expected = first(ordinary.kernel(), &Facts::default());
    let mut seed = expected.clone();
    seed.focus = first(ranked.kernel(), &Facts::default()).focus;
    assert_eq!(seed.focus.len(), 32);
    seed.focus_extent = seed.focus.len();
    let mut applied = Applied::default();
    applied.apply(&seed).unwrap();
    assert_eq!(applied.scope().unwrap().ranks, 1);
    let outcome = button_bytes(&expected.scene, &seed);
    eprintln!("extra fact: {outcome:?}");
    assert_eq!(outcome, Err("a fact changed the button-only publication"));
}

#[test]
fn seeded_stale_member_order_and_rank_fail_distinct_assertions() {
    let mut runner = page(8, 5, 0, false, 2);
    let (mut producer, mut applied, home, _) = initial(&mut runner);
    let facts = Facts { visits: &home, ..Facts::default() };
    let operations = changes(runner.kernel());
    for index in [2, 3] {
        runner.kernel_mut().commit(&operations[index]).unwrap();
        let received = producer.publish(runner.kernel(), &facts).unwrap().unwrap();
        let owner = key(runner.kernel(), id(runner.kernel(), "tabs"));
        if index == 3 {
            let mut seed = received.clone();
            seed.focus.clear();
            let result = member_removal(&mut applied, &seed, owner).unwrap_err();
            eprintln!("stale member removal: {result}");
            assert!(result.contains("missing focus extension"));
            assert_eq!(applied.node(owner).unwrap().composite.unwrap().len, 6);
            member_removal(&mut applied, &received, owner).unwrap();
        } else {
            applied.apply(&received).unwrap();
        }
        producer.acknowledge(&ack(&received)).unwrap();
    }

    let rank = key(runner.kernel(), id(runner.kernel(), "rank"));
    let before = first(runner.kernel(), &facts);
    let flags = before.scene.nodes.iter().find(|node| node.key() == rank).unwrap().flags;
    runner.kernel_mut().commit(&operations[5]).unwrap();
    let mut seed = producer.publish(runner.kernel(), &facts).unwrap().unwrap();
    seed.scene.nodes.iter_mut().find(|node| node.key() == rank).unwrap().flags = flags;
    applied.apply(&seed).unwrap();
    let outcome = rank_deactivation(&applied, rank);
    eprintln!("stale rank: {outcome:?}");
    assert_eq!(outcome, Err("a rank survived deactivation"));
}

#[test]
#[cfg(debug_assertions)]
fn seeded_rebuilding_rank_view_exceeds_the_update_bound() {
    for controls in [8, 64, 512] {
        let mut runner = page(controls, 5, 0, false, 2);
        let (mut producer, mut applied, home, _) = initial(&mut runner);
        let facts = Facts { visits: &home, ..Facts::default() };
        let [rank_change, ..] = changes(runner.kernel());
        runner.kernel_mut().commit(&rank_change).unwrap();
        let incremental = producer.publish(runner.kernel(), &facts).unwrap().unwrap();
        let mut rebuilt = first(runner.kernel(), &facts);
        rebuilt.scene.header.revision = incremental.scene.header.revision;
        applied.apply(&rebuilt).unwrap();
        let result = rank_bound(&applied);
        eprintln!("{controls} controls, full rank rebuild: {result:?}");
        assert_eq!(result, Err("rank work exceeds one changed rank"));
    }
}

#[test]
fn an_aborted_action_and_a_refused_apply_keep_the_held_projection() {
    let mut runner = boot(concat!(
        "component App\n",
        "  state rank = 2\n",
        "  state divisor = 1\n",
        "  action abort\n",
        "    rank = rank + 1\n",
        "    divisor = divisor / (divisor - divisor)\n",
        "  view\n",
        "    button \"Rank\" testId=\"rank\" tabindex=rank press=abort\n",
    ));
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let facts = Facts::default();
    let initial = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    applied.apply(&initial).unwrap();
    publisher.acknowledge(&ack(&initial)).unwrap();
    let id = id(runner.kernel(), "rank");
    let owner = key(runner.kernel(), id);
    let epoch = runner.kernel().epoch();
    assert!(runner.dispatch(id, WebEvent::Press).is_err());
    assert_eq!(runner.kernel().epoch(), epoch);
    assert!(publisher.publish(runner.kernel(), &facts).unwrap().is_none());
    assert_eq!(applied.node(owner).unwrap().tab_index, 2);

    runner.kernel_mut().commit(&[prop(id, PropId::TabIndex, PropValue::Int(7))]).unwrap();
    let mut refused = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    refused.scene.header.base = 0;
    assert!(applied.apply(&refused).unwrap_err().contains("does not follow the held"));
    assert_eq!(applied.node(owner).unwrap().tab_index, 2);
    publisher.refuse(&ack(&refused)).unwrap();
    let retry = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    assert_ne!(retry.scene.header.whole, 0);
    applied.apply(&retry).unwrap();
    assert_eq!(applied.node(owner).unwrap().tab_index, 7);
}

#[test]
fn rank_ties_move_with_a_subtree_and_dormant_ranks_reactivate() {
    let mut runner = boot(concat!(
        "component App\n",
        "  view\n",
        "    column testId=\"root\"\n",
        "      column testId=\"left\"\n",
        "        button \"One\" testId=\"one\" tabindex=3\n",
        "      column testId=\"right\"\n",
        "        button \"Two\" testId=\"two\" tabindex=3\n",
        "      button \"Three\" testId=\"three\" tabindex=7\n",
    ));
    let kernel = runner.kernel();
    let root = id(kernel, "root");
    let left = id(kernel, "left");
    let right = id(kernel, "right");
    let three = id(kernel, "three");
    let one = key(kernel, id(kernel, "one"));
    let two = key(kernel, id(kernel, "two"));
    let end = key(kernel, three);
    let facts = Facts::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    for (ops, expected) in [
        (vec![], vec![one, two, end]),
        (
            vec![Op::SetChildren { id: root, children: vec![right, left, three] }],
            vec![two, one, end],
        ),
        (vec![prop(right, PropId::Inert, true)], vec![one, end]),
        (vec![Op::ClearProp { id: right, prop: PropId::Inert }], vec![two, one, end]),
    ] {
        runner.kernel_mut().commit(&ops).unwrap();
        let r = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
        applied.apply(&r).unwrap();
        publisher.acknowledge(&ack(&r)).unwrap();
        let scope = applied.scope().unwrap();
        assert_eq!(scope.ranks as usize, expected.len());
        for (slot, key) in expected.into_iter().enumerate() {
            assert_eq!(applied.ranked(scope, slot as u32), Some(key));
            assert_eq!(applied.rank_position(scope, key), Some(slot as u32));
        }
    }
}

#[test]
fn one_focus_only_flight_coalesces_to_the_latest_accepted_rank() {
    let mut runner =
        boot("component App\n  view\n    button \"Focus\" testId=\"rank\" tabindex=2\n");
    let id = id(runner.kernel(), "rank");
    let key = key(runner.kernel(), id);
    let facts = Facts::default();
    let mut applied = Applied::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let initial = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    applied.apply(&initial).unwrap();
    publisher.acknowledge(&ack(&initial)).unwrap();
    let rank = |n| [prop(id, PropId::TabIndex, PropValue::Int(n))];
    runner.kernel_mut().commit(&rank(3)).unwrap();
    let first = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    assert!(first.scene.nodes.is_empty());
    assert_eq!(first.focus.len(), 32);
    for next in [4, 5] {
        runner.kernel_mut().commit(&rank(next)).unwrap();
        assert!(publisher.publish(runner.kernel(), &facts).unwrap().is_none());
        assert_eq!(applied.node(key).unwrap().tab_index, 2);
    }
    applied.apply(&first).unwrap();
    assert_eq!(applied.node(key).unwrap().tab_index, 3);
    publisher.acknowledge(&ack(&first)).unwrap();
    let next = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    assert_eq!(next.focus.len(), 32);
    applied.apply(&next).unwrap();
    assert_eq!(applied.node(key).unwrap().tab_index, 5);
}

#[test]
fn a_tab_selected_while_its_toolbar_is_hidden_is_the_entry_after_showing() {
    let mut runner = page(8, 5, 0, false, 2);
    let (mut publisher, mut applied, home, _) = initial(&mut runner);
    let facts = Facts { visits: &home, ..Facts::default() };
    let kernel = runner.kernel();
    let toolbar = id(kernel, "tools");
    let tab0 = id(kernel, "tab0");
    let tab2 = id(kernel, "tab2");
    let mut hidden = StyleProps::default();
    hidden.set_dynamic(StyleId::Display, &StyleValue::Text("none".into())).unwrap();
    for ops in [
        vec![Op::SetStyle { id: toolbar, patch: Box::new(hidden) }],
        vec![
            prop(tab0, PropId::AccessibilitySelected, false),
            prop(tab2, PropId::AccessibilitySelected, true),
        ],
        vec![Op::ClearStyle { id: toolbar, mask: StyleMask::of(StyleId::Display), written: false }],
    ] {
        runner.kernel_mut().commit(&ops).unwrap();
        let r = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
        applied.apply(&r).unwrap();
        publisher.acknowledge(&ack(&r)).unwrap();
    }
    let kernel = runner.kernel();
    let rank = key(kernel, id(kernel, "rank"));
    let before = key(kernel, id(kernel, "before"));
    let stop = kernel.role_tab_order(tab0, None).unwrap();
    let selected = key(kernel, stop.order[0]);
    let next = |snapshot: &Applied| {
        find(snapshot, Query::Next(rank), |target| target != Target::Mounted(before))
    };
    let mut cold = Applied::default();
    cold.apply(&first(kernel, &facts)).unwrap();
    assert_eq!(next(&cold), Ok(Some(Target::Mounted(selected))));
    assert_eq!(next(&applied), next(&cold));
}

#[path = "publication/regressions.rs"]
mod regressions;

#[path = "publication/generated.rs"]
mod generated;

#[path = "publication/shipped.rs"]
mod shipped;
#[path = "publication/widened.rs"]
mod widened;

#[path = "publication/random.rs"]
mod random;

#[path = "publication/changed_members.rs"]
mod changed_members;

#[path = "publication/awaited.rs"]
mod awaited;

#[cfg(debug_assertions)]
#[test]
fn scope_without_authored_inert_reads_no_scene_ancestry() {
    for rows in [8, 512] {
        let mut runner = page(rows, 5, 0, false, 2);
        let (_, visits) = selected_state(runner.kernel_mut());
        let facts = Facts { visits: &visits, ..Facts::default() };
        let mut applied = Applied::default();
        let publication = first(runner.kernel(), &facts);
        applied.apply(&publication).unwrap();
        let start = Instant::now();
        let sheet = key(runner.kernel(), id(runner.kernel(), "sheet"));
        assert_eq!(applied.scope().unwrap().root, sheet);
        let reads = applied.scope_gate_reads();
        assert_eq!(reads, 0);
        let elapsed = start.elapsed();
        let mut scene = exact_scene::Snapshot::default();
        scene.apply(&publication.scene).unwrap();
        let work = std::cell::Cell::new([0; 3]);
        assert!(!scene.counted_inert(sheet as u32, &work));
        let seeded = work.get()[0];
        assert!(seeded > reads, "unconditional scene scope lookup exceeds its zero-inert bound");
        eprintln!("{rows} rows: {reads} scope gate reads in {elapsed:?}, coverage seed {seeded}");
    }
}

#[test]
fn dimensions_guarded_root_does_not_outrank_the_detail() {
    let mut runner = page(1, 2, 0, false, 2);
    let (_, covered) = selected_state(runner.kernel_mut());
    let kernel = runner.kernel();
    let root = id(kernel, "page");
    let detail = id(kernel, "sheet");
    let mut publication = first(kernel, &Facts { visits: &covered, ..Facts::default() });
    let scope = |publication: &Publication| {
        let mut applied = Applied::default();
        applied.apply(publication).unwrap();
        applied.scope().unwrap().root
    };
    assert_eq!(scope(&publication), key(kernel, detail));
    let entry = publication.scene.entries.iter_mut().find(|entry| entry.node == root).unwrap();
    *entry = entry.with_back_guarded(true);
    assert_eq!(scope(&publication), key(kernel, detail));
}
