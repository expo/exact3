//! Source-free collection ports for LLP 1172.026.006.

use crate::*;
use exact_store_api::{Epoch, MAX_BATCH_BYTES};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt};

/// An operation's partition-unique identity, retained across reopen (§4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationId {
    pub epoch: Epoch,
    pub counter: u64,
}

/// The full origin head. Creation records sequence zero and no operation (§3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OriginHead {
    pub seq: u64,
    pub last_op: Option<OperationId>,
}

/// One turn's writes, stamped with the full settled head before posting (§4).
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub collection: CollectionId,
    pub op: OperationId,
    pub expected_head: OriginHead,
    pub writes: Vec<Write>,
}

/// A point in the edit's statement order, checked against the earlier points (§3–4).
#[derive(Clone, Debug, PartialEq)]
pub enum Write {
    Add(Row),
    Put(Row),
    /// The named fields of the row with this key change and the others stay (LLP 1203.001
    /// §3): (field number in the shape, value), ascending, distinct, never the key's field
    /// and never empty. An absent key is refused, `KeyMissing`.
    Set {
        key: Key,
        fields: Vec<(u32, Value)>,
    },
    Remove(Key),
}

/// The definite result. A refusal leaves the edit unapplied (§4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditReply {
    Committed { op: OperationId, head: OriginHead },
    Refused { op: OperationId, why: OriginRefusal },
}

/// An uncertain delivery fences the old handle and requires reopening (§6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditDelivery {
    Answer(EditReply),
    Reconcile { op: OperationId },
}

/// A reason and remedy for a refused origin operation (§3–6). `OtherApp` is the app id and
/// collection name the store's catalog holds where the app id is not the opener's: the rows
/// are that app's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OriginRefusal {
    SourceAssigned,
    IdCollision,
    Descriptor,
    OtherApp { app: Box<str>, name: Box<str> },
    NotOpen,
    Damaged,
    RecoveryRequired,
    EditSize(usize),
    KeyPresent { index: usize },
    KeyMissing { index: usize },
    InvalidWrite { index: usize, reason: Invalid },
    InvalidWindow(Invalid),
    Store(StoreWhy),
}

impl fmt::Display for OriginRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceAssigned => f.write_str("remove the source binding from the origin"),
            Self::IdCollision => f.write_str("choose a collection name with a distinct ID"),
            Self::Descriptor => f.write_str("open with the installed origin declaration"),
            Self::OtherApp { app, name } => {
                write!(
                    f,
                    "open as the app `{app}`, whose collection `{name}` these rows are"
                )
            }
            Self::NotOpen => f.write_str("open the origin before editing or reading"),
            Self::Damaged => f.write_str("preserve the rows and reopen from an intact head"),
            Self::RecoveryRequired => f.write_str("reopen and reconcile the pending operation"),
            Self::EditSize(n) => write!(f, "edit has {n} writes. Submit one to eight writes"),
            Self::KeyPresent { index } => write!(f, "key exists at write {index}. Use put"),
            Self::KeyMissing { index } => {
                write!(f, "no row has this key at write {index}. Use add or put")
            }
            Self::InvalidWrite { index, reason } => write!(f, "correct write {index} ({reason:?})"),
            Self::InvalidWindow(reason) => write!(f, "correct the window cut ({reason:?})"),
            Self::Store(why) => fmt::Display::fmt(why, f),
        }
    }
}

impl std::error::Error for OriginRefusal {}

/// The next action after a byte-store refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreWhy {
    CorrectKeySize,
    UseApplicationKey,
    ReduceBatch,
    OpenAsCurrentWriter,
    RetryWhenAvailable,
    FreeSpaceAndRetry,
    ReopenStore,
    UseByteStoreDirectory,
    UseCompatibleBuild,
    RestoreIntactStore,
}

impl fmt::Display for StoreWhy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CorrectKeySize => "correct the key size and submit again",
            Self::UseApplicationKey => "choose a key outside the store's reserved prefix",
            Self::ReduceBatch => "shorten the rows or submit fewer writes",
            Self::OpenAsCurrentWriter => "open as the current writer",
            Self::RetryWhenAvailable => "retry after the store is available",
            Self::FreeSpaceAndRetry => "free store space and submit again",
            Self::ReopenStore => "resolve the I/O failure and reopen the store",
            Self::UseByteStoreDirectory => "use a byte-store directory",
            Self::UseCompatibleBuild => "open with a compatible build",
            Self::RestoreIntactStore => "preserve the data and restore from an intact store",
        })
    }
}

/// Rows at the head used to read them, in ascending collection order (§5).
#[derive(Clone, Debug, PartialEq)]
pub struct OriginWindow {
    pub head: OriginHead,
    pub rows: Run,
}

