use crate::{effect::words, Tick};
use exact_game_core::{
    math::{Lerp, Pose},
    Owner,
};

#[cfg(all(test, debug_assertions))]
#[path = "../tests/history_seeds/mod.rs"]
mod tests;

/// A sample or fill; a fill remembers the later sample that justified it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub tick: Tick,
    pub source: Tick,
    pub pose: Pose,
    pub density: u32,
    pub sample: bool,
    pub broke: bool,
}
impl Entry {
    /// 64 bytes: tick, source tick, full pose, density, sample flag. See `layout.md`.
    pub fn payload(&self) -> [u8; 64] {
        let p = self.pose;
        words([
            self.tick.0 as u32,
            (self.tick.0 >> 32) as u32,
            self.source.0 as u32,
            (self.source.0 >> 32) as u32,
            p.translation.x.to_bits(),
            p.translation.y.to_bits(),
            p.translation.z.to_bits(),
            p.rotation.x.to_bits(),
            p.rotation.y.to_bits(),
            p.rotation.z.to_bits(),
            p.rotation.w.to_bits(),
            p.scale.x.to_bits(),
            p.scale.y.to_bits(),
            p.scale.z.to_bits(),
            self.density,
            u32::from(self.sample) | (u32::from(self.broke) << 1) | 4,
        ])
    }
}
/// Whether the retained history answered a restore, or needs a new base sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    Retained,
    Reset,
}
/// Packs three logical entries into four records; absent entries and tail bytes are zero.
fn packed(entries: impl Iterator<Item = Option<Entry>>) -> Vec<[u8; 48]> {
    let mut bytes = Vec::new();
    for entry in entries {
        bytes.extend_from_slice(&entry.map_or([0; 64], |e| e.payload()));
    }
    bytes.resize(bytes.len().div_ceil(48) * 48, 0);
    bytes
        .chunks_exact(48)
        .map(|b| b.try_into().unwrap())
        .collect()
}
/// A bounded birth history. Samples are exact; missing presentations are linearly filled.
#[derive(Clone, Debug)]
pub struct Ring {
    entries: Vec<Option<Entry>>,
    samples: Vec<Option<Tick>>,
    base: Option<Entry>,
    initialized: bool,
    longest: u32,
    anchor: Option<Entry>,
    depth: u16,
    earliest: Tick,
    #[cfg(debug_assertions)]
    writes: u64,
    #[cfg(debug_assertions)]
    visits: u64,
    #[cfg(debug_assertions)]
    markers: u64,
}
impl Ring {
    pub fn new(longest: u32) -> Self {
        Self::with_depth(longest, crate::Build::default().restore_depth)
    }
    /// Retains a lifetime plus the game's restore depth; refuses lives above 3600 ticks.
    pub fn with_depth(longest: u32, depth: u16) -> Self {
        assert!(longest <= 3600, "ring life must be at most 3600 ticks");
        let capacity = (longest + 2 + u32::from(depth)).next_power_of_two() as usize;
        Self {
            entries: vec![None; capacity],
            samples: vec![None; capacity],
            base: None,
            initialized: false,
            longest,
            anchor: None,
            depth,
            earliest: Tick(0),
            #[cfg(debug_assertions)]
            writes: 0,
            #[cfg(debug_assertions)]
            visits: 0,
            #[cfg(debug_assertions)]
            markers: 0,
        }
    }
    pub fn capacity(&self) -> usize {
        self.entries.len()
    }
    /// Earliest tick whose whole live birth window remains answerable.
    pub fn earliest_restore(&self) -> Tick {
        self.earliest
    }
    /// The fixed pose and density for births before this history's first sample.
    pub fn base(&self) -> Option<&Entry> {
        self.base.as_ref()
    }
    /// Base entry, then every ring slot, densely packed into 48-byte records.
    pub fn payload(&self) -> Vec<[u8; 48]> {
        packed(std::iter::once(self.base).chain(self.entries.iter().copied()))
    }
    pub fn entry(&self, tick: Tick) -> Option<&Entry> {
        self.entries[tick.0 as usize & (self.capacity() - 1)]
            .as_ref()
            .filter(|entry| entry.tick == tick)
    }
    fn latest(&mut self, tick: Tick) -> Option<(Entry, Tick)> {
        #[cfg(debug_assertions)]
        {
            self.visits += self.capacity() as u64 + 1;
        }
        let value = self
            .entries
            .iter()
            .flatten()
            .chain(self.anchor.iter())
            .filter(|e| e.sample && e.tick <= tick)
            .max_by_key(|e| e.tick)
            .copied()?;
        #[cfg(debug_assertions)]
        {
            self.visits += self.capacity() as u64;
        }
        let sampled = self
            .samples
            .iter()
            .flatten()
            .copied()
            .filter(|t| *t <= tick)
            .max()
            .unwrap_or(value.tick)
            .max(value.tick);
        Some((
            Entry {
                tick: sampled,
                source: sampled,
                broke: value.broke && sampled == value.tick,
                ..value
            },
            value.tick,
        ))
    }
    fn keep_sample(&mut self, entry: Entry) {
        if entry.sample && self.anchor.is_none_or(|a| a.tick < entry.tick) {
            #[cfg(debug_assertions)]
            {
                self.markers += 1;
            }
            self.anchor = Some(entry);
        }
    }
    fn write(&mut self, entry: Entry) {
        let index = entry.tick.0 as usize & (self.capacity() - 1);
        if let Some(old) = self.entries[index].filter(|e| e.tick != entry.tick) {
            self.keep_sample(old);
        }
        self.entries[index] = Some(entry);
        #[cfg(debug_assertions)]
        {
            self.writes += 1;
        }
    }
    /// Records every sample tick; unchanged values write only a CPU tick marker.
    /// A change materializes at most capacity entries. The read frontier is unused.
    pub fn sample(
        &mut self,
        tick: Tick,
        _previously_read: Tick,
        pose: Pose,
        density: u32,
        broke: bool,
    ) {
        self.sample_kind::<false>(tick, pose, density, broke);
    }
    /// Samples a local density without retaining world-pose interpolation code.
    pub fn sample_density(&mut self, tick: Tick, density: u32) {
        self.sample_kind::<true>(tick, Pose::IDENTITY, density, false);
    }
    fn sample_kind<const LOCAL: bool>(
        &mut self,
        tick: Tick,
        pose: Pose,
        density: u32,
        broke: bool,
    ) {
        let last = self.latest(tick);
        let index = tick.0 as usize & (self.capacity() - 1);
        if let Some(old) = self.samples[index].filter(|old| *old != tick) {
            if let Some((entry, _)) = self.latest(old) {
                self.keep_sample(entry);
            }
        }
        #[cfg(debug_assertions)]
        {
            self.markers += u64::from(self.samples[index] != Some(tick));
        }
        self.samples[index] = Some(tick);
        let entry = Entry {
            tick,
            source: tick,
            pose,
            density,
            sample: true,
            broke,
        };
        self.earliest = self
            .earliest
            .max(Tick(tick.0.saturating_sub(u64::from(self.depth))));
        if !self.initialized {
            self.initialized = true;
            self.base = Some(entry);
            self.earliest = tick;
        }
        self.base = self
            .base
            .filter(|e| self.earliest.0.saturating_sub(e.tick.0) <= u64::from(self.longest));
        if let Some((last, _)) = last {
            if (LOCAL || last.pose == pose)
                && last.density == density
                && !broke
                && (last.tick != tick || !last.broke)
            {
                return;
            }
        }
        if let Some((last, value_tick)) = tick.0.checked_sub(1).and_then(|t| self.latest(Tick(t))) {
            let start = value_tick
                .0
                .saturating_add(1)
                .max(tick.0.saturating_sub(self.capacity() as u64 - 1));
            let mut source = last.tick;
            for time in (start..tick.0).rev() {
                let sampled =
                    self.samples[time as usize & (self.capacity() - 1)] == Some(Tick(time));
                let (place, amount, source, broken) = if time <= last.tick.0 {
                    if sampled {
                        source = Tick(time);
                    }
                    (last.pose, last.density, source, false)
                } else {
                    (
                        if LOCAL || broke {
                            pose
                        } else {
                            last.pose.lerp(
                                pose,
                                (time - last.tick.0) as f32 / (tick.0 - last.tick.0) as f32,
                            )
                        },
                        density,
                        tick,
                        broke,
                    )
                };
                self.write(Entry {
                    tick: Tick(time),
                    source,
                    pose: place,
                    density: amount,
                    sample: sampled,
                    broke: broken,
                });
            }
        }
        self.write(entry);
    }
    /// Drops samples after T and fills whose later sample is gone; remembers no refill state.
    /// A load or restore before the horizon needs a new base sample.
    pub fn restore(&mut self, tick: Option<Tick>) -> Restored {
        let reset = tick.is_none_or(|t| t < self.earliest);
        let tick = tick.filter(|_| !reset);
        for entry in &mut self.entries {
            if entry.is_some_and(|e| tick.is_none_or(|t| e.tick > t || e.source > t)) {
                *entry = None;
            }
        }
        for sample in &mut self.samples {
            if sample.is_some_and(|s| tick.is_none_or(|t| s > t)) {
                *sample = None;
            }
        }
        self.anchor = self.anchor.filter(|e| tick.is_some_and(|t| e.tick <= t));
        if reset {
            self.base = None;
            self.initialized = false;
            self.earliest = Tick(0);
            Restored::Reset
        } else {
            Restored::Retained
        }
    }
    /// Births between ticks interpolate poses and retain the earlier tick's density.
    pub fn birth(&self, tick: Tick, phase: u8, fallback: Pose, density: u32) -> (Pose, u32) {
        if let Some(base) = self.base.filter(|e| tick < e.tick) {
            return (base.pose, base.density);
        }
        let a = self.entry(tick);
        let b = tick.0.checked_add(1).and_then(|t| self.entry(Tick(t)));
        let before = a.map_or(fallback, |e| e.pose);
        let pose = if b.is_some_and(|e| e.broke) {
            before
        } else {
            before.lerp(b.map_or(fallback, |e| e.pose), f32::from(phase) / 256.0)
        };
        (pose, a.map_or(density, |e| e.density))
    }
    #[cfg(debug_assertions)]
    pub fn writes(&self) -> u64 {
        self.writes
    }
    #[cfg(debug_assertions)]
    pub fn visits(&self) -> u64 {
        self.visits
    }
    #[cfg(debug_assertions)]
    pub fn markers(&self) -> u64 {
        self.markers
    }
    #[cfg(debug_assertions)]
    pub fn reset_work(&mut self) {
        self.writes = 0;
        self.visits = 0;
        self.markers = 0;
    }
}
/// One generation's budget request. Rejected rows remain in the sorted slice for reporting.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub owner: Owner,
    pub part: u16,
    pub slots: u32,
    pub rings: u32,
}
/// Whole generations in owner then part order; after the first refusal, the suffix is refused.
pub fn admit(rows: &mut [Candidate], slots: u32, rings: u32) -> Vec<bool> {
    rows.sort_unstable_by(|a, b| (&a.owner, a.part).cmp(&(&b.owner, b.part)));
    let (mut left, mut history, mut fits) = (slots, rings, true);
    rows.iter()
        .map(|row| {
            fits &= row.slots <= left && row.rings <= history;
            if fits {
                left -= row.slots;
                history -= row.rings;
            }
            fits
        })
        .collect()
}

