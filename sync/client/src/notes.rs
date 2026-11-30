//! The Notes codecs and the part of the §5.3 rule observable in the fold.

use std::convert::Infallible;

use exact_sync_api::{Intent, Rows};

use crate::wire::{BODY_BYTES, KEY_BYTES, Reader, TITLE_BYTES, put_bytes};

const CONTENT_BYTES: usize = 4096;

pub fn encode_saved(intent: &Intent) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let bytes = match intent {
        Intent::Add { key, title } => {
            return Some((operation(0, key, Some(title))?, Some(key.clone())));
        }
        Intent::Replace { key, title } => operation(1, key, Some(title)),
        Intent::Remove { key } => operation(2, key, None),
        Intent::Append { key, text } => operation(3, key, Some(text)),
    };
    Some((bytes?, None))
}

/// The binding code for an outcome reason this build does not recognize.
pub const UNKNOWN_REASON_CODE: &str = "unknown";

/// Whether the Notes rule has a code and message for this outcome reason.
pub const fn is_known_reason(reason: u8) -> bool {
    matches!(reason, 1..=4 | 6..=7)
}

pub fn operation(tag: u8, key: &[u8], content: Option<&[u8]>) -> Option<Vec<u8>> {
    if !(1..=KEY_BYTES).contains(&key.len()) || std::str::from_utf8(key).is_err() {
        return None;
    }
    let mut bytes = vec![tag];
    put_bytes(&mut bytes, key);
    if let Some(content) = content {
        if content.len() > CONTENT_BYTES || std::str::from_utf8(content).is_err() {
            return None;
        }
        put_bytes(&mut bytes, content);
    }
    Some(bytes)
}

enum Operation<'a> {
    Add(&'a [u8], &'a [u8]),
    Replace(&'a [u8], &'a [u8]),
    Remove(&'a [u8]),
    Append(&'a [u8], &'a [u8]),
}

fn decode(bytes: &[u8]) -> Option<Operation<'_>> {
    let mut reader = Reader::new(bytes);
    let tag = reader.byte()?;
    let key = reader.text(1, KEY_BYTES)?;
    let operation = match tag {
        0 => Operation::Add(key, reader.text(0, CONTENT_BYTES)?),
        1 => Operation::Replace(key, reader.text(0, CONTENT_BYTES)?),
        2 => Operation::Remove(key),
        3 => Operation::Append(key, reader.text(0, CONTENT_BYTES)?),
        _ => return None,
    };
    reader.done().then_some(operation)
}

pub fn row_parts(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut reader = Reader::new(bytes);
    Some((reader.text(0, TITLE_BYTES)?, reader.text(0, BODY_BYTES)?))
}

pub fn row(title: &[u8], body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    put_bytes(&mut bytes, title);
    put_bytes(&mut bytes, body);
    bytes
}

pub(crate) trait FoldRows<'operation> {
    type Error;

    fn get(&mut self, key: &'operation [u8]) -> Result<Option<&[u8]>, Self::Error>;
    fn put(&mut self, key: &'operation [u8], row: Vec<u8>);
    fn remove(&mut self, key: &'operation [u8]);
    fn count(&mut self) -> Result<usize, Self::Error>;
}

impl FoldRows<'_> for Rows {
    type Error = Infallible;

    fn get(&mut self, key: &[u8]) -> Result<Option<&[u8]>, Self::Error> {
        Ok(Rows::get(self, key).map(Vec::as_slice))
    }

    fn put(&mut self, key: &[u8], row: Vec<u8>) {
        if let Some(previous) = self.get_mut(key) {
            *previous = row;
        } else {
            self.insert(key.to_vec(), row);
        }
    }

    fn remove(&mut self, key: &[u8]) {
        Rows::remove(self, key);
    }

    fn count(&mut self) -> Result<usize, Self::Error> {
        Ok(self.len())
    }
}

pub(crate) fn lay<'a, R: FoldRows<'a>>(
    rows: &mut R,
    bytes: &'a [u8],
    limit: u16,
) -> Result<(), R::Error> {
    // Refused and unchanged operations both leave these rows alone. Only the
    // server's verdict, obtained by install, can move a write into kept refusals.
    match decode(bytes) {
        Some(Operation::Add(key, title)) => {
            if title.len() <= TITLE_BYTES
                && rows.get(key)?.is_none()
                && rows.count()? < usize::from(limit)
            {
                rows.put(key, row(title, b""));
            }
        }
        Some(Operation::Replace(key, title)) => {
            if title.len() <= TITLE_BYTES
                && let Some(encoded) = rows.get(key)?
                && let Some((previous, body)) = row_parts(encoded)
                && title != previous
            {
                let changed = row(title, body);
                rows.put(key, changed);
            }
        }
        Some(Operation::Remove(key)) => {
            if rows.get(key)?.is_some() {
                rows.remove(key);
            }
        }
        Some(Operation::Append(key, text)) => {
            if !text.is_empty()
                && let Some(encoded) = rows.get(key)?
                && let Some((title, body)) = row_parts(encoded)
                && body.len() + text.len() <= BODY_BYTES
            {
                let changed = row(title, &[body, text].concat());
                rows.put(key, changed);
            }
        }
        None => {}
    }
    Ok(())
}