/// The one writer and its window reader (§3–6).
pub trait OriginPort {
    /// Compare the full app and collection names and read the recovered head (§3, §6).
    fn open(&mut self, app_id: &str, name: &str) -> Result<OriginHead, OriginRefusal>;

    /// Read the full head on demand. A fenced handle must reopen (§3, §6).
    fn head(&self) -> Result<OriginHead, OriginRefusal>;

    /// Check the full expected head and install one to eight points and the next head together (§4).
    /// The head knows only the last operation, so §6 guarantees that points are never posted twice.
    /// The store decides whether the encoded batch fits, and the interim's row bound can differ near that limit.
    fn edit(&mut self, edit: Edit) -> EditDelivery;

    /// Read up to `limit` rows beyond the cut in the selected direction, at one head (§5).
    fn read(&self, from: &Cut, reverse: bool, limit: usize) -> Result<OriginWindow, OriginRefusal>;
}

/// Which complete state is left by an uncertain result in the interim (§6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uncertain {
    Applied,
    Unapplied,
}

/// Compute the collection ID from the length-prefixed UTF-8 names (§3).
pub fn collection_id(app_id: &str, name: &str) -> Result<CollectionId, Invalid> {
    let mut hash = Sha256::new();
    for part in [app_id, name] {
        let length = u32::try_from(part.len()).map_err(|_| Invalid::Length)?;
        hash.update(length.to_be_bytes());
        hash.update(part.as_bytes());
    }
    Ok(u32::from_be_bytes(hash.finalize()[..4].try_into().unwrap()))
}

/// Independent sorted-map implementation of the origin port (§9).
pub struct OriginInterim<'a> {
    names: (&'a str, &'a str),
    collection: &'a Collection<'a>,
    rows: BTreeMap<Vec<u8>, Presented>,
    stored: Option<OriginHead>,
    blocked: Option<OriginRefusal>,
    uncertain: Option<Uncertain>,
}

type AdvanceResult = Result<Option<OriginHead>, OriginRefusal>;

impl<'a> OriginInterim<'a> {
    /// Admit the origin from a catalog with one entry per declaration and no binding for this ID (§3).
    pub fn admit(
        catalog: &'a Descriptor<'a>,
        app_id: &'a str,
        name: &'a str,
    ) -> Result<Self, OriginRefusal> {
        use OriginRefusal::*;
        let id = collection_id(app_id, name).map_err(|_| Descriptor)?;
        let collection = catalog.collection(id).map_err(|_| Descriptor)?;
        if catalog.sources.iter().any(|s| s.collections.contains(&id)) {
            return Err(SourceAssigned);
        }
        // The catalog's declarations must be sound. An origin owns its own writes.
        match catalog.validate() {
            Ok(()) | Err(DescriptorError::MissingOwner(_)) => {}
            Err(DescriptorError::DuplicateCollection(_)) => return Err(IdCollision),
            Err(_) => return Err(Descriptor),
        }
        if !matches!(collection.order, [order] if !order.descending && collection.primary == [order.field])
            || collection.prefix_len != 0
            || collection.fields.iter().any(|field| field.apart.is_some())
        {
            return Err(Descriptor);
        }
        Ok(Self {
            names: (app_id, name),
            collection,
            rows: BTreeMap::new(),
            stored: Some(OriginHead::default()),
            blocked: Some(NotOpen),
            uncertain: None,
        })
    }

    /// Arrange an uncertain result for the next otherwise-committable edit (§6).
    pub fn uncertain_next(&mut self, outcome: Uncertain) {
        self.uncertain = Some(outcome);
    }

    fn recovered(&self) -> Result<OriginHead, OriginRefusal> {
        let valid = |head: &OriginHead| (head.seq == 0) == head.last_op.is_none();
        self.stored.filter(valid).ok_or(OriginRefusal::Damaged)
    }

    fn point(&self, write: Write) -> Result<(Vec<u8>, Option<Presented>), Invalid> {
        let row = match write {
            Write::Add(row) | Write::Put(row) => row,
            Write::Set { key, .. } | Write::Remove(key) => {
                let order = key.clone();
                let key = self.collection.position_key(&Position { order, key })?;
                return Ok((key, None));
            }
        };
        let position = self.collection.position(&row)?;
        let position_bytes = self.collection.position_key(&position)?;
        let mut bytes = Vec::new();
        row.write(&mut bytes)?;
        require(bytes.len() <= MAX_BATCH_BYTES, Invalid::Length)?;
        let collection = self.collection.id;
        let key = position.key.clone();
        let at = Located {
            identity: Identity { collection, key },
            position,
        };
        Ok((position_bytes, Some(Presented { at, row })))
    }

