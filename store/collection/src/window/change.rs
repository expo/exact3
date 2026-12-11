use super::{Lease, View, Window};
use crate::{
    storage::{
        collection_prefix, family_key, marker, primary_from_position, primary_key, PrimaryRecord,
    },
    tickets::Tickets,
    Engine, ViewNotice, ViewObserver,
};
use exact_collection_api::{ordered::Set, *};
use exact_store_api::Store;
use std::sync::Arc;

impl Window {
    pub(crate) fn end(&mut self, grant: Option<u64>) {
        if grant.is_none_or(|grant| grant == self.grant) {
            self.lease = None;
        }
    }
}

impl<S: Store> Engine<'_, S> {
    pub(crate) fn view_notice(&mut self, input: ViewNotice<'_>) {
        if let Some(lease) = self.window.lease.as_mut() {
            lease.notice(self.schema, self.tickets.get_mut(), input);
        }
    }
}

impl ViewObserver for Lease {
    fn notice(&mut self, schema: &Descriptor<'_>, tickets: &Tickets, input: ViewNotice<'_>) {
        let lease = self;
        let id = lease.selection.0;
        let collection = schema
            .collection(id)
            .unwrap_or_else(|_| crate::invariant("open collection"));
        let (commit, mark) = match input {
            ViewNotice::Tickets => return update_tickets(lease, collection, tickets),
            ViewNotice::Mark(collection, span) if collection == id => (None, Some(span)),
            ViewNotice::Commit(input, batch, seq) if schema.bound(input.source, id).is_ok() => {
                lease.head = Some(seq);
                (Some((input, batch)), None)
            }
            _ => return,
        };
        let deltas = commit.into_iter().flat_map(|(input, _)| &input.deltas);
        let updates = deltas.filter_map(|delta| match &delta.edit {
            DeltaEdit::Mark(mark) if delta.collection == id => Some(&mark.span),
            DeltaEdit::Replace(page) if delta.collection == id => Some(&page.ticket.span),
            _ => None,
        });
        let mut spans = mark.into_iter().chain(updates).peekable();
        if spans.peek().is_some() {
            update_tickets(lease, collection, tickets);
        }
        let cut = |cut| collection.cut_key(&lease.selection_prefix, cut);
        let (Ok(low), Ok(high)) = (cut(&lease.view.low.cut), cut(&lease.view.high.cut)) else {
            return;
        };
        if spans.filter(|span| span.prefix == lease.selection_prefix).any(
        |span| matches!((cut(&span.lo), cut(&span.hi)), (Ok(a), Ok(b)) if a <= high && low <= b),
    ) {
        lease.coverage = true;
        lease.refresh = true;
        lease.points.clear();
        lease.point_bytes = 0;
    }
        if lease.coverage {
            return;
        }
        let Some((_, batch)) = commit else { return };
        let order = [family_key(id, 2, true), lease.selection.1.clone()].concat();
        let same_selection =
            lease.demand.collection == id && lease.demand.prefix == lease.selection_prefix;
        let tracked = match &lease.demand.anchor {
            Anchor::At(at) if same_selection => primary_key(collection, &at.identity.key).ok(),
            _ => None,
        };
        let entering: Set<_> = batch
            .entries()
            .filter_map(|(key, value)| {
                let position = value.and(key.strip_prefix(order.as_slice()))?.get(8..)?;
                (low.as_slice() < position && position < high.as_slice())
                    .then(|| primary_from_position(collection, position).expect("staged position"))
            })
            .collect();
        let puts =
            marker(collection).map(|mark| (mark.puts)(collection, &collection_prefix(id), batch));
        for (key, value) in batch.entries() {
            if lease.view.keys.contains(key)
                || entering.contains(key)
                || lease.points.contains(key)
                || tracked.as_deref() == Some(key)
            {
                lease.refresh = true;
                lease.record(
                    marker(collection),
                    key,
                    value,
                    puts.as_ref().map_or_else(Vec::new, |puts| puts(key)),
                    tracked.as_deref() == Some(key),
                );
            }
        }
    }
}

