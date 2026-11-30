//! Byte-for-byte conformance to the numbered wire of LLP 1203.000 §5.
//!
//! A server is reached through the six doors of LLP 1203.000 §5.5 and §5.6 ([`Wire`]).
//! A stop branches each carried reference state into a whole and an absent call.
//! Replies narrow the states consistent with the history ([`Reference`]).

use std::panic::{catch_unwind, AssertUnwindSafe};

use exact_sync_reference as reference;

use crate::history::{Call, Gen};
use crate::wire::{self, Limits};

/// A call stopped inside (LLP 1203.000 §5.6): which call it was.
#[derive(Clone, Copy, Debug)]
pub enum Stopped<'a> {
    Request(&'a [u8]),
    Other(&'a [u8]),
}

/// The six doors through which a suite reaches a server (LLP 1203.000 §5.5, LLP 1203.000 §5.6).
pub trait Wire {
    /// Start: a fresh server with an incarnation, the four limits and a position.
    fn start(incarnation: u64, limits: Limits, position: u64) -> Self
    where
        Self: Sized;
    /// Register an installation.
    fn register(&mut self, installation: [u8; 16]);
    /// A request: any bytes in, the reply's bytes out.
    fn request(&mut self, bytes: &[u8]) -> Vec<u8>;
    /// Another writer's change: operation bytes in, the door's bytes out.
    fn other(&mut self, operation: &[u8]) -> Vec<u8>;
    /// Restart.
    fn restart(&mut self);
    /// A call stopped inside: the call, its reply lost, then a restart. The server leaves the
    /// call whole or absent; `choice` is a number the suite passes, of no meaning.
    fn stopped(&mut self, call: Stopped<'_>, choice: u64);
}

/// Implements [`Wire`] for a crate or module whose `Server` has the doors of the reference server.
#[macro_export]
macro_rules! wire_for {
    ($krate:ident) => {
        impl $crate::check::Wire for $krate::Server {
            fn start(incarnation: u64, l: $crate::wire::Limits, position: u64) -> Self {
                let limits = $krate::Limits {
                    run: l.run,
                    kept: l.kept,
                    rows: l.rows,
                    gone: l.gone,
                };
                $krate::Server::start(incarnation, limits, position)
            }
            fn register(&mut self, installation: [u8; 16]) {
                $krate::Server::register(self, installation)
            }
            fn request(&mut self, bytes: &[u8]) -> Vec<u8> {
                $krate::Server::request(self, bytes)
            }
            fn other(&mut self, operation: &[u8]) -> Vec<u8> {
                $krate::Server::other(self, operation)
            }
            fn restart(&mut self) {
                $krate::Server::restart(self)
            }
            fn stopped(&mut self, call: $crate::check::Stopped<'_>, choice: u64) {
                match call {
                    $crate::check::Stopped::Request(b) => {
                        $krate::Server::stopped_request(self, b, choice)
                    }
                    $crate::check::Stopped::Other(b) => {
                        $krate::Server::stopped_other(self, b, choice)
                    }
                }
            }
        }
    };
}

wire_for!(reference);

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn guarded(f: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|p| format!("PANIC {}", panic_text(&*p)).into_bytes())
}

/// One call at a server's doors. Doors without a reply give no bytes; a panic gives `PANIC …`,
/// which no reference reply equals.
pub fn apply<S: Wire>(server: &mut S, call: &Call, limits: Limits) -> Vec<u8> {
    apply_with_start(server, call, limits, S::start)
}

fn apply_with_start<S: Wire>(
    server: &mut S,
    call: &Call,
    limits: Limits,
    start: impl FnOnce(u64, Limits, u64) -> S,
) -> Vec<u8> {
    guarded(|| match call {
        Call::Register(id) => {
            server.register(*id);
            Vec::new()
        }
        Call::Request(b) => server.request(b),
        Call::Other(b) => server.other(b),
        Call::Restart => {
            server.restart();
            Vec::new()
        }
        Call::Start {
            incarnation,
            position,
        } => {
            *server = start(*incarnation, limits, *position);
            Vec::new()
        }
        Call::StopRequest(b, choice) => {
            server.stopped(Stopped::Request(b), *choice);
            Vec::new()
        }
        Call::StopOther(b, choice) => {
            server.stopped(Stopped::Other(b), *choice);
            Vec::new()
        }
    })
}

/// Reference states consistent with the replies seen so far (LLP 1203.000 §5.6).
#[derive(Clone)]
pub struct Reference {
    limits: Limits,
    states: Vec<reference::Server>,
}

impl Reference {
    pub fn start(incarnation: u64, limits: Limits, position: u64) -> Self {
        Reference {
            limits,
            states: vec![reference::Server::start(
                incarnation,
                crate::m_limits(limits),
                position,
            )],
        }
    }

    pub fn held(&self) -> usize {
        self.states.len()
    }

    /// Every carried state moved past `call`, with its reply, in the order of the states. A
    /// stopped call puts two states in the place of each: the call made, and the call not made.
    pub fn step(&mut self, call: &Call) -> Vec<Vec<u8>> {
        let stopped = match call {
            Call::StopRequest(b, _) => Some(Call::Request(b.clone())),
            Call::StopOther(b, _) => Some(Call::Other(b.clone())),
            _ => None,
        };
        if let Some(inner) = stopped {
            let mut next = Vec::with_capacity(self.states.len() * 2);
            for state in self.states.drain(..) {
                let mut made = state.clone();
                let _ = apply(&mut made, &inner, self.limits);
                made.restart();
                let mut absent = state;
                absent.restart();
                next.push(made);
                next.push(absent);
            }
            self.states = next;
            self.merge();
            return vec![Vec::new(); self.states.len()];
        }
        let limits = self.limits;
        self.states
            .iter_mut()
            .map(|s| apply(s, call, limits))
            .collect()
    }

    /// Keeps states that produced `reply`. A miss leaves the carried states available for diagnosis.
    pub fn take(&mut self, replies: &[Vec<u8>], reply: &[u8]) -> bool {
        if !replies.iter().any(|r| r == reply) {
            return false;
        }
        let mut i = 0;
        self.states.retain(|_| {
            i += 1;
            replies[i - 1] == reply
        });
        self.merge();
        true
    }

    /// Equal states answer every later call alike, so one of them is enough.
    fn merge(&mut self) {
        if self.states.len() < 2 {
            return;
        }
        let mut kept: Vec<reference::Server> = Vec::with_capacity(self.states.len());
        for s in self.states.drain(..) {
            if !kept.contains(&s) {
                kept.push(s);
            }
        }
        self.states = kept;
    }
}

/// A server's reply that equals no carried state's.
#[derive(Clone, Debug)]
pub struct Miss {
    pub reply: Vec<u8>,
    /// The reply of each carried state.
    pub expected: Vec<Vec<u8>>,
}

/// A server held to the reference.
pub trait Checked {
    fn name(&self) -> &'static str;
    fn call(&mut self, call: &Call) -> Result<Vec<u8>, Miss>;
    fn held(&self) -> usize;
}

pub struct Held<S, F = fn(u64, Limits, u64) -> S> {
    name: &'static str,
    limits: Limits,
    /// The server, or what it said when its first start panicked: then every call is given
    /// that text as its reply, which no reference reply equals.
    server: Result<S, Vec<u8>>,
    reference: Reference,
    start: F,
}

impl<S: Wire> Held<S> {
    pub fn start(name: &'static str, incarnation: u64, limits: Limits, position: u64) -> Self {
        Self::with_start(name, incarnation, limits, position, S::start)
    }
}

impl<S: Wire, F: Fn(u64, Limits, u64) -> S> Held<S, F> {
    /// Uses the same constructor for the initial server and a Start within a history.
    pub fn with_start(
        name: &'static str,
        incarnation: u64,
        limits: Limits,
        position: u64,
        start: F,
    ) -> Self {
        let server = catch_unwind(AssertUnwindSafe(|| start(incarnation, limits, position)))
            .map_err(|p| format!("PANIC at the start {}", panic_text(&*p)).into_bytes());
        Held {
            name,
            limits,
            server,
            reference: Reference::start(incarnation, limits, position),
            start,
        }
    }
}

impl<S: Wire, F: Fn(u64, Limits, u64) -> S> Checked for Held<S, F> {
    fn name(&self) -> &'static str {
        self.name
    }
    fn call(&mut self, call: &Call) -> Result<Vec<u8>, Miss> {
        let expected = self.reference.step(call);
        let reply = match &mut self.server {
            Ok(server) => apply_with_start(server, call, self.limits, &self.start),
            Err(text) => text.clone(),
        };
        if self.reference.take(&expected, &reply) {
            Ok(reply)
        } else {
            Err(Miss { reply, expected })
        }
    }
    fn held(&self) -> usize {
        self.reference.held()
    }
}

