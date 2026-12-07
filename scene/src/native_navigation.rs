//! Link destinations, native bar intent and viewport policy are scene facts.
use crate::walk::{row, Sink};
use crate::*;
use exact_kernel::{Kernel, NodeRef, PropId};
pub(crate) fn route_pushed(key: u64, facts: &Facts) -> bool {
    facts.visits.iter().position(|(v, _)| *v == key).is_some_and(|order| {
        facts.presented.map_or(order > 0, |selection| !selection.roots.contains(&key))
    })
}

pub(crate) fn record<S: Sink>(
    kernel: &Kernel,
    n: &NodeRef<'_>,
    facts: &Facts,
    sink: &mut S,
) -> Refusal {
    if let Some(href) = n.props.link() {
        let external = !href.starts_with('/') || href.starts_with("//");
        if external
            && !href.split_once(':').is_some_and(|(scheme, _)| {
                !scheme.is_empty()
                    && scheme.chars().enumerate().all(|(i, c)| {
                        c.is_ascii_alphabetic()
                            || (i > 0 && (c.is_ascii_digit() || "+-.".contains(c)))
                    })
            })
        {
            return Err(format!("href `{href}` needs an absolute app path or URL; write a path starting / or include the URL scheme"));
        }
        row(sink, Href::new(n.id, external.into()), || href.into())?;
    }
    if let Some(raw) = n.props.str(PropId::Dataset).filter(|s| s.contains("\"exact-gesture\"")) {
        if let Some(spec) = serde_json::from_str::<serde_json::Value>(raw)
            .ok()
            .and_then(|v| v.get("exact-gesture")?.as_str().map(str::to_owned))
        {
            use exact_kernel::{Dimension, StyleId};
            let s = n.style;
            let mut mask = 0u32;
            if s.mask.has(StyleId::Translate) {
                mask |= 1 << 0;
            }
            if s.mask.has(StyleId::Scale) {
                mask |= 1 << 1;
            }
            if s.mask.has(StyleId::Rotate) {
                mask |= 1 << 2;
            }
            if s.mask.has(StyleId::Opacity) {
                mask |= 1 << 3;
            }
            let height = if s.mask.has(StyleId::Height) {
                if let Dimension::Points(h) = s.height {
                    mask |= 1 << 4;
                    h
                } else {
                    0.0
                }
            } else {
                0.0
            };
            row(
                sink,
                Gesture::new(
                    n.id,
                    mask,
                    s.translate.x,
                    s.translate.y,
                    s.scale,
                    s.rotate,
                    s.opacity,
                    height,
                ),
                || spec,
            )?;
        }
    }
    record_reorder(kernel, n, sink)?;
    if let Some(value) = n.props.str(PropId::ViewportFit) {
        let cover = match value {
            "cover" => 1,
            "auto" | "contain" => 0,
            other => {
                return Err(format!(
                    "viewport-fit `{other}` is unknown; use auto, contain or cover"
                ))
            }
        };
        row(sink, ViewportFit::new(n.id, cover), String::new)?;
    }
    if !n.props.contains(PropId::NavigationKey)
        && !n.props.contains(PropId::NavigationBar)
        && !n.props.contains(PropId::NavigationScroll)
    {
        return Ok(());
    }
    let mode = match n.props.str(PropId::NavigationBar).unwrap_or("auto") {
        "auto" => 0,
        "none" => 1,
        "transparent" => 2,
        other => {
            return Err(format!(
                "navigationBar `{other}` is unknown; use auto, none or transparent"
            ))
        }
    };
    let pressed = |id| facts.pressed.is_some_and(|f| f(id));
    let shape = kernel.route_bar(n.id, &pressed);
    let pushed = n
        .props
        .str(PropId::NavigationKey)
        .and_then(|k| k.parse::<u64>().ok())
        .is_some_and(|key| route_pushed(key, facts));
    let bar = exact_kernel::bars::Bar::of(mode == 1, shape.is_some(), pushed, true) as u32;
    let header = shape.as_ref().map_or(0, |s| s.header);
    if header != 0 && bar != 2 {
        row(sink, Covered::new(header, 1), String::new)?;
    }
    let mut scroll = 0;
    if let Some(name) = n.props.str(PropId::NavigationScroll) {
        #[cfg(test)]
        let mut visits = 0;
        let visit = || {
            #[cfg(test)]
            {
                visits += 1;
            }
        };
        #[cfg(not(test))]
        let child = scroll_match(kernel, n.key, name, visit);
        #[cfg(test)]
        let child = if std::env::var("EXACT_TEST_NAVIGATION_SCROLL").as_deref() == Ok("all-routes")
        {
            global_scroll_match(kernel, n.id, name, visit)
        } else {
            scroll_match(kernel, n.key, name, visit)
        };
        #[cfg(test)]
        if std::env::var_os("EXACT_TEST_NAVIGATION_SCROLL").is_some() {
            eprintln!("navigation-scroll-match {visits}");
        }
        if let Some(child) = child? {
            if kind_of(
                child.node_type,
                exact_kernel::ControlKind::of(child.node_type, &child.props),
            )
            .is_none_or(|k| k.flags() & flag::SCROLLS == 0)
            {
                return Err(format!(
                    "navigationScroll `{name}` is not a scroll node; name a scroll"
                ));
            }
            scroll = child.id;
        }
    }
    let large = shape.as_ref().is_some_and(|s| s.level == 1);
    let title =
        shape.and_then(|s| s.heading).and_then(|id| kernel.bar_text(id)).unwrap_or_default();
    row(sink, Chrome::new(n.id, bar, mode, large.into(), scroll, header), || title)
}

