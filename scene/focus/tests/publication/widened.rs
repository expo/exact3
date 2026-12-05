use super::{generated::kernel_query, shipped::Shipped, *};

const KEYS: [&str; 9] =
    ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "Tab", "Shift+Tab", "Enter"];
pub(super) const AXES: [Option<RoleAxis>; 4] =
    [None, Some(RoleAxis::Both), Some(RoleAxis::Horizontal), Some(RoleAxis::Vertical)];
pub(super) const REJECTIONS: [usize; 4] = [0, 1, 2, usize::MAX];

fn step(step: RoleStep) -> (u32, &'static str, Vec<u32>, bool) {
    (step.group, step.role, step.order, step.press)
}

fn stop(stop: RoleStop) -> (u32, &'static str, Vec<u32>, bool) {
    (stop.group, stop.role, stop.order, stop.held)
}

fn reject<T>(count: usize, offered: &mut Vec<T>) -> impl FnMut(T) -> bool + '_ {
    move |target| {
        offered.push(target);
        offered.len() > count
    }
}

type Landing = Result<Option<Target>, exact_scene_focus::ReadError>;

pub(super) fn offered(
    snapshot: &impl Snapshot,
    query: Query,
    rejection_count: usize,
) -> (Landing, Vec<Target>) {
    let mut targets = vec![];
    let answer = find(snapshot, query, reject(rejection_count, &mut targets));
    (answer, targets)
}

pub(super) fn expected_offers(
    expected: &Result<Vec<Target>, exact_scene_focus::ReadError>,
    rejection_count: usize,
) -> (Landing, &[Target]) {
    match expected {
        Ok(targets) => (
            Ok(targets.get(rejection_count).copied()),
            &targets[..targets.len().min(rejection_count.saturating_add(1))],
        ),
        Err(error) => (Err(*error), &[]),
    }
}