/// Makes the servers of a history, each held to the reference: (incarnation, limits, position).
pub type Make = fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>;

/// One server of any writer, held to the reference.
pub fn one<S: Wire + 'static>(
    incarnation: u64,
    limits: Limits,
    position: u64,
) -> Vec<Box<dyn Checked>> {
    vec![Box::new(Held::<S>::start(
        "tested",
        incarnation,
        limits,
        position,
    ))]
}

/// A history: the generator's calls to servers held to the reference, ended at the first reply
/// that equals no carried state's.
#[derive(Clone)]
pub struct History {
    pub seed: u64,
    pub limits: Limits,
    pub incarnation: u64,
    pub start: u64,
    pub calls: Vec<Call>,
    /// The index of the first call some server's reply missed.
    pub differ_at: Option<usize>,
    /// The servers that missed there.
    pub missed: Vec<&'static str>,
    first_miss: Option<Miss>,
    pub moved: [u64; 10],
    /// The most reference states any check carried.
    pub most_held: usize,
}

pub fn run_history(
    make: impl Fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>,
    seed: u64,
    limits: Limits,
    len: usize,
) -> History {
    let mut generator = Gen::new(seed, limits);
    let mut servers = make(generator.incarnation, limits, generator.start);
    let (incarnation, start) = (generator.incarnation, generator.start);
    let mut calls = Vec::new();
    let mut differ_at = None;
    let mut missed = Vec::new();
    let mut first_miss = None;
    let mut most_held = 1;
    for i in 0..len {
        generator.held = servers.iter().map(|s| s.held()).max().unwrap_or(1);
        most_held = most_held.max(generator.held);
        let call = generator.next();
        let mut learned = None;
        for s in servers.iter_mut() {
            match s.call(&call) {
                Ok(r) => {
                    learned.get_or_insert(r);
                }
                Err(miss) => {
                    missed.push(s.name());
                    first_miss.get_or_insert(miss);
                }
            }
        }
        calls.push(call.clone());
        if !missed.is_empty() {
            differ_at = Some(i);
            break;
        }
        generator.learn(&call, learned.as_deref().unwrap_or(&[]));
    }
    let most_held = most_held.max(servers.iter().map(|s| s.held()).max().unwrap_or(1));
    History {
        seed,
        limits,
        incarnation,
        start,
        calls,
        differ_at,
        missed,
        first_miss,
        moved: generator.moved,
        most_held,
    }
}

