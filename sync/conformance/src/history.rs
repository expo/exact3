//! Histories built by seeded choice from the packet table and from what replies show.
//!
//! The generator plays clients: for each installation it knows it keeps only what a client
//! would know (its own log and chains, and the frontier, acknowledgement and position the last
//! readable response showed it), and from that it builds requests a correct client could send,
//! the same with one field moved, late and repeated deliveries, other writers' operations,
//! restarts, registrations and arbitrary bytes. Nothing here is a list of cases.

use std::collections::{BTreeMap, BTreeSet};

use crate::wire::{self, Limits, Reply, Request};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Register([u8; 16]),
    Request(Vec<u8>),
    Other(Vec<u8>),
    Restart,
    /// Start (LLP 1203.000 §5.6) in the middle of a history: a fresh server in place of the one there was.
    Start {
        incarnation: u64,
        position: u64,
    },
    /// A request stopped inside (LLP 1203.000 §5.6): its reply lost, then a restart. The number is the
    /// suite's, of no meaning; a server may read it to choose.
    StopRequest(Vec<u8>, u64),
    /// Another writer's change stopped inside (LLP 1203.000 §5.6).
    StopOther(Vec<u8>, u64),
}

/// splitmix64: small, seeded, and the same on every machine.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x5eed_cafe_f00d_1203)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
    /// Inclusive range; `lo > hi` gives `lo`.
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        match (hi - lo.min(hi)).checked_add(1) {
            _ if hi <= lo => lo,
            Some(n) => lo + self.below(n),
            None => self.next(),
        }
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    pub fn pick<T: Clone>(&mut self, v: &[T]) -> T {
        v[self.below(v.len() as u64) as usize].clone()
    }
    pub fn weighted(&mut self, w: &[u64]) -> usize {
        let total: u64 = w.iter().sum();
        let mut x = self.below(total.max(1));
        for (i, &wi) in w.iter().enumerate() {
            if x < wi {
                return i;
            }
            x -= wi;
        }
        0
    }
}

/// What one earlier readable response showed a client.
#[derive(Clone, Copy, Debug)]
struct Shown {
    position: u64,
    frontier: u64,
    acknowledged: u64,
    chain: [u8; 32],
}

struct Client {
    id: [u8; 16],
    /// A client may know its installation before the server has it registered.
    registered: bool,
    /// `log[n - 1]` is operation `n`.
    log: Vec<Vec<u8>>,
    /// `chains[n]` is `chain(n)`.
    chains: Vec<[u8; 32]>,
    position: u64,
    frontier: u64,
    acked: u64,
    older: Vec<Shown>,
}

impl Client {
    fn frontier(&self) -> usize {
        (self.frontier as usize).min(self.log.len())
    }
    fn push(&mut self, op: Vec<u8>) {
        let next = wire::chain_next(self.chains.last().unwrap(), &op);
        self.log.push(op);
        self.chains.push(next);
    }
}

/// The kinds of call, weighted afresh per phase of a history.
const ACTIONS: usize = 13;
const CORRECT: usize = 0;
const MOVED: usize = 1;
const OTHER: usize = 2;
const LATE: usize = 3;
const TWICE: usize = 4;
const ARBITRARY: usize = 5;
const REGISTER: usize = 6;
const RESTART: usize = 7;
const BURST: usize = 8;
const ACK_ALL: usize = 9;
const COPY: usize = 10;
const STOP: usize = 11;
const START: usize = 12;

/// The most reference states the check carries after stopped calls. The generator
/// stops a call only while at most half as many are carried, so no state is ever dropped for room.
pub const MOST_STATES: usize = 8;

/// Default generator revision. `SYNC_CHECK_ROUND` selects a revision for replay.
pub const DEFAULT_ROUND: u8 = 11;

fn round() -> u8 {
    std::env::var("SYNC_CHECK_ROUND")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_ROUND)
}

/// The fields of LLP 1203.000 §5.2's request table, each moved alone.
pub const REQUEST_FIELDS: [&str; 10] = [
    "tag",
    "incarnation",
    "installation",
    "base",
    "acknowledged",
    "first number",
    "chain",
    "operation count",
    "operation byte length",
    "operation bytes",
];

pub struct Gen {
    pub rng: Rng,
    pub limits: Limits,
    pub incarnation: u64,
    clients: Vec<Client>,
    live: BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)>,
    removed: BTreeSet<Vec<u8>>,
    seen: BTreeSet<Vec<u8>>,
    fresh: u64,
    late: Vec<Vec<u8>>,
    last_request: Option<Vec<u8>>,
    show: Option<usize>,
    show_all: Vec<usize>,
    last_was_show: bool,
    last_client: usize,
    top_position: u64,
    actions: [u64; ACTIONS],
    /// add, replace, remove, append, malformed
    op_kinds: [u64; 5],
    /// live, removed, never seen, at a bound
    key_kinds: [u64; 4],
    burst: u32,
    burst_at: usize,
    burst_removes: bool,
    /// Zero for mixed operations, one for runs of adds, two for runs of removes.
    bulk: u8,
    /// Generator revision for this history.
    pub extended: u8,
    calls: u64,
    /// Changes to fields selected alone, counted by field.
    pub moved: [u64; 10],
    /// Requests with several fields selected for mutation.
    pub moved2: u64,
    /// The starting position of the history's server.
    pub start: u64,
    /// The most reference states any check carries now; set by the runner before each call.
    pub held: usize,
    /// Calls left in which to tell apart, or not, the states of a stopped call.
    after_stop: u32,
    /// Whether this phase holds acknowledgements back.
    hold_acks: bool,
    /// Whether the history holds acknowledgements back to reach KEPT near exhaustion.
    hold_all: bool,
}

