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

mod arms;
mod turns;
pub use turns::{Clocked, ModuleTurns};

use exact_js_vm_api::platform::Operation;
use exact_js_vm_api::{Completion, Host, HostArg, HostValue, RequestId};
use exact_runner::request::{MODULE_BODY_BYTES, MODULE_FRAME_BYTES, MODULE_LINE_BYTES};
use exact_runner::{ModuleIdentity, Outcome, Request, SocketOp, JOURNAL_RING};
use std::collections::{BTreeMap, VecDeque};

/// What the host hands the runner, in the order it made it.
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    /// Run `request`; what comes back arrives under `token`
    /// ([`ModuleHost::arrived`]). The request carries `token` as its
    /// [`Request::fetch`] and a generation of its own as its
    /// [`Request::module`], which the host retires to cancel it.
    Run { token: u64, request: Request },
    /// Stage `op` on the socket stream `token` opened.
    Send { token: u64, op: SocketOp },
    /// Cancel `token`'s request: a cleared timer, a stopped stream, a
    /// retired realm's work. The host retired the request's own generation
    /// as it made this, so at the runner's next `Runner::collect_aborts` the
    /// runner answers the request refused, drops a continuation it keeps
    /// back and has the host abort a stream's transport
    /// (`Runner::take_explicit_aborts`), as it does for any request of a
    /// retired module generation. An app's abort (`DataSource::take_aborted`)
    /// names neither a continuation nor a stream.
    Cancel { token: u64 },
}

/// The most response headers a reply may bring, or request headers a fetch
/// may send.
pub const HEADERS: usize = 256;

/// The most bytes of names and values those headers may have together.
pub const HEADER_BYTES: usize = 64 << 10;

/// The most bytes of text frames the host holds for one socket between the
/// turns that take them: four of the largest frame.
pub const QUEUED_BYTES: usize = 4 * MODULE_FRAME_BYTES;

/// The most requests, timers and sockets a realm holds with the runner.
pub const HELD: usize = 1024;

/// The most bytes a module stages on one socket between takes: the 1 MiB
/// socket buffer the runner allows a call (`runner/src/store/socket.rs`).
pub const STAGED_BYTES: usize = 1 << 20;

/// The longest close reason, in UTF-8 bytes, as a browser and the runner
/// take one.
pub const CLOSE_REASON_BYTES: usize = 123;

/// What the host copies into the heap or holds for a realm, each checked
/// before anything of that size is allocated (H4). A host may narrow them,
/// never widen them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// A fetch's response body, in bytes.
    pub body: usize,
    /// A socket's text frame, in or out, in bytes.
    pub frame: usize,
    /// A `console` line with its mark, in bytes.
    pub line: usize,
    /// `console` lines held between takes.
    pub lines: usize,
    /// A response's or request's headers.
    pub headers: usize,
    /// Their names' and values' bytes together.
    pub header_bytes: usize,
    /// The bytes of frames held for one socket between turns.
    pub queued: usize,
    /// The requests, timers and sockets held with the runner.
    pub held: usize,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            body: MODULE_BODY_BYTES,
            frame: MODULE_FRAME_BYTES,
            line: MODULE_LINE_BYTES,
            lines: JOURNAL_RING,
            headers: HEADERS,
            header_bytes: HEADER_BYTES,
            queued: QUEUED_BYTES,
            held: HELD,
        }
    }
}

