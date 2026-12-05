use crate::fragment::Storage;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{FragmentArena, FragmentId, LayoutPoint};
use alloc::rc::{Rc, Weak};
use core::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
};

pub const CHUNK_SIZE: usize = 32;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlacedChild {
    pub offset: LayoutPoint,
    pub fragment: FragmentId,
}
/// A shared group retains its edges once per arena. A list installed in a
/// second arena receives its own group for that arena's fragment ids.
pub(crate) struct Chunk {
    values: Vec<PlacedChild>,
    arena: RefCell<Weak<RefCell<Storage>>>,
    owners: Cell<usize>,
}

impl Clone for Chunk {
    fn clone(&self) -> Self {
        Self::new(self.values.clone())
    }
}
impl core::fmt::Debug for Chunk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.values.fmt(f)
    }
}
impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}
impl Eq for Chunk {}
impl Hash for Chunk {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.values.hash(state)
    }
}
impl core::ops::Deref for Chunk {
    type Target = [PlacedChild];
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl Chunk {
    fn new(values: Vec<PlacedChild>) -> Self {
        Self {
            values,
            arena: Default::default(),
            owners: Cell::new(0),
        }
    }
    fn foreign(&self, arena: &Rc<RefCell<Storage>>) -> bool {
        self.owners.get() != 0 && self.arena.borrow().as_ptr() != Rc::as_ptr(arena)
    }
    pub(crate) fn retain(&self, arena: &Rc<RefCell<Storage>>) -> bool {
        let first = self.owners.get() == 0;
        if first {
            *self.arena.borrow_mut() = Rc::downgrade(arena);
        }
        self.owners.set(self.owners.get() + 1);
        first
    }
    pub(crate) fn release(&self) -> bool {
        let n = self.owners.get() - 1;
        self.owners.set(n);
        n == 0
    }
}

/// A box's children, in chunks of 32 that lists share.
///
/// A list is written as a frame places its children, one `extend` or `replace` a child
/// (LLP 1186 §3.3). A list that is written holds its chunks' references itself: a child
/// placed takes one, and a chunk first written over takes its 32. The fragment it is
/// given to takes them over as they are, so no step takes a list's references whole.
/// One dropped before it has a fragment goes to its arena, which releases a chunk a step.
#[derive(Debug, Default)]
pub struct ChildList {
    chunks: Chunks,
    len: u32,
    /// The list owns its chunks in its own right, as a fragment that holds it would.
    held: bool,
}
/// A list is its children: whether it owns its chunks is no part of its value.
impl PartialEq for ChildList {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.chunks == other.chunks
    }
}
impl Eq for ChildList {}
impl Hash for ChildList {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.chunks.hash(state);
        self.len.hash(state)
    }
}
/// A copy holds nothing.
impl Clone for ChildList {
    fn clone(&self) -> Self {
        Self::of(self.chunks.clone(), self.len())
    }
}
impl Drop for ChildList {
    #[inline]
    fn drop(&mut self) {
        if self.held {
            self.abandon()
        }
    }
}
/// A list's chunks. Only a list of more than one chunk holds a directory of them: a
/// leaf's fragment and a short row's allocate none. A list is built in the least of
/// these forms that holds it, so equal lists are equal here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Chunks {
    #[default]
    Empty,
    One(Rc<Chunk>),
    Many(Rc<Vec<Rc<Chunk>>>),
}
impl Chunks {
    fn all(&self) -> &[Rc<Chunk>] {
        match self {
            Self::Empty => &[],
            Self::One(chunk) => core::slice::from_ref(chunk),
            Self::Many(chunks) => chunks,
        }
    }
}
impl FromIterator<PlacedChild> for ChildList {
    fn from_iter<T: IntoIterator<Item = PlacedChild>>(items: T) -> Self {
        let mut iter = items.into_iter().peekable();
        let mut chunk = || -> Option<Rc<Chunk>> {
            iter.peek()
                .is_some()
                .then(|| Rc::new(Chunk::new(iter.by_ref().take(CHUNK_SIZE).collect())))
        };
        let Some(first) = chunk() else {
            return Self::default();
        };
        let mut len = first.len();
        let Some(second) = chunk() else {
            return Self::of(Chunks::One(first), len);
        };
        len += second.len();
        let mut directory = vec![first, second];
        while let Some(next) = chunk() {
            len += next.len();
            directory.push(next);
        }
        Self::of(Chunks::Many(Rc::new(directory)), len)
    }
}
impl From<Vec<PlacedChild>> for ChildList {
    fn from(value: Vec<PlacedChild>) -> Self {
        value.into_iter().collect()
    }
}
impl ChildList {
    fn of(chunks: Chunks, len: usize) -> Self {
        Self {
            chunks,
            len: len as u32,
            held: false,
        }
    }
    pub fn len(&self) -> usize {
        self.len as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, idx: usize) -> Option<&PlacedChild> {
        self.chunks
            .all()
            .get(idx / CHUNK_SIZE)?
            .get(idx % CHUNK_SIZE)
    }
    pub fn iter(&self) -> impl Iterator<Item = &PlacedChild> {
        self.chunks.all().iter().flat_map(|c| c.iter())
    }
    pub fn chunk_ptr_eq(&self, other: &Self, chunk: usize) -> bool {
        self.chunks
            .all()
            .get(chunk)
            .zip(other.chunks.all().get(chunk))
            .is_some_and(|(a, b)| Rc::ptr_eq(a, b))
    }
    /// Writes `item` over the child at `idx`, in this list alone: a chunk another list
    /// holds too is copied by the first write to it, and one whose child is `item`
    /// already is left shared.
    pub fn replace(&mut self, arena: &FragmentArena, idx: usize, item: PlacedChild) {
        if self.get(idx) == Some(&item) {
            return;
        }
        self.hold(arena);
        if let Chunks::Many(chunks) = &mut self.chunks {
            Rc::make_mut(chunks);
        }
        let chunk = self.chunk_mut(idx / CHUNK_SIZE).expect("a child's chunk");
        if Rc::strong_count(chunk) != 1 {
            let copy = Rc::new((**chunk).clone());
            arena.own(&copy);
            arena.disown(core::mem::replace(chunk, copy));
        }
        let chunk = Rc::get_mut(chunk).expect("a list written alone");
        let old = core::mem::replace(&mut chunk.values[idx % CHUNK_SIZE], item);
        if old.fragment != item.fragment {
            arena.retain(item.fragment);
            arena.release(old.fragment);
        }
    }
    /// Places `child` at the list's end.
    fn push(&mut self, arena: &FragmentArena, child: PlacedChild) {
        debug_assert!(
            self.held || self.is_empty(),
            "a child placed in a list that is not being written"
        );
        self.written_in(arena);
        self.held = true;
        let last = self.len() / CHUNK_SIZE;
        if self.len() % CHUNK_SIZE == 0 {
            let chunk = Rc::new(Chunk::new(Vec::with_capacity(1)));
            chunk.retain(&arena.store);
            match &mut self.chunks {
                Chunks::Many(chunks) => {
                    let own = Rc::get_mut(chunks);
                    own.expect("a list written alone").push(chunk)
                }
                chunks => {
                    *chunks = match core::mem::take(chunks) {
                        Chunks::One(first) => Chunks::Many(Rc::new(vec![first, chunk])),
                        _ => Chunks::One(chunk),
                    }
                }
            }
        }
        let chunk = self.chunk_mut(last).and_then(Rc::get_mut);
        chunk.expect("a list written alone").values.push(child);
        arena.retain(child.fragment);
        self.len += 1;
    }
    /// A list is written in the arena that holds it.
    fn written_in(&self, arena: &FragmentArena) {
        debug_assert!(
            !self.held
                || self
                    .chunks()
                    .next()
                    .is_none_or(|chunk| !chunk.foreign(&arena.store)),
            "a child placed in an arena that does not hold its list"
        );
    }
}
/// Places each child at the list's end, in its arena.
impl<'a> Extend<(&'a FragmentArena, PlacedChild)> for ChildList {
    fn extend<T: IntoIterator<Item = (&'a FragmentArena, PlacedChild)>>(&mut self, placed: T) {
        for (arena, child) in placed {
            self.push(arena, child)
        }
    }
}
/// The offset of a child.
impl core::ops::Index<usize> for ChildList {
    type Output = LayoutPoint;
    fn index(&self, idx: usize) -> &LayoutPoint {
        &self.get(idx).expect("a child").offset
    }
}
/// The offset of a child placed in a list that shares none of its chunks, to be moved.
impl core::ops::IndexMut<usize> for ChildList {
    fn index_mut(&mut self, idx: usize) -> &mut LayoutPoint {
        let chunk = self.chunk_mut(idx / CHUNK_SIZE).and_then(Rc::get_mut);
        let chunk = chunk.expect("a list written alone");
        &mut chunk.values[idx % CHUNK_SIZE].offset
    }
}

