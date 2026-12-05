//! A child-list observer belongs to one allocation in one arena.

use super::NodeArena;
use crate::id::IdMap;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// The revision last observed for a parent's ordered child list.
#[derive(Debug)]
pub struct ChildListRevision {
    owner: Rc<WatchTable>,
    slot: u32,
    clock: Rc<Cell<u64>>,
    seen: u64,
}

impl ChildListRevision {
    /// Opaque owner token for `SceneDom` child-list watches.
    pub(crate) fn owner_token(&self) -> usize {
        Rc::as_ptr(&self.owner) as usize
    }

    /// Opaque owner token for `arena`'s current watch table.
    pub(crate) fn arena_owner_token(arena: &NodeArena) -> usize {
        arena.child_lists.0.borrow().as_ptr() as usize
    }

    /// Whether this revision came from the arena's current allocation namespace.
    pub fn belongs_to(&self, arena: &NodeArena) -> bool {
        std::ptr::eq(
            arena.child_lists.0.borrow().as_ptr(),
            Rc::as_ptr(&self.owner),
        )
    }

    /// Read the revision and report whether the ordered list changed since the last read.
    pub fn changed(&mut self) -> bool {
        let previous = std::mem::replace(&mut self.seen, self.clock.get());
        previous != self.seen
    }
}

