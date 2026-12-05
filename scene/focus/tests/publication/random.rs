use super::generated::{display_none, expect_radio, rows, show};
use super::regressions::{apply, reading_order};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const RANDOM_RANKS: [i64; 7] = [-7, -1, 0, 1, 2, 4_294_967_297, i64::MAX];
const RANDOM_NAMES: [&str; 3] = ["", "alpha", "beta"];
const RANDOM_ROLES: [&str; 8] =
    ["", "toolbar", "tablist", "tab", "menu", "menuitem", "radiogroup", "radio"];

pub(super) struct Random(pub(super) u64);

impl Random {
    fn pick(&mut self, len: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % len as u64) as usize
    }
}

pub(super) fn random_tree() -> Kernel {
    let mut kernel = Kernel::with_monospace();
    let mut ops = vec![];
    for (id, ty, role) in [
        (1, NodeType::View, ""),
        (2, NodeType::View, ""),
        (3, NodeType::View, ""),
        (4, NodeType::View, "toolbar"),
        (5, NodeType::Control, "tablist"),
        (6, NodeType::View, "menu"),
        (7, NodeType::Pressable, "menuitem"),
        (8, NodeType::View, "menu"),
        (9, NodeType::Pressable, "menuitem"),
        (10, NodeType::Control, "radiogroup"),
        (11, NodeType::Control, ""),
        (12, NodeType::Control, ""),
        (13, NodeType::Control, ""),
        (14, NodeType::Pressable, ""),
        (15, NodeType::Pressable, "tab"),
        (16, NodeType::Pressable, "tab"),
        (17, NodeType::Pressable, "radio"),
        (18, NodeType::Pressable, ""),
        (19, NodeType::Control, ""),
        (20, NodeType::Pressable, ""),
        (21, NodeType::Text, ""),
        (22, NodeType::Text, ""),
        (23, NodeType::Control, "menu"),
        (24, NodeType::Pressable, "menuitem"),
        (25, NodeType::Control, "toolbar"),
        (26, NodeType::Pressable, ""),
        (27, NodeType::Pressable, ""),
    ] {
        ops.push(Op::CreateView { id, node_type: ty });
        if !role.is_empty() {
            ops.push(prop(id, PropId::AccessibilityRole, role));
        }
        if ty == NodeType::Control {
            ops.push(prop(
                id,
                PropId::Type,
                match id {
                    10 => "checkbox",
                    23 | 25 => "button",
                    _ => "radio",
                },
            ));
            ops.push(prop(id, PropId::Name, RANDOM_NAMES[usize::from(id != 19 && id != 5)]));
        }
    }
    ops.extend([
        prop(3, PropId::Popover, "manual"),
        prop(7, PropId::AccessibilityHasPopup, "menu"),
        prop(16, PropId::AccessibilitySelected, true),
        prop(14, PropId::TabIndex, i64::MAX),
        prop(20, PropId::TabIndex, 1i64),
        prop(16, PropId::TabIndex, -1i64),
        prop(22, PropId::Text, "Inline"),
        prop(25, PropId::Href, "/control"),
        prop(26, PropId::SemanticTag, "button"),
    ]);
    for (id, children) in [
        (1, vec![3, 4, 6, 10, 11, 14, 20, 23, 25]),
        (2, vec![12, 19]),
        (3, vec![13, 27]),
        (4, vec![18, 5]),
        (5, vec![15, 16]),
        (6, vec![7, 21]),
        (21, vec![22]),
        (23, vec![24]),
        (25, vec![26]),
        (7, vec![8]),
        (8, vec![9]),
        (10, vec![17]),
    ] {
        ops.push(Op::SetChildren { id, children });
    }
    ops.extend([Op::AttachRoot { id: 1 }, Op::AttachRoot { id: 2 }]);
    apply(&mut kernel, &ops);
    kernel
}

