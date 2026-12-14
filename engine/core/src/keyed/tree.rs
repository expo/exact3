//! Reconcile a declared forest through the same keyed receipts at every parent.
use super::{
    instances::Instances,
    text::{field, Row},
    *,
};
use crate::scene_delta::Field;

/// A node's bindings before and after its selected bodies have been lowered.
pub struct Declaration<T> {
    kind: LayoutKind,
    fields: Vec<(Field, T)>,
}
pub struct Declarations<T>(alloc::collections::BTreeMap<u32, Declaration<T>>);
impl<T> Declarations<T> {
    pub fn new<E>(
        sites: Vec<u32>,
        mut read: impl FnMut(u32) -> Result<(LayoutKind, Vec<(Field, T)>), E>,
    ) -> Result<Self, E> {
        let mut nodes = alloc::collections::BTreeMap::new();
        for id in sites {
            let (kind, fields) = read(id)?;
            nodes.insert(id, Declaration { kind, fields });
        }
        Ok(Self(nodes))
    }
    pub fn compile<B, E>(
        self,
        mut lower: impl FnMut(T) -> Result<B, E>,
    ) -> Result<Declarations<B>, E> {
        let mut nodes = alloc::collections::BTreeMap::new();
        for (id, n) in self.0 {
            let fields = n
                .fields
                .into_iter()
                .map(|(f, arg)| Ok((f, lower(arg)?)))
                .collect::<Result<_, E>>()?;
            nodes.insert(
                id,
                Declaration {
                    kind: n.kind,
                    fields,
                },
            );
        }
        Ok(Declarations(nodes))
    }
    pub fn fields(&self, id: u32) -> Option<&[(Field, T)]> {
        self.0.get(&id).map(|n| n.fields.as_slice())
    }
    pub fn evaluate<V, E>(
        &self,
        id: u32,
        key: String,
        evaluate: impl FnMut(Field, &T) -> Result<Option<V>, E>,
    ) -> Result<Node<V>, E> {
        self.evaluate_into(id, key, Vec::new(), evaluate)
    }

    pub fn evaluate_into<V, E>(
        &self,
        id: u32,
        key: String,
        mut fields: Fields<V>,
        mut evaluate: impl FnMut(Field, &T) -> Result<Option<V>, E>,
    ) -> Result<Node<V>, E> {
        let n = &self.0[&id];
        let mut row = Row {
            key,
            text: None,
            test_id: None,
        };
        fields.clear();
        for (f, body) in &n.fields {
            let value = evaluate(*f, body)?;
            match f {
                Field::Text => row.text = value,
                Field::String(crate::scene_delta::StringProperty::TestId) => row.test_id = value,
                f => fields.push((*f, value)),
            }
        }
        Ok(Node {
            row,
            declaration: id,
            kind: n.kind,
            fields,
            children: Vec::new(),
        })
    }
}
#[derive(Clone)]
pub struct Node<V> {
    pub row: Row<V>,
    pub declaration: u32,
    pub kind: LayoutKind,
    pub fields: Vec<(Field, Option<V>)>,
    pub children: Vec<Node<V>>,
}
pub fn attach(turn: &mut Turn<'_>, parent: SlotId) -> Result<(), CoreFault> {
    const SCHEMA: RowSchema = RowSchema {
        desc: TypeDesc {
            tag: 2,
            version: 1,
            fields: &[
                field(0, WireKind::Utf8),
                field(1, WireKind::Utf8),
                field(2, WireKind::Bool),
                field(3, WireKind::Utf8),
                field(4, WireKind::Bool),
                field(5, WireKind::U32),
                field(6, WireKind::U32),
            ],
        },
        key_field: 0,
    };
    turn.mount_collection(
        parent,
        SCHEMA,
        RowBinding {
            text_field: 1,
            named_text: true,
            render_with_position: None,
            declared_kind: Some(6),
        },
    )
}
/// One row's change at a keyed parent, for [`place`]: positions are those of the
/// collection as the edits before it leave it.
pub enum Placed<V> {
    Delete(SlotId),
    Move { id: SlotId, to: u32 },
    Insert { at: u32, node: Node<V> },
    Update { id: SlotId, node: Node<V> },
}
fn write_row<V>(
    row: Row<V>,
    text: fn(&V) -> &str,
    declaration: u32,
    kind: LayoutKind,
    out: &mut [Scalar; 7],
) {
    row.write_fields(text, out);
    out[5] = Scalar::U32(declaration);
    out[6] = Scalar::U32(kind as u32);
}

