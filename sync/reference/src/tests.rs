//! Tests written against LLP 1203.000 §5. They are unit tests so a server
//! can be placed at `position = 2^64 - 1` (the exhausted rows cannot be
//! reached by counting calls) and so state can be checked directly.

use super::*;

const INC: u64 = 7;
const INST: [u8; 16] = [1u8; 16];
const INST2: [u8; 16] = [2u8; 16];
const SMALL: Limits = Limits {
    run: 2,
    kept: 4,
    rows: 2,
    gone: 2,
};

#[test]
fn server_starts_only_through_the_start_door() {
    use std::any::Any;

    // An inherent constructor takes precedence over this trait method.
    trait StartOnly {
        fn new() {}
    }
    impl StartOnly for Server {}
    let resolved: &dyn Any = &Server::new;
    let fallback: &dyn Any = &<Server as StartOnly>::new;
    assert_eq!(
        resolved.type_id(),
        fallback.type_id(),
        "Server exposes a second constructor"
    );
}

// ---- operation and request building (tests only) -----------------------------

fn text_field(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
    out
}

fn op_add(key: &str, title: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(text_field(key.as_bytes()));
    out.extend(text_field(title.as_bytes()));
    out
}

fn op_replace(key: &str, title: &str) -> Vec<u8> {
    let mut out = vec![1];
    out.extend(text_field(key.as_bytes()));
    out.extend(text_field(title.as_bytes()));
    out
}

fn op_remove(key: &str) -> Vec<u8> {
    let mut out = vec![2];
    out.extend(text_field(key.as_bytes()));
    out
}

fn op_append(key: &str, text: &str) -> Vec<u8> {
    let mut out = vec![3];
    out.extend(text_field(key.as_bytes()));
    out.extend(text_field(text.as_bytes()));
    out
}

/// An operation with raw (possibly invalid) key/title fields.
fn op_raw(tag: u8, key: &[u8], rest: Option<&[u8]>) -> Vec<u8> {
    let mut out = vec![tag];
    out.extend(text_field(key));
    if let Some(rest) = rest {
        out.extend(text_field(rest));
    }
    out
}

fn enc_request(
    incarnation: u64,
    installation: [u8; 16],
    base: u64,
    acknowledged: u64,
    first: u64,
    chain: [u8; 32],
    operations: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = vec![1u8];
    out.extend_from_slice(&incarnation.to_be_bytes());
    out.extend_from_slice(&installation);
    out.extend_from_slice(&base.to_be_bytes());
    out.extend_from_slice(&acknowledged.to_be_bytes());
    out.extend_from_slice(&first.to_be_bytes());
    out.extend_from_slice(&chain);
    out.extend_from_slice(&(operations.len() as u16).to_be_bytes());
    for operation in operations {
        out.extend_from_slice(&(operation.len() as u16).to_be_bytes());
        out.extend_from_slice(operation);
    }
    out
}

/// A small client-side log: operations in number order (1-based) with the
/// chain value at every number, so tests can build valid requests,
/// replays and overlaps with correct chains.
struct Log {
    incarnation: u64,
    installation: [u8; 16],
    operations: Vec<Vec<u8>>,
    chains: Vec<[u8; 32]>, // chains[n] is the chain at number n; chains[0] first
}

impl Log {
    fn new(incarnation: u64, installation: [u8; 16]) -> Self {
        Log {
            incarnation,
            installation,
            operations: Vec::new(),
            chains: vec![chain0(&installation, incarnation)],
        }
    }

    fn push(&mut self, operation: Vec<u8>) {
        let next = chain_next(self.chains.last().unwrap(), &operation);
        self.operations.push(operation);
        self.chains.push(next);
    }

    /// A request for numbers `first ..= first + count - 1` of this log
    /// (count may be 0), with the correct chain at the run's end.
    fn request(&self, base: u64, acknowledged: u64, first: u64, count: u64) -> Vec<u8> {
        let start = (first - 1) as usize;
        let ops: Vec<Vec<u8>> = self.operations[start..start + count as usize].to_vec();
        enc_request(
            self.incarnation,
            self.installation,
            base,
            acknowledged,
            first,
            self.chains[start + count as usize],
            &ops,
        )
    }
}

// ---- a strict reader of responses and refusals (tests only) ------------------

#[derive(Debug, PartialEq)]
enum Reply {
    Refusal(u8),
    Response(Resp),
}

#[derive(Debug, PartialEq)]
struct Resp {
    kind: u8,
    incarnation: u64,
    installation: [u8; 16],
    base: u64,
    position: u64,
    frontier: u64,
    acknowledged: u64,
    chain: [u8; 32],
    images: Vec<(String, Option<(String, String)>)>,
    outcomes: Vec<(u64, u8, Option<u8>)>,
}

struct Cur<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u64(&mut self) -> Option<u64> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8)?);
        Some(u64::from_be_bytes(a))
    }
    fn text(&mut self, min: usize, max: usize) -> Option<String> {
        let len = usize::from(self.u16()?);
        if !(min..=max).contains(&len) {
            return None;
        }
        std::str::from_utf8(self.take(len)?).ok().map(str::to_owned)
    }
}

