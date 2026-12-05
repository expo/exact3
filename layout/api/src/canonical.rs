//! A postorder serialization. References are indices into content tables in first-use order.
use crate::prelude::*;
use crate::space::StableHasher;
use crate::*;
use alloc::{collections::BTreeMap, rc::Rc};
use core::hash::{Hash, Hasher};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalTree {
    pub root: FragmentId,
    pub fragments: Vec<Fragment>,
    pub spaces: Vec<ConstraintSpace>,
    pub exclusions: Vec<ExclusionSpace>,
    pub lines: Vec<Rc<Vec<LineRecord>>>,
    pub breaks: Vec<Vec<u8>>,
}
struct Table<T> {
    by_hash: BTreeMap<u64, Vec<u32>>,
    values: Vec<T>,
}
impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            by_hash: BTreeMap::new(),
            values: vec![],
        }
    }
}
impl<T: Eq + Hash> Table<T> {
    fn id(&mut self, v: T) -> u32 {
        let mut hasher = StableHasher::default();
        v.hash(&mut hasher);
        let hash = hasher.finish();
        if let Some(bucket) = self.by_hash.get(&hash) {
            for &id in bucket {
                if self.values[id as usize] == v {
                    return id;
                }
            }
        }
        let id = self
            .values
            .len()
            .try_into()
            .expect("canonical table exhausted");
        self.by_hash.entry(hash).or_default().push(id);
        self.values.push(v);
        id
    }
}
pub fn canonicalize_fragment_tree(arena: &FragmentArena, root: FragmentId) -> CanonicalTree {
    let mut fragments = Table::default();
    let mut spaces = Table::default();
    let mut exclusions = Table::default();
    let mut lines = Table::default();
    let mut breaks = Table::default();
    let mut mapped = BTreeMap::new();
    let mut stack = vec![(root, 0)];
    while let Some((id, next)) = stack.last_mut() {
        let f = arena.get(*id);
        if let Some(child) = f.children.get(*next) {
            *next += 1;
            if !mapped.contains_key(&child.fragment) {
                stack.push((child.fragment, 0))
            }
            continue;
        }
        let mut value = (*f).clone();
        value.children = f
            .children
            .iter()
            .map(|c| PlacedChild {
                fragment: mapped[&c.fragment],
                offset: c.offset,
            })
            .collect();
        let mut space = arena.space(f.key.0);
        let mut exclusion = |e| ExclusionSpaceId(exclusions.id(arena.exclusions(e)));
        let mut token = |t| BreakTokenId(breaks.id(arena.break_token(t)));
        space.exclusions = space.exclusions.map(&mut exclusion);
        space.incoming_break = space.incoming_break.map(&mut token);
        value.key.0 = SpaceId(spaces.id(space));
        value.exclusions_out = value.exclusions_out.map(exclusion);
        value.break_token = value.break_token.map(token);
        value.lines = value.lines.map(|l| LinesId(lines.id(arena.lines(l))));
        mapped.insert(*id, FragmentId(fragments.id(value)));
        stack.pop();
    }
    CanonicalTree {
        root: mapped[&root],
        fragments: fragments.values,
        spaces: spaces.values,
        exclusions: exclusions.values,
        lines: lines.values,
        breaks: breaks.values,
    }
}