/// At most 256 ribbon points; sampling writes one point or nothing, even at rest.
#[derive(Clone, Debug)]
pub struct TrailPoints {
    effect: crate::TrailEffect,
    points: std::collections::VecDeque<Entry>,
    depth: u16,
    earliest: Tick,
    base: Option<Entry>,
    initialized: bool,
}
impl TrailPoints {
    /// Takes a trail from a validated table; refuses invalid point counts or spacing.
    pub fn new(effect: crate::TrailEffect) -> Self {
        Self::with_depth(effect, crate::Build::default().restore_depth)
    }
    /// Retains the visible points plus one possible point per restore tick.
    pub fn with_depth(effect: crate::TrailEffect, depth: u16) -> Self {
        assert!(
            (2..=256).contains(&effect.points)
                && effect.spacing.is_finite()
                && effect.spacing > 0.0,
            "use a trail from a validated table"
        );
        Self {
            effect,
            points: std::collections::VecDeque::with_capacity(
                effect.points as usize + usize::from(depth),
            ),
            depth,
            earliest: Tick(0),
            base: None,
            initialized: false,
        }
    }
    /// Appends at most one point a tick, after the spacing is crossed. Breaks mark a separate segment and retain older points for a restore.
    pub fn sample(&mut self, tick: Tick, pose: Pose, broke: bool) -> bool {
        if self.points.back().is_some_and(|p| {
            p.tick >= tick
                || (!broke
                    && (pose.translation - p.pose.translation).length() < self.effect.spacing)
        }) {
            return false;
        }
        if self.points.len() == self.effect.points as usize + usize::from(self.depth) {
            self.points.pop_front();
        }
        let entry = Entry {
            tick,
            source: tick,
            pose,
            density: 65536,
            sample: true,
            broke,
        };
        self.earliest = self
            .earliest
            .max(Tick(tick.0.saturating_sub(u64::from(self.depth))));
        if !self.initialized {
            self.initialized = true;
            self.base = Some(entry);
            self.earliest = tick;
        }
        self.base = self.base.filter(|e| {
            self.earliest.0.saturating_sub(e.tick.0)
                <= exact_game_math::ceil(self.effect.style.life) as u64
        });
        self.points.push_back(entry);
        true
    }
    pub fn points(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.points.iter().skip(
            self.points
                .len()
                .saturating_sub(self.effect.points as usize),
        )
    }
    /// Base entry and the visible points, followed by zero padding to whole records.
    pub fn payload(&self) -> Vec<[u8; 48]> {
        packed(std::iter::once(self.base).chain(self.points().copied().map(Some)))
    }
    pub fn earliest_restore(&self) -> Tick {
        self.earliest
    }
    pub fn base(&self) -> Option<&Entry> {
        self.base.as_ref()
    }
    /// A deeper restore clears the points; the next sample fixes the new history's base.
    pub fn restore(&mut self, tick: Option<Tick>) -> Restored {
        let reset = tick.is_none_or(|t| t < self.earliest);
        let tick = tick.filter(|_| !reset);
        self.points.retain(|p| tick.is_some_and(|t| p.tick <= t));
        if reset {
            self.base = None;
            self.initialized = false;
            self.earliest = Tick(0);
            Restored::Reset
        } else {
            Restored::Retained
        }
    }
    pub fn deadline(&self) -> Option<Tick> {
        self.points.back().map(|p| {
            Tick(
                p.tick
                    .0
                    .saturating_add(exact_game_math::ceil(self.effect.style.life) as u64 + 1),
            )
        })
    }
}
