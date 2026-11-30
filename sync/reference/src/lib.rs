//! Reference server for the numbered wire of LLP 1203.000 §5.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// The four limits of LLP 1203.000 §5.1. Every rule reads its limit from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limits {
    /// RUN: operations in a request.
    pub run: u16,
    /// KEPT: verdicts kept for one installation, and outcomes in a reply.
    pub kept: u16,
    /// ROWS: live rows in the collection, and images in a reply.
    pub rows: u16,
    /// GONE: removed keys a server remembers.
    pub gone: u16,
}

impl Limits {
    pub const V1: Limits = Limits {
        run: 64,
        kept: 192,
        rows: 256,
        gone: 256,
    };
}

// ---- LLP 1203.000 §5.3/LLP 1203.000 §5.4 state pieces --------------------------------------------------

/// A Notes row: a title of at most 64 bytes and a body of at most 256 bytes (LLP 1203.000 §5.3).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Row {
    title: String,
    body: String,
}

/// A kept verdict (LLP 1203.000 §5.2 Outcome): 1 accepted, 2 refused with a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Verdict {
    Accepted,
    Refused(u8),
}

impl Verdict {
    fn byte(self) -> u8 {
        match self {
            Verdict::Accepted => 1,
            Verdict::Refused(_) => 2,
        }
    }
}

/// One installation's kept state (LLP 1203.000 §5.4): frontier, acknowledged, the chain value
/// of every number from acknowledged to frontier, and the verdict of every
/// number above acknowledged through frontier.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Installation {
    frontier: u64,
    acknowledged: u64,
    chains: BTreeMap<u64, [u8; 32]>,
    verdicts: BTreeMap<u64, Verdict>,
}

/// One server. Equal servers answer every later call alike.
/// The check clones and compares carried states, and history searches hash them.
/// The `request_row1_unreadable` failure prints both server snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Server {
    incarnation: u64,
    limits: Limits,
    /// Count of events so far (LLP 1203.000 §5.4).
    position: u64,
    /// Live rows with the position of each last change, by key bytes.
    rows: BTreeMap<String, (Row, u64)>,
    /// Removed keys with the position of each removal; the GONE newest.
    gone: BTreeMap<String, u64>,
    /// Position of the newest dropped removal; 0 when none dropped.
    floor: u64,
    installations: BTreeMap<[u8; 16], Installation>,
    refused_operation: Option<(Vec<u8>, u8)>,
}

// ---- LLP 1203.000 §5.2 hashes -------------------------------------------------------------

/// `chain(0)`: SHA-256 of ASCII `numbered/1/chain`, installation, incarnation.
fn chain0(installation: &[u8; 16], incarnation: u64) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"numbered/1/chain");
    h.update(installation);
    h.update(incarnation.to_be_bytes());
    h.finalize().into()
}

/// `chain(n)` from `chain(n - 1)` and operation `n`'s exact bytes.
fn chain_next(prev: &[u8; 32], operation: &[u8]) -> [u8; 32] {
    let mut inner = Sha256::new();
    inner.update(b"numbered/1/operation");
    inner.update(operation);
    let inner: [u8; 32] = inner.finalize().into();
    let mut h = Sha256::new();
    h.update(prev);
    h.update(inner);
    h.finalize().into()
}

// ---- LLP 1203.000 §5.2 strict reading of a request ----------------------------------------

/// A cursor over the input. Nothing is allocated from a declared length
/// before `take` has shown those bytes present.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    }
    fn u64(&mut self) -> Option<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Some(u64::from_be_bytes(a))
    }
    fn done(&self) -> bool {
        self.at == self.bytes.len()
    }
}

/// A readable request (LLP 1203.000 §5.2). Operations are slices of the input packet.
struct Request<'a> {
    incarnation: u64,
    installation: [u8; 16],
    base: u64,
    acknowledged: u64,
    first: u64,
    chain: [u8; 32],
    operations: Vec<&'a [u8]>,
}

