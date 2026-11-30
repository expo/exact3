use std::collections::HashMap;
use std::hash::Hash;

use exact_sync_api::{Core, OwnerIdentity};
use exact_sync_reference::Server;

use crate::judge::Trace;
use crate::print::Shared;
use crate::store::History;
use crate::world::{Event, Ledger, Packets, Stage, World};

/// Each table interns a different part of the world. Hash hits compare that part by
/// value. Thus equal keys below mean equal worlds even when all hashes collide.
#[derive(Default)]
pub(crate) struct Identity {
    stores: Interner<Shared<History>>,
    owners: Interner<(OwnerIdentity, Stage, bool)>,
    servers: Interner<ServerState>,
    packets: Interner<Shared<Packets>>,
    facts: Interner<Shared<Trace>>,
    ledgers: Interner<Shared<Ledger>>,
    copies: Interner<CopyKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    store: u32,
    owner: u32,
    server: u32,
    packets: u32,
    facts: u32,
    history: u32,
    ledger: u32,
    copy: u32,
}

#[derive(PartialEq, Eq, Hash)]
struct CopyKey {
    store: u32,
    owner: u32,
    facts: u32,
    history: u32,
    ledger: u32,
    request: Option<Vec<u8>>,
    reply: Option<Vec<u8>>,
}

#[derive(PartialEq, Eq, Hash)]
struct ServerState {
    server: Shared<Server>,
    twin: Option<Shared<Server>>,
    registered: bool,
}

impl Key {
    pub(super) fn observations(self) -> [u32; 5] {
        [
            self.store,
            self.owner,
            self.facts,
            self.history,
            self.ledger,
        ]
    }

    pub(super) fn progress(self) -> (u32, u32, u32, u32) {
        (self.owner, self.store, self.ledger, self.server)
    }
}

impl Identity {
    pub(crate) fn key<C: Core>(&mut self, world: &World<C>) -> Key {
        Key {
            store: self.stores.id(world.port().history),
            owner: world
                .owner_identity()
                .map_or(0, |owner| self.owners.id(owner)),
            server: self.servers.id(ServerState {
                server: world.server.clone(),
                twin: world.twin.clone(),
                registered: world.registered,
            }),
            packets: self.packets.id(world.packets.clone()),
            facts: self.facts.id(world.facts.trace.clone()),
            history: world.facts.history.id(),
            ledger: self.ledgers.id(world.ledger.clone()),
            copy: world.copy.as_ref().map_or(0, |copy| {
                self.copies.id(CopyKey {
                    store: self.stores.id(copy.port().history),
                    owner: copy
                        .owner_identity()
                        .map_or(0, |owner| self.owners.id(owner)),
                    facts: self.facts.id(copy.facts.trace.clone()),
                    history: copy.facts.history.id(),
                    ledger: self.ledgers.id(copy.ledger.clone()),
                    request: copy.request.clone(),
                    reply: copy.reply.clone(),
                })
            }),
        }
    }
}

pub(crate) struct Interner<T>(HashMap<T, u32>);

impl<T> Default for Interner<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T: Eq + Hash> Interner<T> {
    pub(crate) fn id(&mut self, value: T) -> u32 {
        let next = u32::try_from(self.0.len() + 1).expect("the search has too many distinct parts");
        *self.0.entry(value).or_insert(next)
    }
}

#[derive(Default)]
pub(super) struct Nodes {
    links: Vec<(u32, u32)>,
    events: Vec<Event>,
    event_ids: Interner<Event>,
}

impl Nodes {
    pub(super) fn push(&mut self, parent: u32, event: Event) -> u32 {
        let id = u32::try_from(self.links.len()).expect("the search has too many states");
        let event_id = self.event_ids.id(event);
        if event_id as usize > self.events.len() {
            self.events.push(event);
        }
        self.links.push((parent, event_id));
        id
    }

    pub(super) fn get(&self, node: u32) -> (u32, Event) {
        let (parent, event) = self.links[node as usize];
        (parent, self.events[event as usize - 1])
    }
}
