//! Typed source payloads and the subscriptions a compiled body actually read.
//! A candidate carries the changed sources and prepares both directions of
//! each changed edge before the session publishes the turn.
use super::{CellId, DemandValue};
use crate::{CoreFault, CoreSession, Turn};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec,
    vec::Vec,
};

pub struct Source<V> {
    pub cell: Option<CellId>,
    pub value: V,
}
pub struct Binding<B, D> {
    pub body: B,
    pub target: D,
    pub reads: BTreeSet<usize>,
}
pub struct Bindings<V, B, D> {
    pub slots: Vec<Source<V>>,
    pub bindings: Vec<Binding<B, D>>,
    pub readers: Vec<Readers>,
}

/// The bindings that read one source. A copy shares every path it does not write, so a
/// turn stages a changed set before commit and installation only moves it.
#[derive(Clone, Default)]
pub struct Readers(crate::directory::Directory<()>);
impl Readers {
    pub fn insert(&mut self, binding: usize) {
        self.0.put(binding as u64, ());
    }
    pub fn remove(&mut self, binding: usize) {
        self.0.remove(binding as u64);
    }
    pub fn contains(&self, binding: usize) -> bool {
        self.0.get(binding as u64).is_some()
    }
    /// The readers in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().map(|(binding, _)| binding as usize)
    }
}
impl<V, B, D> Bindings<V, B, D> {
    pub fn new(sources: usize) -> Self {
        Self {
            slots: Vec::new(),
            bindings: Vec::new(),
            readers: vec![Readers::default(); sources + 1],
        }
    }
    pub fn clock_source(&self) -> usize {
        self.readers.len() - 1
    }
    /// Subscribers woken by the session clock advancing in this candidate.
    pub fn clock_readers(&self, changed: bool) -> BTreeSet<usize> {
        if changed {
            self.readers[self.clock_source()].iter().collect()
        } else {
            BTreeSet::new()
        }
    }
    /// Read the candidate value, falling back to the committed source, and subscribe.
    pub fn read<'a>(
        &'a self,
        id: usize,
        changes: &'a BTreeMap<usize, V>,
        reads: &mut BTreeSet<usize>,
    ) -> Option<&'a V> {
        let slot = self.slots.get(id)?;
        reads.insert(id);
        Some(changes.get(&id).unwrap_or(&slot.value))
    }
    pub fn source(&mut self, core: &mut CoreSession, value: V) -> Result<u32, CoreFault> {
        let id = u32::try_from(self.slots.len()).map_err(|_| CoreFault::OutOfBounds)?;
        let cell = core.source(DemandValue::Bool(false))?;
        self.slots.push(Source {
            cell: Some(cell),
            value,
        });
        Ok(id)
    }
    pub fn subscribe(&mut self, binding: Binding<B, D>) {
        for &id in &binding.reads {
            self.readers[id].insert(self.bindings.len());
        }
        self.bindings.push(binding);
    }
}
impl<V, B, D> Default for Bindings<V, B, D> {
    fn default() -> Self {
        Self::new(0)
    }
}
/// A turn's changed sources and its subscription edits. Each edit writes one path of a
/// shared copy of the source's readers, so a binding that starts or stops reading a source
/// costs one path however many other bindings read it.
pub struct Candidate<V> {
    pub changes: BTreeMap<usize, V>,
    dependencies: BTreeMap<usize, BTreeSet<usize>>,
    /// For each source whose readers change, the set to install.
    readers: BTreeMap<usize, Readers>,
    /// Reader entries this candidate has staged, counted in development builds.
    #[cfg(debug_assertions)]
    staged: usize,
    #[cfg(all(test, debug_assertions))]
    pub(crate) copy_seed: bool,
}
impl<V> Default for Candidate<V> {
    fn default() -> Self {
        Self {
            changes: BTreeMap::new(),
            dependencies: BTreeMap::new(),
            readers: BTreeMap::new(),
            #[cfg(debug_assertions)]
            staged: 0,
            #[cfg(all(test, debug_assertions))]
            copy_seed: false,
        }
    }
}
impl<V> Candidate<V> {
    /// Authored slots precede the graph's private derive cells.
    pub fn written(&self, slots: usize) -> impl Iterator<Item = u32> + '_ {
        self.changes.range(..slots).map(|(&index, _)| index as u32)
    }
    pub fn stage<B, D>(
        &mut self,
        sources: &Bindings<V, B, D>,
        turn: &mut Turn<'_>,
        id: usize,
        value: V,
        affected: &mut BTreeSet<usize>,
        equal: fn(&V, &V) -> bool,
    ) -> Result<(), CoreFault> {
        let slot = &sources.slots[id];
        let previous = self.changes.get(&id);
        if equal(previous.unwrap_or(&slot.value), &value) {
            return Ok(());
        }
        let changed = !equal(&slot.value, &value);
        if changed != previous.is_some() {
            let cell = slot.cell.ok_or(CoreFault::StaleScope)?;
            let before = turn.read_cell(cell)? == DemandValue::Bool(true);
            let next = if changed { !before } else { before };
            turn.write_cell(cell, DemandValue::Bool(next))?;
        }
        affected.extend(sources.readers[id].iter());
        if changed {
            self.changes.insert(id, value);
        } else {
            self.changes.remove(&id);
        }
        Ok(())
    }
    pub fn subscribe<B, D>(
        &mut self,
        graph: &Bindings<V, B, D>,
        index: usize,
        reads: BTreeSet<usize>,
    ) {
        for &id in reads.symmetric_difference(&graph.bindings[index].reads) {
            #[cfg(all(test, debug_assertions))]
            if self.copy_seed {
                let copy: Vec<usize> = graph.readers[id].iter().collect();
                self.staged += copy.len();
            }
            let set = self
                .readers
                .entry(id)
                .or_insert_with(|| graph.readers[id].clone());
            if reads.contains(&id) {
                set.insert(index);
            } else {
                set.remove(index);
            }
            #[cfg(debug_assertions)]
            {
                self.staged += 1;
            }
        }
        self.dependencies.insert(index, reads);
    }
    pub fn reads<'a, B, D>(
        &'a self,
        graph: &'a Bindings<V, B, D>,
        binding: usize,
    ) -> &'a BTreeSet<usize> {
        self.dependencies
            .get(&binding)
            .unwrap_or(&graph.bindings[binding].reads)
    }
    /// Reader entries staged so far; zero in release builds.
    pub fn staged(&self) -> usize {
        #[cfg(debug_assertions)]
        return self.staged;
        #[cfg(not(debug_assertions))]
        0
    }
    pub fn install<B, D>(self, graph: &mut Bindings<V, B, D>) {
        for (id, value) in self.changes {
            graph.slots[id].value = value;
        }
        for (id, readers) in self.readers {
            graph.readers[id] = readers;
        }
        for (index, reads) in self.dependencies {
            graph.bindings[index].reads = reads;
        }
    }
}

