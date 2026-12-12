//! Off-main app work for native Mac windows (LLP 1252, P2, P14).
//! Only owned requests cross the thread boundary. Session pointers stay on the caller's thread.
use crate::{CoreEngine, Session};
use exact_engine_api::{Call, CallFailure, CallFailureKind, Calls, Engine, Reply};
use std::{
    ffi::{c_char, c_void, CStr},
    slice,
    sync::mpsc,
    thread,
};

#[cfg(exact_mac_store)]
mod app_store {
    include!(env!("EXACT_MAC_STORE"));
}

type Ticket = <CoreEngine as Engine>::Capability;
type Batch = Vec<Call<Ticket>>;
type Answers = Vec<(Ticket, Reply)>;
type Callback = unsafe extern "C" fn(*mut c_void);
type Notify = unsafe extern "C" fn(*mut c_void, bool);

struct Wake {
    context: *mut c_void,
    notify: Notify,
    release: Callback,
}

// Swift hands over a retained callback box. It can only post to the main queue.
unsafe impl Send for Wake {}
impl Wake {
    fn post(&self, refused: bool) {
        unsafe { (self.notify)(self.context, refused) }
    }
}
impl Drop for Wake {
    fn drop(&mut self) {
        unsafe { (self.release)(self.context) }
    }
}

struct Runtime {
    #[cfg(exact_mac_store)]
    store: Result<app_store::Store, String>,
    #[cfg(feature = "ibex-carrier")]
    ibex: Result<crate::ibex_carrier::AppleIbexCarrier, String>,
}

impl Runtime {
    fn open(plan: &[u8], bytecode: Vec<u8>, library: String) -> Self {
        #[cfg(not(exact_mac_store))]
        drop(library);
        #[cfg(not(feature = "ibex-carrier"))]
        let _ = (plan, bytecode);
        Self {
            #[cfg(feature = "ibex-carrier")]
            ibex: crate::ibex_carrier::AppleIbexCarrier::open(
                plan,
                bytecode,
                exact_js_api::EngineConfig::default(),
            ),
            #[cfg(exact_mac_store)]
            store: app_store::Store::open(library.into()),
        }
    }

    fn unavailable(message: &str) -> Reply {
        Reply::Called(Err(CallFailure {
            kind: CallFailureKind::Unavailable,
            message: message.to_owned(),
        }))
    }

    #[cfg(exact_mac_store)]
    fn discard(&mut self) -> bool {
        use exact_plan::Value;
        let args = Value::list(vec![]).to_bytes();
        let Reply::Called(Ok(bytes)) = self.call("discardDraft", &args) else {
            return false;
        };
        Value::from_bytes(&bytes).ok() == Some(Value::Bool(true))
    }

    fn call(&mut self, name: &str, args: &[u8]) -> Reply {
        // The compiled archive fixes which calls may reach local storage. A JavaScript
        // exception must never cause a request to fall through to the other provider.
        #[cfg(exact_mac_store)]
        if !cfg!(feature = "ibex-carrier")
            || env!("EXACT_MAC_STORE_SOURCES").lines().any(|n| n == name)
        {
            return match &mut self.store {
                Ok(store) => store.call(name, args),
                Err(error) => Self::unavailable(error),
            };
        }
        #[cfg(feature = "ibex-carrier")]
        {
            match &mut self.ibex {
                Ok(ibex) => ibex.call(name, args),
                Err(error) => Self::unavailable(error),
            }
        }
        #[cfg(not(feature = "ibex-carrier"))]
        unreachable!()
    }
}

enum Request {
    Calls(Batch),
    #[cfg(exact_mac_store)]
    Discard(Wake),
}

struct Worker {
    requests: mpsc::Sender<Request>,
    replies: mpsc::Receiver<Answers>,
    busy: bool,
}

impl Worker {
    fn start(
        plan: Vec<u8>,
        bytecode: Vec<u8>,
        library: String,
        wake: Wake,
    ) -> Result<Self, String> {
        let (requests, receive) = mpsc::channel();
        let (send, replies) = mpsc::channel();
        thread::Builder::new()
            .name("exact.mac.calls".into())
            .spawn(move || {
                let mut runtime = Runtime::open(&plan, bytecode, library);
                drop(plan);
                #[cfg(feature = "ibex-carrier")]
                if runtime.ibex.is_err() {
                    wake.post(true);
                }
                for request in receive {
                    let batch = match request {
                        Request::Calls(batch) => batch,
                        #[cfg(exact_mac_store)]
                        Request::Discard(done) => {
                            done.post(!runtime.discard());
                            continue;
                        }
                    };
                    let answers = batch
                        .into_iter()
                        .map(|call| {
                            let result = runtime.call(&call.source, &call.args);
                            (call.capability, result)
                        })
                        .collect();
                    if send.send(answers).is_err() {
                        break;
                    }
                    wake.post(false);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            requests,
            replies,
            busy: false,
        })
    }

    fn exchange(
        &mut self,
        next: impl FnOnce(Answers) -> Result<Batch, String>,
    ) -> Result<(), String> {
        let mut answers = Vec::new();
        if self.busy {
            answers = match self.replies.try_recv() {
                Ok(replies) => replies,
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Mac app worker stopped".into())
                }
            };
            self.busy = false;
        }
        let calls = next(answers)?;
        if !calls.is_empty() {
            self.requests
                .send(Request::Calls(calls))
                .map_err(|_| "Mac app worker closed")?;
            self.busy = true;
        }
        Ok(())
    }