/// What a replay found at its first miss: the call's index, and each server's reply and miss.
pub struct Found {
    pub at: usize,
    pub replies: Vec<(&'static str, Result<Vec<u8>, Miss>)>,
}

/// Replays recorded calls on fresh servers, to the first call some server's reply misses.
pub fn replay(
    make: impl Fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>,
    incarnation: u64,
    limits: Limits,
    start: u64,
    calls: &[Call],
) -> Option<Found> {
    let mut servers = make(incarnation, limits, start);
    for (i, c) in calls.iter().enumerate() {
        let replies: Vec<_> = servers.iter_mut().map(|s| (s.name(), s.call(c))).collect();
        if replies.iter().any(|(_, r)| r.is_err()) {
            return Some(Found { at: i, replies });
        }
    }
    None
}

/// Shortens a history that misses to fewer calls that still miss: chunks removed, halving, then
/// single calls, until no single removal keeps a miss.
pub fn shrink(
    make: impl Fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>,
    incarnation: u64,
    limits: Limits,
    start: u64,
    calls: &[Call],
) -> Vec<Call> {
    let Some(f) = replay(&make, incarnation, limits, start, calls) else {
        return calls.to_vec();
    };
    let mut cur: Vec<Call> = calls[..=f.at].to_vec();
    let mut chunk = cur.len().div_ceil(2).max(1);
    loop {
        let mut changed = false;
        let mut at = 0;
        while at < cur.len() {
            let end = (at + chunk).min(cur.len());
            let mut cand = cur[..at].to_vec();
            cand.extend_from_slice(&cur[end..]);
            if let Some(f) = replay(&make, incarnation, limits, start, &cand) {
                cand.truncate(f.at + 1);
                cur = cand;
                changed = true;
            } else {
                at = end;
            }
        }
        if chunk == 1 && !changed {
            return cur;
        }
        if !changed {
            chunk = (chunk / 2).max(1);
        }
    }
}

/// Of the carried states' replies, the one that agrees with `reply` over the most fields, and the
/// first field where they part.
pub fn nearest(
    call: &Call,
    reply: &[u8],
    expected: &[Vec<u8>],
    limits: Limits,
) -> (Vec<u8>, usize, String) {
    let got = crate::fields(call, reply, limits);
    let mut best: Option<(Vec<u8>, usize, String)> = None;
    for e in expected {
        let want = crate::fields(call, e, limits);
        let (i, name) = crate::first_difference(&got, &want).unwrap_or_else(|| {
            let offset = reply
                .iter()
                .zip(e)
                .position(|(a, b)| a != b)
                .unwrap_or(reply.len().min(e.len()));
            (got.len(), format!("byte offset {offset}"))
        });
        if best.as_ref().is_none_or(|b| i > b.1) {
            best = Some((e.clone(), i, name));
        }
    }
    best.unwrap_or((Vec::new(), 0, "byte offset 0".into()))
}

/// Calls per limits value for the long conformance run.
pub const DEFAULT_BUDGET: usize = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistorySource {
    Handwritten(&'static str),
    Generated(u64),
}

impl std::fmt::Display for HistorySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Handwritten(name) => write!(f, "history {name}"),
            Self::Generated(seed) => write!(f, "seed {seed}"),
        }
    }
}