impl Gen {
    pub fn new(seed: u64, limits: Limits) -> Self {
        let rng = Rng::new(seed);
        Gen::with_round(rng, limits, round())
    }

    pub fn with_round(mut rng: Rng, limits: Limits, round: u8) -> Self {
        let incarnation = match rng.below(4) {
            0 => 1,
            1 => u64::MAX,
            _ => rng.next(),
        };
        let mut g = Gen {
            rng,
            limits,
            incarnation,
            clients: Vec::new(),
            live: BTreeMap::new(),
            removed: BTreeSet::new(),
            seen: BTreeSet::new(),
            fresh: 0,
            late: Vec::new(),
            last_request: None,
            show: None,
            show_all: Vec::new(),
            last_was_show: false,
            last_client: 0,
            top_position: 0,
            actions: [0; ACTIONS],
            op_kinds: [0; 5],
            key_kinds: [0; 4],
            burst: 0,
            burst_at: 0,
            burst_removes: false,
            bulk: 0,
            extended: round,
            calls: 0,
            moved: [0; 10],
            moved2: 0,
            start: 0,
            held: 1,
            after_stop: 0,
            hold_acks: false,
            hold_all: false,
        };
        if round >= 6 && g.rng.chance(20) {
            g.start = g.near_end();
        }
        g.new_phase();
        g
    }

    /// Start near the final position to reach exhaustion at both doors (LLP 1203.000 §5.5 row 7
    /// and §5.6).
    fn near_end(&mut self) -> u64 {
        let run = self.limits.run as u64;
        let below = match self.rng.below(8) {
            0 => 0,
            1 => 1,
            2 => run.saturating_sub(1),
            3 => run,
            4 => run + 1,
            5 => 2 * run,
            6 => self.rng.range(0, 4 * run + 4),
            // Leave room for more than KEPT decisions so rows 7 and 8 can hold together.
            7 if self.extended >= 10 && self.rng.chance(50) => {
                // Hold acknowledgements to keep row 8 in play while events advance the position.
                // Revision 12 leaves extra room for events from other installations.
                self.hold_all = true;
                if self.extended >= 12 {
                    self.limits.kept as u64 + self.rng.range(run, 4 * run)
                } else {
                    self.limits.kept as u64 + 1 + self.rng.range(0, run.saturating_sub(1))
                }
            }
            7 if self.extended >= 7 => self.limits.kept as u64 + self.rng.range(0, 3 * run),
            _ => self.rng.range(0, 3),
        };
        u64::MAX - below
    }

    fn new_phase(&mut self) {
        let r = &mut self.rng;
        self.actions = [
            r.range(10, 40), // correct
            r.range(5, 35),  // one field moved
            r.range(0, 30),  // another writer
            r.range(0, 8),   // late
            r.range(0, 5),   // twice at once
            r.range(0, 6),   // arbitrary bytes
            r.range(0, 4),   // register
            r.range(0, 4),   // restart
            r.range(0, 3),   // a burst of another writer's adds or removes
            r.range(0, 6),   // acknowledge everything
            0,               // a copy of a client
            0,               // a call stopped inside
            0,               // a fresh server in the middle
        ];
        if self.extended >= 5 {
            self.actions[COPY] = r.range(0, 4);
        }
        if self.extended >= 6 {
            self.actions[STOP] = r.range(0, 8);
            self.actions[START] = r.range(0, 1);
        }
        self.op_kinds = [
            r.range(1, 40),
            r.range(0, 25),
            r.range(0, 30),
            r.range(0, 25),
            r.range(0, 10),
        ];
        self.key_kinds = [
            r.range(0, 40),
            r.range(0, 25),
            r.range(1, 40),
            r.range(0, 10),
        ];
        self.bulk = if self.extended >= 2 {
            [0, 0, 0, 1, 2][r.below(5) as usize]
        } else {
            0
        };
        if self.extended >= 7 {
            self.hold_acks = r.chance(25) || self.hold_all;
        }
    }

    // ------------------------------------------------------------ the next call