pub(super) fn random_edit(kernel: &Kernel, rng: &mut Random, next: &mut u32) -> (usize, Vec<Op>) {
    let nodes = kernel.preorder_where(&kernel.roots(), |_, _| true);
    let movable: Vec<_> =
        nodes.iter().copied().filter(|&n| kernel.node(n).unwrap().parent.is_some()).collect();
    let at = *movable.get(rng.pick(movable.len().max(1))).unwrap_or(&1);
    let node = kernel.node(at).unwrap();
    let old_parent = node.parent.unwrap_or(1);
    let create = |id, node_type| Op::CreateView { id, node_type };
    let children = |id, children| Op::SetChildren { id, children };
    let destroy = |id| Op::DestroyView { id };
    let insert = |parent, id, rng: &mut Random| {
        let mut list = kernel.node(parent).unwrap().children();
        list.retain(|&child| child != id);
        let index = rng.pick(list.len() + 1);
        list.insert(index, id);
        children(parent, list)
    };
    let edit = rng.pick(27);
    let ops = match edit {
        0 if at != 1 => {
            let subtree = reading_order(kernel, at);
            let parents: Vec<_> = nodes
                .iter()
                .copied()
                .filter(|id| {
                    !subtree.contains(id)
                        && (node.node_type == NodeType::Text
                            || kernel.node(*id).unwrap().node_type != NodeType::Text)
                })
                .collect();
            let parent = parents[rng.pick(parents.len())];
            vec![insert(parent, at, rng)]
        }
        1 if at != 1 && kernel.node(old_parent).unwrap().node_type != NodeType::Text => {
            *next += 1;
            let mut siblings = kernel.node(old_parent).unwrap().children();
            *siblings.iter_mut().find(|id| **id == at).unwrap() = *next;
            vec![
                create(*next, NodeType::View),
                children(old_parent, siblings),
                children(*next, vec![at]),
            ]
        }
        2 if at != 1 && node.node_type == NodeType::View => {
            let mut siblings = kernel.node(old_parent).unwrap().children();
            let slot = siblings.iter().position(|&id| id == at).unwrap();
            siblings.splice(slot..=slot, node.children());
            vec![children(old_parent, siblings), destroy(at)]
        }
        3 if at != 1 => vec![destroy(at)],
        4 if at != 1 => vec![
            children(at, vec![]),
            destroy(at),
            create(at, node.node_type),
            insert(old_parent, at, rng),
            children(at, node.children()),
        ],
        5 => {
            *next += 1;
            let parent = nodes[rng.pick(nodes.len())];
            let ty = if kernel.node(parent).unwrap().node_type == NodeType::Text {
                NodeType::Text
            } else {
                [NodeType::View, NodeType::Pressable, NodeType::Control][rng.pick(3)]
            };
            let mut ops = vec![create(*next, ty), insert(parent, *next, rng)];
            if ty == NodeType::Control {
                ops.push(prop(*next, PropId::Type, "radio"));
                ops.push(prop(*next, PropId::Name, RANDOM_NAMES[rng.pick(RANDOM_NAMES.len())]));
            }
            ops
        }
        6 => vec![prop(at, PropId::Name, RANDOM_NAMES[rng.pick(RANDOM_NAMES.len())])],
        7 => vec![prop(at, PropId::TabIndex, RANDOM_RANKS[rng.pick(RANDOM_RANKS.len())])],
        8 => vec![prop(
            at,
            PropId::AccessibilitySelected,
            node.props.bool(PropId::AccessibilitySelected) != Some(true),
        )],
        9 => vec![prop(at, PropId::Checked, node.props.bool(PropId::Checked) != Some(true))],
        10 => vec![prop(at, PropId::Disabled, node.props.bool(PropId::Disabled) != Some(true))],
        11 if rng.pick(2) == 0 => {
            vec![if node.style.display == Display::None { show(at) } else { display_none(at) }]
        }
        11 => {
            let mut style = StyleProps::default();
            let hidden =
                node.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible;
            style
                .set_dynamic(
                    StyleId::Visibility,
                    &StyleValue::Text(if hidden { "visible" } else { "hidden" }.into()),
                )
                .unwrap();
            vec![Op::SetStyle { id: at, patch: Box::new(style) }]
        }
        12 => vec![prop(at, PropId::Inert, node.props.bool(PropId::Inert) != Some(true))],
        13 if kernel.roots().len() > 1 => vec![destroy(kernel.roots()[1])],
        13 => {
            *next += 1;
            vec![create(*next, NodeType::View), Op::AttachRoot { id: *next }]
        }
        14 => vec![prop(at, PropId::AccessibilityRole, RANDOM_ROLES[rng.pick(RANDOM_ROLES.len())])],
        15 => vec![prop(
            at,
            PropId::AccessibilityOrientation,
            if node.props.str(PropId::AccessibilityOrientation) == Some("vertical") {
                "horizontal"
            } else {
                "vertical"
            },
        )],
        16 => vec![prop(
            at,
            PropId::AccessibilityDisabled,
            node.props.bool(PropId::AccessibilityDisabled) != Some(true),
        )],
        17 => vec![prop(at, PropId::Focusable, !node.focusable())],
        18 => vec![prop(at, PropId::Href, "/example")],
        19 => vec![prop(at, PropId::SemanticTag, ["a", "button", "nav", "main"][rng.pick(4)])],
        20 => vec![prop(at, PropId::Popover, "manual")],
        21 => {
            let mut style = StyleProps::default();
            let direction =
                if node.computed_row(StyleId::Direction, |s| s.direction) == CssDirection::Rtl {
                    "ltr"
                } else {
                    "rtl"
                };
            style.set_dynamic(StyleId::Direction, &StyleValue::Text(direction.into())).unwrap();
            vec![Op::SetStyle { id: at, patch: Box::new(style) }]
        }
        22 => vec![
            prop(at, PropId::Inert, node.props.bool(PropId::Inert) != Some(true)),
            node.props
                .bool(PropId::Inert)
                .map_or(Op::ClearProp { id: at, prop: PropId::Inert }, |old| {
                    prop(at, PropId::Inert, old)
                }),
        ],
        23 if kernel.node(22).is_some_and(|n| n.is_inline_run()) => {
            vec![prop(22, PropId::Href, "/inline"), prop(22, PropId::Focusable, true)]
        }
        23 => vec![prop(at, PropId::AccessibilityRole, "region")],
        24 if kernel.node(3).is_some_and(|p| p.props.contains(PropId::Popover)) => {
            if let Some(parent) = kernel.node(3).unwrap().parent {
                let siblings = kernel
                    .node(parent)
                    .unwrap()
                    .children()
                    .into_iter()
                    .filter(|&id| id != 3)
                    .collect();
                vec![children(parent, siblings)]
            } else {
                vec![insert(1, 3, rng)]
            }
        }
        25 if kernel
            .node(3)
            .is_some_and(|p| p.parent.is_none() && p.props.contains(PropId::Popover)) =>
        {
            let detached = kernel.node(3).unwrap();
            let at = detached.child_nodes().next().map_or(3, |node| node.id);
            vec![prop(at, PropId::TabIndex, RANDOM_RANKS[rng.pick(RANDOM_RANKS.len())])]
        }
        26 if node.node_type == NodeType::Control => {
            vec![prop(at, PropId::Type, ["radio", "checkbox", "button"][rng.pick(3)])]
        }
        _ => return random_edit(kernel, rng, next),
    };
    (edit, ops)
}

