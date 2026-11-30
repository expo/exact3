//! The application, store, network and server in LLP 1203.000 §3.7.

pub(crate) use crate::judge::ledger::Ledger;
use crate::judge::{self, require, Facts, Fields, Judged, Refusal, Stand};
use crate::print::Shared;
use crate::store::{Attempt, Contents, Driver, ModelPort, StoreFailure};
use crate::wire::{self, Reply, Request, Rows};
use exact_sync_api::{CallError, Core, Handle, Owner, OwnerIdentity, Start, ViewRow};
use exact_sync_reference::Server;

mod alter;
mod core_calls;
mod menu;
pub(crate) mod transition;
pub use crate::store::Fate;
pub use menu::{Menu, LIMITS};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// The app opens the store; `durable` is the store's word at load.
    Open {
        durable: bool,
    },
    /// `open` of this store under another incarnation: *wrong peer*, and nothing changes.
    OpenOther,
    Certify(Fate),
    /// One of `Menu::intents`, each with its edits.
    Act {
        intent: u8,
        fate: Fate,
    },
    Dismiss {
        number: u64,
        edit: bool,
        fate: Fate,
    },
    /// `dismiss` of another installation's handle (number 1), which no store keeps.
    DismissForeign,
    DismissOversized(u64),
    /// The host takes `request()` onto the network.
    Take,
    /// The network delivers a held request to the server (a request may be delivered twice).
    Deliver(u8),
    DropRequest(u8),
    /// The host calls `install` with a held reply (a reply may be delivered twice).
    Install {
        reply: u8,
        fate: Fate,
    },
    DropReply(u8),
    /// A process stop: the owner is gone, the store kept.
    Stop,
    /// A power cut keeping this many of the batches committed after the last strict commit
    /// that returned.
    PowerCut(u8),
    /// The store persists its currently held relaxed batches.
    Flush,
    /// One of `Menu::others`, at the server's other door.
    Other(u8),
    Restart,
    Register,
    /// A reply no server sent: alteration `how` of held reply `reply` (`ALTERATIONS`).
    Alter {
        reply: u8,
        how: u8,
    },
    /// `certify()` on a certified owner: it commits nothing and returns *L* (§3.3).
    Recertify,
    /// `open` of a new store (no image) under another incarnation, its `certify()`, `open` of
    /// what it committed under this world's incarnation, and its request to this server: made
    /// on copies, so the world is unchanged.
    OpenNewOther,
    /// One public call on an uncertified or fenced owner.
    Probe(Call),
    /// Device-only edits in a strict batch.
    Edit(Fate),
    EditEmpty,
    EditOversized,
    CopyMake,
    CopyOpen,
    CopyAct,
    CopyRequest,
    CopyDeliver,
    CopyInstall,
}

/// The alterations: each a small change to a response the server sent.
pub const ALTERATIONS: &[&str] = &[
    "frontier + 1",
    "position + 1",
    "acknowledged + 1",
    "changes and whole swapped",
    "the last outcome dropped",
    "an image of a key the server never had",
    "a gap that carries the images",
    "another installation's",
    "another incarnation's",
    "the last byte cut off",
    "a refusal packet: wrong peer",
    "the chain changed",
    "the first outcome's verdict turned",
    "a mismatch",
    "frontier - 1",
    // Unreadable under LLP 1203.000 §5.2.
    "images out of order",
    "a key repeated",
    "outcomes out of order",
    "a number repeated",
    "a verdict 3",
    "a verdict 0",
    "a response kind 5",
    "a presence 2",
    // A gap as a server would send it (no image, no outcome).
    "a gap",
    "a refusal packet: invalid request",
    "another installation and another incarnation",
    "another incarnation and a mismatch",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    FirstView,
    Certify,
    Act,
    Dismiss,
    Install,
    Poll,
    Writes,
    Window,
    Request,
    Edit,
    EditEmpty,
}

const CALLS: [Call; 10] = [
    Call::FirstView,
    Call::Certify,
    Call::Act,
    Call::Dismiss,
    Call::Install,
    Call::Poll,
    Call::Writes,
    Call::Window,
    Call::Request,
    Call::Edit,
];

use core_calls::CountCalls;

pub(crate) type ClientOwner<C> = Owner<C, ModelPort, CountCalls>;

