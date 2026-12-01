//! Only a mounted window renders its keyed row templates. A logical key keeps its
//! measured extent when its wrapper leaves the scene.
use super::*;
use crate::lists::index::{IndexError, SizeIndex};
use crate::lists::Options;
use exact_core::keyed::tree::{self, Node, Placed};
use exact_core_regions::template::Keyed;
use exact_plan::NodesId;
use std::{any::Any, cell::RefCell, ops::Range, rc::Rc};

mod feedback;
mod generations;
pub use feedback::WindowFeedback;
mod nodes;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Child {
    Row(usize),
    Space(usize, f64),
}
#[derive(Clone)]
struct Mounted {
    child: Child,
    slot: Option<SlotId>,
    reads: BTreeSet<usize>,
}
#[derive(Clone)]
struct List {
    region: u32,
    options: Options,
    items: Rc<Vec<Keyed>>,
    index: Rc<RefCell<SizeIndex>>,
    subject: BTreeSet<usize>,
    body_reads: BTreeSet<usize>,
    zeroes: Rc<RefCell<Zeroes>>,
    mounted: Vec<Mounted>,
    port: Option<(f64, f64)>,
    offset: f64,
    edge_armed: bool,
    mounts: generations::Mounts,
}
/// The keys of rows measured at zero height. A list and the copy a turn stages share
/// them, as they share the size index, and each change is made in place: while a turn
/// is armed it is journaled, and a refused turn undoes it, so a report's work is the
/// window's and not the set's.
#[derive(Default)]
struct Zeroes {
    keys: BTreeSet<String>,
    /// Each change of an armed turn: the key, and whether it was held before.
    undo: Option<Vec<(String, bool)>>,
}

impl Zeroes {
    fn arm(&mut self) {
        self.undo.get_or_insert_with(Vec::new);
    }
    fn disarm(&mut self) {
        self.undo = None;
    }
    fn rollback(&mut self) {
        for (key, held) in self.undo.take().into_iter().flatten().rev() {
            if held {
                self.keys.insert(key);
            } else {
                self.keys.remove(&key);
            }
        }
    }
    fn contains(&self, key: &str) -> bool {
        self.keys.contains(key)
    }
    fn insert(&mut self, key: &str) {
        if self.keys.insert(key.to_owned()) {
            if let Some(undo) = &mut self.undo {
                undo.push((key.to_owned(), false));
            }
        }
    }
    fn remove(&mut self, key: &str) {
        if let Some(key) = self.keys.take(key) {
            if let Some(undo) = &mut self.undo {
                undo.push((key, true));
            }
        }
    }
    /// Every key, each removed.
    fn take(&mut self) -> Vec<String> {
        let keys: Vec<String> = std::mem::take(&mut self.keys).into_iter().collect();
        if let Some(undo) = &mut self.undo {
            undo.extend(keys.iter().map(|k| (k.clone(), true)));
        }
        keys
    }
}

/// The outer core turn can still refuse after the list has staged its patch.
struct IndexTurn(Rc<RefCell<SizeIndex>>, Rc<RefCell<Zeroes>>);

impl IndexTurn {
    fn arm(list: &List) -> Self {
        list.index.borrow_mut().arm();
        list.zeroes.borrow_mut().arm();
        Self(list.index.clone(), list.zeroes.clone())
    }
}
impl Drop for IndexTurn {
    fn drop(&mut self) {
        self.0.borrow_mut().rollback();
        self.1.borrow_mut().rollback();
    }
}

struct Patch {
    index_turn: Option<IndexTurn>,
    #[cfg(test)]
    rendered: usize,
    list: List,
    removed: Vec<String>,
    dropped: Vec<SlotId>,
    live: Instances<Value>,
}
fn corrupt(_: IndexError) -> Trap {
    Trap::Malformed { pc: 0 }
}
fn list(value: &dyn Any) -> &List {
    value.downcast_ref().expect("list window")
}
fn list_mut(value: &mut dyn Any) -> &mut List {
    value.downcast_mut().expect("list window")
}

