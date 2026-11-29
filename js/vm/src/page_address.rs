//! A page owns a stable allocation. A compressed handle's row may borrow
//! its address until that row is removed. Only a lookup in the owning heap
//! may follow the address. Copying a row discards its address.
use crate::heap::{Heap, Location, Run, PAGE};
use crate::{HandleKind, V};
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

pub(crate) struct Block(NonNull<[u8; PAGE]>);

impl Block {
    pub(crate) fn new(bytes: [u8; PAGE]) -> Self {
        Self(NonNull::from(Box::leak(Box::new(bytes))))
    }
}

impl Deref for Block {
    type Target = [u8; PAGE];
    fn deref(&self) -> &Self::Target {
        // SAFETY: the block owns this allocation until drop. Writes need
        // an exclusive heap borrow and never overlap a published slice.
        unsafe { self.0.as_ref() }
    }
}

impl DerefMut for Block {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: shared record slices borrow the heap that owns the page.
        // Returning a mutable reference requires exclusive access to it.
        unsafe { self.0.as_mut() }
    }
}

impl Clone for Block {
    fn clone(&self) -> Self {
        Self::new(**self)
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: new leaked exactly one box, and clone allocates another.
        unsafe { drop(Box::from_raw(self.0.as_ptr())) }
    }
}

pub(crate) struct Address(Option<NonNull<[u8; PAGE]>>);
impl Clone for Address {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl Address {
    pub(crate) fn capture(page: &Block, _: usize) -> Self {
        Self(Some(page.0))
    }
    pub(crate) fn prefix(&self) -> Option<&[u8; 8]> {
        None
    }
    pub(crate) fn update(&mut self, _: [u8; 8]) {}
}

impl Heap {
    #[inline(always)]
    pub(super) fn addressed(&self, id: u32, kind: HandleKind) -> Run<&[u8]> {
        let entry = self
            .entry_for(id, kind)
            .ok_or_else(crate::heap::type_error)?;
        if let Location::Small {
            head: Address(Some(ptr)),
            range,
            ..
        } = &entry.loc
        {
            // SAFETY: put and image admission install the owning page's
            // address. A live small row pins its page via the page's live
            // count. Replacement/removal unpublishes the old row before
            // release. Moving the tables moves no allocation. Row clones
            // clear the cache. The returned slice borrows this heap, and
            // no mutable borrow of any backing crosses this call.
            let page = unsafe { ptr.as_ref() };
            return Ok(range.bytes(page));
        }
        self.entry_bytes(entry)
    }

    pub(super) fn refresh_addresses(&mut self) {
        for entry in self.entries.iter_mut().flatten() {
            if let Location::Small { page, head, .. } = &mut entry.loc {
                *head = Address::capture(&self.pages[*page as usize].as_ref().unwrap().block, 0);
            }
        }
    }
}

pub(super) fn bytes(heap: &Heap, v: V) -> Run<&[u8]> {
    let (kind, id) = v.reference().ok_or_else(crate::heap::type_error)?;
    heap.addressed(id, kind)
}