impl Request<'_> {
    /// The run's last number; `first - 1` when the run is empty (LLP 1203.000 §5.2).
    fn last(&self) -> u64 {
        match self.operations.len() {
            0 => self.first - 1,              // first >= 1 in a readable request
            n => self.first + (n as u64 - 1), // shown not to overflow when read
        }
    }
}

/// Reads a request strictly (LLP 1203.000 §5.2). `None` is unreadable (LLP 1203.000 §5.5 row 1):
/// a tag other than 1, a truncated field, an operation count above this
/// server's RUN, an operation length above 4,229, a byte after the last
/// field, a first number of 0, or a last number past 2^64 - 1.
fn read_request<'a>(bytes: &'a [u8], run: u16) -> Option<Request<'a>> {
    let mut r = Reader { bytes, at: 0 };
    if r.u8()? != 1 {
        return None;
    }
    let incarnation = r.u64()?;
    let mut installation = [0u8; 16];
    installation.copy_from_slice(r.take(16)?);
    let base = r.u64()?;
    let acknowledged = r.u64()?;
    let first = r.u64()?;
    let mut chain = [0u8; 32];
    chain.copy_from_slice(r.take(32)?);
    let count = r.u16()?;
    // The count is bounded by this server's RUN (LLP 1203.000 §5.1).
    if count > run {
        return None;
    }
    if first == 0 {
        return None;
    }
    if count > 0 {
        // The last number would pass 2^64 - 1.
        first.checked_add(u64::from(count) - 1)?;
    }
    let mut operations = Vec::new();
    for _ in 0..count {
        let len = r.u16()?;
        if len > 4229 {
            return None;
        }
        operations.push(r.take(usize::from(len))?);
    }
    if !r.done() {
        return None;
    }
    Some(Request {
        incarnation,
        installation,
        base,
        acknowledged,
        first,
        chain,
        operations,
    })
}

// ---- LLP 1203.000 §5.3 the rule for Notes -------------------------------------------------

/// A readable Notes operation (LLP 1203.000 §5.3), fields in the order given.
enum Operation {
    Add { key: String, title: String },
    Replace { key: String, title: String },
    Remove { key: String },
    Append { key: String, text: String },
}

/// Reads one text (u16 length, that many bytes of UTF-8) bounded to
/// `min..=max` bytes. On success returns the text and the rest.
fn read_text(bytes: &[u8], min: usize, max: usize) -> Option<(String, &[u8])> {
    let mut r = Reader { bytes, at: 0 };
    let len = usize::from(r.u16()?);
    if len < min || len > max {
        return None;
    }
    let raw = r.take(len)?;
    let text = std::str::from_utf8(raw).ok()?.to_owned();
    Some((text, &bytes[r.at..]))
}

/// Reads an operation strictly: a tag in 0..=3, a key of 1 to 128 bytes,
/// then the tag's own field (at most 4,096 bytes) and nothing after it.
/// A field over 4,096 bytes is not readable, hence malformed (LLP 1203.000 §5.3).
fn read_operation(bytes: &[u8]) -> Option<Operation> {
    let (tag, rest) = bytes.split_first()?;
    let (key, rest) = read_text(rest, 1, 128)?;
    match tag {
        0 => {
            let (title, rest) = read_text(rest, 0, 4096)?;
            rest.is_empty().then_some(Operation::Add { key, title })
        }
        1 => {
            let (title, rest) = read_text(rest, 0, 4096)?;
            rest.is_empty().then_some(Operation::Replace { key, title })
        }
        2 => rest.is_empty().then_some(Operation::Remove { key }),
        3 => {
            let (text, rest) = read_text(rest, 0, 4096)?;
            rest.is_empty().then_some(Operation::Append { key, text })
        }
        _ => None,
    }
}

/// What a changed verdict changes: one key's new row, or its removal.
enum Change {
    Put { key: String, row: Row },
    Remove { key: String },
}

/// The outcome of judging: a verdict, and for a changed verdict the change.
enum Judged {
    Unchanged,
    Refused(u8),
    Changed(Change),
}