/// A server that did not conform, and the history that shows it.
#[derive(Debug)]
pub struct Failure {
    pub limits: Limits,
    pub source: HistorySource,
    /// Calls through the first miss, within the named history or the generated run at its limits.
    pub calls_until: usize,
    pub incarnation: u64,
    pub start: u64,
    pub shortened: Vec<Call>,
    /// The first field of the last call's reply that equals no carried state's.
    pub field: String,
    /// The history, each call and reply decoded, and at the miss both replies field by field.
    pub decoded: String,
}

/// What a server that conformed was sent by the generator.
#[derive(Debug, Default)]
pub struct Passed {
    pub calls: Vec<(Limits, usize)>,
    pub histories: usize,
    pub stopped_calls: usize,
    pub most_held: usize,
}

/// Holds the six doors to the reference with hand-written histories followed by `budget`
/// generated calls at each of the three conformance limits values (LLP 1203.000 §5.1).
pub fn hold<S: Wire + 'static>(first_seed: u64, budget: usize) -> Result<Passed, Box<Failure>> {
    hold_at::<S>(&Limits::CONFORMANCE, first_seed, budget)
}

/// The length of a history; every `LONG_EVERY`th seed (`SYNC_CHECK_LONG_EVERY` replaces it, 0 for none)
/// is `LONG_LEN` calls long, to reach states that take many events.
pub const HISTORY_LEN: usize = 400;
pub const LONG_LEN: usize = 2000;
pub const LONG_EVERY: u64 = 5;

fn history_len(seed: u64) -> usize {
    let every = std::env::var("SYNC_CHECK_LONG_EVERY")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(LONG_EVERY);
    if every > 0 && seed % every == 0 {
        LONG_LEN
    } else {
        HISTORY_LEN
    }
}

