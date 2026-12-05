//! Only a mounted window renders its keyed row templates. A logical key keeps its
//! measured extent when its wrapper leaves the scene.
use super::*;
use crate::lists::index::{IndexError, SizeIndex};
use crate::lists::Options;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::rc::Rc;
use core::{any::Any, cell::RefCell, ops::Range};
use exact_core::keyed::tree::{self, Node, Placed};
use exact_core_regions::template::Keyed;
use exact_plan::NodesId;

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
    /// Prepended rows in reverse logical order (`prefix.last()` is logical index 0).
    prefix: Rc<Vec<Keyed>>,
    /// Appended rows in forward logical order.
    suffix: Rc<Vec<Keyed>>,
    /// The rows whose keys a turn ran while the order stood, by index: a staged list
    /// reads them over `items`, and installing folds them in, so a turn that changes one
    /// row's item copies no other row.
    fresh: Vec<(usize, Keyed)>,
    /// Staged end pushes and pops, folded into `prefix` and `suffix` on commit.
    staged_prefix: Vec<Keyed>,
    staged_suffix: Vec<Keyed>,
    staged_pop_front: usize,
    staged_pop_back: usize,
    /// Whether any kept row carries a numbered duplicate identity (`d<n>:...`).
    duplicates: bool,
    index: Rc<RefCell<SizeIndex>>,
    subject: BTreeSet<usize>,
    body_reads: BTreeSet<usize>,
    zeroes: Rc<RefCell<Zeroes>>,
    mounted: Vec<Mounted>,
    /// The port's height and width and the session's body at the last report: what the
    /// measured heights were measured under.
    port: Option<(f64, f64, exact_core::style_ir::BodyFont)>,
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
        let keys: Vec<String> = core::mem::take(&mut self.keys).into_iter().collect();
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
            prefix: Default::default(),
            suffix: Default::default(),
            fresh: Vec::new(),
            staged_prefix: Vec::new(),
            staged_suffix: Vec::new(),
            staged_pop_front: 0,
            staged_pop_back: 0,
            duplicates: false,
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
        list.fold();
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
            let (keys, visits) = next.replace(program, p, scope, body_changed)?;
            turn.table_work().count(|c| {
                c.keys_compared += keys;
                c.rows_visited += visits;
            });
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
        use core::fmt::Write;
        let l = list(stored);
        writeln!(
            out,
            "window {} of {} at {}: {:?}",
            l.mounted.len(),
            l.len(),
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
        target.fold();
    }
}

/// The membership as a turn's keys read it, with the count of rows read, which a
/// development build keeps.
struct Standing<'r>(&'r List, &'r SizeIndex, core::cell::Cell<u64>);
impl Standing<'_> {
    fn visit(&self) {
        #[cfg(debug_assertions)]
        self.2.set(self.2.get() + 1);
    }
}
impl exact_core_regions::template::Kept for Standing<'_> {
    /// Reads the row `stands` read at the same index, so it counts no visit.
    fn identity(&self, index: usize, key: &Value) -> Option<String> {
        let row = self.0.get_row(index)?;
        exact_core_eval::equivalent(&row.key, key).then(|| row.identity.clone())
    }
    fn stands(&self, index: usize, item: &Value) -> Option<usize> {
        let row = self.0.get_row(index)?;
        self.visit();
        (row.own && rows::identical(&row.item, item)).then_some(row.bytes)
    }
    fn at(&self, index: usize) -> &str {
        self.visit();
        &self.0.row(index).identity
    }
    fn unique_len(&self) -> Option<usize> {
        (!self.0.duplicates).then_some(self.0.len())
    }
    fn identity_index(&self, id: &str) -> Option<usize> {
        self.1.position(id)
    }
}