    fn pump(&mut self, session: &mut Session) -> Result<(), String> {
        self.exchange(|answers| {
            for (ticket, reply) in answers {
                // Only the engine can decide whether a reply still applies after navigation.
                let settle = session.settler();
                let loaded = session.engine()?;
                let before = loaded.engine.next_turn_index();
                let _ = loaded.engine.deliver(&ticket, reply);
                if before != loaded.engine.next_turn_index() {
                    settle(loaded);
                }
            }
            Ok(session.engine()?.engine.take_calls())
        })
    }
}

/// Exchange owned application calls. Only the engine thread can redeem the answers.
///
/// # Safety
/// The live call worker belongs to this window and is exclusively borrowed on main.
#[doc(hidden)]
pub unsafe fn exchange_worker_calls(
    raw: *mut c_void,
    next: impl FnOnce(Answers) -> Result<Batch, String>,
) -> Result<(), String> {
    raw.cast::<Worker>()
        .as_mut()
        .ok_or("missing app worker")?
        .exchange(next)
}

/// # Safety
/// The plan and optional bytecode buffers are readable for their lengths. library is null
/// or a UTF-8 C string, copied before returning. The callback box is transferred
/// even on failure. Both callbacks must be callable on the worker until release.
#[no_mangle]
pub unsafe extern "C" fn exact_mac_calls_start(
    plan: *const u8,
    plan_len: usize,
    input: *const u8,
    input_len: usize,
    library: *const c_char,
    context: *mut c_void,
    notify: Notify,
    release: Callback,
) -> *mut c_void {
    let wake = Wake {
        context,
        notify,
        release,
    };
    if plan.is_null()
        || plan_len == 0
        || (input_len != 0 && input.is_null())
        || cfg!(feature = "ibex-carrier") != (input_len > 0)
        || cfg!(exact_mac_store) != !library.is_null()
    {
        return std::ptr::null_mut();
    }
    let library = if library.is_null() {
        String::new()
    } else {
        match CStr::from_ptr(library).to_str() {
            Ok(s) if !s.is_empty() => s.to_owned(),
            _ => return std::ptr::null_mut(),
        }
    };
    let plan = slice::from_raw_parts(plan, plan_len).to_vec();
    let input = if input_len == 0 {
        Vec::new()
    } else {
        slice::from_raw_parts(input, input_len).to_vec()
    };
    Worker::start(plan, input, library, wake).map_or(std::ptr::null_mut(), |worker| {
        Box::into_raw(Box::new(worker)).cast()
    })
}

/// # Safety
/// The live, exclusive session and worker belong to the same window. Call only on main.
#[no_mangle]
pub unsafe extern "C" fn exact_mac_calls_pump(raw: *mut c_void, session: *mut c_void) -> bool {
    let (Some(worker), Some(session)) = (
        raw.cast::<Worker>().as_mut(),
        session.cast::<Session>().as_mut(),
    ) else {
        return false;
    };
    worker.pump(session).is_ok()
}

/// # Safety
/// Only the owning window may inspect the live worker on the main thread.
#[no_mangle]
pub unsafe extern "C" fn exact_mac_calls_idle(raw: *mut c_void) -> bool {
    raw.cast::<Worker>()
        .as_ref()
        .is_some_and(|worker| !worker.busy)
}

/// An acknowledged discard is never queued behind a save already publishing.
/// # Safety
/// Only the owning window may call this after the user confirms discard. As with
/// start, the worker owns the callback box even if it cannot take the request.
#[cfg(exact_mac_store)]
#[no_mangle]
pub unsafe extern "C" fn exact_mac_calls_discard(
    raw: *mut c_void,
    context: *mut c_void,
    notify: Notify,
    release: Callback,
) {
    let reply = Wake {
        context,
        notify,
        release,
    };
    let Some(worker) = raw.cast::<Worker>().as_mut() else {
        return;
    };
    if !worker.busy
        && env!("EXACT_MAC_STORE_SOURCES")
            .lines()
            .any(|name| name == "discardDraft")
    {
        let _ = worker.requests.send(Request::Discard(reply));
    }
}

/// # Safety
/// Transfer a worker returned by start exactly once. A running call owns no session reference.
#[no_mangle]
pub unsafe extern "C" fn exact_mac_calls_close(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<Worker>()));
    }
}
