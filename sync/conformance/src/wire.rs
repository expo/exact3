//! The packet codec for the generator and diagnostics, independent of both servers (LLP 1203.000 §5.2).

use sha2::{Digest, Sha256};

/// LLP 1203.000 §5.1. Kept apart from both servers' `Limits` so the comparison names its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub run: u16,
    pub kept: u16,
    pub rows: u16,
    pub gone: u16,
}

impl Limits {
    pub const V1: Limits = Limits {
        run: 64,
        kept: 192,
        rows: 256,
        gone: 256,
    };
    /// "the search of LLP 1203.000 §3.7 runs the same rules at 2, 4, 2 and 2".
    pub const SEARCH: Limits = Limits {
        run: 2,
        kept: 4,
        rows: 2,
        gone: 2,
    };
    /// LLP 1203.000 §5.1: "and at 2, 6, 4 and 3", where no two limits are equal and GONE < ROWS.
    pub const APART: Limits = Limits {
        run: 2,
        kept: 6,
        rows: 4,
        gone: 3,
    };
    /// The limits values every server is held at (LLP 1203.000 §5.1).
    pub const CONFORMANCE: [Limits; 3] = [Limits::V1, Limits::SEARCH, Limits::APART];
}

/// LLP 1203.000 §5.2 Operation: "byte length (0 to 4,229)".
pub const OP_MAX: usize = 4229;
pub const KEY_MAX: usize = 128;
pub const TITLE_OP_MAX: usize = 4096;
pub const TITLE_ROW_MAX: usize = 64;
pub const BODY_ROW_MAX: usize = 256;

pub const KIND_NAMES: [&str; 5] = ["changes", "gap", "mismatch", "whole", "stale"];

// ---------------------------------------------------------------- hashes

pub fn chain0(installation: &[u8; 16], incarnation: u64) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"numbered/1/chain");
    h.update(installation);
    h.update(incarnation.to_be_bytes());
    h.finalize().into()
}

pub fn chain_next(prev: &[u8; 32], operation: &[u8]) -> [u8; 32] {
    let mut inner = Sha256::new();
    inner.update(b"numbered/1/operation");
    inner.update(operation);
    let inner: [u8; 32] = inner.finalize().into();
    let mut h = Sha256::new();
    h.update(prev);
    h.update(inner);
    h.finalize().into()
}

/// A key the suite makes for its generated operations.
pub fn note_key(installation: &[u8; 16], number: u64) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"numbered/1/note");
    h.update(installation);
    h.update(number.to_be_bytes());
    let d: [u8; 32] = h.finalize().into();
    let mut k = b"note-".to_vec();
    for b in &d[..16] {
        k.extend_from_slice(format!("{b:02x}").as_bytes());
    }
    k
}

// ---------------------------------------------------------------- requests

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub incarnation: u64,
    pub installation: [u8; 16],
    pub base: u64,
    pub acknowledged: u64,
    pub first: u64,
    pub chain: [u8; 32],
    pub ops: Vec<Vec<u8>>,
}

/// Offset of the operation count in an encoded request.
pub const COUNT_AT: usize = 1 + 8 + 16 + 8 + 8 + 8 + 32;

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut b =
            Vec::with_capacity(COUNT_AT + 2 + self.ops.iter().map(|o| o.len() + 2).sum::<usize>());
        b.push(1);
        b.extend_from_slice(&self.incarnation.to_be_bytes());
        b.extend_from_slice(&self.installation);
        b.extend_from_slice(&self.base.to_be_bytes());
        b.extend_from_slice(&self.acknowledged.to_be_bytes());
        b.extend_from_slice(&self.first.to_be_bytes());
        b.extend_from_slice(&self.chain);
        b.extend_from_slice(&(self.ops.len() as u16).to_be_bytes());
        for o in &self.ops {
            b.extend_from_slice(&(o.len() as u16).to_be_bytes());
            b.extend_from_slice(o);
        }
        b
    }

    /// Offset of operation `i`'s length field in `encode()`'s bytes.
    pub fn op_length_at(&self, i: usize) -> usize {
        COUNT_AT + 2 + self.ops[..i].iter().map(|o| o.len() + 2).sum::<usize>()
    }
}

