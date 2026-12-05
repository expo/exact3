use super::*;

pub(super) fn apply(kernel: &mut Kernel, ops: &[Op]) {
    kernel.commit(ops).unwrap();
}

fn publish(publisher: &mut Publisher, kernel: &Kernel) -> Publication {
    publisher.publish(kernel, &Facts::default()).unwrap().expect("changed publication")
}

fn settle(publisher: &mut Publisher, applied: &mut Applied, kernel: &Kernel) {
    let publication = publish(publisher, kernel);
    applied.apply(&publication).unwrap();
    publisher.acknowledge(&ack(&publication)).unwrap();
}

pub(super) fn eligible(kernel: &Kernel, node: u32) -> bool {
    let n = kernel.node(node).unwrap();
    if n.props.bool(PropId::Disabled) == Some(true)
        || n.props.bool(PropId::AccessibilityDisabled) == Some(true)
        || n.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible
    {
        return false;
    }
    let mut at = Some(n);
    while let Some(n) = at {
        if n.style.display == Display::None || n.props.bool(PropId::Inert) == Some(true) {
            return false;
        }
        at = n.parent.and_then(|id| kernel.node(id));
    }
    true
}

pub(super) fn reading_order(kernel: &Kernel, root: u32) -> Vec<u32> {
    kernel.preorder_where(&[root], |_, _| true)
}

pub(super) fn rank(kernel: &Kernel, node: u32) -> i64 {
    kernel.node(node).unwrap().props.get(PropId::TabIndex).and_then(PropValue::as_int).unwrap_or(0)
}

fn ranked(kernel: &Kernel, root: u32) -> Option<Key> {
    reading_order(kernel, root)
        .into_iter()
        .filter(|&node| rank(kernel, node) > 0 && eligible(kernel, node))
        .min_by_key(|&node| rank(kernel, node))
        .map(|node| key(kernel, node))
}

fn first_key(applied: &Applied) -> Option<Key> {
    find(applied, Query::First, |_| true).unwrap().map(|target| match target {
        Target::Mounted(key) => key,
        _ => panic!("fixture has only mounted nodes"),
    })
}

#[test]
fn ranked_replacement_in_an_unchanged_slot() {
    let mut runner = boot("component App\n  view\n    column testId=\"parent\"\n      button \"One\" testId=\"one\" tabindex=1\n");
    let parent = id(runner.kernel(), "parent");
    let one = id(runner.kernel(), "one");
    let old = key(runner.kernel(), one);
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    settle(&mut publisher, &mut applied, runner.kernel());
    apply(runner.kernel_mut(), &[Op::DestroyView { id: one }]);
    apply(
        runner.kernel_mut(),
        &[
            Op::CreateView { id: one, node_type: NodeType::Pressable },
            prop(one, PropId::TabIndex, 1i64),
            Op::SetChildren { id: parent, children: vec![one] },
        ],
    );
    let kernel = runner.kernel();
    let publication = publish(&mut publisher, kernel);
    assert_ne!(key(kernel, one), old);
    assert!(!publication.scene.nodes.iter().any(|n| n.node == parent));
    applied.apply(&publication).unwrap();
    assert_eq!(first_key(&applied), ranked(kernel, parent));
}

#[test]
fn swapped_sources_remain_findable_under_a_later_inert_gate() {
    let mut runner = boot(concat!(
        "component App\n  view\n    column testId=\"root\"\n",
        "      column testId=\"left\"\n        button \"A\" testId=\"a\" tabindex=1\n",
        "      column testId=\"right\"\n        button \"B\" testId=\"b\" tabindex=2\n",
    ));
    let root = id(runner.kernel(), "root");
    let left = id(runner.kernel(), "left");
    let right = id(runner.kernel(), "right");
    assert!(
        key(runner.kernel(), id(runner.kernel(), "a"))
            < key(runner.kernel(), id(runner.kernel(), "b"))
    );
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    settle(&mut publisher, &mut applied, runner.kernel());
    for op in
        [Op::SetChildren { id: root, children: vec![right, left] }, prop(left, PropId::Inert, true)]
    {
        apply(runner.kernel_mut(), &[op]);
        let kernel = runner.kernel();
        settle(&mut publisher, &mut applied, kernel);
        assert_eq!(first_key(&applied), ranked(kernel, root));
    }
}