pub(super) fn queries(kernel: &Kernel, roots: &[u32]) -> Vec<Query> {
    let mut queries = vec![Query::First, Query::Last];
    for at in kernel.preorder_where(roots, |_, _| true) {
        if kernel.node(at).unwrap().is_inline_run() {
            continue;
        }
        let k = key(kernel, at);
        queries.extend([
            Query::Next(k),
            Query::Previous(k),
            Query::NextField(k),
            Query::Home(k),
            Query::End(k),
        ]);
        let radio = kernel.radio_focus_members(kernel.radio_group(at));
        for (arrow, name) in [
            (Arrow::Left, "ArrowLeft"),
            (Arrow::Right, "ArrowRight"),
            (Arrow::Up, "ArrowUp"),
            (Arrow::Down, "ArrowDown"),
        ] {
            let owner = radio
                .as_ref()
                .map(|group| group.owner)
                .or_else(|| kernel.role_step_order(at, name, None).map(|step| step.group))
                .or_else(|| kernel.role_focus_owner(at))
                .unwrap_or(at);
            let rtl = kernel.node(owner).unwrap().computed_row(StyleId::Direction, |s| s.direction)
                == CssDirection::Rtl;
            queries.push(Query::Arrow(k, arrow, if rtl { Direction::Rtl } else { Direction::Ltr }));
        }
    }
    queries
}

