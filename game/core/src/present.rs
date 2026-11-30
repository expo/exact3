//! `present` (LLP 1183.000 F1): looks derived from saved state, in scopes that rerun
//! when what they read changed.

use crate::data::Writer;
use crate::looks::{boxed, Buffer, Declaration, Delta, Erased, Looks, Owner, RowKey};
use crate::read::{Dependencies, Dependency as Dep, Read, Recorder, Recording};
use crate::registry::{Look, Resource};
use crate::resources::Res;
use exact_game_store::{contract, PreparedMap};
use exact_game_store::{Class, Count, Entity, Fault, Revision, Stored, Work};
pub use exact_game_store::{Key, PresentFault, PresentWork};
use std::panic::Location;

mod driver;
pub(crate) mod scopes;
mod shared;
pub(crate) use driver::present;
pub(crate) type Wake = fn(&Scopes, &Read<'_>, Option<usize>, &mut Vec<u32>) -> Option<Dep>;
#[cfg(test)]
use scopes::ScopeTable;
use scopes::{change_reads, Declarations, Group, Scope};

/// One pending notification per index, replaced when that index is reused.
#[derive(Default)]
pub(crate) struct PendingBreaks(Vec<usize>);
impl PendingBreaks {
    pub fn push(&mut self, breaks: &mut Vec<Entity>, entity: Entity) {
        let index = entity.index as usize;
        if self.0.len() <= index {
            self.0.resize(index + 1, usize::MAX);
        }
        let slot = self.0[index];
        if let Some(old) = breaks.get_mut(slot).filter(|e| e.index == entity.index) {
            *old = entity;
        } else {
            self.0[index] = breaks.len();
            breaks.push(entity);
        }
    }
}

/// The person's settings, the same in every view. A change reruns every scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub reduced_motion: bool,
    pub increased_contrast: bool,
    pub dark: bool,
    /// Compare incremental presentation with a full run at every present.
    #[cfg(debug_assertions)]
    pub prove_present: bool,
    /// Compare every tick with a run whose scratch starts from Default.
    #[cfg(debug_assertions)]
    pub prove_scratch: bool,
}

/// What one present did: look rows by what happened to them, and scopes run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentReport {
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    /// Rows a rerun scope declared again with an equal value.
    pub kept: u64,
    /// Scopes that ran because something they read changed.
    pub scopes_rerun: u64,
    /// Scopes that run every time: `each_always`.
    pub scopes_always: u64,
    /// A changed read made outside a scope forced every scope to run.
    pub outside_changed: bool,
    #[cfg(debug_assertions)]
    pub outside_read: Option<(&'static str, crate::read::Dependency)>,
}

/// A proof found a stale look caused by an unrecorded scope input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentMismatch {
    pub owner: Owner,
    /// The look's name, or its id when no registered list declares it.
    pub look: String,
}

impl std::fmt::Display for PresentMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the look `{}` of {:?} differs when every scope runs: its scope reads something \
             it does not record; read through the scope's `Read` handle, or use `each_always`",
            self.look, self.owner
        )
    }
}

/// A behaviour of this file broken on purpose, for its check to refuse (LLP
/// 1177.010 W1). It can be injected in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentSeed {
    /// A staged value's destructor waits for the next present to run.
    KeepStaged = 56,
    /// A scope's keys are taken for its last ones, whatever it declared.
    AssumeSameKeys,
    /// A value is compared as it is staged with whatever row holds its old slot.
    PrejudgeAnyRow,
    /// A column only members read of their own rows is found changed by walking
    /// all its marks, however few the members.
    WalkEveryMark,
    /// A run's pending cleanup is forgotten when its scope is prepared again.
    ForgetPendingCleanup,
    /// The members' rows test selects the member ten after each changed one.
    WrongMembers,
    /// The cleanup after a retried present leaves what an aborted one prepared.
    KeepSpares,
    /// Removed rows and runs drop their values as a batch.
    BulkRetirement,
}

/// The scopes of one look store, and what they have read up to.
#[derive(Clone, Default)]
pub(crate) struct Scopes {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) bake: Option<crate::authoring::LookBake>,
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) look_changed: Vec<(u64, u64)>,
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) look_rows: Option<std::rc::Rc<crate::LookRows>>,
    groups: Vec<Group>,
    #[cfg(debug_assertions)]
    group_steps: std::cell::Cell<u64>,
    #[cfg(all(test, debug_assertions))]
    sequence_seed: u8,
    #[cfg(all(test, debug_assertions))]
    repeat_reads: bool,
    #[cfg(all(test, debug_assertions))]
    ordering_reads: std::cell::Cell<u64>,
    sequence_published: bool,
    epoch: u64,
    staging: exact_game_store::Staging<Run>,
    active: Vec<usize>,
    since: Revision,
    pub(crate) settings: Option<Settings>,
    /// A restored store runs every scope.
    pub stale: bool,
    /// An interrupted present leaves this set, forcing the next to start over.
    pub unfinished: bool,
    sort: crate::data::SortScratch,
    targets: Vec<u32>,
    /// A staged value has a destructor to run after publication.
    drops: bool,
    /// Published values still need retiring before staging can be reused.
    pending_cleanup: bool,
    tick: crate::Tick,
    wake: Option<Wake>,
    outside: Dependencies,
    outside_staging: Dependencies,
    outside_epochs: Vec<u32>,
    outside_epoch_staging: Vec<u32>,
    reset: Revision,
    /// The looks' deadlines, once a tracked list's keeper has read a present.
    pub(crate) deadlines: Option<std::rc::Rc<dyn std::any::Any>>,
    #[cfg(debug_assertions)]
    pub outside_tick: Option<crate::Tick>,
    #[cfg(debug_assertions)]
    pub faults: std::cell::Cell<u64>,
    #[cfg(debug_assertions)]
    pub work: std::cell::Cell<PresentWork>,
}

