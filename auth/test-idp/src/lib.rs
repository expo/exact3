#![forbid(unsafe_code)]

//! Loopback development identity provider for native OAuth tests.

mod protocol;
mod wire;

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Copy, Default)]
pub struct FaultConfig {
    pub wrong_state: bool,
    pub wrong_iss: bool,
    pub access_denied: bool,
    pub http_500_token: bool,
    pub malformed_token_json: bool,
    pub expired_token: bool,
    pub token_in_subject: bool,
    /// The bearer endpoint answers 401 whatever bearer it is sent.
    pub reject_bearer: bool,
    /// The token endpoint answers every grant with this status line and an `invalid_grant`
    /// body, deciding and spending nothing; a `302` line redirects instead.
    pub token_status: Option<&'static str>,
    /// With `token_status`, the body it answers instead of the `invalid_grant` object.
    pub token_body: Option<&'static str>,
}

/// One request the provider answered, in the order it answered them: its method, its path
/// without the query, and the status code of its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    pub method: String,
    pub path: String,
    pub status: u16,
}

#[derive(Default)]
pub struct IdpConfig {
    /// Additional accounts selectable through the authorization query.
    pub accounts: Vec<String>,
    pub default_account: Option<String>,
    pub faults: FaultConfig,
    /// Native callback schemes. An empty list selects the Notes scheme.
    pub allowed_callback_schemes: Vec<String>,
    /// Authorization code lifetime. The default is 60 seconds.
    pub code_ttl: Option<Duration>,
    /// Access token lifetime, in whole seconds. The default is one hour.
    pub access_ttl: Option<Duration>,
}

/// Refresh answers held back from their clients until released. The provider has already
/// rotated the refresh token when it holds the answer.
#[derive(Default)]
struct Hold {
    state: Mutex<Held>,
    moved: Condvar,
}

#[derive(Default)]
struct Held {
    armed: bool,
    waiting: usize,
    /// How many releases there were: an answer held before the next one goes then.
    releases: u64,
}

impl Hold {
    fn state(&self) -> MutexGuard<'_, Held> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether this refresh answer is held, and until which release: one arming holds one
    /// answer.
    fn take(&self) -> Option<u64> {
        let mut state = self.state();
        let armed = std::mem::take(&mut state.armed);
        if armed {
            state.waiting += 1;
            self.moved.notify_all();
        }
        armed.then_some(state.releases)
    }

    fn wait_released(&self, after: u64) {
        let mut state = self.state();
        while state.releases == after {
            state = self.moved.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.waiting -= 1;
    }
}

pub struct TestIdp {
    addr: SocketAddr,
    issuer: String,
    faults: Arc<Mutex<Option<FaultConfig>>>,
    provider: Arc<Mutex<protocol::Provider>>,
    hold: Arc<Hold>,
    held: Arc<Mutex<Vec<JoinHandle<()>>>>,
    worker: Option<JoinHandle<()>>,
}

impl TestIdp {
    pub fn spawn(config: IdpConfig) -> io::Result<Self> {
        Self::listen(0, config)
    }

    pub fn listen(port: u16, config: IdpConfig) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let addr = listener.local_addr()?;
        let issuer = format!("http://{addr}");
        let faults = Arc::new(Mutex::new(Some(config.faults)));
        let provider = protocol::Provider::new(config, issuer.clone())?;
        let provider = Arc::new(Mutex::new(provider));
        let hold = Arc::new(Hold::default());
        let held: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let worker_faults = Arc::clone(&faults);
        let (serving, holding, holders) = (provider.clone(), hold.clone(), Arc::clone(&held));
        let worker = thread::Builder::new().spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                let Some(current_faults) = *worker_faults.lock().expect("fixture faults") else {
                    break;
                };
                let Some(request) = wire::read(&stream) else {
                    continue;
                };
                let refresh = request.as_ref().is_some_and(protocol::is_refresh);
                let response = match request {
                    Some(request) => lock(&serving).respond(request, current_faults),
                    None => wire::bad_request(),
                };
                let Some(after) = refresh.then(|| holding.take()).flatten() else {
                    wire::write(stream, response);
                    continue;
                };
                let hold = holding.clone();
                let holder = thread::spawn(move || {
                    hold.wait_released(after);
                    wire::write(stream, response);
                });
                lock(&holders).push(holder);
            }
        })?;
        Ok(Self {
            addr,
            issuer,
            faults,
            provider,
            hold,
            held,
            worker: Some(worker),
        })
    }

    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    pub fn set_faults(&self, faults: FaultConfig) {
        *self.faults.lock().expect("fixture faults") = Some(faults);
    }

    /// How many `refresh_token` grants the token endpoint was asked for, accepted or not.
    pub fn refreshes(&self) -> u64 {
        lock(&self.provider).refreshes()
    }

    /// Every request answered so far but the fixture log's, in the order they were answered.
    pub fn served(&self) -> Vec<Served> {
        lock(&self.provider).served().to_vec()
    }

    /// Every access token issued so far answers 401 from now on.
    pub fn expire_access(&self) {
        lock(&self.provider).expire_access();
    }

    /// Every refresh token issued so far answers `invalid_grant` from now on.
    pub fn revoke_refresh(&self) {
        lock(&self.provider).revoke_refresh();
    }

    /// Hold the next refresh grant's answer until [`Self::release_refresh`]: the grant is
    /// decided, and a refresh token rotated, before the answer is held.
    pub fn hold_refresh(&self) {
        self.hold.state().armed = true;
    }

    /// Wait until a refresh answer is held, for at most `bound`; whether one is.
    pub fn wait_refresh_held(&self, bound: Duration) -> bool {
        let state = self.hold.state();
        let (state, _) = self
            .hold
            .moved
            .wait_timeout_while(state, bound, |state| state.waiting == 0)
            .unwrap_or_else(|e| e.into_inner());
        state.waiting > 0
    }

    /// Send every held refresh answer.
    pub fn release_refresh(&self) {
        self.hold.state().releases += 1;
        self.hold.moved.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Drop for TestIdp {
    fn drop(&mut self) {
        *self.faults.lock().expect("fixture faults") = None;
        let _ = TcpStream::connect(self.addr);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.release_refresh();
        for holder in lock(&self.held).drain(..) {
            let _ = holder.join();
        }
    }
}
