use super::FileIo;
use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, Value};
use std::{
    cell::{Cell, OnceCell},
    time::{Duration, Instant},
};

const MAX_BUSY_RETRIES: u64 = 65_536;
pub(super) type Request = (usize, usize);

fn request(batch: &Batch) -> Request {
    batch
        .entries()
        .fold((4, 0), |(bytes, entries), (key, value)| {
            (
                bytes + 8 + key.len() + value.map_or(0, <[u8]>::len),
                entries + 1,
            )
        })
}

fn retry<S>(
    store: &mut S,
    retries: &Cell<u64>,
    mut offer: impl FnMut(&mut S) -> Result<(), Refusal>,
    mut progress: impl FnMut(&mut S) -> Result<(), Refusal>,
) -> Result<Duration, Refusal> {
    let mut elapsed = Duration::ZERO;
    for refused in 0..=MAX_BUSY_RETRIES {
        let start = Instant::now();
        let answer = offer(store);
        elapsed += start.elapsed();
        match answer {
            Err(Refusal::Busy) if refused < MAX_BUSY_RETRIES => {
                progress(store)?;
                retries.set(retries.get() + 1);
            }
            result => return result.map(|()| elapsed),
        }
    }
    unreachable!()
}

pub(super) fn retry_law() {
    for rows in [1, 8] {
        let retries = Cell::new(0);
        for _ in 0..rows {
            let mut remaining = 2;
            retry(
                &mut remaining,
                &retries,
                |remaining| {
                    if *remaining == 0 {
                        Ok(())
                    } else {
                        Err(Refusal::Busy)
                    }
                },
                |remaining| {
                    *remaining -= 1;
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(retries.get(), rows * 2);
    }
    let mut calls = 0;
    let retries = Cell::new(0);
    assert_eq!(
        retry(
            &mut calls,
            &retries,
            |calls| {
                *calls += 1;
                Err(Refusal::Busy)
            },
            |_| Ok(())
        ),
        Err(Refusal::Busy)
    );
    assert_eq!(
        (calls, retries.get()),
        (MAX_BUSY_RETRIES + 1, MAX_BUSY_RETRIES)
    );
    println!("RETRY,permanent Busy refused after {MAX_BUSY_RETRIES} retries");
}

pub(super) struct Session<'a, S> {
    inner: Option<S>,
    close: &'a dyn Fn(S) -> Result<(), Refusal>,
    meter: &'a dyn Fn(&S) -> FileIo,
    pending: fn(&mut S, Request) -> Result<bool, Refusal>,
    retries: &'a Cell<u64>,
    native: bool,
}

impl<'a, S: Store> Session<'a, S> {
    pub fn new(
        inner: S,
        close: &'a dyn Fn(S) -> Result<(), Refusal>,
        meter: &'a dyn Fn(&S) -> FileIo,
        pending: fn(&mut S, Request) -> Result<bool, Refusal>,
        retries: &'a Cell<u64>,
        native: bool,
    ) -> Self {
        Self {
            inner: Some(inner),
            close,
            meter,
            pending,
            retries,
            native,
        }
    }

    fn inner(&self) -> &S {
        self.inner.as_ref().unwrap()
    }

    pub fn take(&self) -> FileIo {
        (self.meter)(self.inner())
    }

    pub fn pending(&mut self, request: Request) -> Result<bool, Refusal> {
        (self.pending)(self.inner.as_mut().unwrap(), request)
    }

    pub fn commit_with(
        &mut self,
        batch: &Batch,
        mode: Durability,
        mut progress: impl FnMut(&mut Self, Request) -> Result<(), Refusal>,
    ) -> Result<Duration, Refusal> {
        let held = OnceCell::new();
        let start = Instant::now();
        let offered = retry(
            self,
            self.retries,
            |store| store.inner.as_mut().unwrap().commit(batch, mode),
            |store| progress(store, *held.get_or_init(|| request(batch))),
        )?;
        Ok(if self.native {
            start.elapsed()
        } else {
            offered
        })
    }

    pub fn commit_timed(&mut self, batch: &Batch, mode: Durability) -> Duration {
        self.commit_with(batch, mode, |store, request| {
            store.pending(request).map(|_| ())
        })
        .unwrap_or_else(|error| {
            panic!("commit failed with a limit of {MAX_BUSY_RETRIES} Busy retries: {error}")
        })
    }
}

impl<S: Store> Store for Session<'_, S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.inner().get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.inner().get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.inner().range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        self.commit_with(batch, mode, |store, request| {
            store.pending(request).map(|_| ())
        })
        .map(|_| ())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.inner.as_mut().unwrap().maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.inner().space()
    }
}

impl<S> Drop for Session<'_, S> {
    fn drop(&mut self) {
        let result = (self.close)(self.inner.take().unwrap());
        if !std::thread::panicking() {
            result.expect("store did not close cleanly");
        }
    }
}
