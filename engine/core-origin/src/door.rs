//! Host-edge origin collection door over `exact-collection-door` and `exact-engine-api`
//! (LLP 1210.003 D1, zero legacy engine/runner dependencies).

use crate::links::SelectedCollection;
use exact_collection_api::Cut;
use exact_collection_door::{
    CollectionKind, CollectionOp, CollectionReply, CollectionWork, Collections, OperationId,
    OriginHead,
};
use exact_engine_api::reply_authority::{ReplyEpoch, ReplyStamp};
use exact_engine_api::{
    Acknowledgement, Answered, CapabilityInfo, Engine, Event, Kind, Question, Refusal, Reply,
    Revision, Ticket, Turn, Verdict, Viewport, Work,
};
use std::collections::BTreeMap;

const FIRST_TICKET: Ticket = 1;
const DEFAULT_WINDOW_LIMIT: usize = 64;

/// Random 16-byte draw source for made collection keys.
pub enum Draws {
    /// Live random 16-byte draw callback.
    Live(Box<dyn FnMut() -> [u8; 16]>),
    /// Recorded draws replayed in order.
    Replay(Vec<[u8; 16]>),
}

impl Default for Draws {
    fn default() -> Self {
        let mut seq = 1u128;
        Self::Live(Box::new(move || {
            let bytes = seq.to_le_bytes();
            seq = seq.wrapping_add(1);
            bytes
        }))
    }
}

impl std::fmt::Debug for Draws {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Live(_) => f.write_str("Draws::Live(..)"),
            Self::Replay(v) => f.debug_tuple("Draws::Replay").field(&v.len()).finish(),
        }
    }
}

impl Draws {
    pub fn next(&mut self) -> Option<[u8; 16]> {
        match self {
            Self::Live(f) => Some(f()),
            Self::Replay(v) => (!v.is_empty()).then(|| v.remove(0)),
        }
    }
}

/// Origin startup identity supplied by the host partition writer.
#[derive(Debug)]
pub struct Origin {
    pub app_id: String,
    pub epoch: u64,
    pub draws: Draws,
}

impl Origin {
    pub fn new(app_id: impl Into<String>, epoch: u64, draws: Draws) -> Self {
        Self {
            app_id: app_id.into(),
            epoch,
            draws,
        }
    }
}

/// Capability minted by [`OriginDoor`] for one open, read, edit, or replace operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionCapability {
    ticket: Ticket,
    session: u64,
    generation: u64,
    owner: u64,
    kind: CollectionKind,
    op: Option<OperationId>,
    stamp: ReplyStamp,
}

impl CollectionCapability {
    pub(crate) fn from_parts(
        ticket: Ticket,
        session: u64,
        generation: u64,
        owner: u64,
        kind: CollectionKind,
        op: Option<OperationId>,
        stamp: ReplyStamp,
    ) -> Self {
        Self {
            ticket,
            session,
            generation,
            owner,
            kind,
            op,
            stamp,
        }
    }

    pub(crate) fn stamp(&self) -> ReplyStamp {
        self.stamp
    }

    pub fn ticket(&self) -> Ticket {
        self.ticket
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn kind(&self) -> CollectionKind {
        self.kind
    }

    pub fn info(&self) -> CapabilityInfo {
        CapabilityInfo {
            ticket: self.ticket,
            session: self.session,
            generation: self.generation,
            owner: self.owner,
            kind: Kind::OneShot,
        }
    }
}

/// Stateful host-edge origin collection door speaking [`Engine`] + [`Collections`] with
/// verified single-use [`CollectionCapability`] identity (LLP 1172.026.006 §9, LLP 1210.003 D1).
pub struct OriginDoor {
    session: u64,
    scene_generation: u32,
    app_id: String,
    collection_name: String,
    stamp: ReplyStamp,
    next_ticket: Ticket,
    issued: BTreeMap<Ticket, CollectionCapability>,
    released: Vec<CollectionWork<CollectionCapability>>,
    head: Option<OriginHead>,
    window_limit: usize,
    url: String,
    opened: bool,
    pending_revision: Option<Revision>,
    in_flight_revision: Option<u64>,
    revision_seq: u64,
}

impl OriginDoor {
    /// Construct a fresh door for an already-selected collection plan and writer epoch.
    pub fn new(
        selection: SelectedCollection,
        session: u64,
        origin: Origin,
    ) -> Result<Self, String> {
        Self::for_name(selection.plan().declaration().name.clone(), session, origin)
    }