pub fn hold_at<S: Wire + 'static>(
    values: &[Limits],
    first_seed: u64,
    budget: usize,
) -> Result<Passed, Box<Failure>> {
    hold_using(
        values,
        first_seed,
        budget,
        |_, i, l, p| one::<S>(i, l, p),
        |_| {},
    )
}

/// Runs the same suite with a caller's constructor and observes each generated history.
pub fn hold_using(
    values: &[Limits],
    first_seed: u64,
    budget: usize,
    make: impl Fn(HistorySource, u64, Limits, u64) -> Vec<Box<dyn Checked>>,
    mut observe: impl FnMut(&History),
) -> Result<Passed, Box<Failure>> {
    hold_written(&make)?;
    let mut passed = Passed {
        most_held: 1,
        ..Passed::default()
    };
    for &limits in values {
        let mut calls = 0;
        let mut seed = first_seed;
        while calls < budget {
            let source = HistorySource::Generated(seed);
            let make = |i, l, p| make(source, i, l, p);
            let h = run_history(&make, seed, limits, (budget - calls).min(history_len(seed)));
            observe(&h);
            passed.histories += 1;
            passed.most_held = passed.most_held.max(h.most_held);
            passed.stopped_calls += h
                .calls
                .iter()
                .filter(|c| matches!(c, Call::StopRequest(..) | Call::StopOther(..)))
                .count();
            if let Some((i, initial_miss)) = h.differ_at.zip(h.first_miss) {
                let mut shortened = shrink(&make, h.incarnation, limits, h.start, &h.calls[..=i]);
                let (at, miss) = replay(&make, h.incarnation, limits, h.start, &shortened)
                    .map(|found| (found.at, found.first_miss()))
                    .unwrap_or_else(|| {
                        shortened = h.calls;
                        (i, initial_miss)
                    });
                return Err(Box::new(
                    Failure {
                        source,
                        calls_until: calls + i + 1,
                        limits,
                        incarnation: h.incarnation,
                        start: h.start,
                        shortened,
                        field: String::new(),
                        decoded: String::new(),
                    }
                    .diagnose(make, at, &miss),
                ));
            }
            calls += h.calls.len();
            if calls < budget {
                seed = seed.wrapping_add(1);
            }
        }
        passed.calls.push((limits, calls));
    }
    Ok(passed)
}

impl Found {
    fn first_miss(self) -> Miss {
        self.replies
            .into_iter()
            .find_map(|(_, r)| r.err())
            .expect("a replay stops at a miss")
    }
}

impl Failure {
    fn diagnose(
        mut self,
        make: impl Fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>,
        at: usize,
        miss: &Miss,
    ) -> Self {
        self.field = nearest(
            &self.shortened[at],
            &miss.reply,
            &miss.expected,
            self.limits,
        )
        .2;
        self.decoded = format!(
            "{}, call {} at {:?}, field `{}`\n{}",
            self.source,
            self.calls_until,
            self.limits,
            self.field,
            describe(
                make,
                self.incarnation,
                self.limits,
                self.start,
                &self.shortened
            )
        );
        self
    }
}