pub(super) fn compare_shipped(
    kernel: &Kernel,
    at: u32,
    axes: &[Option<RoleAxis>],
    mut failure: impl FnMut(&'static str, String),
) {
    let reference = Shipped(kernel);
    let actual = kernel.radio_group(at);
    let expected = reference.radio_group(at);
    if actual != expected {
        failure("shipped radio_group", format!("{at}: {actual:?} != {expected:?}"));
    }
    for forward in [true, false] {
        let actual = kernel.radio_step(at, forward);
        let expected = reference.radio_step(at, forward);
        if actual != expected {
            failure("shipped radio_step", format!("{at} {forward}: {actual:?} != {expected:?}"));
        }
    }
    let actual = kernel.radio_value(at);
    let expected = reference.radio_value(at);
    if actual != expected {
        failure("shipped radio_value", format!("{at}: {actual:?} != {expected:?}"));
    }

    if let Some(row) = ROLE_KEYS
        .iter()
        .find(|row| kernel.node(at).unwrap().props.str(PropId::AccessibilityRole) == Some(row.role))
    {
        let actual = kernel.role_focus_members(at, &mut || {}).map(|group| group.members);
        let expected = Some(reference.role_members(at, row));
        if actual != expected {
            failure("role member lookup", format!("{at}: {actual:?} != {expected:?}"));
        }
    }

    for name in KEYS {
        for &axis in axes {
            let actual = kernel.role_step_order(at, name, axis).map(step);
            let expected = reference.role_step_order(at, name, axis).map(step);
            if actual != expected {
                failure(
                    "shipped role_step_order",
                    format!("{at} {name} {axis:?}: {actual:?} != {expected:?}"),
                );
            }
            if axis.is_none() || actual.is_some() || expected.is_some() {
                for count in REJECTIONS {
                    let (mut a, mut b) = (vec![], vec![]);
                    let actual = kernel.role_step(at, name, axis, reject(count, &mut a));
                    let expected = reference.role_step(at, name, axis, reject(count, &mut b));
                    if (actual, &a) != (expected, &b) {
                        failure("shipped role_step", format!(
                            "{at} {name} {axis:?} rejects {count}: {actual:?}, {a:?} != {expected:?}, {b:?}"
                        ));
                    }
                }
            }
        }
    }

    // A focused node outside the members is equivalent to no focused node.
    // Exercise every member as the focused node, including held negative ranks.
    let members = reference
        .role_group(at, true)
        .or_else(|| reference.role_group(at, false))
        .map_or_else(Vec::new, |(owner, row)| reference.role_members(owner, row));
    for focused in [None, Some(0)].into_iter().chain(members.into_iter().map(Some)) {
        let actual = kernel.role_tab_order(at, focused).map(stop);
        let expected = reference.role_tab_order(at, focused).map(stop);
        if actual != expected {
            failure(
                "shipped role_tab_order",
                format!("{at} {focused:?}: {actual:?} != {expected:?}"),
            );
        }
        for count in REJECTIONS {
            let (mut a, mut b) = (vec![], vec![]);
            let actual = kernel.role_tab_stop(at, focused, reject(count, &mut a));
            let expected = reference.role_tab_stop(at, focused, reject(count, &mut b));
            if (actual, &a) != (expected, &b) {
                failure(
                    "shipped role_tab_stop",
                    format!(
                    "{at} {focused:?} rejects {count}: {actual:?}, {a:?} != {expected:?}, {b:?}"
                ),
                );
            }
        }
    }
}

pub(super) fn compare_query(
    kernel: &Kernel,
    order: &FocusOrder<'_>,
    applied: &Applied,
    cold: &Applied,
    damaged: &[Applied],
    query: Query,
    mut failure: impl FnMut(&'static str, String),
) {
    let request = kernel_query(query);
    let mut expected = order
        .offers(request)
        .map(|offers| {
            offers.into_iter().map(|id| Target::Mounted(key(kernel, id))).collect::<Vec<_>>()
        })
        .map_err(|id| exact_scene_focus::ReadError::OutsideScope(key(kernel, id)));
    if let (FocusQuery::Key(at, name), Ok(offers)) = (request, &expected) {
        let node = kernel.node(at).unwrap();
        let radio = ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio);
        let mut unsupported = None;
        let shipped = if radio {
            let forward = match query {
                Query::Arrow(_, Arrow::Right, direction) => Some(direction == Direction::Ltr),
                Query::Arrow(_, Arrow::Left, direction) => Some(direction == Direction::Rtl),
                Query::Arrow(_, Arrow::Up, _) => Some(false),
                Query::Arrow(_, Arrow::Down, _) => Some(true),
                _ => None,
            };
            Some(forward.and_then(|forward| kernel.radio_step(at, forward)).into_iter().collect())
        } else {
            kernel
                .role_step_order(at, name, None)
                .map(|step| {
                    let reference = Shipped(kernel);
                    let row = ROLE_KEYS.iter().find(|row| row.role == step.role).unwrap();
                    let mut owner = Some(step.group);
                    while let Some(id) = owner {
                        let node = kernel.node(id).unwrap();
                        if node.focus_inert() {
                            return (None, step.order);
                        }
                        owner = node.parent;
                    }
                    if reference
                        .role_members(step.group, row)
                        .into_iter()
                        .any(|id| kernel.node(id).unwrap().is_inline_run())
                    {
                        return (Some(step.group), step.order);
                    }
                    (None, step.order)
                })
                .map(|(owner, order)| {
                    unsupported = owner;
                    order
                })
        };
        if let Some(shipped) = shipped {
            let ids: Vec<_> = offers
                .iter()
                .map(|target| match target {
                    Target::Mounted(key) => *key as u32,
                    _ => unreachable!("generated trees are mounted"),
                })
                .collect();
            if ids != shipped {
                failure("focus_order vs shipped", format!("{query:?}: {ids:?} != {shipped:?}"));
            }
        }
        if let Some(owner) = unsupported {
            expected = Err(exact_scene_focus::ReadError::Unprojected(key(kernel, owner)));
        }
    }
    for count in REJECTIONS {
        let current = offered(applied, query, count);
        let rebuilt = offered(cold, query, count);
        let answer = expected_offers(&expected, count);
        if current != rebuilt {
            failure(
                "incremental query",
                format!("{query:?} rejects {count}: incremental {current:?}, cold {rebuilt:?}"),
            );
        }
        if (current.0, current.1.as_slice()) != answer {
            failure(
                "reader vs focus_order",
                format!("{query:?} rejects {count}: incremental {current:?}, kernel {answer:?}"),
            );
        }
        for damaged in damaged {
            let partial = offered(damaged, query, count);
            if (partial.0, partial.1.as_slice()) != answer {
                failure(
                    "damaged delivery",
                    format!("{query:?} rejects {count}: partial {partial:?}, kernel {answer:?}"),
                );
            }
        }
    }
}

pub(super) fn drop_row(
    publication: &Publication,
    pick: impl FnOnce(usize) -> usize,
) -> Option<Publication> {
    let rows: Vec<_> = super::generated::rows(&publication.focus).collect();
    if rows.is_empty() {
        return None;
    }
    let mut partial = publication.clone();
    let removed = pick(rows.len());
    partial.focus.truncate(8);
    for (i, row) in rows.into_iter().enumerate() {
        if i != removed {
            partial.focus.extend_from_slice(row);
        }
    }
    let len = (partial.focus.len() - 8) as u32;
    partial.focus[4..8].copy_from_slice(&len.to_le_bytes());
    if len == 0 {
        partial.focus.clear();
    }
    Some(partial)
}

pub(super) fn permute_splice(
    publication: &Publication,
    pick: impl FnOnce(usize) -> usize,
) -> Option<Publication> {
    let mut offset = 8;
    let mut splices = vec![];
    for row in super::generated::rows(&publication.focus) {
        if row[0] == 2 && row.len() >= 48 {
            splices.push(offset + 32);
        }
        offset += row.len();
    }
    if splices.is_empty() {
        return None;
    }
    let at = splices[pick(splices.len())];
    let mut result = publication.clone();
    result.focus[at..at + 16].rotate_left(8);
    Some(result)
}

pub(super) fn omit_member_extension(
    publication: &Publication,
    applied: &Applied,
    kernel: &Kernel,
) -> Option<Publication> {
    if publication.scene.header.whole != 0 {
        return None;
    }
    let mut rows = super::generated::rows(&publication.focus);
    let row = rows.next()?;
    if rows.next().is_some() || row[0] != 2 || row.len() < 40 {
        return None;
    }
    let owner = Key::from_le_bytes(row[8..16].try_into().unwrap());
    let node = kernel.node(owner as u32)?;
    if !matches!(node.props.str(PropId::AccessibilityRole), Some("tablist" | "radiogroup")) {
        return None;
    }
    let owner_row = publication.scene.nodes.iter().find(|node| node.key() == owner)?;
    let start = owner_row.children_offset as usize;
    let children = &publication.scene.children[start..start + owner_row.children_count as usize];
    let group = applied.node(owner)?.role_composite.or(applied.node(owner)?.composite)?;
    let current: Vec<_> = children.iter().map(|&id| key(kernel, id)).collect();
    let retained: Vec<_> = (0..group.len)
        .filter_map(|slot| applied.role_member(owner, slot))
        .filter(|member| current.contains(member))
        .collect();
    let reordered = !current.iter().filter(|member| retained.contains(member)).eq(&retained);
    let added =
        kernel.role_focus_members(owner as u32, &mut || {})?.members.into_iter().any(|member| {
            let node = kernel.node(member).unwrap();
            children.contains(&member)
                && applied.role_member_position(owner, key(kernel, member)).is_none()
                && node.focusable()
                && !node.focus_hidden()
                && !node.focus_inert()
                && node.props.bool(PropId::Disabled) != Some(true)
                && node.props.bool(PropId::AccessibilityDisabled) != Some(true)
        });
    if !reordered && !added {
        return None;
    }
    let mut result = publication.clone();
    result.focus.clear();
    result.focus_extent = 0;
    Some(result)
}

pub(super) fn shift_splice(
    publication: &Publication,
    pick: impl FnOnce(usize) -> usize,
) -> Option<Publication> {
    if publication.scene.header.whole != 0 {
        return None;
    }
    let mut offset = 8;
    let mut splices = vec![];
    for row in super::generated::rows(&publication.focus) {
        if row[0] == 2 && row.len() >= 48 {
            let removed = u32::from_le_bytes(row[28..32].try_into().unwrap());
            if removed >= 2 {
                splices.push((offset, row.len(), removed));
            }
        }
        offset += row.len();
    }
    if splices.is_empty() {
        return None;
    }
    let (at, len, removed) = splices[pick(splices.len())];
    let mut result = publication.clone();
    let start = u32::from_le_bytes(result.focus[at + 24..at + 28].try_into().unwrap());
    result.focus[at + 24..at + 28].copy_from_slice(&(start + 1).to_le_bytes());
    result.focus[at + 28..at + 32].copy_from_slice(&(removed - 1).to_le_bytes());
    result.focus.drain(at + 32..at + 40);
    result.focus[at + 4..at + 8].copy_from_slice(&((len - 24) as u32).to_le_bytes());
    let extent = result.focus.len();
    result.focus[4..8].copy_from_slice(&((extent - 8) as u32).to_le_bytes());
    result.focus_extent = extent;
    Some(result)
}

#[test]
fn seeded_swapped_splice_is_refused_before_the_old_order_changes() {
    let mut runner = boot(concat!(
        "component App\n  view\n    row role=\"tablist\" testId=\"tabs\"\n",
        "      button \"A\" role=\"tab\" testId=\"a\"\n",
        "      button \"B\" role=\"tab\" testId=\"b\"\n",
    ));
    let tabs = id(runner.kernel(), "tabs");
    let a = id(runner.kernel(), "a");
    let b = id(runner.kernel(), "b");
    let a_key = key(runner.kernel(), a);
    let b_key = key(runner.kernel(), b);
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let facts = Facts::default();
    let before = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    applied.apply(&before).unwrap();
    publisher.acknowledge(&ack(&before)).unwrap();
    super::regressions::apply(
        runner.kernel_mut(),
        &[Op::SetChildren { id: tabs, children: vec![b, a] }],
    );
    let update = publisher.publish(runner.kernel(), &facts).unwrap().unwrap();
    let permuted = permute_splice(&update, |_| 0).expect("the replacement inserts both keys");
    let query = Query::Home(b_key);
    let prior = find(&applied, query, |_| true);
    assert_eq!(prior, Ok(Some(Target::Mounted(a_key))));
    let refusal = applied.apply(&permuted);
    eprintln!("permuted splice: {refusal:?}");
    assert!(matches!(refusal, Err(reason) if reason.contains("base scene order")));
    assert_eq!(find(&applied, query, |_| true), prior);
    applied.apply(&update).unwrap();
    assert_eq!(find(&applied, query, |_| true), Ok(Some(Target::Mounted(b_key))));
}

#[cfg(debug_assertions)]
#[derive(PartialEq, Eq)]
pub(super) struct OwnerAnswer {
    policy: FocusPolicy,
    members: Vec<Key>,
    preferred: Vec<Key>,
    authored: Option<Key>,
    structural: bool,
}

#[cfg(debug_assertions)]
pub(super) fn owner_answers(
    kernel: &Kernel,
) -> std::collections::BTreeMap<(Key, bool), OwnerAnswer> {
    let mut answers = std::collections::BTreeMap::new();
    let mut visited = std::collections::BTreeSet::new();
    let mut record = |group: FocusMembers, peer| {
        let mounted = |id| key(kernel, id);
        answers.insert(
            (mounted(group.owner), peer),
            OwnerAnswer {
                policy: group.policy,
                members: group.members.into_iter().map(mounted).collect(),
                preferred: group.preferred.into_iter().map(mounted).collect(),
                authored: group.authored.map(mounted),
                structural: group.structural,
            },
        );
    };
    for id in kernel.preorder_where(&kernel.roots(), |_, _| true) {
        if let Some(group) = kernel.role_focus_members(id, &mut || {}) {
            record(group, false);
        }
        if visited.insert(id) {
            let peers = Shipped(kernel).radio_group(id);
            visited.extend(&peers);
            if let Some(group) = kernel.radio_focus_members(peers) {
                record(group, true);
            }
        }
    }
    answers
}

#[cfg(debug_assertions)]
pub(super) fn check_owner_calls(
    calls: usize,
    changed: usize,
    operations: usize,
    changed_slots: usize,
) -> Result<(), String> {
    // A property can affect its old and new roles and its old and new radio name.
    // A replaced child list also changes each slot with a different child.
    let allowance = 4 * operations + changed_slots;
    if calls > changed + allowance {
        return Err(format!(
            "owner queries {calls} exceed {changed} changed answers + {allowance} input allowance"
        ));
    }
    Ok(())
}

#[test]
fn inline_member_makes_the_composite_unavailable_until_it_leaves() {
    use exact_scene_focus::ReadError;
    let mut kernel = Kernel::with_monospace();
    let apply = super::regressions::apply;
    apply(
        &mut kernel,
        &[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::CreateView { id: 2, node_type: NodeType::Pressable },
            Op::CreateView { id: 3, node_type: NodeType::Text },
            Op::CreateView { id: 4, node_type: NodeType::Text },
            prop(1, PropId::AccessibilityRole, "menu"),
            prop(4, PropId::Text, "Inline"),
            Op::SetChildren { id: 3, children: vec![4] },
            Op::SetChildren { id: 1, children: vec![2, 3] },
            Op::AttachRoot { id: 1 },
        ],
    );
    let query = Query::Arrow(key(&kernel, 2), Arrow::Down, Direction::Ltr);
    let owner = key(&kernel, 1);
    let wanted = Err(ReadError::Unprojected(owner));
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let facts = Facts::default();
    let before = publisher.publish(&kernel, &facts).unwrap().unwrap();
    applied.apply(&before).unwrap();
    publisher.acknowledge(&ack(&before)).unwrap();
    assert_eq!(find(&applied, query, |_| true), Ok(None));

    apply(&mut kernel, &[prop(4, PropId::Href, "/inline"), prop(4, PropId::Focusable, true)]);
    assert_eq!(Shipped(&kernel).role_step_order(2, "ArrowDown", None).unwrap().order, [4]);
    assert_eq!(kernel.focus_order(1, &[]).offers(FocusQuery::Key(2, "ArrowDown")), Ok(vec![4]));
    let changed = publisher.publish(&kernel, &facts).unwrap().unwrap();
    let whole = first(&kernel, &facts);
    let mut cold = Applied::default();
    cold.apply(&whole).unwrap();
    assert_eq!(find(&cold, query, |_| true), wanted);

    let mut seed = changed.clone();
    let mut offset = 8;
    let mut found = 0;
    for row in super::generated::rows(&changed.focus) {
        if row[0] == 2 && row[8..16] == owner.to_le_bytes() {
            let kind = u32::from_le_bytes(row[..4].try_into().unwrap());
            const UNPROJECTED: u32 = 1 << 19;
            assert_ne!(kind & UNPROJECTED, 0);
            seed.focus[offset..offset + 4].copy_from_slice(&(kind & !UNPROJECTED).to_le_bytes());
            found += 1;
        }
        offset += row.len();
    }
    assert_eq!(found, 1);
    let mut damaged = Applied::default();
    damaged.apply(&before).unwrap();
    damaged.apply(&seed).unwrap();
    let wrong = find(&damaged, query, |_| true);
    eprintln!("unmarked inline member: {wrong:?}, expected {wanted:?}");
    assert_eq!(wrong, Ok(None));

    applied.apply(&changed).unwrap();
    publisher.acknowledge(&ack(&changed)).unwrap();
    assert_eq!(find(&applied, query, |_| true), wanted);
    apply(&mut kernel, &[Op::DestroyView { id: 4 }]);
    let repaired = publisher.publish(&kernel, &facts).unwrap().unwrap();
    applied.apply(&repaired).unwrap();
    assert_eq!(find(&applied, query, |_| true), Ok(None));
}

#[test]
fn negative_role_members_take_arrows_but_never_sequential_entry() {
    let runner = boot(concat!(
        "component App\n  view\n    column role=\"menu\"\n",
        "      button \"A\" role=\"menuitem\" testId=\"a\"\n",
        "      button \"B\" role=\"menuitem\" tabindex=-1 testId=\"b\"\n",
        "      button \"C\" role=\"menuitem\" testId=\"c\"\n",
        "      button \"D\" role=\"menuitem\" aria-disabled=true\n",
    ));
    let kernel = runner.kernel();
    let (a, b, c) = (id(kernel, "a"), id(kernel, "b"), id(kernel, "c"));
    let order = kernel.focus_order(kernel.roots()[0], &[]);
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    for (query, name, expected) in [
        (Query::Arrow(key(kernel, a), Arrow::Down, Direction::Ltr), "ArrowDown", vec![b, c]),
        (Query::Home(key(kernel, a)), "Home", vec![a, b, c]),
        (Query::End(key(kernel, a)), "End", vec![c, b, a]),
    ] {
        assert_eq!(Shipped(kernel).role_step_order(a, name, None).unwrap().order, expected);
        assert_eq!(order.offers(FocusQuery::Key(a, name)), Ok(expected.clone()));
        compare_query(kernel, &order, &applied, &applied, &[], query, |column, details| {
            panic!("{column}: {details}")
        });
    }
    assert!(!order.offers(FocusQuery::First).unwrap().contains(&b));
}

#[test]
fn one_native_radio_offer_exhausts_the_arrow_after_refusal() {
    let runner = boot(concat!(
        "component App\n  view\n    column\n",
        "      input type=\"radio\" name=\"group\" aria-label=\"A\" testId=\"a\"\n",
        "      input type=\"radio\" name=\"group\" aria-label=\"B\" testId=\"b\"\n",
        "      input type=\"radio\" name=\"group\" aria-label=\"C\" testId=\"c\"\n",
    ));
    let kernel = runner.kernel();
    let (a, b, c) = (id(kernel, "a"), id(kernel, "b"), id(kernel, "c"));
    assert_eq!(Shipped(kernel).radio_step(a, true), Some(b));
    let order = kernel.focus_order(kernel.roots()[0], &[]);
    let query = Query::Arrow(key(kernel, a), Arrow::Right, Direction::Ltr);
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts::default())).unwrap();
    let mut offered = vec![];
    let answer = find(&applied, query, |target| {
        offered.push(target);
        target == Target::Mounted(key(kernel, c))
    });
    assert_eq!(answer, Ok(None));
    assert_eq!(offered, [Target::Mounted(key(kernel, b))]);
    compare_query(kernel, &order, &applied, &applied, &[], query, |column, details| {
        panic!("{column}: {details}")
    });
}

