use sha2::{Digest, Sha256};

pub(super) type Chain = [u8; 32];

pub(super) const MAX_OPERATION: usize = 4_229;

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Refusal {
    Unreadable = 1,
    WrongPeer = 2,
    WrongBase = 3,
    TooMany = 4,
    Exhausted = 5,
}

impl Refusal {
    pub(super) fn packet(self) -> Vec<u8> {
        vec![3, self as u8]
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Kind {
    Changes = 0,
    Gap = 1,
    Mismatch = 2,
    Whole = 3,
    Stale = 4,
}

/// Strict framing (LLP 1203.000 §5.2). Take a slice before using any wire length.
pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (field, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(field)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(super) fn byte(&mut self) -> Option<u8> {
        let [byte] = self.array()?;
        Some(byte)
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.array()?))
    }

    fn length(&mut self, max: usize) -> Option<usize> {
        let length = usize::from(u16::from_be_bytes(self.array()?));
        (length <= max).then_some(length)
    }

    fn sized_bytes(&mut self, max: usize) -> Option<&'a [u8]> {
        let length = self.length(max)?;
        self.take(length)
    }

    pub(super) fn text(&mut self, min: usize, max: usize) -> Option<&'a str> {
        let bytes = self.sized_bytes(max)?;
        if bytes.len() < min {
            return None;
        }
        std::str::from_utf8(bytes).ok()
    }

    pub(super) fn end(self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

pub(super) struct Request<'a> {
    pub(super) incarnation: u64,
    pub(super) installation: [u8; 16],
    pub(super) base: u64,
    pub(super) acknowledged: u64,
    pub(super) first: u64,
    pub(super) previous: u64,
    pub(super) last: u64,
    pub(super) chain: Chain,
    pub(super) operations: Vec<&'a [u8]>,
}

impl<'a> Request<'a> {
    pub(super) fn read(bytes: &'a [u8], run: u16) -> Option<Self> {
        let mut reader = Reader::new(bytes);
        if reader.byte()? != 1 {
            return None;
        }
        let incarnation = reader.number()?;
        let installation = reader.array()?;
        let base = reader.number()?;
        let acknowledged = reader.number()?;
        let first = reader.number()?;
        let previous = first.checked_sub(1)?;
        let chain = reader.array()?;
        let count = reader.length(usize::from(run))?;
        let last = previous.checked_add(count as u64)?;
        let mut operations = Vec::new();
        for _ in 0..count {
            operations.push(reader.sized_bytes(MAX_OPERATION)?);
        }
        reader.end()?;

        Some(Self {
            incarnation,
            installation,
            base,
            acknowledged,
            first,
            previous,
            last,
            chain,
            operations,
        })
    }
}

pub(super) fn initial_chain(installation: [u8; 16], incarnation: u64) -> Chain {
    let mut hash = Sha256::new();
    hash.update(b"numbered/1/chain");
    hash.update(installation);
    hash.update(incarnation.to_be_bytes());
    hash.finalize().into()
}

pub(super) fn next_chain(previous: Chain, operation: &[u8]) -> Chain {
    let mut operation_hash = Sha256::new();
    operation_hash.update(b"numbered/1/operation");
    operation_hash.update(operation);
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(operation_hash.finalize());
    hash.finalize().into()
}

pub(super) fn write_text(bytes: &mut Vec<u8>, text: &str) {
    // Every caller writes text already bounded by the Notes rule.
    bytes.extend((text.len() as u16).to_be_bytes());
    bytes.extend(text.as_bytes());
}