/// What a running scope has declared so far.
#[derive(Clone, Default)]
pub(crate) struct Run {
    scope: (u32, u32),
    live: bool,
    interrupted: bool,
    pub rows: Vec<Declaration>,
    project: Option<fn(&mut Looks)>,
    reads: Dependencies,
    keys: Vec<RowKey>,
    reads_changed: bool,
    pub used: usize,
    #[cfg(debug_assertions)]
    declaration_steps: u64,
    index: Declarations,
    #[cfg(all(test, debug_assertions))]
    declaration_seed: u8,
    #[cfg(debug_assertions)]
    index_builds: usize,
    writer: Writer,
    key_peak: usize,
    key_used: usize,
    /// A value it staged has a destructor, run after publication.
    drops: bool,
    /// Its first `declared` keys were its scope's when it last published, and this
    /// run has declared the same keys in the same places so far.
    published: bool,
    same: bool,
    declared: usize,
}

impl Run {
    fn retains_keys(&self) -> bool {
        self.same && self.used == self.declared
    }

    pub fn new(scope: (u32, u32)) -> Run {
        Run {
            scope,
            ..Self::default()
        }
    }

    pub fn set<L: Look>(&mut self, owner: Owner, value: L) {
        self.stage(owner, value, None);
    }

    /// Stages a value, and compares it with the row its declaration last named
    /// while both are at hand, so the judge need not read either again.
    fn stage<L: Look>(&mut self, owner: Owner, value: L, looks: Judge) {
        let interrupted = std::mem::replace(&mut self.interrupted, true);
        self.drops |= std::mem::needs_drop::<L>();
        #[cfg(all(test, debug_assertions))]
        let used = self.used;
        let at = self.declare((owner, L::ID), || Box::new(Buffer::<L>(None)));
        #[cfg(all(test, debug_assertions))]
        if self.declaration_seed == 3 && at < used {
            self.interrupted = interrupted;
            return;
        }
        let (_, stored, resolved) = &mut self.rows[at];
        let row = looks.and_then(|(looks, any)| looks.prejudged(resolved, any));
        resolved.same = row.map(|row| row.as_any().downcast_ref::<L>() == Some(&value));
        if let Some(buffer) = (&mut **stored as &mut dyn std::any::Any).downcast_mut::<Buffer<L>>()
        {
            buffer.0 = Some(value);
        } else {
            *stored = boxed(value);
        }
        self.interrupted = interrupted;
    }

    pub fn instance<K: Key + ?Sized>(&mut self, key: &K) -> Instance<'_> {
        self.writer.clear();
        key.write(&mut self.writer);
        self.instance_bytes()
    }

    pub(crate) fn ordered_instance(&mut self, channel: &str, ordinal: u32) -> Instance<'_> {
        self.writer.clear();
        self.writer.str(channel);
        self.writer.u32(ordinal);
        self.instance_bytes()
    }

    fn instance_bytes(&mut self) -> Instance<'_> {
        self.key_used = self.key_used.max(self.writer.as_bytes().len());
        self.key_peak = self.key_peak.max(self.key_used);
        let at = self.used;
        #[cfg(all(test, debug_assertions))]
        let at = self.seed_instance(at);
        #[cfg(debug_assertions)]
        {
            self.declaration_steps += 1;
        }
        let owner = self
            .rows
            .get(at)
            .map(|(row, _, _)| &row.0)
            .filter(|owner| matches!(owner, Owner::Instance {scope,key} if scope.1==self.scope.1 && &**key==self.writer.as_bytes()))
            .cloned()
            .unwrap_or_else(|| Owner::Instance {
                scope: (0, self.scope.1),
                key: self.writer.as_bytes().into(),
            });
        Instance {
            owner,
            run: self,
            looks: None,
        }
    }
}

/// A keyed look instance: something drawn that is not an entity.
pub struct Instance<'a> {
    run: &'a mut Run,
    owner: Owner,
    looks: Judge<'a>,
}

/// The look store a staged value is compared with, and whether that comparison
/// is seeded to take any row at the old slot.
type Judge<'a> = Option<(&'a Looks, bool)>;

impl Instance<'_> {
    /// Sets a look on the instance.
    pub fn look<L: Look>(self, value: L) -> Self {
        self.run.stage(self.owner.clone(), value, self.looks);
        self
    }
}

/// What the world's scope declares: instances, and the resources it depends on.
pub struct GlobalOut<'a> {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) bake: Option<crate::authoring::LookBake>,
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) recorder: &'a Recorder<'a>,
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) look_rows: Option<&'a crate::LookRows>,
    run: &'a mut Run,
    looks: Judge<'a>,
}

impl GlobalOut<'_> {
    /// States one host publication in the global scope. The name is its instance
    /// key, so two scopes declaring it are refused by the look ownership rule.
    pub fn look(&mut self, value: crate::Publish) {
        self.run.writer.clear();
        self.run.writer.str(value.name());
        self.run.project = Some(crate::publish::attach);
        let mut instance = self.run.instance_bytes();
        if let Owner::Instance { scope, .. } = &mut instance.owner {
            *scope = (u32::MAX, u32::MAX);
        }
        instance.looks = self.looks;
        instance.look(crate::publish::Published(value));
    }

    /// A keyed instance, replaced when redeclared and removed when omitted.
    pub fn instance<K: Key + ?Sized>(&mut self, key: &K) -> Instance<'_> {
        let looks = self.looks;
        Instance {
            looks,
            ..self.run.instance(key)
        }
    }

    /// Reads a resource, recording a dependency that reruns this scope on writes.
    #[track_caller]
    pub fn resource<'w, R: Resource>(&mut self, w: &Read<'w>) -> Res<'w, R> {
        w.resource()
    }
}