/// Static dependencies of a set of compiled bodies, in declaration order.
pub struct DependencyOrder {
    successors: Vec<Vec<usize>>,
    needed: Vec<usize>,
}
impl DependencyOrder {
    pub fn new(n: usize) -> Self {
        Self {
            successors: vec![Vec::new(); n],
            needed: vec![0; n],
        }
    }
    pub fn reads(&mut self, body: usize, source: usize) {
        self.successors[source].push(body);
        self.needed[body] += 1;
    }
    pub fn finish(self) -> Option<Vec<usize>> {
        let count = self.needed.len();
        let ready = self.resolvable();
        (ready.len() == count).then_some(ready)
    }
    /// Bodies in dependency order, excluding cycles and their dependents.
    pub fn resolvable(mut self) -> Vec<usize> {
        let mut ready: Vec<_> = self
            .needed
            .iter()
            .enumerate()
            .filter_map(|(i, &n)| (n == 0).then_some(i))
            .collect();
        let mut at = 0;
        while let Some(&i) = ready.get(at) {
            for &j in &self.successors[i] {
                self.needed[j] -= 1;
                if self.needed[j] == 0 {
                    ready.push(j);
                }
            }
            at += 1;
        }
        ready
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    /// One label switches its guard to a source `n` other labels already read.
    fn guard_switch(n: usize, copy_seed: bool) -> (usize, Vec<Vec<usize>>) {
        let mut graph = Bindings::<u32, (), ()>::new(2);
        for _ in 0..n {
            graph.subscribe(Binding {
                body: (),
                target: (),
                reads: BTreeSet::from([1]),
            });
        }
        let switching = graph.bindings.len();
        graph.subscribe(Binding {
            body: (),
            target: (),
            reads: BTreeSet::from([0]),
        });
        let mut candidate = Candidate::<u32>::default();
        candidate.copy_seed = copy_seed;
        candidate.subscribe(&graph, switching, BTreeSet::from([1]));
        let staged = candidate.staged();
        candidate.install(&mut graph);
        (
            staged,
            graph.readers.iter().map(|r| r.iter().collect()).collect(),
        )
    }

    #[test]
    fn a_guard_switch_stages_its_own_edges_only() {
        for n in [8, 64] {
            let (staged, readers) = guard_switch(n, false);
            assert_eq!(staged, 2, "one edge leaves source 0 and one joins source 1");
            assert!(readers[0].is_empty());
            assert_eq!(readers[1].len(), n + 1);
            let (seeded, seeded_readers) = guard_switch(n, true);
            assert_eq!(
                seeded_readers, readers,
                "the seed's subscriptions are the same"
            );
            assert_eq!(seeded, 2 + 1 + n, "copying the reader sets is refused");
            assert_ne!(seeded, staged);
        }
    }
}
