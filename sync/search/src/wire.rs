//! The judge's own reading of LLP 1203.000: packets (§5.2), hashes (§5.2), the rule (§5.3), a
//! new note's key (§5.7), and the fold (P6). The judge reads and writes packets through this module.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Key to the row in the collection's codec (§5.3: a title text, then a body text).
pub type Rows = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Verdict {
    Accepted,
    Refused(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Request {
    pub incarnation: u64,
    pub installation: [u8; 16],
    pub base: u64,
    pub acknowledged: u64,
    pub first: u64,
    pub chain: [u8; 32],
    pub ops: Vec<Vec<u8>>,
}

pub const CHANGES: u8 = 0;
pub const GAP: u8 = 1;
pub const MISMATCH: u8 = 2;
pub const WHOLE: u8 = 3;
pub const STALE: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Response {
    pub kind: u8,
    pub incarnation: u64,
    pub installation: [u8; 16],
    pub base: u64,
    pub position: u64,
    pub frontier: u64,
    pub acknowledged: u64,
    pub chain: [u8; 32],
    /// Key, and the row or `None` for a removal (presence 0).
    pub images: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    pub outcomes: Vec<(u64, Verdict)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Reply {
    Response(Response),
    Refusal(u8),
    Unreadable,
}

// ---------------------------------------------------------------- hashes (§5.2, §5.7)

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

/// The search's deterministic default draw, preserving the original histories.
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

// ---------------------------------------------------------------- writing

fn put_text(out: &mut Vec<u8>, t: &[u8]) {
    out.extend_from_slice(&(t.len() as u16).to_be_bytes());
    out.extend_from_slice(t);
}

pub fn encode_request(r: &Request) -> Vec<u8> {
    let mut out = vec![1u8];
    out.extend_from_slice(&r.incarnation.to_be_bytes());
    out.extend_from_slice(&r.installation);
    out.extend_from_slice(&r.base.to_be_bytes());
    out.extend_from_slice(&r.acknowledged.to_be_bytes());
    out.extend_from_slice(&r.first.to_be_bytes());
    out.extend_from_slice(&r.chain);
    out.extend_from_slice(&(r.ops.len() as u16).to_be_bytes());
    for op in &r.ops {
        put_text(&mut out, op);
    }
    out
}

/// A response as §5.2 lays it out; the world uses it to alter replies no server sent.
pub fn encode_response(r: &Response) -> Vec<u8> {
    let mut out = vec![2u8, r.kind];
    out.extend_from_slice(&r.incarnation.to_be_bytes());
    out.extend_from_slice(&r.installation);
    out.extend_from_slice(&r.base.to_be_bytes());
    out.extend_from_slice(&r.position.to_be_bytes());
    out.extend_from_slice(&r.frontier.to_be_bytes());
    out.extend_from_slice(&r.acknowledged.to_be_bytes());
    out.extend_from_slice(&r.chain);
    out.extend_from_slice(&(r.images.len() as u16).to_be_bytes());
    for (k, v) in &r.images {
        put_text(&mut out, k);
        match v {
            Some(row) => {
                out.push(1);
                out.extend_from_slice(row);
            }
            None => out.push(0),
        }
    }
    out.extend_from_slice(&(r.outcomes.len() as u16).to_be_bytes());
    for (n, v) in &r.outcomes {
        out.extend_from_slice(&n.to_be_bytes());
        match v {
            Verdict::Accepted => out.push(1),
            Verdict::Refused(x) => {
                out.push(2);
                out.push(*x);
            }
        }
    }
    out
}

pub fn encode_row(title: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_text(&mut out, title);
    put_text(&mut out, body);
    out
}

/// An operation of the codec (§5.3): tag, key, and a title or a text. `None` when the
/// codec cannot write it (a key outside 1 to 128 bytes, a title or text over 4,096 bytes, or
/// text that is not UTF-8).
pub fn encode_op(tag: u8, key: &[u8], field: Option<&[u8]>) -> Option<Vec<u8>> {
    if key.is_empty() || key.len() > 128 || std::str::from_utf8(key).is_err() {
        return None;
    }
    let mut out = vec![tag];
    put_text(&mut out, key);
    if let Some(f) = field {
        if f.len() > 4096 || std::str::from_utf8(f).is_err() {
            return None;
        }
        put_text(&mut out, f);
    }
    Some(out)
}

// ---------------------------------------------------------------- reading (§5.2, strictly)

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    /// Whether keys, and numbers, must ascend (§5.2); false only in a seeded wrong version.
    keys: bool,
    numbers: bool,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(2)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.bytes(8)?.try_into().ok()?))
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }
    /// Text: a 16-bit length and that many bytes of UTF-8, the length within `lo..=hi`.
    fn text(&mut self, lo: usize, hi: usize) -> Option<&'a [u8]> {
        let n = self.u16()? as usize;
        if n < lo || n > hi {
            return None;
        }
        let t = self.bytes(n)?;
        std::str::from_utf8(t).ok()?;
        Some(t)
    }
    fn done(&self) -> bool {
        self.at == self.b.len()
    }
}

