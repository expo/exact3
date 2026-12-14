//! The look store (LLP 1183.000 F1): what `present` and `view` declared, by owner
//! and look, with the value each row had before the latest present changed it.

use crate::math::{Lerp, Pose, Quat, Vec2, Vec3};
use crate::registry::Look;
use crate::sampling;
use crate::{Data, Tick};
use exact_game_store::{Entity, Indexed};
use std::any::Any;
use std::rc::Rc;

/// A look without its type.
pub(crate) trait LookValue: Any {
    fn same(&self, other: &dyn LookValue) -> bool;
    fn boxed(&self) -> Box<dyn LookValue>;
    fn empty(&self) -> Box<dyn LookValue>;
    fn as_any(&self) -> &dyn Any;
    fn clear(&mut self);
    fn until(&self) -> Option<Tick>;
}

pub(crate) type Erased = Box<dyn LookValue>;

pub(crate) struct Buffer<L>(pub Option<L>);
pub(crate) fn boxed<L: Look>(value: L) -> Erased {
    Box::new(Buffer(Some(value)))
}
impl<L: Look> LookValue for Buffer<L> {
    fn same(&self, other: &dyn LookValue) -> bool {
        other.as_any().downcast_ref::<L>() == self.0.as_ref()
    }
    fn boxed(&self) -> Box<dyn LookValue> {
        Box::new(Buffer(self.0.clone()))
    }
    fn empty(&self) -> Box<dyn LookValue> {
        Box::new(Buffer::<L>(None))
    }
    fn as_any(&self) -> &dyn Any {
        self.0.as_ref().expect("a committed look holds its value")
    }
    fn clear(&mut self) {
        self.0.take();
    }
    fn until(&self) -> Option<Tick> {
        self.0.as_ref().and_then(Look::until)
    }
}

/// A row's value and value before, as the look `L`.
fn typed<'r, L: Look>(
    (value, before): (&'r dyn Any, Option<&'r dyn Any>),
) -> Option<(&'r L, Option<&'r L>)> {
    Some((value.downcast_ref()?, before.and_then(|b| b.downcast_ref())))
}

impl Clone for Box<dyn LookValue> {
    fn clone(&self) -> Self {
        self.boxed()
    }
}
pub(crate) type Declaration = (RowKey, Erased, Resolved);
#[derive(Clone, Default)]
pub(crate) struct Resolved {
    pub slot: usize,
    pub born: u64,
    added: bool,
    pub changed: bool,
    pub spare: Option<Box<dyn LookValue>>,
    /// Whether the value staged equals the row at `slot` of birth `born`, when it
    /// was compared as it was staged.
    pub same: Option<bool>,
}

/// A look's entity or keyed instance; instances never allocate entity indexes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    Entity(Entity),
    Instance {
        /// The owner namespace and entity index; the world uses `u32::MAX`.
        scope: (u32, u32),
        /// The key's canonical bytes.
        key: Rc<[u8]>,
    },
}

impl Owner {
    /// The ordinal encoded by `ViewTick::ordered_instance` for `channel`.
    #[doc(hidden)]
    pub fn ordered_ordinal(&self, channel: &str) -> Option<u32> {
        let Self::Instance { key, .. } = self else {
            return None;
        };
        let length = u32::from_le_bytes(key.get(..4)?.try_into().ok()?) as usize;
        // An ordinary instance key can start with any u32, even on a 32-bit host.
        let (name, tail) = key[4..].split_at_checked(length)?;
        let ordinal = tail.get(..4)?;
        (name == channel.as_bytes())
            .then(|| u32::from_le_bytes(ordinal.try_into().expect("four ordinal bytes")))
    }
}

/// What a present did to a look row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Changed,
    Removed,
}

/// One row that a present added, changed or removed: its owner and its look's id.
///
/// It borrows the store it came from, and [`LookChange::value`] reads its row
/// there, at the slot the present recorded, without a search. Where the row is
/// stays inside the change: it cannot be copied out, built, or given another
/// owner or look (`tests/look_change.md`).
#[derive(Clone, Copy)]
pub struct LookChange<'a> {
    owner: &'a Owner,
    look: u64,
    change: Change,
    looks: &'a Looks,
    slot: RowAt,
}

