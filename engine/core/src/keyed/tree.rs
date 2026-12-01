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
    pub fn evaluate<V, E>(
        &self,
        id: u32,
        key: String,
        mut evaluate: impl FnMut(Field, &T) -> Result<Option<V>, E>,
    ) -> Result<Node<V>, E> {
        let n = &self.0[&id];
        let mut row = Row {
            key,
            text: None,
            test_id: None,
        };
        let mut fields = Vec::new();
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
fn scalars<V>(node: Node<V>, text: fn(&V) -> &str) -> (Vec<Scalar>, Fields<V>, Vec<Node<V>>) {
    let mut row = node.row.fields(text);
    row.extend([Scalar::U32(node.declaration), Scalar::U32(node.kind as u32)]);
    (row, node.fields, node.children)
}
type Fields<V> = Vec<(Field, Option<V>)>;

/// Reconcile only the rows `edits` name at a mounted keyed parent: their order edits in one
/// receipt, then each inserted or updated row's fields and children. Every other row of
/// the parent is left unvisited. Returns the inserted rows' slots, in edit order.
pub fn place<V: Clone + PartialEq>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    edits: Vec<Placed<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<Vec<SlotId>, CoreFault> {
    let start = turn.session.scratch.writes.len();
    turn.table_work()
        .count(|c| c.rows_reconciled += edits.len() as u64);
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
                keyed.push(KeyedEdit::Update { id, fields });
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
    let order = turn
        .collection(parent)
        .ok_or(CoreFault::InvalidPlan)?
        .order();
    let mut slots = Vec::with_capacity(inserted.len());
    for at in inserted {
        slots.push(order.select_logical(at)?);
    }
    let mut fresh = slots.iter();
    let mut pending = Vec::new();
    for (id, _, fields, children) in rendered {
        let id = match id {
            Some(id) => id,
            None => *fresh.next().ok_or(CoreFault::InvalidPlan)?,
        };
        publish_fields(turn, id, fields, previous, next, publish)?;
        pending.push((id, children));
    }
    descend(turn, pending, None, previous, next, text, publish)?;
    order_mounts(turn.session, parent, start)?;
    Ok(slots)
}

/// Publish the fields of a retained row whose children and place stay fixed.
pub fn publish_fields<V: Clone + PartialEq>(
    turn: &mut Turn<'_>,
    id: SlotId,
    fields: Fields<V>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    let old = previous.fields.get(&id);
    for (i, (field, value)) in fields.iter().enumerate() {
        if !old
            .and_then(|old| old.get(i))
            .is_some_and(|(f, v)| f == field && v == value)
        {
            publish(*field, turn, id, value.as_ref())?;
        }
    }
    if !fields.is_empty() {
        next.fields.insert(id, fields);
    }
    Ok(())
}

pub fn reconcile<V: Clone + PartialEq>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    nodes: Vec<Node<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    let start = turn.session.scratch.writes.len();
    descend(
        turn,
        vec![(parent, nodes)],
        Some(parent),
        previous,
        next,
        text,
        publish,
    )?;
    order_mounts(turn.session, parent, start)
}

/// A keyed receipt allocates siblings together. Public generations follow the mounted
/// forest in presentation order, including descendants before the next sibling.
fn order_mounts(session: &mut CoreSession, root: SlotId, start: usize) -> Result<(), CoreFault> {
    let created = || {
        session.scratch.writes[start..]
            .iter()
            .filter_map(|write| match write {
                crate::journal::Write::Create(id, _) => Some(*id),
                _ => None,
            })
    };
    let mut ids = created();
    let Some(first) = ids.next() else {
        return Ok(());
    };
    let generation = session.arena.mount(first);
    if ids.all(|id| session.arena.mount(id) == generation) {
        return Ok(());
    }
    let mut mounts = Vec::new();
    let mut positions = Vec::new();
    for id in created() {
        let mut path = Vec::new();
        let mut node = id;
        while node != root {
            let parent = session
                .layout
                .output(node)
                .and_then(|row| row.parent)
                .ok_or(CoreFault::StaleSlot)?;
            let order = session
                .keyed
                .parents
                .get(parent.bits())
                .ok_or(CoreFault::StaleBase)?;
            path.try_reserve(1)?;
            path.push(order.rank_logical(node)?);
            node = parent;
        }
        path.reverse();
        positions.try_reserve(1)?;
        positions.push((path, id));
        mounts.try_reserve(1)?;
        mounts.push(session.arena.mount(id));
    }
    positions.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for ((_, id), generation) in positions.into_iter().zip(mounts) {
        session
            .arena
            .set_mount(id, generation, &mut session.scratch.journal)?;
    }
    Ok(())
}

/// Reconcile each parent's complete children, then theirs. Rows at `region` are counted
/// as the region's rows.
fn descend<V: Clone + PartialEq>(
    turn: &mut Turn<'_>,
    mut pending: Vec<(SlotId, Vec<Node<V>>)>,
    region: Option<SlotId>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    publish: impl Fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault> + Copy,
) -> Result<(), CoreFault> {
    while let Some((parent, nodes)) = pending.pop() {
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
        let mut rows = Vec::with_capacity(nodes.len());
        let mut bindings = Vec::with_capacity(nodes.len());
        for node in nodes {
            let mut row = node.row.fields(text);
            row.extend([Scalar::U32(node.declaration), Scalar::U32(node.kind as u32)]);
            rows.push(row);
            bindings.push((node.fields, node.children));
        }
        turn.replace_keyed(parent, rows)?;
        let ids: Vec<_> = turn
            .collection(parent)
            .ok_or(CoreFault::InvalidPlan)?
            .iter()
            .collect();
        for (id, (fields, children)) in ids.into_iter().zip(bindings) {
            publish_fields(turn, id, fields, previous, next, publish)?;
            pending.push((id, children));
        }
    }
    Ok(())
}

impl CoreSession {
    pub fn repeated_row(&self, id: SlotId) -> Option<&KeyedRow> {
        let parent = self.layout.output(id)?.parent?;
        self.collection(parent)?.row(id)
    }
    pub fn declaration(&self, id: SlotId) -> Option<u32> {
        match self.repeated_row(id)?.fields().get(5)? {
            Scalar::U32(site) => Some(*site),
            _ => None,
        }
    }
}