fn scroll_match<'a>(
    kernel: &'a Kernel,
    route: exact_kernel::NodeKey,
    name: &str,
    mut visit: impl FnMut(),
) -> Refused<Option<NodeRef<'a>>> {
    let arena = kernel.arena();
    let mut pending = vec![route.index];
    let mut found = None;
    let mut count = 0;
    while let Some(slot) = pending.pop() {
        visit();
        if arena.props(slot).str(PropId::Id) == Some(name) {
            count += 1;
            found = Some(slot);
        }
        pending.extend_from_slice(arena.children(slot));
    }
    check_scroll_count(name, count, found.and_then(|slot| kernel.node_by_key(arena.key(slot))))
}

#[cfg(test)]
fn global_scroll_match<'a>(
    kernel: &'a Kernel,
    route: u32,
    name: &str,
    mut visit: impl FnMut(),
) -> Refused<Option<NodeRef<'a>>> {
    let mut found = None;
    let mut count = 0;
    for key in kernel.find_by_id(name) {
        let node =
            kernel.node_by_key(key).ok_or("navigation id disappeared; publish after the commit")?;
        let mut at = Some(node.id);
        while let Some(id) = at {
            visit();
            if id == route {
                count += 1;
                found = Some(node);
                break;
            }
            at = kernel.node(id).and_then(|parent| parent.parent);
        }
    }
    check_scroll_count(name, count, found)
}

fn check_scroll_count<'a>(
    name: &str,
    count: usize,
    found: Option<NodeRef<'a>>,
) -> Refused<Option<NodeRef<'a>>> {
    if count > 1 {
        return Err(format!("navigationScroll `{name}` names {count} nodes in its route; give exactly one scroll node that id"));
    }
    Ok(found)
}

#[cfg(exact_scene_admission)]
pub(crate) fn metadata<S: Sink>(n: &NodeRef<'_>, sink: &mut S) -> Refused<Item> {
    // The Head row's native metadata rule projects the title alone.
    if let Some(title) = n.props.str(PropId::HeadTitle) {
        row(sink, DocumentTitle::new(n.id), || title.to_owned())?;
    }
    let node = Node::new(n.id, n.key.generation, Kind::Head as u32, 0, 0., 0., 0., 0.);
    Ok(Item { node, children: Vec::new() })
}