impl<'a> LookChange<'a> {
    /// The row's owner.
    #[inline]
    pub fn owner(&self) -> &'a Owner {
        self.owner
    }

    /// The row's look id.
    #[inline]
    pub fn look(&self) -> u64 {
        self.look
    }

    /// Whether the row was added, changed or removed.
    #[inline]
    pub fn change(&self) -> Change {
        self.change
    }

    /// The row's value now, and its value before when the latest present changed
    /// it. `None` when `L` is not the change's look, or when a later present
    /// removed the row (its removal follows in the log).
    #[inline]
    pub fn value<L: Look>(&self) -> Option<(&'a L, Option<&'a L>)> {
        typed(self.erased(L::ID)?)
    }

    /// The row's value and value before, untyped, when `look` is the change's.
    fn erased(&self, look: u64) -> Option<(&'a dyn Any, Option<&'a dyn Any>)> {
        let row = self.row().filter(|_| look == self.look)?;
        Some(self.looks.erased(row))
    }

    fn row(&self) -> Option<&'a Row> {
        if self.slot.born == 0 {
            return self.looks.rows.get(&(self.owner.clone(), self.look));
        }
        // While the store is borrowed nothing removes or inserts a row. A slot a
        // present frees is filled no sooner than the next present, and by its end
        // the log holds no change older than the present that freed it: a slot a
        // change names holds its row, or nothing when a later present removed it.
        let row = self.looks.rows.probe(self.slot.slot)?;
        debug_assert_eq!(row.born, self.slot.born, "a change's slot holds its row");
        Some(row)
    }
}

/// The compile-fail cases of [`LookChange`], each beside its compiling twin.
#[cfg(doctest)]
#[doc = include_str!("tests/look_change.md")]
pub struct LookChangeRefusals;

impl std::fmt::Debug for LookChange<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (owner, look, change) = (self.owner, self.look, self.change);
        f.debug_struct("LookChange")
            .field("owner", owner)
            .field("look", &look)
            .field("change", &change)
            .finish()
    }
}

/// A row's slot in the look store and the epoch it was inserted at, which together
/// name one row's life. A `born` of zero names none: the row is searched for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowAt {
    slot: usize,
    born: u64,
}

impl RowAt {
    const NONE: RowAt = RowAt { slot: 0, born: 0 };
}

/// One entry of the log of what presents did.
#[derive(Clone, PartialEq, Eq)]
struct Logged {
    serial: u64,
    key: RowKey,
    change: Change,
    at: RowAt,
}

/// A row's key: its owner and its look's id.
pub(crate) type RowKey = (Owner, u64);

#[derive(Clone)]
struct Row {
    value: Box<dyn LookValue>,
    /// Insertion epoch: a retained slot is valid only for this row lifetime.
    born: u64,
    /// The value before the present numbered `changed` replaced it.
    before: Option<Box<dyn LookValue>>,
    changed: u64,
    scope: Option<(u32, u32)>,
}

impl Row {
    fn before(&self, serial: u64) -> Option<&dyn LookValue> {
        self.before.as_deref().filter(|_| self.changed == serial)
    }
    fn same(&self, other: &Self, serial: u64, other_serial: u64) -> bool {
        self.value.same(&*other.value)
            && match (self.before(serial), other.before(other_serial)) {
                (Some(a), Some(b)) => a.same(b),
                (None, None) => true,
                _ => false,
            }
    }
}

/// How one application of a scope's declarations changed the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Delta {
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    pub kept: u64,
}

