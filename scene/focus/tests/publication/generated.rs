use super::random::queries;
use super::regressions::{apply, rank};
use super::*;
use exact_kernel::{FocusQuery, NodeType, StyleMask};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seed {
    None,
    ZeroRank,
    NarrowRank,
    IgnoreInert,
    TreeMembers,
    PreviousFacts,
}

const SEEDS: [Seed; 5] =
    [Seed::ZeroRank, Seed::NarrowRank, Seed::IgnoreInert, Seed::TreeMembers, Seed::PreviousFacts];

pub(super) fn kernel_query(query: Query) -> FocusQuery<'static> {
    match query {
        Query::First => FocusQuery::First,
        Query::Last => FocusQuery::Last,
        Query::Next(k) => FocusQuery::Next(k as u32),
        Query::Previous(k) => FocusQuery::Previous(k as u32),
        Query::NextField(k) => FocusQuery::NextField(k as u32),
        Query::Arrow(k, arrow, _) => FocusQuery::Key(
            k as u32,
            match arrow {
                Arrow::Left => "ArrowLeft",
                Arrow::Right => "ArrowRight",
                Arrow::Up => "ArrowUp",
                Arrow::Down => "ArrowDown",
            },
        ),
        Query::Home(k) => FocusQuery::Key(k as u32, "Home"),
        Query::End(k) => FocusQuery::Key(k as u32, "End"),
    }
}

fn expect(
    applied: &Applied,
    kernel: &Kernel,
    query: Query,
    order: impl IntoIterator<Item = u32>,
) -> Result<usize, String> {
    let expected = Ok(order.into_iter().map(|id| Target::Mounted(key(kernel, id))).collect());
    for rejects in super::widened::REJECTIONS {
        let actual = super::widened::offered(applied, query, rejects);
        let wanted = super::widened::expected_offers(&expected, rejects);
        if (actual.0, actual.1.as_slice()) != wanted {
            return Err(format!("{query:?}: rejects {rejects}: {actual:?} instead of {wanted:?}"));
        }
    }
    Ok(1)
}

pub(super) fn expect_radio(
    applied: &Applied,
    kernel: &Kernel,
    at: u32,
    query: Query,
) -> Result<usize, String> {
    let forward = match query {
        Query::Arrow(_, Arrow::Right, direction) => Some(direction == Direction::Ltr),
        Query::Arrow(_, Arrow::Left, direction) => Some(direction == Direction::Rtl),
        Query::Arrow(_, Arrow::Down, _) => Some(true),
        Query::Arrow(_, Arrow::Up, _) => Some(false),
        Query::Home(_) | Query::End(_) => None,
        _ => unreachable!("radio movement query"),
    };
    let expected = forward.and_then(|forward| kernel.radio_step(at, forward));
    expect(applied, kernel, query, expected)
}

fn check_shipped_tree(kernel: &Kernel) -> Result<(), String> {
    let mut failure = None;
    for node in kernel.preorder_where(&kernel.roots(), |_, _| true) {
        super::widened::compare_shipped(kernel, node, &[None], |column, detail| {
            failure.get_or_insert_with(|| format!("{column}: {detail}"));
        });
    }
    failure.map_or(Ok(()), Err)
}

pub(super) fn check(
    applied: &Applied,
    kernel: &Kernel,
    root: u32,
    inactive: u32,
    removed: Option<(Key, u32)>,
) -> Result<usize, String> {
    check_shipped_tree(kernel)?;
    let order = kernel.focus_order(root, &[inactive]);
    let mut count = 0;
    for query in queries(kernel, &[root]) {
        count += match order.offers(kernel_query(query)) {
            Ok(offers) => expect(applied, kernel, query, offers)?,
            Err(id) => {
                let expected = exact_scene_focus::ReadError::OutsideScope(key(kernel, id));
                for rejects in super::widened::REJECTIONS {
                    let actual = super::widened::offered(applied, query, rejects);
                    if actual.0 != Err(expected) || !actual.1.is_empty() {
                        return Err(format!(
                            "{query:?}: rejects {rejects}: {actual:?} instead of {expected:?}"
                        ));
                    }
                }
                1
            }
        };
    }
    if let Some((removed, successor)) = removed {
        let parent = kernel.node(successor).unwrap().parent.unwrap();
        let offers = order.gap_offers(parent, Some(successor), false).unwrap();
        count += expect(applied, kernel, Query::Next(removed), offers)?;
    }
    Ok(count)
}