pub(super) fn select(
    p: &Plan,
    parent: NodesId,
    mut link: crate::RegionLinks,
) -> crate::RegionLinks {
    if crate::lists::enabled(p, parent) {
        if let Some(k) = link.kept.as_mut() {
            k.fns = FNS
        }
    }
    link
}
const FNS: rows::Fns = rows::Fns {
    whole: |program, p, region, scope, previous, writes, live| {
        let options = Options::read(
            p,
            p.regions[region as usize]
                .parent
                .ok_or(Trap::Malformed { pc: 0 })?,
        )
        .map_err(|_| Trap::Malformed { pc: 0 })?;
        let index = SizeIndex::new(options.estimate).map_err(corrupt)?;
        let mut list = List {
            region,
            options,
            items: Default::default(),
            index: Rc::new(RefCell::new(index)),
            subject: Default::default(),
            body_reads: Default::default(),
            zeroes: Default::default(),
            mounted: vec![],
            port: None,
            offset: 0.,
            edge_armed: true,
            mounts: Default::default(),
        };
        list.replace(program, p, scope, false)?;
        let mut nodes = Vec::new();
        for child in list.children()? {
            let (node, reads) = list.render(child, program, p, scope, previous, writes, live)?;
            list.body_reads.extend(&reads);
            nodes.push(node);
            list.mounted.push(Mounted {
                child,
                slot: None,
                reads,
            });
        }
        Ok((nodes, Box::new(list)))
    },
    placed: |stored, turn, parent| {
        let l = list_mut(stored);
        l.placed(turn, parent);
        for m in &l.mounted {
            for id in generations::subtree(turn, m.slot.unwrap()) {
                l.mounts.live.insert(id, 1);
            }
        }
    },
    turn: |stored, program, p, turn, parent, scope, changed, previous, writes| {
        let old = list(stored);
        let mut next = old.clone();
        let body_changed = !old.body_reads.is_disjoint(changed);
        let subject_changed = !old.subject.is_disjoint(changed);
        let index_turn = (subject_changed || body_changed).then(|| IndexTurn::arm(old));
        if subject_changed {
            next.replace(program, p, scope, body_changed)?;
            turn.table_work()
                .count(|c| c.keys_compared += next.items.len() as u64);
        } else if body_changed {
            next.invalidate(&mut old.index.borrow_mut())
                .map_err(corrupt)?;
        }
        let mut patch = next.update(
            old, program, p, turn, parent, scope, changed, previous, writes,
        )?;
        patch.index_turn = index_turn;
        Ok(Some(Box::new(patch)))
    },
    install: |stored, patch, live| {
        let patch = *patch.downcast::<Patch>().expect("window patch");
        patch.install(list_mut(stored), live);
    },
    reads_any: |stored, cells| {
        let list = list(stored);
        !list.subject.is_disjoint(cells) || !list.body_reads.is_disjoint(cells)
    },
    reads_index: rows::reads_index,
    #[cfg(test)]
    rendered: |patch| {
        patch
            .downcast_ref::<Patch>()
            .expect("window patch")
            .rendered
    },
    #[cfg(debug_assertions)]
    describe: |stored, out| {
        use std::fmt::Write;
        let l = list(stored);
        writeln!(
            out,
            "window {} of {} at {}: {:?}",
            l.mounted.len(),
            l.items.len(),
            l.offset,
            l.mounted.iter().map(|m| m.child).collect::<Vec<_>>()
        )
        .unwrap();
    },
};
impl Patch {
    fn install(self, target: &mut List, live: &mut Instances<Value>) {
        if let Some(armed) = self.index_turn {
            armed.0.borrow_mut().disarm();
            armed.1.borrow_mut().disarm();
        }
        live.patch(&self.removed, &self.dropped, self.live);
        *target = self.list;
    }
}
impl List {
    fn replace(
        &mut self,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        body_changed: bool,
    ) -> Result<(), Trap> {
        let earlier = scope.reads().map(std::mem::take);
        let previous_key = |i: usize, key: &Value| {
            let row = self.items.get(i)?;
            (exact_core_eval::equivalent(&row.key, key) && !row.identity.starts_with('d'))
                .then(|| row.identity.clone())
        };
        let items =
            (program.links.occurrences)(program.program, p, self.region, scope, &previous_key)?;
        if let Some(reads) = scope.reads() {
            self.subject = reads.clone();
            if let Some(earlier) = earlier {
                reads.extend(earlier)
            }
        }
        let geometry = self.index.clone();
        let mut index = geometry.borrow_mut();
        let anchor = self
            .port
            .map(|(port, _)| index.capture_anchor(self.offset, port, false))
            .transpose()
            .map_err(corrupt)?;
        index
            .replace_keys(
                items
                    .iter()
                    .map(|r| Rc::from(r.identity.as_str()))
                    .collect(),
            )
            .map_err(corrupt)?;
        let old_last = self
            .items
            .last()
            .and_then(|row| index.position(&row.identity));
        if items.is_empty()
            || old_last.is_some_and(|i| i + 1 < items.len() || items.len() > self.items.len())
        {
            self.edge_armed = true;
        }
        let order_changed = items.len() != self.items.len()
            || items
                .iter()
                .zip(self.items.iter())
                .any(|(new, old)| new.identity != old.identity);
        if order_changed || body_changed {
            self.invalidate(&mut index).map_err(corrupt)?;
        } else {
            for (row, old) in items.iter().zip(self.items.iter()) {
                if !exact_core_eval::equivalent(&old.item, &row.item) {
                    if self.zeroes.borrow().contains(&row.identity) {
                        self.zeroes.borrow_mut().remove(&row.identity);
                        self.revive(&mut index, &row.identity).map_err(corrupt)?;
                    }
                    index.invalidate_row(&row.identity).map_err(corrupt)?;
                }
            }
        }
        if let (Some(anchor), Some((port, _))) = (anchor, self.port) {
            self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
        }
        self.items = Rc::new(items);
        Ok(())
    }
    fn revive(&self, index: &mut SizeIndex, key: &str) -> Result<(), IndexError> {
        if let Some(i) = index.position(key) {
            let token = index
                .measurement_token_at(i)
                .expect("position has an epoch");
            index.set_measured_height_at(i, token, self.options.estimate)?;
        }
        Ok(())
    }
    fn invalidate(&mut self, index: &mut SizeIndex) -> Result<(), IndexError> {
        let keys = self.zeroes.borrow_mut().take();
        for key in &keys {
            self.revive(index, key)?;
        }
        index.invalidate_all()
    }
    fn children(&self) -> Result<Vec<Child>, Trap> {
        let index = self.index.borrow();
        if index.total_height() * 64. > f64::from(i32::MAX) {
            return Err(Trap::Constraint(crate::lists::EXTENT));
        }
        let ranges = match self.port {
            None => vec![0..self.options.initial.min(index.len())],
            Some((port, _)) => {
                index
                    .window(self.offset, port, [None, None])
                    .map_err(corrupt)?
                    .segments
            }
        };
        let mut children = vec![];
        let mut cursor = 0;
        let mut space = 0;
        for Range { start, end } in ranges
            .into_iter()
            .chain(std::iter::once(index.len()..index.len()))
        {
            let gap = index.prefix(start).unwrap() - index.prefix(cursor).unwrap();
            if gap > 0. {
                children.push(Child::Space(space, gap));
                space += 1
            }
            children.extend((start..end).map(Child::Row));
            cursor = end;
        }
        Ok(children)
    }
    fn placed(&mut self, turn: &Turn<'_>, parent: SlotId) {
        let slots = turn.collection(parent).expect("list collection").iter();
        for (m, slot) in self.mounted.iter_mut().zip(slots) {
            m.slot = Some(slot);
        }
    }
    fn key(&self, child: Child) -> String {
        match child {
            Child::Space(i, _) => format!("gap/{i}"),
            Child::Row(i) => format!("row/{}", self.items[i].identity),
        }
    }
    fn render(
        &self,
        child: Child,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
    ) -> Result<(Node<Value>, BTreeSet<usize>), Trap> {
        let (children, reads) = match child {
            Child::Space(..) => (vec![], Default::default()),
            Child::Row(i) => {
                let mut r = (program.links.occurrence)(
                    program.program,
                    p,
                    self.region,
                    "/0",
                    &Context::default(),
                    scope,
                    previous,
                    writes,
                    live,
                    &self.items[i],
                    i,
                    &mut None,
                )?;
                if let Some(theme) = program.theme {
                    (theme.rows)(p, &mut r.nodes)
                }
                (r.nodes, r.reads)
            }
        };
        Ok((nodes::view(self, child, children), reads))
    }
    fn update(
        mut self,
        old: &List,
        program: &rows::Program<'_>,
        p: &Plan,
        turn: &mut Turn<'_>,
        parent: SlotId,
        scope: &mut dyn Scope,
        changed: &BTreeSet<usize>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
    ) -> Result<Patch, rows::Failure> {
        #[cfg(test)]
        let mut rendered = 0;
        let children = self.children()?;
        let mut order = old
            .mounted
            .iter()
            .map(|m| old.key(m.child))
            .collect::<Vec<_>>();
        let mut kept = order
            .iter()
            .cloned()
            .zip(&old.mounted)
            .collect::<BTreeMap<_, _>>();
        let desired: BTreeSet<_> = children.iter().map(|&c| self.key(c)).collect();
        let mut live = Instances::default();
        let mut removed = vec![];
        let mut dropped = vec![];
        let mut edits = vec![];
        let mut retired = Vec::new();
        order.retain(|key| {
            if desired.contains(key) {
                return true;
            }
            let m = kept.remove(key).unwrap();
            let id = m.slot.unwrap();
            edits.push(Placed::Delete(id));
            let nodes = generations::subtree(turn, id);
            dropped.extend_from_slice(&nodes);
            retired.push((m.child, nodes));
            if let Child::Row(i) = m.child {
                let key = &old.items[i].identity;
                removed.push(format!("/0:{}:{key}", key.len()));
            }
            false
        });
        self.mounted.clear();
        for (i, child) in children.into_iter().enumerate() {
            let key = self.key(child);
            let held = kept.get(&key).copied();
            let update = match (held.map(|m| m.child), child) {
                (Some(Child::Row(a)), Child::Row(b)) => {
                    !Rc::ptr_eq(&self.items, &old.items)
                        && (a != b && program.positions
                            || !exact_core_eval::equivalent(
                                &self.items[b].item,
                                &old.items[a].item,
                            ))
                        || held.is_some_and(|m| !m.reads.is_disjoint(changed))
                        || !writes.is_empty()
                }
                (a, b) => a != Some(b),
            };
            let slot = held.and_then(|m| m.slot);
            if let Some(id) = slot {
                if order.get(i) != Some(&key) {
                    let from = order.iter().position(|v| v == &key).unwrap();
                    order.remove(from);
                    order.insert(i, key.clone());
                    edits.push(Placed::Move { id, to: i as u32 });
                }
            } else {
                order.insert(i, key);
            }
            let reads = if update {
                let (node, reads) =
                    self.render(child, program, p, scope, previous, writes, &mut live)?;
                self.body_reads.extend(&reads);
                #[cfg(test)]
                {
                    rendered += rows::subtree_size(std::slice::from_ref(&node));
                }
                edits.push(match slot {
                    Some(id) => Placed::Update { id, node },
                    None => Placed::Insert { at: i as u32, node },
                });
                turn.table_work()
                    .count(|c| c.rows_rendered += u64::from(matches!(child, Child::Row(_))));
                reads
            } else {
                if let (Some(Child::Row(a)), Child::Row(b)) = (held.map(|m| m.child), child) {
                    if a != b || self.items.len() != old.items.len() {
                        tree::publish_fields(
                            turn,
                            slot.unwrap(),
                            nodes::view(&self, child, Vec::new()).fields,
                            previous,
                            &mut live,
                            program.publish,
                        )?;
                    }
                }
                held.unwrap().reads.clone()
            };
            self.mounted.push(Mounted { child, slot, reads });
        }
        tree::place(
            turn,
            parent,
            edits,
            previous,
            &mut live,
            Value::text,
            program.publish,
        )?;
        self.placed(turn, parent);
        self.mounts.exchange(
            &self.mounted,
            &old.items,
            &self.index.borrow(),
            retired,
            turn,
        )?;
        Ok(Patch {
            index_turn: None,
            #[cfg(test)]
            rendered,
            list: self,
            live,
            removed,
            dropped,
        })
    }
}

impl<const DATA: bool, const SELECT: u16> Session<'_, DATA, SELECT> {
    pub(in crate::state) fn list_generations(&self) -> Option<&BTreeMap<SlotId, u32>> {
        if SELECT & crate::LISTS == 0 {
            return None;
        }
        let held = &self.state.as_ref()?.region.as_ref()?.rows.as_ref()?.1;
        Some(&held.downcast_ref::<List>()?.mounts.live)
    }
    pub fn shown_target(
        &self,
        numbers: &exact_core::scene_names::NodeNumbers,
        node: u32,
        generation: u32,
    ) -> Option<SlotId> {
        let reader = self.reader();
        if SELECT & crate::LISTS != 0 {
            let id = numbers.resolve(&reader, node)?;
            if let Some(stamp) = self.list_generations().and_then(|m| m.get(&id)) {
                return (*stamp == generation).then_some(id);
            }
        }
        numbers.target(&reader, node, generation)
    }
}

#[cfg(test)]
mod work_tests;