/// The strict reader of a request, as a server must read it (LLP 1203.000 §5.2), for decoding calls in the report.
pub fn read_request(bytes: &[u8], limits: Limits) -> Result<Request, String> {
    let mut c = Cursor::new(bytes);
    let tag = c.u8("tag")?;
    if tag != 1 {
        return Err(format!("tag {tag}"));
    }
    let incarnation = c.u64("incarnation")?;
    let installation: [u8; 16] = c.take(16, "installation")?.try_into().unwrap();
    let base = c.u64("base")?;
    let acknowledged = c.u64("acknowledged")?;
    let first = c.u64("first")?;
    let chain: [u8; 32] = c.take(32, "chain")?.try_into().unwrap();
    let n = c.u16("count")?;
    if n > limits.run {
        return Err(format!("count {n} > RUN"));
    }
    let mut ops = Vec::new();
    for i in 0..n {
        let len = c.u16("op length")? as usize;
        if len > OP_MAX {
            return Err(format!("op {i} length {len}"));
        }
        ops.push(c.take(len, "op")?.to_vec());
    }
    c.end()?;
    if first == 0 {
        return Err("first 0".into());
    }
    if n > 0 && first.checked_add(n as u64 - 1).is_none() {
        return Err("last passes 2^64-1".into());
    }
    Ok(Request {
        incarnation,
        installation,
        base,
        acknowledged,
        first,
        chain,
        ops,
    })
}

// ---------------------------------------------------------------- replies

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub key: Vec<u8>,
    /// `None` for presence 0; else (title, body).
    pub row: Option<(Vec<u8>, Vec<u8>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub number: u64,
    /// `None` accepted; `Some(reason)` refused.
    pub refused: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub kind: u8,
    pub incarnation: u64,
    pub installation: [u8; 16],
    pub base: u64,
    pub position: u64,
    pub frontier: u64,
    pub acknowledged: u64,
    pub chain: [u8; 32],
    pub images: Vec<Image>,
    pub outcomes: Vec<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Refusal(u8),
    Response(Response),
}

/// One decoded field, with list indexes in its name and the complete value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub value: String,
}

/// Reads a reply under LLP 1203.000 §5.2 and records fields as they are decoded.
/// An unreadable reply keeps its decoded fields, followed by the error.
pub fn read_reply(bytes: &[u8], limits: Limits) -> (Vec<Field>, Result<Reply, String>) {
    let mut fields = Vec::new();
    let r = read_reply_into(bytes, limits, &mut fields);
    if let Err(e) = &r {
        fields.push(Field {
            name: "unreadable".into(),
            value: e.clone(),
        });
    }
    (fields, r)
}

fn push(fields: &mut Vec<Field>, name: impl Into<String>, value: impl Into<String>) {
    fields.push(Field {
        name: name.into(),
        value: value.into(),
    });
}

pub fn show_text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) if s.len() <= 48 => format!("{s:?}"),
        Ok(s) => format!(
            "{:?}…({} bytes)",
            &s[..s.char_indices().nth(40).map_or(s.len(), |x| x.0)],
            b.len()
        ),
        Err(_) => format!("non-UTF-8 {} bytes", b.len()),
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn read_text(c: &mut Cursor, what: &str, min: usize, max: usize) -> Result<Vec<u8>, String> {
    let n = c.u16(what)? as usize;
    if n < min || n > max {
        return Err(format!("{what} length {n} outside {min}..={max}"));
    }
    let t = c.take(n, what)?.to_vec();
    if std::str::from_utf8(&t).is_err() {
        return Err(format!("{what} not UTF-8"));
    }
    Ok(t)
}