/// Strictly reads a reply under `limits`: exact fields in order, no
/// trailing byte, counts within ROWS/KEPT, image keys strictly ascending
/// by bytes, outcome numbers strictly ascending, reason present exactly
/// for verdict 2 and never 5 in an outcome (LLP 1203.000 §5.2, LLP 1203.000 §5.3).
fn parse_reply(bytes: &[u8], limits: Limits) -> Option<Reply> {
    let mut c = Cur { bytes, at: 0 };
    match c.u8()? {
        3 => {
            let reason = c.u8()?;
            if !(1..=5).contains(&reason) || c.at != bytes.len() {
                return None;
            }
            Some(Reply::Refusal(reason))
        }
        2 => {
            let kind = c.u8()?;
            if kind > 4 {
                return None;
            }
            let incarnation = c.u64()?;
            let mut installation = [0u8; 16];
            installation.copy_from_slice(c.take(16)?);
            let base = c.u64()?;
            let position = c.u64()?;
            let frontier = c.u64()?;
            let acknowledged = c.u64()?;
            let mut chain = [0u8; 32];
            chain.copy_from_slice(c.take(32)?);
            let image_count = c.u16()?;
            if image_count > limits.rows {
                return None;
            }
            let mut images = Vec::new();
            let mut prev_key: Option<String> = None;
            for _ in 0..image_count {
                let key = c.text(1, 128)?;
                if prev_key.as_deref() >= Some(key.as_str()) {
                    return None;
                }
                prev_key = Some(key.clone());
                let row = match c.u8()? {
                    0 => None,
                    1 => Some((c.text(0, 64)?, c.text(0, 256)?)),
                    _ => return None,
                };
                images.push((key, row));
            }
            if (kind == 1 || kind == 2 || kind == 4) && !images.is_empty() {
                return None; // gap/mismatch/stale carry no image
            }
            let outcome_count = c.u16()?;
            if outcome_count > limits.kept {
                return None;
            }
            let mut outcomes = Vec::new();
            let mut prev_number: Option<u64> = None;
            for _ in 0..outcome_count {
                let number = c.u64()?;
                if prev_number >= Some(number) {
                    return None;
                }
                prev_number = Some(number);
                let verdict = c.u8()?;
                let reason = match verdict {
                    1 => None,
                    2 => {
                        let r = c.u8()?;
                        if ![1u8, 2, 3, 4, 6, 7].contains(&r) {
                            return None;
                        }
                        Some(r)
                    }
                    _ => return None,
                };
                outcomes.push((number, verdict, reason));
            }
            if (kind == 1 || kind == 2 || kind == 4) && !outcomes.is_empty() {
                return None; // gap/mismatch/stale carry no outcome
            }
            if c.at != bytes.len() {
                return None;
            }
            Some(Reply::Response(Resp {
                kind,
                incarnation,
                installation,
                base,
                position,
                frontier,
                acknowledged,
                chain,
                images,
                outcomes,
            }))
        }
        _ => None,
    }
}

fn expect_response(reply: &[u8], limits: Limits) -> Resp {
    match parse_reply(reply, limits) {
        Some(Reply::Response(resp)) => resp,
        other => panic!("expected a readable response, got {other:?} from {reply:?}"),
    }
}

fn fresh(limits: Limits) -> (Server, Log) {
    let mut server = Server::start(INC, limits, 0);
    server.register(INST);
    (server, Log::new(INC, INST))
}

// ---- LLP 1203.000 §5.3 the rule table, through the other-writer door ----------------------

#[test]
fn rule_table_rows() {
    let mut s = Server::start(INC, Limits::V1, 0);
    // add: changed, title and empty body; position 1, row stamped 1.
    assert_eq!(s.other(&op_add("a", "ta")), [1]);
    assert_eq!(s.position, 1);
    assert_eq!(
        s.rows["a"].0,
        Row {
            title: "ta".into(),
            body: String::new()
        }
    );
    assert_eq!(s.rows["a"].1, 1);
    // add: title of exactly 64 accepted, 65 refused (1).
    assert_eq!(s.other(&op_add("b", &"t".repeat(64))), [1]);
    assert_eq!(s.other(&op_add("c", &"t".repeat(65))), [2, 1]);
    // add: key present refused (3).
    assert_eq!(s.other(&op_add("a", "x")), [2, 3]);
    // replace: missing (2); equal title unchanged; new title changed, body kept.
    assert_eq!(s.other(&op_replace("zz", "x")), [2, 2]);
    assert_eq!(s.other(&op_append("a", "body")), [1]);
    assert_eq!(s.other(&op_replace("a", "ta")), [0]);
    assert_eq!(s.other(&op_replace("a", "tb")), [1]);
    assert_eq!(
        s.rows["a"].0,
        Row {
            title: "tb".into(),
            body: "body".into()
        }
    );
    assert_eq!(s.other(&op_replace("a", &"t".repeat(65))), [2, 1]);
    // append: missing (2); empty unchanged; up to 256 together; over refused (6).
    assert_eq!(s.other(&op_append("zz", "x")), [2, 2]);
    assert_eq!(s.other(&op_append("a", "")), [0]);
    assert_eq!(s.other(&op_append("a", &"x".repeat(252))), [1]); // 4 + 252 = 256
    assert_eq!(s.other(&op_append("a", "y")), [2, 6]); // 257 together
                                                       // remove: absent unchanged (LLP 1203.000 §5.9); present changed; removed again unchanged.
    assert_eq!(s.other(&op_remove("zz")), [0]);
    assert_eq!(s.other(&op_remove("a")), [1]);
    assert_eq!(s.other(&op_remove("a")), [0]);
    // A removed key is absent to apply, and an add of it makes it live (LLP 1203.000 §5.4).
    assert_eq!(s.other(&op_replace("a", "t")), [2, 2]);
    assert_eq!(s.other(&op_append("a", "t")), [2, 2]);
    assert_eq!(s.other(&op_add("a", "new")), [1]);
    assert!(!s.gone.contains_key("a"));
    // Refused or unchanged changes by another writer do not advance (LLP 1203.000 §5.9).
    let before = s.position;
    assert_eq!(s.other(&op_remove("nope")), [0]);
    assert_eq!(s.other(&op_add("a", "dup")), [2, 3]);
    assert_eq!(s.position, before);
}

#[test]
fn rule_table_malformed() {
    let mut s = Server::start(INC, Limits::V1, 0);
    for bad in [
        Vec::new(),                          // no tag
        vec![9],                             // tag out of range
        op_raw(0, b"", Some(b"t")),          // key of 0 bytes
        op_raw(0, &[b'k'; 129], Some(b"t")), // key of 129 bytes
        op_raw(0, &[0xff], Some(b"t")),      // key not UTF-8
        op_raw(0, b"k", Some(&[0xff])),      // title not UTF-8
        vec![2, 0, 1, b'k', 0],              // byte after remove's key
        vec![0, 0, 1, b'k', 0, 9, b'x'],     // title length past the bytes
        op_raw(2, b"k", Some(b"t")),         // remove has no more fields
    ] {
        assert_eq!(s.other(&bad), [2, 4], "malformed: {bad:?}");
        assert_eq!(s.position, 0);
    }
    // A key of exactly 128 bytes is readable.
    assert_eq!(s.other(&op_raw(2, &[b'k'; 128], None)), [0]);
    // Title field over 4,096 bytes: malformed, not title-too-long (LLP 1203.000 §5.3).
    assert_eq!(s.other(&op_raw(0, b"k", Some(&[b't'; 4097]))), [2, 4]);
    assert_eq!(s.other(&op_raw(3, b"k", Some(&[b't'; 4097]))), [2, 4]);
    // Title field of exactly 4,096 is readable, then title-too-long (add)
    // or missing/body-too-long as the row's order gives (append).
    assert_eq!(s.other(&op_raw(0, b"k", Some(&[b't'; 4096]))), [2, 1]);
    assert_eq!(s.other(&op_add("k", "t")), [1]);
    assert_eq!(s.other(&op_raw(3, b"k", Some(&[b't'; 4096]))), [2, 6]);
}

