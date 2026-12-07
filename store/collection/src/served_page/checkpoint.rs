use exact_collection_api::{Collection, Holding, Refusal, Row, Scalar, Wire};
use sha2::{Digest, Sha256};

/// A load that has never reloaded: every row is in space 0.
const VERSION: u8 = 2;
/// A reload is staging or has published: the checkpoint also names the active space and
/// the staging one. A reader of version 2 alone refuses it as damaged.
const SPACES_VERSION: u8 = 3;
pub(super) const BYTES: usize = 50;
pub(super) const SPACES_BYTES: usize = BYTES + 8;

/// Where an admitted page's rows go.
pub(super) enum Load {
    /// The first load writes each page into space 0, which reads show.
    First,
    /// A later load stages in its own space; its final page makes that space the one reads
    /// show. `retired` are the spaces this page's commit hands to reclaim.
    Reload { retired: [Option<u32>; 2] },
    /// The same page as the one committed last, with the same rows: nothing to write.
    Retry,
}

/// A proposed or recovered page identity. The attempt derives the served offset and spaces.
#[derive(Clone, Copy)]
pub struct Checkpoint {
    pub id: u64,
    pub page: u32,
    pub next: bool,
    pub rows: [u8; 32],
    offset: u32,
    active: u32,
    staging: u32,
}

impl Checkpoint {
    pub fn new(id: u64, page: u32, next: bool, rows: [u8; 32]) -> Self {
        Self {
            id,
            page,
            next,
            rows,
            offset: 0,
            active: 0,
            staging: 0,
        }
    }

    /// Compare the checkpoint with the rows as submitted, before assigning ranks.
    pub fn matches_rows(self, rows: &[Row]) -> Result<bool, Refusal> {
        Ok(self.rows == digest(rows)?)
    }

    /// What a staged page of a reload leaves in its space: its rows' digest and next flag.
    pub(super) fn receipt(self) -> Vec<u8> {
        [&self.rows[..], &[u8::from(self.next)]].concat()
    }

    /// The staging space whose receipt for this page decides whether the page is a late
    /// retry: a reload's page before the one `previous` staged last.
    pub(super) fn staged_earlier(self, previous: Option<Self>) -> Option<u32> {
        let prior = previous?;
        let earlier = prior.id == self.id && self.id > 1 && self.page < prior.page;
        (prior.next && earlier && prior.staging != 0).then_some(prior.staging)
    }

    /// The space reads show.
    pub(super) fn active(self) -> u32 {
        self.active
    }

    /// The space this load's pages write.
    pub(super) fn target(self) -> u32 {
        match self.staging {
            0 => self.active,
            staging => staging,
        }
    }

    pub(super) fn reloaded(self) -> bool {
        self.active != 0 || self.staging != 0
    }

    pub(super) fn read(bytes: &[u8]) -> Result<Self, Refusal> {
        let (spaces, bytes) = match bytes {
            [VERSION, bytes @ ..] if bytes.len() == BYTES - 1 => (false, bytes),
            [SPACES_VERSION, bytes @ ..] if bytes.len() == SPACES_BYTES - 1 => (true, bytes),
            _ => return Err(Refusal::DamagedStore),
        };
        let bytes = &mut &*bytes;
        let malformed = |_| Refusal::DamagedStore;
        let mut load = Self {
            id: u64::read(bytes).map_err(malformed)?,
            page: u32::read(bytes).map_err(malformed)?,
            offset: u32::read(bytes).map_err(malformed)?,
            next: bool::read(bytes).map_err(malformed)?,
            rows: bytes
                .get(..32)
                .and_then(|rows| rows.try_into().ok())
                .ok_or(Refusal::DamagedStore)?,
            active: 0,
            staging: 0,
        };
        if spaces {
            *bytes = &bytes[32..];
            load.active = u32::read(bytes).map_err(malformed)?;
            load.staging = u32::read(bytes).map_err(malformed)?;
        }
        // Load 1 is in space 0; an unfinished reload stages past the active space; a
        // complete reload is active in its own space.
        let consistent = match (load.id, load.next, load.staging) {
            (1, _, staging) => staging == 0 && load.active == 0,
            (_, true, staging) => staging > load.active,
            (_, false, staging) => staging == 0 && load.active != 0,
        };
        if load.id == 0 || load.page == 0 || !consistent || spaces != load.reloaded() {
            return Err(Refusal::DamagedStore);
        }
        Ok(load)
    }

    pub(super) fn write(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(SPACES_BYTES);
        bytes.push(match self.reloaded() {
            false => VERSION,
            true => SPACES_VERSION,
        });
        bytes.extend(self.id.to_be_bytes());
        bytes.extend(self.page.to_be_bytes());
        bytes.extend(self.offset.to_be_bytes());
        bytes.push(u8::from(self.next));
        bytes.extend(self.rows);
        if self.reloaded() {
            bytes.extend(self.active.to_be_bytes());
            bytes.extend(self.staging.to_be_bytes());
        }
        bytes
    }

    /// Admit this page after the saved one and say where its rows go. Load 1 writes space 0
    /// page by page. A later load takes the next ID after a complete load; its page one
    /// stages in a fresh space, retiring whatever an unfinished reload of the same or the
    /// previous ID staged, and its final page makes its space the active one, retiring the
    /// space it replaces. `acknowledged` says the staging space holds this page's receipt,
    /// so an earlier page posted again changes nothing. The rows' digest is already set.
    pub(super) fn start(
        &mut self,
        previous: Option<Self>,
        acknowledged: bool,
    ) -> Result<Load, Refusal> {
        // Only the public fields come from the caller: a copied checkpoint's spaces do not.
        (self.offset, self.active, self.staging) = (0, 0, 0);
        let Some(prior) = previous else {
            if self.id == 1 && self.page == 1 {
                return Ok(Load::First);
            }
            return Err(Refusal::StatePrecondition);
        };
        (self.active, self.staging) = (prior.active, prior.staging);
        let identical = (prior.id, prior.page, prior.next, prior.rows)
            == (self.id, self.page, self.next, self.rows);
        if self.id > 1 && (identical || acknowledged) {
            *self = prior;
            return Ok(Load::Retry);
        }
        let follows = prior.page.checked_add(1) == Some(self.page);
        let mut retired = [None; 2];
        if prior.next && prior.id == self.id && (self.page == 1 || follows) {
            // A restarted load 1 keeps its served positions; a restarted reload does not.
            if self.id == 1 || self.page != 1 {
                self.offset = prior.offset;
            }
            if self.id == 1 {
                return Ok(Load::First);
            }
        } else if !(self.page == 1
            && prior.id.checked_add(1) == Some(self.id)
            && (!prior.next || prior.id > 1))
        {
            return Err(Refusal::StatePrecondition);
        }
        if self.page == 1 {
            retired[0] = (prior.staging != 0).then_some(prior.staging);
            let high = prior.active.max(prior.staging);
            self.staging = high
                .checked_add(1)
                .filter(|&space| space < u32::MAX)
                .ok_or(Refusal::Exhausted)?;
        }
        if !self.next {
            retired[1] = Some(self.active);
            (self.active, self.staging) = (self.staging, 0);
        }
        Ok(Load::Reload { retired })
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