impl Bounds {
    /// Whether every bound is at most the stated one.
    fn within(&self, stated: &Bounds) -> bool {
        let pairs = [
            (self.body, stated.body),
            (self.frame, stated.frame),
            (self.line, stated.line),
            (self.lines, stated.lines),
            (self.headers, stated.headers),
            (self.header_bytes, stated.header_bytes),
            (self.queued, stated.queued),
            (self.held, stated.held),
        ];
        pairs.iter().all(|(bound, stated)| bound <= stated)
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
    (Operation::ConsoleWrite, Call::Sync(ModuleHost::console)),
    (Operation::Fetch, Call::Posted(ModuleHost::fetch)),
    (Operation::TimerSchedule, Call::Posted(ModuleHost::schedule)),
    (Operation::TimerCancel, Call::Sync(ModuleHost::cancel)),
    (Operation::SocketOpen, Call::Posted(ModuleHost::open)),
    (Operation::SocketSend, Call::Sync(ModuleHost::send)),
    (Operation::SocketClose, Call::Posted(ModuleHost::close)),
    (Operation::SocketReceive, Call::Posted(ModuleHost::receive)),
];

/// Whether the host answers operation `op`, and whether it is posted.
pub fn answers(op: u32) -> Option<bool> {
    let row = OPERATIONS.iter().find(|(o, _)| *o as u32 == op)?;
    Some(matches!(row.1, Call::Posted(_)))
}

/// What the host holds with the runner, by token.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    /// A fetch, answered by its response.
    Fetch(RequestId),
    /// A timer's continuation: the timer, its request, its due time and the
    /// order it was set in.
    Timer {
        id: u64,
        request: RequestId,
        due: i64,
        order: u64,
    },
    /// A socket's stream, by the socket's identity.
    Socket(u64),
}

/// A completion ready to deliver.
#[derive(Clone, Debug, PartialEq)]
struct Ready {
    request: RequestId,
    completion: Completion,
    /// The timer it fires, which `clearTimeout` may still cancel.
    timer: Option<u64>,
    /// The socket whose frame it carries, and the frame's bytes, which the
    /// host holds for that socket until it is delivered.
    frame: Option<(u64, usize)>,
}

/// What a socket's stream brought that no receive has taken yet.
#[derive(Clone, Debug, PartialEq)]
enum Frame {
    Text(String),
    Refused(String),
    /// The server closed it: its code, reason and whether cleanly.
    Closed(u16, String, bool),
    End,
}

/// How a socket's stream ended.
enum Ended {
    /// The server or the transport closed it.
    Closed(u16, String, bool),
    /// The executor failed it.
    Failed(exact_runner::FailureKind, String),
    /// The host stopped it.
    Stopped,
}

/// One socket: its stream's token, its requests waiting for the stream, and
/// its frames.
#[derive(Clone, Debug, PartialEq)]
struct Socket {
    token: u64,
    open: Option<RequestId>,
    close: Option<RequestId>,
    receive: Option<RequestId>,
    /// What its stream brought that no receive has taken, each with the
    /// time it arrived.
    frames: VecDeque<(i64, Frame)>,
    /// The bytes of its text frames the host holds: waiting, or ready.
    holding: usize,
    /// The bytes staged on it since the last take of the work.
    staged: usize,
}

/// A request's own generation with the runner ([`Request::module`]): one a
/// token, retired to cancel that request alone.
#[derive(Clone, Default)]
struct Run(ModuleIdentity);

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Run")
    }
}

/// The host of one data module's realm.
#[derive(Clone, Debug)]
pub struct ModuleHost {
    grants: String,
    bounds: Bounds,
    now: i64,
    /// The order the host takes things in: posts and arrivals.
    taken: u64,
    /// The realm's generation, the high half of each token.
    generation: u32,
    /// The tokens made, the low half of the next.
    tokens: u64,
    held: BTreeMap<u64, Held>,
    /// Each token's generation with the runner, until its request ends.
    runs: BTreeMap<u64, Run>,
    /// The identity the module gave each timer and socket, by token, while
    /// it is held or its work is the last taken.
    named: BTreeMap<u64, u64>,
    /// Each timer held with the runner, by its identity: its token.
    timers: BTreeMap<u64, u64>,
    sockets: BTreeMap<u64, Socket>,
    ready: BTreeMap<(i64, u64), Ready>,
    work: Vec<Work>,
    logs: VecDeque<String>,
    retired: bool,
}

