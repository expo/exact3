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
    item: Option<V>,
    index: usize,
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
    pub fn item(&self, depth: u16) -> Option<(&V, usize)> {
        let mut frame = self.0.as_deref()?;
        for _ in 0..depth {
            frame = frame.outer.0.as_deref()?;
        }
        Some((frame.item.as_ref()?, frame.index))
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
        item: Option<V>,
        index: usize,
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
            item,
            index,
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
}