impl ChildList {
    /// A chunk of the list's own directory.
    fn chunk_mut(&mut self, at: usize) -> Option<&mut Rc<Chunk>> {
        match &mut self.chunks {
            Chunks::Empty => None,
            Chunks::One(chunk) => Some(chunk),
            Chunks::Many(chunks) => Rc::get_mut(chunks)?.get_mut(at),
        }
    }
    /// The list owns its chunks: those that held no references take them. A list that
    /// owns them already has nothing to take.
    pub(crate) fn hold(&mut self, arena: &FragmentArena) {
        self.written_in(arena);
        if !self.held {
            self.bind(&arena.store);
            for chunk in self.chunks() {
                arena.own(chunk);
            }
            self.held = true;
        }
    }
    /// The list gives what it owns to the fragment that holds it.
    pub(crate) fn give(&mut self) {
        self.held = false
    }
    #[cold]
    #[inline(never)]
    fn abandon(&mut self) {
        let chunk = self.chunks().next();
        let store = chunk.and_then(|chunk| chunk.arena.borrow().upgrade());
        if let Some(store) = store {
            FragmentArena { store }.retire_children(self.released());
        }
    }
    /// Its first `len` children: whole chunks of its own, and the rest of them copied.
    pub(crate) fn prefix(&self, arena: &FragmentArena, len: usize) -> Self {
        let mut whole = self.chunks.all()[..len / CHUNK_SIZE].to_vec();
        let children = whole.len() * CHUNK_SIZE;
        let chunks = match whole.len() {
            0 => Chunks::Empty,
            1 => Chunks::One(whole.pop().unwrap()),
            _ => Chunks::Many(Rc::new(whole)),
        };
        let mut list = Self::of(chunks, children);
        list.hold(arena);
        list.extend((children..len).map(|at| (arena, *self.get(at).expect("a child"))));
        list
    }
    fn bind(&mut self, arena: &Rc<RefCell<Storage>>) {
        if !self.chunks().any(|chunk| chunk.foreign(arena)) {
            return;
        }
        let chunks = match &mut self.chunks {
            Chunks::Empty => return,
            Chunks::One(chunk) => core::slice::from_mut(chunk),
            Chunks::Many(chunks) => Rc::make_mut(chunks).as_mut_slice(),
        };
        for chunk in chunks {
            if chunk.foreign(arena) {
                *chunk = Rc::new((**chunk).clone());
            }
        }
    }
    pub(crate) fn chunks(&self) -> impl Iterator<Item = &Rc<Chunk>> {
        self.chunks.all().iter()
    }
}