struct ColdGap<'a>(&'a Applied, Key, exact_scene_focus::Position);

impl Snapshot for ColdGap<'_> {
    fn scope(&self) -> Option<exact_scene_focus::Scope> {
        self.0.scope()
    }
    fn node(&self, key: Key) -> Option<exact_scene_focus::Node> {
        self.0.node(key)
    }
    fn child(&self, position: exact_scene_focus::Position) -> Option<exact_scene_focus::Child> {
        self.0.child(position)
    }
    fn ranked(&self, scope: exact_scene_focus::Scope, slot: u32) -> Option<Key> {
        self.0.ranked(scope, slot)
    }
    fn rank_position(&self, scope: exact_scene_focus::Scope, key: Key) -> Option<u32> {
        self.0.rank_position(scope, key)
    }
    fn member(&self, owner: Key, slot: u32) -> Option<Key> {
        self.0.member(owner, slot)
    }
    fn member_position(&self, owner: Key, key: Key) -> Option<u32> {
        self.0.member_position(owner, key)
    }
    fn role_member(&self, owner: Key, slot: u32) -> Option<Key> {
        self.0.role_member(owner, slot)
    }

    fn role_member_position(&self, owner: Key, key: Key) -> Option<u32> {
        self.0.role_member_position(owner, key)
    }

    fn removed_position(&self, key: Key) -> Option<exact_scene_focus::Position> {
        (key == self.1).then_some(self.2)
    }
}