/// An optional look list's projection, linked only by the writer that installs it.
pub(crate) trait Projection: Any {
    fn copy(&self) -> Box<dyn Projection>;
    fn any(&self) -> &dyn Any;
    fn begin(&mut self, serial: u64);
    fn prepare(&mut self);
    fn reserve(&mut self);
    fn record(&mut self, slot: usize, removed: Option<&dyn Any>);
    fn publish(&mut self, looks: &Looks, serial: u64);
}
pub(crate) struct Projected {
    pub look: u64,
    pub state: Box<dyn Projection>,
}
impl Clone for Projected {
    fn clone(&self) -> Self {
        Self {
            look: self.look,
            state: self.state.copy(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Arrival {
    pub slot: usize,
    pub exists: bool,
    pub owner: Option<(u32, u32)>,
}

/// Looks by owner, retaining each changed row's previous value for interpolation.
/// Consumers keep the serial they read and use [`Looks::changes`] to visit only
/// changed rows.
#[derive(Clone)]
pub struct Looks {
    #[cfg(all(test, debug_assertions))]
    pub(crate) repeat_instance_edits: bool,
    #[cfg(all(test, debug_assertions))]
    pub(crate) rejudge_retained: bool,
    #[cfg(all(test, debug_assertions))]
    pub(crate) rewrite_equal: bool,
    #[cfg(debug_assertions)]
    pub(crate) publication_writes: u64,
    #[cfg(all(test, debug_assertions))]
    pub(crate) delay_overlay_settle: bool,
    #[cfg(all(test, debug_assertions))]
    pub(crate) clone_changed: bool,
    pub(crate) projection: Option<Projected>,
    rows: Indexed<RowKey, Row>,
    matches: Vec<Arrival>,
    epoch: u64,
    preparing: u64,
    pending: Vec<Logged>,
    removals: Vec<usize>,
    retired: Vec<Row>,
    touched: Vec<(u64, Option<(u32, u32)>)>,
    serial: u64,
    /// The serial at which the store was last emptied.
    emptied: u64,
    log: Vec<Logged>,
    breaks: Vec<Entity>,
    pub(crate) restarts: std::cell::RefCell<crate::restarts::Observer>,
}

impl Default for Looks {
    fn default() -> Self {
        Self {
            rows: Indexed::partitioned(|(owner, _)| match owner {
                Owner::Entity(e) => u64::from(e.index >> 8),
                Owner::Instance {
                    scope: (space, index),
                    ..
                } => (1 << 63) | (u64::from(*space) << 24) | u64::from(index >> 8),
            }),
            #[cfg(all(test, debug_assertions))]
            repeat_instance_edits: false,
            #[cfg(all(test, debug_assertions))]
            rejudge_retained: false,
            #[cfg(all(test, debug_assertions))]
            rewrite_equal: false,
            #[cfg(debug_assertions)]
            publication_writes: 0,
            #[cfg(all(test, debug_assertions))]
            delay_overlay_settle: false,
            #[cfg(all(test, debug_assertions))]
            clone_changed: false,
            projection: None,
            matches: Vec::new(),
            epoch: 0,
            preparing: 0,
            pending: Vec::new(),
            removals: Vec::new(),
            retired: Vec::new(),
            touched: Vec::new(),
            serial: 0,
            emptied: 0,
            log: Vec::new(),
            breaks: Vec::new(),
            restarts: Default::default(),
        }
    }
}

impl Looks {
    /// Advances the serial and expires previous values and old change records.
    pub(crate) fn begin(&mut self, breaks: Vec<Entity>) {
        self.serial += 1;
        if let Some(p) = &mut self.projection {
            p.state.begin(self.serial);
        }
        self.restarts
            .get_mut()
            .event(crate::restarts::Event::Begin(self.serial));
        let forgotten = self.log.partition_point(|e| e.serial + 1 < self.serial);
        self.log.drain(..forgotten);
        self.breaks = breaks;
    }

    /// Empties the store and advances the serial so every consumer starts over.
    pub(crate) fn clear(&mut self) {
        self.projection = None;
        self.rows.clear();
        self.matches = Vec::new();
        self.log.clear();
        self.serial += 1;
        self.emptied = self.serial;
        self.restarts
            .get_mut()
            .event(crate::restarts::Event::Clear(self.serial));
    }

    /// The number of the latest present. It only grows; a restore advances it too.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// The last reset, distinct from a reader falling behind the change log.
    pub fn reset_serial(&self) -> u64 {
        self.emptied
    }

    /// Whether `since` predates a clear or the two-present log window. Such a
    /// consumer must discard its rows and read every current row as added.
    pub fn starts_over(&self, since: u64) -> bool {
        since < self.emptied || since + 2 < self.serial
    }

    /// The earliest restore since this reader, or another history when its
    /// cursor is absent or predates the retained two-present window. The first
    /// call starts observation; earlier history is reported as another history.
    pub fn restart(&self, since: Option<u64>) -> Option<crate::Restart> {
        self.restarts.borrow_mut().since(since, self.serial)
    }

    /// Changes after `since`, in publication order. Read after each present or
    /// `Sim::advance`, then retain [`Looks::serial`]. An advance may present twice;
    /// this log includes both. When [`Looks::starts_over`], yields every current
    /// row as added. Work follows the returned records.
    pub fn changes(&self, since: u64) -> impl Iterator<Item = LookChange<'_>> {
        let over = self.starts_over(since);
        let all = over.then(|| self.rows.keys()).into_iter().flatten();
        let from = match over {
            true => self.log.len(),
            false => self.log.partition_point(|e| e.serial <= since),
        };
        let added = all.map(|(owner, look)| LookChange {
            owner,
            look: *look,
            change: Change::Added,
            looks: self,
            slot: RowAt::NONE,
        });
        added.chain(self.log[from..].iter().map(|e| LookChange {
            owner: &e.key.0,
            look: e.key.1,
            change: e.change,
            looks: self,
            slot: e.at,
        }))
    }

    /// Each row's key and value, in the store's order.
    pub(crate) fn each_row(&self, mut each: impl FnMut(&RowKey, &dyn LookValue)) {
        self.rows
            .iter()
            .for_each(|(key, row)| each(key, &*row.value));
    }

    /// Each row the present being prepared removes.
    pub(crate) fn each_removal(&self, mut each: impl FnMut(&RowKey)) {
        let removed = self.pending.iter().filter(|e| e.change == Change::Removed);
        removed.for_each(|e| each(&e.key));
    }

    /// A row's value, and its value before when the latest present changed it.
    fn erased<'r>(&self, row: &'r Row) -> (&'r dyn Any, Option<&'r dyn Any>) {
        let before = row.before(self.serial).map(LookValue::as_any);
        (row.value.as_any(), before)
    }

    /// As [`Looks::row`], untyped.
    fn searched(&self, owner: &Owner, look: u64) -> Option<(&dyn Any, Option<&dyn Any>)> {
        Some(self.erased(self.rows.get(&(owner.clone(), look))?))
    }

    #[cfg(all(test, debug_assertions))]
    pub(crate) fn committed_band_visits(&self) -> u64 {
        self.rows.committed_band_visits()
    }

    /// Applies an overlay row by row; an interrupted view starts its store over.
    pub(crate) fn apply(
        &mut self,
        old: &[RowKey],
        new: Vec<Declaration>,
        delta: &mut Delta,
        log_kept: bool,
    ) -> Vec<RowKey> {
        let mut keys = Vec::with_capacity(new.len());
        for (key, mut value, _) in new {
            self.prepare(self.serial);
            let slot = self.locate(&key);
            let changed = slot.is_none_or(|slot| self.judge(slot, Some(&*value)).1);
            let mut resolved = self.prepare_row(&key, &*value, (slot, changed, None), None, false);
            self.record_declaration(&key, &resolved, delta, log_kept);
            self.reserve_publish();
            self.publish(&mut value, &mut resolved, None);
            self.finish_overlay_batch();
            keys.push(key);
        }
        self.prepare(self.serial);
        for key in old.iter().filter(|key| !keys.contains(key)) {
            self.remove(key, None, delta);
        }
        self.reserve_publish();
        self.finish_overlay_batch();
        keys
    }

    fn finish_overlay_batch(&mut self) {
        self.publish_tail();
        #[cfg(all(test, debug_assertions))]
        let settle = !self.delay_overlay_settle;
        #[cfg(not(all(test, debug_assertions)))]
        let settle = true;
        if settle {
            self.rows.settle();
        }
        self.retire();
    }

    /// A row's current value and its value before the latest present changed it.
    /// The previous value is absent for added or unchanged rows.
    pub fn row<L: Look>(&self, owner: &Owner) -> Option<(&L, Option<&L>)> {
        typed(self.searched(owner, L::ID)?)
    }

    /// An entity's look.
    pub fn get<L: Look>(&self, entity: Entity) -> Option<&L> {
        Some(self.row(&Owner::Entity(entity))?.0)
    }

    /// The value an entity's look had before the latest present changed it. `None`
    /// when the latest present left it as it was, or added it.
    pub fn before<L: Look>(&self, entity: Entity) -> Option<&L> {
        self.row(&Owner::Entity(entity))?.1
    }

    /// Every instance that has the look `L`, with its owner.
    pub fn instances<L: Look>(&self) -> impl Iterator<Item = (&Owner, &L)> {
        self.rows.iter().filter_map(|((owner, id), row)| {
            let instance = matches!(owner, Owner::Instance { .. }) && *id == L::ID;
            instance.then(|| row.value.as_any().downcast_ref().map(|look| (owner, look)))?
        })
    }

    /// How many rows the store holds.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The entities whose pose broke at the latest present: spawned or teleported
    /// since the one before.
    pub fn breaks(&self) -> &[Entity] {
        &self.breaks
    }

    /// Index steps the store has taken finding rows, in a development build.
    #[doc(hidden)]
    pub fn searches(&self) -> u64 {
        self.rows.searches()
    }
    pub(crate) fn locate(&self, key: &RowKey) -> Option<usize> {
        self.rows.locate(key)
    }
    pub(crate) fn resolve(
        &self,
        key: &RowKey,
        hint: &Resolved,
        stale: bool,
        search: bool,
    ) -> Option<usize> {
        if !search
            && hint.born != 0
            && self
                .rows
                .probe(hint.slot)
                .is_some_and(|row| stale || row.born == hint.born)
        {
            Some(hint.slot)
        } else {
            self.locate(key)
        }
    }
    /// A row's scope, and whether `value` differs from it.
    pub(crate) fn judge(
        &self,
        slot: usize,
        value: Option<&dyn LookValue>,
    ) -> (Option<(u32, u32)>, bool) {
        let row = self.rows.at(slot);
        (row.scope, value.is_some_and(|value| !row.value.same(value)))
    }
    /// The value of the row a declaration's retained slot names; `None` when the
    /// slot no longer names that row. `any` is a seeded fault: any row.
    pub(crate) fn prejudged(&self, hint: &Resolved, any: bool) -> Option<&dyn LookValue> {
        if hint.born == 0 {
            return None;
        }
        let row = self.rows.probe(hint.slot);
        let row = row.filter(|row| any || hint.born == row.born)?;
        Some(&*row.value)
    }
    /// Resolves the sorted declarations without a retained slot in the same
    /// walk that assigns the new row slots. Ownership comes from the two
    /// neighbours in the published look index.
    pub(crate) fn match_arrivals<'a>(
        &mut self,
        keys: impl Iterator<Item = &'a RowKey> + Clone,
    ) -> bool {
        let count = keys.clone().count();
        if !self.rows.dense_arrival(count) {
            return false;
        }
        self.matches.reserve(count);
        let matches = &mut self.matches;
        self.rows
            .locate_arrivals(count, keys, |key, slot, exists, before, next| {
                let adjacent = next
                    .filter(|(k, _)| k.0 == key.0)
                    .or_else(|| before.filter(|(k, _)| k.0 == key.0));
                matches.push(Arrival {
                    slot,
                    exists,
                    owner: adjacent.and_then(|(_, row)| row.scope),
                });
            });
        true
    }
    pub(crate) fn dense_arrival(&self, count: usize) -> bool {
        self.rows.dense_arrival(count)
    }
    pub(crate) fn arrival(&self, i: usize) -> Arrival {
        self.matches[i]
    }

    pub(crate) fn claimed(&self, slot: usize) -> Option<(u32, u32)> {
        let (epoch, scope) = *self.touched.get(slot)?;
        (epoch == self.epoch).then_some(scope).flatten()
    }
    pub(crate) fn instance_scope(&self, owner: &Owner) -> Option<(u32, u32)> {
        let ((found, _), row) = self.rows.lower_bound(&(owner.clone(), 0))?;
        (found == owner).then_some(row.scope).flatten()
    }
    pub(crate) fn prepare(&mut self, serial: u64) {
        self.epoch += 1;
        #[cfg(debug_assertions)]
        {
            self.publication_writes = 0;
        }
        self.preparing = serial;
        self.pending.clear();
        if let Some(p) = &mut self.projection {
            p.state.prepare();
        }
        self.removals.clear();
        self.retired.clear();
        self.matches.clear();
        self.rows.prepare();
    }
    fn previous_buffer(&self, row: &Row) -> Option<Erased> {
        row.before.is_none().then(|| {
            #[cfg(all(test, debug_assertions))]
            if self.clone_changed {
                return row.value.boxed();
            }
            row.value.empty()
        })
    }

    #[cfg(not(debug_assertions))]
    #[inline(always)]
    pub(crate) fn prepare_and_record_retained(
        &mut self,
        key: &RowKey,
        resolved: &mut Resolved,
    ) -> bool {
        resolved.added = false;
        if resolved.same == Some(false) {
            resolved.changed = true;
            resolved.spare = self.previous_buffer(self.rows.at(resolved.slot));
            self.record(
                key,
                Change::Changed,
                RowAt {
                    slot: resolved.slot,
                    born: resolved.born,
                },
            );
            true
        } else {
            resolved.changed = false;
            resolved.spare = None;
            false
        }
    }

    /// The scope kept every key and staging validated the slot's birth. Its
    /// established claim is needed only when other keys enter judgment.
    pub(crate) fn prepare_retained(
        &mut self,
        resolved: &mut Resolved,
        late: bool,
        claim: Option<(u32, u32)>,
    ) {
        if claim.is_some() {
            self.touched[resolved.slot] = (self.epoch, claim);
        }
        resolved.added = false;
        resolved.changed = resolved.same == Some(false);
        resolved.spare = if resolved.changed && !late {
            self.previous_buffer(self.rows.at(resolved.slot))
        } else {
            None
        };
    }

    pub(crate) fn prepare_row(
        &mut self,
        key: &RowKey,
        value: &dyn LookValue,
        (slot, changed, reserved): (Option<usize>, bool, Option<usize>),
        scope: Option<(u32, u32)>,
        late_clone: bool,
    ) -> Resolved {
        let old = slot.map(|i| self.rows.at(i));
        let born = old.map_or(self.epoch, |row| row.born);
        let spare = if late_clone {
            None
        } else {
            match old {
                None => Some(value.boxed()),
                Some(row) if changed => self.previous_buffer(row),
                _ => None,
            }
        };
        let insert = slot
            .or(reserved)
            .unwrap_or_else(|| self.rows.prepare_insert(key.clone()));
        if self.touched.len() <= insert {
            self.touched.resize(insert + 1, (0, None));
        }
        self.touched[insert] = (self.epoch, scope);
        Resolved {
            slot: insert,
            born,
            added: slot.is_none(),
            changed,
            spare,
            same: None,
        }
    }
    pub(crate) fn publish(
        &mut self,
        value: &mut Box<dyn LookValue>,
        resolved: &mut Resolved,
        scope: Option<(u32, u32)>,
    ) {
        let equal = resolved.same == Some(true);
        #[cfg(all(test, debug_assertions))]
        let equal = equal && !self.rewrite_equal;
        if equal {
            return;
        }
        #[cfg(debug_assertions)]
        {
            self.publication_writes += 1;
        }
        if !resolved.added {
            let row = self.rows.at_mut(resolved.slot);
            row.scope = scope;
            if resolved.changed {
                #[cfg(debug_assertions)]
                if row.before.is_none() && resolved.spare.is_none() {
                    resolved.spare = Some(row.value.boxed());
                }
                std::mem::swap(&mut row.value, value);
                if let Some(before) = &mut row.before {
                    std::mem::swap(before, value);
                } else {
                    if let Some(spare) = &mut resolved.spare {
                        std::mem::swap(spare, value);
                    }
                    row.before = resolved.spare.take();
                }
                row.changed = self.preparing;
            }
        } else {
            #[cfg(debug_assertions)]
            if resolved.spare.is_none() {
                resolved.spare = Some(value.boxed());
            }
            self.rows.publish_insert(
                resolved.slot,
                Row {
                    born: resolved.born,
                    value: resolved.spare.take().expect("an insertion is prepared"),
                    before: None,
                    changed: self.preparing,
                    scope,
                },
            );
        }
    }
    #[cfg(debug_assertions)]
    pub(crate) fn seed_publication_birth(&self, resolved: &mut Resolved) {
        if resolved.added {
            resolved.born = self.preparing;
        }
    }
    pub(crate) fn reserve_publish(&mut self) {
        if let Some(p) = &mut self.projection {
            p.state.reserve();
        }
        self.log.reserve(self.pending.len());
        self.retired.reserve(self.removals.len());
    }
    pub(crate) fn publish_tail(&mut self) {
        #[cfg(debug_assertions)]
        {
            self.publication_writes += self.removals.len() as u64;
        }
        for slot in self.removals.drain(..) {
            self.retired.push(self.rows.publish_remove(slot));
        }
        self.rows.publish();
        if let Some(mut projected) = self.projection.take() {
            projected.state.publish(self, self.preparing);
            self.projection = Some(projected);
        }
        self.log.append(&mut self.pending);
    }
    /// Brings the spare row index level with publication and returns its replay count.
    pub(crate) fn settle(&mut self, settle: bool) -> u64 {
        self.matches.clear();
        exact_game_store::contract(&mut self.matches, self.rows.len());
        if settle {
            self.rows.settle();
        }
        let replayed = self.rows.take_replayed();
        #[cfg(all(test, debug_assertions))]
        if settle && self.repeat_instance_edits {
            let mut duplicate = exact_game_store::PreparedMap::default();
            for ((owner, _), row) in self.rows.iter() {
                if matches!(owner, Owner::Instance { .. }) {
                    duplicate.insert(self.epoch, owner.clone(), row.scope);
                }
            }
            duplicate.commit(self.epoch);
            duplicate.settle();
            return replayed + duplicate.take_replayed();
        }
        replayed
    }
    pub(crate) fn retire(&mut self) {
        for row in &mut self.retired {
            row.value.clear();
            if let Some(before) = &mut row.before {
                before.clear();
            }
        }
        self.retired.clear();
    }
    #[cfg(debug_assertions)]
    pub(crate) fn bulk_retire(&mut self) {
        self.retired.clear();
    }
    pub(crate) fn record_declaration(
        &mut self,
        key: &RowKey,
        resolved: &Resolved,
        delta: &mut Delta,
        log_kept: bool,
    ) {
        let (count, change) = match (resolved.added, resolved.changed) {
            (true, _) => (&mut delta.added, Some(Change::Added)),
            (_, true) => (&mut delta.changed, Some(Change::Changed)),
            _ => (&mut delta.kept, log_kept.then_some(Change::Changed)),
        };
        *count += 1;
        if let Some(change) = change {
            let at = RowAt {
                slot: resolved.slot,
                born: resolved.born,
            };
            self.record(key, change, at);
        }
    }
    pub(crate) fn remove(&mut self, key: &RowKey, scope: Option<(u32, u32)>, delta: &mut Delta) {
        let Some(slot) = self.rows.locate(key) else {
            return;
        };
        let row = self.rows.at(slot);
        if row.scope != scope
            || self
                .touched
                .get(slot)
                .is_some_and(|stamp| stamp.0 == self.epoch)
        {
            return;
        }
        self.rows.prepare_remove(key);
        self.removals.push(slot);
        delta.removed += 1;
        self.record(key, Change::Removed, RowAt::NONE);
    }
    pub(crate) fn record(&mut self, key: &RowKey, change: Change, at: RowAt) {
        if let Some(projected) = self.projection.as_mut().filter(|p| p.look == key.1) {
            let removed =
                (change == Change::Removed).then(|| self.rows.get(key).unwrap().value.as_any());
            projected.state.record(at.slot, removed);
        }
        self.pending.push(Logged {
            serial: self.preparing,
            key: key.clone(),
            change,
            at,
        });
    }

    pub(crate) fn projected_value(&self, slot: usize) -> &dyn Any {
        self.rows.at(slot).value.as_any()
    }

    /// The first row whose value differs between two stores, or is in one only.
    pub(crate) fn first_unlike(&self, other: &Looks) -> Option<RowKey> {
        for (a, b) in self.rows.iter().zip(other.rows.iter()) {
            let (key, row) = a;
            let (other_key, other_row) = b;
            if key != other_key
                || row.changed != other_row.changed
                || !row.same(other_row, self.serial, other.serial)
            {
                return Some(key.clone());
            }
        }
        if self.rows.len() != other.rows.len() {
            return self
                .rows
                .keys()
                .nth(other.rows.len())
                .or_else(|| other.rows.keys().nth(self.rows.len()))
                .cloned();
        }
        for i in 0..self.log.len().max(other.log.len()) {
            if self.log.get(i) != other.log.get(i) {
                return self
                    .log
                    .get(i)
                    .or_else(|| other.log.get(i))
                    .map(|e| e.key.clone());
            }
        }
        if (self.serial, self.emptied, &self.breaks) != (other.serial, other.emptied, &other.breaks)
        {
            return Some(self.rows.keys().next().cloned().unwrap_or_else(|| {
                (
                    Owner::Instance {
                        scope: (0, u32::MAX),
                        key: Rc::from([]),
                    },
                    0,
                )
            }));
        }
        None
    }
}

/// Equal when both hold the same rows with the same values, and the same values
/// before for the rows their latest presents changed.
impl PartialEq for Looks {
    fn eq(&self, other: &Looks) -> bool {
        self.rows.len() == other.rows.len()
            && self
                .rows
                .iter()
                .zip(other.rows.iter())
                .all(|((ka, a), (kb, b))| ka == kb && a.same(b, self.serial, other.serial))
    }
}

/// How a track moves from its value to its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
#[data(name = "core.Curve")]
pub enum Curve {
    #[default]
    Linear = 0,
    EaseIn = 1,
    EaseOut = 2,
    EaseInOut = 3,
    /// The value until the end, then the target.
    Step = 4,
}

impl Curve {
    /// Eases `t`. The usual domain is `0..=1`; outside it the polynomial curves
    /// continue their polynomial and `Step` changes at one.
    pub fn ease(self, t: f32) -> f32 {
        sampling::exact_track_ease(self as u32, t)
    }
}

/// A fraction of one tick in 16-bit fixed point. Its value is in `0..1` and has
/// the same bits on every architecture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "core.Phase")]
pub struct Phase(u16);

impl Phase {
    pub const ZERO: Phase = Phase(0);
    /// Makes a phase from its fixed-point bits.
    pub const fn from_bits(bits: u16) -> Phase {
        Phase(bits)
    }
    /// Its fixed-point bits.
    pub const fn bits(self) -> u16 {
        self.0
    }
    /// Its fraction as an exactly representable `f32`.
    pub fn as_f32(self) -> f32 {
        self.0 as f32 / 65536.0
    }
}

/// A value a track may retarget. Every scalar field must be finite.
pub trait TrackValue: Lerp {
    /// Whether every scalar field is finite.
    fn is_finite(self) -> bool;
}
impl TrackValue for f32 {
    fn is_finite(self) -> bool {
        self.is_finite()
    }
}
/// A colour channel: a track of `[u8; 4]` mixes under `u8`'s integer rule.
impl TrackValue for u8 {
    fn is_finite(self) -> bool {
        true
    }
}
impl<T: TrackValue, const N: usize> TrackValue for [T; N] {
    fn is_finite(self) -> bool {
        self.into_iter().all(TrackValue::is_finite)
    }
}
macro_rules! finite_fields {
    ($ty:ty; $($field:ident),+) => { impl TrackValue for $ty {
        fn is_finite(self) -> bool { $(self.$field.is_finite())&&+ }
    } };
}
finite_fields!(Vec2; x, y);
finite_fields!(Vec3; x, y, z);
finite_fields!(Quat; x, y, z, w);
finite_fields!(Pose; translation, rotation, scale);

/// A track behaviour broken on purpose for its acceptance check.
#[cfg(debug_assertions)]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TrackFault {
    FloatBoundary = 1,
    ZeroDurationValue,
    NonFiniteTarget,
}