impl Judged {
    fn verdict(&self) -> Verdict {
        match self {
            Judged::Unchanged | Judged::Changed(_) => Verdict::Accepted,
            Judged::Refused(reason) => Verdict::Refused(*reason),
        }
    }
}

// ---- reply writing (LLP 1203.000 §5.2) ----------------------------------------------------

fn write_text(out: &mut Vec<u8>, text: &str) {
    // Every text written is bounded by a rule well under 2^16 bytes.
    let len = u16::try_from(text.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn write_count(out: &mut Vec<u8>, count: usize) {
    // Every count written is bounded by a u16 limit (ROWS or KEPT).
    let count = u16::try_from(count).unwrap_or(u16::MAX);
    out.extend_from_slice(&count.to_be_bytes());
}

/// A refusal packet: tag 3 and a reason (LLP 1203.000 §5.2).
fn refusal(reason: u8) -> Vec<u8> {
    vec![3, reason]
}

/// The bytes the other-writer door returns for a judged operation that
/// made no change: 0 unchanged, or 2 and the reason for a refusal (LLP 1203.000 §5.6).
fn other_bytes(judged: &Judged) -> Vec<u8> {
    match judged {
        Judged::Refused(reason) => vec![2, *reason],
        _ => vec![0],
    }
}

impl Server {
    /// Start (LLP 1203.000 §5.6): a fresh server (LLP 1203.000 §5.4) at a position the suite chose.
    pub fn start(incarnation: u64, limits: Limits, position: u64) -> Self {
        // A limit is at least 1 (LLP 1203.000 §5.1); at 0 the rules below stay total.
        Server {
            incarnation,
            limits,
            position,
            rows: BTreeMap::new(),
            gone: BTreeMap::new(),
            floor: 0,
            installations: BTreeMap::new(),
            refused_operation: None,
        }
    }

    /// Give one operation an additional rule refusal for compatibility checks.
    pub fn with_refused_operation(mut self, operation: Vec<u8>, reason: u8) -> Self {
        self.refused_operation = Some((operation, reason));
        self
    }

    /// Registers an installation (LLP 1203.000 §5.6). One already registered changes nothing.
    pub fn register(&mut self, installation: [u8; 16]) {
        if self.installations.contains_key(&installation) {
            return;
        }
        let mut chains = BTreeMap::new();
        chains.insert(0, chain0(&installation, self.incarnation));
        self.installations.insert(
            installation,
            Installation {
                frontier: 0,
                acknowledged: 0,
                chains,
                verdicts: BTreeMap::new(),
            },
        );
    }

    /// Judges operation bytes by `apply` (LLP 1203.000 §5.3) without changing anything.
    /// Bytes that are not a Notes operation are refused malformed (4);
    /// a removed key is absent here (LLP 1203.000 §5.4). Rows are checked in table order.
    fn judge(&self, operation: &[u8]) -> Judged {
        if let Some((bytes, reason)) = &self.refused_operation {
            if bytes == operation {
                return Judged::Refused(*reason);
            }
        }
        let Some(operation) = read_operation(operation) else {
            return Judged::Refused(4);
        };
        match operation {
            Operation::Add { key, title } => {
                if title.len() > 64 {
                    Judged::Refused(1)
                } else if self.rows.contains_key(&key) {
                    Judged::Refused(3)
                } else if self.rows.len() >= usize::from(self.limits.rows) {
                    Judged::Refused(7)
                } else {
                    Judged::Changed(Change::Put {
                        key,
                        row: Row {
                            title,
                            body: String::new(),
                        },
                    })
                }
            }
            Operation::Replace { key, title } => {
                if title.len() > 64 {
                    Judged::Refused(1)
                } else if let Some((row, _)) = self.rows.get(&key) {
                    if row.title == title {
                        Judged::Unchanged
                    } else {
                        Judged::Changed(Change::Put {
                            key,
                            row: Row {
                                title,
                                body: row.body.clone(),
                            },
                        })
                    }
                } else {
                    Judged::Refused(2)
                }
            }
            Operation::Remove { key } => {
                if self.rows.contains_key(&key) {
                    Judged::Changed(Change::Remove { key })
                } else {
                    Judged::Unchanged
                }
            }
            Operation::Append { key, text } => {
                if let Some((row, _)) = self.rows.get(&key) {
                    if text.is_empty() {
                        Judged::Unchanged
                    } else if row.body.len() + text.len() > 256 {
                        Judged::Refused(6)
                    } else {
                        let mut body = row.body.clone();
                        body.push_str(&text);
                        Judged::Changed(Change::Put {
                            key,
                            row: Row {
                                title: row.title.clone(),
                                body,
                            },
                        })
                    }
                } else {
                    Judged::Refused(2)
                }
            }
        }
    }

    /// Makes a judged change at `position`: the row or removal takes it
    /// (LLP 1203.000 §5.5 Deciding, LLP 1203.000 §5.6). The GONE window and `floor` are maintained
    /// after every removal, at either door (LLP 1203.000 §5.4); an add of a removed
    /// key forgets its removal and leaves `floor` as it was.
    fn commit(&mut self, change: Change, position: u64) {
        match change {
            Change::Put { key, row } => {
                self.gone.remove(&key);
                self.rows.insert(key, (row, position));
            }
            Change::Remove { key } => {
                self.rows.remove(&key);
                self.gone.insert(key, position);
                while self.gone.len() > usize::from(self.limits.gone) {
                    // Positions are one apart, so the oldest is unique.
                    let oldest = self
                        .gone
                        .iter()
                        .min_by_key(|&(_, &pos)| pos)
                        .map(|(key, &pos)| (key.clone(), pos));
                    match oldest {
                        Some((key, pos)) => {
                            self.gone.remove(&key);
                            self.floor = pos;
                        }
                        None => break,
                    }
                }
            }
        }
    }

    /// The header every response carries (LLP 1203.000 §5.2, LLP 1203.000 §5.5 Answering): the
    /// request's incarnation, installation and base, then the server's
    /// position and the installation's frontier, acknowledged and chain
    /// at frontier, from the state at the time of answering.
    fn response_header(
        &self,
        kind: u8,
        incarnation: u64,
        installation: &[u8; 16],
        base: u64,
    ) -> Vec<u8> {
        let (frontier, acknowledged, chain) = match self.installations.get(installation) {
            Some(inst) => (
                inst.frontier,
                inst.acknowledged,
                // Kept by LLP 1203.000 §5.4 (frontier >= acknowledged); the fallback
                // only keeps this function total.
                inst.chains
                    .get(&inst.frontier)
                    .copied()
                    .unwrap_or_else(|| chain0(installation, self.incarnation)),
            ),
            None => (0, 0, chain0(installation, self.incarnation)),
        };
        let mut out = Vec::new();
        out.push(2);
        out.push(kind);
        out.extend_from_slice(&incarnation.to_be_bytes());
        out.extend_from_slice(installation);
        out.extend_from_slice(&base.to_be_bytes());
        out.extend_from_slice(&self.position.to_be_bytes());
        out.extend_from_slice(&frontier.to_be_bytes());
        out.extend_from_slice(&acknowledged.to_be_bytes());
        out.extend_from_slice(&chain);
        out
    }

    /// A gap (1), mismatch (2) or stale (4) response: no image, no outcome (LLP 1203.000 §5.5).
    fn bare_response(&self, kind: u8, req: &Request<'_>) -> Vec<u8> {
        let mut out = self.response_header(kind, req.incarnation, &req.installation, req.base);
        write_count(&mut out, 0);
        write_count(&mut out, 0);
        out
    }

    /// Answers after deciding (LLP 1203.000 §5.5 Answering), from the state after deciding.
    fn answer(&self, req: &Request<'_>) -> Vec<u8> {
        let Some(inst) = self.installations.get(&req.installation) else {
            return refusal(2); // unreachable: row 2 has passed
        };
        // The kept verdicts of every number above acknowledged through
        // frontier, as first decided, in ascending number.
        let outcomes: Vec<(u64, Verdict)> = inst
            .verdicts
            .iter()
            .filter(|&(&n, _)| n > inst.acknowledged && n <= inst.frontier)
            .map(|(&n, &v)| (n, v))
            .collect();
        // Owed keys: live or removed, last change above the request's base.
        // `String` order is byte order, as LLP 1203.000 §5.2 requires.
        let mut owed: BTreeMap<&String, Option<&Row>> = BTreeMap::new();
        for (key, (row, pos)) in &self.rows {
            if *pos > req.base {
                owed.insert(key, Some(row));
            }
        }
        for (key, pos) in &self.gone {
            if *pos > req.base {
                owed.insert(key, None);
            }
        }
        let whole = req.base < self.floor || owed.len() > usize::from(self.limits.rows);
        let mut out = self.response_header(
            if whole { 3 } else { 0 },
            req.incarnation,
            &req.installation,
            req.base,
        );
        if whole {
            // Every live row and no removal.
            write_count(&mut out, self.rows.len());
            for (key, (row, _)) in &self.rows {
                write_text(&mut out, key);
                out.push(1);
                // The row in its codec: title, then body (LLP 1203.000 §5.3).
                write_text(&mut out, &row.title);
                write_text(&mut out, &row.body);
            }
        } else {
            write_count(&mut out, owed.len());
            for (key, row) in owed {
                write_text(&mut out, key);
                match row {
                    Some(row) => {
                        out.push(1);
                        write_text(&mut out, &row.title);
                        write_text(&mut out, &row.body);
                    }
                    None => out.push(0),
                }
            }
        }
        write_count(&mut out, outcomes.len());
        for (number, verdict) in outcomes {
            out.extend_from_slice(&number.to_be_bytes());
            out.push(verdict.byte());
            if let Verdict::Refused(reason) = verdict {
                out.push(reason);
            }
        }
        out
    }
}

impl Server {
    /// One request (LLP 1203.000 §5.5): any bytes in, the reply's bytes out, a response or a refusal.
    pub fn request(&mut self, bytes: &[u8]) -> Vec<u8> {
        // Row 1: the packet is unreadable.
        let Some(req) = read_request(bytes, self.limits.run) else {
            return refusal(1);
        };
        // Row 2: another incarnation, or an installation not registered.
        if req.incarnation != self.incarnation {
            return refusal(2);
        }
        let Some(inst) = self.installations.get(&req.installation) else {
            return refusal(2);
        };
        let frontier = inst.frontier;
        let acknowledged = inst.acknowledged;
        // The rows below are taken in LLP 1203.000 §5.5 table order.
        // Row 3: base above position; or the request's acknowledged above
        // frontier or above first number - 1.
        if req.base > self.position
            || req.acknowledged > frontier
            || req.acknowledged > req.first - 1
        {
            return refusal(3);
        }
        // Row 4: first number - 1 above frontier. Readable gives first >= 1.
        if req.first - 1 > frontier {
            return self.bare_response(1, &req);
        }
        // Row 5: first number - 1 below the stored acknowledged: stale.
        if req.first - 1 < acknowledged {
            return self.bare_response(4, &req);
        }
        // Row 6: a chain disagreement. Every run number up to frontier is
        // compared with its kept value, and the run's last number
        // (first - 1 when empty) with the request's chain.
        let greater = acknowledged.max(req.acknowledged);
        let Some(&start) = inst.chains.get(&(req.first - 1)) else {
            return self.bare_response(2, &req); // unreachable; kept total
        };
        let mut computed: Vec<[u8; 32]> = Vec::new();
        let mut prev = start;
        for operation in &req.operations {
            prev = chain_next(&prev, operation);
            computed.push(prev);
        }
        for (i, chain) in computed.iter().enumerate() {
            let number = req.first + i as u64; // shown not to overflow when read
            if number <= frontier && inst.chains.get(&number) != Some(chain) {
                return self.bare_response(2, &req);
            }
        }
        // At the run's last number (first - 1 when empty) against the request's.
        let end = computed.last().copied().unwrap_or(start);
        if end != req.chain {
            return self.bare_response(2, &req);
        }
        // Row 7: position plus the count of numbers above frontier passes
        // 2^64 - 1. `last` is first - 1 for an empty run, which rows above
        // have placed at or below frontier, so the count is then 0.
        let last = req.last();
        let new_count = last.saturating_sub(frontier);
        if u128::from(self.position) + u128::from(new_count) > u128::from(u64::MAX) {
            return refusal(5);
        }
        // Row 8: the run's last number, or frontier if greater, is more
        // than KEPT above the greater of the stored acknowledged and the
        // request's (counted after the request's acknowledgement, LLP 1203.000 §5.9).
        let top = last.max(frontier);
        if u128::from(top) > u128::from(greater) + u128::from(self.limits.kept) {
            return refusal(4);
        }
        // Row 9: decide, then answer. Deciding first advances the
        // stored acknowledgement to the greater of itself and the
        // request's, dropping verdicts at or below it and chain values
        // below it (LLP 1203.000 §5.5 Deciding).
        if let Some(inst) = self.installations.get_mut(&req.installation) {
            inst.acknowledged = greater;
            inst.chains.retain(|&n, _| n >= greater);
            inst.verdicts.retain(|&n, _| n > greater);
        }
        // Then each number above frontier, in order.
        for ((i, operation), chain) in req.operations.iter().enumerate().zip(computed.iter()) {
            let number = req.first + i as u64;
            if number <= frontier {
                continue; // already decided; its first verdict stands
            }
            // Row 7 has shown this cannot pass 2^64 - 1.
            let Some(position) = self.position.checked_add(1) else {
                break;
            };
            self.position = position;
            let judged = self.judge(operation);
            let verdict = judged.verdict();
            if let Judged::Changed(change) = judged {
                self.commit(change, position);
            }
            if let Some(inst) = self.installations.get_mut(&req.installation) {
                inst.chains.insert(number, *chain);
                inst.verdicts.insert(number, verdict);
                inst.frontier = number;
            }
        }
        self.answer(&req)
    }

    /// Another writer's change (LLP 1203.000 §5.6): an operation's bytes in; out, one byte
    /// (0 unchanged, 1 changed, 2 refused), followed by the reason byte for a refusal.
    pub fn other(&mut self, operation: &[u8]) -> Vec<u8> {
        // Judged as ever; at position 2^64 - 1 only a change that would
        // change a row becomes 2 with reason 5, and is not made (LLP 1203.000 §5.6).
        match self.judge(operation) {
            Judged::Changed(change) => match self.position.checked_add(1) {
                Some(position) => {
                    self.position = position;
                    self.commit(change, position);
                    vec![1]
                }
                None => vec![2, 5],
            },
            judged => other_bytes(&judged),
        }
    }

    /// A restart (LLP 1203.000 §5.6).
    pub fn restart(&mut self) {
        // Nothing in LLP 1203.000 §5.4 is lost.
    }

    /// A request stopped inside (LLP 1203.000 §5.6): its reply is lost, then a restart. The call is left
    /// whole or absent, and which is this server's to say: whole when `choice` is odd.
    pub fn stopped_request(&mut self, bytes: &[u8], choice: u64) {
        if choice % 2 == 1 {
            let _ = self.request(bytes);
        }
        self.restart();
    }

    /// Another writer's change stopped inside (LLP 1203.000 §5.6): whole when `choice` is odd.
    pub fn stopped_other(&mut self, operation: &[u8], choice: u64) {
        if choice % 2 == 1 {
            let _ = self.other(operation);
        }
        self.restart();
    }
}

#[cfg(test)]
mod tests;