    pub(crate) fn for_name(name: String, session: u64, origin: Origin) -> Result<Self, String> {
        let mut reply_epoch = ReplyEpoch::default();
        let construction = reply_epoch.construction(session);
        let scene_generation = construction.stamp.scene_generation()?;
        let stamp = construction.stamp;
        Ok(Self {
            session,
            scene_generation,
            app_id: origin.app_id,
            collection_name: name,
            stamp,
            next_ticket: FIRST_TICKET,
            issued: BTreeMap::new(),
            released: Vec::new(),
            head: None,
            window_limit: DEFAULT_WINDOW_LIMIT,
            url: String::new(),
            opened: false,
            pending_revision: None,
            in_flight_revision: None,
            revision_seq: 0,
        })
    }

    fn mint(&mut self, kind: CollectionKind, op: Option<OperationId>) -> CollectionCapability {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let cap = CollectionCapability {
            ticket,
            session: self.session,
            generation: u64::from(self.scene_generation),
            owner: 1,
            kind,
            op,
            stamp: self.stamp,
        };
        self.issued.insert(ticket, cap.clone());
        cap
    }

    /// Take the one-shot opening work for the partition writer, available before `open("/")`.
    pub fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        if self.opened {
            return None;
        }
        let capability = self.mint(CollectionKind::Open, None);
        Some(CollectionWork {
            capability,
            op: CollectionOp::Open {
                app_id: self.app_id.clone(),
                name: self.collection_name.clone(),
            },
        })
    }

    /// The last committed or opened origin head observed through this door.
    pub fn head(&self) -> Option<OriginHead> {
        self.head
    }

    pub fn close_served(&mut self) {}
    pub fn unsaved(&self) -> usize {
        0
    }
    pub fn unconfirmed(&self) -> usize {
        0
    }
    pub fn rollbacks_owed(&self) -> usize {
        0
    }
    pub fn unstored_replies(&self) -> usize {
        0
    }
    pub fn unshown_refusals(&self) -> usize {
        0
    }
}

impl Engine for OriginDoor {
    type Capability = CollectionCapability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        capability.info()
    }

    fn post(&mut self, _event: Event) -> Verdict {
        Verdict::Queued
    }

    fn run(&mut self) -> Verdict {
        Verdict::Idle
    }

    fn sync(&mut self, _question: Question) -> Result<Answered, Verdict> {
        Err(Verdict::AppRefused)
    }

    fn deliver(&mut self, _capability: &Self::Capability, _reply: Reply) -> Verdict {
        Verdict::UnknownCapability
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        Vec::new()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        Vec::new()
    }

    fn resize(&mut self, _viewport: Viewport) -> Verdict {
        Verdict::Accepted
    }

    fn acknowledge(&mut self, ack: Acknowledgement) -> Verdict {
        if ack.session != self.session {
            return Verdict::WrongSession;
        }
        if ack.generation != self.scene_generation {
            return Verdict::StaleGeneration;
        }
        if self.in_flight_revision == Some(ack.revision) {
            self.in_flight_revision = None;
            Verdict::Accepted
        } else {
            Verdict::OutOfOrder
        }
    }

    fn refuse(&mut self, ack: Acknowledgement) -> Verdict {
        if ack.session != self.session {
            return Verdict::WrongSession;
        }
        if ack.generation != self.scene_generation {
            return Verdict::StaleGeneration;
        }
        if self.in_flight_revision == Some(ack.revision) {
            self.in_flight_revision = None;
            Verdict::Accepted
        } else {
            Verdict::OutOfOrder
        }
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        if self.in_flight_revision.is_some() {
            return Ok(None);
        }
        let rev = self.pending_revision.take();
        if let Some(ref r) = rev {
            self.in_flight_revision = Some(r.header.revision);
        }
        Ok(rev)
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let canonical = if url.is_empty() { "/" } else { url };
        self.url = canonical.to_owned();
        if !self.opened {
            self.opened = true;
            let open_cap = self.mint(CollectionKind::Open, None);
            self.released.push(CollectionWork {
                capability: open_cap,
                op: CollectionOp::Open {
                    app_id: self.app_id.clone(),
                    name: self.collection_name.clone(),
                },
            });
            self.revision_seq += 1;
            let mut revision = Revision::default();
            revision.header.session = self.session;
            revision.header.revision = self.revision_seq;
            revision.header.generation = self.scene_generation;
            revision.header.whole = 1;
            self.pending_revision = Some(revision);
        }
        Ok(self.url.clone())
    }

    fn url(&self) -> String {
        self.url.clone()
    }

    fn turns(&self, _from: u64) -> Vec<Turn> {
        Vec::new()
    }
}

impl Collections for OriginDoor {
    type CollectionCapability = CollectionCapability;

    fn collection_info(capability: &Self::CollectionCapability) -> CapabilityInfo {
        capability.info()
    }