fn compare_gaps(
    kernel: &Kernel,
    history: &FocusHistory,
    order: &FocusOrder<'_>,
    applied: &Applied,
    cold: &Applied,
    damaged: &[Applied],
    mut failure: impl FnMut(&'static str, String),
) -> usize {
    let mut count = 0;
    for ((id, generation), parent, successor, slot) in history.gaps() {
        let gap = u64::from(id) | (u64::from(generation) << 32);
        let position =
            exact_scene_focus::Position { parent: key(kernel, parent), slot: slot as u32 };
        let cold = ColdGap(cold, gap, position);
        for (query, backward) in [(Query::Next(gap), false), (Query::Previous(gap), true)] {
            count += 1;
            let expected = order
                .gap_offers(parent, successor, backward)
                .map(|offers| {
                    offers.into_iter().map(|id| Target::Mounted(key(kernel, id))).collect()
                })
                .map_err(|id| {
                    exact_scene_focus::ReadError::OutsideScope(if id == parent {
                        gap
                    } else {
                        key(kernel, id)
                    })
                });
            use super::widened::{expected_offers, offered, REJECTIONS};
            for reject in REJECTIONS {
                let current = offered(applied, query, reject);
                let rebuilt = offered(&cold, query, reject);
                let answer = expected_offers(&expected, reject);
                if current != rebuilt || (current.0, current.1.as_slice()) != answer {
                    failure("removal gap", format!("{query:?} at {position:?} rejects {reject}: incremental {current:?}, cold {rebuilt:?}, kernel {answer:?}"));
                }
                for delayed in damaged {
                    let partial = offered(delayed, query, reject);
                    if partial != current {
                        failure("damaged delivery at gap", format!("{query:?} rejects {reject}: partial {partial:?}, incremental {current:?}"));
                    }
                }
            }
        }
    }
    count
}

pub(super) fn retained_groups(kernel: &mut Kernel, count: u32) {
    let mut roots = kernel.node(1).unwrap().children();
    let mut ops = vec![prop(1, PropId::AccessibilityRole, "group")];
    for i in 0..count {
        let group = 1000 + 2 * i;
        let member = group + 1;
        ops.extend([
            Op::CreateView { id: group, node_type: NodeType::View },
            Op::CreateView { id: member, node_type: NodeType::Pressable },
            prop(group, PropId::AccessibilityRole, "tablist"),
            prop(member, PropId::AccessibilityRole, "tab"),
            Op::SetChildren { id: group, children: vec![member] },
        ]);
        roots.push(group);
    }
    ops.push(Op::SetChildren { id: 1, children: roots });
    apply(kernel, &ops);
}

fn scheduled_edit(kernel: &Kernel, turn: usize) -> Option<(usize, Vec<Op>)> {
    let children = || kernel.node(1).unwrap().children();
    Some(match turn {
        1 => (14, vec![prop(1, PropId::AccessibilityRole, "region")]),
        2 => (
            24,
            vec![Op::SetChildren {
                id: 1,
                children: children().into_iter().filter(|&id| id != 3).collect(),
            }],
        ),
        3 => (25, vec![prop(27, PropId::TabIndex, -1i64)]),
        4 => (24, vec![Op::SetChildren { id: 1, children: [vec![3], children()].concat() }]),
        _ => return None,
    })
}

fn random_publications(seeds: std::ops::RangeInclusive<u64>, turns: usize, retained: u32) {
    let mut first_failure = BTreeMap::new();
    let mut divergences = BTreeMap::<_, usize>::new();
    let (mut publications, mut queries) = (0, 0);
    let (mut quiet, mut quiet_queries, mut shipped_nodes) = (0, 0, 0);
    let mut corruptions = [[0; 2]; 4];
    let mut edits_seen = BTreeSet::new();
    #[cfg(debug_assertions)]
    let (mut measured_calls, mut changed_answers, mut seeded_refusals, mut first_refusal) =
        (0, 0, 0, None);
    let started = Instant::now();
    #[cfg(debug_assertions)]
    let mut produce_time = std::time::Duration::ZERO;
    for seed in seeds.clone() {
        let mut rng = Random(seed);
        let mut row_rng = Random(seed ^ 0x8d47_983b);
        let mut kernel = random_tree();
        retained_groups(&mut kernel, retained);
        let mut next = 27;
        let facts = Facts::default();
        let mut publisher = Publisher::new(7, 1).unwrap();
        let mut applied = Applied::default();
        let mut history = vec![];
        let mut former = FocusHistory::default();
        #[cfg(debug_assertions)]
        let mut old_answers = BTreeMap::new();
        for turn in 0..turns {
            let mut edits = vec![];
            #[cfg(debug_assertions)]
            let mut changed_slots = 0;
            if turn != 0 {
                let scheduled = scheduled_edit(&kernel, turn);
                let count = if scheduled.is_some() { 1 } else { 1 + rng.pick(4) };
                for _ in 0..count {
                    let (kind, ops) = scheduled
                        .clone()
                        .unwrap_or_else(|| random_edit(&kernel, &mut rng, &mut next));
                    #[cfg(debug_assertions)]
                    for op in &ops {
                        if let Op::SetChildren { id, children } = op {
                            let old =
                                kernel.node(*id).map_or_else(Vec::new, |node| node.children());
                            changed_slots += old.len().abs_diff(children.len())
                                + old.iter().zip(children).filter(|(a, b)| a != b).count();
                        }
                    }
                    edits_seen.insert(kind);
                    kernel.commit(&ops).unwrap_or_else(|error| {
                        panic!("seed {seed}, publication {turn}, edit {kind}, {ops:?}: {error:?}")
                    });
                    edits.push(
                        ops.iter()
                            .map(|op| match op {
                                Op::SetStyle { id, patch } => {
                                    format!("Style {id}: {:?}", patch.mask)
                                }
                                _ => format!("{op:?}"),
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            }
            let mut failure = |kind, details: String| {
                *divergences.entry(kind).or_default() += 1;
                first_failure.entry(kind).or_insert_with(|| {
                    let shape: Vec<_> = kernel
                        .preorder_where(&kernel.roots(), |_, _| true)
                        .into_iter()
                        .map(|id| {
                            let node = kernel.node(id).unwrap();
                            (
                                id,
                                node.parent,
                                node.props.str(PropId::AccessibilityRole),
                                node.focus_rank(),
                                node.focus_inert(),
                                node.focus_hidden(),
                                node.props.str(PropId::Name),
                                node.props.str(PropId::Type),
                                node.props.bool(PropId::Disabled),
                                node.props.bool(PropId::AccessibilityDisabled),
                                node.props.str(PropId::Href),
                            )
                        })
                        .collect();
                    format!(
                        "seed {seed}, publication {turn}, edits {edits:?}: {details}
tree {shape:?}"
                    )
                });
            };
            #[cfg(debug_assertions)]
            let produce_started = Instant::now();
            let publication = publisher.publish(&kernel, &facts).unwrap();
            #[cfg(debug_assertions)]
            {
                produce_time += produce_started.elapsed();
            }
            let published = publication.is_some();
            let mut damaged = vec![];
            if let Some(publication) = publication {
                publications += 1;
                let partials = [
                    super::widened::drop_row(&publication, |n| row_rng.pick(n)),
                    super::widened::permute_splice(&publication, |n| row_rng.pick(n)),
                    super::widened::omit_member_extension(&publication, &applied, &kernel),
                    super::widened::shift_splice(&publication, |n| row_rng.pick(n)),
                ];
                for (kind, partial) in partials.into_iter().enumerate() {
                    let Some(partial) = partial else { continue };
                    corruptions[kind][0] += 1;
                    let mut candidate = Applied::default();
                    for prior in &history {
                        candidate.apply(prior).unwrap();
                    }
                    match candidate.apply(&partial) {
                        Ok(()) => {
                            if kind >= 2 {
                                eprintln!(
                                    "accepted delivery variant {kind}, seed {seed}, turn {turn}"
                                );
                            }
                            damaged.push(candidate);
                        }
                        Err(error) => {
                            assert!(
                                error.contains("focus extension")
                                    || error.contains("focus projection"),
                                "unexpected refusal: {error}"
                            );
                            if let Err(error) = candidate.apply(&publication) {
                                failure("retry after damaged delivery", error);
                            }
                            corruptions[kind][1] += 1;
                        }
                    }
                }
                if let Err(error) = applied.apply(&publication) {
                    failure("incremental apply", error);
                    break;
                }
                publisher.acknowledge(&ack(&publication)).unwrap();
                history.push(publication);
            } else {
                quiet += 1;
            }
            let before_queries = queries;
            let mut cold = Applied::default();
            let mut cold_publisher = Publisher::new(7, 1).unwrap();
            let complete = cold_publisher.publish(&kernel, &facts).unwrap().unwrap();
            #[cfg(debug_assertions)]
            {
                cold_publisher.acknowledge(&ack(&complete)).unwrap();
                let answers = super::widened::owner_answers(&kernel);
                let changed = answers
                    .iter()
                    .filter(|(key, value)| old_answers.get(*key) != Some(*value))
                    .count()
                    + old_answers.keys().filter(|key| !answers.contains_key(*key)).count();
                let operations = if turn == 0 {
                    kernel.preorder_where(&kernel.roots(), |_, _| true).len()
                } else {
                    edits.iter().map(Vec::len).sum()
                };
                let calls = publisher.group_kernel_calls();
                if let Err(error) =
                    super::widened::check_owner_calls(calls, changed, operations, changed_slots)
                {
                    failure("owner query cost", error);
                }
                if turn != 0 {
                    measured_calls += calls;
                    changed_answers += changed;
                    if turn == 1 && !(calls == 0 && changed == 0) {
                        failure(
                            "neutral root owner queries",
                            format!("{calls} calls, {changed} changed answers"),
                        );
                    }
                    // A whole producer asks every owner for the same settled tree.
                    let all_owners = cold_publisher.group_kernel_calls();
                    if let Err(error) = super::widened::check_owner_calls(
                        all_owners,
                        changed,
                        operations,
                        changed_slots,
                    ) {
                        seeded_refusals += 1;
                        first_refusal.get_or_insert(error);
                    }
                }
                old_answers = answers;
            }
            if let Err(error) = cold.apply(&complete) {
                failure("cold apply", error);
                break;
            }
            let scope = cold.scope().expect("the permanent active root is mounted");
            let root = scope.root as u32;
            let order = kernel.focus_order(root, &[]);
            former.publish(&kernel, root);
            for at in (1..=next).chain(1000..1000 + 2 * retained) {
                if kernel.node(at).is_some() {
                    shipped_nodes += 1;
                    super::widened::compare_shipped(
                        &kernel,
                        at,
                        &super::widened::AXES,
                        &mut failure,
                    );
                }
            }
            for query in self::queries(&kernel, &kernel.roots()) {
                queries += 1;
                super::widened::compare_query(
                    &kernel,
                    &order,
                    &applied,
                    &cold,
                    &damaged,
                    query,
                    &mut failure,
                );
            }
            queries +=
                compare_gaps(&kernel, &former, &order, &applied, &cold, &damaged, &mut failure);
            if !published {
                quiet_queries += queries - before_queries;
            }
        }
    }
    let seed_count = seeds.count();
    eprintln!("{seed_count} seeds, {publications} publications and {} queries, {quiet} quiet batches and {quiet_queries} queries, {shipped_nodes} shipped node comparisons, attempted/refused {corruptions:?} for dropped rows, permuted splices, omitted extensions and shifted splices, {} edit kinds, divergences {divergences:?}; {:?}", queries - quiet_queries, edits_seen.len(), started.elapsed());
    for (kind, failure) in first_failure {
        eprintln!("{kind}: {failure}");
    }
    #[cfg(debug_assertions)]
    {
        eprintln!("{retained} retained groups, owner work: {measured_calls} calls, {changed_answers} changed answers; {seeded_refusals} full-producer refusals, first {first_refusal:?}; {produce_time:?} publish time, {:?} total", started.elapsed());
        if retained > 4 {
            assert!(
                seeded_refusals > 0,
                "the random bound accepts a producer that asks every owner"
            );
        }
    }
    assert!(divergences.is_empty(), "{divergences:?}");
    assert_eq!(publications + quiet, seed_count * turns);
    assert!(publications * 5 >= seed_count * turns * 4, "too few revisions published");
    if seed_count >= 4 {
        assert_eq!(edits_seen.len(), 27, "every edit kind appeared in an accepted publication");
        for [attempted, refused] in corruptions {
            assert!(attempted > 0 && refused > 0, "a delivery corruption went untested");
        }
    }
    assert!(queries >= 64 * publications, "too few mounted queries");
}

#[test]
fn seeded_structural_focus_publications_agree() {
    random_publications(1..=1, 8, 0);
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "development counts at the larger retained tree size"]
fn random_owner_work_stays_bounded_with_more_retained_groups() {
    random_publications(1..=1, 9, 64);
}

#[test]
#[ignore = "release census of random structural focus publications"]
fn random_structural_focus_publications_agree() {
    random_publications(1..=1280, 32, 0);
}

#[test]
fn native_radio_arrows_join_roots_and_open_popovers_with_a_hidden_checked_peer() {
    let mut kernel = random_tree();
    let mut hidden = StyleProps::default();
    hidden.set_dynamic(StyleId::Visibility, &StyleValue::Text("hidden".into())).unwrap();
    let facts = Facts::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    for ops in [
        vec![],
        vec![prop(12, PropId::Checked, true), Op::SetStyle { id: 12, patch: Box::new(hidden) }],
    ] {
        apply(&mut kernel, &ops);
        let publication = publisher.publish(&kernel, &facts).unwrap().unwrap();
        applied.apply(&publication).unwrap();
        publisher.acknowledge(&ack(&publication)).unwrap();
        for radio in kernel.radio_group(11) {
            for arrow in [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down] {
                expect_radio(
                    &applied,
                    &kernel,
                    radio,
                    Query::Arrow(key(&kernel, radio), arrow, Direction::Ltr),
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn a_former_position_follows_later_removals_of_a_successor_and_its_parent() {
    let mut kernel = Kernel::with_monospace();
    let mut ops = (1..=8)
        .map(|id| Op::CreateView {
            id,
            node_type: if id <= 2 { NodeType::View } else { NodeType::Pressable },
        })
        .collect::<Vec<_>>();
    ops.extend([
        Op::SetChildren { id: 1, children: vec![2, 8] },
        Op::SetChildren { id: 2, children: vec![3, 4, 5, 6, 7] },
        Op::AttachRoot { id: 1 },
    ]);
    apply(&mut kernel, &ops);
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let mut history = FocusHistory::default();
    let facts = Facts::default();
    let former = key(&kernel, 4);
    for removed in [None, Some(4), Some(3), Some(5), Some(2)] {
        if let Some(id) = removed {
            apply(&mut kernel, &[Op::DestroyView { id }]);
        }
        let publication = publisher.publish(&kernel, &facts).unwrap().unwrap();
        applied.apply(&publication).unwrap();
        publisher.acknowledge(&ack(&publication)).unwrap();
        history.publish(&kernel, 1);
        let mut cold = Applied::default();
        cold.apply(&first(&kernel, &facts)).unwrap();
        let order = kernel.focus_order(1, &[]);
        let count = compare_gaps(&kernel, &history, &order, &applied, &cold, &[], |_, detail| {
            panic!("{detail}");
        });
        if removed.is_some() {
            assert!(count > 0, "the former position remains readable");
        }
        if removed == Some(5) {
            let correct = find(&applied, Query::Next(former), |_| true);
            assert_eq!(correct, Ok(Some(Target::Mounted(key(&kernel, 6)))));
            let shifted = ColdGap(
                &cold,
                former,
                exact_scene_focus::Position { parent: key(&kernel, 2), slot: 1 },
            );
            let seed = find(&shifted, Query::Next(former), |_| true);
            assert_eq!(seed, Ok(Some(Target::Mounted(key(&kernel, 7)))));
            eprintln!("stale former slot: {seed:?} instead of {correct:?}");
        }
    }
    assert_eq!(
        find(&applied, Query::Next(former), |_| true),
        Ok(Some(Target::Mounted(key(&kernel, 8))))
    );
    applied.accepted_focus();
    history.accepted_focus();
    assert!(history.gaps().next().is_none());
    assert_eq!(
        find(&applied, Query::Next(former), |_| true),
        Err(exact_scene_focus::ReadError::MissingNode(former))
    );
}

#[test]
fn losing_the_destination_row_cannot_leave_a_member_in_its_former_outer_group() {
    let mut kernel = random_tree();
    apply(
        &mut kernel,
        &[
            prop(4, PropId::AccessibilityRole, "tablist"),
            prop(18, PropId::AccessibilityRole, "tab"),
        ],
    );
    let facts = Facts::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let before = publisher.publish(&kernel, &facts).unwrap().unwrap();
    publisher.acknowledge(&ack(&before)).unwrap();
    let mut applied = Applied::default();
    applied.apply(&before).unwrap();
    let tab = key(&kernel, 18);
    let outer = key(&kernel, 4);
    let inner = key(&kernel, 5);
    assert_eq!(applied.node(tab).unwrap().member_of, Some(outer));
    apply(&mut kernel, &[Op::SetChildren { id: 5, children: vec![15, 16, 18] }]);
    let publication = publisher.publish(&kernel, &facts).unwrap().unwrap();
    let rows: Vec<_> = rows(&publication.focus).collect();
    assert_eq!(rows.len(), 2);
    let mut partial = publication.clone();
    partial.focus.truncate(8);
    let source = rows.iter().find(|row| row[8..16] == outer.to_le_bytes()).unwrap();
    partial.focus.extend(*source);
    partial.focus[4..8].copy_from_slice(&(source.len() as u32).to_le_bytes());
    let refusal = applied.apply(&partial).unwrap_err();
    assert!(refusal.contains("differs from the declared extent"), "{refusal}");
    assert_eq!(applied.node(tab).unwrap().member_of, Some(outer));
    applied.apply(&publication).unwrap();
    assert_eq!(kernel.role_focus_owner(18), Some(5));
    assert_eq!(applied.node(tab).unwrap().member_of, Some(inner));
}