impl ModuleHost {
    /// A host for a module of an app that holds `grants`: the module's
    /// lines with each declared source's beside them, as the runner reports
    /// them. A set with a line that does not parse admits nothing, as the
    /// executor reads it, so no host is made for it. `generation` is the
    /// realm's, which its owner allocates, one for each realm it opens: each
    /// token the host makes carries it, so a retired realm's late reply
    /// names no request of the next.
    pub fn new(grants: &str, bounds: Bounds, generation: u32) -> Result<Self, String> {
        exact_runner::grants::parse(grants).map_err(|e| exact_runner::grants::refusal(&e))?;
        if !bounds.within(&Bounds::default()) {
            return Err(format!("{bounds:?} passes the stated bounds"));
        }
        Ok(Self {
            grants: grants.into(),
            bounds,
            now: 0,
            taken: 0,
            generation,
            tokens: 0,
            held: BTreeMap::new(),
            runs: BTreeMap::new(),
            named: BTreeMap::new(),
            timers: BTreeMap::new(),
            sockets: BTreeMap::new(),
            ready: BTreeMap::new(),
            work: Vec::new(),
            logs: VecDeque::new(),
            retired: false,
        })
    }

    /// The time the turn about to run reads: `now`, never less than the
    /// time the last turn read (H2).
    pub fn clock(&mut self, now: i64) -> i64 {
        self.now = self.now.max(now);
        self.now
    }

    /// The work made since the last take, in order.
    pub fn take_work(&mut self) -> Vec<Work> {
        for socket in self.sockets.values_mut() {
            socket.staged = 0;
        }
        let work = std::mem::take(&mut self.work);
        let taken = |token: &u64| {
            (work.iter()).any(|w| matches!(w, Work::Run { token: t, .. } if t == token))
        };
        self.named
            .retain(|token, _| self.held.contains_key(token) || taken(token));
        work
    }

    /// The `console` lines written since the last take, each marked with
    /// its method, for `DataSource::take_logs`.
    pub fn take_logs(&mut self) -> Vec<String> {
        self.logs.drain(..).collect()
    }

    /// What the runner brought back for `token`, at its clock's `now`. An
    /// outcome for a token the host does not hold is refused, naming it.
    pub fn arrived(&mut self, now: i64, token: u64, outcome: Outcome) -> Result<(), String> {
        if self.retired {
            return Err(format!("request {token} was a retired realm's"));
        }
        if token >> 32 != u64::from(self.generation) {
            let (theirs, ours) = (token >> 32, self.generation);
            return Err(format!(
                "request {token} is generation {theirs}'s, not this realm's ({ours})"
            ));
        }
        match self.held.get(&token).cloned() {
            None => Err(format!("no request {token} is held")),
            Some(Held::Fetch(request)) => {
                self.settled(token);
                let completion = self.reply(outcome);
                self.complete(now, request, completion);
                Ok(())
            }
            Some(Held::Timer {
                id,
                request,
                due,
                order,
            }) => {
                self.settled(token);
                self.timers.remove(&id);
                let completion = match outcome {
                    Outcome::Failed { kind, message } => failed(kind, message),
                    _ => Completion::Ok(HostValue::Bool(true)),
                };
                let ready = Ready {
                    request,
                    completion,
                    timer: Some(id),
                    frame: None,
                };
                self.ready.insert((due, order), ready);
                Ok(())
            }
            Some(Held::Socket(id)) => {
                self.streamed(now, id, outcome);
                Ok(())
            }
        }
    }

    /// The next completion to deliver, with the time its turn reads: the
    /// earliest by time (a timer's due time, a reply's arrival), then by the
    /// order the host took it. A timer waits while one set before it and
    /// due no later is still with the runner, so timers due together fire
    /// in the order they were set, whatever order they come back in.
    pub fn next(&mut self) -> Option<(i64, RequestId, Completion)> {
        let key = self.first()?;
        let ready = self.ready.remove(&key)?;
        let (time, _) = key;
        if let Some((id, n)) = ready.frame {
            if let Some(socket) = self.sockets.get_mut(&id) {
                socket.holding -= n;
            }
        }
        Some((time, ready.request, ready.completion))
    }

    /// The completion `next` would give, without taking it.
    pub fn peek(&self) -> Option<(i64, RequestId)> {
        let key = self.first()?;
        Some((key.0, self.ready.get(&key)?.request))
    }