// The journal and retained collections can still refer to displaced rows.
// Only a private row may supply storage to a later receipt.
#[derive(Default)]
pub(crate) struct LeafRows(Vec<Rc<[Scalar; 7]>>);

impl LeafRows {
    fn take_key(&mut self, index: usize) -> Option<String> {
        let row = self.0.iter_mut().rev().nth(index)?;
        let Scalar::Utf8(key) = &mut Rc::get_mut(row)?[0] else {
            return None;
        };
        key.clear();
        Some(core::mem::take(key))
    }

    pub(super) fn keep(&mut self, row: Rc<[Scalar]>) {
        if self.0.len() == 16 {
            return;
        }
        let Ok(row) = Rc::<[Scalar; 7]>::try_from(row) else {
            return;
        };
        if let [Scalar::Utf8(key), Scalar::Utf8(text), _, Scalar::Utf8(name), ..] = &*row {
            if key.capacity() + text.capacity() + name.capacity() <= 128
                && self.0.try_reserve(1).is_ok()
            {
                self.0.push(row);
            }
        }
    }

    fn write<V>(&mut self, node: Node<V>, text: fn(&V) -> &str) -> Rc<[Scalar]> {
        if let Some(mut spare) = self.0.pop() {
            if let Some(fields) = Rc::get_mut(&mut spare) {
                write_row(node.row, text, node.declaration, node.kind, fields);
                return spare;
            }
        }
        let mut fields = core::array::from_fn(|_| Scalar::Null);
        write_row(node.row, text, node.declaration, node.kind, &mut fields);
        Rc::new(fields)
    }
}

fn take_fields<V>(node: &mut Node<V>, text: fn(&V) -> &str) -> Vec<Scalar> {
    Row {
        key: core::mem::take(&mut node.row.key),
        text: node.row.text.take(),
        test_id: node.row.test_id.take(),
    }
    .fields(
        text,
        [Scalar::U32(node.declaration), Scalar::U32(node.kind as u32)],
    )
}
fn scalars<V>(mut node: Node<V>, text: fn(&V) -> &str) -> (Vec<Scalar>, Fields<V>, Vec<Node<V>>) {
    (take_fields(&mut node, text), node.fields, node.children)
}
type Fields<V> = Vec<(Field, Option<V>)>;
/// Whether a field's value as a row's cache holds it is the value rendered again, as the
/// retained bytes compare: a number that is not one is the same number where its bits are.
pub type Same<V> = fn(&V, &V) -> bool;

/// Reconcile only the rows `edits` name at a mounted keyed parent: their order edits in one
/// receipt, then each inserted or updated row's fields and children. Every other row of
/// the parent is left unvisited. Returns the inserted rows' slots, in edit order.
pub fn place<V: Clone>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    edits: Vec<Placed<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<Vec<SlotId>, CoreFault> {
    place_with(
        turn,
        parent,
        edits,
        previous,
        next,
        text,
        same,
        publish,
        None::<fn(&str, SlotId) -> bool>,
    )
}