fn hold_written(
    make: impl Fn(HistorySource, u64, Limits, u64) -> Vec<Box<dyn Checked>>,
) -> Result<(), Box<Failure>> {
    let empty_request = |installation| {
        Call::Request(
            wire::Request {
                incarnation: 1,
                installation,
                base: 0,
                acknowledged: 0,
                first: 1,
                chain: wire::chain0(&installation, 1),
                ops: Vec::new(),
            }
            .encode(),
        )
    };
    let add = |key: &[u8]| Call::Other(wire::op(wire::ADD, key, Some(b"")));

    let mut ninth: Vec<_> = (0..=8).map(|n| Call::Register([n; 16])).collect();
    ninth.push(empty_request([8; 16]));

    let nul = vec![add(b"a\0b"), add(b"a")];

    let mut removals = vec![Call::Register([0; 16])];
    for n in 0..256 {
        let key = format!("k{n}");
        removals.push(add(key.as_bytes()));
        removals.push(Call::Other(wire::op(wire::REMOVE, key.as_bytes(), None)));
    }
    removals.push(empty_request([0; 16]));
    let removal_limits = Limits {
        run: 1,
        kept: 1,
        rows: 256,
        gone: 255,
    };

    // Two bytes a character: over a limit counted in bytes, under it counted in characters.
    let other = |tag, arg: &str| Call::Other(wire::op(tag, b"k", Some(arg.as_bytes())));
    let title = vec![other(wire::ADD, &"é".repeat(33))];
    let append = vec![other(wire::ADD, "t"), other(wire::APPEND, &"é".repeat(129))];

    for (name, limits, mut calls) in [
        ("ninth-installation", Limits::APART, ninth),
        ("distinct-key-with-nul", Limits::SEARCH, nul),
        ("256th-removal", removal_limits, removals),
        ("title-of-33-two-byte-characters", Limits::SEARCH, title),
        ("append-of-129-two-byte-characters", Limits::SEARCH, append),
    ] {
        let source = HistorySource::Handwritten(name);
        let make = |i, l, p| make(source, i, l, p);
        if let Some(found) = replay(&make, 1, limits, 0, &calls) {
            let at = found.at;
            calls.truncate(at + 1);
            return Err(Box::new(
                Failure {
                    source,
                    calls_until: at + 1,
                    limits,
                    incarnation: 1,
                    start: 0,
                    shortened: calls,
                    field: String::new(),
                    decoded: String::new(),
                }
                .diagnose(make, at, &found.first_miss()),
            ));
        }
    }
    Ok(())
}

/// A history as text: each call, the reply, and at the first miss the server's reply against the
/// nearest carried state's, field by field. A stopped call shows how many states are carried.
pub fn describe(
    make: impl Fn(u64, Limits, u64) -> Vec<Box<dyn Checked>>,
    incarnation: u64,
    limits: Limits,
    start: u64,
    calls: &[Call],
) -> String {
    let mut servers = make(incarnation, limits, start);
    let mut out = format!("start: incarnation {incarnation}, position {start}\n");
    for (i, c) in calls.iter().enumerate() {
        let replies: Vec<_> = servers.iter_mut().map(|s| (s.name(), s.call(c))).collect();
        out.push_str(&format!("{i:>3}. {}\n", crate::describe_call(c, limits)));
        let held = servers.iter().map(|s| s.held()).max().unwrap_or(1);
        if matches!(c, Call::StopRequest(..) | Call::StopOther(..)) || held > 1 {
            out.push_str(&format!("     (reference states carried: {held})\n"));
        }
        let missed: Vec<_> = replies.iter().filter(|(_, r)| r.is_err()).collect();
        if missed.is_empty() {
            if let Some((_, Ok(r))) = replies.first() {
                let d = crate::describe_reply(c, r, limits);
                if !d.is_empty() {
                    out.push_str(&format!("     -> {d}\n"));
                }
            }
            continue;
        }
        for (name, r) in &missed {
            let Err(miss) = r else { continue };
            let (want, at, field) = nearest(c, &miss.reply, &miss.expected, limits);
            out.push_str(&format!(
                "     {name} MISSES at field `{field}` (nearest of {} reference replies)\n",
                miss.expected.len()
            ));
            let got = crate::fields(c, &miss.reply, limits);
            let want = crate::fields(c, &want, limits);
            let n = got.len().max(want.len());
            for j in 0..n {
                let show =
                    |f: &[crate::wire::Field]| f.get(j).map_or("-".to_string(), crate::show_field);
                let mark = if j == at {
                    ">>"
                } else if got.get(j) == want.get(j) {
                    "  "
                } else {
                    " *"
                };
                if n > 40 && j > at + 6 && got.get(j) == want.get(j) {
                    continue;
                }
                out.push_str(&format!(
                    "     {mark} {name}: {:<44} reference: {}\n",
                    show(&got),
                    show(&want)
                ));
            }
        }
        break;
    }
    out
}
