//! Lookup by the committed test identifier, with duplicate names in mount order.
use crate::{directory::Directory, SlotId};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

/// A turn can prepare a rename by retaining the two roots and replacing just
/// the paths to the old name, new name and site.
#[derive(Default, Clone)]
pub struct Names {
    order: Directory<(SlotId, Option<Rc<str>>, bool)>,
    buckets: Directory<Vec<(Rc<str>, Directory<SlotId>)>>,
}

fn fingerprint(name: &str) -> u64 {
    name.bytes().fold(0xcbf29ce484222325, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}
impl Names {
    /// Mount a site, or record whether a mounted site shows text. A site mounted under
    /// another generation of the slot is refused.
    pub fn show(&mut self, id: SlotId, text: bool) -> Result<(), crate::CoreFault> {
        match self.order.get_mut(id.slot.into()) {
            Some((site, _, shown)) if *site == id => *shown = text,
            Some(_) => return Err(crate::CoreFault::StaleBase),
            None => self.order.put(id.slot.into(), (id, None, text)),
        }
        Ok(())
    }
    /// Name a mounted site, or clear its name. The whole identity must match the site.
    pub fn rename(&mut self, id: SlotId, name: Option<String>) -> Result<(), crate::CoreFault> {
        let (site, old, _) = self
            .order
            .get_mut(id.slot.into())
            .ok_or(crate::CoreFault::StaleBase)?;
        if *site != id {
            return Err(crate::CoreFault::StaleBase);
        }
        if old.as_deref() == name.as_deref() {
            return Ok(());
        }
        if let Some(old) = old.take() {
            let key = fingerprint(&old);
            let bucket = self.buckets.get_mut(key).expect("indexed name");
            bucket.retain_mut(|(name, ids)| {
                if *name != old {
                    return true;
                }
                ids.remove(id.slot.into());
                ids.iter().next().is_some()
            });
            if bucket.is_empty() {
                self.buckets.remove(key);
            }
        }
        if let Some(name) = name {
            let key = fingerprint(&name);
            if self.buckets.get(key).is_none() {
                self.buckets.put(key, Vec::new());
            }
            let bucket = self.buckets.get_mut(key).unwrap();
            let name: Rc<str> = Rc::from(name);
            let at = bucket
                .iter()
                .position(|(n, _)| *n == name)
                .unwrap_or_else(|| {
                    bucket.push((name.clone(), Directory::default()));
                    bucket.len() - 1
                });
            bucket[at].1.put(id.slot.into(), id);
            *old = Some(name);
        }
        Ok(())
    }
    pub fn role(&self, id: SlotId) -> Option<(bool, Option<&str>)> {
        let (site, name, shown) = self.order.get(id.slot.into())?;
        (*site == id).then_some((*shown, name.as_deref()))
    }
    pub fn find(&self, name: &str) -> Option<SlotId> {
        let bucket = self.buckets.get(fingerprint(name))?;
        let (_, ids) = bucket.iter().find(|(n, _)| n.as_ref() == name)?;
        ids.iter().next().map(|(_, id)| *id)
    }
    pub fn iter(&self) -> impl Iterator<Item = (SlotId, &str, bool)> {
        self.order
            .iter()
            .filter_map(|(_, (id, name, shown))| Some((*id, name.as_deref()?, *shown)))
    }
}

/// The position a keyed collection occupies among the static sites.
#[derive(Clone, Copy)]
pub struct RegionPosition {
    pub parent: SlotId,
    pub cut: usize,
}
impl Names {
    pub fn views<'a>(
        &'a self,
        core: &'a crate::CoreSession,
        region: Option<RegionPosition>,
    ) -> impl Iterator<Item = (&'a str, Option<crate::scene_delta::Text>)> + 'a {
        let cut = region.map_or(usize::MAX, |r| r.cut);
        let named = move |before| {
            let reader = core.reader();
            self.iter()
                .filter(move |(id, _, _)| ((id.slot as usize) < cut) == before)
                .map(move |(id, name, shows)| {
                    (
                        name,
                        shows.then(|| reader.get(id).expect("mounted site").text),
                    )
                })
        };
        named(true)
            .chain(
                region
                    .into_iter()
                    .flat_map(move |r| crate::keyed::text::views(core, r.parent)),
            )
            .chain(named(false))
    }
    pub fn target(
        &self,
        core: &crate::CoreSession,
        region: Option<RegionPosition>,
        name: &str,
    ) -> Option<SlotId> {
        let static_id = self.find(name);
        let Some(r) = region else {
            return static_id;
        };
        static_id
            .filter(|id| (id.slot as usize) < r.cut)
            .or_else(|| crate::keyed::text::find(core, r.parent, name))
            .or(static_id)
    }
}
/// Host numbers outlive an individual callback. Each mount takes its number from the slot
/// allocator at mount time so lookups and publication order never alter replay identity. A
/// publication records numbers on a staged copy and installs them only once the host
/// revision is made.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct NodeNumbers {
    rebound: BTreeMap<u32, (SlotId, u32)>,
    by_number: BTreeMap<u32, SlotId>,
    scroll_offsets: BTreeMap<SlotId, f64>,
}
impl NodeNumbers {
    /// The last offset accepted through the host input boundary.
    pub fn scroll_offset(&self, id: SlotId) -> f64 {
        self.scroll_offsets.get(&id).copied().unwrap_or(0.)
    }
    /// Geometry commits before an edge action and survives its refusal.
    pub fn remember_offset(&mut self, id: SlotId, offset: f64) {
        if offset == 0. {
            self.scroll_offsets.remove(&id);
        } else {
            self.scroll_offsets.insert(id, offset);
        }
    }
    /// Commit an offset only after motion resolves to a finite position.
    pub fn scroll(
        &mut self,
        core: &crate::CoreSession,
        id: SlotId,
        move_from: impl FnOnce(f64, f64) -> f64,
    ) -> Option<(f64, f64)> {
        let max = core.scroll_port(id)?.maximum;
        let next = move_from(self.scroll_offset(id), max);
        if !next.is_finite() {
            return None;
        }
        let offset = next.clamp(0., max);
        self.remember_offset(id, offset);
        Some((offset, max))
    }
    fn record(&mut self, id: SlotId, number: u32) -> Result<u32, crate::CoreFault> {
        if id.generation == 0 {
            return Ok(id.slot + 1);
        }
        if let Some((held, existing)) = self.rebound.get(&id.slot) {
            if *held == id {
                return Ok(*existing);
            }
            if held.generation > id.generation {
                return Err(crate::CoreFault::StaleSlot);
            }
        }
        if let Some((previous, old)) = self.rebound.insert(id.slot, (id, number)) {
            self.by_number.remove(&old);
            self.scroll_offsets.remove(&previous);
        }
        self.by_number.insert(number, id);
        Ok(number)
    }
    pub fn number(
        &mut self,
        reader: &crate::scene_delta::ReaderProjection,
        id: SlotId,
    ) -> Result<u32, crate::CoreFault> {
        let number = reader.number(id).ok_or(crate::CoreFault::StaleSlot)?;
        self.record(id, number)
    }
    /// The number already issued to `id`, without issuing one.
    pub fn held(&self, id: SlotId) -> Option<u32> {
        if id.generation == 0 {
            return Some(id.slot + 1);
        }
        let (held, number) = self.rebound.get(&id.slot)?;
        (*held == id).then_some(*number)
    }
    /// The identity a host number was issued to, mounted or not.
    pub fn id(&self, number: u32) -> Option<SlotId> {
        if number <= crate::slot::SLOT_LIMIT {
            return Some(SlotId {
                slot: number.checked_sub(1)?,
                generation: 0,
            });
        }
        self.by_number.get(&number).copied()
    }
    /// The number [`Self::number`] records for `id` after the numbers already `staged`,
    /// without mutating `self`: [`Self::install`] records the staged numbers once their
    /// revision is published, and a refused publication leaves the numbers as they were.
    pub fn stage(
        &self,
        reader: &crate::scene_delta::ReaderProjection,
        staged: &mut StagedNumbers,
        id: SlotId,
    ) -> Result<u32, crate::CoreFault> {
        if id.generation == 0 {
            return Ok(id.slot + 1);
        }
        if let Some(&number) = staged.by_id.get(&id) {
            return Ok(number);
        }
        if let Some((held, number)) = self.rebound.get(&id.slot) {
            if *held == id {
                return Ok(*number);
            }
            if held.generation > id.generation {
                return Err(crate::CoreFault::StaleSlot);
            }
        }
        let number = reader.number(id).ok_or(crate::CoreFault::StaleSlot)?;
        staged.by_id.insert(id, number);
        staged.order.push((id, number));
        Ok(number)
    }
    /// Record the numbers [`Self::stage`] staged, in order.
    pub fn install(&mut self, staged: StagedNumbers) -> Result<(), crate::CoreFault> {
        for (id, number) in staged.order {
            let recorded = self.record(id, number)?;
            debug_assert_eq!(Some(&recorded), staged.by_id.get(&id));
        }
        Ok(())
    }
    pub fn resolve(
        &self,
        reader: &crate::scene_delta::ReaderProjection,
        number: u32,
    ) -> Option<SlotId> {
        reader.resolve(number)
    }
}