    pub fn next(&mut self) -> Call {
        self.calls += 1;
        if self.calls % 40 == 0 {
            self.new_phase();
        }
        if self.clients.is_empty() {
            return self.register_new();
        }
        if let Some(ci) = self.show.take().or_else(|| self.show_all.pop()) {
            self.last_was_show = true;
            self.last_client = ci;
            let r = self.show_request(ci);
            return self.send(r);
        }
        self.last_was_show = false;
        if self.after_stop > 0 {
            self.after_stop -= 1;
            match self.rng.below(10) {
                // A call that tells the two states apart when the call changed anything: the
                // state of an installation, from base 0.
                0..=3 => {
                    let ci = self.any_client();
                    self.last_was_show = true;
                    self.last_client = ci;
                    let r = self.show_request(ci);
                    return self.send(r);
                }
                // A call that tells nothing apart: the same reply in every state.
                4..=6 => return self.quiet(),
                // Stop another call while there is still room to carry both states.
                7 if self.extended >= 9 && self.held * 2 <= MOST_STATES => return self.stop_call(),
                _ => {}
            }
        }
        if self.extended >= 4 {
            // Register independently of the action weights so a run of wrong-peer replies
            // can still reach the request rules.
            if let Some(ci) = self.clients.iter().position(|c| !c.registered) {
                if self.rng.chance(20) {
                    self.clients[ci].registered = true;
                    return Call::Register(self.clients[ci].id);
                }
            }
        }
        if self.burst > 0 {
            self.burst -= 1;
            let op = self.burst_op();
            return Call::Other(op);
        }
        loop {
            match self.rng.weighted(&self.actions) {
                CORRECT => {
                    let ci = self.any_client();
                    let r = self.correct(ci);
                    if self.rng.chance(8) {
                        // held: delivered later, and this step sends what the client sends next.
                        self.late.push(r.encode());
                        continue;
                    }
                    if self.rng.chance(8) {
                        self.late.push(r.encode());
                    }
                    return self.send(r);
                }
                MOVED => {
                    let ci = self.any_client();
                    let b = self.moved_request(ci);
                    if self.rng.chance(6) {
                        self.late.push(b.clone());
                    }
                    self.last_client = ci;
                    self.last_request = Some(b.clone());
                    return Call::Request(b);
                }
                OTHER => {
                    let op = self.op(None);
                    return Call::Other(op);
                }
                LATE if !self.late.is_empty() => {
                    let i = self.rng.below(self.late.len() as u64) as usize;
                    let b = if self.rng.chance(70) {
                        self.late.remove(i)
                    } else {
                        self.late[i].clone()
                    };
                    self.last_client = self.client_of(&b).unwrap_or(0);
                    self.last_request = Some(b.clone());
                    return Call::Request(b);
                }
                TWICE if self.last_request.is_some() => {
                    return Call::Request(self.last_request.clone().unwrap());
                }
                ARBITRARY => return self.arbitrary(),
                REGISTER => {
                    if let Some(ci) = self.clients.iter().position(|c| !c.registered) {
                        self.clients[ci].registered = true;
                        return Call::Register(self.clients[ci].id);
                    }
                    let most = if self.extended >= 5 { 8 } else { 4 };
                    if self.clients.len() < most && self.rng.chance(75) {
                        return self.register_new();
                    }
                    let ci = self.any_client();
                    return Call::Register(self.clients[ci].id);
                }
                RESTART => return Call::Restart,
                BURST => {
                    // Enough of one kind to pass ROWS or GONE: all adds of keys never seen,
                    // or all removes of keys known live.
                    let most = self.limits.rows.max(self.limits.gone) as u64 + 2;
                    // From revision 5 the burst can grow to twice this length.
                    let most = if self.extended >= 5 { 2 * most } else { most };
                    self.burst = self.rng.range(1, most) as u32;
                    self.burst_removes = self.rng.chance(40);
                    continue;
                }
                COPY if self.clients.len() < 8 => {
                    // A copied store keeps the installation, a prefix of its log and the
                    // last reply it saw. Later operations fork the log (LLP 1203.000 §5.7 row 4).
                    let ci = self.any_client();
                    let c = &self.clients[ci];
                    let k = self.rng.range(0, c.log.len() as u64) as usize;
                    let copy = Client {
                        id: c.id,
                        registered: c.registered,
                        log: c.log[..k].to_vec(),
                        chains: c.chains[..=k].to_vec(),
                        position: c.position,
                        frontier: c.frontier,
                        acked: c.acked,
                        older: c.older.clone(),
                    };
                    self.clients.push(copy);
                    let ci = self.clients.len() - 1;
                    self.new_ops(ci);
                    let r = self.correct(ci);
                    return self.send(r);
                }
                STOP if self.held * 2 <= MOST_STATES => return self.stop_call(),
                START => {
                    // Starting with the same incarnation simulates a server put back to nothing.
                    let position = if self.rng.chance(50) {
                        0
                    } else {
                        self.near_end()
                    };
                    let incarnation = if self.rng.chance(50) {
                        self.incarnation
                    } else {
                        self.rng.next()
                    };
                    self.restarted(incarnation);
                    return Call::Start {
                        incarnation,
                        position,
                    };
                }
                ACK_ALL if !(self.hold_all && self.extended >= 11) => {
                    let ci = self.any_client();
                    let mut r = self.show_request(ci);
                    r.acknowledged = self.clients[ci].frontier() as u64;
                    r.base = self.clients[ci].position;
                    return self.send(r);
                }
                _ => continue,
            }
        }
    }

    /// A fresh server: no installation is registered. A client of a new incarnation starts again;
    /// one of the same incarnation keeps its log and what it was last shown.
    fn restarted(&mut self, incarnation: u64) {
        let fresh = incarnation != self.incarnation;
        self.incarnation = incarnation;
        self.top_position = 0;
        for c in &mut self.clients {
            c.registered = false;
            if fresh {
                c.log.clear();
                c.chains = vec![wire::chain0(&c.id, incarnation)];
                c.position = 0;
                c.frontier = 0;
                c.acked = 0;
                c.older.clear();
            }
        }
    }

    /// A call whose reply is the same in every carried state.
    fn quiet(&mut self) -> Call {
        let ci = self.any_client();
        match self.rng.below(5) {
            0 if self.clients[ci].registered => Call::Register(self.clients[ci].id),
            1 => {
                let mut b = self.show_request(ci).encode();
                b.push(0);
                Call::Request(b)
            }
            2 => {
                let mut r = self.show_request(ci);
                r.incarnation = r.incarnation.wrapping_add(1);
                Call::Request(r.encode())
            }
            3 => Call::Restart,
            _ => Call::Other(vec![4]),
        }
    }

