use crate::{FragmentId, LayoutPoint};
use std::rc::Rc;

pub const CHUNK_SIZE: usize = 32;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlacedChild {
    pub offset: LayoutPoint,
    pub fragment: FragmentId,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChildList {
    chunks: Rc<Vec<Rc<[PlacedChild]>>>,
    len: usize,
}
impl FromIterator<PlacedChild> for ChildList {
    fn from_iter<T: IntoIterator<Item = PlacedChild>>(items: T) -> Self {
        let mut result = Vec::new();
        let mut iter = items.into_iter();
        let mut len = 0;
        loop {
            let chunk: Rc<[_]> = iter.by_ref().take(CHUNK_SIZE).collect();
            if chunk.is_empty() {
                break;
            }
            len += chunk.len();
            result.push(chunk);
        }
        Self {
            chunks: Rc::new(result),
            len,
        }
    }
}
impl From<Vec<PlacedChild>> for ChildList {
    fn from(value: Vec<PlacedChild>) -> Self {
        value.into_iter().collect()
    }
}
impl ChildList {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, idx: usize) -> Option<&PlacedChild> {
        self.chunks.get(idx / CHUNK_SIZE)?.get(idx % CHUNK_SIZE)
    }
    pub fn iter(&self) -> impl Iterator<Item = &PlacedChild> {
        self.chunks.iter().flat_map(|c| c.iter())
    }
    pub fn chunk_ptr_eq(&self, other: &Self, chunk: usize) -> bool {
        self.chunks
            .get(chunk)
            .zip(other.chunks.get(chunk))
            .is_some_and(|(a, b)| Rc::ptr_eq(a, b))
    }
    pub fn replace(&self, idx: usize, item: PlacedChild) -> Self {
        self.with_updates([(idx, item)])
    }
    pub fn with_updates(&self, updates: impl IntoIterator<Item = (usize, PlacedChild)>) -> Self {
        let mut new = self.clone();
        for (idx, item) in updates {
            if new.get(idx) == Some(&item) {
                continue;
            }
            assert!(idx < self.len);
            let chunks = Rc::make_mut(&mut new.chunks);
            Rc::make_mut(&mut chunks[idx / CHUNK_SIZE])[idx % CHUNK_SIZE] = item;
        }
        new
    }
}

impl ChildList {
    pub(crate) fn into_directory(self) -> Option<Vec<Rc<[PlacedChild]>>> {
        Rc::try_unwrap(self.chunks).ok()
    }
    pub(crate) fn chunks(&self) -> impl Iterator<Item = &Rc<[PlacedChild]>> {
        self.chunks.iter()
    }
    // When this cursor owns the directory, retire its chunk pointers incrementally too.
    pub(crate) fn take_last_chunk(&mut self) -> Option<Rc<[PlacedChild]>> {
        if self.len == 0 {
            return None;
        }
        let index = (self.len - 1) / CHUNK_SIZE;
        let chunk = match Rc::get_mut(&mut self.chunks) {
            Some(dir) if dir.len() == index + 1 => dir.pop().unwrap(),
            _ => self.chunks[index].clone(),
        };
        self.len -= chunk.len();
        Some(chunk)
    }
}