/// A look value that moves on its own: a value, a target, a start tick, a duration
/// in ticks and a curve. It is written once, when its cause happens; a frame
/// evaluates it, and nothing rewrites it each tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track<T> {
    pub value: T,
    pub target: T,
    pub start: Tick,
    /// The fixed-point phase within `start` at which the track begins.
    pub phase: Phase,
    pub ticks: u32,
    pub curve: Curve,
}

impl<T: Lerp> Track<T> {
    /// A track that stays at one value.
    pub fn constant(value: T) -> Self {
        Track {
            value,
            target: value,
            start: Tick(0),
            phase: Phase::ZERO,
            ticks: 0,
            curve: Curve::Linear,
        }
    }

    /// The tick the track reaches its target at, saturating at [`u64::MAX`].
    pub fn ends(&self) -> Tick {
        Tick(
            self.start
                .0
                .saturating_add(u64::from(self.ticks))
                .saturating_add(u64::from(self.phase != Phase::ZERO)),
        )
    }

    /// [`Track::ends`], or None when it lies beyond the tick range.
    pub fn deadline(&self) -> Option<Tick> {
        let last = u64::from(self.ticks) + u64::from(self.phase != Phase::ZERO);
        self.start.0.checked_add(last).map(Tick)
    }

    /// The track's value at a tick and a phase between it and the next, in `0..1`.
    pub fn at(&self, tick: Tick, phase: f32) -> T {
        self.sample::<false>(tick, phase, 0)
    }