fn generated(size: usize, variation: usize) -> super::fixture::Fixture {
    let horizontal = variation & 1 == 0;
    let mut source = concat!(
        "component App\n  view\n    column testId=\"outlet\"\n",
        "      column testId=\"page\"\n",
        "        column testId=\"left\"\n",
    )
    .to_owned();
    let mut indent = String::from("          ");
    for _ in 0..variation % 3 {
        source += &format!("{indent}column\n");
        indent.push_str("  ");
    }
    let wide = 4_294_967_297 + variation as i64 * 4_294_967_296;
    source += &format!("{indent}button \"Wide rank\" testId=\"wide\" tabindex={wide}\n");
    source += &format!(concat!(
        "        column testId=\"right\"\n          button \"Small rank\" testId=\"small\" tabindex=2\n",
        "        row role=\"toolbar\" testId=\"toolbar\"\n",
        "          button \"Before\"\n",
        "          view tabindex=3 testId=\"free\"\n",
        "          view tabindex=0\n",
        "          row role=\"tablist\" aria-orientation=\"{}\" testId=\"tabs\"\n",
        "            column testId=\"wrapper\"\n              button \"Nested tab\" testId=\"nested\" role=\"tab\"\n",
    ), if horizontal { "horizontal" } else { "vertical" });
    for i in 0..size {
        source += &format!(
            "            button \"Tab {i}\" role=\"tab\" testId=\"tab{i}\" aria-selected={}\n",
            i == variation % size
        );
    }
    source += concat!(
        "          button \"After\"\n",
        "        row role=\"radiogroup\"\n",
        "          input type=\"radio\" name=\"choice\" aria-label=\"One\"\n",
        "          input type=\"radio\" name=\"choice\" aria-label=\"Two\" checked=true\n",
        "        column display=\"none\" popover=\"manual\" testId=\"scope\" tabindex=0\n",
        "          button \"Local later rank\" tabindex=5\n",
        "          button \"Local earlier rank\" tabindex=1\n",
    );
    if !variation.is_multiple_of(2) {
        source += "        input type=\"text\" aria-label=\"Editor\"\n";
    }
    source += concat!(
        "        column testId=\"tail\"\n",
        "          button \"Last\" testId=\"last\"\n",
        "      column testId=\"sheet\"\n        button \"Close\" testId=\"done\"\n",
    );
    boot(&source)
}

pub(super) fn display_none(id: u32) -> Op {
    let mut hidden = StyleProps::default();
    hidden.set_dynamic(StyleId::Display, &StyleValue::Text("none".into())).unwrap();
    Op::SetStyle { id, patch: Box::new(hidden) }
}

pub(super) fn show(id: u32) -> Op {
    Op::ClearStyle { id, mask: StyleMask::of(StyleId::Display), written: false }
}

pub(super) fn rows(mut bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes = bytes.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let header = bytes.get(..16)?;
        let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let (row, rest) = bytes.split_at(16 + len);
        bytes = rest;
        Some(row)
    })
}

fn seed_publication(
    publication: &mut Publication,
    prior: Option<&Publication>,
    seed: Seed,
    step: usize,
    group: Key,
) {
    if (seed, step) == (Seed::IgnoreInert, 2) {
        for row in &mut publication.scene.nodes {
            row.flags &= !(1 << 28);
        }
        return;
    }
    let mutate = matches!(
        (seed, step),
        (Seed::ZeroRank | Seed::NarrowRank, 0) | (Seed::PreviousFacts, 1) | (Seed::TreeMembers, 8)
    );
    if !mutate {
        return;
    }
    let mut bytes = publication.focus[..8].to_vec();
    let mut edited = 0;
    for row in rows(&publication.focus) {
        let kind = row[0];
        let owner = u64::from_le_bytes(row[8..16].try_into().unwrap());
        match (kind, seed) {
            (1, Seed::ZeroRank) => {
                bytes.extend(&row[..16]);
                bytes.extend(0u64.to_le_bytes());
                edited += 1;
            }
            (1, Seed::NarrowRank) => {
                bytes.extend(&row[..20]);
                bytes.extend(0u32.to_le_bytes());
                edited += 1;
            }
            (1, Seed::PreviousFacts) => {
                let before = rows(&prior.expect("initial projection").focus)
                    .find(|prev| prev[0] == kind && prev[8..16] == row[8..16])
                    .expect("rank exists in previous revision");
                bytes.extend(before);
                edited += 1;
            }
            (2, Seed::TreeMembers) if owner == group => {
                // With its preferred member erased, entry reads the current
                // tree order instead of the kernel's priority order.
                bytes.extend(&row[..16]);
                bytes.extend(0u64.to_le_bytes());
                bytes.extend(&row[24..]);
                edited += 1;
            }
            _ => bytes.extend(row),
        }
    }
    assert!(edited > 0, "{seed:?} did not change a row");
    assert_ne!(bytes, publication.focus, "{seed:?} left the facts unchanged");
    let len = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    publication.focus = bytes;
}

