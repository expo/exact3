#![forbid(unsafe_code)]
//! The product's host for an app data module (LLP 1189 §5.12): the platform
//! operations its globals call (256 to 263), each answered by the runner's
//! own machinery. A fetch is the runner's [`Request`] under the line of the
//! app's grants that admits it; a socket is a two-way socket stream; a timer
//! is a continuation the runner keeps back until its clock reaches it; a
//! `console` line joins the source's logs. Nothing here names an engine: a
//! realm reaches the host through [`Host`], and [`ModuleTurns`] drives a
//! realm and its host a turn at a time. Only a product whose plan has a data
//! module depends on this crate.

mod turns;
pub use turns::ModuleTurns;

use exact_js_vm_api::platform::Operation;
use exact_js_vm_api::{Completion, Host, HostArg, HostValue, RequestId};
use exact_runner::request::{MODULE_BODY_BYTES, MODULE_FRAME_BYTES, MODULE_LINE_BYTES};
use exact_runner::{Outcome, Request, SocketOp, JOURNAL_RING};
use std::collections::{BTreeMap, VecDeque};

/// What the host hands the runner, in the order it made it.
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    /// Run `request`; what comes back arrives under `token`
    /// ([`ModuleHost::arrived`]). The request carries `token` as its
    /// [`Request::fetch`], so the runner cancels it by that ticket.
    Run { token: u64, request: Request },
    /// Stage `op` on the socket stream `token` opened.
    Send { token: u64, op: SocketOp },
    /// Cancel `token`'s request as an app's abort cancels one
    /// (`DataSource::take_aborted`): a cleared timer, a stream whose frame
    /// was refused, a retired realm's work.
    Cancel { token: u64 },
}

/// What a reply may copy into the heap, and how much of the `console` the
/// host holds between takes (H4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// A fetch's response body, in bytes.
    pub body: usize,
    /// A socket's text frame, in bytes.
    pub frame: usize,
    /// A `console` line, in bytes.
    pub line: usize,
    /// `console` lines held between takes.
    pub lines: usize,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            body: MODULE_BODY_BYTES,
            frame: MODULE_FRAME_BYTES,
            line: MODULE_LINE_BYTES,
            lines: JOURNAL_RING,
        }
    }
}

/// How an operation is called: posted, answered later by a completion, or
/// answered in the turn.
#[derive(Clone, Copy)]
enum Call {
    Posted(fn(&mut ModuleHost, RequestId, &[HostArg]) -> Result<(), String>),
    Sync(fn(&mut ModuleHost, &[HostArg]) -> Result<HostValue, String>),
}

/// Every operation the host answers: one row and one arm each (H3).
const OPERATIONS: [(Operation, Call); 8] = [
    (
        Operation::ConsoleWrite,
        Call::Sync(ModuleHost::unanswered_now),
    ),
    (Operation::Fetch, Call::Posted(ModuleHost::unanswered)),
    (
        Operation::TimerSchedule,
        Call::Posted(ModuleHost::unanswered),
    ),
    (
        Operation::TimerCancel,
        Call::Sync(ModuleHost::unanswered_now),
    ),
    (Operation::SocketOpen, Call::Posted(ModuleHost::unanswered)),
    (
        Operation::SocketSend,
        Call::Sync(ModuleHost::unanswered_now),
    ),
    (Operation::SocketClose, Call::Posted(ModuleHost::unanswered)),
    (
        Operation::SocketReceive,
        Call::Posted(ModuleHost::unanswered),
    ),
];

/// Whether the host answers operation `op`, and whether it is posted.
pub fn answers(op: u32) -> Option<bool> {
    let row = OPERATIONS.iter().find(|(o, _)| *o as u32 == op)?;
    Some(matches!(row.1, Call::Posted(_)))
}

/// The host of one data module's realm.
#[derive(Clone, Debug)]
pub struct ModuleHost {
    grants: String,
    bounds: Bounds,
    now: i64,
    ready: BTreeMap<(i64, u64), (RequestId, Completion)>,
    taken: u64,
    work: Vec<Work>,
    logs: VecDeque<String>,
}

impl ModuleHost {
    /// A host for a module of an app that holds `grants`: the module's
    /// lines with each declared source's beside them, as the runner reports
    /// them.
    pub fn new(grants: &str, bounds: Bounds) -> Self {
        Self {
            grants: grants.into(),
            bounds,
            now: 0,
            ready: BTreeMap::new(),
            taken: 0,
            work: Vec::new(),
            logs: VecDeque::new(),
        }
    }

    /// The time the turn about to run reads: `now`, never less than the
    /// time the last turn read (H2).
    pub fn clock(&mut self, now: i64) -> i64 {
        self.now = self.now.max(now);
        self.now
    }

    /// The work made since the last take, in order.
    pub fn take_work(&mut self) -> Vec<Work> {
        std::mem::take(&mut self.work)
    }

    /// The `console` lines written since the last take, each marked with
    /// its method, for `DataSource::take_logs`.
    pub fn take_logs(&mut self) -> Vec<String> {
        self.logs.drain(..).collect()
    }

    /// What the runner brought back for `token`, at its clock's `now`.
    pub fn arrived(&mut self, now: i64, token: u64, outcome: Outcome) -> Result<(), String> {
        let _ = (now, outcome, &self.grants, self.bounds);
        Err(format!("no request {token} is held"))
    }

    /// The next completion to deliver, with the time its turn reads: the
    /// earliest by time, then by the order the host took it.
    pub fn next(&mut self) -> Option<(i64, RequestId, Completion)> {
        let ((time, _), (request, completion)) = self.ready.pop_first()?;
        Some((time, request, completion))
    }

    /// The completion `next` would give, without taking it.
    pub fn peek(&self) -> Option<(i64, RequestId)> {
        let ((time, _), (request, _)) = self.ready.first_key_value()?;
        Some((*time, *request))
    }

    /// The tokens the host holds with the runner.
    pub fn outstanding(&self) -> Vec<u64> {
        Vec::new()
    }

    /// The realm retired (H5).
    pub fn retire(&mut self) {}

    fn complete(&mut self, time: i64, request: RequestId, completion: Completion) {
        self.taken += 1;
        self.ready.insert((time, self.taken), (request, completion));
    }

    fn unanswered(&mut self, _: RequestId, _: &[HostArg]) -> Result<(), String> {
        Err("not answered yet".into())
    }

    fn unanswered_now(&mut self, _: &[HostArg]) -> Result<HostValue, String> {
        Err("not answered yet".into())
    }
}

/// An operation the host does not answer, by its number.
fn unknown(op: u32) -> String {
    format!("unknown host operation {op}")
}

impl Host for ModuleHost {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>) {
        let answer = match OPERATIONS.iter().find(|(o, _)| *o as u32 == op) {
            Some((_, Call::Posted(arm))) => arm(self, request, &args),
            Some((_, Call::Sync(_))) => Err(format!("host operation {op} is not posted")),
            None => Err(unknown(op)),
        };
        if let Err(message) = answer {
            let code = "Refused".into();
            self.complete(self.now, request, Completion::Err { code, message });
        }
    }

    fn call_sync(&mut self, op: u32, args: Vec<HostArg>) -> Result<HostValue, String> {
        match OPERATIONS.iter().find(|(o, _)| *o as u32 == op) {
            Some((_, Call::Sync(arm))) => arm(self, &args),
            Some((_, Call::Posted(_))) => Err(format!("host operation {op} is posted")),
            None => Err(unknown(op)),
        }
    }
}