/// What one entity's scope declares: looks on the entity and keyed instances.
/// Publications belong to `Present::global`.
pub struct Out<'a> {
    pub(crate) global: GlobalOut<'a>,
    entity: Entity,
}

impl Out<'_> {
    /// A keyed instance owned by this entity's scope.
    pub fn instance<K: Key + ?Sized>(&mut self, key: &K) -> Instance<'_> {
        self.global.instance(key)
    }

    /// Reads a resource and records this scope's dependency.
    #[track_caller]
    pub fn resource<'w, R: Resource>(&mut self, w: &Read<'w>) -> Res<'w, R> {
        self.global.resource(w)
    }

    /// Sets a look on the scope's entity.
    pub fn look<L: Look>(&mut self, value: L) -> &mut Self {
        let looks = self.global.looks;
        self.global
            .run
            .stage(Owner::Entity(self.entity), value, looks);
        self
    }
}

/// What `present` writes through. Scope calls keep one order and count;
/// deviations are refused before publication.
pub struct Present<'a> {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) bake: Option<crate::authoring::LookBake>,
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    look_rows: Option<&'a crate::LookRows>,
    read: Read<'a>,
    looks: &'a mut Looks,
    scopes: &'a mut Scopes,
    /// A restore, settings change or unfinished present runs every scope.
    all: bool,
    work: Work,
    report: PresentReport,
    proof_breaks: Option<Vec<Entity>>,
    turn: usize,
    fixed: bool,
}