/// Host numbers staged for a publication and not yet recorded.
#[derive(Default)]
pub struct StagedNumbers {
    by_id: BTreeMap<SlotId, u32>,
    order: Vec<(SlotId, u32)>,
}

impl StagedNumbers {
    /// Seed a misnumbered entry in development builds for revision-oracle tests.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed_override(&mut self, id: SlotId, number: u32) {
        if self.by_id.insert(id, number).is_none() {
            self.order.push((id, number));
        } else if let Some((_, slot)) = self.order.iter_mut().find(|(k, _)| *k == id) {
            *slot = number;
        }
    }
}

/// A row in host numbering, including the closest enclosing navigation outlet.
pub struct HostRow {
    pub node: u32,
    pub generation: u32,
    pub children: Vec<u32>,
    pub row: crate::scene_delta::TextNode,
    pub outlet: Option<u32>,
    pub key: Option<u64>,
}
impl HostRow {
    pub fn update(
        node: u32,
        row: crate::scene_delta::TextNode,
        children: Vec<u32>,
    ) -> Result<Self, crate::CoreFault> {
        Ok(Self {
            node,
            generation: row.mount_generation,
            children,
            row,
            outlet: None,
            key: None,
        })
    }
}
impl NodeNumbers {
    /// Resolve a host input captured for a particular mounted generation.
    pub fn target(
        &self,
        reader: &crate::scene_delta::ReaderProjection,
        node: u32,
        generation: u32,
    ) -> Option<SlotId> {
        let id = reader.resolve(node)?;
        reader
            .get(id)
            .is_some_and(|row| row.mount_generation == generation)
            .then_some(id)
    }
    pub fn numbers(
        &mut self,
        reader: &crate::scene_delta::ReaderProjection,
        ids: impl IntoIterator<Item = SlotId>,
    ) -> Result<Vec<u32>, crate::CoreFault> {
        ids.into_iter().map(|id| self.number(reader, id)).collect()
    }
    pub fn walk<'a>(
        &'a mut self,
        reader: &'a crate::scene_delta::ReaderProjection,
        roots: &[SlotId],
        navigation: bool,
    ) -> impl Iterator<Item = Result<HostRow, crate::CoreFault>> + 'a {
        use crate::scene_delta::StringProperty;
        let mut outlets = BTreeMap::new();
        reader.preorder(roots).map(move |mounted| {
            let (row, children) = mounted?;
            let node = self.record(row.id, row.number)?;
            let mut outlet = None;
            let mut key = None;
            if navigation {
                outlet = row
                    .layout
                    .and_then(|l| l.parent)
                    .and_then(|p| outlets.get(&p))
                    .copied();
                key = row
                    .properties
                    .owned(StringProperty::NavigationKey)?
                    .and_then(|s| s.parse().ok());
                if let Some(below) = row
                    .properties
                    .string(StringProperty::NavigationBack)
                    .map(|_| node)
                    .or(outlet)
                {
                    outlets.insert(row.id, below);
                }
            }
            Ok(HostRow {
                node,
                generation: row.mount_generation,
                children: self.numbers(reader, children)?,
                row,
                outlet,
                key,
            })
        })
    }
}

