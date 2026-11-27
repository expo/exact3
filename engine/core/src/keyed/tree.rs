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
pub fn reconcile<V: Clone + PartialEq>(
    turn: &mut Turn<'_>,
    parent: SlotId,
    nodes: Vec<Node<V>>,
    previous: &Instances<V>,
    next: &mut Instances<V>,
    text: fn(&V) -> &str,
    publish: fn(Field, &mut Turn<'_>, SlotId, Option<&V>) -> Result<(), CoreFault>,
) -> Result<(), CoreFault> {
    let mut pending = vec![(parent, nodes)];
    while let Some((parent, nodes)) = pending.pop() {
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
