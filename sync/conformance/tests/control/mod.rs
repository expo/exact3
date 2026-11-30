//! Independent control for LLP 1203.000 §5.

mod notes;
mod wire;

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use notes::{Collection, Effect, Image, Reason};
use wire::{initial_chain, next_chain, write_text, Chain, Kind, Refusal, Request};

/// The four limits of LLP 1203.000 §5.1. Every rule reads its limit from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limits {
    /// RUN: operations in a request.
    pub run: u16,
    /// KEPT: verdicts kept for one installation, and outcomes in a reply.
    pub kept: u16,
    /// ROWS: live rows in the collection, and images in a reply.
    pub rows: u16,
    /// GONE: removed keys a server remembers.
    pub gone: u16,
}

impl Limits {
    pub const V1: Limits = Limits {
        run: 64,
        kept: 192,
        rows: 256,
        gone: 256,
    };
}

#[derive(Debug, Default)]
pub(super) struct Boundary {
    pub(super) at: usize,
    pub(super) past: usize,
}

impl Boundary {
    fn observe(&mut self, count: u64, limit: u16) {
        let limit = u64::from(limit);
        self.at += usize::from(count == limit);
        self.past += usize::from(count == limit + 1);
    }
}

#[derive(Debug, Default)]
pub(super) struct Boundaries {
    pub(super) run: Boundary,
    pub(super) kept: Boundary,
    pub(super) rows: Boundary,
    pub(super) gone: Boundary,
    pub(super) owed_over: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct State {
    incarnation: u64,
    limits: Limits,
    position: u64,
    installations: BTreeMap<[u8; 16], Installation>,
    collection: Collection,
}

/// One server. Equal wire states answer every later call alike.
#[derive(Clone, Debug)]
pub struct Server {
    state: State,
    boundaries: Option<Rc<RefCell<Boundaries>>>,
}

impl PartialEq for Server {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
    }
}

impl Eq for Server {}

impl std::hash::Hash for Server {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.state.hash(state);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Verdict {
    Accepted,
    Refused(Reason),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Decision {
    chain: Chain,
    verdict: Verdict,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Installation {
    acknowledged: u64,
    anchor: Chain,
    decisions: BTreeMap<u64, Decision>,
}

struct NewOperation<'a> {
    number: u64,
    bytes: &'a [u8],
    chain: Chain,
}

impl Installation {
    fn frontier(&self) -> (u64, Chain) {
        match self.decisions.last_key_value() {
            Some((&number, decision)) => (number, decision.chain),
            None => (self.acknowledged, self.anchor),
        }
    }

    fn check_chain<'a>(&self, request: &Request<'a>) -> Option<Vec<NewOperation<'a>>> {
        let mut chain = if request.previous == self.acknowledged {
            self.anchor
        } else {
            self.decisions.get(&request.previous)?.chain
        };
        let mut new = Vec::new();
        for (number, &bytes) in (request.first..=request.last).zip(&request.operations) {
            chain = next_chain(chain, bytes);
            if let Some(decision) = self.decisions.get(&number) {
                if chain != decision.chain {
                    return None;
                }
            } else {
                new.push(NewOperation {
                    number,
                    bytes,
                    chain,
                });
            }
        }
        (chain == request.chain).then_some(new)
    }

    fn acknowledge(&mut self, number: u64) {
        if number <= self.acknowledged {
            return;
        }
        // A higher acknowledgement names a kept decision by row 3.
        if let Some(decision) = self.decisions.get(&number) {
            self.acknowledged = number;
            self.anchor = decision.chain;
            self.decisions = self.decisions.split_off(&number);
            self.decisions.remove(&number);
        }
    }
}

impl Server {
    /// Start (LLP 1203.000 §5.6): a fresh server (LLP 1203.000 §5.4) at a position the suite chose.
    pub fn start(incarnation: u64, limits: Limits, position: u64) -> Self {
        Self {
            state: State {
                incarnation,
                limits,
                position,
                installations: BTreeMap::new(),
                collection: Collection::default(),
            },
            boundaries: None,
        }
    }

    pub(super) fn observing(mut self, boundaries: Rc<RefCell<Boundaries>>) -> Self {
        self.boundaries = Some(boundaries);
        self
    }

    /// Registers an installation (LLP 1203.000 §5.6). One already registered changes nothing.
    pub fn register(&mut self, installation: [u8; 16]) {
        self.state
            .installations
            .entry(installation)
            .or_insert_with(|| Installation {
                acknowledged: 0,
                anchor: initial_chain(installation, self.state.incarnation),
                decisions: BTreeMap::new(),
            });
    }