#[test]
fn rule_table_orders() {
    let long = "t".repeat(65);
    // add: title-too-long before exists; exists before full; title before full.
    let mut s = Server::start(INC, SMALL, 0); // ROWS = 2
    assert_eq!(s.other(&op_add("a", "ta")), [1]);
    assert_eq!(s.other(&op_add("a", &long)), [2, 1]);
    assert_eq!(s.other(&op_add("b", "tb")), [1]); // now full
    assert_eq!(s.other(&op_add("a", "ok")), [2, 3]);
    assert_eq!(s.other(&op_add("c", &long)), [2, 1]);
    assert_eq!(s.other(&op_add("c", "ok")), [2, 7]);
    // replace: title-too-long before missing.
    assert_eq!(s.other(&op_replace("zz", &long)), [2, 1]);
    assert_eq!(s.other(&op_replace("zz", "ok")), [2, 2]);
    // append: missing before empty; empty (unchanged) before body-too-long.
    assert_eq!(s.other(&op_append("zz", "")), [2, 2]);
    assert_eq!(s.other(&op_append("a", &"x".repeat(256))), [1]);
    assert_eq!(s.other(&op_append("a", "")), [0]);
    assert_eq!(s.other(&op_append("a", "x")), [2, 6]);
    // malformed before every row: unreadable beats title-too-long.
    assert_eq!(s.other(&op_raw(0, &[0xff], Some(long.as_bytes()))), [2, 4]);
}

// ---- LLP 1203.000 §5.5 the request table ---------------------------------------------------

/// A server where numbers 1..=3 are decided (add a, append a, remove zz):
/// position 3, frontier 3, acknowledged 0.
fn decided3(limits: Limits) -> (Server, Log) {
    let (mut s, mut log) = fresh(limits);
    log.push(op_add("a", "ta"));
    log.push(op_append("a", "hi"));
    log.push(op_remove("zz"));
    // SMALL has RUN 2, so decide in two requests.
    let n = u64::from(limits.run).min(3);
    let reply = s.request(&log.request(0, 0, 1, n));
    assert_eq!(expect_response(&reply, limits).kind, 0);
    if n < 3 {
        let base = s.position;
        let reply = s.request(&log.request(base, 0, 1 + n, 3 - n));
        assert_eq!(expect_response(&reply, limits).kind, 0);
    }
    assert_eq!((s.position, s.installations[&INST].frontier), (3, 3));
    (s, log)
}

#[test]
fn request_row1_unreadable() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("a", "ta"));
    let valid = log.request(0, 0, 1, 1);
    let before = s.clone();
    let mut truncated = valid.clone();
    truncated.pop();
    let mut trailing = valid.clone();
    trailing.push(0);
    let zero32 = [0u8; 32];
    for bad in [
        Vec::new(),
        vec![2],
        truncated,
        trailing,
        // operation count RUN + 1 (65 at V1)
        enc_request(INC, INST, 0, 0, 1, zero32, &vec![Vec::new(); 65]),
        // an operation length of 4,230
        enc_request(INC, INST, 0, 0, 1, zero32, &[vec![0u8; 4230]]),
        // first number 0
        enc_request(INC, INST, 0, 0, 0, zero32, &[]),
        // last number would pass 2^64 - 1
        enc_request(INC, INST, 0, 0, u64::MAX, zero32, &[Vec::new(), Vec::new()]),
    ] {
        assert_eq!(s.request(&bad), [3, 1]);
        assert_eq!(s, before, "rows 1-8 change nothing");
    }
    // Boundaries that stay readable: an operation of exactly 4,229 bytes
    // (then refused as an operation, verdict 2 reason 4, log not stopped).
    let mut s2 = s.clone();
    let mut log2 = Log::new(INC, INST);
    log2.push(vec![0u8; 4229]);
    let resp = expect_response(&s2.request(&log2.request(0, 0, 1, 1)), Limits::V1);
    assert_eq!(resp.outcomes, [(1, 2, Some(4))]);
    // first = 2^64 - 1 with 0 or 1 operations is readable (then a gap).
    for count in [0u64, 1] {
        let ops = vec![Vec::new(); count as usize];
        let reply = s.request(&enc_request(INC, INST, 0, 0, u64::MAX, zero32, &ops));
        assert_eq!(expect_response(&reply, Limits::V1).kind, 1);
        assert_eq!(s, before);
    }
}

#[test]
fn request_row2_wrong_peer_and_order_1_2() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("a", "ta"));
    let before = s.clone();
    let ops = [op_add("a", "ta")];
    let chain = log.chains[1];
    // Another incarnation; an installation not registered.
    assert_eq!(
        s.request(&enc_request(INC + 1, INST, 0, 0, 1, chain, &ops)),
        [3, 2]
    );
    assert_eq!(
        s.request(&enc_request(INC, INST2, 0, 0, 1, chain, &ops)),
        [3, 2]
    );
    // Pair (1,2): unreadable and wrong peer gets unreadable.
    let mut bad = enc_request(INC + 1, INST, 0, 0, 1, chain, &ops);
    bad.push(0);
    assert_eq!(s.request(&bad), [3, 1]);
    assert_eq!(s, before);
}

#[test]
fn request_row3_wrong_base_and_orders() {
    let (mut s, log) = decided3(Limits::V1); // position = frontier = 3
    let before = s.clone();
    // base above position.
    assert_eq!(s.request(&log.request(4, 0, 4, 0)), [3, 3]);
    // The request's acknowledged above first number - 1 alone
    // (2 <= frontier 3, base 0 <= position, first - 1 = 1).
    assert_eq!(s.request(&log.request(0, 2, 2, 1)), [3, 3]);
    // The request's acknowledged above frontier (also a gap shape;
    // row 3 precedes row 4): frontier 3, acknowledged 4 <= first - 1 = 4.
    assert_eq!(
        s.request(&enc_request(INC, INST, 0, 4, 5, log.chains[3], &[])),
        [3, 3]
    );
    assert_eq!(s, before);
    // No comparison with base remains: acknowledged (2) above base (1)
    // decides, as does base == position with acknowledged == frontier
    // == first - 1.
    let resp = expect_response(&s.request(&log.request(1, 2, 4, 0)), Limits::V1);
    assert_eq!(resp.kind, 0);
    assert_eq!(resp.acknowledged, 2);
    let resp = expect_response(&s.request(&log.request(3, 3, 4, 0)), Limits::V1);
    assert_eq!(resp.kind, 0);
    assert!(resp.outcomes.is_empty());
    assert_eq!(s.installations[&INST].acknowledged, 3);
    // Pair (2,3): wrong peer and wrong base gets wrong peer.
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("a", "ta"));
    assert_eq!(
        expect_response(&s.request(&log.request(0, 0, 1, 1)), Limits::V1).kind,
        0
    );
    assert_eq!(s.other(&op_add("b", "tb")), [1]);
    assert_eq!(
        s.request(&enc_request(INC + 1, INST, 99, 0, 1, log.chains[0], &[])),
        [3, 2]
    );
    // Pair (3,4): wrong base and gap gets wrong base.
    assert_eq!(
        s.request(&enc_request(INC, INST, 99, 0, 50, log.chains[0], &[])),
        [3, 3]
    );
    // LLP 1203.000 §5.9: wrong base before too many (rows 3 and 8 both hold).
    let (mut s, mut log) = fresh(SMALL); // KEPT 4, RUN 2
    for _ in 0..5 {
        log.push(op_remove("zz"));
    }
    assert_eq!(
        expect_response(&s.request(&log.request(0, 0, 1, 2)), SMALL).kind,
        0
    );
    assert_eq!(
        expect_response(&s.request(&log.request(2, 0, 3, 2)), SMALL).kind,
        0
    );
    assert_eq!(s.request(&log.request(99, 0, 5, 1)), [3, 3]);
}

