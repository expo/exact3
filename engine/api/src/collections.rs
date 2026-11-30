//! The origin collection's receiver (LLP 1172.026.006 §4), compiled as its own crate.
//!
//! A host whose plan has an origin collection names [`Collections`]; one whose plan has
//! none names nothing here and links none of it. Each item of work carries a capability
//! the runner minted for that one open, edit or read. The carrier performs it against the
//! origin port and answers once through [`Collections::deliver_collection`], which checks
//! the capability's session, construction, ticket, kind and consumption before it reads
//! the answer, as [`exact_engine_api::Engine::deliver`] does for one-shot work.
#![forbid(unsafe_code)]

pub use exact_collection_api::origin::{
    collection_id, Edit, EditDelivery, EditReply, OperationId, OriginHead, OriginPort,
    OriginRefusal, OriginWindow, Write,
};
use exact_engine_api::{CapabilityInfo, Engine, Verdict};

/// The operation a collection capability was minted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionKind {
    Open,
    Edit,
    Read,
}

/// One operation on the origin port.
#[derive(Clone, Debug, PartialEq)]
pub enum CollectionOp {
    /// Compare the full names and read the recovered head.
    Open { app_id: String, name: String },
    /// Install one turn's points at the settled head.
    Edit(Edit),
    /// Read up to `limit` rows forward from `from`.
    Read {
        from: exact_collection_api::Cut,
        limit: usize,
    },
}

impl CollectionOp {
    /// The kind of answer this operation takes.
    pub fn kind(&self) -> CollectionKind {
        match self {
            Self::Open { .. } => CollectionKind::Open,
            Self::Edit(_) => CollectionKind::Edit,
            Self::Read { .. } => CollectionKind::Read,
        }
    }
}

/// The answer to one [`CollectionWork`] item, by the operation it answers.
#[derive(Clone, Debug, PartialEq)]
pub enum CollectionReply {
    Opened(Result<OriginHead, OriginRefusal>),
    Edited(EditDelivery),
    Read(Result<OriginWindow, OriginRefusal>),
}

impl CollectionReply {
    /// The kind of capability this answer settles.
    pub fn kind(&self) -> CollectionKind {
        match self {
            Self::Opened(_) => CollectionKind::Open,
            Self::Edited(_) => CollectionKind::Edit,
            Self::Read(_) => CollectionKind::Read,
        }
    }
}

/// Collection work released by an accepted turn, in issue order.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionWork<C> {
    pub capability: C,
    pub op: CollectionOp,
}

/// An engine whose plan has an origin collection.
pub trait Collections: Engine {
    /// A capability for one collection operation; it names its kind.
    type CollectionCapability: Clone + std::fmt::Debug;
    /// The capability's session, construction, owner and ticket.
    fn collection_info(capability: &Self::CollectionCapability) -> CapabilityInfo;
    /// Drain released collection work, in issue order.
    fn take_collection_work(&mut self) -> Vec<CollectionWork<Self::CollectionCapability>>;
    /// The collection's door. `Accepted` commits the answer's turn; `WrongSession`,
    /// `StaleGeneration`, `UnknownCapability`, `Consumed` and `ReplyRefused` (an answer of
    /// another kind, a malformed one, or one that does not fit the outstanding work)
    /// commit nothing and leave the capability as it was. `Cancelled` answers a read a
    /// newer demand superseded: it commits and fails nothing, and retires the capability.
    fn deliver_collection(
        &mut self,
        capability: &Self::CollectionCapability,
        reply: CollectionReply,
    ) -> Verdict;
}