    /// A call stopped inside (LLP 1203.000 §5.6).
    fn stop_call(&mut self) -> Call {
        // Keep probing after the lost reply so later calls can distinguish the carried states.
        let choice = self.rng.next();
        self.after_stop = self.rng.range(1, 6) as u32;
        if self.rng.chance(30) {
            let op = if self.extended >= 8 && !self.live.is_empty() && self.rng.chance(50) {
                // Appending to a live row makes a duplicate application visible.
                let i = self.rng.below(self.live.len() as u64) as usize;
                let k = self.live.keys().nth(i).unwrap().clone();
                let n = self.rng.range(1, 8) as usize;
                wire::op(wire::APPEND, &k, Some(&vec![b'+'; n]))
            } else if self.rng.chance(20) {
                self.burst_op()
            } else {
                self.op(None)
            };
            return Call::StopOther(op, choice);
        }
        let ci = self.any_client();
        let b = if self.rng.chance(75) {
            self.correct(ci).encode()
        } else {
            self.moved_request(ci)
        };
        Call::StopRequest(b, choice)
    }

    fn send(&mut self, r: Request) -> Call {
        let b = r.encode();
        self.last_client = self
            .clients
            .iter()
            .position(|c| c.id == r.installation)
            .unwrap_or(0);
        self.last_request = Some(b.clone());
        Call::Request(b)
    }

    fn client_of(&self, b: &[u8]) -> Option<usize> {
        let id: [u8; 16] = b.get(9..25)?.try_into().ok()?;
        self.clients.iter().position(|c| c.id == id)
    }

    fn any_client(&mut self) -> usize {
        self.rng.below(self.clients.len() as u64) as usize
    }

    fn register_new(&mut self) -> Call {
        let id: [u8; 16] = match self.rng.below(5) {
            0 if !self.clients.is_empty() => {
                // one byte from an existing installation, at any of its places
                let mut id = self.clients[0].id;
                let at = self.rng.below(16) as usize;
                id[at] ^= 1;
                id
            }
            1 => [0; 16],
            2 => [0xff; 16],
            _ => {
                let a = self.rng.next().to_be_bytes();
                let b = self.rng.next().to_be_bytes();
                let mut id = [0; 16];
                id[..8].copy_from_slice(&a);
                id[8..].copy_from_slice(&b);
                id
            }
        };
        let early = self.extended >= 4 && self.rng.chance(25);
        if !self.clients.iter().any(|c| c.id == id) {
            self.clients.push(Client {
                id,
                registered: !early,
                log: Vec::new(),
                chains: vec![wire::chain0(&id, self.incarnation)],
                position: 0,
                frontier: 0,
                acked: 0,
                older: Vec::new(),
            });
            if early {
                // LLP 1203.000 §5.6: until it is registered, its requests are refused as wrong peer.
                let ci = self.clients.len() - 1;
                let r = self.correct(ci);
                return self.send(r);
            }
        }
        Call::Register(id)
    }

    // ------------------------------------------------------------ requests

    /// "A correct empty request from base 0": what shows the state.
    fn show_request(&self, ci: usize) -> Request {
        let c = &self.clients[ci];
        let f = c.frontier();
        Request {
            incarnation: self.incarnation,
            installation: c.id,
            base: 0,
            acknowledged: c.acked.min(f as u64),
            first: f as u64 + 1,
            chain: c.chains[f],
            ops: Vec::new(),
        }
    }

    fn new_ops(&mut self, ci: usize) {
        let run = self.limits.run as u64;
        if self.bulk != 0 {
            // RUN operations of one kind, so ROWS and GONE are passed within a few
            // requests at any limits: adds of keys never seen, or removes of distinct known-live keys.
            for _ in 0..run {
                let number = self.clients[ci].log.len() as u64 + 1;
                let op = if self.bulk == 1 || self.live.is_empty() {
                    let k = self.fresh_key(Some((ci, number)));
                    self.seen.insert(k.clone());
                    wire::op(wire::ADD, &k, Some(b"t"))
                } else {
                    self.burst_at = (self.burst_at + 1) % self.live.len();
                    let k = self.live.keys().nth(self.burst_at).unwrap().clone();
                    wire::op(wire::REMOVE, &k, None)
                };
                self.clients[ci].push(op);
            }
            return;
        }
        let k = match self.rng.below(8) {
            0 | 1 => 1,
            2 => 2,
            3 => run.saturating_sub(1).max(1),
            4 => run,
            5 => run + 1,
            _ => self.rng.range(1, run),
        };
        for _ in 0..k {
            let number = self.clients[ci].log.len() as u64 + 1;
            let mut op = self.op(Some((ci, number)));
            if op.len() > wire::OP_MAX {
                op.truncate(wire::OP_MAX);
            }
            self.clients[ci].push(op);
        }
    }