#[test]
fn request_row4_gap_and_order_4_6() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("a", "ta"));
    log.push(op_add("b", "tb"));
    let before = s.clone();
    // first - 1 above frontier: gap, header from current state, nothing kept.
    let resp = expect_response(&s.request(&log.request(0, 0, 2, 1)), Limits::V1);
    assert_eq!(resp.kind, 1);
    assert_eq!(
        (resp.position, resp.frontier, resp.chain),
        (0, 0, log.chains[0])
    );
    assert!(resp.images.is_empty() && resp.outcomes.is_empty());
    // LLP 1203.000 §5.9: too far ahead and wrong chain is still a gap (row 4 before row 6).
    let reply = s.request(&enc_request(
        INC,
        INST,
        0,
        0,
        9,
        [9u8; 32],
        &[op_add("x", "t")],
    ));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 1);
    assert_eq!(s, before);
    // Boundary: first - 1 == frontier is decided, not a gap.
    assert_eq!(
        expect_response(&s.request(&log.request(0, 0, 1, 1)), Limits::V1).kind,
        0
    );
}

#[test]
fn request_row5_stale_starts_below_stored_acknowledgement() {
    let (mut s, log) = decided3(Limits::V1);
    // Advance the stored acknowledgement to 2.
    assert_eq!(
        expect_response(&s.request(&log.request(3, 2, 4, 0)), Limits::V1).kind,
        0
    );
    assert_eq!(s.installations[&INST].acknowledged, 2);
    let before = s.clone();
    // A request starting below it (first - 1 = 1 < 2), chain right: stale,
    // carrying the stored acknowledged, and nothing changes (LLP 1203.000 §5.5 row 5).
    let resp = expect_response(&s.request(&log.request(3, 0, 2, 1)), Limits::V1);
    assert_eq!(resp.kind, 4);
    assert_eq!(
        (
            resp.base,
            resp.position,
            resp.frontier,
            resp.acknowledged,
            resp.chain
        ),
        (3, 3, 3, 2, log.chains[3])
    );
    assert!(resp.images.is_empty() && resp.outcomes.is_empty());
    assert_eq!(s, before);
    // The same start with a wrong chain is still stale (row 5 before row 6),
    // and with a base above position it is wrong base (row 3 before row 5).
    let reply = s.request(&enc_request(
        INC,
        INST,
        3,
        0,
        2,
        [9u8; 32],
        &[op_add("x", "t")],
    ));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 4);
    assert_eq!(s.request(&log.request(99, 0, 2, 1)), [3, 3]);
    assert_eq!(s, before);
    // It is the stored acknowledgement that counts, not the request's:
    // with the request's at 1 (== first - 1, so row 3 passes), row 5
    // still fires on the stored 2.
    let resp = expect_response(&s.request(&log.request(3, 1, 2, 1)), Limits::V1);
    assert_eq!((resp.kind, resp.acknowledged), (4, 2));
    assert_eq!(s, before);
    // Boundary: first - 1 == stored acknowledged is not stale (replay of 3).
    let reply = s.request(&log.request(3, 0, 3, 1));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 0);
}

#[test]
fn request_row6_mismatch() {
    let (mut s, log) = decided3(Limits::V1);
    let before = s.clone();
    // Interior chain differs: number 1 re-sent with another operation whose
    // own end chain matches the request's chain field.
    let foreign = op_add("b", "tb");
    let chain = chain_next(&log.chains[0], &foreign);
    let reply = s.request(&enc_request(INC, INST, 0, 0, 1, chain, &[foreign]));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 2);
    // End chain differs on the next new number.
    let next = op_add("c", "tc");
    let reply = s.request(&enc_request(INC, INST, 3, 0, 4, [9u8; 32], &[next]));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 2);
    // Empty run with a wrong chain at its last number, first - 1 (LLP 1203.000 §5.2).
    let reply = s.request(&enc_request(INC, INST, 3, 0, 4, [9u8; 32], &[]));
    let resp = expect_response(&reply, Limits::V1);
    assert_eq!(resp.kind, 2);
    assert!(resp.images.is_empty() && resp.outcomes.is_empty());
    assert_eq!(s, before);
}

#[test]
fn request_row7_exhausted_and_orders() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_remove("zz"));
    log.push(op_remove("zz"));
    s.position = u64::MAX - 1;
    let before = s.clone();
    // Two new numbers would pass 2^64 - 1: exhausted, nothing changes.
    assert_eq!(s.request(&log.request(u64::MAX - 1, 0, 1, 2)), [3, 5]);
    assert_eq!(s, before);
    // Pair (6,7): a wrong chain at the same shape is a mismatch, not exhausted.
    let reply = s.request(&enc_request(
        INC,
        INST,
        u64::MAX - 1,
        0,
        1,
        [9u8; 32],
        &[op_remove("zz"), op_remove("zz")],
    ));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 2);
    // Pair (7,8): KEPT 1 makes two numbers also too many; exhausted wins.
    let limits = Limits {
        run: 64,
        kept: 1,
        rows: 256,
        gone: 256,
    };
    let (mut s2, log2) = fresh(limits);
    let mut log2 = log2;
    log2.push(op_remove("zz"));
    log2.push(op_remove("zz"));
    s2.position = u64::MAX - 1;
    assert_eq!(s2.request(&log2.request(u64::MAX - 1, 0, 1, 2)), [3, 5]);
    // Boundary: one new number lands exactly on 2^64 - 1 and decides.
    let resp = expect_response(&s.request(&log.request(u64::MAX - 1, 0, 1, 1)), Limits::V1);
    assert_eq!(resp.position, u64::MAX);
    assert_eq!(s.position, u64::MAX);
    // At the ceiling, a pure replay (no new numbers) still answers.
    let resp = expect_response(&s.request(&log.request(u64::MAX, 0, 1, 1)), Limits::V1);
    assert_eq!(resp.outcomes, [(1, 1, None)]);
}

