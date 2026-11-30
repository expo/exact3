//! The packet grammar in LLP 1203.000 §5.2.

use exact_sync_api::{Installation, Limits};
use sha2::{Digest, Sha256};

pub(crate) type Chain = [u8; 32];
pub const KEY_BYTES: usize = 128;
pub(crate) const TITLE_BYTES: usize = 64;
pub(crate) const BODY_BYTES: usize = 256;

pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (field, rest) = self.rest.split_at_checked(len)?;
        self.rest = rest;
        Some(field)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(crate) fn byte(&mut self) -> Option<u8> {
        let [byte] = self.array()?;
        Some(byte)
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.array()?))
    }

    fn count(&mut self, max: u16) -> Option<u16> {
        let count = u16::from_be_bytes(self.array()?);
        (count <= max).then_some(count)
    }

    pub(crate) fn text(&mut self, min: usize, max: usize) -> Option<&'a [u8]> {
        let len = usize::from(u16::from_be_bytes(self.array()?));
        if !(min..=max).contains(&len) {
            return None;
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes).ok()?;
        Some(bytes)
    }

    pub(crate) fn done(&self) -> bool {
        self.rest.is_empty()
    }

    fn row(&mut self) -> Option<&'a [u8]> {
        let before = self.rest;
        self.text(0, TITLE_BYTES)?;
        self.text(0, BODY_BYTES)?;
        before.get(..before.len() - self.rest.len())
    }
}

// Callers write only fields already bounded by the codec or a u16 limit.
pub(crate) fn put_bytes(packet: &mut Vec<u8>, bytes: &[u8]) {
    packet.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    packet.extend_from_slice(bytes);
}

pub(crate) fn hash(parts: &[&[u8]]) -> Chain {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part);
    }
    digest.finalize().into()
}

pub(crate) fn start_chain(installation: Installation, incarnation: u64) -> Chain {
    hash(&[
        b"numbered/1/chain",
        &installation,
        &incarnation.to_be_bytes(),
    ])
}

pub(crate) fn extend_chain(previous: Chain, operation: &[u8]) -> Chain {
    let operation_hash = hash(&[b"numbered/1/operation", operation]);
    hash(&[&previous, &operation_hash])
}

#[derive(PartialEq, Eq)]
pub(crate) enum Kind {
    Changes,
    Gap,
    Mismatch,
    Whole,
    Stale,
}

pub(crate) struct RowImage<'a> {
    pub(crate) key: &'a [u8],
    pub(crate) row: Option<&'a [u8]>,
}

pub(crate) struct Response<'a> {
    pub(crate) kind: Kind,
    pub(crate) incarnation: u64,
    pub(crate) installation: Installation,
    pub(crate) base: u64,
    pub(crate) position: u64,
    pub(crate) frontier: u64,
    pub(crate) acknowledged: u64,
    pub(crate) chain: Chain,
    pub(crate) images: Vec<RowImage<'a>>,
    pub(crate) outcomes: Vec<(u64, Option<u8>)>,
}

pub(crate) enum Reply<'a> {
    Refusal(u8),
    Response(Response<'a>),
}

pub(crate) fn reply(bytes: &[u8], limits: Limits) -> Option<Reply<'_>> {
    let mut reader = Reader::new(bytes);
    let reply = match reader.byte()? {
        2 => Reply::Response(response(&mut reader, limits)?),
        3 => match reader.byte()? {
            reason @ 1..=5 => Reply::Refusal(reason),
            _ => return None,
        },
        _ => return None,
    };
    reader.done().then_some(reply)
}

fn response<'a>(reader: &mut Reader<'a>, limits: Limits) -> Option<Response<'a>> {
    let kind = match reader.byte()? {
        0 => Kind::Changes,
        1 => Kind::Gap,
        2 => Kind::Mismatch,
        3 => Kind::Whole,
        4 => Kind::Stale,
        _ => return None,
    };
    let incarnation = reader.number()?;
    let installation = reader.array()?;
    let base = reader.number()?;
    let position = reader.number()?;
    let frontier = reader.number()?;
    let acknowledged = reader.number()?;
    let chain = reader.array()?;

    let mut images = Vec::new();
    let mut last_key = None;
    for _ in 0..reader.count(limits.rows)? {
        let key = reader.text(1, KEY_BYTES)?;
        if last_key.is_some_and(|last| last >= key) {
            return None;
        }
        let row = match reader.byte()? {
            0 => None,
            1 => Some(reader.row()?),
            _ => return None,
        };
        images.push(RowImage { key, row });
        last_key = Some(key);
    }

    let mut outcomes = Vec::new();
    let mut last_number = None;
    for _ in 0..reader.count(limits.kept)? {
        let number = reader.number()?;
        if last_number.is_some_and(|last| last >= number) {
            return None;
        }
        let refusal = match reader.byte()? {
            1 => None,
            2 => Some(reader.byte()?),
            _ => return None,
        };
        outcomes.push((number, refusal));
        last_number = Some(number);
    }

    Some(Response {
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
