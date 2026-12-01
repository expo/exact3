//! Pose slots (LLP 1183 D4): for each slot, the pose at the tick before and the
//! pose at the tick now, in two buffers written alternately.
//!
//! A sync writes the slots that changed into the buffer that becomes "now"; the
//! other buffer still holds what they were at the sync before. A slot written at one
//! sync and not at the next is written again then, so both buffers agree. A break is
//! written to both at once. A slot therefore costs 40 bytes at the sync it changes,
//! 40 at the first sync it does not, and 80 when it breaks.
//!
//! An entity's index is its slot. A look instance takes a slot of a second range,
//! which follows the entities' in each buffer and is named with [`INSTANCE`] set;
//! a producer takes runs of that range for poses of its own. A slot of the second
//! range holds the identity until it is first written, and its first pose is a
//! break.
//!
//! The generations turn when a sync reads a new tick, and not when it reads the
//! same tick again: a pose written then replaces the pose now and leaves the pose
//! before as it is.

use crate::mirror::Mirror;
use crate::producer::PoseRange;
use crate::records::Users;
use exact_game_core::data::{KeyMap, KeySet, OrderedMap, PackKey};
use exact_game_core::math::{Lerp, Pose, Quat, Vec3};
use exact_game_core::{Owner, ViewId};
#[cfg(debug_assertions)]
use std::cell::Cell;

/// Whose a record or an instance's slot is: the world's, or one view's overlay.
pub(crate) type Scope = Option<ViewId>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ScopeKey(pub Scope);
#[rustfmt::skip] impl PackKey for ScopeKey { #[inline(always)] fn pack(self) -> u64 { self.0.map(|v| v.0).pack() } #[inline(always)] fn unpack(r: u64) -> Self { Self(Option::<u32>::unpack(r).map(ViewId)) } }

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ViewKey(pub ViewId);
#[rustfmt::skip] impl PackKey for ViewKey { #[inline(always)] fn pack(self) -> u64 { self.0.0 as u64 } #[inline(always)] fn unpack(r: u64) -> Self { Self(ViewId(r as u32)) } }

/// Set in the number of a slot of the second range.
pub(crate) const INSTANCE: u32 = 0x8000_0000;
/// The bytes of one pose: a translation, a rotation and a scale.
pub(crate) const POSE_BYTES: usize = 40;

#[inline(always)]
fn encode_words(pose: &Pose) -> [[u8; 4]; POSE_BYTES / 4] {
    let (t, r, s) = (pose.translation, pose.rotation, pose.scale);
    [
        t.x.to_le_bytes(),
        t.y.to_le_bytes(),
        t.z.to_le_bytes(),
        r.x.to_le_bytes(),
        r.y.to_le_bytes(),
        r.z.to_le_bytes(),
        r.w.to_le_bytes(),
        s.x.to_le_bytes(),
        s.y.to_le_bytes(),
        s.z.to_le_bytes(),
    ]
}

/// Writes packed little-endian poses into a run of mirror slots.
#[cfg(target_arch = "wasm32")]
#[inline(never)]
pub(crate) fn encode_run(values: &[exact_game_core::WorldPose], dst: &mut [u8]) {
    let (words, _) = dst.as_chunks_mut::<4>();
    let (poses, _) = words.as_chunks_mut::<{ POSE_BYTES / 4 }>();
    for (out, value) in poses.iter_mut().zip(values) {
        *out = encode_words(&value.0);
    }
}

#[inline(always)]
pub(crate) fn encode(pose: &Pose) -> [u8; POSE_BYTES] {
    *encode_words(pose).as_flattened().first_chunk().unwrap()
}