    // One head read and at most four units per point before committing. Commit
    // writes each distinct key and the successor head. Size and fence refusals
    // stop before the map is touched.
    fn advance(&mut self, edit: Edit, mut visit: impl FnMut(usize)) -> AdvanceResult {
        use OriginRefusal::*;
        visit(1); // current head
        let head = self.head()?;
        let addressed = edit.collection == self.collection.id;
        addressed.then_some(()).ok_or(NotOpen)?;
        let (Some(seq), true) = (
            head.seq.checked_add(1),
            head == edit.expected_head && head.last_op != Some(edit.op),
        ) else {
            self.blocked = Some(Damaged);
            return Err(Damaged);
        };
        let count = edit.writes.len();
        if !(1..=8).contains(&count) {
            return Err(EditSize(count));
        }

        let mut staged = BTreeMap::new();
        for (index, write) in edit.writes.into_iter().enumerate() {
            visit(4); // validation, staged and retained lookups, staging
            let invalid = |reason| InvalidWrite { index, reason };
            let add = matches!(&write, Write::Add(_));
            let (key, row) = match write {
                Write::Set { key, fields } => {
                    self.collection.check_set(&fields).map_err(invalid)?;
                    let (key, _) = self.point(Write::Remove(key)).map_err(invalid)?;
                    let prior = staged.get(&key);
                    let prior = prior.map_or_else(|| self.rows.get(&key), Option::as_ref);
                    let mut row = prior.ok_or(KeyMissing { index })?.row.clone();
                    self.collection.merge(&mut row, fields).map_err(invalid)?;
                    self.point(Write::Put(row)).map_err(invalid)?
                }
                write => self.point(write).map_err(invalid)?,
            };
            if add {
                let prior = staged.get(&key).map(Option::is_some);
                if prior.unwrap_or_else(|| self.rows.contains_key(&key)) {
                    return Err(KeyPresent { index });
                }
            }
            staged.insert(key, row);
        }

        let uncertain = self.uncertain.take();
        let last_op = Some(edit.op);
        let head = OriginHead { seq, last_op };
        if uncertain != Some(Uncertain::Unapplied) {
            visit(1 + staged.len()); // successor head and retained mutations
            for (key, row) in staged {
                if let Some(row) = row {
                    self.rows.insert(key, row);
                } else {
                    self.rows.remove(&key);
                }
            }
            self.stored = Some(head);
        }
        self.blocked = uncertain.map(|_| RecoveryRequired);
        Ok(uncertain.is_none().then_some(head))
    }

    // One head read, one range seek, and at most limit row materializations.
    fn read_with(
        &self,
        from: &Cut,
        reverse: bool,
        limit: usize,
        mut materialize: impl FnMut(&Presented) -> Presented,
    ) -> Result<OriginWindow, OriginRefusal> {
        let head = self.head()?;
        let collection = self.collection;
        let cut = collection
            .cut_key(&[], from)
            .map_err(OriginRefusal::InvalidWindow)?;
        let (mut range, next) = if reverse {
            (
                self.rows.range(..cut),
                DoubleEndedIterator::next_back as fn(&mut _) -> _,
            )
        } else {
            (self.rows.range(cut..), Iterator::next as fn(&mut _) -> _)
        };
        let scan = std::iter::from_fn(|| next(&mut range));
        let mut rows: Run = scan.take(limit).map(|(_, row)| materialize(row)).collect();
        if reverse {
            rows.reverse();
        }
        Ok(OriginWindow { head, rows })
    }
}

impl OriginPort for OriginInterim<'_> {
    fn open(&mut self, app_id: &str, name: &str) -> Result<OriginHead, OriginRefusal> {
        let names_match = self.names == (app_id, name);
        names_match.then_some(()).ok_or(OriginRefusal::Descriptor)?;
        let head = self.recovered()?;
        self.blocked = None;
        Ok(head)
    }

    fn head(&self) -> Result<OriginHead, OriginRefusal> {
        self.blocked.clone().map_or_else(|| self.recovered(), Err)
    }

    fn edit(&mut self, edit: Edit) -> EditDelivery {
        let op = edit.op;
        match self.advance(edit, |_| {}) {
            Ok(Some(head)) => EditDelivery::Answer(EditReply::Committed { op, head }),
            Ok(None) => EditDelivery::Reconcile { op },
            Err(why) => EditDelivery::Answer(EditReply::Refused { op, why }),
        }
    }

    fn read(&self, from: &Cut, reverse: bool, limit: usize) -> Result<OriginWindow, OriginRefusal> {
        self.read_with(from, reverse, limit, Presented::clone)
    }
}

mod tests;
