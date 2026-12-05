//! A session creates each pool before opening its first turn. New shared values
//! use fallible page allocation; cloning an existing handle only retains it.
use crate::{slot::Pages, CoreFault};
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};

struct Entry<T> {
    count: Cell<usize>,
    value: Option<T>,
    next: Option<u32>,
}
impl<T> Default for Entry<T> {
    fn default() -> Self {
        Self {
            count: Cell::new(0),
            value: None,
            next: None,
        }
    }
}
struct Storage<T> {
    #[cfg(debug_assertions)]
    reclaims: u64,
    pages: Pages<Entry<T>>,
    next: u32,
    free: Option<u32>,
    /// The entries that hold a value.
    live: u32,
}
/// The bytes of entries an emptied pool keeps for the next turn.
const RETAINED: usize = 64 * 1024;
pub(crate) struct Pool<T>(Rc<RefCell<Storage<T>>>);
impl<T> Clone for Pool<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(Storage {
            #[cfg(debug_assertions)]
            reclaims: 0,
            pages: Pages::default(),
            next: 0,
            free: None,
            live: 0,
        })))
    }
}
impl<T> Pool<T> {
    #[cfg(debug_assertions)]
    pub(crate) fn reclaims(&self) -> u64 {
        self.0.borrow().reclaims
    }
    #[cfg(test)]
    pub(crate) fn allocated_slots(&self) -> u32 {
        self.0.borrow().next
    }
    /// Refuse the next page this pool asks for.
    #[cfg(test)]
    pub(crate) fn refuse_page(&self) {
        self.0.borrow_mut().pages.refuse_page = true;
    }
    /// Give back what a bulk turn grew an emptied pool to: once no value is held, the
    /// pool keeps what an ordinary turn uses, as a turn's scratch lists do. The pending
    /// delta's records of a list's first revision are released when it is acknowledged,
    /// and nothing reads their pages again.
    pub fn give_back(&self) {
        let mut storage = self.0.borrow_mut();
        if storage.live == 0 && storage.next as usize * core::mem::size_of::<Entry<T>>() > RETAINED
        {
            storage.pages = Pages::default();
            storage.next = 0;
            storage.free = None;
        }
    }
    pub fn put(&self, value: T) -> Result<Handle<T>, CoreFault> {
        let mut storage = self.0.borrow_mut();
        let slot = if let Some(slot) = storage.free {
            storage.free = storage.pages.get(slot).and_then(|row| row.next);
            slot
        } else {
            let slot = storage.next;
            storage.pages.ensure(slot)?;
            storage.next += 1;
            slot
        };
        *storage.pages.get_mut(slot).expect("reserved pool entry") = Entry {
            count: Cell::new(1),
            value: Some(value),
            next: None,
        };
        storage.live += 1;
        Ok(Handle {
            pool: self.clone(),
            slot,
        })
    }
}
pub(crate) struct Handle<T> {
    pool: Pool<T>,
    slot: u32,
}
impl<T> Handle<T> {
    /// The handle's count and value, read. Callers only read or retain from this pool
    /// while it is borrowed.
    #[inline(always)]
    fn held<R>(&self, f: impl FnOnce(&Cell<usize>, &T) -> R) -> R {
        let storage = self.pool.0.borrow();
        let entry = storage.pages.get(self.slot);
        let (count, value) = entry
            .and_then(|e| Some((&e.count, e.value.as_ref()?)))
            .expect("owned pool entry");
        f(count, value)
    }
    /// The handle's pool, for writing, and its entry.
    #[inline(always)]
    fn held_mut<R>(&self, f: impl FnOnce(&mut Storage<T>, u32) -> R) -> R {
        let mut storage = self.pool.0.borrow_mut();
        f(&mut storage, self.slot)
    }
    #[inline(always)]
    fn entry(storage: &mut Storage<T>, slot: u32) -> &mut Entry<T> {
        storage.pages.get_mut(slot).expect("owned pool entry")
    }
    pub fn read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.held(|_, value| f(value))
    }
    /// The value, read where it is for as long as the borrow is held: as under `read`,
    /// its holder only reads or retains from this pool meanwhile.
    pub fn get(&self) -> core::cell::Ref<'_, T> {
        core::cell::Ref::map(self.pool.0.borrow(), |storage| {
            let entry = storage.pages.get(self.slot);
            (entry.and_then(|e| e.value.as_ref())).expect("owned pool entry")
        })
    }
    pub fn identical(&self, other: &Self) -> bool {
        self.slot == other.slot && Rc::ptr_eq(&self.pool.0, &other.pool.0)
    }
    /// Whether this is the value's only handle.
    pub fn sole(&self) -> bool {
        self.held(|count, _| count.get() == 1)
    }
    /// Take the value out of the pool if this is its only handle; otherwise drop this handle.
    pub(crate) fn take_sole(self) -> Option<T> {
        let taken = self.held_mut(|storage, slot| {
            let next = storage.free;
            let entry = Self::entry(storage, slot);
            if entry.count.get() != 1 {
                return None;
            }
            entry.count.set(usize::MAX);
            let value = entry.value.take();
            entry.next = next;
            storage.free = Some(slot);
            storage.live -= 1;
            #[cfg(debug_assertions)]
            {
                storage.reclaims += 1;
            }
            value
        });
        taken
    }
    /// Change the value where it is. Only the holder of its sole handle may: no other
    /// reader then sees the change. `f` neither reads nor releases from this pool.
    pub fn write<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        self.held_mut(|storage, slot| {
            let value = Self::entry(storage, slot).value.as_mut();
            f(value.expect("owned pool entry"))
        })
    }
}
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        self.held(|count, _| count.set(count.get().saturating_add(1)));
        Self {
            pool: self.pool.clone(),
            slot: self.slot,
        }
    }
}
impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        // A branch may release children from this same pool, so the value is dropped once
        // the pool is no longer held for writing.
        let _released = self.held_mut(|storage, slot| {
            let next = storage.free;
            let entry = Self::entry(storage, slot);
            let count = entry.count.get();
            if count == usize::MAX {
                return None;
            }
            entry.count.set(count - 1);
            if count != 1 {
                return None;
            }
            let value = entry.value.take();
            entry.next = next;
            storage.free = Some(slot);
            storage.live -= 1;
            #[cfg(debug_assertions)]
            {
                storage.reclaims += 1;
            }
            value
        });
    }
}