    /// The track's value at a caller's full-precision fraction of the next tick.
    pub fn at_fraction(&self, tick: Tick, fraction: f32) -> T {
        self.sample::<true>(tick, fraction, 0)
    }

    /// [`Track::at`] with a behaviour broken on purpose.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn at_seeded(&self, tick: Tick, phase: f32, fault: TrackFault) -> T {
        self.sample::<false>(tick, phase, fault as u8)
    }

    /// [`sampling::exact_track_fraction`] on this track, then its value there.
    fn sample<const PRECISE: bool>(&self, tick: Tick, phase: f32, _fault: u8) -> T {
        let words = |tick: Tick| (tick.0 as u32, (tick.0 >> 32) as u32);
        let ((tick_lo, tick_hi), (start_lo, start_hi)) = (words(tick), words(self.start));
        let start_phase = u32::from(self.phase.bits());
        let curve = self.curve as u32;
        let fraction = sampling::exact_track_fraction(
            tick_lo,
            tick_hi,
            phase,
            start_lo,
            start_hi,
            start_phase,
            self.ticks,
            curve,
            PRECISE,
        );
        #[cfg(debug_assertions)]
        if let Some(value) = self.seeded(tick, phase, _fault) {
            return value;
        }
        if fraction <= 0.0 {
            self.value
        } else if fraction >= 1.0 {
            self.target
        } else {
            self.value.lerp(self.target, self.curve.ease(fraction))
        }
    }

    /// What a seeded sample returns where its fault changes it.
    #[cfg(debug_assertions)]
    fn seeded(&self, tick: Tick, phase: f32, fault: u8) -> Option<T> {
        let whole = tick.0.checked_sub(self.start.0)?;
        let whole = Some(whole).filter(|&w| w <= u64::from(u32::MAX))?;
        if whole * 65_536 + ((phase * 65_536.0) as u64) < u64::from(self.phase.bits()) {
            return None;
        }
        let late = whole as f32 + phase - self.phase.as_f32() >= self.ticks as f32;
        match fault {
            f if f == TrackFault::FloatBoundary as u8 && late => Some(self.target),
            f if f == TrackFault::ZeroDurationValue as u8 && self.ticks == 0 => Some(self.value),
            _ => None,
        }
    }
}