fn run(size: usize, variation: usize, seed: Seed) -> Result<(usize, usize), String> {
    let mut runner = generated(size, variation);
    let (home, covered) = selected_state(runner.kernel_mut());
    let kernel = runner.kernel();
    let page = id(kernel, "page");
    let sheet = id(kernel, "sheet");
    let children = kernel.node(page).unwrap().children();
    let left = id(kernel, "left");
    let right = id(kernel, "right");
    let small = id(kernel, "small");
    let tabs = id(kernel, "tabs");
    let wrapper = id(kernel, "wrapper");
    let nested = id(kernel, "nested");
    let first_tab = id(kernel, &format!("tab{}", variation % size));
    let last_tab = id(kernel, &format!("tab{}", (variation + 1) % size));
    let scope = id(kernel, "scope");
    let tail = id(kernel, "tail");
    let last = id(kernel, "last");
    let extra = 100_000 + variation as u32;
    let mut swapped = children.clone();
    swapped.swap(0, 1);
    let mut reordered = tab_ids(kernel);
    reordered.swap(0, size);
    let mut steps = vec![
        (vec![], false),
        (vec![prop(small, PropId::TabIndex, 4i64)], false),
        (vec![prop(wrapper, PropId::Inert, true)], false),
        (vec![Op::ClearProp { id: wrapper, prop: PropId::Inert }], false),
        (vec![Op::SetChildren { id: page, children: swapped }], false),
        (vec![prop(left, PropId::Inert, true)], false),
        (vec![Op::ClearProp { id: left, prop: PropId::Inert }], false),
        (vec![Op::SetChildren { id: tabs, children: reordered }], false),
        (
            vec![
                prop(first_tab, PropId::AccessibilitySelected, false),
                prop(last_tab, PropId::AccessibilitySelected, true),
            ],
            false,
        ),
        (vec![display_none(right)], false),
        (vec![show(right)], false),
        (vec![show(scope)], false),
        (vec![display_none(scope)], false),
        (
            vec![
                Op::SetChildren { id: wrapper, children: vec![] },
                Op::SetChildren { id: right, children: vec![small, nested] },
            ],
            false,
        ),
        (vec![Op::SetChildren { id: wrapper, children: vec![nested] }], false),
        (
            vec![
                Op::CreateView { id: extra, node_type: NodeType::Pressable },
                Op::SetChildren { id: tail, children: vec![extra, last] },
            ],
            false,
        ),
        (
            vec![
                Op::CreateView { id: extra, node_type: NodeType::Pressable },
                prop(extra, PropId::TabIndex, 1i64),
                Op::SetChildren { id: tail, children: vec![extra, last] },
            ],
            false,
        ),
        (vec![Op::DestroyView { id: extra }], false),
        (vec![], true),
        (vec![], false),
    ];
    if !variation.is_multiple_of(2) {
        steps[9..13].rotate_left(2);
    }
    if variation % 3 == 1 {
        let toolbar = id(kernel, "toolbar");
        let mut rtl = StyleProps::default();
        rtl.set_dynamic(StyleId::Direction, &StyleValue::Text("rtl".into())).unwrap();
        steps[0].0.push(Op::SetStyle { id: toolbar, patch: Box::new(rtl) });
    }
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let mut counts = (0, 0);
    let mut prior = None;
    let mut removed = None;
    for (step, (ops, modal)) in steps.into_iter().enumerate() {
        let old = (step == 16).then(|| key(runner.kernel(), extra));
        if old.is_some() {
            apply(runner.kernel_mut(), &[Op::DestroyView { id: extra }]);
        }
        if step == 17 {
            removed = Some((key(runner.kernel(), extra), last));
        }
        apply(runner.kernel_mut(), &ops);
        let kernel = runner.kernel();
        if let Some(old) = old {
            assert_ne!(key(kernel, extra), old);
        }
        let facts = Facts { visits: if modal { &covered } else { &home }, ..Facts::default() };
        let publication =
            publisher.publish(kernel, &facts).unwrap().expect("generated step publishes");
        let mut actual = publication.clone();
        seed_publication(&mut actual, prior.as_ref(), seed, step, key(kernel, tabs));
        applied.apply(&actual).map_err(|err| format!("step {step} apply: {err}"))?;
        for name in ["wide", "small"] {
            let id = id(kernel, name);
            let projected = applied.node(key(kernel, id)).unwrap().tab_index;
            let expected = rank(kernel, id);
            if projected != expected {
                return Err(format!("step {step} {name}: rank {projected} instead of {expected}"));
            }
        }
        let (root, inactive) = if modal { (sheet, page) } else { (page, sheet) };
        counts.1 += check(&applied, kernel, root, inactive, removed.take())
            .map_err(|err| format!("step {step} query: {err}"))?;
        counts.0 += 1;
        publisher.acknowledge(&ack(&publication)).unwrap();
        prior = Some(publication);
    }
    Ok(counts)
}