    /// One request (LLP 1203.000 §5.5): any bytes in, the reply's bytes out, a response or a refusal.
    pub fn request(&mut self, bytes: &[u8]) -> Vec<u8> {
        let state = &mut self.state;
        let limits = state.limits;
        let mut counts = self.boundaries.as_deref().map(RefCell::borrow_mut);
        // LLP 1203.000 §5.5 rows 1–8, in order. All checks precede state changes.
        let Some(request) = Request::read(bytes, limits.run) else {
            if let (Some(counts), Some(next)) = (&mut counts, limits.run.checked_add(1)) {
                // A packet that would be readable with one more operation allowed.
                if Request::read(bytes, next)
                    .is_some_and(|r| r.operations.len() == usize::from(next))
                {
                    counts.run.past += 1;
                }
            }
            return Refusal::Unreadable.packet();
        };
        if request.incarnation != state.incarnation {
            return Refusal::WrongPeer.packet();
        }
        let Some(installation) = state.installations.get_mut(&request.installation) else {
            return Refusal::WrongPeer.packet();
        };
        let (frontier, _) = installation.frontier();
        if request.base > state.position
            || request.acknowledged > frontier
            || request.acknowledged > request.previous
        {
            return Refusal::WrongBase.packet();
        }
        if request.previous > frontier {
            return response(&request, Kind::Gap, state.position, installation, &[]);
        }
        if request.previous < installation.acknowledged {
            return response(&request, Kind::Stale, state.position, installation, &[]);
        }
        // LLP 1203.000 §5.5: the preceding checks ensure the chain anchor is kept.
        let Some(new) = installation.check_chain(&request) else {
            return response(&request, Kind::Mismatch, state.position, installation, &[]);
        };
        if state.position.checked_add(new.len() as u64).is_none() {
            return Refusal::Exhausted.packet();
        }
        let acknowledged = request.acknowledged.max(installation.acknowledged);
        // LLP 1203.000 §5.1: the server's actual limit governs every request.
        let kept = request.last.max(frontier) - acknowledged;
        if let Some(counts) = &mut counts {
            counts.kept.observe(kept, limits.kept);
        }
        if kept > u64::from(limits.kept) {
            return Refusal::TooMany.packet();
        }

        // LLP 1203.000 §5.5 row 9. Each new decision counts as an event, whatever its verdict.
        if let Some(counts) = &mut counts {
            counts
                .run
                .observe(request.operations.len() as u64, limits.run);
        }
        installation.acknowledge(acknowledged);
        for operation in new {
            state.position += 1; // The full advance was checked in row 7.
            let verdict = match state.collection.apply(
                operation.bytes,
                limits.rows,
                counts.as_deref_mut().map(|c| &mut c.rows),
            ) {
                Effect::Refused(reason) => Verdict::Refused(reason),
                Effect::Unchanged => Verdict::Accepted,
                Effect::Changed(change) => {
                    state.collection.record(
                        change,
                        state.position,
                        limits.gone,
                        counts.as_deref_mut().map(|c| &mut c.gone),
                    );
                    Verdict::Accepted
                }
            };
            installation.decisions.insert(
                operation.number,
                Decision {
                    chain: operation.chain,
                    verdict,
                },
            );
        }

        let (kind, images) = state.collection.images(
            request.base,
            limits,
            counts.as_deref_mut().map(|c| &mut c.owed_over),
        );
        response(&request, kind, state.position, installation, &images)
    }

    /// Another writer's change (LLP 1203.000 §5.6): an operation's bytes in; out, the verdict as an
    /// outcome's verdict byte, followed by the reason byte for a refusal.
    pub fn other(&mut self, operation: &[u8]) -> Vec<u8> {
        let state = &mut self.state;
        let limits = state.limits;
        let mut counts = self.boundaries.as_deref().map(RefCell::borrow_mut);
        match state.collection.apply(
            operation,
            limits.rows,
            counts.as_deref_mut().map(|c| &mut c.rows),
        ) {
            Effect::Refused(reason) => vec![2, reason as u8],
            Effect::Unchanged => vec![0],
            Effect::Changed(change) => {
                let Some(position) = state.position.checked_add(1) else {
                    return vec![2, Reason::Exhausted as u8];
                };
                state.position = position;
                state.collection.record(
                    change,
                    position,
                    limits.gone,
                    counts.as_deref_mut().map(|c| &mut c.gone),
                );
                vec![1]
            }
        }
    }

    /// Restart preserves the state of LLP 1203.000 §5.4.
    pub fn restart(&mut self) {}

    /// A request stopped inside (LLP 1203.000 §5.6): its reply is lost, then a restart. The call is left
    /// whole or absent, and which is this server's to say: this one always makes it whole.
    pub fn stopped_request(&mut self, bytes: &[u8], _choice: u64) {
        let _ = self.request(bytes);
        self.restart();
    }

    /// Another writer's change stopped inside (LLP 1203.000 §5.6): always made whole.
    pub fn stopped_other(&mut self, operation: &[u8], _choice: u64) {
        let _ = self.other(operation);
        self.restart();
    }
}

fn response(
    request: &Request<'_>,
    kind: Kind,
    position: u64,
    installation: &Installation,
    images: &[Image<'_>],
) -> Vec<u8> {
    let (frontier, chain) = installation.frontier();
    let mut bytes = vec![2, kind as u8];
    bytes.extend(request.incarnation.to_be_bytes());
    bytes.extend(request.installation);
    bytes.extend(request.base.to_be_bytes());
    bytes.extend(position.to_be_bytes());
    bytes.extend(frontier.to_be_bytes());
    bytes.extend(installation.acknowledged.to_be_bytes());
    bytes.extend(chain);
    bytes.extend((images.len() as u16).to_be_bytes());
    for (key, row) in images {
        write_text(&mut bytes, key);
        match row {
            Some(row) => {
                bytes.push(1);
                row.write(&mut bytes);
            }
            None => bytes.push(0),
        }
    }

    if matches!(kind, Kind::Changes | Kind::Whole) {
        // Row 8 bounds this count by KEPT.
        bytes.extend((installation.decisions.len() as u16).to_be_bytes());
        for (&number, decision) in &installation.decisions {
            bytes.extend(number.to_be_bytes());
            match decision.verdict {
                Verdict::Accepted => bytes.push(1),
                Verdict::Refused(reason) => bytes.extend([2, reason as u8]),
            }
        }
    } else {
        bytes.extend(0u16.to_be_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests;
