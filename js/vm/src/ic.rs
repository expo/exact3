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
    shapes_generation: u64,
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
    shapes_generation: u64,
}
impl Feedback {
    pub(crate) fn for_shapes(shapes_generation: u64) -> Self {
        Self {
            shapes_generation,
            ..Self::default()
        }
    }

    pub(super) fn clear_prototype_slots(&mut self) {
        for site in self.functions.values_mut().flatten() {
            site.entries.retain(|slot| slot.prototype.is_none());
        }
        self.mega.retain(|_, slot| slot.prototype.is_none());
    }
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
            self.feedback.clear_prototype_slots();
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
        if let Some(s) = cached.filter(|s| s.shapes_generation == self.feedback.shapes_generation) {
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
                    shapes_generation: self.feedback.shapes_generation,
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

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};

    #[test]
    fn seeded_shape_generation_guards_own_slots_after_restore() {
        let mut read = Function::new("read", 2);
        read.sites = 1;
        read.emit(Op::GetProp, &[1, 0, 0, 0]);
        read.emit(Op::Return, &[1]);
        let mut p = BytecodeArtifact::new(vec![read]);
        p.globals = 1;
        p.constants.push(Constant::String(b"x".to_vec()));
        let mut live = Realm::new(Default::default(), Default::default());
        live.load(Realm::verify_bytecode(&p.encode()).unwrap())
            .unwrap();
        let mut other = Realm::fork(&live.snapshot().unwrap()).unwrap();
        let first = live.empty_object().unwrap();
        live.named(first, b"y", V::int(17)).unwrap();
        live.named(first, b"x", V::int(19)).unwrap();
        let second = other.empty_object().unwrap();
        other.named(second, b"x", V::int(23)).unwrap();
        other.named(second, b"y", V::int(29)).unwrap();
        assert_eq!(
            live.object_shape(first).unwrap(),
            other.object_shape(second).unwrap()
        );
        other.state.globals[0] = second;
        let image = Realm::encode_snapshot(&other.snapshot().unwrap());

        live.frame(0, V::UNDEFINED, &[first], 0).unwrap();
        assert_eq!(
            live.named_slot(first, 0, 0, true).unwrap(),
            Some((first, 4))
        );
        let stale = live.feedback.functions[&0][0].entries[0];
        assert!(stale.prototype.is_none());
        for mega in [false, true] {
            let mut restored = live
                .restore_in_session(&image, Default::default(), None)
                .unwrap();
            assert!(restored.feedback.functions.is_empty() && restored.feedback.mega.is_empty());
            if mega {
                restored
                    .feedback
                    .mega
                    .insert((stale.shape, stale.key), stale);
            }
            restored.feedback.functions.insert(
                0,
                vec![Site {
                    entries: if mega { vec![] } else { vec![stale] },
                    mega,
                }],
            );
            let obj = restored.state.globals[0];
            restored.frame(0, V::UNDEFINED, &[obj], 0).unwrap();
            assert_eq!(
                restored.named_slot(obj, 0, 0, true).unwrap(),
                Some((obj, 2))
            );
            assert_eq!(restored.ic_stats().misses, 1);
        }
    }
}