/// A row in the collection's codec: (title, body), read strictly (title at most 64 bytes, body
/// at most 256).
pub fn decode_row(row: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut r = Reader {
        b: row,
        at: 0,
        keys: true,
        numbers: true,
    };
    let t = r.text(0, 64)?.to_vec();
    let b = r.text(0, 256)?.to_vec();
    r.done().then_some((t, b))
}

fn read_row(r: &mut Reader) -> Option<Vec<u8>> {
    let start = r.at;
    r.text(0, 64)?;
    r.text(0, 256)?;
    Some(r.b[start..r.at].to_vec())
}

pub fn decode_reply(bytes: &[u8], rows_limit: u16, kept_limit: u16) -> Reply {
    decode_reply_ordered(bytes, rows_limit, kept_limit, true, true)
}

/// The reader with §5.2's order of keys (`keys`) or of numbers (`numbers`) left unread: only
/// for the seeded wrong versions of `plain`, which read a response as the page did not say.
pub fn decode_reply_ordered(
    bytes: &[u8],
    rows_limit: u16,
    kept_limit: u16,
    keys: bool,
    numbers: bool,
) -> Reply {
    let mut r = Reader {
        b: bytes,
        at: 0,
        keys,
        numbers,
    };
    match r.u8() {
        Some(3) => match (r.u8(), r.done()) {
            (Some(reason @ 1..=5), true) => Reply::Refusal(reason),
            _ => Reply::Unreadable,
        },
        Some(2) => decode_response(&mut r, rows_limit, kept_limit)
            .map(Reply::Response)
            .unwrap_or(Reply::Unreadable),
        _ => Reply::Unreadable,
    }
}

fn decode_response(r: &mut Reader, rows_limit: u16, kept_limit: u16) -> Option<Response> {
    let kind = r.u8()?;
    if kind > STALE {
        return None;
    }
    let incarnation = r.u64()?;
    let installation = r.arr::<16>()?;
    let base = r.u64()?;
    let position = r.u64()?;
    let frontier = r.u64()?;
    let acknowledged = r.u64()?;
    let chain = r.arr::<32>()?;
    let n = r.u16()?;
    if n > rows_limit {
        return None;
    }
    let mut images = Vec::new();
    for _ in 0..n {
        let key = r.text(1, 128)?.to_vec();
        let image = match r.u8()? {
            1 => Some(read_row(r)?),
            0 => None,
            _ => return None,
        };
        // LLP 1203.000 §5.2: a repeated key, or keys out of ascending
        // order, make the response unreadable.
        if r.keys
            && images
                .last()
                .is_some_and(|(last, _): &(Vec<u8>, _)| *last >= key)
        {
            return None;
        }
        images.push((key, image));
    }
    let n = r.u16()?;
    if n > kept_limit {
        return None;
    }
    let mut outcomes = Vec::new();
    for _ in 0..n {
        let number = r.u64()?;
        let verdict = match r.u8()? {
            1 => Verdict::Accepted,
            2 => Verdict::Refused(r.u8()?),
            _ => return None,
        };
        // Outcomes must be strictly ascending by number.
        if r.numbers
            && outcomes
                .last()
                .is_some_and(|(last, _): &(u64, _)| *last >= number)
        {
            return None;
        }
        outcomes.push((number, verdict));
    }
    r.done().then_some(Response {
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
    })
}

pub fn decode_request(bytes: &[u8], run_limit: u16) -> Option<Request> {
    let mut r = Reader {
        b: bytes,
        at: 0,
        keys: true,
        numbers: true,
    };
    if r.u8()? != 1 {
        return None;
    }
    let incarnation = r.u64()?;
    let installation = r.arr::<16>()?;
    let base = r.u64()?;
    let acknowledged = r.u64()?;
    let first = r.u64()?;
    let chain = r.arr::<32>()?;
    let n = r.u16()?;
    if n > run_limit {
        return None;
    }
    let mut ops = Vec::new();
    for _ in 0..n {
        ops.push(r.text_raw(4229)?.to_vec());
    }
    if first == 0 || (first - 1).checked_add(n as u64).is_none() {
        return None;
    }
    r.done().then_some(Request {
        incarnation,
        installation,
        base,
        acknowledged,
        first,
        chain,
        ops,
    })
}