impl Drop for ChildListRevision {
    fn drop(&mut self) {
        // The row and this observation hold the only two references.
        if Rc::strong_count(&self.clock) == 2 {
            self.owner.remove(self.slot, Some(&self.clock));
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ChildLists(RefCell<Weak<WatchTable>>);

#[derive(Debug, Default)]
struct WatchTable(RefCell<Option<Box<Watches>>>);

impl WatchTable {
    fn remove(&self, slot: u32, clock: Option<&Rc<Cell<u64>>>) {
        let mut table = self.0.borrow_mut();
        if let Some(watches) = table.as_mut() {
            if watches
                .rows
                .get(&slot)
                .is_some_and(|row| clock.is_none_or(|clock| Rc::ptr_eq(&row.clock, clock)))
            {
                watches.rows.remove(&slot);
                if watches.rows.is_empty() {
                    *table = None;
                }
            }
        }
    }
}

#[derive(Debug, Default)]
struct Watches {
    rows: IdMap<u32, Watch>,
    changed: Vec<u32>,
}

#[derive(Debug, Default)]
struct Watch {
    clock: Rc<Cell<u64>>,
    before: Option<Vec<u32>>,
}

impl ChildLists {
    pub(super) fn watch(&self, slot: u32) -> ChildListRevision {
        let owner = {
            let mut weak = self.0.borrow_mut();
            weak.upgrade().unwrap_or_else(|| {
                let owner = Rc::new(WatchTable::default());
                *weak = Rc::downgrade(&owner);
                owner
            })
        };
        let clock = owner
            .0
            .borrow_mut()
            .get_or_insert_with(Default::default)
            .rows
            .entry(slot)
            .or_default()
            .clock
            .clone();
        ChildListRevision {
            slot,
            owner,
            seen: clock.get(),
            clock,
        }
    }

    pub(super) fn keep_before(&mut self, slot: u32, before: impl FnOnce() -> Vec<u32>) {
        let Some(owner) = self.0.get_mut().upgrade() else {
            return;
        };
        let mut table = owner.0.borrow_mut();
        if let Some(watches) = table.as_mut() {
            if let Some(row) = watches.rows.get_mut(&slot) {
                if row.before.is_none() {
                    row.before = Some(before());
                    watches.changed.push(slot);
                }
            }
        }
    }

    pub(super) fn commit(&mut self, children: &[Vec<u32>]) {
        let Some(owner) = self.0.get_mut().upgrade() else {
            return;
        };
        let mut table = owner.0.borrow_mut();
        if let Some(watches) = table.as_mut() {
            for slot in watches.changed.drain(..) {
                let Some(row) = watches.rows.get_mut(&slot) else {
                    continue;
                };
                if row
                    .before
                    .take()
                    .is_some_and(|old| old != children[slot as usize])
                {
                    row.clock.set(row.clock.get().wrapping_add(1));
                }
            }
        }
    }

    pub(super) fn forget(&mut self, slot: u32) {
        if let Some(owner) = self.0.get_mut().upgrade() {
            owner.remove(slot, None);
        }
    }
}

#[cfg(test)]
#[test]
fn watched_child_revisions_agree_with_ordered_lists_after_generated_edits() {
    use crate::{Kernel, MonospaceMeasurer, NodeType, Op};
    let mut kernel = Kernel::with_monospace();
    let create = |id| Op::CreateView {
        id,
        node_type: NodeType::View,
    };
    kernel
        .apply(
            0,
            0,
            &[
                create(1),
                create(2),
                create(3),
                Op::SetChildren {
                    id: 1,
                    children: vec![2, 3],
                },
                Op::AttachRoot { id: 1 },
            ],
        )
        .unwrap();
    let watches =
        |k: &Kernel| [2, 3].map(|id| k.arena().watch_child_list(k.node(id).unwrap().key.index));
    let mut watches_for_kernel = watches(&kernel);
    let children = |k: &Kernel| [2, 3].map(|id| k.node(id).unwrap().children());
    let mut random = 91u64;
    for step in 1..=180 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let a = 4 + ((random >> 32) as u32 % 5) * 2;
        let b = a + 1;
        for id in [a, b] {
            if kernel.node(id).is_none() {
                kernel.apply(0, step, &[create(id)]).unwrap();
            }
        }
        let prior = children(&kernel);
        let parent = 2 + (random >> 41) as u32 % 2;
        let replace = |children| Op::SetChildren {
            id: parent,
            children,
        };
        let result = match step % 9 {
            0 => kernel.apply(0, step, &[replace(vec![a, b])]),
            1 => kernel.apply(0, step, &[replace(vec![b, a])]),
            2 => kernel.apply(0, step, &[replace(vec![])]),
            3 => kernel.apply(0, step, &[Op::DestroyView { id: a }]),
            4 => {
                let current = kernel.node(parent).unwrap().children();
                kernel.apply(0, step, &[replace(current)])
            }
            5 => {
                assert!(kernel
                    .apply(0, step, &[replace(vec![b]), Op::DestroyView { id: 1000 }])
                    .is_err());
                assert_eq!(children(&kernel), prior);
                kernel.apply(0, step, &[])
            }
            6 => {
                let old_parent = 5 - parent;
                kernel
                    .apply(
                        0,
                        step,
                        &[Op::SetChildren {
                            id: old_parent,
                            children: vec![a, b],
                        }],
                    )
                    .unwrap();
                let before = children(&kernel);
                for ((watch, previous), current) in watches_for_kernel
                    .iter_mut()
                    .zip(prior.clone())
                    .zip(&before)
                {
                    assert_eq!(watch.changed(), previous != *current);
                }
                kernel
                    .begin_document_commit(0, step, &[replace(vec![a])], None)
                    .unwrap();
                assert_eq!(kernel.node(old_parent).unwrap().children(), vec![b]);
                assert!(kernel
                    .continue_document_commit(&[Op::DestroyView { id: 1000 }])
                    .is_err());
                assert!(kernel.finish_document_commit().is_err());
                for watch in &mut watches_for_kernel {
                    assert!(!watch.changed());
                }
                let copy = kernel.rehydrate(Box::new(MonospaceMeasurer::default()));
                assert!(watches_for_kernel
                    .iter()
                    .all(|watch| !watch.belongs_to(copy.arena())));
                kernel = copy;
                watches_for_kernel = watches(&kernel);
                continue;
            }
            7 => kernel.apply(
                0,
                step,
                &[
                    replace(vec![]),
                    replace(kernel.node(parent).unwrap().children()),
                ],
            ),
            _ => {
                kernel = kernel.rehydrate(Box::new(MonospaceMeasurer::default()));
                assert!(watches_for_kernel
                    .iter()
                    .all(|watch| !watch.belongs_to(kernel.arena())));
                watches_for_kernel = watches(&kernel);
                kernel.apply(0, step, &[replace(vec![a, b])])
            }
        };
        result.unwrap();
        for ((watch, before), after) in watches_for_kernel
            .iter_mut()
            .zip(prior)
            .zip(children(&kernel))
        {
            assert_eq!(watch.changed(), before != after, "step {step}");
            assert!(!watch.changed());
        }
    }
    let old_key = kernel.node(3).unwrap().key;
    kernel.apply(0, 181, &[Op::DestroyView { id: 3 }]).unwrap();
    kernel
        .apply(
            0,
            182,
            &[
                create(3),
                create(101),
                Op::SetChildren {
                    id: 3,
                    children: vec![101],
                },
            ],
        )
        .unwrap();
    assert!(kernel.node_by_key(old_key).is_none());
    assert!(
        !watches_for_kernel[1].changed(),
        "freed watch observes no reused slot"
    );
    assert!(!kernel
        .arena()
        .watch_child_list(kernel.node(3).unwrap().key.index)
        .changed());
}

#[cfg(test)]
#[test]
fn child_list_revision_only_observes_finished_document_changes() {
    use crate::{Kernel, NodeType, Op};
    let mut kernel = Kernel::with_monospace();
    kernel
        .apply(
            0,
            1,
            &[
                Op::CreateView {
                    id: 1,
                    node_type: NodeType::View,
                },
                Op::CreateView {
                    id: 2,
                    node_type: NodeType::View,
                },
                Op::SetChildren {
                    id: 1,
                    children: vec![2],
                },
            ],
        )
        .unwrap();
    let mut watch = kernel.node(1).unwrap().watch_child_list();
    let remove = Op::SetChildren {
        id: 1,
        children: vec![],
    };
    let restore = Op::SetChildren {
        id: 1,
        children: vec![2],
    };
    kernel
        .apply(0, 2, &[remove.clone(), restore.clone()])
        .unwrap();
    assert!(
        !watch.changed(),
        "an accepted batch keeps the same ordered children"
    );
    kernel
        .begin_document_commit(0, 3, &[remove.clone()], None)
        .unwrap();
    assert!(
        !watch.changed(),
        "an unfinished phase leaves the revision held"
    );
    kernel.continue_document_commit(&[restore]).unwrap();
    kernel.finish_document_commit().unwrap();
    assert!(!watch.changed(), "the final child list still matches");
    let before = kernel.node(1).unwrap().children();
    kernel.apply(0, 4, &[remove.clone()]).unwrap();
    kernel
        .apply(
            0,
            5,
            &[Op::SetChildren {
                id: 1,
                children: before.clone(),
            }],
        )
        .unwrap();
    assert_eq!(kernel.node(1).unwrap().children(), before);
    assert!(watch.changed(), "two commits advanced the observed clock");
    kernel.begin_document_commit(0, 6, &[remove], None).unwrap();
    assert!(kernel
        .continue_document_commit(&[Op::DestroyView { id: 1000 }])
        .is_err());
    assert!(kernel.finish_document_commit().is_err());
    assert!(
        !watch.changed(),
        "an aborted document never published its list"
    );
}

#[cfg(test)]
#[test]
fn dropping_the_last_live_child_list_observer_releases_storage() {
    use crate::{Kernel, NodeType, Op, PropId};

    let mut kernel = Kernel::with_monospace();
    kernel
        .apply(
            0,
            1,
            &[
                Op::CreateView {
                    id: 1,
                    node_type: NodeType::View,
                },
                Op::CreateView {
                    id: 2,
                    node_type: NodeType::View,
                },
                Op::SetProp {
                    id: 1,
                    prop: PropId::NavigationBack,
                    value: "back".into(),
                },
                Op::SetProp {
                    id: 2,
                    prop: PropId::NavigationKey,
                    value: "7".into(),
                },
                Op::SetChildren {
                    id: 1,
                    children: vec![2],
                },
                Op::AttachRoot { id: 1 },
            ],
        )
        .unwrap();
    let outlet = kernel.node(1).unwrap().watch_child_list();
    let second = kernel.node(1).unwrap().watch_child_list();
    let visit = kernel.node(2).unwrap().watch_child_list();
    kernel
        .apply(
            0,
            2,
            &[
                Op::ClearProp {
                    id: 1,
                    prop: PropId::NavigationBack,
                },
                Op::ClearProp {
                    id: 2,
                    prop: PropId::NavigationKey,
                },
            ],
        )
        .unwrap();
    let rows = || {
        let owner = kernel.arena().child_lists.0.borrow().upgrade()?;
        let count = owner.0.borrow().as_ref().map(|watches| watches.rows.len());
        count
    };
    assert_eq!(rows(), Some(2));
    drop(outlet);
    assert_eq!(rows(), Some(2));
    drop(visit);
    let remaining = rows();
    drop(second);
    assert!(kernel.node(1).is_some() && kernel.node(2).is_some());
    assert_eq!((remaining, rows()), (Some(1), None));
}
