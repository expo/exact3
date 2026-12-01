use crate::{wire::*, Invalid};
use exact_store_api::Refusal as StoreRefusal;

/// IDs, vector lengths and run indices are u32. Sequences, grants, nonces and revisions are u64.
pub type SourceId = u32;
pub type CollectionId = u32;
pub type Key = Vec<Value>;
pub type Bytes = Vec<u8>;
pub type Run = Vec<Presented>;
pub type Edits = Vec<Edit>;

choice! {
    Value {
        0 Null, 1 Unsigned(u64), 2 Signed(i64), 3 Number(f64),
        4 Boolean(bool), 5 Text(String), 6 Bytes(Bytes),
    }
}
choice! { Durability { 0 Strict, 1 Relaxed } }
choice! { SourceState { 0 Keep, 1 Advance(Advance) } }
record! { Advance { expected: Vec<u8>, next: Vec<u8> } }
record! {
    /// A source checkpoint with the partition handle's current durability answer.
    Resume { head: u64, tokens: Vec<u8>, durable: bool }
}
record! {
    Batch { source: SourceId, seq: u64, state: SourceState, durability: Durability, deltas: Vec<Delta> }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Delta {
    pub collection: CollectionId,
    pub edit: DeltaEdit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeltaEdit {
    Put(Row),
    Remove(Key),
    Replace(Page),
    Mark(Mark),
}
record! { Page { ticket: Ticket, served_position: Option<Vec<u8>>, rows: Vec<Row> } }
record! { Mark { span: Span, coverage: Coverage } }
choice! { Coverage { 0 Hole, 1 Loaded } }
record! {
    Ticket { grant: u64, source: SourceId, collection: CollectionId, span: Span, captured_seq: u64, nonce: u64 }
}
record! { Span { prefix: Key, lo: Cut, hi: Cut } }
choice! { Cut { 0 Low, 1 Before(Position), 2 After(Position), 3 High } }

record! {
    /// The full logical order projection includes its prefix.
    Position { order: Key, key: Key }
}
record! { Identity { collection: CollectionId, key: Key } }
record! { Located { identity: Identity, position: Position } }

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub shape: u32,
    pub version: u32,
    pub fields: Vec<Value>,
}

choice! { Anchor { 0 Start, 1 End, 2 At(Located) } }
record! {
    /// Before and after exclude the anchor. Velocity is finite binary64 in rows per second.
    Demand {
        collection: CollectionId, prefix: Key, anchor: Anchor,
        before: u32, after: u32, velocity_rows_per_second: f64,
    }
}
record! {
    /// Counts of the source batch's rows.
    #[derive(Default)]
    Counts {
        inserted: u32,
        edited: u32,
        moved: u32,
        identical: u32,
        absent: u32,
        removed: u32,
    }
}
record! { Ack { seq: u64, durability: Durability, counts: Counts } }

/// An edit of an opaque source record by its name within the grant's source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordEdit<'a> {
    Put { name: &'a [u8], value: &'a [u8] },
    Delete { name: &'a [u8] },
}
choice! { ApplyReply { 0 Accepted(Ack), 1 Repeated(u64), 2 Refused(Refusal) } }
record! {
    /// An oversize refusal reports bytes or rows in the unit of the named limit.
    #[derive(Copy, Eq)]
    Size { actual: u64, limit: u64 }
}

record! {
    /// Largest visible request within the row and byte caps, with its limiting size.
    #[derive(Copy, Eq)]
    DemandSize { size: Size, before: u32, after: u32 }
}

choice! {
    #[derive(Copy, Eq)]
    Refusal {
        0 Gap(u64), 1 WrongSource, 2 WrongCollection, 3 WrongShape, 4 WrongKey, 5 WrongNumber,
        6 WrongSpan, 7 WrongPage, 8 StaleTicket, 9 StatePrecondition, 10 OversizeBatch(Size),
        11 Aborted, 12 Unposted, 13 LostAuthority, 14 Full, 15 Busy, 16 IncompatibleStore,
        17 DamagedStore, 18 Exhausted, 19 LostReply, 20 HostFailure, 21 SchemaChanged,
        22 OversizeDemand(DemandSize), 23 LeaseExists,
        26 GenerationExhausted, 27 TooManyTickets, 28 StrictRequired,
    }
}

impl Refusal {
    pub fn remedy(&self) -> &'static str {
        match self {
            Self::Gap(_) => "send the missing successor",
            Self::WrongSource | Self::WrongCollection => {
                "correct the binding and reuse the successor"
            }
            Self::WrongShape
            | Self::WrongKey
            | Self::WrongNumber
            | Self::WrongSpan
            | Self::WrongPage => "correct the input and reuse the successor",
            Self::StaleTicket => "recapture the page and reuse the successor",
            Self::StatePrecondition => "resume the tokens and reuse the successor",
            Self::OversizeBatch(_) => "send complete smaller spans or shorten keys",
            Self::Aborted | Self::Unposted => "retry or correct the successor",
            Self::LostAuthority => "regain the grant or epoch",
            Self::Full => "make room before retrying",
            Self::Busy => "retry after the store is available",
            Self::IncompatibleStore => "reopen with a compatible store format",
            Self::DamagedStore => "repair and reopen the store",
            Self::Exhausted => "reopen the partition with a fresh grant",
            Self::LostReply | Self::HostFailure => {
                "fence the old writer and recover the head and tokens before reusing a number"
            }
            Self::SchemaChanged => "refill the replica using the current shape",
            Self::OversizeDemand(_) => "ask for a smaller visible window",
            Self::LeaseExists => "close the current lease before opening another",
            Self::GenerationExhausted => "refill the replica into a new collection id",
            Self::TooManyTickets => "cancel or finish a page first",
            Self::StrictRequired => "submit local edits in a strict batch",
        }
    }
}