pub fn place_with<V: Clone>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    edits: Vec<Placed<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
    mut owned: Option<impl FnMut(&str, SlotId) -> bool>,
) -> Result<Vec<SlotId>, CoreFault> {
    turn.table_work()
        .count(|c| c.rows_reconciled += edits.len() as u64);
    // A leaf with no properties left to publish and no owned subtree needs only
    // its new row. Build it once in the storage the collection will retain.
    let leaf_update = |edit: &Placed<V>| match edit {
        Placed::Update { id, node } => {
            node.fields.is_empty() && node.children.is_empty() && turn.collection(*id).is_none()
        }
        _ => false,
    };
    if !edits.is_empty() && owned.is_none() && edits.iter().all(leaf_update) {
        let base = turn
            .collection(parent)
            .ok_or(CoreFault::InvalidPlan)?
            .base();
        let mut updates = Vec::with_capacity(edits.len());
        for edit in edits {
            let Placed::Update { id, node } = edit else {
                unreachable!()
            };
            // Only leading no-ops can compare with the pre-edit collection.
            // A later update may undo an earlier change to the same slot.
            if updates.is_empty()
                && turn
                    .collection(parent)
                    .and_then(|c| c.row(id))
                    .and_then(|r| matches_row(r.fields(), &node, text))
                    == Some(true)
            {
                continue;
            }
            let row = turn.session.scratch.leaf_rows.write(node, text);
            updates.push((id, row));
        }
        if !updates.is_empty() {
            turn.update_leaves(base, updates)?;
        }
        return Ok(Vec::new());
    }
    let mut keyed = Vec::with_capacity(edits.len());
    let mut rendered = Vec::new();
    let mut inserted = Vec::new();
    for edit in edits {
        match edit {
            Placed::Delete(id) => keyed.push(KeyedEdit::Delete(id)),
            Placed::Move { id, to } => keyed.push(KeyedEdit::Move {
                id,
                dest_after_removal: to,
            }),
            Placed::Insert { at, node } => {
                let (fields, bindings, children) = scalars(node, text);
                keyed.push(KeyedEdit::Insert { at, fields });
                inserted.push(at);
                rendered.push((None, Some(at), bindings, children));
            }
            Placed::Update { id, node } => {
                let (fields, bindings, children) = scalars(node, text);
                let unchanged = keyed.is_empty()
                    && turn
                        .collection(parent)
                        .and_then(|c| c.row(id))
                        .is_some_and(|r| r.fields() == fields.as_slice());
                if !unchanged {
                    keyed.push(KeyedEdit::Update { id, fields });
                }
                rendered.push((Some(id), None, bindings, children));
            }
        }
    }
    if !keyed.is_empty() {
        let base = turn
            .collection(parent)
            .ok_or(CoreFault::InvalidPlan)?
            .base();
        turn.apply_keyed(KeyedReceipt { base, edits: keyed })?;
    }
    let mut slots = Vec::with_capacity(inserted.len());
    if !inserted.is_empty() {
        let order = turn
            .collection(parent)
            .ok_or(CoreFault::InvalidPlan)?
            .order();
        for at in inserted {
            slots.push(order.select_logical(at)?);
        }
    }
    let mut fresh = slots.iter();
    let mut pending = Vec::new();
    for (id, _, fields, children) in rendered {
        let id = match id {
            Some(id) => id,
            None => *fresh.next().ok_or(CoreFault::InvalidPlan)?,
        };
        publish_fields(turn, id, fields, previous, next, same, publish)?;
        if let Some(owned) = &mut owned {
            if owns(turn, parent, id, owned)? {
                continue;
            }
        }
        if !children.is_empty() || turn.collection(id).is_some() {
            pending.push((id, children));
        }
    }
    if !pending.is_empty() {
        descend(
            turn, pending, None, previous, next, text, same, publish, owned,
        )?;
    }
    Ok(slots)
}

fn field_matches<V>(
    (field, old): &(Field, Option<V>),
    (name, new): &(Field, Option<V>),
    same: Same<V>,
) -> bool {
    field == name
        && match (old, new) {
            (Some(a), Some(b)) => same(a, b),
            (None, None) => true,
            _ => false,
        }
}

impl<V> Node<V> {
    /// Whether an in-place update can keep the entire field entry.
    /// Text and the test identifier are carried by the keyed receipt.
    pub fn fields_match(&self, previous: &Instances<V>, id: SlotId, same: Same<V>) -> bool {
        let old = previous.fields(id);
        old.len() == self.fields.len()
            && old
                .iter()
                .zip(&self.fields)
                .all(|(a, b)| field_matches(a, b, same))
    }
}

/// Publish the fields of a retained row whose children and place stay fixed.
pub fn publish_fields<V: Clone>(
    turn: &mut Turn<'_>,
    id: SlotId,
    fields: Fields<V>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    publish_from(turn, id, None, fields, previous, next, same, publish)
}

fn publish_from<V: Clone>(
    turn: &mut Turn<'_>,
    id: SlotId,
    peer: Option<SlotId>,
    fields: Fields<V>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    let old = previous.fields(id);
    let style = |field: Field| matches!(field, Field::Style(..) | Field::Border { .. });
    let mut start = 0;
    for run in fields.chunk_by(|a, b| style(a.0) && style(b.0)) {
        let apply = |turn: &mut Turn<'_>| {
            for (i, entry) in run.iter().enumerate() {
                if !old
                    .get(start + i)
                    .is_some_and(|prior| field_matches(prior, entry, same))
                {
                    let (field, value) = entry;
                    publish(*field, turn, id, value.as_ref())?;
                }
            }
            Ok(())
        };
        if run.len() > 1 {
            turn.with_style_run(id, peer, apply)?;
        } else {
            apply(turn)?;
        }
        start += run.len();
    }
    if !fields.is_empty() {
        next.set_fields(id, fields);
    }
    Ok(())
}

pub fn reconcile<V: Clone>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    nodes: Vec<Node<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    descend(
        turn,
        vec![(parent, nodes)],
        Some(parent),
        previous,
        next,
        text,
        same,
        publish,
        None::<fn(&str, SlotId) -> bool>,
    )
}