/// A list being released: its chunks, taken from the last, for a step each. It has no drop of
/// its own, so that moving it from step to step tests nothing.
pub(crate) struct Released {
    chunks: Chunks,
    len: usize,
}
impl ChildList {
    /// The list, with its chunks, to be released.
    pub(crate) fn released(&self) -> Released {
        Released {
            chunks: self.chunks.clone(),
            len: self.len(),
        }
    }
}
impl Released {
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }
    // When this cursor owns the directory, retire its chunk pointers incrementally too.
    pub(crate) fn take_last_chunk(&mut self) -> Option<Rc<Chunk>> {
        if self.len == 0 {
            return None;
        }
        let index = (self.len - 1) / CHUNK_SIZE;
        let chunk = match &mut self.chunks {
            Chunks::Empty => return None,
            Chunks::One(_) => match core::mem::take(&mut self.chunks) {
                Chunks::One(chunk) => chunk,
                _ => unreachable!(),
            },
            Chunks::Many(chunks) => match Rc::get_mut(chunks) {
                Some(dir) if dir.len() == index + 1 => dir.pop().unwrap(),
                _ => chunks[index].clone(),
            },
        };
        self.len -= chunk.len();
        Some(chunk)
    }
    pub(crate) fn take_directory(self) -> Option<Vec<Rc<Chunk>>> {
        match self.chunks {
            Chunks::Empty => Some(vec![]),
            Chunks::One(chunk) => Some(vec![chunk]),
            Chunks::Many(chunks) => Rc::try_unwrap(chunks).ok(),
        }
    }
}