#[test]
fn request_row8_too_many() {
    let (mut s, mut log) = fresh(SMALL); // KEPT 4
    for _ in 0..5 {
        log.push(op_remove("zz"));
    }
    assert_eq!(
        expect_response(&s.request(&log.request(0, 0, 1, 2)), SMALL).kind,
        0
    );
    // At the limit: top 4 is KEPT above ack 0, decided; 4 outcomes.
    let resp = expect_response(&s.request(&log.request(2, 0, 3, 2)), SMALL);
    assert_eq!(resp.outcomes.len(), 4);
    // One past: refused too many, nothing changes.
    let before = s.clone();
    assert_eq!(s.request(&log.request(4, 0, 5, 1)), [3, 4]);
    assert_eq!(s, before);
    // Counted after the request's acknowledgement (LLP 1203.000 §5.9): ack 4 admits it.
    let resp = expect_response(&s.request(&log.request(4, 4, 5, 1)), SMALL);
    assert_eq!(resp.outcomes, [(5, 1, None)]);
}

// ---- deciding and answering (LLP 1203.000 §5.5) --------------------------------------------

#[test]
fn decide_and_answer() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("b", "tb")); // 1 changed
    log.push(op_add("a", "ta")); // 2 changed
    log.push(vec![9]); // 3 refused malformed, still a decision (LLP 1203.000 §5.3, LLP 1203.000 §5.9)
    log.push(op_append("a", "hi")); // 4 changed (log not stopped by 3)
    log.push(op_remove("b")); // 5 changed
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 5)), Limits::V1);
    assert_eq!(resp.kind, 0); // changes
    assert_eq!(
        (resp.incarnation, resp.installation, resp.base),
        (INC, INST, 0)
    );
    assert_eq!(
        (resp.position, resp.frontier, resp.chain),
        (5, 5, log.chains[5])
    );
    assert_eq!(
        resp.images,
        [
            ("a".to_string(), Some(("ta".to_string(), "hi".to_string()))),
            ("b".to_string(), None),
        ]
    );
    assert_eq!(
        resp.outcomes,
        [
            (1, 1, None),
            (2, 1, None),
            (3, 2, Some(4)),
            (4, 1, None),
            (5, 1, None)
        ]
    );
    // Base selects owed keys by last change; outcomes run above acknowledged.
    let resp = expect_response(&s.request(&log.request(5, 0, 6, 0)), Limits::V1);
    assert!(resp.images.is_empty());
    assert_eq!(resp.outcomes.len(), 5);
    // Another writer's change is owed to a base below its position.
    assert_eq!(s.other(&op_append("a", "!")), [1]); // position 6
    let resp = expect_response(&s.request(&log.request(5, 0, 6, 0)), Limits::V1);
    assert_eq!(
        resp.images,
        [("a".to_string(), Some(("ta".into(), "hi!".into())))]
    );
    // Advancing the acknowledgement drops verdicts at or below it and
    // chain values below it, keeping chain(acknowledged) (LLP 1203.000 §5.5 Deciding).
    let resp = expect_response(&s.request(&log.request(6, 5, 6, 0)), Limits::V1);
    assert!(resp.outcomes.is_empty());
    let inst = &s.installations[&INST];
    assert_eq!(inst.acknowledged, 5);
    assert_eq!(inst.chains.len(), 1);
    assert_eq!(inst.chains[&5], log.chains[5]);
    assert!(inst.verdicts.is_empty());
    // A second installation has its own frontier/chains and sees shared rows.
    s.register(INST2);
    let log2 = Log::new(INC, INST2);
    let resp = expect_response(&s.request(&log2.request(0, 0, 1, 0)), Limits::V1);
    assert_eq!((resp.frontier, resp.chain), (0, log2.chains[0]));
    assert_eq!(
        resp.images,
        [
            ("a".to_string(), Some(("ta".into(), "hi!".into()))),
            ("b".to_string(), None),
        ]
    );
    assert!(resp.outcomes.is_empty());
}

#[test]
fn replay_above_acknowledgement_keeps_first_outcomes() {
    let (mut s, mut log) = decided3(Limits::V1);
    let before = s.clone();
    // The whole run again, above the acknowledgement: same outcomes as
    // first decided, no new position, no state change.
    let resp = expect_response(&s.request(&log.request(3, 0, 1, 3)), Limits::V1);
    assert_eq!(resp.outcomes, [(1, 1, None), (2, 1, None), (3, 1, None)]);
    assert_eq!(s, before);
    // An overlap decides only the number above frontier.
    log.push(op_add("b", "tb")); // 4
    let resp = expect_response(&s.request(&log.request(3, 0, 2, 3)), Limits::V1);
    assert_eq!(s.position, 4);
    assert_eq!(
        resp.outcomes,
        [(1, 1, None), (2, 1, None), (3, 1, None), (4, 1, None)]
    );
    // A request starting below the acknowledgement, sent again: stale (LLP 1203.000 §5.9).
    assert_eq!(
        expect_response(&s.request(&log.request(4, 4, 5, 0)), Limits::V1).kind,
        0
    );
    let reply = s.request(&log.request(4, 0, 4, 1));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 4);
    let reply = s.request(&log.request(4, 0, 1, 1));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 4);
}

// ---- reply fields and boundaries (LLP 1203.000 §5.2, LLP 1203.000 §5.4-LLP 1203.000 §5.6) ---------------------