#[test]
fn inert_wrapper_blocks_a_composite_arrow() {
    let runner = boot(concat!(
        "component App\n  view\n    row role=\"tablist\"\n",
        "      button \"A\" role=\"tab\" testId=\"a\"\n",
        "      column inert=true\n        button \"B\" role=\"tab\"\n",
        "      button \"C\" role=\"tab\"\n",
    ));
    let kernel = runner.kernel();
    let a = id(kernel, "a");
    let expected = kernel.role_step_order(a, "ArrowRight", None).unwrap().order;
    assert_eq!(expected.len(), 1);
    let publication = first(kernel, &Facts::default());
    let mut applied = Applied::default();
    applied.apply(&publication).unwrap();
    assert_eq!(
        find(&applied, Query::Arrow(key(kernel, a), Arrow::Right, Direction::Ltr), |_| true),
        Ok(Some(Target::Mounted(key(kernel, expected[0])))),
    );
}

#[test]
fn nonmodal_scope_sorts_its_own_rank() {
    let runner = boot(concat!(
        "component App\n  view\n    column testId=\"root\"\n",
        "      button \"Outer\" tabindex=2\n",
        "      column popover=\"manual\" testId=\"scope\" tabindex=0\n",
        "        button \"Inner\" tabindex=1\n",
    ));
    let kernel = runner.kernel();
    let root = id(kernel, "root");
    let scope = id(kernel, "scope");
    let outer = kernel.node(root).unwrap().children()[0];
    assert!(eligible(kernel, scope));
    assert_eq!(rank(kernel, outer), 2);
    let inner = ranked(kernel, scope).unwrap();
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    assert_eq!(first_key(&applied), Some(key(kernel, outer)));
    assert_eq!(
        find(&applied, Query::Next(key(kernel, scope)), |_| true),
        Ok(Some(Target::Mounted(inner))),
    );
}

#[test]
fn an_entirely_lost_rank_clear_is_refused_before_commit() {
    let mut runner = boot("component App\n  view\n    button \"One\" testId=\"one\" tabindex=1\n");
    let one = id(runner.kernel(), "one");
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    settle(&mut publisher, &mut applied, runner.kernel());
    apply(runner.kernel_mut(), &[prop(one, PropId::TabIndex, -1i64)]);
    let mut publication = publish(&mut publisher, runner.kernel());
    assert!(!publication.focus.is_empty());
    let complete = publication.focus.clone();
    for length in [0, 1, complete.len() - 1] {
        publication.focus = complete[..length].to_vec();
        assert!(applied.apply(&publication).unwrap_err().contains("focus"));
        assert_eq!(first_key(&applied), Some(key(runner.kernel(), one)));
    }
    publisher.refuse(&ack(&publication)).unwrap();
    settle(&mut publisher, &mut applied, runner.kernel());
    assert_eq!(first_key(&applied), None);
}

#[test]
fn native_radio_preference_and_keys_follow_the_kernel_group() {
    let runner = boot(concat!(
        "component App\n  view\n    row role=\"radiogroup\"\n",
        "      input type=\"radio\" name=\"choice\" aria-label=\"First choice\" testId=\"one\"\n",
        "      input type=\"radio\" name=\"choice\" aria-label=\"Second choice\" testId=\"two\" checked=true\n",
    ));
    let kernel = runner.kernel();
    let one = id(kernel, "one");
    let two = id(kernel, "two");
    let members = kernel.radio_group(one);
    assert_eq!(members, vec![one, two]);
    let selected = members
        .into_iter()
        .find(|&n| {
            let n = kernel.node(n).unwrap();
            n.props.bool(PropId::Checked) == Some(true)
        })
        .unwrap();
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    assert_eq!(first_key(&applied), Some(key(kernel, selected)));
    let destination = kernel.radio_step(two, true).unwrap();
    assert_eq!(
        find(&applied, Query::Arrow(key(kernel, two), Arrow::Right, Direction::Ltr), |_| true),
        Ok(Some(Target::Mounted(key(kernel, destination)))),
    );
}

#[test]
fn a_nonmember_rank_remains_a_sequential_stop_inside_a_toolbar() {
    let runner = boot(concat!(
        "component App\n  view\n    row role=\"toolbar\"\n",
        "      button \"One\"\n      view tabindex=2\n      button \"Two\"\n",
    ));
    let kernel = runner.kernel();
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    let expected = ranked(kernel, kernel.roots()[0]).expect("ranked plain view");
    assert_eq!(first_key(&applied), Some(expected));
}