choice! { EdgeState { 0 Loaded, 1 Filling, 2 Loading, 3 Hole, 4 End } }
record! { Edge { state: EdgeState, cut: Cut } }
record! { Presented { at: Located, row: Row } }
record! { Insert { index: u32, row: Presented } }
record! { Delete { index: u32, identity: Identity } }
record! { Move { from: u32, to: u32, at: Located } }
record! { Update { index: u32, row: Presented } }
choice! { Edit { 0 Insert(Insert), 1 Delete(Delete), 2 Move(Move), 3 Update(Update) } }
choice! { Changes { 0 Reset(Run), 1 Edit(Edits) } }
record! {
    Receipt {
        grant: u64, lease: u64, generation: u64, base: u64, next: u64, head: u64,
        collection: CollectionId, prefix: Key, anchor: Option<Located>, low: Edge, high: Edge, changes: Changes,
    }
}

impl Wire for Row {
    fn write(&self, out: &mut Vec<u8>) -> Result<(), Invalid> {
        self.shape.write(out)?;
        self.version.write(out)?;
        frame(out, |out| self.fields.write(out))
    }
    fn read(input: &mut &[u8]) -> Result<Self, Invalid> {
        let shape = u32::read(input)?;
        let version = u32::read(input)?;
        let mut body = framed(input)?;
        let fields = Vec::read(&mut body)?;
        finish(body)?;
        Ok(Self {
            shape,
            version,
            fields,
        })
    }
}

const PUT: u8 = 0;
const REMOVE: u8 = 1;
const REPLACE: u8 = 2;
const MARK: u8 = 3;

impl DeltaEdit {
    fn read_payload(opcode: u8, input: &mut &[u8]) -> Result<Self, Invalid> {
        match opcode {
            PUT => Ok(Self::Put(Row::read(input)?)),
            REMOVE => Ok(Self::Remove(Key::read(input)?)),
            REPLACE => Ok(Self::Replace(Page::read(input)?)),
            MARK => Ok(Self::Mark(Mark::read(input)?)),
            _ => Err(Invalid::Tag),
        }
    }

    fn write_payload(
        &self,
        out: &mut Vec<u8>,
        collection: Option<CollectionId>,
    ) -> Result<(), Invalid> {
        fn write(
            out: &mut Vec<u8>,
            opcode: u8,
            collection: Option<CollectionId>,
            payload: &impl Wire,
        ) -> Result<(), Invalid> {
            opcode.write(out)?;
            if let Some(collection) = collection {
                collection.write(out)?;
                frame(out, |out| payload.write(out))
            } else {
                payload.write(out)
            }
        }

        match self {
            Self::Put(row) => write(out, PUT, collection, row),
            Self::Remove(key) => write(out, REMOVE, collection, key),
            Self::Replace(page) => write(out, REPLACE, collection, page),
            Self::Mark(mark) => write(out, MARK, collection, mark),
        }
    }
}

impl Wire for DeltaEdit {
    fn write(&self, out: &mut Vec<u8>) -> Result<(), Invalid> {
        self.write_payload(out, None)
    }

    fn read(input: &mut &[u8]) -> Result<Self, Invalid> {
        let opcode = u8::read(input)?;
        Self::read_payload(opcode, input)
    }
}

impl Wire for Delta {
    fn write(&self, out: &mut Vec<u8>) -> Result<(), Invalid> {
        self.edit.write_payload(out, Some(self.collection))
    }

    fn read(input: &mut &[u8]) -> Result<Self, Invalid> {
        let opcode = u8::read(input)?;
        let collection = u32::read(input)?;
        let mut payload = framed(input)?;
        let edit = DeltaEdit::read_payload(opcode, &mut payload)?;
        finish(payload)?;
        Ok(Self { collection, edit })
    }
}

/// What a store refusal means to a collection caller.
pub fn store_refusal(error: StoreRefusal) -> Refusal {
    match error {
        StoreRefusal::KeyOutOfBounds { .. } | StoreRefusal::ReservedKey => Refusal::WrongKey,
        StoreRefusal::Superseded { .. } => Refusal::LostAuthority,
        StoreRefusal::Busy => Refusal::Busy,
        StoreRefusal::Full => Refusal::Full,
        StoreRefusal::NotAByteStore | StoreRefusal::UnsupportedFormat { .. } => {
            Refusal::IncompatibleStore
        }
        #[cfg(not(target_arch = "wasm32"))]
        StoreRefusal::DifferentStoreKind { .. } => Refusal::IncompatibleStore,
        StoreRefusal::HostFailure(_) => Refusal::HostFailure,
        StoreRefusal::BatchOutOfBounds | StoreRefusal::CannotRecover(_) => {
            Refusal::IncompatibleStore
        }
    }
}