#[test]
fn acknowledged_field_of_every_response_kind() {
    // changes (0): the field is the stored acknowledged after deciding,
    // here advanced by this request from 0 to 2.
    let (mut s, log) = decided3(Limits::V1);
    let resp = expect_response(&s.request(&log.request(3, 2, 4, 0)), Limits::V1);
    assert_eq!((resp.kind, resp.acknowledged), (0, 2));
    // gap (1): rows 1-8 change nothing, so the stored 2, not the request's 0.
    let reply = s.request(&enc_request(INC, INST, 3, 0, 10, [0u8; 32], &[]));
    let resp = expect_response(&reply, Limits::V1);
    assert_eq!((resp.kind, resp.acknowledged), (1, 2));
    // mismatch (2): the stored 2, not the request's 3 (which row 3 admits
    // but deciding never happens).
    let reply = s.request(&enc_request(INC, INST, 3, 3, 4, [9u8; 32], &[]));
    let resp = expect_response(&reply, Limits::V1);
    assert_eq!((resp.kind, resp.acknowledged), (2, 2));
    // stale (4): the stored 2 the request started below.
    let resp = expect_response(&s.request(&log.request(3, 0, 2, 1)), Limits::V1);
    assert_eq!((resp.kind, resp.acknowledged), (4, 2));
    // whole (3): base below floor, the field after deciding (0 -> 1).
    let limits = Limits {
        run: 4,
        kept: 16,
        rows: 16,
        gone: 2,
    };
    let (mut s, mut log) = fresh(limits);
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_add(key, "t")), [1]);
    }
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_remove(key)), [1]);
    }
    assert_eq!(s.floor, 4);
    assert_eq!(s.other(&op_add("d", "td")), [1]); // position 7
    log.push(op_remove("zz")); // number 1
    let resp = expect_response(&s.request(&log.request(7, 0, 1, 1)), limits);
    assert_eq!((resp.kind, resp.acknowledged), (0, 0));
    let resp = expect_response(&s.request(&log.request(3, 1, 2, 0)), limits);
    assert_eq!((resp.kind, resp.acknowledged), (3, 1));
    assert_eq!(s.installations[&INST].acknowledged, 1);
}

#[test]
fn one_accepted_verdict_for_changed_and_unchanged() {
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_add("a", "ta")); // 1 changed
    log.push(op_remove("zz")); // 2 unchanged
    log.push(op_replace("a", "ta")); // 3 unchanged (equal title)
    log.push(vec![9]); // 4 refused, malformed
    log.push(op_append("a", "x")); // 5 changed
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 5)), Limits::V1);
    // One accepted verdict (1) for changed and unchanged alike; refused is 2.
    assert_eq!(
        resp.outcomes,
        [
            (1, 1, None),
            (2, 1, None),
            (3, 1, None),
            (4, 2, Some(4)),
            (5, 1, None)
        ]
    );
    let inst = &s.installations[&INST];
    for n in [1u64, 2, 3, 5] {
        assert_eq!(inst.verdicts[&n], Verdict::Accepted);
    }
    assert_eq!(inst.verdicts[&4], Verdict::Refused(4));
}

#[test]
fn other_door_byte_for_unchanged_changed_and_refused() {
    let mut s = Server::start(INC, Limits::V1, 0);
    // 0 unchanged, 1 changed, 2 refused with its reason (LLP 1203.000 §5.6).
    assert_eq!(s.other(&op_remove("zz")), [0]);
    assert_eq!(s.position, 0);
    assert_eq!(s.other(&op_add("a", "ta")), [1]);
    assert_eq!(s.position, 1);
    assert_eq!(s.other(&op_replace("a", "ta")), [0]);
    assert_eq!(s.other(&op_add("a", "dup")), [2, 3]); // exists
    assert_eq!(s.other(&[9]), [2, 4]); // malformed
    assert_eq!(s.other(&op_remove("a")), [1]);
    assert_eq!(s.position, 2);
}

#[test]
fn floor_after_add_of_removed_key_and_removal_past_gone_at_each_door() {
    let limits = Limits {
        run: 8,
        kept: 16,
        rows: 16,
        gone: 2,
    };
    // Removals past GONE at the other-writer door drop the oldest and
    // set floor to its position (LLP 1203.000 §5.4).
    let mut s = Server::start(INC, limits, 0);
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_add(key, "t")), [1]);
    }
    assert_eq!(s.other(&op_remove("a")), [1]); // 4
    assert_eq!(s.other(&op_remove("b")), [1]); // 5
    assert_eq!(s.floor, 0);
    assert_eq!(s.other(&op_remove("c")), [1]); // 6, drops a@4
    assert_eq!(s.floor, 4);
    assert_eq!(s.gone.len(), 2);
    // An add of a removed key (remembered, then dropped) forgets its
    // removal and leaves floor as it was.
    assert_eq!(s.other(&op_add("b", "back")), [1]); // 7
    assert_eq!(s.floor, 4);
    assert!(!s.gone.contains_key("b") && s.rows.contains_key("b"));
    assert_eq!(s.other(&op_add("a", "back")), [1]); // 8
    assert_eq!(s.floor, 4);
    // The same at the request door.
    let (mut s, mut log) = fresh(limits);
    for key in ["x", "y", "z"] {
        assert_eq!(s.other(&op_add(key, "t")), [1]);
    }
    log.push(op_remove("x")); // position 4
    log.push(op_remove("y")); // 5
    log.push(op_remove("z")); // 6, drops x@4
    let resp = expect_response(&s.request(&log.request(3, 0, 1, 3)), limits);
    assert_eq!(resp.outcomes.len(), 3);
    assert_eq!(s.floor, 4);
    log.push(op_add("y", "back")); // number 4, position 7
    log.push(op_add("x", "back")); // number 5, position 8
    let resp = expect_response(&s.request(&log.request(6, 0, 4, 2)), limits);
    assert_eq!(resp.kind, 0);
    assert_eq!(s.floor, 4);
    assert!(s.rows.contains_key("y") && s.rows.contains_key("x"));
    assert_eq!(s.gone.len(), 1); // only z remains remembered
}

#[test]
fn empty_run_with_a_wrong_chain() {
    let (mut s, log) = decided3(Limits::V1);
    let before = s.clone();
    // An empty run's last number is first - 1 (LLP 1203.000 §5.2): the request's chain
    // is compared with the kept chain(3) and differs: mismatch, no change.
    let reply = s.request(&enc_request(INC, INST, 3, 0, 4, [9u8; 32], &[]));
    let resp = expect_response(&reply, Limits::V1);
    assert_eq!(resp.kind, 2);
    assert_eq!(resp.acknowledged, 0);
    assert!(resp.images.is_empty() && resp.outcomes.is_empty());
    assert_eq!(s, before);
    // The same empty run with the right chain at first - 1 decides.
    let resp = expect_response(&s.request(&log.request(3, 0, 4, 0)), Limits::V1);
    assert_eq!(resp.kind, 0);
    // On a fresh installation the empty run at first 1 is checked
    // against chain(0).
    let (mut s, log) = fresh(Limits::V1);
    let reply = s.request(&enc_request(INC, INST, 0, 0, 1, [9u8; 32], &[]));
    assert_eq!(expect_response(&reply, Limits::V1).kind, 2);
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 0)), Limits::V1);
    assert_eq!(resp.kind, 0);
}

