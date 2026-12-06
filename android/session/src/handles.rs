use std::cell::{RefCell, RefMut};
use std::thread::{self, ThreadId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    App,
    Session,
    #[cfg(feature = "ibex-carrier")]
    IbexCarrier,
    #[cfg(feature = "gestures")]
    GestureSession,
}

#[repr(C)]
struct Tag {
    kind: Kind,
    owner: ThreadId,
}

#[repr(C)]
pub struct Shell<T> {
    tag: Tag,
    slot: RefCell<Option<Box<T>>>,
}

impl<T> Shell<T> {
    pub(super) fn new(kind: Kind, state: T) -> Box<Self> {
        Box::new(Self {
            tag: Tag {
                kind,
                owner: thread::current().id(),
            },
            slot: RefCell::new(Some(Box::new(state))),
        })
    }

    /// The caller supplies zero or an issued address. Session addresses expire at app destroy.
    pub(super) unsafe fn at<'a>(raw: i64, kind: Kind) -> Result<&'a Self, String> {
        let tag = unsafe { (raw as *const Tag).as_ref() };
        match tag {
            Some(tag) if tag.kind == kind && tag.owner == thread::current().id() => {
                Ok(unsafe { &*(raw as *const Self) })
            }
            _ => Err("use a handle of the requested kind on its creating thread".into()),
        }
    }

    pub fn open(&self) -> Result<RefMut<'_, T>, String> {
        RefMut::filter_map(self.borrow()?, Option::as_deref_mut)
            .map_err(|_| "create a new handle; this handle is closed".into())
    }

    pub fn close(&self) -> Result<(), String> {
        let state = self.borrow()?.take();
        state
            .map(drop)
            .ok_or_else(|| "create a new handle; this handle is closed".into())
    }

    fn borrow(&self) -> Result<RefMut<'_, Option<Box<T>>>, String> {
        self.slot
            .try_borrow_mut()
            .map_err(|_| "finish the active call before reusing its handle".into())
    }
}
