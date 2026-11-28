//! Real store calls between setup and rest, including the I/O of the longest call.
use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, Value};
use exact_store_file_host::Io;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Call {
    pub name: &'static str,
    pub started: Option<Instant>,
    pub elapsed: Duration,
    pub io: Io,
}

#[derive(Default)]
pub(super) struct Calls {
    pub total: Io,
    pub longest: Call,
    pub slow: Vec<Call>,
    pub page_barriers: u64,
    pub page_renames: u64,
    pub page_directory_syncs: u64,
}

pub(super) struct Metered<'a, S> {
    pub inner: S,
    meter: &'a dyn Fn(&S) -> Io,
    native: bool,
    calls: Cell<Calls>,
    last_commit: Cell<Io>,
    seed_commit_slice: bool,
    flush_log: Cell<Option<fn(&mut S) -> Result<bool, Refusal>>>,
}

impl<'a, S> Metered<'a, S> {
    pub fn new(inner: S, meter: &'a dyn Fn(&S) -> Io, native: bool) -> Self {
        meter(&inner);
        Self {
            inner,
            meter,
            native,
            calls: Cell::default(),
            last_commit: Cell::default(),
            seed_commit_slice: false,
            flush_log: Cell::default(),
        }
    }

    pub fn seed_commit_slice(mut self, seed: bool) -> Self {
        self.seed_commit_slice = seed;
        self
    }

    pub fn flush_log(&self, flush: fn(&mut S) -> Result<bool, Refusal>) {
        self.flush_log.set(Some(flush));
    }

    pub fn accepted_page(&self) {
        let io = self.last_commit.take();
        let mut calls = self.calls.take();
        calls.page_barriers += io.sync_calls;
        calls.page_renames += io.renames;
        calls.page_directory_syncs += io.directory_syncs;
        self.calls.set(calls);
    }

    pub fn take(&self) -> Calls {
        self.calls.take()
    }

    fn record(&self, name: &'static str, started: Instant, elapsed: Duration) {
        let io = (self.meter)(&self.inner);
        if self.native {
            assert_eq!(
                io.maintenance_slices,
                u64::from(name == "maintain"),
                "{name} ran an unexpected number of native slices"
            );
            if name == "held" {
                assert_eq!(
                    (
                        io.write_bytes,
                        io.sync_calls,
                        io.renames,
                        io.directory_syncs
                    ),
                    (0, 0, 0, 0),
                    "held commit changed files"
                );
            }
        }
        if matches!(name, "strict" | "relaxed") {
            self.last_commit.set(io);
        }
        let mut calls = self.calls.take();
        let Io {
            read_calls,
            read_bytes,
            write_calls,
            write_bytes,
            sync_calls,
            renames,
            directory_syncs,
            unlinks,
            maintenance_slices,
            // Descriptor counts, not I/O: no total carries them.
            run_opens: _,
            reopens: _,
            closes: _,
            call_closes: _,
            most_call_files: _,
            most_descriptors: _,
        } = io;
        calls.total.read_calls += read_calls;
        calls.total.read_bytes += read_bytes;
        calls.total.write_calls += write_calls;
        calls.total.write_bytes += write_bytes;
        calls.total.sync_calls += sync_calls;
        calls.total.renames += renames;
        calls.total.directory_syncs += directory_syncs;
        calls.total.unlinks += unlinks;
        calls.total.maintenance_slices += maintenance_slices;
        let call = Call {
            name,
            started: Some(started),
            elapsed,
            io,
        };
        if elapsed > calls.longest.elapsed {
            calls.longest = call;
        }
        if elapsed >= Duration::from_millis(1) {
            calls.slow.push(call);
        }
        self.calls.set(calls);
    }
}

impl<S: Store> Store for Metered<'_, S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        let start = Instant::now();
        let reply = self.inner.get(key);
        self.record("get", start, start.elapsed());
        reply
    }
    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        let start = Instant::now();
        let reply = self.inner.get_many(keys);
        self.record("get_many", start, start.elapsed());
        reply
    }
    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let start = Instant::now();
        let reply = self.inner.range(range, visit);
        self.record("range", start, start.elapsed());
        reply
    }
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let start = Instant::now();
        let seed = self.seed_commit_slice && durability == Durability::Relaxed;
        let reply = self.inner.commit(batch, durability);
        if seed && reply.is_ok() {
            self.inner.maintain().unwrap();
        }
        let elapsed = start.elapsed();
        let name = match (&reply, durability, batch.entries().next()) {
            (Err(Refusal::Busy), _, _) => "held",
            (_, Durability::Strict, None) => "barrier",
            (_, Durability::Strict, _) => "strict",
            (_, Durability::Relaxed, _) => "relaxed",
        };
        self.record(name, start, elapsed);
        reply
    }
    fn maintain(&mut self) -> Result<bool, Refusal> {
        let start = Instant::now();
        let reply = match self.flush_log.take() {
            Some(flush) => flush(&mut self.inner),
            None => self.inner.maintain(),
        };
        self.record("maintain", start, start.elapsed());
        reply
    }
    fn space(&self) -> Result<Space, Refusal> {
        let start = Instant::now();
        let reply = self.inner.space();
        self.record("space", start, start.elapsed());
        reply
    }
}