#[test]
fn title_of_4097_bytes_is_malformed() {
    let title = [b't'; 4097];
    // At the other door, for add, replace and append alike: a length
    // outside the 4,096 bound is not readable as an operation (LLP 1203.000 §5.3),
    // so malformed (4), never title too long (1) or missing (2).
    let mut s = Server::start(INC, Limits::V1, 0);
    for tag in [0u8, 1, 3] {
        assert_eq!(s.other(&op_raw(tag, b"k", Some(&title))), [2, 4]);
    }
    assert_eq!(s.position, 0);
    // Through a request the packet stays readable (the operation is
    // 4,103 bytes, under 4,229) and the number is decided refused (4).
    let (mut s, mut log) = fresh(Limits::V1);
    log.push(op_raw(0, b"k", Some(&title)));
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 1)), Limits::V1);
    assert_eq!(resp.outcomes, [(1, 2, Some(4))]);
    assert_eq!(s.position, 1); // a decision, whatever its verdict
    assert!(!s.rows.contains_key("k"));
    // The boundary below it: 4,096 bytes is readable, then title too long.
    assert_eq!(s.other(&op_raw(0, b"k", Some(&[b't'; 4096]))), [2, 1]);
}

// ---- limits, at the limit and one past it (LLP 1203.000 §5.1) ------------------------------

fn check_run_limit(limits: Limits) {
    let (mut s, mut log) = fresh(limits);
    for _ in 0..limits.run {
        log.push(op_remove("zz"));
    }
    let resp = expect_response(
        &s.request(&log.request(0, 0, 1, u64::from(limits.run))),
        limits,
    );
    assert_eq!(resp.outcomes.len(), usize::from(limits.run));
    let too_many = vec![Vec::new(); usize::from(limits.run) + 1];
    assert_eq!(
        s.request(&enc_request(INC, INST, 0, 0, 1, [0u8; 32], &too_many)),
        [3, 1]
    );
}

fn check_kept_limit(limits: Limits) {
    let (mut s, mut log) = fresh(limits);
    let total = u64::from(limits.kept);
    for _ in 0..=limits.kept {
        log.push(op_remove("zz"));
    }
    let mut first = 1u64;
    while first <= total {
        let count = u64::from(limits.run).min(total - first + 1);
        let base = s.position;
        let resp = expect_response(&s.request(&log.request(base, 0, first, count)), limits);
        assert_eq!(resp.kind, 0);
        first += count;
    }
    assert_eq!(
        s.installations[&INST].verdicts.len(),
        usize::from(limits.kept)
    );
    let base = s.position;
    assert_eq!(s.request(&log.request(base, 0, total + 1, 1)), [3, 4]);
}

fn check_rows_limit(limits: Limits) {
    let mut s = Server::start(INC, limits, 0);
    for i in 0..limits.rows {
        assert_eq!(s.other(&op_add(&format!("k{i:04}"), "t")), [1], "add {i}");
    }
    assert_eq!(s.rows.len(), usize::from(limits.rows));
    assert_eq!(s.other(&op_add("one-past", "t")), [2, 7]);
}

fn check_gone_limit(limits: Limits) {
    let mut s = Server::start(INC, limits, 0);
    for i in 0..=limits.gone {
        let key = format!("k{i:04}");
        assert_eq!(s.other(&op_add(&key, "t")), [1]);
        assert_eq!(s.other(&op_remove(&key)), [1]);
    }
    // Keeps the GONE newest; floor is the first (dropped) removal at 2.
    assert_eq!(s.gone.len(), usize::from(limits.gone));
    assert_eq!(s.floor, 2);
}

#[test]
fn limits_at_and_one_past_v1_and_small() {
    for limits in [Limits::V1, SMALL] {
        check_run_limit(limits);
        check_kept_limit(limits);
        check_rows_limit(limits);
        check_gone_limit(limits);
    }
}

// ---- the whole response (LLP 1203.000 §5.5 Answering) --------------------------------------

#[test]
fn whole_by_owed_count() {
    let (mut s, log) = fresh(SMALL); // ROWS 2
    assert_eq!(s.other(&op_add("a", "ta")), [1]); // 1
    assert_eq!(s.other(&op_add("b", "tb")), [1]); // 2
    assert_eq!(s.other(&op_remove("a")), [1]); // 3
    assert_eq!(s.other(&op_add("c", "tc")), [1]); // 4
                                                  // Owed from base 0: a (removal), b, c = 3 > ROWS: whole, live rows only.
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 0)), SMALL);
    assert_eq!(resp.kind, 3);
    assert_eq!(
        resp.images,
        [
            ("b".to_string(), Some(("tb".into(), String::new()))),
            ("c".to_string(), Some(("tc".into(), String::new()))),
        ]
    );
    // Boundary: owed == ROWS from base 2 (a's removal and c): changes.
    let resp = expect_response(&s.request(&log.request(2, 0, 1, 0)), SMALL);
    assert_eq!(resp.kind, 0);
    assert_eq!(
        resp.images,
        [
            ("a".to_string(), None),
            ("c".to_string(), Some(("tc".into(), String::new())))
        ]
    );
}

#[test]
fn whole_by_base_below_floor() {
    let limits = Limits {
        run: 2,
        kept: 4,
        rows: 16,
        gone: 2,
    };
    let (mut s, log) = fresh(limits);
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_add(key, "t")), [1]);
    }
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_remove(key)), [1]);
    }
    assert_eq!(s.floor, 4); // a's removal dropped
    assert_eq!(s.other(&op_add("d", "td")), [1]); // position 7
                                                  // Base 3 below floor 4: whole (every live row, no removal).
    let resp = expect_response(&s.request(&log.request(3, 0, 1, 0)), limits);
    assert_eq!(resp.kind, 3);
    assert_eq!(
        resp.images,
        [("d".to_string(), Some(("td".into(), String::new())))]
    );
    // Boundary: base == floor is changes (b, c removals and d owed).
    let resp = expect_response(&s.request(&log.request(4, 0, 1, 0)), limits);
    assert_eq!(resp.kind, 0);
    assert_eq!(
        resp.images,
        [
            ("b".to_string(), None),
            ("c".to_string(), None),
            ("d".to_string(), Some(("td".into(), String::new()))),
        ]
    );
}