impl Present<'_> {
    fn finish_scope(&mut self, index: usize) {
        #[cfg(debug_assertions)]
        let bulk = self.scopes.seeded(PresentSeed::BulkRetirement);
        let (group, key) = self.scopes.staging[index].scope;
        let group = group as usize;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let run = &mut self.scopes.staging[index];
        let g = &mut self.scopes.groups[group];
        let entry = if key == u32::MAX {
            &mut g.world
        } else {
            g.scopes.entry(key)
        };
        let old = entry.as_mut().unwrap();
        if run.reads_changed {
            change_reads(&mut g.columns, &mut g.kinds, &old.reads, false);
            if run.live {
                change_reads(&mut g.columns, &mut g.kinds, &run.reads, true);
            }
            std::mem::swap(&mut old.reads, &mut run.reads);
        }
        if !run.keys.is_empty() || run.used == 0 {
            std::mem::swap(&mut old.rows, &mut run.keys);
        }
        run.published = run.live;
        if !retain {
            let (own, other) = match run.live {
                true => (old.reads.own.len(), old.reads.other.len()),
                false => (0, 0),
            };
            run.reads.clear();
            run.reads.contract(own, other);
            run.keys.clear();
            contract(&mut run.keys, run.used);
        }
        let removed = !run.live;
        if removed {
            *entry = None;
            #[cfg(debug_assertions)]
            if bulk {
                self.scopes.staging.release(index);
            }
        }
        if key != u32::MAX {
            if removed {
                g.scopes.resize(key, false, true);
            }
            self.scopes.count(|c| {
                c.scope_slots = if self.scopes.fault(PresentFault::CheckedCounters) {
                    c.scope_slots + 1
                } else {
                    c.scope_slots.saturating_add(1)
                };
            });
            #[cfg(debug_assertions)]
            self.scopes.seed_scope_work(group, key);
        }
    }

    fn judge_publish(&mut self) {
        self.looks.prepare(self.looks.serial() + 1);
        let reuse = !self.scopes.fault(PresentFault::SecondLookup);
        #[cfg(all(test, debug_assertions))]
        let reuse = reuse && !self.looks.rejudge_retained;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let (judging, kept) = self.scopes.staging.ordered(
            &self.scopes.active,
            |run| run.used,
            |run, r| {
                #[cfg(all(test, debug_assertions))]
                self.scopes
                    .ordering_reads
                    .set(self.scopes.ordering_reads.get() + 1);
                &run.rows[r].0
            },
            |run, r| reuse && run.retains_keys() && run.rows[r].2.same.is_some(),
            retain,
        );
        let (retained_rows, sorted) = judging.split_at(kept);
        let late = self.scopes.fault(PresentFault::CloneDuringPublish);
        for &(i, r) in retained_rows {
            let run = &mut self.scopes.staging[i];
            self.looks.prepare_retained(
                &mut run.rows[r].2,
                late,
                (!sorted.is_empty()).then_some(run.scope),
            );
        }
        let matched = self.looks.dense_arrival(sorted.len())
            && self.prejudges()
            && !self.scopes.fault(PresentFault::AllowDuplicate)
            && !self.scopes.fault(PresentFault::StaleLookSlot)
            && self
                .looks
                .match_arrivals(sorted.iter().filter_map(|&(i, r)| {
                    let (key, _, resolved) = &self.scopes.staging[i].rows[r];
                    resolved.same.is_none().then_some(key)
                }));
        let mut cursor = 0;
        let mut previous: Option<(usize, usize)> = None;
        for &(i, r) in sorted {
            self.scopes.count(|c| c.judgments += 1);
            let run = &self.scopes.staging[i];
            let retained = reuse && run.retains_keys();
            let (key, value, resolved) = &run.rows[r];
            let arrival = (matched && resolved.same.is_none()).then(|| {
                let found = self.looks.arrival(cursor);
                cursor += 1;
                found
            });
            let slot = match (resolved.same, arrival) {
                (Some(_), _) => Some(resolved.slot),
                (_, Some(found)) => found.exists.then_some(found.slot),
                _ => self.looks.resolve(
                    key,
                    resolved,
                    self.scopes.fault(PresentFault::StaleLookSlot),
                    self.scopes.fault(PresentFault::SearchRetainedSlot),
                ),
            };
            if self.scopes.fault(PresentFault::SecondLookup) {
                std::hint::black_box(self.looks.locate(key));
            }
            let (owner, changed) = match (slot, resolved.same) {
                (Some(slot), Some(same)) => (self.looks.judge(slot, None).0, !same),
                (slot, _) => {
                    slot.map_or((None, true), |slot| self.looks.judge(slot, Some(&**value)))
                }
            };
            let instance = matches!(key.0, Owner::Instance { .. });
            let owner = if instance && owner.is_none() {
                arrival.map_or_else(|| self.looks.instance_scope(&key.0), |found| found.owner)
            } else {
                owner
            };
            if !retained && !self.scopes.fault(PresentFault::AllowDuplicate) {
                if let Some(other) = slot
                    .and_then(|slot| self.looks.claimed(slot))
                    .filter(|other| *other != run.scope)
                {
                    self.conflict(other, run.scope, key);
                }
                if let Some(other) = owner.filter(|other| *other != run.scope) {
                    let old = &self.scopes.groups[other.0 as usize];
                    let retains = old.scope(other.1).is_some_and(|s| {
                        s.epoch != self.scopes.epoch
                            || reuse && self.scopes.staging[s.stage].retains_keys()
                            || self.scopes.fault(PresentFault::ScanHandoff)
                                && self.scopes.staging[s.stage].rows
                                    [..self.scopes.staging[s.stage].used]
                                    .iter()
                                    .any(|(row, _, _)| {
                                        self.scopes.count(|c| c.judgments += 1);
                                        if instance {
                                            row.0 == key.0
                                        } else {
                                            row == key
                                        }
                                    })
                    });
                    if retains || self.scopes.fault(PresentFault::JudgeEarly) {
                        self.conflict(other, run.scope, key);
                    }
                }
                if let Some((pi, pr)) = previous {
                    let prior = &self.scopes.staging[pi];
                    let previous_key = &prior.rows[pr].0;
                    self.scopes.count(|c| c.judgments += 1);
                    let equal = |same| {
                        self.scopes.count(|c| c.judgments += 1);
                        same
                    };
                    if prior.scope != run.scope
                        && (equal(previous_key == key)
                            || (instance && equal(previous_key.0 == key.0)))
                    {
                        self.conflict(prior.scope, run.scope, key);
                    }
                }
            }
            #[cfg(debug_assertions)]
            let serial_birth = self.scopes.fault(PresentFault::PublicationSerialBirth);
            let run = &mut self.scopes.staging[i];
            run.rows[r].2 = self.looks.prepare_row(
                &run.rows[r].0,
                &*run.rows[r].1,
                (slot, changed, arrival.map(|found| found.slot)),
                Some(run.scope),
                late,
            );
            #[cfg(debug_assertions)]
            if serial_birth {
                self.looks.seed_publication_birth(&mut run.rows[r].2);
            }
            previous = Some((i, r));
        }
        let mut departures = 0;
        let retain = self.scopes.fault(PresentFault::RetainDeclarations);
        let assume_same = self.scopes.seeded(PresentSeed::AssumeSameKeys);
        for &i in &self.scopes.active {
            let run = &mut self.scopes.staging[i];
            let mut delta = Delta::default();
            departures += usize::from(!run.live);
            for r in 0..run.used {
                let (key, _, resolved) = &run.rows[r];
                self.looks.record_declaration(
                    key,
                    resolved,
                    &mut delta,
                    self.work.fault(Fault::LogKeptLooks),
                );
            }
            self.report.added += delta.added;
            self.report.changed += delta.changed;
            self.report.kept += delta.kept;
            let g = &mut self.scopes.groups[run.scope.0 as usize];
            let old = if run.scope.1 == u32::MAX {
                g.world.as_ref()
            } else {
                g.scopes.get(run.scope.1)
            }
            .unwrap();
            let same = run.same && run.used == run.declared || assume_same;
            if !same
                && !old
                    .rows
                    .iter()
                    .eq(run.rows[..run.used].iter().map(|(key, _, _)| key))
            {
                run.keys
                    .extend(run.rows[..run.used].iter().map(|(key, _, _)| key.clone()));
                for key in &old.rows {
                    self.looks.remove(key, Some(run.scope), &mut delta);
                }
            }
            run.reads_changed = old.reads != run.reads || !run.live;
            if run.reads_changed {
                let mut before = old.reads.other.as_slice();
                let mut after = if run.live {
                    run.reads.other.as_slice()
                } else {
                    &[]
                };
                let delta = true;
                #[cfg(all(test, debug_assertions))]
                let delta = delta && !self.scopes.repeat_reads;
                if delta {
                    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
                    before = &before[prefix..];
                    after = &after[prefix..];
                    let suffix = before
                        .iter()
                        .rev()
                        .zip(after.iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    before = &before[..before.len() - suffix];
                    after = &after[..after.len() - suffix];
                }
                for dep in before {
                    if !delta || !after.contains(dep) {
                        g.users.remove(self.scopes.epoch, &(*dep, run.scope.1));
                    }
                }
                for dep in after {
                    if !delta || !before.contains(dep) {
                        g.users
                            .stage_insert(self.scopes.epoch, (*dep, run.scope.1), ());
                    }
                }
            }
            self.report.removed += delta.removed;
            if !retain {
                if run.key_peak > 4 * run.key_used.max(1) {
                    run.writer = Writer::default();
                    run.key_peak = 0;
                }
                contract(&mut run.keys, run.used);
                let (own, other) = (run.reads.own.len(), run.reads.other.len());
                run.reads.contract(own, other);
            }
        }
        // A tracked list's keeper reads the deadlines before anything publishes.
        let registration = &self.read.world.schema.registration;
        let keep = self.read.world.schema.tracks.first();
        #[cfg(debug_assertions)]
        let keep = keep.filter(|_| !self.work.fault(Fault::LookSkipsUntil));
        #[cfg(debug_assertions)]
        let late = registration.deadline_fault == Some(crate::DeadlineFault::ReadAfterPublication);
        #[cfg(not(debug_assertions))]
        let late = false;
        if let Some(keep) = keep.filter(|_| !late) {
            (keep.stage)(self.scopes, self.looks, &judging, registration);
        }
        let retain = self.scopes.fault(PresentFault::RetainStorage);
        let mut arrival_sort = Default::default();
        for g in &mut self.scopes.groups {
            g.scopes
                .reserve_removals(departures.min(g.scopes.pages.len()));
            g.users
                .finish_inserts(self.scopes.epoch, Some(&mut arrival_sort));
            g.users.contract(self.scopes.epoch, retain);
        }
        self.scopes.staging.reserve_releases(departures);
        self.looks.reserve_publish();
        if !self.scopes.groups.is_empty()
            || !self
                .read
                .recorder
                .unwrap()
                .outside
                .borrow()
                .other
                .is_empty()
        {
            self.read.world.store.close_marks();
            self.scopes
                .count(|c| c.watermarks += self.read.world.store.columns().len() as u64 + 1);
        }
        self.looks.begin(
            self.proof_breaks
                .take()
                .unwrap_or_else(|| self.read.world.breaks.take()),
        );
        for &(i, r) in &judging {
            let run = &mut self.scopes.staging[i];
            let (_, value, resolved) = &mut run.rows[r];
            self.looks.publish(value, resolved, Some(run.scope));
        }
        self.looks.publish_tail();
        #[cfg(debug_assertions)]
        self.work
            .add(Count::LookRowsPublished, self.looks.publication_writes);
        if let Some(keep) = keep {
            if late {
                (keep.stage)(self.scopes, self.looks, &judging, registration);
            }
            (keep.publish)(self.scopes, self.looks);
        }
        self.scopes.staging.recycle_order(judging);
        for at in 0..self.scopes.active.len() {
            self.finish_scope(self.scopes.active[at]);
        }
        // Each group's users commit, and every spare index replays the batch it
        // missed now, not at its next edit.
        self.settle();
    }

    fn conflict(&self, a: (u32, u32), b: (u32, u32), row: &RowKey) -> ! {
        panic!(
            "scopes {:?} and {:?} declare owner {:?}, look {}; declare it in one scope",
            self.scopes.groups[a.0 as usize].at,
            self.scopes.groups[b.0 as usize].at,
            row.0,
            self.read
                .world
                .schema
                .name(row.1)
                .unwrap_or("unregistered look")
        );
    }

    /// Visits only marks of the union, then follows the recorded readers.
    fn targets(&mut self, w: &Read, group: usize) -> Vec<u32> {
        let mut targets = std::mem::take(&mut self.scopes.targets);
        if self.scopes.fault(PresentFault::AllocateScratch) {
            targets = Vec::new();
        }
        let before = targets.capacity();
        targets.clear();
        #[cfg(debug_assertions)]
        {
            let fault = if self.scopes.fault(PresentFault::AllocateResourceWalk) {
                crate::data::IndexFault::AllocatingWalk
            } else {
                crate::data::IndexFault::None
            };
            self.scopes.groups[group].users.set_fault(fault);
        }
        let g = &self.scopes.groups[group];
        let member = w
            .world
            .schema
            .columns
            .iter()
            .position(|c| c.id == g.component)
            .filter(|_| !self.scopes.fault(PresentFault::MissMembership));
        let old_rule = self.scopes.fault(PresentFault::AnyOwnerMark)
            || self.scopes.fault(PresentFault::GatherBySort);
        let unrelated = self.scopes.fault(PresentFault::GatherUnrelated);
        let wrong = self.scopes.seeded(PresentSeed::WrongMembers);
        for slot in 0..w.world.store.columns().len() {
            let [own, cross, whole] = g.columns[slot];
            if own + cross + whole == 0
                && member != Some(slot)
                && !old_rule
                && !unrelated
                && !self.scopes.fault(PresentFault::WalkUnread)
            {
                continue;
            }
            if self.work.fault(Fault::PresentSkipsDerived)
                && w.world.schema.columns[slot].class == Class::Derived
            {
                continue;
            }
            self.scopes.count(|c| c.visited += 1);
            // A column read only by members, of their own rows: when the members
            // are on under a quarter of the world's pages, and the column has more
            // marked pages than they are on, their rows are tested and the marks
            // are not walked.
            let pages = g.scopes.pages.len();
            let since = self.scopes.since;
            if cross + whole == 0
                && member != Some(slot)
                && !(old_rule || unrelated || self.scopes.seeded(PresentSeed::WalkEveryMark))
                && pages * 4 < w.world.len().div_ceil(512)
                && w.world
                    .store
                    .column_marked_pages(slot, since.0)
                    .nth(pages)
                    .is_some()
            {
                for index in g
                    .scopes
                    .pages
                    .iter()
                    .flat_map(|page| page * 512..page * 512 + 512)
                {
                    if g.scopes.get(index).is_some_and(|s| s.reads.has(slot)) {
                        self.scopes.count(|c| c.visited += 1);
                        if w.world.store.column_row_marked(slot, index, since) {
                            targets.push(index + 10 * u32::from(wrong));
                        }
                    }
                }
                continue;
            }
            let mut marked = w
                .world
                .store
                .column_marked(slot, self.scopes.since.0)
                .peekable();
            if whole > 0 && marked.peek().is_some() {
                self.users(g, Dep::Column(slot), &mut targets);
            }
            for (index, _) in marked {
                self.scopes.count(|c| c.visited += 1);
                let scope = g.scopes.get(index);
                if member == Some(slot)
                    || unrelated
                    || scope.is_some_and(|s| old_rule || s.reads.has(slot))
                {
                    targets.push(index);
                }
                if cross > 0 {
                    self.users(g, Dep::Row(slot, index), &mut targets);
                }
            }
        }
        if g.kinds[3] + g.kinds[4] > 0 {
            self.scopes.count(|c| c.visited += 1);
            let mut marks = w.world.store.marked_entities(self.scopes.since).peekable();
            if marks.peek().is_some() && g.kinds[4] > 0 {
                self.users(g, Dep::Lives, &mut targets);
            }
            if g.kinds[3] > 0 {
                for (index, _) in marks {
                    self.scopes.count(|c| c.visited += 1);
                    self.users(g, Dep::Life(index), &mut targets);
                }
            }
        }
        if g.kinds[5] > 0 {
            for e in self.read.world.breaks.borrow().iter() {
                self.scopes.count(|c| c.visited += 1);
                self.users(g, Dep::Epoch(e.index), &mut targets);
            }
        }
        if g.kinds[2] > 0 {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            for &(row, key) in &self.scopes.look_changed {
                self.scopes.count(|c| c.visited += 1);
                self.users(g, Dep::Look(row, key), &mut targets);
            }
            for slot in 0..w.world.schema.resources.len() {
                if (g.kinds[9 + slot] > 0 || self.scopes.fault(PresentFault::ScanResourceUsers))
                    && w.world.resources.marked(slot, self.scopes.since)
                {
                    self.users(g, Dep::Resource(slot), &mut targets);
                }
            }
        }
        if g.kinds[6] > 0 && self.scopes.tick != w.world.tick() {
            self.users(g, Dep::Tick, &mut targets);
        }
        if self.scopes.tick != w.world.tick() {
            if let Some(wake) = self.scopes.wake {
                wake(self.scopes, w, Some(group), &mut targets);
            }
        }
        if g.kinds[8] > 0
            && w.epochs.started != self.scopes.reset
            && !self.scopes.fault(PresentFault::MissReset)
        {
            self.users(g, Dep::Reset, &mut targets);
        }
        if g.kinds[7] > 0 && self.scopes.since != w.world.store.revision() {
            self.users(g, Dep::Revision, &mut targets);
        }
        if self.scopes.fault(PresentFault::RebuildMembers) {
            for page in &g.scopes.pages {
                for index in page * 512..page * 512 + 512 {
                    if g.scopes.get(index).is_some() {
                        self.scopes.count(|c| c.membership += 1);
                    }
                }
            }
        }
        self.order(&mut targets);
        self.scopes.count(|c| {
            c.gathered += targets.len() as u64;
            c.copied += targets.len() as u64;
            c.allocated += targets.capacity().saturating_sub(before) as u64;
        });
        targets
    }

    fn users(&self, g: &Group, dep: Dep, targets: &mut Vec<u32>) {
        #[cfg(debug_assertions)]
        let before = g.users.comparisons();
        let count = targets.len();
        if self.scopes.fault(PresentFault::ScanResourceUsers) {
            for (d, key) in g.users.keys() {
                self.scopes.count(|c| c.user_steps += 1);
                if *d == dep {
                    targets.push(*key);
                }
            }
        } else {
            targets.extend(
                g.users
                    .range_from(&(dep, 0))
                    .take_while(|((d, _), _)| *d == dep)
                    .map(|((_, k), _)| *k),
            );
        }
        #[cfg(debug_assertions)]
        self.scopes
            .count(|c| c.user_steps += g.users.comparisons() - before);
        self.scopes
            .count(|c| c.user_steps += (targets.len() - count) as u64);
    }

    fn order(&mut self, targets: &mut Vec<u32>) {
        #[cfg(debug_assertions)]
        self.scopes
            .sort
            .set_fault(if self.scopes.fault(PresentFault::AllocateSort) {
                crate::data::SortFault::Allocate
            } else {
                crate::data::SortFault::None
            });
        let force = self.scopes.fault(PresentFault::GatherBySort)
            || self.scopes.fault(PresentFault::AllocateSort);
        if force || !targets.windows(2).all(|w| w[0] <= w[1]) {
            let mut comparisons = 0;
            crate::data::shared_sort_by_with(targets, &mut self.scopes.sort, |a, b| {
                comparisons += 1;
                a.cmp(b)
            });
            self.scopes.count(|c| c.comparisons += comparisons);
        }
        self.scopes.count(|c| c.visited += 2 * targets.len() as u64);
        targets.dedup();
    }

    fn run<C: Stored>(
        &mut self,
        w: &Read,
        at: &'static Location<'static>,
        always: bool,
        mut scope: impl FnMut(Entity, &C, &mut Out<'_>),
    ) {
        let _unwind = Recording(w.recorder.expect("present has a recorder"));
        let group = self.group(at, C::ID);
        let targets = self.run_targets(w, group, always, &mut |targets| {
            targets.extend(w.world.store.query::<&C>().iter().map(|(e, _)| e.index));
        });
        let pages = w.world.store.pages::<C>();
        let found = std::cell::Cell::new(None);
        self.run_scopes(
            w,
            group,
            always,
            targets,
            &mut |index| {
                found.set(pages.get(index));
                found.get().is_some()
            },
            &mut |entity, out| {
                if let Some(value) = found.get() {
                    scope(entity, value, out);
                }
            },
        );
    }

    /// The entities whose scopes of `group` run: every member and every scope
    /// when the group runs whole (`members` lists the members), else those the
    /// changes select.
    fn run_targets(
        &mut self,
        w: &Read,
        group: usize,
        always: bool,
        members: &mut dyn FnMut(&mut Vec<u32>),
    ) -> Vec<u32> {
        let targets = if always || self.all || !self.scopes.groups[group].initialized {
            let mut targets = std::mem::take(&mut self.scopes.targets);
            targets.clear();
            members(&mut targets);
            let g = &self.scopes.groups[group];
            for page in &g.scopes.pages {
                self.scopes.count(|c| c.full_slots += 512);
                targets
                    .extend((page * 512..page * 512 + 512).filter(|i| g.scopes.get(*i).is_some()));
            }
            self.order(&mut targets);
            targets
        } else {
            self.targets(w, group)
        };
        self.scopes.groups[group].initialized = true;
        targets
    }

    /// Runs each target's scope, one body for every component and closure: `find`
    /// says whether the entity at an index has the component, and `scope` runs
    /// the closure on the one `find` found last.
    fn run_scopes(
        &mut self,
        w: &Read,
        group: usize,
        always: bool,
        targets: Vec<u32>,
        find: &mut dyn FnMut(u32) -> bool,
        scope: &mut dyn FnMut(Entity, &mut Out<'_>),
    ) {
        for &index in &targets {
            let has = find(index);
            let found = w.world.store.at(index).filter(|_| has);
            if found.is_none() && self.scopes.groups[group].scope(index).is_none() {
                continue;
            }
            let stage = self.prepare(group, index, found.is_some());
            if let Some(entity) = found {
                let recorder = w.recorder.expect("present has a recorder");
                let looks = self.prejudges().then_some((&*self.looks, self.any_row()));
                let run = &mut self.scopes.staging[stage];
                std::mem::swap(&mut *recorder.reads.borrow_mut(), &mut run.reads);
                recorder.owner.set(Some(entity));
                recorder.active.set(true);
                let recording = Recording(recorder);
                scope(
                    entity,
                    &mut Out {
                        global: GlobalOut {
                            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
                            recorder,
                            run,
                            looks,
                            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
                            look_rows: self.look_rows,
                            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
                            bake: self.bake,
                        },
                        entity,
                    },
                );
                drop(recording);
                recorder
                    .aborted
                    .set(recorder.aborted.get() || run.interrupted);
                std::mem::swap(&mut *recorder.reads.borrow_mut(), &mut run.reads);
                self.work.add(Count::LookRowsWritten, run.used as u64);
                self.scopes.drops |= self.scopes.staging[stage].drops;
                let (count, runs) = if always {
                    (Count::ScopesAlways, &mut self.report.scopes_always)
                } else {
                    (Count::ScopesRerun, &mut self.report.scopes_rerun)
                };
                self.work.add(count, 1);
                *runs += 1;
                if self.scopes.fault(PresentFault::PublishEarly) {
                    let run = &self.scopes.staging[stage];
                    self.looks.apply(
                        &[],
                        run.rows[..run.used].to_vec(),
                        &mut Delta::default(),
                        false,
                    );
                }
            }
        }
        self.scopes.targets = targets;
    }

    fn prejudges(&self) -> bool {
        !self.scopes.fault(PresentFault::SearchRetainedSlot)
    }

    fn any_row(&self) -> bool {
        self.scopes.seeded(PresentSeed::PrejudgeAnyRow)
    }

    /// Runs one scope per entity with `C`, replacing its declarations on each
    /// rerun and removing them when the entity loses `C` or dies. Recorded reads,
    /// membership, settings and restores select reruns (see [`Read`]).
    #[track_caller]
    pub fn each<C: Stored>(&mut self, w: &Read, scope: impl FnMut(Entity, &C, &mut Out<'_>)) {
        self.run(w, Location::caller(), false, scope);
    }

    /// As [`Present::each`], with scopes that rerun at every present.
    #[track_caller]
    pub fn each_always<C: Stored>(
        &mut self,
        w: &Read,
        scope: impl FnMut(Entity, &C, &mut Out<'_>),
    ) {
        self.run(w, Location::caller(), true, scope);
    }

    /// Runs the world's scope when a recorded read or the settings changed.
    #[track_caller]
    pub fn global(&mut self, scope: impl FnOnce(&mut GlobalOut<'_>)) {
        let mut scope = Some(scope);
        self.global_at(Location::caller(), &mut |out| {
            if let Some(scope) = scope.take() {
                scope(out);
            }
        });
    }

    /// The world's scope, one body for every game's closure.
    fn global_at(
        &mut self,
        at: &'static Location<'static>,
        scope: &mut dyn FnMut(&mut GlobalOut<'_>),
    ) {
        let _unwind = Recording(self.read.recorder.expect("present has a recorder"));
        let group = self.group(at, 0);
        let read = self.read;
        if !self.all && self.scopes.groups[group].world.is_some() {
            let targets = self.targets(&read, group);
            let changed = !targets.is_empty();
            self.scopes.targets = targets;
            if !changed {
                return;
            }
        }
        let stage = self.prepare(group, u32::MAX, true);
        let looks = self.prejudges().then_some((&*self.looks, self.any_row()));
        let run = &mut self.scopes.staging[stage];
        let recorder = read.recorder.expect("present has a recorder");
        std::mem::swap(&mut *recorder.reads.borrow_mut(), &mut run.reads);
        recorder.owner.set(None);
        recorder.active.set(true);
        let recording = Recording(recorder);
        scope(&mut GlobalOut {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            recorder,
            run,
            looks,
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            look_rows: self.look_rows,
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            bake: self.bake,
        });
        if let Some(project) = run.project {
            project(self.looks);
        }
        drop(recording);
        recorder
            .aborted
            .set(recorder.aborted.get() || run.interrupted);
        std::mem::swap(&mut *recorder.reads.borrow_mut(), &mut run.reads);
        self.work.add(Count::LookRowsWritten, run.used as u64);
        self.scopes.drops |= self.scopes.staging[stage].drops;
        self.work.add(Count::ScopesRerun, 1);
        self.report.scopes_rerun += 1;
    }

    fn prepare(&mut self, group: usize, key: u32, live: bool) -> usize {
        let fresh = self.scopes.fault(PresentFault::FreshRun)
            || self.scopes.fault(PresentFault::AllocateDeclarations);
        let forget = self.scopes.seeded(PresentSeed::ForgetPendingCleanup);
        let g = &mut self.scopes.groups[group];
        let entry = if key == u32::MAX {
            &mut g.world
        } else {
            g.scopes.entry(key)
        };
        let added = entry.is_none();
        let scope = entry.get_or_insert_with(Scope::default);
        if added {
            scope.stage = self.scopes.staging.acquire();
        }
        let index = scope.stage;
        if scope.epoch != self.scopes.epoch {
            self.scopes.active.push(index);
        }
        scope.epoch = self.scopes.epoch;
        let run = &mut self.scopes.staging[index];
        if fresh {
            *run = Run::default();
        }
        run.live = live;
        run.interrupted = false;
        run.scope = (group as u32, key);
        (run.same, run.declared, run.published) = (run.published, run.used, false);
        run.used = 0;
        run.index = Declarations::default();
        // A run that aborted keeps what it staged until a cleanup clears it.
        run.drops &= !forget;
        self.scopes.drops |= run.drops;
        run.key_used = 0;
        run.keys.clear();
        run.reads.clear();
        if added && key != u32::MAX {
            g.scopes.resize(key, true, false);
        }
        index
    }
}

impl Scopes {
    fn cleanup(&mut self, looks: &mut Looks) {
        #[cfg(debug_assertions)]
        if self.seeded(PresentSeed::BulkRetirement) {
            looks.bulk_retire();
            self.staging.retire();
        }
        looks.retire();
        // Buffers take their values before dropping them. An unwinding destructor
        // leaves the remaining values and their active scopes available to retry.
        let drops = self.drops && !self.seeded(PresentSeed::KeepStaged);
        let spares = !self.seeded(PresentSeed::KeepSpares);
        let retain = self.fault(PresentFault::RetainDeclarations);
        while let Some(&i) = self.active.last() {
            let run = &mut self.staging[i];
            if drops && run.drops {
                for (_, value, resolved) in &mut run.rows {
                    value.clear();
                    if spares {
                        drop(resolved.spare.take());
                    }
                }
                run.drops = false;
            }
            if !retain {
                contract(&mut run.rows, run.used);
            }
            if !run.live {
                self.staging.release(i);
            }
            self.active.pop();
        }
        self.staging.retire();
        self.pending_cleanup = false;
    }

    fn fault(&self, _fault: PresentFault) -> bool {
        #[cfg(debug_assertions)]
        return self.faults.get() & (1 << _fault as u32) != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    fn seeded(&self, _seed: PresentSeed) -> bool {
        #[cfg(debug_assertions)]
        return self.faults.get() >> _seed as u32 & 1 != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    fn count(&self, _add: impl FnOnce(&mut PresentWork)) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            _add(&mut work);
            self.work.set(work);
        }
    }

    pub fn work(&self) -> PresentWork {
        #[cfg(debug_assertions)]
        return self.work.get();
        #[cfg(not(debug_assertions))]
        PresentWork::default()
    }

    pub fn reset(&self) {
        #[cfg(debug_assertions)]
        self.work.set(PresentWork::default());
    }

    #[cfg(debug_assertions)]
    pub fn inject(&self, fault: PresentFault) {
        self.faults.set(self.faults.get() | (1 << fault as u32));
    }

    #[cfg(debug_assertions)]
    pub fn seed(&self, seed: PresentSeed) {
        self.faults.set(self.faults.get() | (1 << seed as u32));
    }
}

impl Scopes {
    /// Each row in `judging` that the present adds or changes, with its value:
    /// what a tracked list's keeper reads before publication.
    pub(crate) fn each_staged(
        &self,
        judging: &[(usize, usize)],
        mut each: impl FnMut(&RowKey, &dyn crate::looks::LookValue),
    ) {
        for &(i, r) in judging {
            let (key, value, resolved) = &self.staging[i].rows[r];
            if resolved.changed {
                each(key, &**value);
            }
        }
    }
}

impl Present<'_> {
    /// Commits each group's users and settles every spare index ([`PreparedMap::settle`]).
    fn settle(&mut self) {
        let settle = !self.scopes.fault(PresentFault::SpareAtNextEdit);
        let mut replayed = self.looks.settle(settle);
        for g in &mut self.scopes.groups {
            g.users.commit(self.scopes.epoch);
            if settle {
                g.users.settle();
            }
            replayed += g.users.take_replayed();
        }
        self.scopes.count(|c| c.replayed += replayed);
    }
}

#[cfg(test)]
#[path = "tests/present_table.rs"]
mod present_table;

#[cfg(test)]
#[path = "tests/present_prepare.rs"]
mod prepare_tests;

#[cfg(test)]
#[path = "tests/present_machine.rs"]
mod machine_tests;

#[cfg(test)]
#[path = "tests/scope_turns.rs"]
mod scope_turns;

#[cfg(all(test, debug_assertions))]
#[path = "tests/instance_edits.rs"]
mod instance_edit_tests;
