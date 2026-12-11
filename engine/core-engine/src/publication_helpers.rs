//! Navigation-keyed projection helpers, back-guard scans, and scene extent accounting
//! (split from `publication.rs` to stay under the 1,500-line source cap).
use super::*;

/// The rows a navigation entry is read from: each node with a back action, and each node
/// with a navigation key below one, with its key and outlet, by node and by key. A visit's
/// entry names the first such node in preorder whose key is the visit's, and its outlet.
#[derive(Clone, Default)]
pub(crate) struct Keyed {
    pub backs: alloc::collections::BTreeSet<u32>,
    pub nodes: alloc::collections::BTreeMap<u32, (u64, u32)>,
    pub by_key: alloc::collections::BTreeMap<u64, alloc::collections::BTreeSet<u32>>,
}

impl Keyed {
    /// Whether the node is held as keyed below an outlet or as having a back action.
    pub fn holds(&self, node: u32) -> bool {
        self.nodes.contains_key(&node) || self.backs.contains(&node)
    }
    pub(crate) fn walked_with_key(&mut self, host: &HostRow, key: Option<u64>) {
        if host
            .row
            .properties
            .string(StringProperty::NavigationBack)
            .is_some()
        {
            self.backs.insert(host.node);
        }
        if let (Some(key), Some(outlet)) = (key, host.outlet) {
            self.put(host.node, Some((key, outlet)));
        }
    }
    /// Make `node` a keyed node below an outlet, or no longer one.
    pub fn put(&mut self, node: u32, keyed: Option<(u64, u32)>) {
        if let Some((key, _)) = self.nodes.remove(&node) {
            let set = self
                .by_key
                .get_mut(&key)
                .expect("a keyed node is listed by key");
            set.remove(&node);
            if set.is_empty() {
                self.by_key.remove(&key);
            }
        }
        if let Some((key, outlet)) = keyed {
            self.nodes.insert(node, (key, outlet));
            self.by_key.entry(key).or_default().insert(node);
        }
    }
}

/// Whether a row carries `navigationSplit="placeholder"` (`LLP 1212.003` D1).
pub(crate) fn is_split_placeholder(row: &exact_core::scene_delta::TextNode) -> bool {
    row.properties.carried().is_some_and(|set| {
        matches!(
            set.get(exact_core_plan::vocab::PropId::NavigationSplit as u16),
            Some(exact_core::scene_delta::columns::Value::Str(text)) if *text == "placeholder"
        )
    })
}

/// Whether a row carries a navigation key, a back action, or a split placeholder.
pub(crate) fn navigates(row: &exact_core::scene_delta::TextNode) -> bool {
    [
        StringProperty::NavigationKey,
        StringProperty::NavigationBack,
    ]
    .iter()
    .any(|&p| row.properties.string(p).is_some())
        || is_split_placeholder(row)
}

/// A scene's node items and side rows, and the bytes they hold: what comparing or copying
/// it visits. Development builds read it for the table-work counters.
#[cfg(debug_assertions)]
pub(crate) fn extent(t: &Tables) -> (u64, u64) {
    struct Rows<'a>(&'a exact_scene::Sides, u64, u64);
    impl exact_scene::Visit for Rows<'_> {
        fn side<R: exact_scene::Side>(&mut self) {
            for (_, text) in R::of(self.0).values() {
                self.1 += 1;
                self.2 += (core::mem::size_of::<(u64, R, String)>() + text.len()) as u64;
            }
        }
    }
    let mut rows = Rows(&t.sides, 0, 0);
    exact_scene::each_side(&mut rows);
    let items = t.items.len() as u64;
    let children: usize = t.items.iter().map(|i| i.children.len()).sum();
    let bytes = items * core::mem::size_of::<Item>() as u64 + 4 * children as u64;
    (items + rows.1, bytes + rows.2)
}

#[cfg(not(debug_assertions))]
pub(crate) fn extent(_: &Tables) -> (u64, u64) {
    (0, 0)
}

pub(crate) fn fault(e: exact_core::CoreFault) -> String {
    format!("published scene: {e:?}")
}

/// Whether `entry`'s mounted subtree contains an element matching its outlet's `navigationBack` id.
pub(crate) fn entry_back_guarded(
    reader: &exact_core::scene_delta::ReaderProjection,
    slot_of: &impl Fn(u32) -> Option<SlotId>,
    node: u32,
    outlet: u32,
) -> bool {
    if node == 0 || outlet == 0 {
        return false;
    }
    let Some(outlet_slot) = slot_of(outlet) else {
        return false;
    };
    let Some(outlet_row) = reader.get(outlet_slot) else {
        return false;
    };
    let Ok(Some(back_id)) = outlet_row.properties.owned(StringProperty::NavigationBack) else {
        return false;
    };
    if back_id.is_empty() {
        return false;
    }
    let Some(entry_slot) = slot_of(node) else {
        return false;
    };
    let mut stack = alloc::vec![entry_slot];
    while let Some(slot) = stack.pop() {
        let Some(row) = reader.get(slot) else {
            continue;
        };
        if row
            .properties
            .string(StringProperty::Id)
            .is_some_and(|id| id == back_id.as_str())
        {
            return true;
        }
        let order = reader.child_order(slot);
        for i in 0..order.len() {
            if let Some(child) = order.get(i) {
                stack.push(child);
            }
        }
    }
    false
}

/// Update `Entry::back_guarded` on every entry when `back_guards` is enabled.
pub(crate) fn apply_back_guards(
    reader: &exact_core::scene_delta::ReaderProjection,
    slot_of: impl Fn(u32) -> Option<SlotId>,
    entries: &mut exact_scene::Rows<exact_scene::Entry>,
) {
    for (&visit, (entry, _)) in entries.iter_mut() {
        if visit & exact_route::PLACEHOLDER_VISIT_BIT != 0 {
            continue;
        }
        let guarded = entry_back_guarded(reader, &slot_of, entry.node, entry.outlet);
        *entry = entry.with_back_guarded(guarded);
    }
}