impl<'a> Reader<'a> {
    /// An operation: a byte length (0 to `hi`) and that many bytes, not read as text.
    fn text_raw(&mut self, hi: usize) -> Option<&'a [u8]> {
        let n = self.u16()? as usize;
        if n > hi {
            return None;
        }
        self.bytes(n)
    }
}

// ---------------------------------------------------------------- the rule (§5.3)

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    Refused(u8),
    Unchanged,
    /// One key's new row, or `None` for its removal.
    Changed(Vec<u8>, Option<Vec<u8>>),
}

/// An operation read as §5.3 says: `None` when not readable.
pub fn decode_op(op: &[u8]) -> Option<(u8, Vec<u8>, Option<Vec<u8>>)> {
    let mut r = Reader {
        b: op,
        at: 0,
        keys: true,
        numbers: true,
    };
    let tag = r.u8()?;
    let key = r.text(1, 128)?.to_vec();
    let field = match tag {
        0 | 1 | 3 => Some(r.text(0, 4096)?.to_vec()),
        2 => None,
        _ => return None,
    };
    r.done().then_some((tag, key, field))
}

pub fn apply(rows: &Rows, op: &[u8], rows_limit: u16) -> Applied {
    let Some((tag, key, field)) = decode_op(op) else {
        return Applied::Refused(4);
    };
    let current = rows
        .get(&key)
        .map(|r| decode_row(r).expect("a row the judge wrote or read"));
    match tag {
        0 => {
            let title = field.unwrap();
            if title.len() > 64 {
                Applied::Refused(1)
            } else if current.is_some() {
                Applied::Refused(3)
            } else if rows.len() >= rows_limit as usize {
                Applied::Refused(7)
            } else {
                Applied::Changed(key, Some(encode_row(&title, b"")))
            }
        }
        1 => {
            let title = field.unwrap();
            match current {
                _ if title.len() > 64 => Applied::Refused(1),
                None => Applied::Refused(2),
                Some((t, _)) if t == title => Applied::Unchanged,
                Some((_, body)) => Applied::Changed(key, Some(encode_row(&title, &body))),
            }
        }
        2 => match current {
            None => Applied::Unchanged,
            Some(_) => Applied::Changed(key, None),
        },
        _ => {
            let text = field.unwrap();
            match current {
                None => Applied::Refused(2),
                Some(_) if text.is_empty() => Applied::Unchanged,
                Some((t, body)) => {
                    if body.len() + text.len() > 256 {
                        Applied::Refused(6)
                    } else {
                        let mut b = body;
                        b.extend_from_slice(&text);
                        Applied::Changed(key, Some(encode_row(&t, &b)))
                    }
                }
            }
        }
    }
}

/// P6's fold: begin with `confirmed`; for each pending operation in order, `apply`; where it
/// refuses, keep the rows so far.
pub fn fold<'a>(
    confirmed: &Rows,
    pending: impl IntoIterator<Item = &'a [u8]>,
    rows_limit: u16,
) -> Rows {
    let mut rows = confirmed.clone();
    for op in pending {
        if let Applied::Changed(k, v) = apply(&rows, op, rows_limit) {
            match v {
                Some(row) => {
                    rows.insert(k, row);
                }
                None => {
                    rows.remove(&k);
                }
            }
        }
    }
    rows
}