    /// The key of the first completion that may be delivered.
    fn first(&self) -> Option<(i64, u64)> {
        let earliest = (self.held.values())
            .filter_map(|held| match held {
                Held::Timer { due, order, .. } => Some((*due, *order)),
                _ => None,
            })
            .min();
        (self.ready.iter())
            .find(|(key, ready)| ready.timer.is_none() || earliest.is_none_or(|e| e > **key))
            .map(|(key, _)| *key)
    }

    /// The identity the module gave the timer or socket whose request is
    /// `token`, while the host holds it or its work is the last taken.
    pub fn identity(&self, token: u64) -> Option<u64> {
        self.named.get(&token).copied()
    }

    /// The tokens the host holds with the runner.
    pub fn outstanding(&self) -> Vec<u64> {
        self.held.keys().copied().collect()
    }

    /// The realm retired (H5): every request, socket and timer handed to
    /// the runner for it is cancelled, as is every one already cancelled in
    /// its last turn; what was not yet handed out is dropped; and nothing is
    /// delivered to it again. Its `console` lines stay for the runner. A
    /// second retirement changes nothing.
    pub fn retire(&mut self) {
        if self.retired {
            return;
        }
        let unsent: Vec<u64> = (self.work.iter())
            .filter_map(|work| match work {
                Work::Run { token, .. } => Some(*token),
                _ => None,
            })
            .collect();
        self.work.retain(|work| match work {
            Work::Cancel { token } => !unsent.contains(token),
            _ => false,
        });
        for token in std::mem::take(&mut self.held).into_keys() {
            if !unsent.contains(&token) {
                self.stop(token, "the module's realm retired".into());
            }
        }
        self.runs.clear();
        self.timers.clear();
        self.sockets.clear();
        self.ready.clear();
        self.retired = true;
    }

    /// A completion ready at `time`, after everything taken before it.
    fn complete(&mut self, time: i64, request: RequestId, completion: Completion) {
        self.taken += 1;
        let ready = Ready {
            request,
            completion,
            timer: None,
            frame: None,
        };
        self.ready.insert((time, self.taken), ready);
    }

    /// A new token for `held`: the realm's generation, then its number.
    fn hold(&mut self, held: Held) -> Result<u64, String> {
        if self.tokens == u64::from(u32::MAX) {
            return Err("the realm has made all the requests it may".into());
        }
        if self.held.len() >= self.bounds.held {
            let max = self.bounds.held;
            return Err(format!(
                "a realm holds at most {max} requests, timers and sockets with the runner"
            ));
        }
        self.tokens += 1;
        let token = u64::from(self.generation) << 32 | self.tokens;
        self.held.insert(token, held);
        Ok(token)
    }

    /// Hand the runner `request` under `token`, with the token's own
    /// generation.
    fn run(&mut self, token: u64, mut request: Request) {
        let run = Run::default();
        request.fetch = Some(token);
        request.module = Some(run.0.instance());
        self.runs.insert(token, run);
        self.work.push(Work::Run { token, request });
    }

    /// `token`'s request ended with the runner: answered, due, or its
    /// stream closed.
    fn settled(&mut self, token: u64) {
        self.held.remove(&token);
        self.runs.remove(&token);
    }

    /// Cancel `token`'s request, for `why`: its generation is retired and
    /// the runner told ([`Work::Cancel`]). One not yet handed out is
    /// refused by the runner when it comes, as any request of a retired
    /// generation is.
    fn stop(&mut self, token: u64, why: String) {
        self.held.remove(&token);
        self.work.push(Work::Cancel { token });
        if let Some(run) = self.runs.remove(&token) {
            run.0.retire(why);
        }
    }
}

/// An executor's failure as a rejected completion: its kind, then its words.
fn failed(kind: exact_runner::FailureKind, message: String) -> Completion {
    Completion::Err {
        code: format!("{kind:?}"),
        message,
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
            let refused = failed(exact_runner::FailureKind::Refused, message);
            self.complete(self.now, request, refused);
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
