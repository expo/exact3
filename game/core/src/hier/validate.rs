use super::{ancestors, links, walk_after, HierFault, LinkRule, Links};
use crate::data::{DecodeError, Reader};
use crate::world::World;
use crate::Data;
use exact_game_store::Entity;

/// A walk of the relation, calling its argument with each entity it reaches.
type Walk<'a> = dyn Fn(&mut dyn FnMut(Entity)) + 'a;

/// The relation's rows as a save holds them, dense and in entity order: the runs
/// of present rows, then each row ([`exact_game_store::Column::encode`]). The
/// store has read the same bytes and refused any run out of order or of an entity
/// that is not alive. Each run and row read, and each entry allocated, is the
/// check's work.
#[rustfmt::skip]
#[inline(never)]
pub(crate) fn relation(w: &World, r: &mut Reader) -> Result<Vec<(u32, Links)>, DecodeError> {
    let (n, mut runs, mut total) = (r.count()?, Vec::new(), 0usize);
    for _ in 0..n { let (s, l) = (r.u32()?, r.u32()?); total += l as usize; runs.push((s, l)); }
    let mut rows = Vec::with_capacity(total);
    for &(s, l) in &runs { for index in s..s + l { rows.push((index, Links::decode(r)?)); } }
    w.hier.count(|c| c.checked += (runs.capacity() + runs.len() + rows.capacity() + rows.len()) as u64);
    Ok(rows)
}

/// Checks every relation row a load read, before anything walks them: every
/// entity a row names is alive; next and prev name each other, under one parent;
/// a parent's first and last children are the ends of its list; each child is in
/// exactly one list, its parent's; and no entity is under itself. A refusal names
/// the entity and the rule.
///
/// The work is the relation's rows, wherever their indexes are. It starts from the
/// rows as [`relation`] decoded them, and counts every row it reads and every page
/// slot it touches: a row's links (one slot), and whether an entity is alive, or
/// which one an index holds (two: the allocator's presence and generations). Each
/// row is read with the rows it names, once in its parent's list, and once from a
/// root. Only when a walk falls short are the rows marked, by their place in the
/// list, to name one that was missed.
#[inline(never)]
pub(crate) fn check(w: &World, saved: &[(u32, Links)]) -> Result<(), (Entity, LinkRule)> {
    use LinkRule::*;
    if w.hier.fault(HierFault::AcceptAnyLinks) {
        return Ok(());
    }
    let read = |n: u64| w.hier.count(|c| c.checked += n);
    let near = |x: Entity| {
        read(1);
        links(w, x)
    };
    let live = |x: Entity| {
        read(2);
        w.store.alive(x)
    };
    let rows: Vec<(Entity, Links)> = match w.hier.fault(HierFault::CollectedByQuery) {
        true => {
            read(w.store.pages::<Links>().len() as u64);
            w.store
                .query::<&Links>()
                .iter()
                .map(|(e, l)| (e, *l))
                .collect()
        }
        false => saved
            .iter()
            .map(|&(index, l)| {
                read(2);
                let e = w.store.at(index);
                (
                    e.expect("a load's store holds rows of live entities alone"),
                    l,
                )
            })
            .collect(),
    };
    read((rows.capacity() + rows.len()) as u64);
    let mut children = 0;
    for &(e, l) in &rows {
        read(1);
        for x in [l.parent, l.prev, l.next, l.first, l.last]
            .into_iter()
            .flatten()
        {
            if !live(x) {
                return Err((e, Dead(x)));
            }
        }
        let sibling = |x: Option<Entity>, back: fn(Links) -> Option<Entity>| {
            x.map(near)
                .is_some_and(|n| back(n) != Some(e) || n.parent != l.parent)
        };
        match l.parent {
            None if l.prev.is_some() || l.next.is_some() => return Err((e, NotInItsParentsList)),
            Some(p) if near(p).first.is_none() => return Err((e, NotInItsParentsList)),
            Some(_) => children += 1,
            None => {}
        }
        if sibling(l.next, |n| n.prev) || sibling(l.prev, |p| p.next) {
            return Err((e, NotReciprocal));
        }
        if l.first.is_some() != l.last.is_some() {
            return Err((e, NotAnEnd));
        }
        for (end, first) in [(l.first, true), (l.last, false)] {
            let Some(c) = end else {
                continue;
            };
            let n = near(c);
            if n.parent != Some(e) {
                return Err((c, NotInItsParentsList));
            }
            if (if first { n.prev } else { n.next }).is_some() {
                return Err((e, NotAnEnd));
            }
        }
    }
    if w.hier.fault(HierFault::ReachedByIndex) {
        let size = rows.last().map_or(0, |(e, _)| e.index as usize + 1);
        read(2 * vec![false; size].len() as u64);
    }
    // Each list from its first child, and each tree from its root down, calling
    // `reach` with each entity they reach.
    let lists = |reach: &mut dyn FnMut(Entity)| {
        let mut listed = 0;
        for &(p, l) in &rows {
            let (mut at, mut end) = (l.first, None);
            while let Some(c) = at.filter(|_| listed <= children) {
                listed += 1;
                reach(c);
                (end, at) = (Some(c), near(c).next);
            }
            if end != l.last || listed > children {
                return Err((p, NotAnEnd));
            }
        }
        Ok(listed)
    };
    let trees = |reach: &mut dyn FnMut(Entity)| {
        let mut seen = 0;
        for &(r, _) in rows.iter().filter(|(_, l)| l.parent.is_none()) {
            let mut at = walk_after(near, r, r);
            while let Some(x) = at.filter(|_| seen < children) {
                seen += 1;
                reach(x);
                at = walk_after(near, x, r);
            }
        }
        seen
    };
    // The first child a walk did not reach, found by marking the rows it reaches.
    let missed = |walk: &Walk| {
        let mut reached = vec![false; rows.len()];
        read(2 * rows.len() as u64);
        walk(&mut |x| {
            if let Ok(i) = rows.binary_search_by_key(&x.index, |(e, _)| e.index) {
                reached[i] = true;
            }
        });
        let unreached = rows
            .iter()
            .zip(reached)
            .find(|((_, l), r)| l.parent.is_some() && !r);
        unreached.map_or(rows[0].0, |((e, _), _)| *e)
    };
    if lists(&mut |_| {})? < children {
        let walk = |reach: &mut dyn FnMut(Entity)| {
            let _ = lists(reach);
        };
        return Err((missed(&walk), NotInItsParentsList));
    }
    if w.hier.fault(HierFault::ValidateByAncestors) {
        for &(e, _) in rows.iter().filter(|(_, l)| l.parent.is_some()) {
            let up = ancestors(w, e).take(rows.len() + 1).inspect(|_| read(1));
            if up.count() > rows.len() {
                return Err((e, Cycle));
            }
        }
        return Ok(());
    }
    if trees(&mut |_| {}) < children {
        let walk = |reach: &mut dyn FnMut(Entity)| {
            trees(reach);
        };
        return Err((missed(&walk), Cycle));
    }
    Ok(())
}
