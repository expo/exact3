//! The producer: the revision its consumer acknowledged, the one published since, and the next.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::sides::Diff;
use crate::*;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
use exact_kernel::Kernel;

/// Makes each revision against the last one its consumer acknowledged, and publishes nothing
/// new while one is in flight: what changes meanwhile coalesces into one change, made when the
/// acknowledgement arrives. A revision published and not taken is replaced by the next.
#[derive(Debug)]
pub struct Producer {
    pub(crate) session: u64,
    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    pub(crate) receipts: Option<Box<crate::receipts::Receipts>>,
    /// The revision [`Producer::walked`] took last.
    pub(crate) walked: Snapshot,
    pub(crate) generation: u32,
    pub(crate) revision: u64,
    pub(crate) acknowledged: Option<(u64, Tables)>,
    /// The revision published since, with the revision itself until it is taken.
    pub(crate) out: Option<(u64, Tables, Option<Revision>)>,
    /// The newest walk while a revision is in flight.
    pub(crate) pending: Option<Tables>,
}

impl Producer {
    /// The producer of one session's document generation; its first revision is whole.
    pub fn new(session: u64, generation: u32) -> Refused<Self> {
        if session == 0 || generation == 0 {
            return Err("session or generation is zero; supply nonzero identities".into());
        }
        let (revision, acknowledged, out, pending) = (0, None, None, None);
        Ok(Self {
            session,
            generation,
            revision,
            acknowledged,
            out,
            pending,
            #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
            receipts: None,
            walked: Snapshot::default(),
        })
    }

    /// [`Producer::next`] for the settled kernel.
    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    pub fn publish(&mut self, kernel: &Kernel, facts: &Facts) -> Refused<Option<Revision>> {
        self.publish_keeping(kernel, facts, &BTreeMap::new())
    }

    /// Publish while retaining platform composition values for the named generations.
    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    pub fn publish_keeping(
        &mut self,
        kernel: &Kernel,
        facts: &Facts,
        composing: &BTreeMap<u32, (u32, u32, String)>,
    ) -> Refused<Option<Revision>> {
        self.receipt_state()?.publish(kernel, facts, composing, false)
    }

    /// Publish after the caller changes its reader of retained scene rows.
    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    #[doc(hidden)]
    pub fn publish_reader_change(
        &mut self,
        kernel: &Kernel,
        facts: &Facts,
    ) -> Refused<Option<Revision>> {
        self.receipt_state()?.publish(kernel, facts, &BTreeMap::new(), true)
    }

    #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
    #[inline(always)]
    fn receipt_state(&mut self) -> Refused<&mut crate::receipts::Receipts> {
        if self.revision != 0 {
            return Err("table input is already selected; use a new producer for publish".into());
        }
        Ok(self.receipts.get_or_insert_with(|| {
            Box::new(crate::receipts::Receipts::new(self.session, self.generation))
        }))
    }

    /// The immutable snapshot of the latest publication or walked revision, including one in
    /// flight.
    pub fn snapshot(&self) -> &Snapshot {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        {
            self.receipts.as_ref().map_or(&self.walked, |r| &r.snapshot)
        }
        #[cfg(any(exact_core_no_std, not(feature = "kernel")))]
        {
            &self.walked
        }
    }

    /// [`Producer::next`], holding what it takes as [`Producer::snapshot`]. A revision the
    /// snapshot refuses is not taken, so none is in flight and the next walk replaces it.
    pub fn walked(&mut self, tables: Tables) -> Refused<Option<Revision>> {
        self.offer(tables)?;
        if let Some((_, _, Some(r))) = &self.out {
            self.walked.apply(r)?;
        }
        Ok(self.take())
    }

    /// Offer a fresh walk and take what that publishes, for a caller that hands each revision
    /// to its consumer as it gets it. None while one is in flight or when nothing changed.
    pub fn next(&mut self, tables: Tables) -> Refused<Option<Revision>> {
        self.offer(tables)?;
        Ok(self.take())
    }

    /// The revision published and not yet taken; it is in flight from now on.
    pub fn take(&mut self) -> Option<Revision> {
        self.out.as_mut().and_then(|o| o.2.take())
    }

    /// A fresh walk. With a revision in flight it waits for the acknowledgement; otherwise it
    /// is published, replacing a revision not taken. Nothing changed publishes nothing.
    pub fn offer(&mut self, tables: Tables) -> Refusal {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if self.receipts.is_some() {
            return Err("receipt input is already selected; use publish for this producer".into());
        }
        match &self.out {
            Some((_, _, None)) => self.pending = Some(tables),
            Some((_, t, _)) if *t == tables => {}
            _ if self.acknowledged.as_ref().is_some_and(|(_, t)| *t == tables) => self.out = None,
            _ => {
                let made = self.make(&tables)?;
                self.revision = made.header.revision;
                self.out = Some((self.revision, tables, Some(made)));
            }
        }
        Ok(())
    }

    /// The consumer presented `ack.revision`, the one in flight; later changes are made
    /// against it, starting with what changed meanwhile.
    pub fn acknowledge(&mut self, ack: &Acknowledgement) -> Refusal {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if let Some(state) = &mut self.receipts {
            return state.acknowledge(ack);
        }
        if (ack.session, ack.generation) != (self.session, self.generation) {
            return Err("an acknowledgement from another session; restart that consumer".into());
        }
        let (n, at) = (ack.revision, self.acknowledged.as_ref().map_or(0, |a| a.0));
        let refuse = |why| Err(format!("revision {n} {why}; acknowledge the revision presented"));
        match &self.out {
            _ if n == at && at != 0 => return Ok(()),
            Some((r, _, None)) if *r == n => {}
            Some((r, ..)) if *r == n => return refuse("was published but not taken"),
            _ if n > at && n <= self.revision => return refuse("was replaced before it was taken"),
            _ => return refuse("was not published since the acknowledged one"),
        }
        self.acknowledged = self.out.take().map(|(r, t, _)| (r, t));
        self.pending.take().map_or(Ok(()), |t| self.offer(t))
    }