fn record_reorder<S: Sink>(kernel: &Kernel, n: &NodeRef<'_>, sink: &mut S) -> Refusal {
    use exact_kernel::NodeType;
    if !kernel.has_prop(PropId::ReorderFor) && !kernel.has_prop(PropId::ReorderGroup) {
        return Ok(());
    }
    if n.node_type == NodeType::List {
        if let Some(id) = n.props.str(PropId::Id).filter(|s| !s.is_empty()) {
            let group = n.props.str(PropId::ReorderGroup).unwrap_or("");
            if !group.is_empty() || list_has_reorder_handle(kernel, n.id, id) {
                let total_count = n
                    .children()
                    .iter()
                    .find_map(|&cid| {
                        match kernel.node(cid)?.props.get(PropId::AccessibilitySetSize) {
                            Some(exact_kernel::PropValue::Int(v)) => u32::try_from(*v).ok(),
                            _ => None,
                        }
                    })
                    .unwrap_or(0);
                let id_len = u32::try_from(id.len()).unwrap_or(u32::MAX);
                let mut text = String::with_capacity(id.len() + group.len());
                text.push_str(id);
                text.push_str(group);
                return row(sink, Reorder::new(n.id, 0, 0, 0, 0, total_count, id_len), || text);
            }
        }
    }
    if let Some(raw_key) = n.props.str(PropId::ListItemKey).and_then(|s| s.strip_prefix("s:")) {
        if let Some(list) = n.parent.and_then(|p| kernel.node(p)).filter(|p| {
            p.node_type == NodeType::List
                && p.props.str(PropId::Id).is_some_and(|id| {
                    !id.is_empty()
                        && (p.props.str(PropId::ReorderGroup).is_some_and(|g| !g.is_empty())
                            || list_has_reorder_handle(kernel, p.id, id))
                })
        }) {
            let logical_index = match n.props.get(PropId::AccessibilityPosInSet) {
                Some(exact_kernel::PropValue::Int(v)) => u32::try_from(*v - 1).ok(),
                _ => None,
            }
            .unwrap_or(0);
            return row(sink, Reorder::new(n.id, 1, list.id, n.id, 0, logical_index, 0), || {
                raw_key.to_owned()
            });
        }
    }
    if let Some(target_id) = n.props.str(PropId::ReorderFor).filter(|s| !s.is_empty()) {
        let mut cur = Some(*n);
        let mut row_node = 0u32;
        let mut list_node = 0u32;
        let mut disabled = false;
        while let Some(node) = cur {
            if node.props.bool(PropId::Disabled) == Some(true)
                || node.props.bool(PropId::Inert) == Some(true)
            {
                disabled = true;
            }
            if row_node == 0
                && node.props.str(PropId::ListItemKey).is_some_and(|s| s.starts_with("s:"))
            {
                row_node = node.id;
            }
            if node.id != n.id
                && node.node_type == NodeType::List
                && node.props.str(PropId::Id) == Some(target_id)
            {
                list_node = node.id;
                break;
            }
            cur = node.parent.and_then(|p| kernel.node(p));
        }
        if list_node != 0 && row_node != 0 {
            return row(
                sink,
                Reorder::new(n.id, 2, list_node, row_node, u32::from(disabled), 0, 0),
                || target_id.to_owned(),
            );
        }
    }
    Ok(())
}