/// Reconcile the enclosing forest, leaving the children of independently
/// managed occurrences to their owner. The owner sees the placed slot.
pub fn reconcile_with<V: Clone>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    nodes: Vec<Node<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
    owned: impl FnMut(&str, SlotId) -> bool,
) -> Result<(), CoreFault> {
    descend(
        turn,
        vec![(parent, nodes)],
        Some(parent),
        previous,
        next,
        text,
        same,
        publish,
        Some(owned),
    )
}

// Check the same seven fields as scalars without constructing owned strings.
// A matching child still needs its bindings, ownership and descendants visited.
fn matches_row<V>(held: &[Scalar], node: &Node<V>, text: fn(&V) -> &str) -> Option<bool> {
    let [Scalar::Utf8(key), Scalar::Utf8(value), Scalar::Bool(has_id), Scalar::Utf8(id), Scalar::Bool(has_text), Scalar::U32(declaration), Scalar::U32(kind)] =
        held
    else {
        return None;
    };
    let row = &node.row;
    if *key != row.key {
        return None;
    }
    Some(
        *declaration == node.declaration
            && *kind == node.kind as u32
            && *has_id == row.test_id.is_some()
            && *has_text == row.text.is_some()
            && value == row.text.as_ref().map_or("", text)
            && id == row.test_id.as_ref().map_or("", text),
    )
}

/// Reconcile each parent's complete children, then theirs. Rows at `region` are counted
/// as the region's rows.
fn descend<V: Clone>(
    turn: &mut Turn<'_>,
    mut pending: Vec<(SlotId, Vec<Node<V>>)>,
    region: Option<SlotId>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    same: Same<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
    mut owned: Option<impl FnMut(&str, SlotId) -> bool>,
) -> Result<(), CoreFault> {
    // One recent slot per bucket for this walk only. A collision costs a miss.
    let mut peers = [None; 16];
    let mut ids = Vec::new();
    while let Some((parent, mut nodes)) = pending.pop() {
        if Some(parent) == region {
            turn.table_work()
                .count(|c| c.rows_reconciled += nodes.len() as u64);
        }
        if turn.collection(parent).is_none() {
            if nodes.is_empty() {
                continue;
            }
            attach(turn, parent)?;
        }
        let compare = |held: &[Scalar], node: &Node<V>, _| matches_row(held, node, text);
        let take = |node: &mut Node<V>| take_fields(node, text);
        if !turn.update_matching(parent, &mut nodes, compare, take)? {
            let rows = nodes.iter_mut().map(take).collect();
            turn.replace_order(parent, rows)?;
        }
        ids.clear();
        ids.extend(
            turn.collection(parent)
                .ok_or(CoreFault::InvalidPlan)?
                .iter(),
        );
        for (&id, node) in ids.iter().zip(nodes) {
            let Node {
                declaration,
                fields,
                children,
                ..
            } = node;
            let at = declaration as usize % peers.len();
            publish_from(turn, id, peers[at], fields, previous, next, same, publish)?;
            peers[at] = Some(id);
            if let Some(owned) = &mut owned {
                if owns(turn, parent, id, owned)? {
                    continue;
                }
            }
            pending.push((id, children));
        }
    }
    Ok(())
}

fn owns(
    turn: &Turn<'_>,
    parent: SlotId,
    id: SlotId,
    owned: &mut impl FnMut(&str, SlotId) -> bool,
) -> Result<bool, CoreFault> {
    let collection = turn.collection(parent).ok_or(CoreFault::InvalidPlan)?;
    let row = collection.row(id).ok_or(CoreFault::StaleSlot)?;
    let Scalar::Utf8(key) = &row.fields()[0] else {
        return Err(CoreFault::TypeMismatch);
    };
    Ok(owned(key, id))
}

impl Turn<'_> {
    /// Take a cleared key buffer from the same end that placement consumes.
    pub fn take_leaf_key_buffer(&mut self, index: usize) -> String {
        self.session
            .scratch
            .leaf_rows
            .take_key(index)
            .unwrap_or_default()
    }

    pub fn declaration(&self, id: SlotId) -> Option<u32> {
        self.session.declaration(id)
    }
}

impl CoreSession {
    pub fn repeated_row(&self, id: SlotId) -> Option<&KeyedRow> {
        let parent = self.layout.parent(id).ok().flatten()?;
        self.collection(parent)?.row(id)
    }
    pub fn declaration(&self, id: SlotId) -> Option<u32> {
        match self.repeated_row(id)?.fields().get(5)? {
            Scalar::U32(site) => Some(*site),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