    /// The consumer refused a revision: the next is whole, even if nothing changed.
    pub fn refused(&mut self) {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if let Some(state) = &mut self.receipts {
            state.refused();
        }
        (self.acknowledged, self.out, self.pending) = (None, None, None);
    }

    /// A revision of `tables`: whole until one is acknowledged, else a change against the
    /// acknowledged revision. Either carries each node and row created or changed against
    /// what the consumer holds (nothing, for a whole snapshot), each node whose parent
    /// changed, each key removed, and the roots.
    fn make(&self, tables: &Tables) -> Refused<Revision> {
        let revision = (self.revision.checked_add(1))
            .ok_or("revision sequence exhausted; restart the session")?;
        let (session, generation, schema) = (self.session, self.generation, SCHEMA);
        let nothing = (0, Tables::default());
        let (&(base, ref last), whole) = match &self.acknowledged {
            Some(a) => (a, 0),
            None => (&nothing, 1),
        };
        let header =
            Header { session, revision, base, schema, generation, whole, ..<_>::default() };
        let (old, new) = (placed(last), placed(tables));
        let gone = |i: &&Item| {
            new.get(&i.node.node).is_none_or(|n| n.0.node.generation != i.node.generation)
        };
        let gone: Vec<&Item> = last.items.iter().filter(gone).collect();
        let wiped: Ids = gone.iter().map(|i| i.node.node).collect();
        let removals =
            gone.iter().map(|i| Removal { key: i.node.key(), table: Table::Node as u32 });
        let upserts: Vec<&Item> = tables
            .items
            .iter()
            .filter(|i| old.get(&i.node.node) != new.get(&i.node.node))
            .collect();
        let (old, new, rows) = (&last.sides, &tables.sides, Sides::default());
        let mut diff = Diff { old, new, wiped: &wiped, rows, removals: removals.collect() };
        each_side(&mut diff);
        encode(header, &tables.roots, &upserts, &diff.rows, diff.removals)
    }
}

/// Each node's record and parent, by id.
fn placed(t: &Tables) -> BTreeMap<u32, (&Item, Option<u32>)> {
    let parents = t.items.iter().flat_map(|i| i.children.iter().map(|&c| (c, i.node.node)));
    let parents: BTreeMap<u32, u32> = parents.collect();
    t.items.iter().map(|i| (i.node.node, (i, parents.get(&i.node.node).copied()))).collect()
}

impl Producer {
    /// Publish an unchanged scene for an effect ordered by presentation.
    #[doc(hidden)]
    pub fn effect_revision(&mut self) -> Refused<Revision> {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if let Some(state) = &mut self.receipts {
            return state.effect_revision();
        }
        let Some((base, tables)) = &mut self.acknowledged else {
            return Err("publish a whole scene before its effect".into());
        };
        if self.out.is_some() {
            return Err("acknowledge the revision in flight before publishing its successor".into());
        }
        let revision = effect_revision(&self.walked, *base)?;
        let number = revision.header.revision;
        self.walked.header = revision.header;
        self.revision = number;
        self.out = Some((number, core::mem::take(tables), None));
        Ok(revision)
    }
}

pub(super) fn effect_revision(shown: &Snapshot, base: u64) -> Refused<Revision> {
    let revision = base.checked_add(1).ok_or("revision sequence exhausted; restart the session")?;
    let header = Header { revision, base, whole: 0, tables: 0, ..shown.header };
    encode(header, &shown.roots, &[], &Sides::default(), vec![])
}

#[cfg(exact_native)]
impl Producer {
    #[doc(hidden)]
    pub fn generation(&self) -> u32 {
        self.generation
    }
}

#[cfg(exact_native)]
impl Producer {
    /// The last revision that the consumer confirmed, if it still has a base.
    #[doc(hidden)]
    pub fn acknowledged_revision(&self) -> u64 {
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if let Some(receipt) = &self.receipts {
            return receipt.acknowledged_revision();
        }
        self.acknowledged.as_ref().map_or(0, |(revision, _)| *revision)
    }
}

impl Producer {
    #[doc(hidden)]
    pub fn session(&self) -> u64 {
        self.session
    }
}

impl Producer {
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn restart_generation(&mut self, generation: u32) {
        self.generation = generation;
        self.walked = Snapshot::default();
        #[cfg(all(feature = "kernel", not(exact_core_no_std)))]
        if let Some(state) = &mut self.receipts {
            state.restart_generation(generation);
        }
    }
}

#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
impl Producer {
    /// [`Producer::publish_keeping`], naming in a change the list row roots the engine paired
    /// (LLP 1078): the publisher a plan with a list selects.
    #[inline]
    pub fn publish_paired(
        &mut self,
        kernel: &Kernel,
        facts: &Facts,
        composing: &BTreeMap<u32, (u32, u32, String)>,
    ) -> Refused<Option<Revision>> {
        self.receipt_state()?.publish_paired(kernel, facts, composing)
    }

    /// The index probes row pairs' publication made so far; development builds count.
    #[cfg(debug_assertions)]
    pub fn pair_probes(&self) -> usize {
        self.receipts.as_ref().map_or(0, |r| r.pair_probes.get())
    }
}