    /// A request a correct client could send: any leading part of new operations, a run sent
    /// again above the acknowledgement, an empty run, any acknowledgement and base it is entitled to.
    fn correct(&mut self, ci: usize) -> Request {
        let f = self.clients[ci].frontier();
        let pending = self.clients[ci].log.len() - f;
        if pending == 0 && self.rng.chance(85) || self.rng.chance(30) {
            self.new_ops(ci);
        }
        let c = &self.clients[ci];
        let acked = (c.acked as usize).min(f);
        let start = if self.rng.chance(75) {
            f
        } else {
            self.rng.range(acked as u64, f as u64) as usize
        };
        let avail = (c.log.len() - start).min(self.limits.run as usize);
        let count = match self.rng.below(6) {
            0 => 0,
            1 => avail.min(1),
            2 => self.rng.range(0, avail as u64) as usize,
            _ => avail,
        };
        let top = (f.min(start)) as u64;
        let ack = match self.rng.below(10) {
            0 => 0,
            // Keep every acknowledgement back in histories aimed at the KEPT limit.
            _ if self.hold_all && self.extended >= 11 => acked as u64,
            1 | 2 => acked as u64,
            3 | 4 => self.rng.range(acked as u64, top),
            _ if self.hold_acks => acked as u64,
            _ => top,
        };
        let base = match self.rng.below(10) {
            0 => 0,
            1 => self.rng.range(0, c.position),
            2 if !c.older.is_empty() => {
                let i = self.rng.below(c.older.len() as u64) as usize;
                c.older[i].position.min(c.position)
            }
            _ => c.position,
        };
        Request {
            incarnation: self.incarnation,
            installation: c.id,
            base,
            acknowledged: ack,
            first: start as u64 + 1,
            chain: c.chains[start + count],
            ops: c.log[start..start + count].to_vec(),
        }
    }

    /// A correct request with selected fields of LLP 1203.000 §5.2 changed.
    fn moved_request(&mut self, ci: usize) -> Vec<u8> {
        let mut r = self.correct(ci);
        if self.extended >= 3 && self.rng.chance(40) {
            // Move encoded fields (tag, count, length) last and change the chain after the run
            // so it can be recomputed over the modified operations.
            let a = self.rng.below(10) as usize;
            let mut b = self.rng.below(9) as usize;
            if b >= a {
                b += 1;
            }
            let late = |x: usize| match x {
                0 | 7 | 8 => 2,
                6 => 1,
                _ => 0,
            };
            let (x, y) = if late(a) <= late(b) { (a, b) } else { (b, a) };
            self.moved2 += 1;
            let mut fields = vec![x, y];
            if self.extended >= 4 && self.rng.chance(35) {
                // Pick additional distinct fields and keep the encoded edits last.
                let most = if self.extended >= 6 { 8 } else { 2 };
                for _ in 0..self.rng.range(1, most) {
                    let z = self.rng.below(10) as usize;
                    if !fields.contains(&z) {
                        fields.push(z);
                    }
                }
                fields.sort_by_key(|&f| late(f));
            }
            for f in fields {
                if let Some(bytes) = self.move_field(ci, &mut r, f) {
                    return bytes;
                }
            }
            let bytes = r.encode();
            self.adopt(ci, &r, &bytes);
            return bytes;
        }
        let field = self.rng.below(REQUEST_FIELDS.len() as u64) as usize;
        let before = r.encode();
        let bytes = self
            .move_field(ci, &mut r, field)
            .unwrap_or_else(|| r.encode());
        const HEADER: [usize; 9] = [0, 1, 9, 25, 33, 41, 49, wire::COUNT_AT, wire::COUNT_AT + 2];
        let changed = match field {
            0..=7 => {
                before[HEADER[field]..HEADER[field + 1]] != bytes[HEADER[field]..HEADER[field + 1]]
            }
            8 => {
                // Up to the first changed length, the operation offsets still agree.
                let mut at = wire::COUNT_AT + 2;
                r.ops.iter().any(|op| {
                    let length = at..at + 2;
                    at += 2 + op.len();
                    before.get(length.clone()) != bytes.get(length)
                })
            }
            9 => before[wire::COUNT_AT + 2..] != bytes[wire::COUNT_AT + 2..],
            _ => unreachable!("request field {field}"),
        };
        self.moved[field] += u64::from(changed);
        bytes
    }

    /// A client that sends a run whose chain is its own over operations it had not sent above
    /// its frontier has, from then on, those operations in its log (LLP 1203.000 §5.7: what it has sent).
    fn adopt(&mut self, ci: usize, r: &Request, bytes: &[u8]) {
        let c = &self.clients[ci];
        if r.installation != c.id || r.incarnation != self.incarnation || r.first == 0 {
            return;
        }
        if wire::read_request(bytes, self.limits).is_err() || r.first as usize - 1 > c.log.len() {
            return;
        }
        let mut ch = c.chains[r.first as usize - 1];
        for op in &r.ops {
            ch = wire::chain_next(&ch, op);
        }
        if ch != r.chain {
            return;
        }
        let f = c.frontier();
        let c = &mut self.clients[ci];
        for (i, op) in r.ops.iter().enumerate() {
            let n = r.first as usize + i;
            if n <= f {
                continue;
            }
            if n <= c.log.len() && c.log[n - 1] == *op {
                continue;
            }
            c.log.truncate(n - 1);
            c.chains.truncate(n);
            c.push(op.clone());
        }
    }