fn read_reply_into(bytes: &[u8], limits: Limits, f: &mut Vec<Field>) -> Result<Reply, String> {
    let mut c = Cursor::new(bytes);
    let tag = c.u8("tag")?;
    push(f, "tag", tag.to_string());
    match tag {
        3 => {
            let reason = c.u8("reason")?;
            push(f, "refusal.reason", reason.to_string());
            if !(1..=5).contains(&reason) {
                return Err(format!("refusal reason {reason}"));
            }
            c.end()?;
            Ok(Reply::Refusal(reason))
        }
        2 => {
            let kind = c.u8("kind")?;
            push(
                f,
                "kind",
                KIND_NAMES
                    .get(kind as usize)
                    .map_or(kind.to_string(), |s| s.to_string()),
            );
            if kind > 4 {
                return Err(format!("kind {kind}"));
            }
            let incarnation = c.u64("incarnation")?;
            push(f, "incarnation", incarnation.to_string());
            let installation: [u8; 16] = c.take(16, "installation")?.try_into().unwrap();
            push(f, "installation", hex(&installation));
            let base = c.u64("base")?;
            push(f, "base", base.to_string());
            let position = c.u64("position")?;
            push(f, "position", position.to_string());
            let frontier = c.u64("frontier")?;
            push(f, "frontier", frontier.to_string());
            let acknowledged = c.u64("acknowledged")?;
            push(f, "acknowledged", acknowledged.to_string());
            let chain: [u8; 32] = c.take(32, "chain")?.try_into().unwrap();
            push(f, "chain", hex(&chain));
            let n = c.u16("image count")?;
            push(f, "image count", n.to_string());
            if n > limits.rows {
                return Err(format!("image count {n} > ROWS"));
            }
            let mut images = Vec::new();
            for i in 0..n {
                let key = read_text(&mut c, "key", 1, KEY_MAX)?;
                push(
                    f,
                    format!("images[{i}].key"),
                    format!("{:?}", String::from_utf8_lossy(&key)),
                );
                let presence = c.u8("presence")?;
                push(f, format!("images[{i}].presence"), presence.to_string());
                let row = match presence {
                    0 => None,
                    1 => {
                        let title = read_text(&mut c, "title", 0, TITLE_ROW_MAX)?;
                        push(
                            f,
                            format!("images[{i}].title"),
                            format!("{:?}", String::from_utf8_lossy(&title)),
                        );
                        let body = read_text(&mut c, "body", 0, BODY_ROW_MAX)?;
                        push(
                            f,
                            format!("images[{i}].body"),
                            format!("{:?}", String::from_utf8_lossy(&body)),
                        );
                        Some((title, body))
                    }
                    p => return Err(format!("presence {p}")),
                };
                images.push(Image { key, row });
            }
            let n = c.u16("outcome count")?;
            push(f, "outcome count", n.to_string());
            if n > limits.kept {
                return Err(format!("outcome count {n} > KEPT"));
            }
            let mut outcomes = Vec::new();
            for i in 0..n {
                let number = c.u64("number")?;
                push(f, format!("outcomes[{i}].number"), number.to_string());
                let verdict = c.u8("verdict")?;
                push(f, format!("outcomes[{i}].verdict"), verdict.to_string());
                let refused = match verdict {
                    1 => None,
                    2 => {
                        let r = c.u8("reason")?;
                        push(f, format!("outcomes[{i}].reason"), r.to_string());
                        // "Refusal reasons of the rule are numbered in LLP 1203.000 §5.3; 5 is not one of them."
                        if ![1, 2, 3, 4, 6, 7].contains(&r) {
                            return Err(format!("outcome reason {r}"));
                        }
                        Some(r)
                    }
                    v => return Err(format!("verdict {v}")),
                };
                outcomes.push(Outcome { number, refused });
            }
            c.end()?;
            let response = Response {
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
            };
            let faults = order_faults(&response);
            if !faults.is_empty() {
                return Err(faults.join(", "));
            }
            Ok(Reply::Response(response))
        }
        t => Err(format!("tag {t}")),
    }
}

