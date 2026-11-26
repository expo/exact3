use super::*;
use shape::{ShapeId, DICTIONARY};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IcStats {
    pub monomorphic_hits: u64,
    pub polymorphic_hits: u64,
    pub megamorphic_hits: u64,
    pub misses: u64,
    pub shape_comparisons: u64,
    pub dictionary_lookups: u64,
    pub shape_tree_walks: u64,
}
#[derive(Clone, Copy)]
struct Slot {
    shape: ShapeId,
    key: u32,
    offset: usize,
    prototype: Option<(V, V, u64)>,
    hops: u32,
}
#[derive(Default)]
struct Site {
    entries: Vec<Slot>,
    mega: bool,
}
#[derive(Default)]
pub(crate) struct Feedback {
    functions: BTreeMap<u32, Vec<Site>>,
    mega: BTreeMap<(ShapeId, u32), Slot>,
    pub stats: IcStats,
    pub epoch: u32,
}
impl verify::Program {
    // Reserve both inline storage and eight shared miss-cache entries per site.
    // The logical charge is independent of warm-up and survives a cold restore.
    pub(crate) fn feedback_charge(&self) -> usize {
        self.feedback_sites.saturating_mul(1024)
    }
}
impl Realm {
    pub fn ic_stats(&self) -> IcStats {
        self.feedback.stats
    }
    pub(crate) fn invalidate_prototypes(&mut self) {
        if self.feedback.epoch == u32::MAX {
            self.feedback.functions.clear();
            self.feedback.mega.clear();
        }
        self.feedback.epoch = self.feedback.epoch.wrapping_add(1);
    }
    // The immediate prototype distinguishes objects with identical own layouts.
    // The epoch guards every inherited edge, including changes on distant ancestors.
    pub(crate) fn named_slot(
        &mut self,
        obj: V,
        key: u32,
        site: u32,
        inherit: bool,
    ) -> Run<Option<(V, usize)>> {
        let own = self.own_object(obj)?;
        let shape = self.object_shape(own)?;
        let proto = self.proto_of(obj)?;
        let validity = self.prototype_epoch(proto);
        let func = self.frames.last().ok_or_else(heap::type_error)?.func;
        let program = self.program()?;
        let body = &program.functions[func as usize];
        let slots = self
            .feedback
            .functions
            .entry(func)
            .or_insert_with(|| (0..body.sites).map(|_| Site::default()).collect());
        let cache = &slots[site as usize];
        let cached = if cache.mega {
            self.feedback.mega.get(&(shape, key))
        } else {
            cache.entries.iter().find(|s| {
                self.feedback.stats.shape_comparisons += 1;
                s.shape == shape && s.key == key
            })
        };
        if let Some(s) = cached {
            let owner = match s.prototype {
                None => Some(own),
                Some((p, owner, epoch)) if inherit && proto == p && Some(epoch) == validity => {
                    Some(owner)
                }
                _ => None,
            };
            if let Some(owner) = owner {
                if cache.mega {
                    self.feedback.stats.megamorphic_hits += 1
                } else if cache.entries.len() == 1 {
                    self.feedback.stats.monomorphic_hits += 1
                } else {
                    self.feedback.stats.polymorphic_hits += 1
                }
                let (offset, hops) = (s.offset, s.hops);
                self.spend(u64::from(hops))?;
                return Ok(Some((owner, offset)));
            }
        }
        self.feedback.stats.misses += 1;
        let exact_js_vm_api::bytecode::Constant::String(name) = &program.constants[key as usize]
        else {
            return Err(heap::type_error());
        };
        let mut current = obj;
        let mut eligible = shape != DICTIONARY;
        let mut hops = 0u32;
        loop {
            let owner = self.own_object(current)?;
            eligible &= self.object_shape(owner)? != DICTIONARY;
            let Some((offset, _)) = self.property(owner, seam::Key::Name(name))? else {
                if !inherit {
                    return Ok(None);
                }
                self.spend(1)?;
                hops = hops.checked_add(1).ok_or_else(oom)?;
                current = self.proto_of(current)?;
                if current == V::NULL {
                    return Ok(None);
                }
                continue;
            };
            if eligible && (owner == own || validity.is_some()) {
                let slot = Slot {
                    shape,
                    key,
                    offset,
                    prototype: validity
                        .filter(|_| owner != own)
                        .map(|epoch| (proto, owner, epoch)),
                    hops,
                };
                let cache = self
                    .feedback
                    .functions
                    .get_mut(&func)
                    .and_then(|v| v.get_mut(site as usize))
                    .ok_or_else(heap::type_error)?;
                let limit = program.feedback_sites.saturating_mul(8);
                if !cache.mega {
                    if let Some(s) = cache.entries.iter_mut().find(|s| {
                        self.feedback.stats.shape_comparisons += 1;
                        s.shape == shape && s.key == key
                    }) {
                        *s = slot
                    } else if cache.entries.len() < 4 {
                        cache.entries.push(slot)
                    } else {
                        cache.mega = true;
                        if self.feedback.mega.len().saturating_add(cache.entries.len()) > limit {
                            self.feedback.mega.clear();
                        }
                        for s in cache.entries.drain(..) {
                            self.feedback.mega.insert((s.shape, s.key), s);
                        }
                    }
                }
                if cache.mega {
                    if self.feedback.mega.len() >= limit
                        && !self.feedback.mega.contains_key(&(shape, key))
                    {
                        self.feedback.mega.pop_first();
                    }
                    self.feedback.mega.insert((shape, key), slot);
                }
            }
            return Ok(Some((owner, offset)));
        }
    }
}