pub(crate) fn decode(bytes: &[u8]) -> Pose {
    let mut f = [0.0f32; 10];
    for (field, bytes) in f.iter_mut().zip(bytes.chunks_exact(4)) {
        *field = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
    Pose {
        translation: Vec3::new(f[0], f[1], f[2]),
        rotation: Quat {
            x: f[3],
            y: f[4],
            z: f[5],
            w: f[6],
        },
        scale: Vec3::new(f[7], f[8], f[9]),
    }
}

/// One range of slots in both generations.
struct Range {
    generations: [Mirror; 2],
}

fn update_page(page: &mut ([u64; 64], u16), lo: u32, hi: u32, set: bool) -> usize {
    let mut delta = 0usize;
    for w in (lo >> 6) as usize..=((hi - 1) >> 6) as usize {
        let w_lo = (w as u32) << 6;
        let (s, e) = (lo.saturating_sub(w_lo), (hi - w_lo).min(64));
        let mask = (u64::MAX << s) & (u64::MAX >> (64 - e));
        let old = page.0[w];
        delta += if set { !old & mask } else { old & mask }.count_ones() as usize;
        page.0[w] = if set { old | mask } else { old & !mask };
    }
    page.1 = if set {
        page.1 + delta as u16
    } else {
        page.1 - delta as u16
    };
    delta
}

/// Sparse slot membership, with one ordered entry per touched page of 4,096 slots.
#[derive(Default)]
struct SparseSlots {
    pages: KeyMap<u32, ([u64; 64], u16)>,
    len: usize,
    #[cfg(debug_assertions)]
    lookups: Cell<u64>,
    #[cfg(debug_assertions)]
    omit_writes: bool,
    #[cfg(debug_assertions)]
    omit_reads: bool,
}

impl SparseSlots {
    fn contains(&self, slot: u32) -> bool {
        #[cfg(debug_assertions)]
        if !self.omit_reads {
            self.count_op(false);
        }
        self.pages
            .get(slot >> 12)
            .is_some_and(|p| p.0[((slot >> 6) & 63) as usize] >> (slot & 63) & 1 != 0)
    }

    #[inline]
    fn count_op(&self, write: bool) {
        #[cfg(debug_assertions)]
        {
            self.lookups
                .set(self.lookups.get() + u64::from(!write || !self.omit_writes));
        }
        #[cfg(not(debug_assertions))]
        let _ = write;
    }

    #[cfg(debug_assertions)]
    fn probe_run(&mut self, start: u32, len: u32) {
        for page in (start >> 12)..=((start + len - 1) >> 12) {
            self.count_op(false);
            std::hint::black_box(self.pages.get(page));
        }
    }

    fn update_run(&mut self, start: u32, len: u32, set: bool) -> usize {
        if len == 0 || (!set && self.len == 0) {
            return 0;
        }
        let (mut at, end, mut changed) = (start, start + len, 0usize);
        while at < end {
            let (page, lo) = (at >> 12, at & 4095);
            let hi = (lo + (end - at)).min(4096);
            self.count_op(false);
            let d = if let Some(p) = self.pages.get_mut(page) {
                let d = update_page(p, lo, hi, set);
                if !set && p.1 == 0 {
                    self.count_op(true);
                    self.pages.erase(page);
                }
                d
            } else if set {
                let mut p = ([0; 64], 0);
                let d = update_page(&mut p, lo, hi, true);
                self.count_op(true);
                self.pages.set(page, p);
                d
            } else {
                0
            };
            changed += d;
            self.len = if set { self.len + d } else { self.len - d };
            at += hi - lo;
        }
        changed
    }

    fn pop(&mut self, single: bool) -> Option<(u32, u32)> {
        if self.len == 0 {
            return None;
        }
        self.count_op(false);
        let (page, p) = self.pages.first_key_value()?;
        let (w0, &first) = p.0.iter().enumerate().find(|(_, b)| **b != 0)?;
        let b0 = first.trailing_zeros();
        let mut run = (first >> b0).trailing_ones();
        if single {
            run = 1;
        } else if b0 + run == 64 {
            for &word in &p.0[w0 + 1..] {
                let ones = word.trailing_ones();
                run += ones;
                if ones < 64 {
                    break;
                }
            }
        }
        let start = (page << 12) | ((w0 as u32) << 6) | b0;
        self.update_run(start, run, false);
        Some((start, run))
    }

    fn drop_entities(&mut self) {
        while self.len > 0 {
            self.count_op(false);
            let Some((p, page)) = self.pages.first_key_value() else {
                break;
            };
            if p >= INSTANCE >> 12 {
                break;
            }
            let count = page.1 as usize;
            self.count_op(true);
            self.pages.erase(p);
            self.len -= count;
        }
    }
}

impl Default for Range {
    fn default() -> Self {
        let fill = encode(&Pose::IDENTITY);
        Range {
            generations: [Mirror::new(&fill), Mirror::new(&fill)],
        }
    }
}

impl Range {
    fn copy_between(&mut self, dst: usize, start: u32, count: u32) -> u64 {
        let (a, b) = self.generations.split_at_mut(1);
        let (to, from) = if dst == 0 {
            (&mut a[0], &b[0])
        } else {
            (&mut b[0], &a[0])
        };
        to.set_slice(start, from.bytes(start, start + count))
    }
}

/// Single slots until a producer first requests a contiguous run.
#[derive(Default)]
pub(crate) struct Slots {
    free: KeySet<u32>,
    high: u32,
    pub many: Option<Box<Many>>,
    #[cfg(debug_assertions)]
    scan: bool,
    #[cfg(debug_assertions)]
    steps: u64,
    #[cfg(debug_assertions)]
    pub converted: u64,
    #[cfg(all(test, debug_assertions))]
    pub repeat_conversion: bool,
}
struct RunHooks {
    take: fn(&mut Runs, u32) -> u32,
    give: fn(&mut Runs, u32, u32),
}
pub(crate) struct Many {
    pub allocator: Runs,
    hooks: &'static RunHooks,
}
const RUNS: RunHooks = RunHooks {
    take: Runs::take,
    give: Runs::give,
};
impl Slots {
    pub fn high(&self) -> u32 {
        self.many.as_ref().map_or(self.high, |m| m.allocator.high)
    }
    pub fn single(&mut self) -> u32 {
        if let Some(m) = &mut self.many {
            return (m.hooks.take)(&mut m.allocator, 1);
        }
        let index = self.free.pop_first().unwrap_or(self.high);
        self.high = self.high.max(index + 1);
        index
    }
    pub fn run(&mut self, len: u32) -> u32 {
        if self.many.is_none() {
            let mut allocator = Runs::above(self.high);
            for slot in self.free.iter() {
                #[cfg(debug_assertions)]
                {
                    self.converted += 1;
                }
                #[cfg(all(test, debug_assertions))]
                if self.repeat_conversion {
                    for extra in self.free.iter() {
                        std::hint::black_box(extra);
                        self.converted += 1;
                    }
                }
                allocator.give(slot, 1);
            }
            #[cfg(debug_assertions)]
            {
                self.converted += allocator.free.comparisons();
            }
            self.free = KeySet::new();
            self.many = Some(Box::new(Many {
                allocator,
                hooks: &RUNS,
            }));
        }
        let m = self.many.as_mut().expect("run allocator installed");
        (m.hooks.take)(&mut m.allocator, len)
    }
    pub fn give(&mut self, index: u32, len: u32) {
        if let Some(m) = &mut self.many {
            #[cfg(debug_assertions)]
            let before = {
                m.allocator.scan = self.scan;
                m.allocator.steps
            };
            (m.hooks.give)(&mut m.allocator, index, len);
            #[cfg(debug_assertions)]
            {
                self.steps += m.allocator.steps - before;
            }
        } else {
            debug_assert_eq!(len, 1);
            #[cfg(debug_assertions)]
            let before = self.free.comparisons();
            #[cfg(debug_assertions)]
            if self.scan {
                for slot in self.free.iter() {
                    std::hint::black_box(slot);
                    self.steps += 1;
                }
            }
            self.free.insert(index);
            while self.high > 0 && self.free.remove(self.high - 1) {
                self.high -= 1;
            }
            #[cfg(debug_assertions)]
            {
                self.steps += self.free.comparisons() - before + 1;
            }
        }
    }
}

/// The free runs of the second range. The lowest run that fits is taken first.
#[derive(Default)]
pub(crate) struct Runs {
    /// Each free run below `high`: its first slot and its length.
    free: KeyMap<u32, u32>,
    #[cfg(debug_assertions)]
    pub(crate) searches: u64,
    #[cfg(all(test, debug_assertions))]
    pub(crate) split: bool,
    #[cfg(all(test, debug_assertions))]
    pub(crate) rescan: bool,
    pub(crate) high: u32,
    #[cfg(debug_assertions)]
    scan: bool,
    #[cfg(debug_assertions)]
    steps: u64,
}

impl Runs {
    pub(crate) fn above(high: u32) -> Self {
        Self {
            high,
            ..Self::default()
        }
    }

    pub(crate) fn take(&mut self, n: u32) -> u32 {
        #[cfg(all(test, debug_assertions))]
        let split = self.split;
        #[cfg(not(all(test, debug_assertions)))]
        let split = false;
        #[cfg(all(test, debug_assertions))]
        if self.rescan {
            for _ in self.free.iter() {
                self.searches += 1;
            }
        }
        let fits = self.free.iter().find(|(_, len)| {
            #[cfg(debug_assertions)]
            {
                self.searches += 1;
            }
            split || **len >= n
        });
        let Some((start, len)) = fits.map(|(start, len)| (start, *len)) else {
            self.high += n;
            return self.high - n;
        };
        self.free.erase(start);
        if len > n {
            self.free.set(start + n, len - n);
        }
        start
    }

    pub(crate) fn give(&mut self, mut start: u32, mut len: u32) {
        #[cfg(debug_assertions)]
        let before = if self.scan {
            let mut found = None;
            for (first, run) in self.free.iter() {
                self.steps += 1;
                if first < start {
                    found = Some((first, *run));
                } else {
                    break;
                }
            }
            found
        } else {
            let cmp = self.free.comparisons();
            let found = self
                .free
                .predecessor(start)
                .map(|(first, run)| (first, *run));
            self.steps += self.free.comparisons() - cmp + 1;
            found
        };
        #[cfg(not(debug_assertions))]
        let before = self
            .free
            .predecessor(start)
            .map(|(first, run)| (first, *run));
        if let Some((first, run)) = before {
            if first + run == start {
                self.free.erase(first);
                (start, len) = (first, len + run);
            }
        }
        if let Some(&run) = self.free.get(start + len) {
            self.free.erase(start + len);
            len += run;
        }
        match start + len == self.high {
            true => self.high = start,
            false => self.free.set(start, len),
        }
    }
}

/// One slot range, with its pending settlement and its two mirrors.
#[derive(Default)]
pub(crate) struct Generations {
    range: Range,
    /// The mirror holding the current tick, except for pending slots.
    now: usize,
    /// Slots written this tick whose generations still differ.
    unsettled: SparseSlots,
    /// Slots awaiting a copy from the previous mirror after a turn.
    pending: SparseSlots,
    /// Newly allocated instance slots awaiting their first write.
    fresh: SparseSlots,
    pub reallocate: bool,
    #[cfg(debug_assertions)]
    pub dense_sets: bool,
    #[cfg(debug_assertions)]
    extra_lookup: bool,
    #[cfg(debug_assertions)]
    set_visits: u64,
    #[cfg(debug_assertions)]
    mirror_writes: u64,
}
impl Generations {
    fn range(&mut self, slot: u32) -> (&mut Range, u32) {
        (&mut self.range, slot & !INSTANCE)
    }
    pub fn now(&self) -> usize {
        self.now
    }
    pub fn moving(&self) -> bool {
        self.unsettled.len != 0
    }
    /// Turns the generations, for a sync that reads a new tick: the other buffer
    /// becomes "now". What was written at the tick before is written into it by
    /// [`Generations::finish`], unless the sync writes it first.
    pub fn turn(&mut self) {
        self.now ^= 1;
        if cfg!(debug_assertions) && self.reallocate {
            self.pending = std::mem::take(&mut self.unsettled);
        } else {
            std::mem::swap(&mut self.pending, &mut self.unsettled);
        }
    }
    /// Writes a contiguous run of entity slots `start..start + count`, encoding
    /// directly into the generation mirror(s). Returns the bytes marked.
    pub fn write_entity_run(
        &mut self,
        start: u32,
        count: u32,
        breaks: bool,
        encode_run: impl FnOnce(&mut [u8]),
    ) -> u64 {
        debug_assert!(count > 0);
        self.pending.update_run(start, count, false);
        #[cfg(debug_assertions)]
        if self.extra_lookup {
            self.fresh.probe_run(start, count);
        }
        let mut marked = self.range.generations[self.now].write_run(start, count, encode_run);
        if breaks {
            marked += self.range.copy_between(self.now ^ 1, start, count);
        }
        self.unsettled.update_run(start, count, !breaks);
        #[cfg(debug_assertions)]
        {
            self.set_visits += u64::from(!breaks) * count.div_ceil(4096) as u64;
            self.mirror_writes += 1 + u64::from(breaks);
        }
        marked
    }
    /// Writes a slot's pose at the tick now, and at the tick before too when it is
    /// a break or the slot's first pose. Returns the bytes marked for upload.
    pub fn write(&mut self, slot: u32, pose: &Pose, breaks: bool) -> u64 {
        self.pending.update_run(slot, 1, false);
        let breaks = (self.fresh.update_run(slot, 1, false) != 0) | breaks;
        let (now, bytes) = (self.now, encode(pose));
        let (range, index) = self.range(slot);
        let mut marked = range.generations[now].set(index, &bytes);
        if breaks {
            marked += range.generations[now ^ 1].set(index, &bytes);
        }
        self.unsettled.update_run(slot, 1, !breaks);
        #[cfg(debug_assertions)]
        {
            self.set_visits += u64::from(!breaks);
            self.mirror_writes += 1 + u64::from(breaks);
        }
        marked
    }
    /// Ends a sync. Each slot that was written at the tick before and not in this
    /// sync is given the pose it had, so both generations agree; `stale` leaves
    /// them as they are (a seeded fault). A slot taken and never written is given
    /// the identity. Returns the bytes marked.
    pub fn finish(&mut self, stale: bool, slot_by_slot: bool) -> u64 {
        let (now, mut marked) = (self.now, 0);
        #[cfg(debug_assertions)]
        let had_pending = self.pending.len != 0;
        let single = cfg!(debug_assertions) && slot_by_slot;
        while let Some((start, count)) = self.pending.pop(single) {
            if !stale {
                let (range, base) = self.range(start);
                marked += range.copy_between(now, base, count);
            }
            #[cfg(debug_assertions)]
            {
                self.set_visits += 1;
                self.mirror_writes += u64::from(!stale);
            }
        }
        #[cfg(debug_assertions)]
        if self.dense_sets && (had_pending || self.unsettled.len != 0) {
            let slots = self.len() as usize;
            let dense = vec![false; slots];
            for entry in &dense {
                std::hint::black_box(entry);
                self.set_visits += 1;
            }
        }
        while let Some((slot, _)) = self.fresh.pop(true) {
            #[cfg(debug_assertions)]
            {
                self.set_visits += 1;
            }
            marked += self.write(slot, &Pose::IDENTITY, true);
        }
        marked
    }
    pub fn holds(&self, index: u32) -> bool {
        let identity = encode(&Pose::IDENTITY);
        let mut generations = self.range.generations.iter();
        generations.any(|mirror| mirror.get(index) != identity)
    }
    /// Reads the latest pose even before pending settlement is copied forward.
    pub fn latest(&self, slot: u32) -> Pose {
        let pending = self.pending.contains(slot);
        self.read(slot, self.now ^ usize::from(pending))
    }
    pub fn pair(&self, slot: u32) -> (Pose, Pose) {
        (self.read(slot, self.now ^ 1), self.read(slot, self.now))
    }
    fn dropped(&mut self, slots: std::ops::Range<u32>) {
        let len = slots.end - slots.start;
        self.unsettled.update_run(slots.start, len, false);
        self.pending.update_run(slots.start, len, false);
        self.fresh.update_run(slots.start, len, false);
    }
    pub fn cover(&mut self, slots: u32) {
        let identity = encode(&Pose::IDENTITY);
        for mirror in &mut self.range.generations {
            if mirror.len() < slots {
                mirror.set(slots - 1, &identity);
            }
        }
    }
    fn read(&self, slot: u32, generation: usize) -> Pose {
        decode(self.range.generations[generation].get(slot & !INSTANCE))
    }
    fn len(&self) -> u32 {
        self.range.generations[0]
            .len()
            .max(self.range.generations[1].len())
    }
    #[cfg(debug_assertions)]
    fn counters(&self) -> (u64, u64, u64) {
        (
            self.set_visits,
            self.unsettled.lookups.get() + self.pending.lookups.get() + self.fresh.lookups.get(),
            self.mirror_writes,
        )
    }
}

/// Instance allocations and generations, writable while entity poses are read.
#[derive(Default)]
pub(crate) struct Instances {
    data: Generations,
    slots: OrderedMap<(Scope, Owner), (u32, u32)>,
    taken: Vec<(Scope, Owner)>,
    runs: Slots,
    held: KeyMap<u32, (PoseRange, Users)>,
    generation: u32,
    pub collide: bool,
}
impl Instances {
    /// The slot of an instance, taking the lowest free one when it has none. Each
    /// call is one use; [`Instances::release`] ends one.
    pub fn acquire(&mut self, key: &(Scope, Owner)) -> u32 {
        if let Some((slot, uses)) = self.slots.get_mut(key) {
            *uses += 1;
            return *slot;
        }
        let index = self.runs.single();
        let slot = match self.collide {
            true => index,
            false => index | INSTANCE,
        };
        self.slots.insert(key.clone(), (slot, 1));
        self.data.fresh.update_run(slot, 1, true);
        self.taken.push(key.clone());
        slot
    }
    pub fn slot(&self, key: &(Scope, Owner)) -> Option<u32> {
        self.slots.get(key).map(|(slot, _)| *slot)
    }
    pub fn taken(&mut self) -> Vec<(Scope, Owner)> {
        std::mem::take(&mut self.taken)
    }
    /// Ends one use of an instance's slot. A slot with no use left is free.
    pub fn release(&mut self, key: &(Scope, Owner)) {
        let Some((slot, uses)) = self.slots.get_mut(key) else {
            return;
        };
        *uses -= 1;
        if *uses == 0 {
            let slot = *slot;
            self.slots.remove(key);
            self.runs.give(slot & !INSTANCE, 1);
            self.data.dropped(slot..slot + 1);
        }
    }
    /// A run of `len` slots for a producer's own poses: the lowest that fits.
    pub fn take_run(&mut self, len: u32, owner: u32, renderer: u64) -> PoseRange {
        let generation = self.generation;
        self.generation = match generation.checked_add(1) {
            Some(next) => next,
            None => crate::refusal::pose_generations(),
        };
        let first = self.runs.run(len) | INSTANCE;
        self.data.fresh.update_run(first, len, true);
        let range = PoseRange {
            first,
            len,
            generation,
            owner,
            renderer,
        };
        self.held.set(first, (range, Users::new()));
        range
    }
    pub fn named(&mut self, range: PoseRange) -> Option<&mut Users> {
        let held = self.held.get_mut(range.first)?;
        (held.0 == range).then_some(&mut held.1)
    }
    /// Frees a producer's run.
    pub fn give_run(&mut self, range: PoseRange) {
        self.held.erase(range.first);
        self.runs.give(range.first & !INSTANCE, range.len);
        self.data.dropped(range.first..range.first + range.len);
    }
    pub fn write(&mut self, slot: u32, pose: &Pose, breaks: bool) -> u64 {
        self.data.write(slot, pose, breaks)
    }
}

/// Entity generations can be read while a producer writes instance poses.
#[derive(Default)]
pub(crate) struct Poses {
    #[cfg(debug_assertions)]
    pub admissions: std::cell::Cell<u64>,
    pub entities: Generations,
    pub instances: Instances,
}
impl Poses {
    #[cfg(debug_assertions)]
    pub fn seed_reads(&mut self, omit: bool) {
        self.entities.pending.omit_reads = omit;
        self.entities.unsettled.omit_reads = omit;
    }
    #[cfg(debug_assertions)]
    pub fn set_faults(&mut self, scan: bool, omit_writes: bool, extra_lookup: bool) {
        self.instances.runs.scan = scan;
        for data in [&mut self.entities, &mut self.instances.data] {
            data.extra_lookup = extra_lookup;
            for set in [&mut data.unsettled, &mut data.pending, &mut data.fresh] {
                set.omit_writes = omit_writes;
            }
        }
    }
    #[cfg(debug_assertions)]
    pub fn counters(&self) -> (u64, u64, u64, u64) {
        let a = self.entities.counters();
        let b = self.instances.data.counters();
        (a.0 + b.0, a.1 + b.1, a.2 + b.2, self.instances.runs.steps)
    }
    pub fn now(&self) -> usize {
        self.entities.now()
    }
    pub fn moving(&self) -> bool {
        self.entities.moving() || self.instances.data.moving()
    }
    pub fn turn(&mut self) {
        self.entities.turn();
        self.instances.data.turn();
    }
    pub fn write_entity_run(
        &mut self,
        start: u32,
        count: u32,
        breaks: bool,
        encode: impl FnOnce(&mut [u8]),
    ) -> u64 {
        self.entities.write_entity_run(start, count, breaks, encode)
    }
    pub fn write(&mut self, slot: u32, pose: &Pose, breaks: bool) -> u64 {
        if slot & INSTANCE == 0 {
            self.entities.write(slot, pose, breaks)
        } else {
            self.instances.write(slot, pose, breaks)
        }
    }
    pub fn finish(&mut self, stale: bool, single: bool) -> u64 {
        self.entities.finish(stale, single) + self.instances.data.finish(stale, single)
    }
    pub fn forget_entities(&mut self) {
        self.entities.range = Range::default();
        self.entities.unsettled.drop_entities();
        self.entities.pending.drop_entities();
    }
    pub fn holds(&self, index: u32) -> bool {
        self.entities.holds(index)
    }
    pub fn admit(&self, pose: Pose) -> Pose {
        #[cfg(debug_assertions)]
        self.admissions.set(self.admissions.get() + 1);
        pose.admitted()
    }

    /// The two endpoints as the shader uses them, for a reader of this slot.
    pub fn drawn_pair(&self, slot: u32) -> (Pose, Pose) {
        let (before, now) = self.pair(slot);
        (self.admit(before), self.admit(now))
    }

    pub fn pair(&self, slot: u32) -> (Pose, Pose) {
        if slot & INSTANCE == 0 {
            self.entities.pair(slot)
        } else {
            self.instances.data.pair(slot)
        }
    }
    pub fn slot(&self, key: &(Scope, Owner)) -> Option<u32> {
        self.instances.slot(key)
    }
    pub fn taken(&mut self) -> Vec<(Scope, Owner)> {
        self.instances.taken()
    }
    pub fn cover(&mut self, slots: u32) {
        self.entities.cover(slots);
    }
    pub fn lens(&self) -> (u32, u32) {
        (self.entities.len(), self.instances.data.len())
    }
    pub fn mirrors(&mut self, generation: usize) -> [&mut Mirror; 2] {
        [
            &mut self.entities.range.generations[generation],
            &mut self.instances.data.range.generations[generation],
        ]
    }
    #[cfg(debug_assertions)]
    pub fn seed_sets(&mut self, reallocate: bool, dense: bool) {
        for data in [&mut self.entities, &mut self.instances.data] {
            data.reallocate = reallocate;
            data.dense_sets = dense;
        }
    }
}
/// A pose between two, as the shaders mix them: translation and scale along the
/// line, rotation along the shorter arc.
pub(crate) fn mix(before: Pose, now: Pose, phase: f32) -> Pose {
    before.lerp(now, phase)
}