/// Checks strict wire order after the fields have been decoded (LLP 1203.000 §5.2).
pub fn order_faults(r: &Response) -> Vec<String> {
    let mut v = Vec::new();
    for w in r.images.windows(2) {
        if w[0].key >= w[1].key {
            v.push(format!("images out of order at {}", show_text(&w[1].key)));
        }
    }
    for w in r.outcomes.windows(2) {
        if w[0].number >= w[1].number {
            v.push(format!("outcomes out of order at {}", w[1].number));
        }
    }
    v
}

// ---------------------------------------------------------------- Notes operations (LLP 1203.000 §5.3)

pub const ADD: u8 = 0;
pub const REPLACE: u8 = 1;
pub const REMOVE: u8 = 2;
pub const APPEND: u8 = 3;

pub fn text(out: &mut Vec<u8>, t: &[u8]) {
    out.extend_from_slice(&(t.len() as u16).to_be_bytes());
    out.extend_from_slice(t);
}

pub fn op(tag: u8, key: &[u8], arg: Option<&[u8]>) -> Vec<u8> {
    let mut o = vec![tag];
    text(&mut o, key);
    if let Some(a) = arg {
        text(&mut o, a);
    }
    o
}

/// Decodes an operation as Notes reads it, for the report; `Err` is "malformed".
pub fn show_op(b: &[u8]) -> String {
    let mut c = Cursor::new(b);
    let r = (|| -> Result<String, String> {
        let tag = c.u8("tag")?;
        let key = read_text(&mut c, "key", 1, KEY_MAX)?;
        let s = match tag {
            ADD | REPLACE | APPEND => {
                let a = read_text(&mut c, "arg", 0, TITLE_OP_MAX)?;
                let name = ["add", "replace", "", "append"][tag as usize];
                format!("{name} {} {}", show_text(&key), show_text(&a))
            }
            REMOVE => format!("remove {}", show_text(&key)),
            t => return Err(format!("tag {t}")),
        };
        c.end()?;
        Ok(s)
    })();
    r.unwrap_or_else(|e| format!("malformed ({e}, {} bytes)", b.len()))
}