    /// Moves one field of `r`. `Some` is the finished packet when the field is moved in the
    /// encoded bytes; `None` when `r` itself was moved.
    fn move_field(&mut self, ci: usize, r: &mut Request, field: usize) -> Option<Vec<u8>> {
        let c = &self.clients[ci];
        let f = c.frontier() as u64;
        let n = r.ops.len() as u64;
        let last = r.first.wrapping_sub(1).wrapping_add(n);
        let other = self.rng.below(self.clients.len() as u64) as usize;
        let o = &self.clients[other];
        let older = if c.older.is_empty() {
            None
        } else {
            Some(c.older[self.rng.below(c.older.len() as u64) as usize])
        };
        let run = self.limits.run;
        match field {
            0 => {
                let mut b = r.encode();
                b[0] = self.rng.pick(&[0, 2, 3, 4, 255]);
                return Some(b);
            }
            1 => {
                let i = self.incarnation;
                r.incarnation = self.rng.pick(&[
                    i.wrapping_add(1),
                    i.wrapping_sub(1),
                    0,
                    u64::MAX,
                    i ^ (1 << 63),
                ]);
            }
            2 => {
                let mut fresh = r.installation;
                fresh[self.rng.below(16) as usize] ^= 0x80;
                r.installation = self.rng.pick(&[o.id, fresh, [0; 16], [0xff; 16]]);
            }
            3 => {
                let mut v = vec![
                    0,
                    self.top_position,
                    self.top_position.wrapping_add(1),
                    c.position.wrapping_add(1),
                    u64::MAX,
                    c.position.saturating_sub(1),
                    o.position,
                ];
                if let Some(s) = older {
                    v.push(s.position);
                }
                r.base = self.rng.pick(&v);
            }
            4 => {
                let mut v = vec![
                    0,
                    f,
                    f + 1,
                    r.first.wrapping_sub(1),
                    r.first,
                    c.acked.saturating_sub(1),
                    c.acked,
                    c.acked + 1,
                    u64::MAX,
                    o.acked,
                    last,
                    last.wrapping_add(1),
                ];
                if let Some(s) = older {
                    v.push(s.acknowledged);
                }
                r.acknowledged = self.rng.pick(&v);
            }
            5 => {
                let mut v = vec![
                    0,
                    1,
                    f,
                    f + 1,
                    f + 2,
                    c.acked,
                    c.acked + 1,
                    u64::MAX,
                    u64::MAX - n.max(1) + 1,
                    (u64::MAX - n).wrapping_add(2),
                    o.frontier + 1,
                    last.wrapping_add(1),
                ];
                if let Some(s) = older {
                    v.push(s.frontier + 1);
                }
                r.first = self.rng.pick(&v);
            }
            6 => {
                let k = (last as usize).min(c.log.len());
                let mut flipped = r.chain;
                flipped[self.rng.below(32) as usize] ^= 1 << self.rng.below(8);
                let mut v = vec![
                    [0; 32],
                    c.chains[0],
                    c.chains[k.saturating_sub(1)],
                    c.chains[k.saturating_add(1).min(c.log.len())],
                    o.chains[o.frontier()],
                    flipped,
                ];
                if let Some(s) = older {
                    v.push(s.chain);
                }
                if self.extended >= 3 && r.first > 0 && r.first - 1 <= c.log.len() as u64 {
                    // Recompute the chain over the modified run from the client's own anchor.
                    let mut ch = c.chains[r.first as usize - 1];
                    for op in &r.ops {
                        ch = wire::chain_next(&ch, op);
                    }
                    v.push(ch);
                    v.push(ch);
                }
                r.chain = self.rng.pick(&v);
            }
            7 => {
                if self.rng.chance(40) {
                    // RUN + 1 real operations, chained as a client would chain them.
                    let start = (r.first as usize)
                        .saturating_sub(1)
                        .min(self.clients[ci].log.len());
                    r.first = start as u64 + 1;
                    while self.clients[ci].log.len() < start + run as usize + 1 {
                        let number = self.clients[ci].log.len() as u64 + 1;
                        let op = self.op(Some((ci, number)));
                        self.clients[ci].push(op[..op.len().min(wire::OP_MAX)].to_vec());
                    }
                    let c = &self.clients[ci];
                    let m = if self.rng.chance(50) {
                        run as usize + 1
                    } else {
                        run as usize
                    };
                    r.ops = c.log[start..start + m].to_vec();
                    r.chain = c.chains[start + m];
                    return Some(r.encode());
                }
                let mut b = r.encode();
                let v = self.rng.pick(&[
                    0,
                    (n as u16).wrapping_sub(1),
                    (n as u16).saturating_add(1),
                    run,
                    run.saturating_add(1),
                    u16::MAX,
                ]);
                b[wire::COUNT_AT..wire::COUNT_AT + 2].copy_from_slice(&v.to_be_bytes());
                return Some(b);
            }
            8 if n > 0 => {
                let i = self.rng.below(n) as usize;
                if self.rng.chance(30) {
                    // an operation one past its bound, chained as a client would chain it.
                    let mut big = r.ops[i].clone();
                    big.resize(wire::OP_MAX + 1, b'x');
                    r.ops[i] = big;
                    let start = (r.first as usize)
                        .saturating_sub(1)
                        .min(self.clients[ci].log.len());
                    let mut ch = self.clients[ci].chains[start];
                    for op in &r.ops {
                        ch = wire::chain_next(&ch, op);
                    }
                    r.chain = ch;
                    return Some(r.encode());
                }
                let len = r.ops[i].len() as u16;
                let at = r.op_length_at(i);
                let mut b = r.encode();
                let v = self.rng.pick(&[
                    0,
                    len.wrapping_sub(1),
                    len + 1,
                    wire::OP_MAX as u16,
                    wire::OP_MAX as u16 + 1,
                    u16::MAX,
                ]);
                b[at..at + 2].copy_from_slice(&v.to_be_bytes());
                return Some(b);
            }
            9 if n > 0 => {
                let i = self.rng.below(n) as usize;
                match self.rng.below(3) {
                    0 if !r.ops[i].is_empty() => {
                        let j = self.rng.below(r.ops[i].len() as u64) as usize;
                        r.ops[i][j] ^= 1 << self.rng.below(8);
                    }
                    1 if n > 1 => {
                        let j = (i + 1 + self.rng.below(n - 1) as usize) % n as usize;
                        r.ops.swap(i, j);
                    }
                    _ => r.ops[i] = self.op(None),
                }
            }
            _ => {
                // no operation to move: the count moved instead
                let mut b = r.encode();
                b[wire::COUNT_AT + 1] = b[wire::COUNT_AT + 1].wrapping_add(1);
                return Some(b);
            }
        }
        None
    }

