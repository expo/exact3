use super::*;

/// What a refused turn must leave as it was: the slot allocator, slots, reader, the pending
/// delta, what the session retains (its kept index included), the host numbers and the
/// last projection.
pub(super) fn image(h: &Host) -> Vec<String> {
    let e = &h.engine;
    let mut out = vec![];
    let Some(s) = &e.session else {
        return out;
    };
    #[cfg(debug_assertions)]
    out.extend(s.retained().lines().map(|l| format!("retained {l}")));
    #[cfg(debug_assertions)]
    out.extend(s.core().slot_image().lines().map(|l| format!("arena {l}")));
    for slot in 0..e.plan.slots.len() {
        let id = exact_plan::SlotsId(slot as u32);
        out.push(format!("slot {slot} {:?}", s.slot(id)));
    }
    let reader = s.reader();
    for i in 0..reader.len() {
        let node = reader.node_at(i);
        let order = node.as_ref().map(|n| reader.child_order(n.id));
        let children: Vec<_> = (order.iter())
            .flat_map(|o| (0..o.len()).filter_map(|i| o.get(i)))
            .collect();
        out.push(format!("reader {node:?} children {children:?}"));
    }
    let core = s.core();
    out.push(format!("pending {}", core.has_revision()));
    match core.pending_change() {
        Some(c) => out.push(format!(
            "change updated {:?} created {:?} removed {:?} parents {:?}",
            c.updated.iter().map(|n| n.id).collect::<Vec<_>>(),
            c.created,
            c.removed,
            c.parents
        )),
        None => out.push("change none".into()),
    }
    out.push(format!("numbers {:?}", e.view.numbers));
    if let Some(last) = &e.view.last {
        out.extend(last.rows.image().iter().map(|r| format!("row {r:?}")));
        let k = &last.keyed;
        out.push(format!("keyed {:?} {:?} {:?}", k.backs, k.nodes, k.by_key));
        out.extend(
            normal(&last.tables)
                .into_iter()
                .map(|l| format!("last {l}")),
        );
    }
    out
}

/// The first difference between an image after a refused turn and before it.
pub(super) fn differ(before: &[String], after: &[String]) -> Option<String> {
    let d = first_difference(after, before)?;
    Some(d.replace("live", "after").replace("cold", "before"))
}
