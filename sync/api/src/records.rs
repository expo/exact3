use crate::{Head, Kept};

const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    Version(u8),
    Short,
    Trailing,
}

pub fn encode_head(head: &Head) -> Vec<u8> {
    let mut bytes = vec![VERSION];
    bytes.extend(head.incarnation.to_be_bytes());
    bytes.extend(head.installation);
    bytes.extend(head.last_saved.to_be_bytes());
    bytes.extend(head.frontier.to_be_bytes());
    bytes.extend(head.strict_frontier.to_be_bytes());
    bytes.extend(head.frontier_chain);
    bytes
}

pub fn decode_head(bytes: &[u8]) -> Result<Head, RecordError> {
    read(bytes, |input| {
        Ok(Head {
            incarnation: u64::from_be_bytes(input.fixed()?),
            installation: input.fixed()?,
            last_saved: u64::from_be_bytes(input.fixed()?),
            frontier: u64::from_be_bytes(input.fixed()?),
            strict_frontier: u64::from_be_bytes(input.fixed()?),
            frontier_chain: input.fixed()?,
        })
    })
}

pub fn encode_pending(operation: &[u8]) -> Vec<u8> {
    let mut bytes = vec![VERSION];
    put_bytes(&mut bytes, operation);
    bytes
}

pub fn decode_pending(bytes: &[u8]) -> Result<Vec<u8>, RecordError> {
    read(bytes, |input| input.operation())
}

pub fn encode_kept(kept: &Kept) -> Vec<u8> {
    let mut bytes = vec![VERSION, kept.reason];
    put_bytes(&mut bytes, &kept.operation);
    bytes
}

pub fn decode_kept(bytes: &[u8]) -> Result<Kept, RecordError> {
    read(bytes, |input| {
        Ok(Kept {
            reason: input.fixed::<1>()?[0],
            operation: input.operation()?,
        })
    })
}

fn put_bytes(bytes: &mut Vec<u8>, operation: &[u8]) {
    bytes.extend((operation.len() as u64).to_be_bytes());
    bytes.extend_from_slice(operation);
}

fn read<T>(
    bytes: &[u8],
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, RecordError>,
) -> Result<T, RecordError> {
    let mut reader = Reader(bytes);
    let version = reader.fixed::<1>()?[0];
    if version != VERSION {
        return Err(RecordError::Version(version));
    }
    let value = decode(&mut reader)?;
    if !reader.0.is_empty() {
        return Err(RecordError::Trailing);
    }
    Ok(value)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], RecordError> {
        let (head, tail) = self.0.split_first_chunk().ok_or(RecordError::Short)?;
        self.0 = tail;
        Ok(*head)
    }

    fn operation(&mut self) -> Result<Vec<u8>, RecordError> {
        let len =
            usize::try_from(u64::from_be_bytes(self.fixed()?)).map_err(|_| RecordError::Short)?;
        let (head, tail) = self.0.split_at_checked(len).ok_or(RecordError::Short)?;
        self.0 = tail;
        Ok(head.to_vec())
    }
}