fn list_has_reorder_handle(kernel: &Kernel, list_id: u32, authored_id: &str) -> bool {
    let Some(list) = kernel.node(list_id) else {
        return false;
    };
    let mut stack: Vec<u32> = list.children().to_vec();
    while let Some(cid) = stack.pop() {
        let Some(node) = kernel.node(cid) else {
            continue;
        };
        if node.props.str(PropId::ReorderFor) == Some(authored_id) {
            return true;
        }
        if node.node_type != exact_kernel::NodeType::List {
            stack.extend(node.children());
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receipts::dirty_scroll_routes;
    use exact_kernel::{NodeType, Op};
    use std::time::Instant;

    #[test]
    fn scroll_matching_uses_authored_ids_once_even_when_the_test_index_collides() {
        let mut kernel = Kernel::with_monospace();
        kernel
            .apply(
                0,
                1,
                &[
                    Op::CreateView { id: 1, node_type: NodeType::View },
                    Op::CreateView { id: 2, node_type: NodeType::ScrollView },
                    Op::AttachRoot { id: 1 },
                    Op::SetChildren { id: 1, children: vec![2] },
                    Op::SetProp { id: 1, prop: PropId::NavigationScroll, value: "body".into() },
                    Op::SetProp { id: 2, prop: PropId::TestId, value: "\u{1}body".into() },
                ],
            )
            .unwrap();
        let mut producer = Producer::new(1, 1).unwrap();
        let facts = Facts::default();
        let first = producer.publish(&kernel, &facts).unwrap().unwrap();
        assert_eq!(first.chrome[0].scroll, 0);
        assert_eq!(global_scroll_match(&kernel, 1, "body", || {}).unwrap().unwrap().id, 2);
        producer.acknowledge(&Acknowledgement::new(1, first.header.revision, 1)).unwrap();

        kernel
            .apply(0, 2, &[Op::SetProp { id: 2, prop: PropId::Id, value: "body".into() }])
            .unwrap();
        let update = producer.publish(&kernel, &facts).unwrap().unwrap();
        assert_eq!(update.chrome[0].scroll, 2);
        assert!(global_scroll_match(&kernel, 1, "body", || {})
            .unwrap_err()
            .contains("names 2 nodes"));
    }

    #[test]
    fn text_updates_without_navigation_scroll_visit_no_scroll_ancestors() {
        for depth in [8, 64] {
            let mut kernel = Kernel::with_monospace();
            let mut ops = vec![];
            for id in 1..=depth {
                ops.push(Op::CreateView { id, node_type: NodeType::View });
            }
            ops.push(Op::CreateView { id: depth + 1, node_type: NodeType::Text });
            ops.push(Op::SetProp { id: depth + 1, prop: PropId::Text, value: "Before".into() });
            ops.push(Op::AttachRoot { id: 1 });
            for id in 1..=depth {
                ops.push(Op::SetChildren { id, children: vec![id + 1] });
            }
            kernel.apply(0, 1, &ops).unwrap();
            let receipt = kernel
                .apply(
                    0,
                    2,
                    &[Op::SetProp { id: depth + 1, prop: PropId::Text, value: "After".into() }],
                )
                .unwrap();
            let start = Instant::now();
            let mut dirty = Ids::new();
            let (mut visits, mut seed_visits) = (0, 0);
            for key in receipt.touched {
                let parent = kernel.node_by_key(key).unwrap().parent;
                dirty_scroll_routes::<true>(&kernel, parent, &mut dirty, || visits += 1);
                dirty_scroll_routes::<false>(&kernel, parent, &mut dirty, || seed_visits += 1);
            }
            eprintln!(
                "depth {depth}: {visits} visits, seed {seed_visits} in {:?}",
                start.elapsed()
            );
            assert_eq!(visits, 0);
            assert_eq!(seed_visits, depth);
        }
    }

    fn publish_repeated_ids(routes: u32) {
        let mut kernel = Kernel::with_monospace();
        let mut ops =
            vec![Op::CreateView { id: 1, node_type: NodeType::View }, Op::AttachRoot { id: 1 }];
        for route in 2..2 + routes {
            let body = route + routes;
            ops.extend([
                Op::CreateView { id: route, node_type: NodeType::View },
                Op::CreateView { id: body, node_type: NodeType::ScrollView },
                Op::SetChildren { id: route, children: vec![body] },
                Op::SetProp { id: route, prop: PropId::NavigationScroll, value: "body".into() },
                Op::SetProp { id: body, prop: PropId::Id, value: "body".into() },
            ]);
        }
        ops.push(Op::SetChildren { id: 1, children: (2..2 + routes).collect() });
        kernel.apply(0, 1, &ops).unwrap();
        let mut producer = Producer::new(1, 1).unwrap();
        let facts = Facts::default();
        eprintln!("navigation-scroll-phase launch");
        let start = Instant::now();
        let first = producer.publish(&kernel, &facts).unwrap().unwrap();
        eprintln!("navigation-scroll-time {:?}", start.elapsed());
        assert_eq!(first.chrome.len(), routes as usize);
        assert!(first.chrome.iter().all(|row| row.scroll == row.node + routes));
        producer.acknowledge(&Acknowledgement::new(1, first.header.revision, 1)).unwrap();
        kernel
            .apply(
                0,
                2,
                &[Op::SetProp { id: 2 + routes, prop: PropId::Id, value: "elsewhere".into() }],
            )
            .unwrap();
        eprintln!("navigation-scroll-phase update");
        let start = Instant::now();
        let update = producer.publish(&kernel, &facts).unwrap().unwrap();
        eprintln!("navigation-scroll-time {:?}", start.elapsed());
        assert_eq!(update.chrome.len(), 1);
        assert_eq!((update.chrome[0].node, update.chrome[0].scroll), (2, 0));
    }

    #[test]
    fn publication_can_find_the_same_scroll_name_in_each_route() {
        const ENV: &str = "EXACT_TEST_NAVIGATION_SCROLL";
        if std::env::var_os(ENV).is_some() {
            publish_repeated_ids(
                std::env::var("EXACT_TEST_NAVIGATION_ROUTES").unwrap().parse().unwrap(),
            );
            return;
        }
        let path = module_path!().split_once("::").unwrap().1;
        let name = format!("{path}::publication_can_find_the_same_scroll_name_in_each_route");
        let mut failures = vec![];
        for size in [8, 64] {
            // A cold publication reads at most the sum of its route sizes. A leaf
            // receipt reads at most its parent depth, then only its own route.
            let within_bound = |launch: (usize, usize), update: (usize, usize)| {
                launch == (size * 2, 0) && update == (2, 2)
            };
            for mode in ["production", "all-routes"] {
                let child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", &name, "--nocapture"])
                    .env(ENV, mode)
                    .env("EXACT_TEST_NAVIGATION_ROUTES", size.to_string())
                    .output()
                    .unwrap();
                let log = String::from_utf8(child.stderr).unwrap();
                assert!(child.status.success(), "{log}");
                let (launch, update) = log
                    .split_once("navigation-scroll-phase launch\n")
                    .unwrap()
                    .1
                    .split_once("navigation-scroll-phase update\n")
                    .unwrap();
                let count = |phase: &str| -> (usize, usize) {
                    let sum = |kind: &str| {
                        phase
                            .lines()
                            .filter_map(|line| line.strip_prefix(kind))
                            .map(|n| n.parse::<usize>().unwrap())
                            .sum()
                    };
                    (sum("navigation-scroll-match "), sum("navigation-scroll-ancestor "))
                };
                let totals = (count(launch), count(update));
                let timing: Vec<_> = log
                    .lines()
                    .filter_map(|line| line.strip_prefix("navigation-scroll-time "))
                    .collect();
                assert_eq!(timing.len(), 2, "{log}");
                let report = format!(
                    "{size} routes, {mode}: cold {:?} in {}, update {:?} in {}",
                    totals.0, timing[0], totals.1, timing[1]
                );
                eprintln!("{report}");
                if within_bound(totals.0, totals.1) != (mode == "production") {
                    failures.push(report);
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