#[test]
fn a_skipped_acknowledged_splice_requests_a_whole_publication() {
    let mut runner = page(0, 3, 0, false, 2);
    let tabs = id(runner.kernel(), "tabs");
    let ids = tab_ids(runner.kernel());
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    settle(&mut publisher, &mut applied, runner.kernel());
    apply(
        runner.kernel_mut(),
        &[Op::SetChildren { id: tabs, children: vec![ids[0], ids[2], ids[1]] }],
    );
    let skipped = publish(&mut publisher, runner.kernel());
    publisher.acknowledge(&ack(&skipped)).unwrap();
    apply(
        runner.kernel_mut(),
        &[Op::SetChildren { id: tabs, children: vec![ids[2], ids[0], ids[1]] }],
    );
    let delta = publish(&mut publisher, runner.kernel());
    assert_eq!(delta.scene.header.base, skipped.scene.header.revision);
    let mut base_only = exact_scene::Snapshot::default();
    base_only.apply(&first(runner.kernel(), &Facts::default()).scene).unwrap();
    assert!(base_only.apply(&delta.scene).unwrap_err().contains("does not follow the held"));
    let error = applied.apply(&delta).unwrap_err();
    assert!(
        error.contains("does not follow the held") && error.contains("republish the whole"),
        "{error}"
    );
    let group = key(runner.kernel(), tabs);
    assert_eq!(applied.member(group, 0), Some(key(runner.kernel(), ids[0])));
    publisher.refuse(&ack(&delta)).unwrap();
    let retry = publish(&mut publisher, runner.kernel());
    assert_ne!(retry.scene.header.whole, 0);
    applied.apply(&retry).unwrap();
    let expected = runner.kernel().role_step_order(ids[0], "Home", None).unwrap().order;
    assert_eq!(
        find(&applied, Query::Home(key(runner.kernel(), ids[0])), |_| true),
        Ok(Some(Target::Mounted(key(runner.kernel(), expected[0])))),
    );
    assert_eq!(applied.member(group, 0), Some(key(runner.kernel(), ids[2])));
    let kernel = runner.kernel();
    let queries = super::generated::check(&applied, kernel, kernel.roots()[0], 0, None).unwrap();
    eprintln!("whole resend agrees on {queries} kernel queries");
    assert!(queries >= 64);
}

#[test]
fn kernel_cold_order_distinguishes_wide_ranks_from_tree_order() {
    let runner = boot(concat!(
        "component App\n  view\n    column\n",
        "      button \"Wide\" tabindex=4294967297\n",
        "      button \"Small\" tabindex=2\n",
    ));
    let kernel = runner.kernel();
    let root = kernel.roots()[0];
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    assert_eq!(first_key(&applied), ranked(kernel, root));
}

#[cfg(debug_assertions)]
mod cost {
    use super::*;

    #[derive(Debug)]
    struct Counts {
        producer: [usize; 4],
        kernel_calls: usize,
        apply: [usize; 4],
        rank: [usize; 4],
    }

    fn counts(publisher: &Publisher, applied: &Applied) -> Counts {
        Counts {
            producer: publisher.group_work(),
            kernel_calls: publisher.group_kernel_calls(),
            apply: applied.publication_work(),
            rank: applied.rank_work(),
        }
    }

