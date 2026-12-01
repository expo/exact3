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
    /// Install a render of some occurrences: every frame and site at or under each of
    /// `replaced`'s prefixes and every field of `dropped` go, then `render`'s come in.
    pub fn patch(&mut self, replaced: &[String], dropped: &[crate::SlotId], render: Self) {
        for prefix in replaced {
            drop_under(&mut self.frames, prefix);
            drop_under(&mut self.sites, prefix);
        }
        for id in dropped {
            self.fields.remove(id);
        }
        self.fields.extend(render.fields);
        self.frames.extend(render.frames);
        self.sites.extend(render.sites);
    }
}

/// Remove `prefix` and every key that continues it with a path separator.
fn drop_under<T>(map: &mut BTreeMap<String, T>, prefix: &str) {
    let under: alloc::vec::Vec<String> = map
        .range::<str, _>((
            core::ops::Bound::Included(prefix),
            core::ops::Bound::Unbounded,
        ))
        .take_while(|(k, _)| k.starts_with(prefix))
        .filter(|(k, _)| k.len() == prefix.len() || k.as_bytes()[prefix.len()] == b'/')
        .map(|(k, _)| k.clone())
        .collect();
    for k in under {
        map.remove(&k);
    }
}
