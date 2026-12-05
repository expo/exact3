//! Lexical state of a keyed arm. A render constructs the next set of live
//! frames alongside the scene. Discarding it also discards its local writes.
use alloc::{collections::BTreeMap, rc::Rc, string::String};

pub type LocalWrites<V> = BTreeMap<String, BTreeMap<u32, V>>;

#[derive(Clone)]
pub struct Context<V>(Option<Rc<Frame<V>>>);
struct Frame<V> {
    region: Option<u32>,
    outer: Context<V>,
    address: String,
    value: Option<V>,
    index: Option<usize>,
    locals: BTreeMap<u32, V>,
}
impl<V> Default for Context<V> {
    fn default() -> Self {
        Self(None)
    }
}
impl<V> Context<V> {
    /// Number of frames between this occurrence and the requested lexical owner.
    pub fn cut(&self, region: Option<u32>) -> Option<u16> {
        let mut frame = self.0.as_deref();
        let mut depth = 0u16;
        while let Some(f) = frame {
            if region.is_some() && region == f.region {
                return Some(depth);
            }
            depth = depth.checked_add(1)?;
            frame = f.outer.0.as_deref();
        }
        region.is_none().then_some(depth)
    }
    pub fn owner_slot(&self, id: u32) -> Option<(&str, &V)> {
        let mut frame = self.0.as_deref();
        while let Some(f) = frame {
            if let Some(v) = f.locals.get(&id) {
                return Some((&f.address, v));
            }
            frame = f.outer.0.as_deref();
        }
        None
    }
    pub fn stage(
        &self,
        changes: &mut LocalWrites<V>,
        slot: u32,
        value: V,
        equal: impl FnOnce(&V, &V) -> bool,
    ) -> Result<(), crate::CoreFault> {
        let (address, old) = self.owner_slot(slot).ok_or(crate::CoreFault::StaleScope)?;
        if !equal(old, &value) {
            changes
                .entry(address.into())
                .or_default()
                .insert(slot, value);
        }
        Ok(())
    }
    fn frame(&self, depth: u16) -> Option<&Frame<V>> {
        let mut frame = self.0.as_deref()?;
        for _ in 0..depth {
            frame = frame.outer.0.as_deref()?;
        }
        Some(frame)
    }
    pub fn item(&self, depth: u16) -> Option<(&V, usize)> {
        let frame = self.frame(depth)?;
        Some((frame.value.as_ref()?, frame.index?))
    }
    pub fn bound(&self, depth: u16) -> Option<&V> {
        let frame = self.frame(depth)?;
        frame.value.as_ref().filter(|_| frame.index.is_none())
    }
}
/// Only frames with locals and sites that take input need an index.
pub struct Instances<V> {
    pub(super) fields:
        BTreeMap<crate::SlotId, alloc::vec::Vec<(crate::scene_delta::Field, Option<V>)>>,
    frames: BTreeMap<String, Rc<Frame<V>>>,
    sites: BTreeMap<String, (u32, Context<V>)>,
}
impl<V> Default for Instances<V> {
    fn default() -> Self {
        Self {
            fields: BTreeMap::new(),
            frames: BTreeMap::new(),
            sites: BTreeMap::new(),
        }
    }
}
impl<V> Instances<V> {
    /// The fields cached for a row, as its last render evaluated them.
    pub fn fields(&self, id: crate::SlotId) -> &[(crate::scene_delta::Field, Option<V>)] {
        self.fields.get(&id).map_or(&[], |fields| fields)
    }
}
impl<V: Clone> Instances<V> {
    pub fn enter<E>(
        &mut self,
        previous: &Self,
        writes: &LocalWrites<V>,
        outer: &Context<V>,
        address: String,
        item: Option<V>,
        index: usize,
        init: impl FnOnce() -> Result<BTreeMap<u32, V>, E>,
    ) -> Result<Context<V>, E> {
        self.enter_in(previous, writes, outer, address, item, index, None, init)
    }
    pub fn enter_in<E>(
        &mut self,
        previous: &Self,
        writes: &LocalWrites<V>,
        outer: &Context<V>,
        address: String,
        value: Option<V>,
        index: impl Into<Option<usize>>,
        region: Option<u32>,
        init: impl FnOnce() -> Result<BTreeMap<u32, V>, E>,
    ) -> Result<Context<V>, E> {
        let mut locals = match previous.frames.get(&address) {
            Some(frame) => frame.locals.clone(),
            None => init()?,
        };
        if let Some(changes) = writes.get(&address) {
            locals.extend(changes.clone());
        }
        let has_locals = !locals.is_empty();
        let frame = Rc::new(Frame {
            region,
            outer: outer.clone(),
            address,
            value,
            index: index.into(),
            locals,
        });
        if has_locals {
            self.frames.insert(frame.address.clone(), frame.clone());
        }
        Ok(Context(Some(frame)))
    }
    pub fn bind(&mut self, key: String, site: u32, context: &Context<V>) {
        self.sites.insert(key, (site, context.clone()));
    }
    pub fn site(&self, key: &str) -> Option<&(u32, Context<V>)> {
        self.sites.get(key)
    }
    /// The live lexical context that owns `slot`, if any mounted arm instance holds it.
    pub fn context_for_slot(&self, slot: u32) -> Option<Context<V>> {
        self.frames
            .values()
            .find(|f| f.locals.contains_key(&slot))
            .map(|f| Context(Some(Rc::clone(f))))
    }
    /// Install a render of some occurrences: every frame and site at or under each of
    /// `replaced`'s prefixes and every field of `dropped` go, then `render`'s come in.
    pub fn patch(&mut self, replaced: &[String], dropped: &[crate::SlotId], render: Self) {
        // A key the render holds is taken from it below, where it replaces what stands:
        // only a key the render no longer has is removed.
        for prefix in replaced {
            drop_under(&mut self.frames, prefix, |k| render.frames.contains_key(k));
            drop_under(&mut self.sites, prefix, |k| render.sites.contains_key(k));
        }
        for id in dropped {
            self.fields.remove(id);
        }
        self.fields.extend(render.fields);
        self.frames.extend(render.frames);
        self.sites.extend(render.sites);
    }
}

/// Remove `prefix` and every key that continues it with a path separator, but for the
/// keys `stays` names.
fn drop_under<T>(map: &mut BTreeMap<String, T>, prefix: &str, stays: impl Fn(&str) -> bool) {
    let under: alloc::vec::Vec<String> = map
        .range::<str, _>((
            core::ops::Bound::Included(prefix),
            core::ops::Bound::Unbounded,
        ))
        .take_while(|(k, _)| k.starts_with(prefix))
        .filter(|(k, _)| k.len() == prefix.len() || k.as_bytes()[prefix.len()] == b'/')
        .filter(|(k, _)| !stays(k))
        .map(|(k, _)| k.clone())
        .collect();
    for k in under {
        map.remove(&k);
    }
}

impl<V: Clone> Instances<V> {
    /// A tab panel whose contents were made at `address`, its node's site. It is held as a
    /// frame without locals, so it lasts while a render keeps the panel and goes with it.
    pub fn make(&mut self, address: String) {
        let frame = Rc::new(Frame {
            region: None,
            outer: Context::default(),
            address: address.clone(),
            value: None,
            index: None,
            locals: BTreeMap::new(),
        });
        self.frames.insert(address, frame);
    }
    /// Whether the contents of the tab panel at `address` were made.
    pub fn made(&self, address: &str) -> bool {
        self.frames.contains_key(address)
    }
}