impl List {
    fn len(&self) -> usize {
        self.staged_prefix.len()
            + (self.prefix.len() - self.staged_pop_front)
            + self.items.len()
            + (self.suffix.len() - self.staged_pop_back)
            + self.staged_suffix.len()
    }
    fn get_row(&self, index: usize) -> Option<&Keyed> {
        if let Ok(at) = self.fresh.binary_search_by_key(&index, |(i, _)| *i) {
            return Some(&self.fresh[at].1);
        }
        let sp = self.staged_prefix.len();
        if index < sp {
            return Some(&self.staged_prefix[sp - 1 - index]);
        }
        let mut at = index - sp;
        let p = self.prefix.len() - self.staged_pop_front;
        if at < p {
            return Some(&self.prefix[p - 1 - at]);
        }
        at -= p;
        if at < self.items.len() {
            return Some(&self.items[at]);
        }
        at -= self.items.len();
        let s = self.suffix.len() - self.staged_pop_back;
        if at < s {
            return Some(&self.suffix[at]);
        }
        at -= s;
        self.staged_suffix.get(at)
    }
    /// The row at `index` as this list holds it: the one a turn's key ran, or the kept one.
    fn row(&self, index: usize) -> &Keyed {
        self.get_row(index).expect("list row in bounds")
    }
    /// Whether this staged list's rows are other than `old`'s.
    fn differs(&self, old: &List) -> bool {
        !Rc::ptr_eq(&self.items, &old.items)
            || !self.fresh.is_empty()
            || !self.staged_prefix.is_empty()
            || !self.staged_suffix.is_empty()
            || self.staged_pop_front != 0
            || self.staged_pop_back != 0
    }
    /// Take the rows whose keys ran or were pushed/popped into the membership, in place
    /// once this list alone holds it.
    fn fold(&mut self) {
        if self.staged_pop_front > 0 {
            let prefix = Rc::make_mut(&mut self.prefix);
            let keep = prefix.len() - self.staged_pop_front;
            prefix.truncate(keep);
            self.staged_pop_front = 0;
        }
        if !self.staged_prefix.is_empty() {
            Rc::make_mut(&mut self.prefix).extend(self.staged_prefix.drain(..));
        }
        if self.staged_pop_back > 0 {
            let suffix = Rc::make_mut(&mut self.suffix);
            let keep = suffix.len() - self.staged_pop_back;
            suffix.truncate(keep);
            self.staged_pop_back = 0;
        }
        if !self.staged_suffix.is_empty() {
            Rc::make_mut(&mut self.suffix).extend(self.staged_suffix.drain(..));
        }
        if self.fresh.is_empty() {
            return;
        }
        let p = self.prefix.len();
        let mid = self.items.len();
        for (index, row) in self.fresh.drain(..) {
            if index < p {
                Rc::make_mut(&mut self.prefix)[p - 1 - index] = row;
            } else if index < p + mid {
                Rc::make_mut(&mut self.items)[index - p] = row;
            } else {
                Rc::make_mut(&mut self.suffix)[index - p - mid] = row;
            }
        }
    }
    /// Read the subject again and take its rows. Returns the keys the turn compared and the
    /// kept rows it read: while the order stands or only ends are added/removed, work and
    /// allocation stay proportional to the changed rows; a general reorder rebuilds the index.
    fn replace(
        &mut self,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        body_changed: bool,
    ) -> Result<(u64, u64), Trap> {
        let earlier = scope.reads().map(core::mem::take);
        let geometry = self.index.clone();
        let (found, mut visits) = {
            let index = geometry.borrow();
            let kept = Standing(self, &index, Default::default());
            let found = (program.links.occurrences)(program.program, p, self.region, scope, &kept)?;
            (found, kept.2.get())
        };
        if let Some(reads) = scope.reads() {
            self.subject = reads.clone();
            if let Some(earlier) = earlier {
                reads.extend(earlier)
            }
        }
        let mut index = geometry.borrow_mut();
        let anchor = self
            .port
            .map(|(port, ..)| index.capture_anchor(self.offset, port, false))
            .transpose()
            .map_err(corrupt)?;
        let old_len = self.len();
        // Fast path: pure end append, prepend, or end trim with unique, item-only keys.
        if let Some(runs) = found.runs.as_deref() {
            if let &[(old_start, new_start, count)] = runs {
                // Pure append: `old_start == 0, new_start == 0, count == old_len < found.len`.
                if old_start == 0 && new_start == 0 && count == old_len && found.len > old_len {
                    let ran = found.keyed.len() as u64;
                    for (_, row) in found.keyed {
                        index
                            .push_back(Rc::from(row.identity.as_str()))
                            .map_err(corrupt)?;
                        self.staged_suffix.push(row);
                    }
                    self.edge_armed = true;
                    if body_changed {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((ran, visits));
                }
                // Pure prepend: `old_start == 0, new_start == delta, count == old_len`.
                if old_start == 0
                    && count == old_len
                    && new_start > 0
                    && old_len + new_start == found.len
                {
                    let ran = found.keyed.len() as u64;
                    for (_, row) in found.keyed.into_iter().rev() {
                        index
                            .push_front(Rc::from(row.identity.as_str()))
                            .map_err(corrupt)?;
                        self.staged_prefix.push(row);
                    }
                    if body_changed || program.positions {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((ran, visits));
                }
                // Pure pop_back from suffix buffer.
                if old_start == 0
                    && new_start == 0
                    && count == found.len
                    && found.len < old_len
                    && old_len - found.len <= self.suffix.len() - self.staged_pop_back
                {
                    let pop = old_len - found.len;
                    for _ in 0..pop {
                        index.pop_back().map_err(corrupt)?;
                    }
                    self.staged_pop_back += pop;
                    if body_changed {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((0, visits));
                }
                // Pure pop_front from prefix buffer.
                if new_start == 0
                    && count == found.len
                    && old_start > 0
                    && found.len + old_start == old_len
                    && old_start <= self.prefix.len() - self.staged_pop_front
                {
                    for _ in 0..old_start {
                        index.pop_front().map_err(corrupt)?;
                    }
                    self.staged_pop_front += old_start;
                    if body_changed || program.positions {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((0, visits));
                }
            }
        }
        // The keys and their order stand: the index holds them already, and only a row
        // whose key ran can hold another item.
        let stands = found.len == old_len
            && found.runs.is_none()
            && (found.keyed.iter()).all(|(i, row)| row.identity == self.row(*i).identity);
        if stands {
            if found.len == 0 {
                self.edge_armed = true;
            }
            if body_changed {
                self.invalidate(&mut index).map_err(corrupt)?;
            } else {
                for (i, row) in &found.keyed {
                    if !exact_core_eval::equivalent(&self.row(*i).item, &row.item) {
                        if self.zeroes.borrow().contains(&row.identity) {
                            self.zeroes.borrow_mut().remove(&row.identity);
                            self.revive(&mut index, &row.identity).map_err(corrupt)?;
                        }
                        index.invalidate_row(&row.identity).map_err(corrupt)?;
                    }
                }
            }
            if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
            }
            let ran = found.keyed.len() as u64;
            self.fresh = found.keyed;
            return Ok((ran, visits));
        }
        let mut items = Vec::with_capacity(found.len);
        if let Some(runs) = found.runs {
            let mut keyed = found.keyed.into_iter().peekable();
            let mut run_iter = runs.into_iter().peekable();
            while items.len() < found.len {
                let at = items.len();
                if keyed.peek().is_some_and(|(i, _)| *i == at) {
                    items.push(keyed.next().unwrap().1);
                } else if let Some(&(old_s, new_s, len)) = run_iter.peek() {
                    if new_s == at {
                        for k in 0..len {
                            items.push(self.row(old_s + k).clone());
                        }
                        visits += len as u64;
                        run_iter.next();
                    } else {
                        unreachable!("unmatched index in runs");
                    }
                } else {
                    unreachable!("unmatched tail in runs");
                }
            }
        } else {
            let mut copied_count = 0u64;
            for (at, row) in found.keyed {
                if items.len() < at {
                    for i in items.len()..at {
                        items.push(self.row(i).clone());
                        copied_count += 1;
                    }
                }
                items.push(row);
            }
            if items.len() < found.len {
                for i in items.len()..found.len {
                    items.push(self.row(i).clone());
                    copied_count += 1;
                }
            }
            visits += copied_count;
        }
        let keys = items.iter().map(|r| Rc::from(r.identity.as_str()));
        index.replace_keys(keys.collect()).map_err(corrupt)?;
        let old_last = (old_len > 0)
            .then(|| self.row(old_len - 1))
            .and_then(|row| index.position(&row.identity));
        if items.is_empty()
            || old_last.is_some_and(|i| i + 1 < items.len() || items.len() > old_len)
        {
            self.edge_armed = true;
        }
        self.invalidate(&mut index).map_err(corrupt)?;
        if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
            self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
        }
        let keys = items.len() as u64;
        self.duplicates = items.iter().any(|r| r.identity.starts_with('d'));
        self.items = Rc::new(items);
        self.prefix = Default::default();
        self.suffix = Default::default();
        self.staged_prefix.clear();
        self.staged_suffix.clear();
        self.staged_pop_front = 0;
        self.staged_pop_back = 0;
        Ok((keys, visits))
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
            Some((port, ..)) => {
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
            .chain(core::iter::once(index.len()..index.len()))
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
            Child::Row(i) => format!("row/{}", self.row(i).identity),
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
                    self.row(i),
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
            retired.push(nodes);
            if let Child::Row(i) = m.child {
                let key = &old.row(i).identity;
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
                    self.differs(old)
                        && (a != b && program.positions
                            || !exact_core_eval::equivalent(&self.row(b).item, &old.row(a).item))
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
                    rendered += rows::subtree_size(core::slice::from_ref(&node));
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
                    if a != b || self.len() != old.len() {
                        tree::publish_fields(
                            turn,
                            slot.unwrap(),
                            nodes::view(&self, child, Vec::new()).fields,
                            previous,
                            &mut live,
                            crate::held,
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
            crate::held,
            program.publish,
        )?;
        self.placed(turn, parent);
        self.mounts.exchange(&self.mounted, retired, turn);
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

impl<const DATA: bool, const SELECT: u16> Session<DATA, SELECT> {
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
