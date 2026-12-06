use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ops::Bound,
    path::Path,
    rc::Rc,
};

use exact_store_api::{
    Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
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

#[derive(Clone, Copy, Debug)]
pub struct LostCommit {
    pub applied: bool,
}

pub type Image = Vec<(Vec<u8>, Vec<u8>)>;

#[derive(Default)]
pub struct Observed {
    pub calls: RefCell<Vec<Call>>,
    pub snapshot_commits: Cell<bool>,
    pub commits: RefCell<Vec<(Batch, Image)>>,
    pub committed_image: RefCell<Image>,
    pub lose_commit: Cell<Option<LostCommit>>,
    pub refuse_commits: RefCell<VecDeque<Refusal>>,
    pub fail_get: Cell<Option<Refusal>>,
    pub fail_open: Cell<bool>,
    pub refuse_open: Cell<Option<Refusal>>,
    pub fail_load_on_open: Cell<Option<Refusal>>,
    pub fail_maintain: Cell<bool>,
    pub refuse_maintain: Cell<Option<Refusal>>,
    pub more_maintain: Cell<bool>,
    pub maintain_replies: RefCell<Option<VecDeque<bool>>>,
}

impl Observed {
    pub fn directory<D>(self: &Rc<Self>, directory: D) -> Directory<D> {
        Directory {
            inner: directory,
            observed: Rc::clone(self),
        }
    }

    pub fn take_calls(&self) -> Vec<Call> {
        self.calls.take()
    }

    fn log(&self, call: Call) {
        self.calls.borrow_mut().push(call);
    }
}

pub struct Directory<D> {
    inner: D,
    observed: Rc<Observed>,
}

impl<D: StoreDirectory> StoreDirectory for Directory<D> {
    type Handle = Handle<D::Handle>;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.observed.log(Call::Open(epoch));
        if self.observed.fail_open.take() {
            return Err(Refusal::HostFailure("reopen lost".into()));
        }
        if let Some(error) = self.observed.refuse_open.take() {
            return Err(error);
        }
        let store = self.inner.open(path, epoch)?;
        let handle = self.observe(store);
        handle
            .fail_get_many
            .set(self.observed.fail_load_on_open.take());
        Ok(handle)
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.observed.log(Call::OpenNext);
        self.inner
            .open_next(path)
            .map(|(store, epoch)| (self.observe(store), epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.observed.log(Call::OpenNext);
        Ok(self
            .inner
            .open_next_when(dir, admit)?
            .map(|(store, epoch)| (self.observe(store), epoch)))
    }

    fn close(&self, handle: Self::Handle) -> Result<(), Refusal> {
        self.observed.log(Call::Close);
        self.inner.close(handle.inner)
    }

    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        self.observed.log(Call::Destroy);
        self.inner.destroy(path)
    }
}

impl<D> Directory<D> {
    fn observe<S>(&self, store: S) -> Handle<S> {
        Handle {
            inner: store,
            observed: Rc::clone(&self.observed),
            fail_get_many: Cell::new(None),
        }
    }
}

pub struct Handle<S> {
    inner: S,
    observed: Rc<Observed>,
    fail_get_many: Cell<Option<Refusal>>,
}

impl<S: Store> Handle<S> {
    fn image(&self) -> Result<Image, Refusal> {
        let mut image = Vec::new();
        self.inner.range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                image.push((key.to_vec(), value.to_vec()));
                true
            },
        )?;
        Ok(image)
    }
}

impl<S: Store> Store for Handle<S> {
    fn opened_durable(&self) -> bool {
        self.observed.log(Call::Durable);
        self.inner.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.observed.log(Call::Get);
        match self.observed.fail_get.take() {
            Some(error) => Err(error),
            None => self.inner.get(key),
        }
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.observed.log(Call::GetMany);
        match self.fail_get_many.take() {
            Some(error) => Err(error),
            None => self.inner.get_many(keys),
        }
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.observed.log(Call::Range);
        self.inner.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.observed.log(Call::Commit(durability));
        if self.observed.snapshot_commits.get() {
            self.observed
                .commits
                .borrow_mut()
                .push((batch.clone(), self.image()?));
        }
        if let Some(error) = self.observed.refuse_commits.borrow_mut().pop_front() {
            return Err(error);
        }
        match self.observed.lose_commit.take() {
            None => {
                self.inner.commit(batch, durability)?;
                if self.observed.snapshot_commits.get() {
                    // An observation error after acknowledgment must fail the test.
                    self.observed.committed_image.replace(self.image().unwrap());
                }
                Ok(())
            }
            Some(LostCommit { applied: true }) => {
                self.inner.commit(batch, durability)?;
                Err(Refusal::HostFailure("answer lost after commit".into()))
            }
            Some(LostCommit { applied: false }) => {
                Err(Refusal::HostFailure("answer lost before commit".into()))
            }
        }
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.observed.log(Call::Maintain);
        if self.observed.fail_maintain.take() {
            return Err(Refusal::HostFailure("maintenance failed".into()));
        }
        if let Some(error) = self.observed.refuse_maintain.take() {
            return Err(error);
        }
        if let Some(replies) = self.observed.maintain_replies.borrow_mut().as_mut() {
            return Ok(replies
                .pop_front()
                .expect("a slice ran past the scripted bound"));
        }
        let more = self.inner.maintain()?;
        Ok(more || self.observed.more_maintain.take())
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.observed.log(Call::Space);
        self.inner.space()
    }
}