    fn arbitrary(&mut self) -> Call {
        let ci = self.any_client();
        match self.rng.below(6) {
            0 => {
                let n = self.rng.below(120) as usize;
                Call::Request((0..n).map(|_| self.rng.next() as u8).collect())
            }
            1 => {
                let b = self.correct(ci).encode();
                let cut = self.rng.below(b.len() as u64) as usize;
                Call::Request(b[..cut].to_vec())
            }
            2 => {
                let mut b = self.correct(ci).encode();
                let at = self.rng.below(b.len() as u64) as usize;
                b[at] ^= 1 << self.rng.below(8);
                Call::Request(b)
            }
            3 => {
                let mut b = self.correct(ci).encode();
                b.push(self.rng.next() as u8);
                if self.extended >= 6 && self.rng.chance(10) {
                    // Add a large trailing payload to exercise packet framing.
                    b.resize(b.len() + 70_000 + self.rng.below(300_000) as usize, 0);
                }
                Call::Request(b)
            }
            4 => {
                let n = self.rng.below(12) as usize;
                Call::Other((0..n).map(|_| self.rng.next() as u8).collect())
            }
            _ => {
                let mut op = self.op(None);
                if !op.is_empty() {
                    let at = self.rng.below(op.len() as u64) as usize;
                    op[at] ^= 1 << self.rng.below(8);
                }
                Call::Other(op)
            }
        }
    }

    // ------------------------------------------------------------ operations (LLP 1203.000 §5.3)

    fn fresh_key(&mut self, owner: Option<(usize, u64)>) -> Vec<u8> {
        let k = match (owner, self.rng.below(3)) {
            (Some((ci, number)), 0) => wire::note_key(&self.clients[ci].id, number),
            (_, 1) => {
                self.fresh += 1;
                format!("k{}", self.fresh).into_bytes()
            }
            _ => {
                let names: [&[u8]; 9] = [
                    b"a",
                    b"b",
                    b"B",
                    b"k",
                    b"k1",
                    b"ka",
                    "é".as_bytes(),
                    b"a b",
                    b"~",
                ];
                self.rng.pick(&names).to_vec()
            }
        };
        if self.seen.contains(&k) {
            self.fresh += 1;
            return format!("n{}", self.fresh).into_bytes();
        }
        k
    }

    fn key(&mut self, owner: Option<(usize, u64)>) -> Vec<u8> {
        let k = match self.rng.weighted(&self.key_kinds) {
            0 if !self.live.is_empty() => {
                let i = self.rng.below(self.live.len() as u64) as usize;
                self.live.keys().nth(i).unwrap().clone()
            }
            1 if !self.removed.is_empty() => {
                let i = self.rng.below(self.removed.len() as u64) as usize;
                self.removed.iter().nth(i).unwrap().clone()
            }
            3 => match self.rng.below(3) {
                0 => vec![b'z'; wire::KEY_MAX],
                1 => {
                    // 128 bytes made of two-byte characters
                    "é".repeat(64).into_bytes()
                }
                _ => vec![b'0'],
            },
            _ => self.fresh_key(owner),
        };
        self.seen.insert(k.clone());
        k
    }

    fn title(&mut self, key: &[u8]) -> Vec<u8> {
        let row = self.live.get(key).cloned();
        match self.rng.below(10) {
            0 => Vec::new(),
            1 => vec![b'T'; wire::TITLE_ROW_MAX],
            2 => vec![b'T'; wire::TITLE_ROW_MAX + 1],
            3 => "é".repeat(32).into_bytes(),
            4 => vec![b'T'; wire::TITLE_OP_MAX],
            5 if row.is_some() => row.unwrap().0,
            6 => vec![b'T'; wire::TITLE_ROW_MAX - 1],
            _ => {
                let n = self.rng.range(1, 12) as usize;
                (0..n).map(|_| b'a' + self.rng.below(26) as u8).collect()
            }
        }
    }

    fn append_text(&mut self, key: &[u8]) -> Vec<u8> {
        let body = self.live.get(key).map_or(0, |r| r.1.len());
        let room = wire::BODY_ROW_MAX.saturating_sub(body);
        match self.rng.below(10) {
            0 => Vec::new(),
            1 => vec![b'x'; room],
            2 => vec![b'x'; room + 1],
            3 => vec![b'x'; wire::BODY_ROW_MAX],
            4 => vec![b'x'; wire::TITLE_OP_MAX],
            5 => vec![b'x'; room.saturating_sub(1).max(1)],
            _ => {
                let n = self.rng.range(1, 40) as usize;
                (0..n).map(|_| b'a' + self.rng.below(26) as u8).collect()
            }
        }
    }

