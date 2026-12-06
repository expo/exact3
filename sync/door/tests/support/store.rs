use exact_store_api::{
    Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::Path,
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Call {
    OpenNext,
    Open(Epoch),
    Close,
    Destroy,
    Durable,
    Get,
    GetMany,
    Range,
    Commit(Durability),
    Maintain,
    Space,
}

#[derive(Default)]
pub(super) struct Observed {
    calls: RefCell<Vec<Call>>,
    pub(super) opened_durable: Cell<Option<bool>>,
    pub(super) lose_commit: Cell<Option<bool>>,
    pub(super) refuse_commit: Cell<Option<Refusal>>,
    pub(super) refuse_get_many: Cell<Option<Refusal>>,
    pub(super) refuse_get: Cell<Option<Refusal>>,
    pub(super) refuse_open: Cell<Option<Refusal>>,
    pub(super) refuse_maintain: Cell<Option<Refusal>>,
    pub(super) maintain_replies: RefCell<VecDeque<bool>>,
}

impl Observed {
    pub(super) fn directory<D>(self: &Rc<Self>, inner: D) -> Directory<D> {
        Directory {
            inner,
            observed: Rc::clone(self),
        }
    }

    pub(super) fn take_calls(&self) -> Vec<Call> {
        self.calls.take()
    }

    fn record(&self, call: Call) {
        self.calls.borrow_mut().push(call);
    }

    fn handle<S>(self: &Rc<Self>, inner: S) -> Handle<S> {
        Handle {
            inner,
            observed: Rc::clone(self),
        }
    }
}

pub(super) struct Directory<D> {
    inner: D,
    observed: Rc<Observed>,
}

impl<D: StoreDirectory> StoreDirectory for Directory<D> {
    type Handle = Handle<D::Handle>;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.observed.record(Call::Open(epoch));
        if let Some(reason) = self.observed.refuse_open.take() {
            return Err(reason);
        }
        self.inner
            .open(path, epoch)
            .map(|inner| self.observed.handle(inner))
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.observed.record(Call::OpenNext);
        self.inner
            .open_next(path)
            .map(|(inner, epoch)| (self.observed.handle(inner), epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.observed.record(Call::OpenNext);
        Ok(self
            .inner
            .open_next_when(dir, admit)?
            .map(|(inner, epoch)| (self.observed.handle(inner), epoch)))
    }

    fn close(&self, handle: Self::Handle) -> Result<(), Refusal> {
        self.observed.record(Call::Close);
        self.inner.close(handle.inner)
    }

    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        self.observed.record(Call::Destroy);
        self.inner.destroy(path)
    }
}

pub(super) struct Handle<S> {
    inner: S,
    observed: Rc<Observed>,
}

impl<S: Store> Store for Handle<S> {
    fn opened_durable(&self) -> bool {
        self.observed.record(Call::Durable);
        self.observed
            .opened_durable
            .take()
            .unwrap_or_else(|| self.inner.opened_durable())
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.observed.record(Call::Get);
        if let Some(reason) = self.observed.refuse_get.take() {
            return Err(reason);
        }
        self.inner.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.observed.record(Call::GetMany);
        match self.observed.refuse_get_many.take() {
            Some(reason) => Err(reason),
            None => self.inner.get_many(keys),
        }
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.observed.record(Call::Range);
        self.inner.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.observed.record(Call::Commit(durability));
        if let Some(reason) = self.observed.refuse_commit.take() {
            return Err(reason);
        }
        let lost = self.observed.lose_commit.take();
        if lost != Some(false) {
            self.inner.commit(batch, durability)?;
        }
        if lost.is_some() {
            return Err(Refusal::HostFailure("commit answer lost".into()));
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.observed.record(Call::Maintain);
        if let Some(reason) = self.observed.refuse_maintain.take() {
            return Err(reason);
        }
        match self.observed.maintain_replies.borrow_mut().pop_front() {
            Some(more) => Ok(more),
            None => self.inner.maintain(),
        }
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.observed.record(Call::Space);
        self.inner.space()
    }
}