pub mod navigation;

/// The host frame a row was published with. A host frame sums its ancestors' origins
/// in binary32, so a descendant's can change by one unit when only an ancestor moves:
/// such a descendant is republished, and one whose host frame is unchanged is not.
#[derive(Default, Clone)]
pub struct PublishedRows(Directory<(usize, [[u32; 2]; 2])>, usize);
impl PublishedRows {
    /// How many rows the last [`Self::changes`] returned.
    pub fn republished(&self) -> usize {
        self.1
    }
    /// The row's own origin in its parent and its published host origin.
    fn origins(row: &crate::scene_delta::TextNode, frame: [f32; 4]) -> [[u32; 2]; 2] {
        let [x, y, ..] = row.frame();
        [
            [x.to_bits(), y.to_bits()],
            [frame[0].to_bits(), frame[1].to_bits()],
        ]
    }
    pub fn insert(&mut self, row: &crate::scene_delta::TextNode, index: usize, frame: [f32; 4]) {
        self.0
            .put(row.id.bits(), (index, Self::origins(row, frame)));
    }
    /// Where the row is among the published items.
    pub fn index(&self, id: SlotId) -> Option<usize> {
        self.0.get(id.bits()).map(|r| r.0)
    }
    /// Move a published row to `index`, keeping its origins.
    pub fn place(&mut self, id: SlotId, index: usize) -> Result<(), crate::CoreFault> {
        let row = self
            .0
            .get_mut(id.bits())
            .ok_or(crate::CoreFault::StaleSlot)?;
        row.0 = index;
        Ok(())
    }
    /// Every published row, by slot: its place and origins. For a check that compares the
    /// whole index, surplus rows included.
    #[doc(hidden)]
    pub fn image(&self) -> Vec<(u64, usize, [[u32; 2]; 2])> {
        let mut rows: Vec<_> = self.0.iter().map(|(k, &(i, o))| (k, i, o)).collect();
        rows.sort_unstable();
        rows
    }
    /// Forget a row no longer published.
    pub fn remove(&mut self, id: SlotId) {
        self.0.remove(id.bits());
    }
    /// `frame` is the host frame the adapter publishes for a row.
    pub fn changes(
        &mut self,
        reader: &crate::scene_delta::ReaderProjection,
        updates: Vec<crate::scene_delta::TextNode>,
        frame: impl Fn(&crate::scene_delta::TextNode) -> [f32; 4],
    ) -> Result<Vec<(usize, crate::scene_delta::TextNode)>, crate::CoreFault> {
        let (rows, staged) = self.staged(reader, updates, frame, |_| false)?;
        self.install(staged);
        Ok(rows)
    }
    /// The rows [`Self::changes`] returns, with the origins it would record held apart
    /// until [`Self::install`]: a publication refused after this leaves the rows as they
    /// were. A descendant `fresh` names is published whole by its caller and skipped.
    pub fn staged(
        &self,
        reader: &crate::scene_delta::ReaderProjection,
        mut updates: Vec<crate::scene_delta::TextNode>,
        frame: impl Fn(&crate::scene_delta::TextNode) -> [f32; 4],
        fresh: impl Fn(SlotId) -> bool,
    ) -> Result<(Vec<(usize, crate::scene_delta::TextNode)>, StagedOrigins), crate::CoreFault> {
        let mut puts = Vec::new();
        let mut moved = Vec::new();
        for row in &updates {
            let key = row.id.bits();
            let &(index, before) = self.0.get(key).ok_or(crate::CoreFault::StaleSlot)?;
            let after = Self::origins(row, frame(row));
            if before != after {
                puts.push((key, (index, after)));
            }
            // A row whose own origin moved changes every descendant's ancestor sum.
            if before[0] != after[0] {
                moved.push(row.id);
            }
        }
        if !moved.is_empty() {
            let mut seen: alloc::collections::BTreeSet<_> =
                updates.iter().map(|row| row.id).collect();
            let mut stack = moved;
            let mut children = Vec::new();
            while let Some(id) = stack.pop() {
                let order = reader.child_order(id);
                children.clear();
                order.children(0, order.len(), &mut children);
                for &child in &children {
                    if fresh(child) {
                        continue;
                    }
                    stack.push(child);
                    if seen.contains(&child) {
                        continue;
                    }
                    let row = reader.get(child).ok_or(crate::CoreFault::StaleSlot)?;
                    let key = child.bits();
                    let &(index, before) = self.0.get(key).ok_or(crate::CoreFault::StaleSlot)?;
                    let after = Self::origins(&row, frame(&row));
                    if before[1] != after[1] {
                        puts.push((key, (index, after)));
                        seen.insert(child);
                        updates.push(row);
                    }
                }
            }
        }
        let count = updates.len();
        let rows = updates
            .into_iter()
            .map(|row| {
                let index = self
                    .0
                    .get(row.id.bits())
                    .ok_or(crate::CoreFault::StaleSlot)?
                    .0;
                Ok((index, row))
            })
            .collect::<Result<_, crate::CoreFault>>()?;
        Ok((rows, StagedOrigins(puts, count)))
    }
    /// Record origins a [`Self::staged`] change held apart.
    pub fn install(&mut self, staged: StagedOrigins) {
        for (key, value) in staged.0 {
            self.0.put(key, value);
        }
        self.1 = staged.1;
    }
}

/// Origins a staged change records once its publication succeeds.
#[derive(Default)]
pub struct StagedOrigins(Vec<(u64, (usize, [[u32; 2]; 2]))>, usize);
