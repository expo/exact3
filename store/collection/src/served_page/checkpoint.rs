use exact_collection_api::{Collection, Holding, Refusal, Row, Scalar, Wire};
use sha2::{Digest, Sha256};

const VERSION: u8 = 2;

/// A proposed or recovered page identity. The attempt derives the served offset.
#[derive(Clone, Copy)]
pub struct Checkpoint {
    pub id: u64,
    pub page: u32,
    pub next: bool,
    pub rows: [u8; 32],
    offset: u32,
}

impl Checkpoint {
    pub fn new(id: u64, page: u32, next: bool, rows: [u8; 32]) -> Self {
        Self {
            id,
            page,
            next,
            rows,
            offset: 0,
        }
    }

    /// Compare the checkpoint with the rows as submitted, before assigning ranks.
    pub fn matches_rows(self, rows: &[Row]) -> Result<bool, Refusal> {
        Ok(self.rows == digest(rows)?)
    }

    pub(super) fn read(bytes: &[u8]) -> Result<Self, Refusal> {
        let [VERSION, bytes @ ..] = bytes else {
            return Err(Refusal::DamagedStore);
        };
        let bytes = &mut &*bytes;
        let malformed = |_| Refusal::DamagedStore;
        let load = Self {
            id: u64::read(bytes).map_err(malformed)?,
            page: u32::read(bytes).map_err(malformed)?,
            offset: u32::read(bytes).map_err(malformed)?,
            next: bool::read(bytes).map_err(malformed)?,
            rows: (*bytes).try_into().map_err(|_| Refusal::DamagedStore)?,
        };
        if load.id == 0 || load.page == 0 {
            return Err(Refusal::DamagedStore);
        }
        Ok(load)
    }

    pub(super) fn write(self) -> [u8; 50] {
        let mut bytes = [0; 50];
        bytes[0] = VERSION;
        bytes[1..9].copy_from_slice(&self.id.to_be_bytes());
        bytes[9..13].copy_from_slice(&self.page.to_be_bytes());
        bytes[13..17].copy_from_slice(&self.offset.to_be_bytes());
        bytes[17] = u8::from(self.next);
        bytes[18..].copy_from_slice(&self.rows);
        bytes
    }

    pub(super) fn start(&mut self, previous: Option<Self>) -> Result<(), Refusal> {
        match previous {
            None if self.id == 1 && self.page == 1 => self.offset = 0,
            Some(prior)
                if prior.next
                    && prior.id == self.id
                    && (self.page == 1 || prior.page.checked_add(1) == Some(self.page)) =>
            {
                self.offset = prior.offset;
            }
            _ => return Err(Refusal::StatePrecondition),
        }
        Ok(())
    }

    pub(super) fn take_rank(&mut self) -> Result<u64, Refusal> {
        let position = self.offset;
        self.offset = position.checked_add(1).ok_or(Refusal::Exhausted)?;
        Ok(u64::from(position))
    }
}

pub(super) fn digest(rows: &[Row]) -> Result<[u8; 32], Refusal> {
    let mut hash = Sha256::new();
    let mut bytes = Vec::new();
    for row in rows {
        row.write(&mut bytes).map_err(|_| Refusal::WrongShape)?;
        hash.update(&bytes);
        bytes.clear();
    }
    Ok(hash.finalize().into())
}

pub(super) fn declaration(collection: &Collection<'_>) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(collection.shape.to_be_bytes());
    hash.update(collection.version.to_be_bytes());
    hash.update([match collection.holding {
        Holding::Resident => 0,
        Holding::Windowed => 1,
        Holding::Scoped => 2,
    }]);
    hash.update((collection.fields.len() as u64).to_be_bytes());
    for field in collection.fields {
        let kind = match field.scalar {
            Scalar::Unsigned => 0,
            Scalar::Signed => 1,
            Scalar::Number => 2,
            Scalar::Boolean => 3,
            Scalar::Text => 4,
            Scalar::Bytes => 5,
        };
        hash.update(field.number.to_be_bytes());
        hash.update([
            kind,
            u8::from(field.nullable),
            u8::from(field.apart.is_some()),
        ]);
    }
    hash.update((collection.primary.len() as u64).to_be_bytes());
    for field in collection.primary {
        hash.update(field.to_be_bytes());
    }
    hash.update((collection.order.len() as u64).to_be_bytes());
    for order in collection.order {
        hash.update(order.field.to_be_bytes());
        hash.update([u8::from(order.descending)]);
    }
    hash.finalize().into()
}