    fn take_collection_work(&mut self) -> Vec<CollectionWork<Self::CollectionCapability>> {
        std::mem::take(&mut self.released)
    }

    fn deliver_collection(
        &mut self,
        capability: &Self::CollectionCapability,
        reply: CollectionReply,
    ) -> Verdict {
        if capability.session != self.session {
            return Verdict::WrongSession;
        }
        if capability.stamp != self.stamp
            || capability.generation != u64::from(self.scene_generation)
        {
            return Verdict::StaleGeneration;
        }
        let Some(expected) = self.issued.get(&capability.ticket) else {
            return Verdict::Consumed;
        };
        if expected != capability {
            return Verdict::ReplyRefused;
        }
        if reply.kind() != capability.kind {
            return Verdict::ReplyRefused;
        }
        self.issued.remove(&capability.ticket);
        match reply {
            CollectionReply::Opened(Ok(head)) => {
                self.head = Some(head);
                if self.opened {
                    let read_cap = self.mint(CollectionKind::Read, None);
                    self.released.push(CollectionWork {
                        capability: read_cap,
                        op: CollectionOp::Read {
                            from: Cut::Low,
                            limit: self.window_limit,
                        },
                    });
                }
                Verdict::Accepted
            }
            CollectionReply::Read(Ok(window)) => {
                self.head = Some(window.head);
                Verdict::Accepted
            }
            CollectionReply::Opened(Err(_))
            | CollectionReply::Read(Err(_))
            | CollectionReply::Edited(_)
            | CollectionReply::Replaced(_) => Verdict::Accepted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_collection_door::OriginWindow;

    #[test]
    fn origin_door_opens_reads_and_refuses_seeded_replays() {
        let mut door = OriginDoor::for_name(
            "notes".into(),
            7,
            Origin {
                app_id: "dev.exact.notes".into(),
                epoch: 1,
                draws: Draws::default(),
            },
        )
        .unwrap();
        let pre = door
            .opening()
            .expect("pre-open work available before open()");
        assert!(matches!(pre.op, CollectionOp::Open { .. }));
        assert_eq!(door.open("/").unwrap(), "/");
        assert!(door.opening().is_none());
        let rev = door.take_revision().unwrap().expect("initial revision");
        let ack = Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        );
        assert_eq!(door.acknowledge(ack), Verdict::Accepted);
        let work = door.take_collection_work();
        assert_eq!(work.len(), 1);
        let cap = &work[0].capability;
        // Wrong reply kind refused before consuming the capability.
        assert_eq!(
            door.deliver_collection(
                cap,
                CollectionReply::Read(Ok(OriginWindow {
                    head: OriginHead::default(),
                    rows: vec![],
                }))
            ),
            Verdict::ReplyRefused
        );
        // Valid open schedules initial window read.
        let head = OriginHead {
            seq: 1,
            last_op: Some(OperationId {
                epoch: 1,
                counter: 1,
            }),
        };
        assert_eq!(
            door.deliver_collection(cap, CollectionReply::Opened(Ok(head))),
            Verdict::Accepted
        );
        // Replay of spent capability is refused.
        assert_eq!(
            door.deliver_collection(cap, CollectionReply::Opened(Ok(head))),
            Verdict::Consumed
        );
        let reads = door.take_collection_work();
        assert_eq!(reads.len(), 1);
        assert!(matches!(reads[0].op, CollectionOp::Read { .. }));
        assert_eq!(door.head(), Some(head));
    }

    #[test]
    fn seeded_wrong_session_and_stale_stamp_are_refused() {
        let mut door_a = OriginDoor::for_name(
            "notes".into(),
            7,
            Origin {
                app_id: "dev.exact.notes".into(),
                epoch: 1,
                draws: Draws::default(),
            },
        )
        .unwrap();
        let mut door_b = OriginDoor::for_name(
            "notes".into(),
            8,
            Origin {
                app_id: "dev.exact.notes".into(),
                epoch: 1,
                draws: Draws::default(),
            },
        )
        .unwrap();
        let cap_b = door_b.opening().unwrap().capability;
        assert_eq!(
            door_a.deliver_collection(&cap_b, CollectionReply::Opened(Ok(OriginHead::default()))),
            Verdict::WrongSession
        );
        let mut door_a2 = OriginDoor::for_name(
            "notes".into(),
            7,
            Origin {
                app_id: "dev.exact.notes".into(),
                epoch: 1,
                draws: Draws::default(),
            },
        )
        .unwrap();
        let cap_a2 = door_a2.opening().unwrap().capability;
        assert_eq!(
            door_a.deliver_collection(&cap_a2, CollectionReply::Opened(Ok(OriginHead::default()))),
            Verdict::StaleGeneration
        );
    }
}