    /// An operation of any kind of LLP 1203.000 §5.3's table, or one not readable as an operation.
    fn op(&mut self, owner: Option<(usize, u64)>) -> Vec<u8> {
        let kind = self.rng.weighted(&self.op_kinds);
        if kind == 4 {
            return self.malformed(owner);
        }
        let key = self.key(owner);
        match kind as u8 {
            wire::ADD | wire::REPLACE => {
                let t = self.title(&key);
                wire::op(kind as u8, &key, Some(&t))
            }
            wire::REMOVE => wire::op(wire::REMOVE, &key, None),
            _ => {
                let t = self.append_text(&key);
                wire::op(wire::APPEND, &key, Some(&t))
            }
        }
    }

    fn malformed(&mut self, owner: Option<(usize, u64)>) -> Vec<u8> {
        let key = self.key(owner);
        let tag = self.rng.below(4) as u8;
        let arg: Option<Vec<u8>> = if tag == wire::REMOVE {
            None
        } else {
            Some(b"t".to_vec())
        };
        let good = wire::op(tag, &key, arg.as_deref());
        if self.extended >= 6 && self.rng.chance(3) {
            // Send past the 16-bit length range at the other writer's door.
            let mut g = good;
            g.resize(65_536 + self.rng.below(8_000) as usize, b'x');
            return g;
        }
        match self.rng.below(10) {
            0 => Vec::new(),
            1 => wire::op(self.rng.pick(&[4, 5, 255]), &key, Some(b"t")),
            2 => {
                let mut g = good;
                g.push(0);
                g
            }
            3 => {
                let cut = self.rng.below(good.len() as u64) as usize;
                good[..cut].to_vec()
            }
            4 => wire::op(tag, b"", arg.as_deref()),
            5 => wire::op(tag, &vec![b'z'; wire::KEY_MAX + 1], arg.as_deref()),
            6 => wire::op(tag, &[0xff, 0xfe], arg.as_deref()),
            7 if tag != wire::REMOVE => {
                wire::op(tag, &key, Some(&vec![b'T'; wire::TITLE_OP_MAX + 1]))
            }
            8 if tag != wire::REMOVE => wire::op(tag, &key, Some(&[b'a', 0xc3])),
            _ => {
                // remove with a field after its last
                let mut g = wire::op(wire::REMOVE, &key, None);
                wire::text(&mut g, b"t");
                g
            }
        }
    }

    fn burst_op(&mut self) -> Vec<u8> {
        if self.burst_removes && !self.live.is_empty() {
            // Walks the known live keys in order, so a burst removes distinct keys without
            // learning anything but from replies.
            self.burst_at = (self.burst_at + 1) % self.live.len();
            let k = self.live.keys().nth(self.burst_at).unwrap().clone();
            return wire::op(wire::REMOVE, &k, None);
        }
        self.fresh += 1;
        let k = format!("b{}", self.fresh).into_bytes();
        self.seen.insert(k.clone());
        wire::op(wire::ADD, &k, Some(b"t"))
    }

    // ------------------------------------------------------------ learning from replies

    pub fn learn(&mut self, call: &Call, reply: &[u8]) {
        match call {
            Call::Request(_) => {
                let mut odd = true;
                if let (_, Ok(Reply::Response(resp))) = wire::read_reply(reply, self.limits) {
                    if resp.incarnation == self.incarnation {
                        // Every client of the installation (a copy shares it) reads the reply.
                        let shared: Vec<usize> = if self.extended >= 5 {
                            (0..self.clients.len())
                                .filter(|&i| self.clients[i].id == resp.installation)
                                .collect()
                        } else {
                            self.clients
                                .iter()
                                .position(|c| c.id == resp.installation)
                                .into_iter()
                                .collect()
                        };
                        for ci in shared {
                            let c = &mut self.clients[ci];
                            let f = c.frontier();
                            c.older.push(Shown {
                                position: c.position,
                                frontier: c.frontier,
                                acknowledged: c.acked,
                                chain: c.chains[f],
                            });
                            if c.older.len() > 8 {
                                c.older.remove(0);
                            }
                            c.frontier = resp.frontier;
                            c.acked = resp.acknowledged;
                            if resp.kind == 0 || resp.kind == 3 {
                                c.position = resp.position;
                                odd = false;
                                self.learn_images(&resp);
                            }
                            self.top_position = self.top_position.max(resp.position);
                        }
                    }
                }
                if odd && !self.last_was_show {
                    self.show = Some(self.last_client.min(self.clients.len().saturating_sub(1)));
                }
            }
            Call::Other(_) => {
                if (reply != [1] || self.rng.chance(25)) && self.burst == 0 {
                    self.show = Some(self.any_client());
                }
            }
            Call::Restart => {
                if self.extended >= 5 {
                    // Poll each known installation after restarting.
                    self.show_all = (0..self.clients.len()).collect();
                } else if self.rng.chance(50) {
                    self.show = Some(self.any_client());
                }
            }
            Call::Register(_)
            | Call::Start { .. }
            | Call::StopRequest(..)
            | Call::StopOther(..) => {}
        }
    }

    fn learn_images(&mut self, resp: &wire::Response) {
        if resp.kind == 3 {
            let old: Vec<Vec<u8>> = self.live.keys().cloned().collect();
            self.live.clear();
            for k in old {
                self.removed.insert(k);
            }
        }
        for im in &resp.images {
            self.seen.insert(im.key.clone());
            match &im.row {
                Some(row) => {
                    self.removed.remove(&im.key);
                    self.live.insert(im.key.clone(), row.clone());
                }
                None => {
                    self.live.remove(&im.key);
                    self.removed.insert(im.key.clone());
                }
            }
        }
    }
}