    fn check(name: &str, k: usize, counts: &Counts) -> Result<(), &'static str> {
        if counts.kernel_calls != usize::from(k > 0) {
            return Err("group work reaches an owner outside the edit");
        }
        if counts.producer[3] != k || counts.apply[0] != k || (k == 0 && counts.producer[0] != 0) {
            return Err("member work differs from the changed member count");
        }
        if name == "orientation" && (counts.producer[1] != 0 || counts.producer[2] != 0) {
            return Err("orientation must leave retained child edges alone");
        }
        if name == "rank" && (counts.apply[1], counts.rank) != (0, [1, 0, 1, 0]) {
            return Err("a rank change must update one value without applying the base scene");
        }
        if name == "label"
            && (counts.producer[1] > 1 || counts.producer[2] != 0 || counts.rank != [0; 4])
        {
            return Err("a label change did focus work");
        }
        Ok(())
    }

    fn cost_readings(size: usize) -> Vec<(&'static str, usize, Counts)> {
        let mut runner = page(0, size, 0, false, 2);
        let tabs = id(runner.kernel(), "tabs");
        let tab = tab_ids(runner.kernel())[size / 2];
        apply(runner.kernel_mut(), &[prop(tab, PropId::TabIndex, 2i64)]);
        let mut publisher = Publisher::new(7, 1).unwrap();
        let mut applied = Applied::default();
        settle(&mut publisher, &mut applied, runner.kernel());
        let mut children = tab_ids(runner.kernel());
        let added = 100_000;
        children.insert(size / 2, added);
        let mut replaced = tab_ids(runner.kernel());
        replaced[size / 2] = added + 1;
        let changes = [
            ("orientation", vec![prop(tabs, PropId::AccessibilityOrientation, "vertical")], 0),
            ("label", vec![prop(tab, PropId::AccessibilityLabel, "Updated")], 0),
            ("rank", vec![prop(tab, PropId::TabIndex, 3i64)], 0),
            (
                "insert",
                vec![
                    Op::CreateView { id: added, node_type: NodeType::Pressable },
                    prop(added, PropId::AccessibilityRole, "tab"),
                    Op::SetChildren { id: tabs, children },
                ],
                1,
            ),
            ("remove", vec![Op::DestroyView { id: added }], 1),
            (
                "replace",
                vec![
                    Op::DestroyView { id: tab },
                    Op::CreateView { id: added + 1, node_type: NodeType::Pressable },
                    prop(added + 1, PropId::AccessibilityRole, "tab"),
                    Op::SetChildren { id: tabs, children: replaced },
                ],
                2,
            ),
        ];

        changes.into_iter().map(|(name, ops, k)| {
            apply(runner.kernel_mut(), &ops);
            let start = Instant::now();
            let publication = publish(&mut publisher, runner.kernel());
            let produce_time = start.elapsed();
            let start = Instant::now();
            applied.apply(&publication).unwrap();
            let apply_time = start.elapsed();
            let sampled = start.elapsed();
            publisher.acknowledge(&ack(&publication)).unwrap();
            let acknowledge_time = start.elapsed() - sampled;
            let counts = counts(&publisher, &applied);
            let kernel = runner.kernel();
            let group = key(kernel, tabs);
            let expected = tab_ids(kernel);
            assert_eq!(applied.node(group).unwrap().composite.unwrap().len as usize, expected.len());
            for (slot, member) in expected.into_iter().enumerate() {
                assert_eq!(applied.member(group, slot as u32), Some(key(kernel, member)));
                assert_eq!(applied.member_position(group, key(kernel, member)), Some(slot as u32));
            }
            eprintln!("{size} members, {name}: {counts:?}, {produce_time:?} produce, {apply_time:?} apply, {acknowledge_time:?} acknowledge");
            (name, k, counts)
        }).collect()
    }

    #[test]
    fn edits_count_changed_focus_facts_in_one_group() {
        let mut failures = vec![];
        for size in [8, 64, 512] {
            for (name, k, counts) in cost_readings(size) {
                if let Err(err) = check(name, k, &counts) {
                    failures.push(format!("{size} members, {name}: {err}; {counts:?}"));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{}",
            failures.join(
                "
"
            )
        );
    }

    #[test]
    fn one_member_queries_only_its_owner_with_unrelated_groups_present() {
        for size in [8, 64, 512] {
            let mut runner = page(0, size, 0, false, 2);
            let kernel = runner.kernel();
            let root = id(kernel, "page");
            let tabs = id(kernel, "tabs");
            let mut children = kernel.node(root).unwrap().children();
            let available = 200_000;
            let mut ops = Vec::new();
            for index in 0..size as u32 {
                let radio = available + 3 * index;
                let menu = radio + 1;
                let item = radio + 2;
                ops.extend([
                    Op::CreateView { id: radio, node_type: NodeType::Control },
                    prop(radio, PropId::Type, "radio"),
                    prop(radio, PropId::Name, format!("other{index}")),
                    Op::CreateView { id: menu, node_type: NodeType::View },
                    prop(menu, PropId::AccessibilityRole, "menu"),
                    Op::CreateView { id: item, node_type: NodeType::Pressable },
                    prop(item, PropId::AccessibilityRole, "menuitem"),
                    Op::SetChildren { id: menu, children: vec![item] },
                ]);
                children.extend([radio, menu]);
            }
            ops.push(Op::SetChildren { id: root, children });
            apply(runner.kernel_mut(), &ops);
            let mut publisher = Publisher::new(7, 1).unwrap();
            let mut applied = Applied::default();
            settle(&mut publisher, &mut applied, runner.kernel());

            apply(runner.kernel_mut(), &[prop(tabs, PropId::AccessibilityLabel, "Tabs")]);
            settle(&mut publisher, &mut applied, runner.kernel());
            check("label", 0, &counts(&publisher, &applied)).unwrap();

            let mut members = tab_ids(runner.kernel());
            let new_tab = available - 1;
            members.push(new_tab);
            apply(
                runner.kernel_mut(),
                &[
                    Op::CreateView { id: new_tab, node_type: NodeType::Pressable },
                    prop(new_tab, PropId::AccessibilityRole, "tab"),
                    Op::SetChildren { id: tabs, children: members },
                ],
            );
            let start = Instant::now();
            settle(&mut publisher, &mut applied, runner.kernel());
            let elapsed = start.elapsed();
            let measured = counts(&publisher, &applied);
            eprintln!(
                "{size} tabs and {size} unrelated radios and menus: {measured:?}, {elapsed:?}"
            );
            check("insert", 1, &measured).unwrap();
            assert_eq!(
                measured.producer[0],
                2 * size + 1,
                "visits the affected members and their labels"
            );
        }
    }

    #[test]
    fn a_radio_rename_only_reads_the_affected_names() {
        for size in [8, 64, 512] {
            let mut source = String::from(concat!(
                "component App\n  view\n    column\n",
                "      input type=\"radio\" name=\"old\" aria-label=\"One\" testId=\"one\"\n",
                "      column\n",
                "        input type=\"radio\" name=\"old\" aria-label=\"Two\" testId=\"two\"\n",
                "      input type=\"radio\" name=\"new\" aria-label=\"Three\" testId=\"three\"\n",
            ));
            for item in 0..size {
                source += &format!(
                    "      input type=\"radio\" name=\"other{item}\" aria-label=\"Other {item}\"\n"
                );
            }
            let mut runner = boot(&source);
            let mut publisher = Publisher::new(7, 1).unwrap();
            let mut applied = Applied::default();
            settle(&mut publisher, &mut applied, runner.kernel());
            let two = id(runner.kernel(), "two");
            apply(runner.kernel_mut(), &[prop(two, PropId::Name, "new")]);
            let kernel = runner.kernel();
            let start = Instant::now();
            settle(&mut publisher, &mut applied, kernel);
            let elapsed = start.elapsed();
            let measured = counts(&publisher, &applied);
            eprintln!("{size} unrelated radios, rename: {measured:?}, {elapsed:?}");
            let query = Query::Arrow(key(kernel, two), Arrow::Right, Direction::Ltr);
            let want = kernel.radio_step(two, true).map(|id| Target::Mounted(key(kernel, id)));
            assert_eq!(find(&applied, query, |_| true), Ok(want));
            assert_eq!(measured.kernel_calls, 2, "rename asks the old and new name only");
            assert_eq!(measured.producer[0], 3, "rename reads three affected radios");
            assert!(
                measured.producer[1] <= 12,
                "rename reads at most four edges per affected radio"
            );
        }
    }

    #[test]
    fn seeded_group_rebuild_is_refused_by_the_same_bound() {
        for size in [8, 64, 512] {
            let runner = page(0, size, 0, false, 2);
            let mut rebuilt = Publisher::new(7, 1).unwrap();
            let mut applied = Applied::default();
            settle(&mut rebuilt, &mut applied, runner.kernel());
            let counts = counts(&rebuilt, &applied);
            let error = check("label", 0, &counts).unwrap_err();
            eprintln!("{size} members, {counts:?}: {error}");
            assert_eq!(error, "group work reaches an owner outside the edit");
        }
    }

    #[test]
    #[ignore = "awaits changed structural edge receipts from the base scene"]
    fn awaited_membership_edits_skip_retained_child_edges() {
        let failures: Vec<_> = [8, 64, 512]
            .into_iter()
            .flat_map(|size| {
                cost_readings(size).into_iter().filter_map(move |(name, k, counts)| {
                    (k != 0
                        && (counts.producer[1] > 2 * k
                            || counts.producer[2] > k
                            || counts.rank[1] > 2 * k))
                        .then(|| format!("{size} members, {name}: {counts:?}"))
                })
            })
            .collect();
        assert!(
            failures.is_empty(),
            "membership edit visits retained child edges
{}",
            failures.join(
                "
"
            )
        );
    }
}

fn restore_from_gap(size: usize, seed: bool) -> Result<(), String> {
    let source = "component App\n  view\n    column testId=\"row\"\n      button \"Before\"\n      column testId=\"removed\"\n        button \"Current\" testId=\"current\"\n      button \"Successor\" testId=\"successor\"\n";
    let mut source = source.to_owned();
    for index in 0..size {
        source += &format!("      button \"Control {index}\"\n");
    }
    let mut runner = boot(&source);
    let kernel = runner.kernel();
    let row = id(kernel, "row");
    let removed = id(kernel, "removed");
    let current = key(kernel, id(kernel, "current"));
    let successor = id(kernel, "successor");
    let mut children = kernel.node(row).unwrap().children();
    let mut producer = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    settle(&mut producer, &mut applied, kernel);
    children.remove(1);
    children.swap(1, 2);
    apply(
        runner.kernel_mut(),
        &[Op::DestroyView { id: removed }, Op::SetChildren { id: row, children }],
    );
    let kernel = runner.kernel();
    let mut revision = publish(&mut producer, kernel);
    if seed {
        // The wrong implementation loses the former gap on a whole rebuild.
        let stamp = revision.scene.header.revision;
        revision = first(kernel, &Facts::default());
        revision.scene.header.revision = stamp;
        applied = Applied::default();
    }
    applied.apply(&revision)?;
    let ids = kernel.node(row).unwrap().children();
    let slot = ids.iter().position(|&id| id == successor).unwrap();
    let next = find(&applied, Query::Next(current), |_| true);
    let previous = find(&applied, Query::Previous(current), |_| true);
    if next != Ok(Some(Target::Mounted(key(kernel, successor))))
        || previous != Ok(Some(Target::Mounted(key(kernel, ids[slot - 1]))))
    {
        return Err(format!("former gap: {next:?} forward, {previous:?} backward"));
    }
    #[cfg(debug_assertions)]
    {
        let measured = &applied.publication_work()[2..];
        eprintln!("{size} retained controls, former gap work {measured:?}");
        assert_eq!(measured, [3, 2]);
    }
    Ok(())
}

#[test]
fn removed_subtree_resumes_at_its_surviving_successor() {
    for size in [8, 64, 512] {
        restore_from_gap(size, false).unwrap();
    }
}

#[test]
fn seeded_rebuild_loses_the_former_gap() {
    for size in [8, 64, 512] {
        let error = restore_from_gap(size, true).unwrap_err();
        eprintln!("{size} retained controls: {error}");
        assert!(error.contains("former gap") && error.contains("MissingNode"));
    }
}

#[test]
fn menu_keys_keep_the_kernel_fallback_around_a_nested_radio_group() {
    let runner = boot(concat!(
        "component App\n  view\n    column role=\"menu\"\n",
        "      button \"Before\" role=\"menuitem\" testId=\"before\"\n",
        "      column role=\"radiogroup\"\n",
        "        button \"One\" role=\"radio\" testId=\"one\"\n",
        "        button \"Two\" role=\"radio\" testId=\"two\"\n",
        "      button \"After\" role=\"menuitem\" testId=\"after\"\n",
    ));
    let kernel = runner.kernel();
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    let before = id(kernel, "before");
    let one = id(kernel, "one");
    let two = id(kernel, "two");
    for (source, command, query) in [
        (before, "ArrowDown", Query::Arrow(key(kernel, before), Arrow::Down, Direction::Ltr)),
        (one, "Home", Query::Home(key(kernel, one))),
        (two, "End", Query::End(key(kernel, two))),
    ] {
        let expected = kernel.role_step_order(source, command, None).unwrap();
        let want = expected.order.first().map(|&id| Target::Mounted(key(kernel, id)));
        assert_eq!(find(&applied, query, |_| true), Ok(want), "{command}");
    }
}

#[cfg(exact_native)]
#[test]
fn covered_route_header_buttons_are_pruned_from_focus_order() {
    let mut runner = boot(concat!(
        "component App\n",
        "  view\n",
        "    column testId=\"outlet\"\n",
        "      column testId=\"route\"\n",
        "        header testId=\"hdr\"\n",
        "          button \"Back\" id=\"back\" testId=\"back\"\n",
        "          text \"Title\" role=\"heading\"\n",
        "          button \"Ranked\" tabindex=1 testId=\"hdr-rank\"\n",
        "          button \"Action\" testId=\"hdr-action\"\n",
        "        button \"Body\" testId=\"body\"\n",
    ));
    let (outlet, route, hdr, back, hdr_rank, hdr_action, body) = {
        let k = runner.kernel();
        (
            id(k, "outlet"),
            id(k, "route"),
            id(k, "hdr"),
            id(k, "back"),
            id(k, "hdr-rank"),
            id(k, "hdr-action"),
            id(k, "body"),
        )
    };
    runner
        .kernel_mut()
        .commit(&[
            prop(outlet, PropId::NavigationBack, "back"),
            prop(route, PropId::NavigationKey, "1"),
            prop(route, PropId::NavigationPresentation, ""),
        ])
        .unwrap();
    let visits = vec![(1, "/".to_owned())];
    let pressed = |_: u32| true;
    let facts = Facts { visits: &visits, pressed: Some(&pressed), ..Facts::default() };
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let mut scene = exact_scene::Snapshot::default();

    let step = |publisher: &mut Publisher,
                applied: &mut Applied,
                scene: &mut exact_scene::Snapshot,
                kernel: &Kernel| {
        let publication = publisher.publish(kernel, &facts).unwrap().unwrap();
        applied.apply(&publication).unwrap();
        scene.apply(&publication.scene).unwrap();
        publisher.acknowledge(&ack(&publication)).unwrap();
    };

    step(&mut publisher, &mut applied, &mut scene, runner.kernel());
    assert!(scene.row::<exact_scene::Covered>(hdr).is_some_and(|(r, _)| r.whole != 0));
    assert!(scene.inert(hdr_action));
    let k = runner.kernel();
    let (back_key, rank_key, action_key, body_key) =
        (key(k, back), key(k, hdr_rank), key(k, hdr_action), key(k, body));
    assert_eq!(find(&applied, Query::First, |_| true), Ok(Some(Target::Mounted(body_key))));
    assert_eq!(find(&applied, Query::Last, |_| true), Ok(Some(Target::Mounted(body_key))));
    assert_eq!(
        find(&applied, Query::Next(action_key), |_| true),
        Ok(Some(Target::Mounted(body_key)))
    );

    // Turning the native bar off removes Covered; header stops and positive ranks return.
    runner.kernel_mut().commit(&[prop(route, PropId::NavigationBar, "none")]).unwrap();
    step(&mut publisher, &mut applied, &mut scene, runner.kernel());
    assert!(scene.row::<exact_scene::Covered>(hdr).is_none());
    assert_eq!(find(&applied, Query::First, |_| true), Ok(Some(Target::Mounted(rank_key))));
    assert_eq!(
        find(&applied, Query::Next(rank_key), |_| true),
        Ok(Some(Target::Mounted(back_key)))
    );

    // Turning the native bar back on re-covers the header and prunes its ranked stop again.
    runner.kernel_mut().commit(&[prop(route, PropId::NavigationBar, "auto")]).unwrap();
    step(&mut publisher, &mut applied, &mut scene, runner.kernel());
    assert!(scene.row::<exact_scene::Covered>(hdr).is_some_and(|(r, _)| r.whole != 0));
    assert_eq!(find(&applied, Query::First, |_| true), Ok(Some(Target::Mounted(body_key))));
    assert_eq!(find(&applied, Query::Last, |_| true), Ok(Some(Target::Mounted(body_key))));

    // A Covered active scope root has no scope even without any authored inert prop.
    let mut covered_root = first(runner.kernel(), &facts);
    covered_root.scene.covered.push(exact_scene::Covered::new(route, 1));
    covered_root.scene.header.tables |= 1 << exact_scene::Table::Covered as u32;
    let mut root_applied = Applied::default();
    root_applied.apply(&covered_root).unwrap();
    assert!(root_applied.scope().is_none());
}