#[test]
fn gone_trimming_is_per_change_within_a_request() {
    // LLP 1203.000 §5.4: removing a, b, c and re-adding a in one run drops a's
    // removal (setting floor) at c's removal, before the re-add.
    let limits = Limits {
        run: 8,
        kept: 16,
        rows: 16,
        gone: 2,
    };
    let (mut s, mut log) = fresh(limits);
    for key in ["a", "b", "c"] {
        assert_eq!(s.other(&op_add(key, "t")), [1]);
    }
    log.push(op_remove("a")); // position 4
    log.push(op_remove("b")); // 5
    log.push(op_remove("c")); // 6, drops a@4
    log.push(op_add("a", "back")); // 7
    let resp = expect_response(&s.request(&log.request(3, 0, 1, 4)), limits);
    assert_eq!(resp.outcomes.len(), 4);
    assert_eq!(s.floor, 4);
    assert!(s.rows.contains_key("a") && !s.gone.contains_key("a"));
}

// ---- the other doors (LLP 1203.000 §5.6) ---------------------------------------------------

#[test]
fn other_doors() {
    let mut s = Server::start(INC, Limits::V1, 0);
    s.register(INST);
    let once = s.clone();
    s.register(INST); // already registered: nothing changes
    assert_eq!(s, once);
    assert_eq!(s.other(&op_add("a", "ta")), [1]);
    // Restart loses nothing in LLP 1203.000 §5.4: equal state, equal later replies.
    let mut twin = s.clone();
    s.restart();
    assert_eq!(s, twin);
    let mut log = Log::new(INC, INST);
    log.push(op_append("a", "hi"));
    let request = log.request(0, 0, 1, 1);
    assert_eq!(s.request(&request), twin.request(&request));
    assert_eq!(s, twin);
    // At position 2^64 - 1 the operation is judged as ever; a would-be
    // change is not made (2, reason 5), refused/unchanged keep theirs (LLP 1203.000 §5.6).
    s.position = u64::MAX;
    let before = s.clone();
    assert_eq!(s.other(&op_add("b", "tb")), [2, 5]);
    assert_eq!(s.other(&op_remove("a")), [2, 5]);
    assert_eq!(s.other(&op_remove("zz")), [0]);
    assert_eq!(s.other(&op_replace("zz", "t")), [2, 2]);
    assert_eq!(s.other(&[9]), [2, 4]);
    assert_eq!(s, before);
}

#[test]
fn zero_limits_still_answer() {
    // A limit is at least 1 (LLP 1203.000 §5.1), so 0 is outside the page; the
    // server still answers literally there and does not panic.
    let zero = Limits {
        run: 0,
        kept: 0,
        rows: 0,
        gone: 0,
    };
    let (mut s, log) = fresh(zero);
    assert_eq!(s.other(&op_add("a", "t")), [2, 7]);
    let resp = expect_response(&s.request(&log.request(0, 0, 1, 0)), zero);
    assert_eq!(resp.kind, 0);
    assert_eq!(
        s.request(&enc_request(INC, INST, 0, 0, 1, [0u8; 32], &[Vec::new()])),
        [3, 1]
    );
}

// ---- a function of its calls ---------------------------------------------------

#[test]
fn same_calls_same_bytes_and_equal_states() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    fn run() -> (Server, Vec<Vec<u8>>) {
        let (mut s, mut log) = fresh(SMALL);
        let mut replies = Vec::new();
        replies.push(s.other(&op_add("x", "tx")));
        log.push(op_add("a", "ta"));
        log.push(op_remove("x"));
        replies.push(s.request(&log.request(0, 0, 1, 2)));
        s.restart();
        replies.push(s.request(&log.request(3, 2, 3, 0)));
        replies.push(s.request(&[200, 1, 2, 3]));
        (s, replies)
    }
    let (a, replies_a) = run();
    let (b, replies_b) = run();
    assert_eq!(replies_a, replies_b);
    assert_eq!(a, b);
    let hash = |s: &Server| {
        let mut h = DefaultHasher::new();
        s.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&a), hash(&b));
    // A clone answers every later call alike.
    let mut c = a.clone();
    let mut d = b;
    assert_eq!(c.other(&op_remove("a")), d.other(&op_remove("a")));
    assert_eq!(c, d);
}

// ---- arbitrary bytes: total, and every reply strictly readable ----------------

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            out.extend_from_slice(&self.next().to_be_bytes());
        }
        out.truncate(len);
        out
    }
}

#[test]
fn arbitrary_bytes_100k() {
    // A state reached by valid calls.
    let (mut base_server, mut log) = fresh(Limits::V1);
    assert_eq!(base_server.other(&op_add("seed", "t")), [1]);
    log.push(op_add("a", "ta"));
    log.push(op_append("a", "hi"));
    let seed_reply = base_server.request(&log.request(1, 0, 1, 2));
    assert!(parse_reply(&seed_reply, Limits::V1).is_some());
    // The strict reader itself rejects a trailing byte (reader sanity).
    let mut damaged = seed_reply.clone();
    damaged.push(0);
    assert!(parse_reply(&damaged, Limits::V1).is_none());
    // A valid next request, for mutation cases.
    log.push(op_remove("seed"));
    let valid = log.request(base_server.position, 0, 3, 1);

    let mut rng = SplitMix64(0x5B6B_EF1D_1234_5678); // fixed seed
    for i in 0..100_000u32 {
        let bytes = if i % 10 == 9 {
            // Mutate a valid request: flips, truncation, extension.
            let mut b = valid.clone();
            for _ in 0..rng.next() % 4 {
                if !b.is_empty() {
                    let at = (rng.next() as usize) % b.len();
                    b[at] = rng.next() as u8;
                }
            }
            match rng.next() % 3 {
                0 if !b.is_empty() => {
                    let len = (rng.next() as usize) % b.len();
                    b.truncate(len);
                }
                1 => {
                    let n = (rng.next() % 8) as usize;
                    let extra = rng.bytes(n);
                    b.extend_from_slice(&extra);
                }
                _ => {}
            }
            b
        } else {
            let cap = if i % 100 == 0 { 5000 } else { 512 };
            let len = (rng.next() % cap) as usize;
            rng.bytes(len)
        };
        let mut s = base_server.clone();
        let reply = s.request(&bytes);
        assert!(
            parse_reply(&reply, Limits::V1).is_some(),
            "unreadable reply to request case {i}: {reply:?}"
        );
        let mut s = base_server.clone();
        let verdict = s.other(&bytes);
        assert!(
            verdict == [0]
                || verdict == [1]
                || (verdict.len() == 2 && verdict[0] == 2 && (1..=7).contains(&verdict[1])),
            "bad verdict bytes in operation case {i}: {verdict:?}"
        );
    }
}