#[test]
fn a_radio_can_carry_both_its_name_order_and_its_child_role_order() {
    use NodeType::{Control, Pressable, View};
    let mut kernel = Kernel::with_monospace();
    let apply = super::regressions::apply;
    apply(
        &mut kernel,
        &[
            Op::CreateView { id: 1, node_type: View },
            Op::CreateView { id: 2, node_type: Control },
            Op::CreateView { id: 3, node_type: Control },
            Op::CreateView { id: 4, node_type: Pressable },
            Op::CreateView { id: 5, node_type: Pressable },
            prop(2, PropId::Type, "radio"),
            prop(3, PropId::Type, "radio"),
            prop(2, PropId::Name, "peer"),
            prop(3, PropId::Name, "peer"),
            prop(2, PropId::AccessibilityRole, "tablist"),
            prop(2, PropId::TabIndex, 2i64),
            prop(4, PropId::AccessibilityRole, "tab"),
            prop(5, PropId::AccessibilityRole, "tab"),
            Op::SetChildren { id: 1, children: vec![2] },
            Op::SetChildren { id: 2, children: vec![4, 3, 5] },
            Op::AttachRoot { id: 1 },
        ],
    );
    let child = Query::Arrow(key(&kernel, 4), Arrow::Right, Direction::Ltr);
    let peer = Query::Arrow(key(&kernel, 2), Arrow::Right, Direction::Ltr);
    let facts = Facts::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    for (edits, peer_target) in [
        (vec![], Some(3)),
        (vec![prop(3, PropId::Name, "other")], None),
        (vec![prop(3, PropId::Name, "peer")], Some(3)),
    ] {
        if !edits.is_empty() {
            apply(&mut kernel, &edits);
        }
        let complete = publisher.publish(&kernel, &facts).unwrap().unwrap();
        applied.apply(&complete).unwrap();
        publisher.acknowledge(&ack(&complete)).unwrap();
        let mut cold = Applied::default();
        cold.apply(&first(&kernel, &facts)).unwrap();
        let order = kernel.focus_order(1, &[]);
        assert_eq!(kernel.role_step_order(4, "ArrowRight", None).unwrap().order, [5]);
        assert_eq!(kernel.radio_step(2, true), peer_target);
        let carrier = key(&kernel, 2);
        let scope = applied.scope().unwrap();
        assert_eq!(applied.rank_position(scope, carrier), Some(0));
        for query in [child, peer, Query::Next(carrier), Query::Next(key(&kernel, 3))] {
            compare_query(&kernel, &order, &applied, &cold, &[], query, |column, details| {
                panic!("{column}: {details}")
            });
        }
    }
}