enum Partition<C> {
    Closed(ModelPort),
    Live {
        owner: ClientOwner<C>,
        driver: Driver,
        calls: CountCalls,
        stage: Stage,
        durable: bool,
    },
}

impl<C: Core> Clone for Partition<C> {
    fn clone(&self) -> Self {
        match self {
            Self::Closed(port) => Self::Closed(exact_sync_api::Fork::fork(port)),
            Self::Live {
                owner,
                driver,
                calls,
                stage,
                durable,
            } => {
                let (owner, driver) = driver.fork_owner(|| owner.fork());
                Self::Live {
                    owner,
                    driver,
                    calls: calls.clone(),
                    stage: *stage,
                    durable: *durable,
                }
            }
        }
    }
}

impl<C: Core> Partition<C> {
    fn port(&self) -> ModelPort {
        match self {
            Self::Closed(port) => port.clone(),
            Self::Live { owner, .. } => owner.fork().into_port(),
        }
    }

    fn owner_identity(&self) -> Option<(OwnerIdentity, Stage, bool)> {
        match self {
            Self::Closed(_) => None,
            Self::Live {
                owner,
                stage,
                durable,
                ..
            } => Some((owner.identity(), *stage, *durable)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Stage {
    Closed,
    Uncertified,
    Certified,
    Fenced,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Packets {
    requests: Vec<(Vec<u8>, u8)>,
    replies: Vec<HeldReply>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HeldReply {
    bytes: Vec<u8>,
    deliveries: u8,
    /// The server's bytes, kept while this packet differs from them.
    altered_from: Option<Shared<Vec<u8>>>,
}

impl HeldReply {
    fn original(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            deliveries: 0,
            altered_from: None,
        }
    }

    fn change(&self, bytes: Vec<u8>) -> Self {
        let mut reply = Self::original(bytes);
        let origin = self.altered_from.as_deref().unwrap_or(&self.bytes);
        if reply.bytes != *origin {
            reply.altered_from = Some(
                self.altered_from
                    .clone()
                    .unwrap_or_else(|| Shared::new(self.bytes.clone())),
            );
        }
        reply
    }
}

pub struct World<C> {
    partition: Partition<C>,
    pub(crate) server: Shared<Server>,
    pub(crate) registered: bool,
    pub(crate) packets: Shared<Packets>,
    pub(crate) facts: Facts,
    pub(crate) ledger: Shared<Ledger>,
    pub(crate) twin: Option<Shared<Server>>,
    pub(crate) copy: Option<transition::CopiedStore<C>>,
}

impl<C: Core> Clone for World<C> {
    fn clone(&self) -> Self {
        Self {
            partition: self.partition.clone(),
            server: self.server.clone(),
            registered: self.registered,
            packets: self.packets.clone(),
            facts: self.facts.clone(),
            ledger: self.ledger.clone(),
            twin: self.twin.clone(),
            copy: self.copy.clone(),
        }
    }
}

impl<C: Core> World<C> {
    pub fn new(menu: &Menu) -> Self {
        let mut server = Server::start(menu.setup.incarnation, menu.server_limits(), 0);
        if let Some((operation, reason)) = &menu.refused_operation {
            server = server.with_refused_operation(operation.clone(), *reason);
        }
        server.register(menu.setup.observer);
        if !menu.register_event {
            server.register(menu.setup.installation);
        }
        let twin = menu.twin.then(|| {
            let mut limits = menu.server_limits();
            limits.gone = u16::MAX;
            let mut other = Server::start(menu.setup.incarnation, limits, 0);
            other.register(menu.setup.observer);
            if !menu.register_event {
                other.register(menu.setup.installation);
            }
            Shared::new(other)
        });
        let mut facts = Facts::default();
        facts.history.insert(
            0,
            Stand {
                rows: Rows::new(),
                frontier: 0,
            },
        );
        Self {
            partition: Partition::Closed(ModelPort::new(menu.setup.limits, menu.device_edit_bytes)),
            server: Shared::new(server),
            registered: !menu.register_event,
            packets: Shared::new(Packets::default()),
            facts,
            ledger: Shared::new(Ledger::default()),
            twin,
            copy: None,
        }
    }

    pub fn import_pending(&mut self, menu: &Menu, operation: Vec<u8>) {
        use exact_sync_api::{Batch, Commit, Head, Port};
        assert_eq!(self.stage(), Stage::Closed);
        assert!(self.port().contents().stored.head.is_none());
        let setup = &menu.setup;
        let batch = Batch {
            strict: true,
            head: Some(Head {
                incarnation: setup.incarnation,
                installation: setup.installation,
                last_saved: 1,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: wire::chain0(&setup.installation, setup.incarnation),
            }),
            pending: [(1, Some(operation.clone()))].into(),
            ..Batch::default()
        };
        let Partition::Closed(port) = &mut self.partition else {
            unreachable!("an imported image has yet to open");
        };
        assert_eq!(port.commit(&batch), Commit::Applied);
        use crate::judge::ledger::{AppliedBatch, Effect};
        self.ledger.edit().applied(AppliedBatch::new(
            Effect::ImportPending,
            &[],
            Fate::Returned,
        ));
        self.facts.edit().assigned.insert(1, operation);
    }

    pub(crate) fn port(&self) -> ModelPort {
        self.partition.port()
    }

    pub(crate) fn owner(&self) -> Option<&ClientOwner<C>> {
        match &self.partition {
            Partition::Closed(_) => None,
            Partition::Live { owner, .. } => Some(owner),
        }
    }

    pub(crate) fn owner_identity(&self) -> Option<(OwnerIdentity, Stage, bool)> {
        self.partition.owner_identity()
    }

    pub(crate) fn stage(&self) -> Stage {
        match &self.partition {
            Partition::Closed(_) => Stage::Closed,
            Partition::Live { stage, .. } => *stage,
        }
    }

    pub fn events(&self, menu: &Menu) -> Vec<Event> {
        let mut events = Vec::new();
        let port = self.port();
        let stage = self.stage();
        if matches!(stage, Stage::Closed | Stage::Fenced) {
            events.push(Event::Open {
                durable: port.durable(),
            });
            if port.contents().stored.head.is_some() {
                events.push(Event::OpenOther);
            } else if menu.new_other {
                events.push(Event::OpenNewOther);
            }
        }
        if stage != Stage::Closed {
            events.push(Event::EditEmpty);
        }
        match stage {
            Stage::Closed => {}
            Stage::Uncertified | Stage::Fenced => {
                events.extend(
                    CALLS
                        .into_iter()
                        .filter(|&call| stage == Stage::Fenced || call != Call::Certify)
                        .map(Event::Probe),
                );
                if stage == Stage::Uncertified {
                    events.extend(menu.commit_fates().map(Event::Certify));
                }
                events.push(Event::Stop);
            }
            Stage::Certified => {
                for intent in 0..menu.intents.len() as u8 {
                    events.extend(menu.commit_fates().map(|fate| Event::Act { intent, fate }));
                }
                let last = port.contents().stored.last_saved();
                for number in 1..=last {
                    for edit in [false, true] {
                        events.extend(menu.commit_fates().map(|fate| Event::Dismiss {
                            number,
                            edit,
                            fate,
                        }));
                    }
                    if menu.oversized_edit.is_some()
                        && port.contents().stored.kept.contains_key(&number)
                    {
                        events.push(Event::DismissOversized(number));
                    }
                }
                events.push(Event::DismissForeign);
                events.extend(last.checked_add(1).into_iter().chain([u64::MAX - 1]).map(
                    |number| Event::Dismiss {
                        number,
                        edit: false,
                        fate: Fate::Returned,
                    },
                ));
                if self.packets.requests.len() < menu.held {
                    events.push(Event::Take);
                }
                for reply in 0..self.packets.replies.len() as u8 {
                    events.extend(
                        menu.commit_fates()
                            .map(|fate| Event::Install { reply, fate }),
                    );
                }
                events.extend(menu.commit_fates().map(Event::Edit));
                if menu.oversized_edit.is_some() {
                    events.push(Event::EditOversized);
                }
                events.push(Event::Recertify);
                events.push(Event::Stop);
            }
        }
        if self.packets.replies.len() < menu.held {
            events.extend((0..self.packets.requests.len()).map(|i| Event::Deliver(i as u8)));
        }
        events.extend((0..self.packets.requests.len()).map(|i| Event::DropRequest(i as u8)));
        events.extend((0..self.packets.replies.len()).map(|i| Event::DropReply(i as u8)));
        events.extend((0..self.ledger.cut_points()).map(|keep| Event::PowerCut(keep as u8)));
        if stage == Stage::Closed && self.ledger.cut_points() > 1 {
            events.push(Event::Flush);
        }
        events.extend((0..menu.others.len()).map(|writer| Event::Other(writer as u8)));
        events.push(Event::Restart);
        if !self.registered && menu.register_event {
            events.push(Event::Register);
        }
        if menu.alter && self.packets.replies.len() < menu.held {
            for reply in 0..self.packets.replies.len() as u8 {
                events.extend((0..ALTERATIONS.len()).map(|how| Event::Alter {
                    reply,
                    how: how as u8,
                }));
            }
        }
        if menu.copy {
            self.copy_events(&mut events);
        }
        events
    }

    fn latest_frontier(&self) -> u64 {
        self.facts.history.frontier()
    }

    /// The server reached a position at the end of an exchange or a change: note its rows
    /// and the installation's frontier there.
    fn record(&mut self, menu: &Menu) {
        let (position, rows) = observe(menu, &self.server);
        let frontier = frontier_at_server(menu, &self.server, self.registered);
        let stand = Stand { rows, frontier };
        match self.facts.history.get(&position) {
            Some(s) => assert_eq!(
                *s, stand,
                "the server's rows at position {position} changed"
            ),
            None => {
                self.facts.history.insert(position, stand);
            }
        }
    }

    /// Record the server’s verdicts and history when the network delivers a request.
    /// Check that the server does not refuse the run as too many (LLP 1203.000 §5.7).
    fn deliver(&mut self, menu: &Menu, bytes: &[u8]) -> Result<Vec<u8>, Refusal> {
        let s = &menu.setup;
        let previous = self.latest_frontier();
        let reply = self.server.edit().request(bytes);
        let decoded = wire::decode_reply(&reply, s.limits.rows, s.limits.kept);
        if !self.registered {
            // LLP 1203.000 §5.6: "until then its requests are refused as wrong peer" (the server's).
            assert_eq!(
                decoded,
                Reply::Refusal(2),
                "the server answered an unregistered installation's request"
            );
        }
        // row 8 judged by the server's reply at every delivery.
        require!(
            decoded != Reply::Refusal(4),
            judge::ROW8,
            "the server refused the request {} as too many",
            show_request(menu, bytes)
        );
        if let Some(t) = &mut self.twin {
            let twin = wire::decode_reply(&t.edit().request(bytes), s.limits.rows, u16::MAX);
            if let (Reply::Response(a), Reply::Response(b)) = (&decoded, &twin) {
                if a.kind == wire::WHOLE && b.kind == wire::CHANGES && !self.facts.whole_below_floor
                {
                    self.facts.edit().whole_below_floor = true;
                }
            }
        }
        if let Reply::Response(r) = decoded {
            let new: Vec<_> = r
                .outcomes
                .iter()
                .copied()
                .filter(|(n, v)| match self.facts.verdicts.get(n) {
                    Some(old) => {
                        assert_eq!(old, v, "the server gave {n} two verdicts");
                        false
                    }
                    None => true,
                })
                .collect();
            if !new.is_empty() {
                self.facts.edit().verdicts.extend(new);
            }
            if menu.copy && previous < r.frontier {
                let request = wire::decode_request(bytes, s.limits.run)
                    .expect("readable request advanced the server");
                self.facts.edit().decided.extend(
                    (request.first..=r.frontier)
                        .zip(request.ops)
                        .filter(|(number, _)| *number > previous),
                );
            }
        }
        self.record(menu);
        Ok(reply)
    }

    pub fn reply(&self, index: usize) -> Option<&[u8]> {
        self.packets
            .replies
            .get(index)
            .map(|reply| reply.bytes.as_slice())
    }

    pub fn step(
        &self,
        menu: &Menu,
        event: Event,
        log: &mut Option<String>,
    ) -> Option<Result<Self, Refusal>> {
        self.transition(menu, event, log)
            .map(|result| result.and_then(|world| world.judge_state(menu).map(|()| world)))
    }

    fn certified(&mut self, told: u64, contents: &Contents) -> Judged {
        let summary = self.ledger.current();
        judge::judge_certified(&self.facts, &Fields::of(contents), summary, told)?;
        let unknown = self.facts.unknown_act;
        if unknown.is_some()
            || summary
                .kept
                .iter()
                .any(|(n, reason)| self.facts.covered.get(n) != Some(reason))
        {
            let mut facts = self.facts.edit();
            facts.unknown_act = None;
            if let Some(n) = unknown {
                if n <= summary.last {
                    facts.saved.insert(n);
                }
            }
            facts
                .covered
                .extend(summary.kept.iter().map(|(&n, &r)| (n, r)));
        }
        Ok(())
    }

    pub fn judge_state(&self, menu: &Menu) -> Judged {
        self.judge_state_with(menu, true, || true)
    }

    pub(crate) fn judge_state_with(
        &self,
        menu: &Menu,
        new_observation: bool,
        new_progress_case: impl FnOnce() -> bool,
    ) -> Judged {
        let stage = self.stage();
        let check_progress = stage == Stage::Certified
            && menu.progress
            && !self.facts.outside(self.ledger.current())
            && new_progress_case();
        if !new_observation && !check_progress {
            return Ok(());
        }
        let port = self.port();
        let contents = port.contents();
        let image = Fields::of(contents);
        if new_observation {
            judge::judge_image(&self.facts, self.ledger.current(), &image)?;
            match stage {
                Stage::Uncertified => {
                    let owner = self.owner().unwrap();
                    let shown = owner.first_view().unwrap();
                    judge::judge_first_view(&menu.setup, &self.facts, &image, &shown)?;
                    Self::judge_reads(owner, &shown)?;
                }
                Stage::Certified => {
                    let owner = self.owner().unwrap();
                    let writes = owner.writes();
                    require!(
                        writes.is_ok(),
                        judge::CERTIFY_CALL,
                        "a certified owner answered {:?} to writes()",
                        writes.unwrap_err()
                    );
                    let shown = owner.window().unwrap();
                    judge::judge_certified_owner(
                        &menu.setup,
                        &self.facts,
                        &image,
                        self.ledger.current(),
                        &writes.unwrap(),
                        &mut |h| owner.poll(h).unwrap(),
                        &shown,
                        &owner.first_view().unwrap(),
                    )?;
                    Self::judge_reads(owner, &shown)?;
                }
                _ => {}
            }
        }
        if check_progress {
            self.judge_progress(menu, self.owner().unwrap(), &image)?;
        }
        Ok(())
    }

    fn judge_reads(owner: &ClientOwner<C>, shown: &[ViewRow]) -> Judged {
        let check = |start, limit, expected: &[ViewRow]| {
            let actual = owner.read(start, limit);
            require!(
                actual.as_deref().ok() == Some(expected),
                judge::P6,
                "read({start:?}, {limit}) gave {actual:?}; expected {expected:?}"
            );
            Ok(())
        };
        check(Start::Low, 1, &shown[..shown.len().min(1)])?;
        if let Some(first) = shown.first() {
            check(Start::After(&first.key), 2, &shown[1..shown.len().min(3)])?;
        }
        if let Some(at) = shown.iter().position(|row| row.pending) {
            check(Start::At(&shown[at].key), usize::MAX, &shown[at..])?;
        }
        Ok(())
    }

    fn judge_progress(&self, menu: &Menu, owner: &ClientOwner<C>, image: &Fields) -> Judged {
        let setup = &menu.setup;
        let mut server = (*self.server).clone();
        server.register(setup.installation);
        let mut owner = owner.fork();
        let mut position = image.position;
        let mut frontier = image.frontier;
        let pending = image.last - frontier;
        let mut summary = self.ledger.current().clone();
        for exchange in 1..=pending.max(1) {
            let bytes = owner.request().unwrap();
            let port = owner.fork().into_port();
            let req = judge::judge_request(
                &port.contents().stored,
                summary.acknowledged,
                setup.limits,
                &bytes,
            )?;
            // An owner already settled at the server's position has no progress to make.
            // Delivery of a same-position reply is judged as an install event under P11.
            if pending == 0 && position == self.facts.history.position() {
                break;
            }
            let before = owner.fork();
            let reply = server.request(&bytes);
            let answer = owner.install(&reply);
            if matches!(
                answer,
                Err(CallError::InvalidBatch(_) | CallError::Store(StoreFailure::InvalidBatch(_)))
            ) {
                transition::judge_admission(&port, &owner.fork().into_port(), &answer, judge::P9)?;
            }
            if matches!(answer, Err(CallError::TooLarge)) {
                transition::judge_fate(&port, &owner.fork().into_port(), Fate::Returned, &answer)?;
                // A refused write falls outside the successful-store premise of P9.
                return transition::judge_refused_owner(&before, &owner);
            }
            if answer.is_ok() {
                use judge::ledger::{AppliedBatch, Effect};
                if let Reply::Response(reply) =
                    wire::decode_reply(&reply, setup.limits.rows, setup.limits.kept)
                {
                    AppliedBatch::new(
                        Effect::Install {
                            reply,
                            altered: false,
                        },
                        &[],
                        Fate::Returned,
                    )
                    .apply(&mut summary);
                }
                let after = owner.fork().into_port();
                let stored = &after.contents().stored;
                position = stored.position;
                frontier = stored.frontier();
            }
            if !req.ops.is_empty() {
                let end = req.first + req.ops.len() as u64 - 1;
                require!(
                    frontier >= end,
                    judge::P9,
                    "exchange {exchange} sent through {end} and left F = {frontier}"
                );
            }
            if frontier == image.last {
                break;
            }
        }
        require!(
            frontier == image.last,
            judge::P9,
            "with {pending} pending, numbers above {frontier} are still pending"
        );
        let (latest, rows) = observe(menu, &server);
        require!(
            position == latest,
            judge::P9,
            "store at {position}; server at {latest}"
        );
        let shown = owner.window().unwrap();
        let expected = wire::view(&rows, &rows);
        require!(
            shown == expected,
            judge::P9,
            "the settled window differs from the server's rows"
        );
        Ok(())
    }
}

/// The server's rows and position, as the world's own installation reads them: a request
/// that sends nothing and asks from base 0, made on a copy so nothing changes.
pub fn observe(menu: &Menu, server: &Server) -> (u64, Rows) {
    let s = &menu.setup;
    let reply = server.clone().request(&menu.observer_request);
    match wire::decode_reply(&reply, s.limits.rows, s.limits.kept) {
        Reply::Response(r) if r.kind == wire::CHANGES || r.kind == wire::WHOLE => {
            let rows = r
                .images
                .into_iter()
                .filter_map(|(k, v)| v.map(|v| (k, v)))
                .collect();
            (r.position, rows)
        }
        other => panic!("the server refused the observer: {other:?}"),
    }
}

/// The installation's frontier at the server, read by a request too far ahead (a gap), which
/// changes nothing; 0 while it is not registered.
pub fn frontier_at_server(menu: &Menu, server: &Server, registered: bool) -> u64 {
    if !registered {
        return 0;
    }
    let s = &menu.setup;
    let req = Request {
        incarnation: s.incarnation,
        installation: s.installation,
        base: 0,
        acknowledged: 0,
        first: 1 << 62,
        chain: [0; 32],
        ops: vec![],
    };
    let reply = server.clone().request(&wire::encode_request(&req));
    match wire::decode_reply(&reply, s.limits.rows, s.limits.kept) {
        Reply::Response(r) if r.kind == wire::GAP => r.frontier,
        other => panic!("the probe of the installation's frontier was answered {other:?}"),
    }
}

pub fn show_request(menu: &Menu, bytes: &[u8]) -> String {
    match wire::decode_request(bytes, menu.setup.limits.run) {
        Some(r) => format!(
            "request(base {}, acknowledged {}, first {}, run [{}])",
            r.base,
            r.acknowledged,
            r.first,
            r.ops
                .iter()
                .map(|o| judge::show(o))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => format!("{} unreadable bytes", bytes.len()),
    }
}

pub fn show_reply(menu: &Menu, bytes: &[u8]) -> String {
    let l = menu.setup.limits;
    match wire::decode_reply(bytes, l.rows, l.kept) {
        Reply::Response(r) => {
            let kind = ["changes", "gap", "mismatch", "whole", "stale"][r.kind as usize];
            let images: Rows = r
                .images
                .iter()
                .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
                .collect();
            let removed: Vec<String> = r
                .images
                .iter()
                .filter(|(_, v)| v.is_none())
                .map(|(k, _)| String::from_utf8_lossy(k).chars().take(15).collect())
                .collect();
            format!(
                "{kind}(base {}, position {}, frontier {}, acknowledged {}, rows {:?}, removed {:?}, outcomes {:?})",
                r.base,
                r.position,
                r.frontier,
                r.acknowledged,
                judge::show_rows(&images),
                removed,
                r.outcomes
            )
        }
        Reply::Refusal(x) => format!("refusal({x})"),
        Reply::Unreadable => "unreadable".into(),
    }
}

/// What a state shows of the ground the search covers, for the report.
pub const COVERAGE: &[&str] = &[
    "a changes reply held",
    "a whole reply held",
    "a gap reply held",
    "a mismatch reply held",
    "a stale reply held",
    "a refusal packet held",
    "2 actions pending",
    "a refusal kept",
    "2 refusals kept",
    "2 confirmed rows",
    "a batch of lost result unresolved (act)",
    "a batch of lost result unresolved (dismiss)",
    "a refusal covered by P5",
    "a dismissal returned",
    "2 batches not yet durable",
    "an uncertified owner over a non-durable image",
    "a confirmed row the window hides (pending removal)",
    "the server's frontier above the store's",
    "an unreadable reply held (an alteration)",
    "the installation not registered, a certified owner",
    "a copy opened",
    "a number decided from the copy's run",
    "a store told copied store",
    "a whole reply from a base below floor",
    "a reply with KEPT outcomes",
    "pending and kept together at PENDING, PENDING > 2",
];

impl<C: Core> World<C> {
    pub fn coverage(&self, menu: &Menu) -> u64 {
        self.coverage_missing(menu, u64::MAX)
    }

    pub(crate) fn coverage_missing(&self, menu: &Menu, missing: u64) -> u64 {
        let l = menu.setup.limits;
        let mut bits = 0u64;
        for reply in &self.packets.replies {
            bits |= match wire::decode_reply(&reply.bytes, l.rows, l.kept) {
                Reply::Response(x) => match x.kind {
                    wire::CHANGES => 1,
                    wire::WHOLE => 2,
                    wire::GAP => 4,
                    wire::MISMATCH => 8,
                    _ => 16,
                },
                Reply::Refusal(_) => 32,
                Reply::Unreadable => 1 << 18,
            };
        }
        let port = self.port();
        let f = &port.contents().stored;
        let sum = self.ledger.current();
        let mut set = |i: usize, c: bool| {
            if c {
                bits |= 1 << i;
            }
        };
        set(6, f.last_saved() >= f.frontier() + 2);
        set(7, !sum.kept.is_empty());
        set(8, sum.kept.len() >= 2);
        set(9, f.confirmed.len() >= 2);
        set(10, self.facts.unknown_act.is_some());
        set(11, !self.facts.unknown_dismiss.is_empty());
        set(12, !self.facts.covered.is_empty());
        set(13, !self.facts.dismiss_returned.is_empty());
        set(14, port.cut_points() >= 3);
        set(15, self.stage() == Stage::Uncertified && !port.durable());
        if missing & (1 << 16) != 0 && self.stage() == Stage::Certified && !f.confirmed.is_empty() {
            let shown = self.owner().unwrap().window().unwrap();
            set(
                16,
                f.confirmed
                    .keys()
                    .any(|k| !shown.iter().any(|row| &row.key == k)),
            );
        }
        set(17, self.latest_frontier() > f.frontier());
        set(19, !self.registered && self.stage() == Stage::Certified);
        set(
            20,
            self.copy
                .as_ref()
                .is_some_and(|copy| copy.owner_identity().is_some()),
        );
        set(
            21,
            self.copy.as_ref().is_some_and(|copy| {
                self.facts.decided.iter().any(|(number, op)| {
                    copy.facts.assigned.get(number) == Some(op)
                        && self.facts.assigned.get(number) != Some(op)
                })
            }),
        );
        set(22, self.facts.told_copied);
        set(23, self.facts.whole_below_floor);
        for reply in &self.packets.replies {
            if let Reply::Response(x) = wire::decode_reply(&reply.bytes, l.rows, l.kept) {
                set(24, x.outcomes.len() == l.kept as usize);
            }
        }
        set(
            25,
            l.pending > 2
                && f.last_saved().saturating_sub(f.frontier()) as usize + sum.kept.len()
                    >= l.pending as usize,
        );
        bits
    }
}