// ---------------------------------------------------------------- cursor

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(b: &'a [u8]) -> Self {
        Cursor { b, at: 0 }
    }
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], String> {
        if self.b.len() - self.at < n {
            return Err(format!("short at {what}"));
        }
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self, what: &str) -> Result<u8, String> {
        Ok(self.take(1, what)?[0])
    }
    fn u16(&mut self, what: &str) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2, what)?.try_into().unwrap()))
    }
    fn u64(&mut self, what: &str) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.take(8, what)?.try_into().unwrap()))
    }
    fn end(&self) -> Result<(), String> {
        if self.at != self.b.len() {
            return Err(format!(
                "{} bytes after the last field",
                self.b.len() - self.at
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip_and_strictness() {
        let r = Request {
            incarnation: 7,
            installation: [3; 16],
            base: 1,
            acknowledged: 0,
            first: 1,
            chain: [9; 32],
            ops: vec![op(ADD, b"k", Some(b"t")), vec![]],
        };
        let b = r.encode();
        assert_eq!(read_request(&b, Limits::V1), Ok(r.clone()));
        assert!(read_request(
            &b,
            Limits {
                run: 1,
                ..Limits::V1
            }
        )
        .is_err());
        let mut long = b.clone();
        long.push(0);
        assert!(read_request(&long, Limits::V1).is_err());
        assert!(read_request(&b[..b.len() - 1], Limits::V1).is_err());
        let mut zero = r.clone();
        zero.first = 0;
        assert!(read_request(&zero.encode(), Limits::V1).is_err());
        let mut top = r.clone();
        top.first = u64::MAX - 1; // last = MAX: readable
        assert!(read_request(&top.encode(), Limits::V1).is_ok());
        top.first = u64::MAX; // last passes
        assert!(read_request(&top.encode(), Limits::V1).is_err());
        assert_eq!(r.op_length_at(1), COUNT_AT + 2 + 2 + r.ops[0].len());
    }

    #[test]
    fn reply_reader_is_strict() {
        assert_eq!(read_reply(&[3, 5], Limits::V1).1, Ok(Reply::Refusal(5)));
        assert!(read_reply(&[3, 6], Limits::V1).1.is_err());
        assert!(read_reply(&[3, 1, 0], Limits::V1).1.is_err());
        let mut b = vec![2, 3];
        b.extend_from_slice(&5u64.to_be_bytes());
        b.extend_from_slice(&[1; 16]);
        for v in [0u64, 4, 2, 0] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&[0; 32]);
        b.extend_from_slice(&1u16.to_be_bytes());
        text(&mut b, b"k");
        b.push(1);
        text(&mut b, b"title");
        text(&mut b, b"");
        b.extend_from_slice(&1u16.to_be_bytes());
        b.extend_from_slice(&2u64.to_be_bytes());
        b.extend_from_slice(&[2, 6]);
        let (fields, r) = read_reply(&b, Limits::V1);
        let Ok(Reply::Response(resp)) = r else {
            panic!("{fields:?}")
        };
        assert_eq!(resp.kind, 3);
        assert_eq!(resp.images[0].row, Some((b"title".to_vec(), vec![])));
        assert_eq!(
            resp.outcomes[0],
            Outcome {
                number: 2,
                refused: Some(6)
            }
        );
        assert!(read_reply(
            &b,
            Limits {
                kept: 0,
                ..Limits::V1
            }
        )
        .1
        .is_err());
        let mut five = b.clone();
        *five.last_mut().unwrap() = 5;
        assert!(read_reply(&five, Limits::V1).1.is_err());
    }

    fn response_with_order(keys: [u8; 2], outcomes: [u64; 2]) -> Vec<u8> {
        let mut bytes = vec![2, 0];
        bytes.extend_from_slice(&[0; 8 + 16 + 8]);
        bytes.extend_from_slice(&2u64.to_be_bytes()); // position
        bytes.extend_from_slice(&2u64.to_be_bytes()); // frontier
        bytes.extend_from_slice(&[0; 8 + 32]); // acknowledged and chain
        bytes.extend_from_slice(&2u16.to_be_bytes());
        for key in keys {
            text(&mut bytes, &[key]);
            bytes.push(0);
        }
        bytes.extend_from_slice(&2u16.to_be_bytes());
        for number in outcomes {
            bytes.extend_from_slice(&number.to_be_bytes());
            bytes.push(1);
        }
        bytes
    }

    #[test]
    fn reply_reader_rejects_repeated_and_descending_image_keys() {
        let ordered = response_with_order(*b"ab", [1, 2]);
        assert!(read_reply(&ordered, Limits::V1).1.is_ok());
        for keys in [*b"aa", *b"ba"] {
            let (fields, reply) = read_reply(&response_with_order(keys, [1, 2]), Limits::V1);
            assert!(reply.unwrap_err().contains("images out of order"));
            assert!(fields.iter().any(|field| field.name == "images[1].key"));
            assert!(fields
                .iter()
                .any(|field| field.name == "outcomes[1].number"));
        }
    }

    #[test]
    fn reply_reader_rejects_repeated_and_descending_outcome_numbers() {
        for outcomes in [[1, 1], [2, 1]] {
            let (fields, reply) = read_reply(&response_with_order(*b"ab", outcomes), Limits::V1);
            assert!(reply.unwrap_err().contains("outcomes out of order"));
            assert!(fields
                .iter()
                .any(|field| field.name == "outcomes[1].number"));
            assert!(fields
                .iter()
                .any(|field| field.name == "outcomes[1].verdict"));
        }
    }

    #[test]
    fn chain_and_key_shapes() {
        let c0 = chain0(&[0; 16], 1);
        assert_ne!(c0, chain0(&[0; 16], 2));
        assert_ne!(chain_next(&c0, b""), c0);
        let k = note_key(&[0; 16], 1);
        assert_eq!(k.len(), 37);
        assert!(k.starts_with(b"note-"));
        assert_eq!(show_op(&op(REMOVE, b"k", None)), "remove \"k\"");
        assert!(show_op(&op(REMOVE, b"", None)).starts_with("malformed"));
    }
}
