//! A suspended text operation owns its cursors in the calling paragraph.
//! Each pending poll marks a checkpoint. Synchronous callers drive the same
//! operation through all its checkpoints.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::{
    future::{poll_fn, Future},
    pin::pin,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
pub(crate) struct Work {
    steps: u8,
    pub(crate) can_wait_for_shaping: bool,
    pub(crate) releases: Option<exact_layout::FragmentArena>,
}

impl Work {
    pub(crate) fn scheduled(arena: exact_layout::FragmentArena) -> Self {
        Self {
            can_wait_for_shaping: true,
            releases: Some(arena),
            ..Self::default()
        }
    }

    #[inline]
    pub(crate) fn due(&mut self) -> bool {
        if !self.can_wait_for_shaping {
            return false;
        }
        self.steps = self.steps.wrapping_add(1);
        self.steps == 0
    }

    #[inline]
    pub(crate) fn due_chunk(&mut self, n: usize) -> bool {
        if !self.can_wait_for_shaping {
            return false;
        }
        let sum = usize::from(self.steps) + n;
        self.steps = (sum & 0xFF) as u8;
        sum >= 256
    }
}

pub(crate) async fn checkpoint() {
    let mut yielded = false;
    poll_fn(|_| {
        if core::mem::replace(&mut yielded, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await
}

macro_rules! charge {
    ($work:expr) => {
        if $work.due() {
            crate::work::checkpoint().await;
        }
    };
}

pub(crate) fn finish<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
    }
}

/// The elements one charge fills or copies of a table as long as a paragraph: such a
/// table takes its room once and is filled or copied a bounded part a poll.
const PART: usize = 256;

/// `len` copies of `value`.
pub(crate) async fn filled<T: Copy>(work: &mut Work, value: T, len: usize) -> Vec<T> {
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        charge!(work);
        let part = (len - out.len()).min(PART);
        out.extend(core::iter::repeat_n(value, part));
    }
    out
}

/// `from` appended to `out`, which has its room already.
pub(crate) async fn extend<T: Copy>(work: &mut Work, out: &mut Vec<T>, from: &[T]) {
    for part in from.chunks(PART) {
        charge!(work);
        out.extend_from_slice(part);
    }
}

/// A copy of `from`.
pub(crate) async fn copied<T: Copy>(work: &mut Work, from: &[T]) -> Vec<T> {
    let mut out = Vec::with_capacity(from.len());
    extend(work, &mut out, from).await;
    out
}

/// `out` grown to `len` with copies of `value`; it has its room already.
pub(crate) async fn grow<T: Copy>(work: &mut Work, out: &mut Vec<T>, value: T, len: usize) {
    while out.len() < len {
        charge!(work);
        let part = (len - out.len()).min(PART);
        out.extend(core::iter::repeat_n(value, part));
    }
}

/// A list of a length not known beforehand, written in parts of `PART`, so an element
/// written moves none before it. `gather` makes it one list, a part a charge.
#[derive(Clone, Debug)]
pub(crate) struct Parts<T> {
    full: Vec<Vec<T>>,
    last: Vec<T>,
}
impl<T> Default for Parts<T> {
    fn default() -> Self {
        Self {
            full: Vec::new(),
            last: Vec::new(),
        }
    }
}
impl<T> Parts<T> {
    pub(crate) fn push(&mut self, value: T) {
        if self.last.len() == PART {
            let full = core::mem::replace(&mut self.last, Vec::with_capacity(PART));
            self.full.push(full);
        }
        self.last.push(value);
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.full.iter().flatten().chain(&self.last)
    }
    pub(crate) fn last(&self) -> Option<&T> {
        self.last.last()
    }
    pub(crate) fn retire(self, arena: &exact_layout::FragmentArena)
    where
        T: 'static,
    {
        arena.retire_values(self.full.into_iter().chain([self.last]));
    }
    /// Takes the last element off. A list used so keeps its parts full but the last.
    pub(crate) fn pop(&mut self) -> Option<T> {
        if self.last.is_empty() {
            self.last = self.full.pop()?;
        }
        self.last.pop()
    }
    pub(crate) fn len(&self) -> usize {
        self.full.len() * PART + self.last.len()
    }
    pub(crate) fn last_mut(&mut self) -> Option<&mut T> {
        self.last.last_mut()
    }
    pub(crate) fn get_mut(&mut self, at: usize) -> &mut T {
        match self.full.get_mut(at / PART) {
            Some(part) => &mut part[at % PART],
            None => &mut self.last[at % PART],
        }
    }
    /// Frees the list a part a charge.
    pub(crate) async fn discard(self, work: &mut Work) {
        for part in self.full {
            charge!(work);
            drop(part);
        }
    }
    pub(crate) async fn gather(self, work: &mut Work) -> Vec<T> {
        let mut out = Vec::with_capacity(self.len());
        // A part is `PART` elements whatever their size: a charge for each 16 bytes of
        // one, so a poll gathers about a megabyte.
        let charges = core::mem::size_of::<T>().div_ceil(16).max(1);
        for part in self.full.into_iter().chain([self.last]) {
            for _ in 0..charges {
                charge!(work);
            }
            out.extend(part);
        }
        out
    }
}

pub(crate) async fn collect<T>(work: &mut Work, iter: impl ExactSizeIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::with_capacity(iter.len());
    for value in iter {
        charge!(work);
        out.push(value);
    }
    out
}