impl<T: TrackValue> Track<T> {
    /// Starts a track at `(now, phase)` from this track's exact value there and
    /// reaches `target` after `ticks`. The rotation implementation of `Lerp` takes
    /// the shorter arc. The value is continuous at the splice to the bit for every
    /// curve. For a continuous curve, the first derivative's jump is at most the
    /// old track's speed there plus the new track's maximum speed. For scalar and
    /// vector values that maximum is `c * span / ticks`, where `c` is 1 for Linear,
    /// 2 for EaseIn and EaseOut, and 1.5 for EaseInOut. In the rotation's angle
    /// metric it is `c * 4 * sin(angle / 2) / (1 + cos(angle / 2)) / ticks`, the
    /// bound for normalized linear interpolation along the shorter arc. `Step`
    /// promises continuity of value only; its jump at the end has no finite bound.
    ///
    /// # Panics
    /// When `ticks` is zero or `target` has a non-finite field.
    #[track_caller]
    pub fn retarget(&self, now: Tick, phase: Phase, target: T, ticks: u32) -> Track<T> {
        self.retarget_with(now, phase, target, ticks, 0)
    }

    /// [`Track::retarget`] with a behaviour broken on purpose.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn retarget_seeded(
        &self,
        now: Tick,
        phase: Phase,
        target: T,
        ticks: u32,
        fault: TrackFault,
    ) -> Track<T> {
        self.retarget_with(now, phase, target, ticks, fault as u8)
    }

    #[track_caller]
    fn retarget_with(
        &self,
        now: Tick,
        phase: Phase,
        target: T,
        ticks: u32,
        _fault: u8,
    ) -> Track<T> {
        assert!(
            ticks > 0,
            "a track retarget needs at least one tick; pass a positive duration"
        );
        #[cfg(debug_assertions)]
        let finite = _fault == TrackFault::NonFiniteTarget as u8 || target.is_finite();
        #[cfg(not(debug_assertions))]
        let finite = target.is_finite();
        assert!(
            finite,
            "a track retarget needs a finite target; pass a value with finite fields"
        );
        Track {
            value: self.at(now, phase.as_f32()),
            target,
            start: now,
            phase,
            ticks,
            curve: self.curve,
        }
    }
}

#[cfg(test)]
#[path = "tests/look_proof.rs"]
mod proof_tests;