#[test]
fn seeded_generated_publications_agree_with_the_kernel() {
    let (published, queries) = edge_case(Edit::BetweenGroups, false).unwrap();
    assert_eq!(published, 3);
    assert!(queries >= 2);
}

#[test]
#[ignore = "release enumeration of all tree shapes and updates"]
fn generated_updates_and_trees_agree_with_the_kernel() {
    let mut totals = (0, 0, 0);
    let mut failures = vec![];
    for size in 2..=5 {
        for variation in 0..size {
            match run(size, variation, Seed::None) {
                Ok((published, queries)) => {
                    totals.0 += 1;
                    totals.1 += published;
                    totals.2 += queries;
                }
                Err(error) => {
                    failures.push(format!("{size} members, variation {variation}: {error}"))
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    eprintln!("{} trees, {} publications, {} kernel queries", totals.0, totals.1, totals.2);
    assert_eq!((totals.0, totals.1), (14, 280));
    assert!(totals.2 >= 20_000);
}

#[test]
#[ignore = "release comparison of all five projection corruptions"]
fn generated_projection_corruptions_are_refused() {
    let signatures = [
        "step 0 apply: focus projection has a rank row for an invalid or duplicate owner",
        "step 0 wide: rank 1 instead of 4294967297",
        "step 2 query: First:",
        "step 8 query: First:",
        "step 1 small: rank 2 instead of 4",
    ];
    for (seed, signature) in SEEDS.into_iter().zip(signatures) {
        let error = run(3, 0, seed).unwrap_err();
        eprintln!("{seed:?}: {error}");
        assert!(error.starts_with(signature), "{seed:?}: {error}");
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    BetweenGroups,
    UnderMember,
    MoveWrapper,
    RemoveNestedGroup,
    IntoPopover,
    OutOfPopover,
    RankWhileHidden,
    HidePreferred,
    RemovePreferred,
    ReplaceLast,
    RebindPreferred,
    AddRoot,
    RemoveRoot,
    EqualScopedRanks,
    ClearRank,
    MaxRank,
    WrapRadios,
    RenameRadio,
    SelectTwo,
    Orientation,
    RemovalGap,
    ResendGap,
    ReboundSuccessor,
    UnboundVisit,
}

use Edit::*;

const EDITS: &[Edit] = &[
    BetweenGroups,
    UnderMember,
    MoveWrapper,
    RemoveNestedGroup,
    IntoPopover,
    OutOfPopover,
    RankWhileHidden,
    HidePreferred,
    RemovePreferred,
    ReplaceLast,
    RebindPreferred,
    AddRoot,
    RemoveRoot,
    EqualScopedRanks,
    ClearRank,
    MaxRank,
    WrapRadios,
    RenameRadio,
    SelectTwo,
    Orientation,
    RemovalGap,
    ResendGap,
    ReboundSuccessor,
    UnboundVisit,
];

const EDGES: &str = concat!(
    "component App\n  view\n    column testId=\"outlet\"\n      column testId=\"page\"\n",
    "        button \"Before\" testId=\"before\"\n",
    "        row role=\"tablist\" testId=\"tabs\"\n",
    "          column testId=\"wrapper\"\n",
    "            button \"Nested\" role=\"tab\" testId=\"nested\"\n",
    "          button \"A\" role=\"tab\" testId=\"a\"\n",
    "          button \"B\" role=\"tab\" testId=\"b\" aria-selected=true\n",
    "          button \"C\" role=\"tab\" testId=\"c\"\n",
    "        row role=\"tablist\" testId=\"other\"\n",
    "          button \"D\" role=\"tab\" testId=\"d\"\n",
    "        row role=\"toolbar\" testId=\"toolbar\"\n",
    "          row role=\"tablist\" testId=\"inner\"\n",
    "            button \"Inner\" role=\"tab\"\n",
    "          button \"Tool\"\n",
    "        column role=\"menu\" testId=\"menu\"\n",
    "          view role=\"menuitem\" tabindex=-1 aria-label=\"item1\" testId=\"item1\"\n",
    "          view role=\"menuitem\" tabindex=-1 aria-label=\"item2\" testId=\"item2\"\n",
    "        column role=\"radiogroup\" testId=\"radios\"\n",
    "          input type=\"radio\" name=\"choice\" aria-label=\"radio1\" testId=\"radio1\"\n",
    "          input type=\"radio\" name=\"choice\" checked=true aria-label=\"radio2\" testId=\"radio2\"\n",
    "        column testId=\"radio_wrap\"\n",
    "        column testId=\"rank_wrap\"\n",
    "          button \"Ranked\" tabindex=2 testId=\"ranked\"\n",
    "        column popover=\"manual\" tabindex=0 testId=\"popover\"\n",
    "          button \"Local\" tabindex=3 testId=\"local\"\n",
    "        button \"Current\" testId=\"current\"\n",
    "        button \"Successor\" testId=\"successor\"\n",
    "        button \"End\" testId=\"end\"\n",
    "      column testId=\"sheet\"\n        button \"Done\"\n",
);

fn edge_case(edit: Edit, seed: bool) -> Result<(usize, usize), String> {
    let mut runner = boot(EDGES);
    let (home, covered) = selected_state(runner.kernel_mut());
    let kernel = runner.kernel();
    let get = |name| id(kernel, name);
    let (page, tabs, wrapper, other, ranked, popover, radios) = (
        get("page"),
        get("tabs"),
        get("wrapper"),
        get("other"),
        get("ranked"),
        get("popover"),
        get("radios"),
    );
    let (a, b, c, d, nested) = (get("a"), get("b"), get("c"), get("d"), get("nested"));
    let (item1, item2, radio1, radio2) = (get("item1"), get("item2"), get("radio1"), get("radio2"));
    let (rank_wrap, local, current, successor, end) =
        (get("rank_wrap"), get("local"), get("current"), get("successor"), get("end"));
    let (radio_wrap, menu, inner) = (get("radio_wrap"), get("menu"), get("inner"));
    let old = key(kernel, current);
    let old_b = key(kernel, b);
    let extra = 100_000;
    let mut page_children = kernel.node(page).unwrap().children();
    page_children.retain(|&child| child != wrapper);
    page_children.push(wrapper);
    let node = |id| Op::CreateView { id, node_type: NodeType::Pressable };
    let group = |id, children| Op::SetChildren { id, children };
    let tab = |id| prop(id, PropId::AccessibilityRole, "tab");
    let selected = |id| prop(id, PropId::AccessibilitySelected, true);
    let destroy = |id| Op::DestroyView { id };
    let visit = [(1, "/".to_owned()), (3, "/unbound".to_owned())];
    let home = Facts { visits: &home, ..Facts::default() };
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    if matches!(edit, RenameRadio) {
        apply(runner.kernel_mut(), &[group(radios, vec![radio1]), group(radio_wrap, vec![radio2])]);
    }
    if matches!(edit, OutOfPopover) {
        apply(runner.kernel_mut(), &[group(popover, vec![ranked, local])]);
    }
    if matches!(edit, RemoveRoot) {
        apply(runner.kernel_mut(), &[node(extra), Op::AttachRoot { id: extra }]);
    }
    if matches!(edit, ReplaceLast) {
        assert_eq!(runner.kernel().node(other).unwrap().children(), [d]);
    }
    let publish =
        |publisher: &mut Publisher, applied: &mut Applied, kernel: &Kernel, facts: &Facts<'_>| {
            check_shipped_tree(kernel)?;
            let publication = publisher.publish(kernel, facts)?.ok_or("edit published nothing")?;
            applied.apply(&publication)?;
            publisher.acknowledge(&ack(&publication))
        };
    apply(
        runner.kernel_mut(),
        &[prop(item1, PropId::Focusable, true), prop(item2, PropId::Focusable, true)],
    );
    publish(&mut publisher, &mut applied, runner.kernel(), &home)?;
    let mut publications = 2;
    let ops = match edit {
        BetweenGroups => vec![group(tabs, vec![wrapper, b, c]), group(other, vec![d, a])],
        UnderMember => vec![group(menu, vec![item1]), group(item1, vec![item2])],
        MoveWrapper => vec![group(tabs, vec![a, b, c]), group(page, page_children)],
        RemoveNestedGroup => vec![destroy(inner)],
        IntoPopover => vec![group(popover, vec![ranked, local])],
        OutOfPopover => vec![group(rank_wrap, vec![ranked])],
        RankWhileHidden => vec![display_none(rank_wrap), prop(ranked, PropId::TabIndex, 9i64)],
        HidePreferred => vec![display_none(b)],
        RemovePreferred => vec![destroy(b)],
        ReplaceLast => vec![destroy(d), node(extra), tab(extra), group(other, vec![extra])],
        RebindPreferred => {
            vec![destroy(b), node(b), tab(b), selected(b), group(tabs, vec![wrapper, a, b, c])]
        }
        AddRoot => vec![node(extra), Op::AttachRoot { id: extra }],
        RemoveRoot => vec![destroy(extra)],
        EqualScopedRanks => vec![prop(local, PropId::TabIndex, 2i64)],
        ClearRank => vec![prop(ranked, PropId::TabIndex, 0i64)],
        MaxRank => {
            vec![prop(ranked, PropId::TabIndex, i64::MAX), prop(popover, PropId::TabIndex, -1i64)]
        }
        WrapRadios => {
            vec![group(radios, vec![radio_wrap]), group(radio_wrap, vec![radio1, radio2])]
        }
        RenameRadio => vec![
            prop(radio2, PropId::Name, "other"),
            prop(radio2, PropId::AccessibilityLabel, "Renamed"),
        ],
        SelectTwo => vec![selected(c), prop(c, PropId::AccessibilityLabel, "Selected")],
        Orientation => vec![prop(tabs, PropId::AccessibilityOrientation, "vertical")],
        RemovalGap | ResendGap => vec![destroy(current)],
        ReboundSuccessor => vec![destroy(current), destroy(successor), node(successor), {
            let mut children = runner.kernel().node(page).unwrap().children();
            children.retain(|&id| id != current);
            group(page, children)
        }],
        UnboundVisit => vec![],
    };
    apply(runner.kernel_mut(), &ops);
    let facts = if matches!(edit, UnboundVisit) {
        Facts { visits: &visit, ..Facts::default() }
    } else {
        home
    };
    let kernel = runner.kernel();
    if matches!(edit, RebindPreferred) {
        assert_ne!(key(kernel, b), old_b);
    }
    if seed {
        assert!(matches!(edit, SelectTwo));
        let mut publication = publisher.publish(kernel, &facts)?.expect("selection publishes");
        assert_eq!(publication.focus.len(), 40);
        assert_eq!(publication.focus[8], 2);
        assert_eq!(
            u64::from_le_bytes(publication.focus[16..24].try_into().unwrap()),
            key(kernel, tabs)
        );
        let multiple_preferred = 1 << 1;
        assert_ne!(publication.focus[10] & multiple_preferred, 0);
        publication.focus[10] &= !multiple_preferred;
        applied.apply(&publication)?;
        publisher.acknowledge(&ack(&publication))?;
    } else {
        publish(&mut publisher, &mut applied, kernel, &facts)?;
    }

    if matches!(edit, RemovalGap | ResendGap) {
        expect(&applied, kernel, Query::Next(old), [successor, end])?;
        apply(runner.kernel_mut(), &[prop(successor, PropId::AccessibilityLabel, "Updated")]);
        let kernel = runner.kernel();
        if matches!(edit, ResendGap) {
            let skipped = publisher.publish(kernel, &facts)?.unwrap();
            publisher.refuse(&ack(&skipped))?;
        }
        publish(&mut publisher, &mut applied, kernel, &facts)?;
        let queries = 1 + expect(&applied, kernel, Query::Next(old), [successor, end])?;
        let (published, landed) = if matches!(edit, ResendGap) {
            let sheet = Facts { visits: &covered, ..Facts::default() };
            publish(&mut publisher, &mut applied, kernel, &sheet)?;
            publish(&mut publisher, &mut applied, kernel, &facts)?;
            (5, 0)
        } else {
            let successor = Target::Mounted(key(kernel, successor));
            assert_eq!(
                find(&applied, Query::Next(old), |target| target == successor),
                Ok(Some(successor))
            );
            applied.accepted_focus();
            (3, 1)
        };
        assert_eq!(
            find(&applied, Query::Next(old), |_| true),
            Err(exact_scene_focus::ReadError::MissingNode(old))
        );
        return Ok((published, queries + landed + 1));
    }
    if matches!(edit, ReboundSuccessor) {
        return Ok((2, expect(&applied, kernel, Query::Next(old), [successor, end])?));
    }

    // Each edit has the same expectation for the delta and a cold publication.
    let mut cold = Applied::default();
    publish(&mut Publisher::new(7, 1).unwrap(), &mut cold, kernel, &facts)?;
    publications += 1;
    let compare = |snapshot| -> Result<usize, String> {
        if matches!(edit, WrapRadios | RenameRadio) {
            let order = kernel.focus_order(page, &[]);
            let mut queries =
                expect(snapshot, kernel, Query::First, order.offers(FocusQuery::First).unwrap())?;
            for source in [radio1, radio2] {
                queries += expect(
                    snapshot,
                    kernel,
                    Query::Next(key(kernel, source)),
                    order.offers(FocusQuery::Next(source)).unwrap(),
                )?;
                queries += expect_radio(
                    snapshot,
                    kernel,
                    source,
                    Query::Arrow(key(kernel, source), Arrow::Right, Direction::Ltr),
                )?;
            }
            return Ok(queries);
        }
        if matches!(edit, UnderMember) {
            let expected = kernel.role_step_order(item1, "ArrowDown", None).unwrap();
            assert_eq!(expected.order, [item2]);
            return expect(
                snapshot,
                kernel,
                Query::Arrow(key(kernel, item1), Arrow::Down, Direction::Ltr),
                expected.order,
            );
        }
        if matches!(edit, MoveWrapper) {
            let expected = kernel.role_step_order(nested, "ArrowRight", None);
            assert!(expected.is_none());
            return expect(
                snapshot,
                kernel,
                Query::Arrow(key(kernel, nested), Arrow::Right, Direction::Ltr),
                [],
            );
        }
        if matches!(edit, UnboundVisit) {
            let scope = snapshot.scope().map(|s| s.root);
            if scope != Some(key(kernel, page)) {
                return Err(format!("unbound visit hid the selected scope: {scope:?}"));
            }
            return expect(
                snapshot,
                kernel,
                Query::First,
                kernel.focus_order(page, &[]).offers(FocusQuery::First).unwrap(),
            );
        }
        if matches!(edit, RemoveNestedGroup) {
            let tool = kernel.node(id(kernel, "toolbar")).unwrap().children()[0];
            let rank = key(kernel, ranked);
            let actual =
                find(snapshot, Query::Next(rank), |t| t == Target::Mounted(key(kernel, tool)));
            if actual != Ok(Some(Target::Mounted(key(kernel, tool)))) {
                return Err(format!("remaining toolbar member: {actual:?}"));
            }
            return Ok(1);
        }
        if matches!(
            edit,
            BetweenGroups
                | HidePreferred
                | RemovePreferred
                | ReplaceLast
                | RebindPreferred
                | SelectTwo
                | Orientation
        ) {
            let source = match edit {
                BetweenGroups => a,
                ReplaceLast => extra,
                _ => c,
            };
            let expected = kernel.role_tab_order(source, None).unwrap();
            let wanted = expected
                .order
                .iter()
                .map(|&id| Target::Mounted(key(kernel, id)))
                .collect::<Vec<_>>();
            let offers = |snapshot| {
                let mut actual = vec![];
                let found = find(snapshot, Query::First, |target| {
                    if let Target::Mounted(k) = target {
                        if kernel
                            .role_tab_order(k as u32, None)
                            .is_some_and(|r| r.group == expected.group)
                        {
                            actual.push(target);
                        }
                    }
                    false
                });
                found.map(|_| actual)
            };
            let actual = offers(snapshot).map_err(|error| format!("composite entry: {error:?}"))?;
            if actual != wanted {
                return Err(format!("composite entry {actual:?} instead of {wanted:?}"));
            }
            let arrow = kernel
                .role_step_order(source, "ArrowDown", None)
                .map_or_else(Vec::new, |step| step.order);
            return Ok(1 + expect(
                snapshot,
                kernel,
                Query::Arrow(key(kernel, source), Arrow::Down, Direction::Ltr),
                arrow,
            )?);
        }
        let order = kernel.focus_order(page, &[]);
        expect(snapshot, kernel, Query::First, order.offers(FocusQuery::First).unwrap())
    };
    let delta = compare(&applied).map_err(|e| format!("delta: {e}"));
    let rebuilt = compare(&cold).map_err(|e| format!("cold: {e}"));
    match (delta, rebuilt) {
        (Ok(a), Ok(b)) => Ok((publications, a + b)),
        (a, b) => Err(format!("{a:?}; {b:?}")),
    }
}

#[test]
#[ignore = "release enumeration of structural and policy edits"]
fn generated_structural_and_policy_edits_agree_with_the_kernel() {
    let mut totals = (0, 0);
    let mut failures = vec![];
    for &edit in EDITS {
        match edge_case(edit, false) {
            Ok((publications, queries)) => {
                totals.0 += publications;
                totals.1 += queries;
            }
            Err(error) => failures.push(format!("{edit:?}: {error}")),
        }
    }
    eprintln!("{} edits, {} publications, {} kernel queries", EDITS.len(), totals.0, totals.1);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(totals, (73, 80));
}

#[test]
fn seeded_first_preferred_only_disagrees_with_the_kernel() {
    let error = edge_case(SelectTwo, true).unwrap_err();
    eprintln!("{error}");
    assert!(error.starts_with("Err(\"delta: composite entry"));
    assert!(error.ends_with("Ok(2)"), "the same cold tree agrees: {error}");
}

#[test]
fn seeded_rank_only_extension_cannot_commit_a_moved_wrapper() {
    let mut runner = boot(EDGES);
    let kernel = runner.kernel();
    let tabs = id(kernel, "tabs");
    let page = id(kernel, "page");
    let wrapper = id(kernel, "wrapper");
    let nested = id(kernel, "nested");
    let owner = key(kernel, tabs);
    let member = key(kernel, nested);
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let facts = Facts::default();
    let baseline = publisher.publish(kernel, &facts).unwrap().unwrap();
    applied.apply(&baseline).unwrap();
    publisher.acknowledge(&ack(&baseline)).unwrap();
    let mut page_children = kernel.node(page).unwrap().children();
    page_children.push(wrapper);
    let mut tabs_children = kernel.node(tabs).unwrap().children();
    tabs_children.retain(|&child| child != wrapper);
    apply(
        runner.kernel_mut(),
        &[
            Op::SetChildren { id: tabs, children: tabs_children },
            Op::SetChildren { id: page, children: page_children },
            prop(tabs, PropId::TabIndex, 1i64),
        ],
    );
    let resulting = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    let mut partial = resulting.clone();
    let rank = rows(&resulting.focus).find(|row| row[0] == 1).unwrap();
    assert!(rows(&resulting.focus).any(|row| row[0] == 2));
    partial.focus.truncate(8);
    partial.focus[4..8].copy_from_slice(&(rank.len() as u32).to_le_bytes());
    partial.focus.extend(rank);
    partial.focus_extent = partial.focus.len();
    let refusal = applied.apply(&partial);
    eprintln!("rank-only extension moving a wrapper: {refusal:?}");
    assert!(matches!(refusal, Err(reason) if reason.contains("moves a composite member")));
    assert_eq!(applied.node(owner).unwrap().tab_index, 0);
    assert_eq!(applied.node(member).unwrap().member_of, Some(owner));
    applied.apply(&resulting).unwrap();
    assert_eq!(applied.node(owner).unwrap().tab_index, 1);
    assert_eq!(applied.node(member).unwrap().member_of, None);
}
