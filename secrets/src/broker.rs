//! Session-scoped secret lease broker replacing `data/src/secrets.rs:432–585`'s
//! process-wide `BROKER` static (LLP 1198 D2; LLP 1172 P12).
//!
//! Each session owns its own `SessionSecretBroker` with an independent 256-lease cap and a
//! dedicated worker thread that shuts down cleanly on `Drop`. Exhausting all 256 leases in
//! one session never refuses or starves a sibling session.

use exact_data::secrets::{Backend, Namespace};
use exact_engine_api::secrets::{SecretLease, SecretWait, SharedSecrets};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const MAX_LEASES_PER_SESSION: usize = 256;

struct Inner {
    state: Mutex<QueueState>,
    wake: Condvar,
}

struct QueueState {
    jobs: Vec<Job>,
    active: usize,
    closed: bool,
}

struct Permit(Arc<Inner>);
impl Drop for Permit {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        st.active = st.active.saturating_sub(1);
        self.0.wake.notify_one();
    }
}

struct Job {
    namespace: Namespace,
    backend: Arc<dyn Backend>,
    name: String,
    wait: Arc<Mutex<Waiting>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    permit: Permit,
}

#[derive(Default)]
struct Waiting {
    cancelled: bool,
    result: Option<Result<Arc<dyn SecretLease>, String>>,
}

struct Wait {
    inner: Arc<Inner>,
    waiting: Arc<Mutex<Waiting>>,
}

impl SecretWait for Wait {
    fn take(&mut self) -> Option<Result<Arc<dyn SecretLease>, String>> {
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .result
            .take()
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        let res = {
            let mut st = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            st.cancelled = true;
            st.result.take()
        };
        drop(res);
        self.inner.wake.notify_one();
    }
}

struct SessionLease {
    namespace: Namespace,
    backend: Arc<dyn Backend>,
    name: String,
    stamp: exact_data::secrets::Stamp,
    state: Mutex<LeaseFlags>,
    _permit: Permit,
}

#[derive(Default)]
struct LeaseFlags {
    finished: bool,
    failed: bool,
}

impl SessionLease {
    fn usable(flags: &LeaseFlags) -> Result<(), String> {
        if flags.finished {
            Err("secret transaction already finished".into())
        } else if flags.failed {
            Err("secret transaction failed".into())
        } else {
            Ok(())
        }
    }
}

impl SecretLease for SessionLease {
    fn read(&self) -> Result<Option<String>, String> {
        let flags = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::usable(&flags)?;
        self.backend.read(&self.name)
    }

    fn begin_effect(&self) -> Result<(), String> {
        let flags = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::usable(&flags)
    }

    fn write(&self, value: Option<&str>) -> Result<(), String> {
        let mut flags = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::usable(&flags)?;
        let res = self.namespace.write(&self.name, &self.stamp, || {
            self.backend.write(&self.name, value)
        });
        if res.is_err() {
            flags.failed = true;
        }
        res
    }

    fn finish(&self) -> Result<(), String> {
        let mut flags = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::usable(&flags)?;
        flags.finished = true;
        Ok(())
    }
}

/// Session-owned secret lease coordinator with an isolated 256-lease queue and clean teardown.
pub struct SessionSecretBroker {
    namespace: Namespace,
    backend: Arc<dyn Backend>,
    inner: Arc<Inner>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl SessionSecretBroker {
    pub fn new(namespace: Namespace, backend: Arc<dyn Backend>) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(QueueState {
                jobs: Vec::new(),
                active: 0,
                closed: false,
            }),
            wake: Condvar::new(),
        });
        let worker_inner = Arc::clone(&inner);
        let worker = std::thread::Builder::new()
            .name("exact-session-secrets".into())
            .spawn(move || run_loop(worker_inner))
            .expect("session secret broker thread starts");
        Self {
            namespace,
            backend,
            inner,
            worker: Mutex::new(Some(worker)),
        }
    }
}

impl Drop for SessionSecretBroker {
    fn drop(&mut self) {
        {
            let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            st.closed = true;
            st.jobs.clear();
        }
        self.inner.wake.notify_all();
        if let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

impl SharedSecrets for SessionSecretBroker {
    fn acquire(&self, name: &str, wake: Arc<dyn Fn() + Send + Sync>) -> Box<dyn SecretWait> {
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed {
            waiting.lock().unwrap_or_else(|e| e.into_inner()).result =
                Some(Err("session secret broker closed".into()));
            drop(st);
            wake();
        } else if st.active >= MAX_LEASES_PER_SESSION {
            waiting.lock().unwrap_or_else(|e| e.into_inner()).result =
                Some(Err("too many shared secret transactions".into()));
            drop(st);
            wake();
        } else {
            st.active += 1;
            st.jobs.push(Job {
                namespace: self.namespace.clone(),
                backend: Arc::clone(&self.backend),
                name: name.into(),
                wait: Arc::clone(&waiting),
                wake,
                permit: Permit(Arc::clone(&self.inner)),
            });
            self.inner.wake.notify_one();
        }
        Box::new(Wait {
            inner: Arc::clone(&self.inner),
            waiting,
        })
    }
}

fn run_loop(inner: Arc<Inner>) {
    loop {
        let jobs = {
            let mut st = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            while st.jobs.is_empty() && !st.closed {
                st = inner.wake.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.closed {
                return;
            }
            std::mem::take(&mut st.jobs)
        };
        for job in jobs {
            if job.wait.lock().unwrap_or_else(|e| e.into_inner()).cancelled {
                continue;
            }
            let stamp = job.namespace.stamp(&job.name);
            let lease: Arc<dyn SecretLease> = Arc::new(SessionLease {
                namespace: job.namespace,
                backend: job.backend,
                name: job.name,
                stamp,
                state: Mutex::new(LeaseFlags::default()),
                _permit: job.permit,
            });
            let mut wait = job.wait.lock().unwrap_or_else(|e| e.into_inner());
            if wait.cancelled {
                drop(wait);
                drop(lease);
            } else {
                wait.result = Some(Ok(lease));
                drop(wait);
                (job.wake)();
            }
        }
        let st = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.closed && !st.jobs.is_empty() {
            let _ = inner.wake.wait_timeout(st, Duration::from_millis(20));
        }
    }
}
