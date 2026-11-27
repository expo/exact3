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
    pages: Pages<Entry<T>>,
    next: u32,
    free: Option<u32>,
}
pub(crate) struct Pool<T>(Rc<RefCell<Storage<T>>>);
impl<T> Clone for Pool<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(Storage {
            pages: Pages::default(),
            next: 0,
            free: None,
        })))
    }
}
impl<T> Pool<T> {
    #[cfg(test)]
    pub(crate) fn allocated_slots(&self) -> u32 {
        self.0.borrow().next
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
    // Callers only read or retain from this pool while the borrow is active.
    pub fn read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let storage = self.pool.0.borrow();
        f(storage
            .pages
            .get(self.slot)
            .and_then(|e| e.value.as_ref())
            .expect("owned pool entry"))
    }
    pub fn identical(&self, other: &Self) -> bool {
        self.slot == other.slot && Rc::ptr_eq(&self.pool.0, &other.pool.0)
    }
}
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        let storage = self.pool.0.borrow();
        let count = &storage
            .pages
            .get(self.slot)
            .expect("owned pool entry")
            .count;
        count.set(count.get().saturating_add(1));
        Self {
            pool: self.pool.clone(),
            slot: self.slot,
        }
    }
}
impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        let mut storage = self.pool.0.borrow_mut();
        let next = storage.free;
        let entry = storage.pages.get_mut(self.slot).expect("owned pool entry");
        let count = entry.count.get();
        if count == usize::MAX {
            return;
        }
        entry.count.set(count - 1);
        if count == 1 {
            let value = entry.value.take();
            entry.next = next;
            storage.free = Some(self.slot);
            // A branch may release children from this same pool.
            drop(storage);
            drop(value);
        }
    }
}