/// P6's view: the fold in key order, a row marked pending when the confirmed rows hold no row
/// of its key or a different image for it.
pub fn view(confirmed: &Rows, folded: &Rows) -> Vec<exact_sync_api::ViewRow> {
    folded
        .iter()
        .map(|(k, r)| exact_sync_api::ViewRow {
            key: k.clone(),
            row: r.clone(),
            pending: confirmed.get(k) != Some(r),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! The judge's reading of §5.2 and §5.3, case by case.
    use super::*;

    fn rows(pairs: &[(&[u8], &[u8])]) -> Rows {
        pairs
            .iter()
            .map(|(k, t)| (k.to_vec(), encode_row(t, b"")))
            .collect()
    }

    #[test]
    fn the_rule_row_by_row() {
        let op = |tag, key: &[u8], f: Option<&[u8]>| encode_op(tag, key, f).unwrap();
        let one = rows(&[(b"a", b"t")]);
        let two = rows(&[(b"a", b"t"), (b"b", b"u")]);
        let long = [b'x'; 65];
        assert_eq!(
            apply(&one, &op(0, b"c", Some(&long)), 2),
            Applied::Refused(1)
        );
        assert_eq!(
            apply(&one, &op(0, b"a", Some(b"t")), 2),
            Applied::Refused(3)
        );
        assert_eq!(
            apply(&two, &op(0, b"c", Some(b"t")), 2),
            Applied::Refused(7)
        );
        assert_eq!(
            apply(&one, &op(0, b"c", Some(b"t")), 2),
            Applied::Changed(b"c".to_vec(), Some(encode_row(b"t", b"")))
        );
        assert_eq!(
            apply(&one, &op(1, b"c", Some(b"t")), 2),
            Applied::Refused(2)
        );
        assert_eq!(apply(&one, &op(1, b"a", Some(b"t")), 2), Applied::Unchanged);
        assert_eq!(apply(&one, &op(2, b"c", None), 2), Applied::Unchanged);
        assert_eq!(
            apply(&one, &op(2, b"a", None), 2),
            Applied::Changed(b"a".to_vec(), None)
        );
        assert_eq!(
            apply(&one, &op(3, b"c", Some(b"x")), 2),
            Applied::Refused(2)
        );
        assert_eq!(apply(&one, &op(3, b"a", Some(b"")), 2), Applied::Unchanged);
        assert_eq!(
            apply(&one, &op(3, b"a", Some(&[b'x'; 257])), 2),
            Applied::Refused(6)
        );
        assert_eq!(
            apply(&one, &op(3, b"a", Some(b"x")), 2),
            Applied::Changed(b"a".to_vec(), Some(encode_row(b"t", b"x")))
        );
        assert_eq!(apply(&one, &[0xff], 2), Applied::Refused(4));
        let mut trailing = op(2, b"a", None);
        trailing.push(0);
        assert_eq!(apply(&one, &trailing, 2), Applied::Refused(4));
    }

    #[test]
    fn a_new_notes_key() {
        let k = note_key(&[1; 16], 1);
        assert_eq!(k.len(), 5 + 32);
        assert!(k.starts_with(b"note-"));
        assert!(k[5..]
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)));
        assert_ne!(k, note_key(&[1; 16], 2));
    }

    #[test]
    fn packets_read_strictly() {
        let req = Request {
            incarnation: 7,
            installation: [1; 16],
            base: 3,
            acknowledged: 1,
            first: 2,
            chain: [9; 32],
            ops: vec![vec![2, 0, 1, b'a']],
        };
        let b = encode_request(&req);
        assert_eq!(decode_request(&b, 2), Some(req.clone()));
        let mut extra = b.clone();
        extra.push(0);
        assert_eq!(decode_request(&extra, 2), None);
        assert_eq!(
            decode_request(
                &encode_request(&Request {
                    first: 0,
                    ..req.clone()
                }),
                2
            ),
            None
        );
        let r = Response {
            kind: CHANGES,
            incarnation: 7,
            installation: [1; 16],
            base: 0,
            position: 2,
            frontier: 1,
            acknowledged: 0,
            chain: [3; 32],
            images: vec![
                (b"a".to_vec(), Some(encode_row(b"t", b""))),
                (b"b".to_vec(), None),
            ],
            outcomes: vec![(1, Verdict::Refused(2))],
        };
        let b = encode_response(&r);
        assert_eq!(decode_reply(&b, 2, 4), Reply::Response(r.clone()));
        assert_eq!(
            decode_reply(&b, 1, 4),
            Reply::Unreadable,
            "an image count above ROWS"
        );
        let mut extra = b.clone();
        extra.push(0);
        assert_eq!(decode_reply(&extra, 2, 4), Reply::Unreadable);
        assert_eq!(decode_reply(&[3, 2], 2, 4), Reply::Refusal(2));
        assert_eq!(decode_reply(&[3, 0], 2, 4), Reply::Unreadable);
        assert_eq!(decode_reply(&[3, 6], 2, 4), Reply::Unreadable);
        let accepted = encode_response(&Response {
            outcomes: vec![(1, Verdict::Accepted)],
            ..r.clone()
        });
        for verdict in [0, 3] {
            let mut malformed = accepted.clone();
            *malformed.last_mut().unwrap() = verdict;
            assert_eq!(decode_reply(&malformed, 2, 4), Reply::Unreadable);
        }
        for reason in u8::MIN..=u8::MAX {
            let mut response = r.clone();
            response.outcomes[0].1 = Verdict::Refused(reason);
            let bytes = encode_response(&response);
            assert_eq!(decode_reply(&bytes, 2, 4), Reply::Response(response));
        }
    }
}
