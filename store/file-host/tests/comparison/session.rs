use super::{
    split::{Activity, BatchWork, Call, Timeline},
    FileIo,
};
use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, Value};
use std::{
    cell::{Cell, OnceCell},
    time::{Duration, Instant},
};

const MAX_BUSY_RETRIES: u64 = 65_536;
pub(super) type Request = (usize, usize);
pub(super) type Maintain<'a, S> = dyn FnMut(&mut S) -> Result<bool, Refusal> + 'a;
pub(super) type Pending<S> = fn(&mut S, Request, &mut Maintain<'_, S>) -> Result<bool, Refusal>;
pub(super) type Serve<S> = fn(&mut S, Request, &mut Maintain<'_, S>) -> Result<(), Refusal>;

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
    pending: Pending<S>,
    retries: &'a Cell<u64>,
    native: bool,
    /// The worker's service before an offer: the work owed ahead of it.
    pub serve: Serve<S>,
    observe: &'a dyn Fn(&S) -> Activity,
    timeline: Option<Timeline>,
}

impl<'a, S: Store> Session<'a, S> {
    pub fn new(
        inner: S,
        close: &'a dyn Fn(S) -> Result<(), Refusal>,
        meter: &'a dyn Fn(&S) -> FileIo,
        pending: Pending<S>,
        observe: &'a dyn Fn(&S) -> Activity,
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
            serve: |_, _, _| Ok(()),
            observe,
            timeline: None,
        }
    }

    fn inner(&self) -> &S {
        self.inner.as_ref().unwrap()
    }

    pub fn take(&self) -> FileIo {
        (self.meter)(self.inner())
    }

    pub fn pending(&mut self, request: Request) -> Result<bool, Refusal> {
        let pending = self.pending;
        self.service(|store, call| pending(store, request, call))
    }

    fn service<T>(
        &mut self,
        run: impl FnOnce(&mut S, &mut Maintain<'_, S>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let meter = self.meter;
        let observe = self.observe;
        let mut call = |store: &mut S| match &mut self.timeline {
            Some(timeline) => timeline.maintain(store, meter, observe),
            None => store.maintain(),
        };
        run(self.inner.as_mut().unwrap(), &mut call)
    }

    pub fn maintain_counted(&mut self) -> Result<(bool, Call), Refusal> {
        self.maintain_counted_at()
            .map(|(more, _, call)| (more, call))
    }

    pub fn maintain_counted_at(&mut self) -> Result<(bool, Instant, Call), Refusal> {
        let (result, _, end, call) =
            Call::measure(self.inner.as_mut().unwrap(), self.meter, self.observe);
        result.map(|more| (more, end, call))
    }

    pub fn commit_with(
        &mut self,
        batch: &Batch,
        mode: Durability,
        mut progress: impl FnMut(&mut Self, Request) -> Result<(), Refusal>,
    ) -> Result<Duration, Refusal> {
        let held = OnceCell::new();
        let start = Instant::now();
        let serve = self.serve;
        self.service(|store, call| serve(store, request(batch), call))?;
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

    pub fn commit_counted(&mut self, batch: &Batch, mode: Durability) -> BatchWork {
        self.commit_on_timeline(batch, mode, Timeline::new())
    }

    pub fn commit_counted_since(
        &mut self,
        batch: &Batch,
        arrival: Instant,
        background_wait: Duration,
    ) -> BatchWork {
        self.commit_on_timeline(
            batch,
            Durability::Strict,
            Timeline::since(arrival, background_wait),
        )
    }

    fn commit_on_timeline(
        &mut self,
        batch: &Batch,
        mode: Durability,
        timeline: Timeline,
    ) -> BatchWork {
        let retries = self.retries.get();
        assert!(self.timeline.is_none());
        self.timeline = Some(timeline);
        let reply = self.commit_with(batch, mode, |store, request| {
            store.pending(request).map(|_| ())
        });
        let end = Instant::now();
        let timeline = self.timeline.take().unwrap();
        reply.unwrap();
        timeline.finish(end, self.take(), self.retries.get() - retries)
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
