use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
};

use crate::Exchange;

/// One thread that carries exchanges for a host whose own thread must not wait on a socket.
///
/// Dropping the sender closes the request channel and joins the thread. An
/// accepted exchange finishes first, within its own time limits, and calls
/// `done` before drop returns. No `done` calls occur after drop returns.
pub struct Sender {
    requests: Option<mpsc::Sender<Vec<u8>>>,
    worker: Option<JoinHandle<()>>,
    busy: Arc<AtomicBool>,
}

impl Sender {
    /// Start the thread `exact.sync.send`. It calls `done` with each exchange's result.
    pub fn start<X>(
        mut exchange: X,
        mut done: impl FnMut(Result<Vec<u8>, X::Error>) + Send + 'static,
    ) -> io::Result<Self>
    where
        X: Exchange + Send + 'static,
    {
        let (requests, incoming) = mpsc::channel::<Vec<u8>>();
        let busy = Arc::new(AtomicBool::new(false));
        let exchanging = Arc::clone(&busy);
        let worker = thread::Builder::new()
            .name("exact.sync.send".into())
            .spawn(move || {
                while let Ok(request) = incoming.recv() {
                    let result = exchange.exchange(&request);
                    // The exchange is finished when its result can wake the host.
                    exchanging.store(false, Ordering::Relaxed);
                    done(result);
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            worker: Some(worker),
            busy,
        })
    }

    /// Hand one request to the thread. While one is out, a second is given back.
    /// The next request can be handed over as soon as the completion runs.
    pub fn send(&self, request: Vec<u8>) -> Result<(), Vec<u8>> {
        if self.busy.swap(true, Ordering::Relaxed) {
            return Err(request);
        }
        self.requests
            .as_ref()
            .expect("sender owns the request channel")
            .send(request)
            .map_err(|error| error.0)
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