fn update_tickets(lease: &mut Lease, collection: &Collection<'_>, tickets: &Tickets) {
    for (edge, forward) in [(&lease.view.low, false), (&lease.view.high, true)] {
        if !matches!(edge.state, EdgeState::Loading | EdgeState::Hole) {
            continue;
        }
        let Ok(cut) = collection.cut_key(&lease.selection_prefix, &edge.cut) else {
            continue;
        };
        if tickets.covers(collection.id, &lease.selection.1, &cut, forward)
            != (edge.state == EdgeState::Loading)
        {
            lease.refresh = true;
            lease.coverage = true;
            lease.points.clear();
            lease.point_bytes = 0;
        }
    }
}

pub(super) struct Point {
    pub position: Option<Position>,
    pub body: Body,
}

pub(super) enum Body {
    Deleted,
    /// The record, and each field apart the same commit put, in descriptor order.
    Ready(Vec<u8>, Vec<Option<Vec<u8>>>),
    Gather,
}

impl Body {
    fn bytes(&self) -> usize {
        match self {
            Self::Ready(record, fields) => {
                record.len() + fields.iter().flatten().map(Vec::len).sum::<usize>()
            }
            Self::Deleted | Self::Gather => 0,
        }
    }
}

impl Lease {
    fn record(
        &mut self,
        apart: Option<&Apart>,
        key: &[u8],
        value: Option<&[u8]>,
        mut fields: Vec<Option<Vec<u8>>>,
        tracked: bool,
    ) {
        let mut position = None;
        if let Some(old) = self.points.remove(key) {
            self.point_bytes -= old.body.bytes();
            position = old.position;
            // A field the newer commit did not put is unchanged since the older commit put it.
            if let (Body::Ready(_, older), Some(_)) = (old.body, value) {
                for (field, older) in fields.iter_mut().zip(older) {
                    if field.is_none() {
                        *field = older;
                    }
                }
            }
        }
        if let Some(bytes) = value {
            let record = PrimaryRecord::decode(bytes, apart).expect("staged primary");
            if record.position.order.starts_with(&self.selection_prefix) {
                position = Some(record.position);
            }
        }
        if tracked {
            if let (Anchor::At(anchor), Some(position)) = (&mut self.demand.anchor, &position) {
                anchor.position.clone_from(position);
            }
        }
        let body = match value {
            None => Body::Deleted,
            Some(bytes) => {
                let size = bytes.len() + fields.iter().flatten().map(Vec::len).sum::<usize>();
                if self.point_bytes + size <= super::run::BYTE_CAP {
                    self.point_bytes += size;
                    Body::Ready(bytes.to_vec(), fields)
                } else {
                    Body::Gather
                }
            }
        };
        self.points.insert(key.to_vec(), Point { position, body });
    }
}

pub(super) fn diff(old: &View, next: &View) -> Edits {
    let mut working: Vec<_> = old.rows.iter().collect();
    let mut edits = Vec::new();
    for i in (0..working.len()).rev() {
        if !next.keys.contains(&working[i].1.key) {
            let (_, row) = working.remove(i);
            edits.push(Edit::Delete(Delete {
                index: i as u32,
                identity: row.value.at.identity.clone(),
            }));
        }
    }
    for (pos, row) in next.rows.iter() {
        if let Some(old_position) = old.keys.get(&row.key) {
            if old.rows[old_position].value.at != row.value.at {
                let i = working
                    .binary_search_by(|(other, _)| other.cmp(&old_position))
                    .expect("retained position");
                let (_, old) = working.remove(i);
                let to = working.partition_point(|(other, _)| other < &pos);
                working.insert(to, (pos, old));
                edits.push(Edit::Move(Move {
                    from: i as u32,
                    to: to as u32,
                    at: row.value.at.clone(),
                }));
            }
        } else {
            let index = working.partition_point(|(other, _)| other < &pos);
            working.insert(index, (pos, row));
            edits.push(Edit::Insert(Insert {
                index: index as u32,
                row: row.value.clone(),
            }));
        }
    }
    for (index, ((_, old), row)) in working.into_iter().zip(next.rows.values()).enumerate() {
        if !Arc::ptr_eq(old, row) && old.value.row != row.value.row {
            edits.push(Edit::Update(Update {
                index: index as u32,
                row: row.value.clone(),
            }));
        }
    }
    edits
}
