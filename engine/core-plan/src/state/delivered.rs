//! A fetched list from its decoder to the keyed region it feeds (LLP 1190 C9.2). The decoder
//! names the places that differ from the list the resource holds; the session keeps them with
//! the two lists while the request lives, and the turn that delivers the list shows them to
//! its region. A product whose plan has no such region selects none of this.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::{KeptLinks, RegionLinks, RegionOccurrences};
use exact_core_data::{Answer, Capability, Target};
use exact_core_regions::template::delivered;
use exact_plan::{Items, RegionKind, TypeKind};

/// The plan has a keyed region fed by a fetched list ([`delivers`]). Above the bits of the
/// rows with no unit.
pub const DELIVERED: u16 = 2048;
const _: () = assert!(crate::UNREAD_ROWS < DELIVERED && crate::LISTS < DELIVERED);

/// Whether a keyed region's subject is `resource` read whole.
fn feeds(p: &Plan, resource: usize) -> bool {
    p.regions.iter().any(|r| {
        r.kind == RegionKind::Each
            && delivered::resource(p.code(r.subject)) == u32::try_from(resource).ok()
    })
}

/// Whether the plan has a keyed region whose subject is a declared fetch's list, read whole.
pub fn delivers(p: &Plan) -> bool {
    p.resources.iter().enumerate().any(|(index, r)| {
        r.each.len == 0
            && p.type_(r.ty).kind == TypeKind::List
            && p.fetch_named(p.str(r.source)).is_some()
            && feeds(p, index)
    })
}

/// [`crate::keyed_regions_with`] for a plan that [`delivers`].
pub const fn delivering_regions_with<const ROWS: u16>() -> RegionLinks {
    entered(
        crate::keyed_regions_with::<ROWS>(),
        |program, p, region, scope, kept| crate::forest(program)?.delivered(region, p, scope, kept),
    )
}
/// [`crate::tab_regions_with`] for a plan that [`delivers`].
pub const fn delivering_tab_regions_with<const ROWS: u16>() -> RegionLinks {
    entered(
        crate::tab_regions_with::<ROWS>(),
        |program, p, region, scope, kept| {
            crate::tabs::forest(program)?.delivered(region, p, scope, kept)
        },
    )
}
pub(super) const fn entered(links: RegionLinks, occurrences: RegionOccurrences) -> RegionLinks {
    match links.kept {
        Some(kept) => RegionLinks {
            kept: Some(KeptLinks {
                occurrences,
                ..kept
            }),
            ..links
        },
        None => links,
    }
}

/// The state of a product that selects this, with the lists its live requests decoded.
struct Delivering {
    state: State,
    /// The links name this plan's lists: the decoder answers an ask for the places.
    lists: bool,
    landed: Vec<Landed>,
}

/// A list decoded for a live request, beside the list it was decoded against.
struct Landed {
    cap: Capability,
    held: Items,
    reply: Items,
    /// The reply beside its places, where a region is fed by the resource, or beside unit.
    landing: Value,
}

impl<const SELECT: u16> MountedState<SELECT> {
    pub(super) fn delivered(state: State, mask: u16) -> Self {
        Self(Some(Box::new(Delivering {
            state,
            lists: mask & DELIVERED != 0,
            landed: Vec::new(),
        })))
    }
    #[inline(always)]
    pub(super) fn beside(&self) -> Option<&State> {
        if SELECT & crate::STATEFUL == 0 {
            return None;
        }
        Some(&self.delivering()?.state)
    }
    #[inline(always)]
    pub(super) fn beside_mut(&mut self) -> Option<&mut State> {
        if SELECT & crate::STATEFUL == 0 {
            return None;
        }
        Some(&mut self.delivering_mut()?.state)
    }
    fn delivering(&self) -> Option<&Delivering> {
        self.0.as_deref()?.downcast_ref()
    }
    fn delivering_mut(&mut self) -> Option<&mut Delivering> {
        self.0.as_deref_mut()?.downcast_mut()
    }

    /// What a turn is shown of an answer its decoder read already: the list the resource
    /// holds, alone, or the list decoded against it, as its landing. Each is known by
    /// allocation.
    fn landing(&self, cap: Capability, answer: &Answer) -> Option<Value> {
        let Ok(answer) = answer else {
            return None;
        };
        let delivering = self.delivering()?;
        let data = delivering.state.data.as_ref()?;
        let Target::Resource(index) = data.target(cap)? else {
            return None;
        };
        let cell = data.cell(index, exact_core_eval::ResourcePart::Value);
        let held = &delivering.state.graph.slots[cell].value;
        let (Value::List(held), Value::List(reply)) = (held, answer) else {
            return None;
        };
        if Items::ptr_eq(held, reply) {
            return Some(Value::record(vec![answer.clone()]));
        }
        (delivering.landed.iter())
            .find(|l| {
                l.cap == cap && Items::ptr_eq(&l.held, held) && Items::ptr_eq(&l.reply, reply)
            })
            .map(|l| l.landing.clone())
    }

    /// Keep what live requests decoded and nothing of one that was spent or retired, in the
    /// turn that wrote `written`.
    #[inline(always)]
    pub(super) fn keep_live<T>(&mut self, written: T) -> T {
        if SELECT & DELIVERED != 0 {
            if let Some(Delivering { state, landed, .. }) = self.delivering_mut() {
                let data = &state.data;
                landed.retain(|l| data.as_ref().is_some_and(|d| d.target(l.cap).is_some()));
            }
        }
        written
    }
}

impl State {
    /// The source that shows a landing in its turn: after those of the plan's mutations,
    /// before the derives'. No instruction reads it.
    fn landing_cell(&self, plan: &Plan) -> usize {
        data::mutation_cell(self.mutation_start, plan.mutations.len(), false)
    }
}

/// The mutations whose sources a session reserves: the plan's, and after them one for a
/// landing.
#[inline(always)]
pub(super) fn mutations<const DATA: bool, const SELECT: u16>(p: &Plan) -> usize {
    match (DATA, SELECT & DELIVERED) {
        (false, _) => 0,
        (true, 0) => p.mutations.len(),
        (true, _) => p.mutations.len() + 1,
    }
}

/// No landing: what the source holds outside the turn that delivers one.
const RESTING: Value = Value::Bool(false);

/// The target of a reply comes from the live issuing record, and its value is checked
/// against that target's type before anything is reserved or staged: a list has each of its
/// elements read there.
#[cfg(debug_assertions)]
pub(super) fn count_door(core: &CoreSession, reply: &Option<(Capability, Answer)>) {
    if let Some((_, Ok(Value::List(items)))) = reply {
        let read = items.len() as u64;
        core.table_work().count(|c| c.rows_visited += read);
    }
}

/// How a reply is staged.
type Stage = fn(
    &Plan,
    &State,
    &mut Turn<'_>,
    &mut Candidate<Value>,
    &mut BTreeSet<usize>,
    usize,
    Answer,
) -> Result<(), CoreFault>;
#[inline(always)]
pub(super) const fn staged<const SELECT: u16>() -> Stage {
    if SELECT & DELIVERED == 0 {
        data::stage_reply
    } else {
        stage_reply
    }
}

/// [`data::stage_reply`] of the answer, or of the landed list the answer stands for. The
/// decoder of a list other than the held one compared the two and found that they differ,
/// and a turn stages one value for a resource: a value of another kind is staged, which no
/// comparison reads a list for, and gives the list its place.
fn stage_reply(
    plan: &Plan,
    state: &State,
    turn: &mut Turn<'_>,
    candidate: &mut Candidate<Value>,
    affected: &mut BTreeSet<usize>,
    resource: usize,
    answer: Answer,
) -> Result<(), CoreFault> {
    let (answer, list) = match &state.graph.slots[state.landing_cell(plan)].value {
        Value::Record(landing) if landing.len() == 1 => (Ok(landing[0].clone()), None),
        Value::Record(landing) => (Ok(Value::Unit), landing.first().cloned()),
        _ => (answer, None),
    };
    data::stage_reply(plan, state, turn, candidate, affected, resource, answer)?;
    let cell = exact_core_data::cell(plan, resource, exact_core_eval::ResourcePart::Value);
    if let (Some(list), Some(place)) = (list, candidate.changes.get_mut(&cell)) {
        *place = list;
    }
    Ok(())
}

impl<const SELECT: u16> Session<true, SELECT> {
    /// A reply decoded against the value its resource holds.
    pub fn decode_http(&mut self, cap: Capability, body: &[u8]) -> Option<Value> {
        if SELECT & DELIVERED != 0 {
            if let Target::Resource(index) = self.work_target(cap)? {
                return self.decode_resource(cap, index, body);
            }
        }
        self.decode_held(cap, body)
    }

    /// Before the turn that delivers `answer`: where its decoder read it, show the turn the
    /// landing and let a failure stand for it, which the door does not read. Answers the
    /// outcomes before that turn.
    #[inline(always)]
    pub(super) fn show(&mut self, cap: Capability, answer: &mut Answer) -> usize {
        if SELECT & DELIVERED != 0 {
            if let Some(landing) = self.state.landing(cap, answer) {
                self.set_landing(landing);
                *answer = Err(exact_core_data::Failure::unspecified());
            }
        }
        self.core.outcomes().len()
    }
    /// After that turn, which answers `result`: show nothing, and keep no list of the
    /// request it spent.
    #[inline(always)]
    pub(super) fn shown<T>(&mut self, result: T) -> T {
        if SELECT & DELIVERED != 0 {
            self.set_landing(RESTING);
        }
        self.state.keep_live(result)
    }
    fn set_landing(&mut self, landing: Value) {
        if let Some(state) = self.state.as_mut() {
            let cell = state.landing_cell(&self.plan);
            state.graph.slots[cell].value = landing;
        }
    }

    /// A resource's reply decoded against the value it holds. A list that feeds a region is
    /// asked for its places, and a list other than the held one is kept while the request
    /// lives, for the turn that delivers it.
    pub(super) fn decode_resource(
        &mut self,
        cap: Capability,
        index: usize,
        body: &[u8],
    ) -> Option<Value> {
        let held = self.resource_value(index)?.clone();
        let delivering = self.state.delivering_mut()?;
        delivering.landed.retain(|l| l.cap != cap);
        let asked = delivering.lists && matches!(held, Value::List(_)) && feeds(&self.plan, index);
        let ask = if asked {
            Value::some(held.clone())
        } else {
            held.clone()
        };
        let data = delivering.state.data.as_ref()?;
        let answer = data.decode(&self.plan, Target::Resource(index), body, Some(&ask))?;
        let reply = match &answer {
            Value::Record(landing) if asked => landing.first()?.clone(),
            _ => answer.clone(),
        };
        if let (Value::List(held), Value::List(list)) = (&held, &reply) {
            if !Items::ptr_eq(held, list) {
                let landing = match answer {
                    Value::Record(_) if asked => answer,
                    _ => Value::record(vec![answer, Value::Unit]),
                };
                let (held, reply) = (held.clone(), list.clone());
                delivering.landed.push(Landed {
                    cap,
                    held,
                    reply,
                    landing,
                });
            }
        }
        Some(reply)
    }

    /// The replies kept for requests.
    #[cfg(test)]
    pub(super) fn landings(&self) -> usize {
        self.state.delivering().map_or(0, |d| d.landed.len())
    }

    /// The places the decoder kept for the live request of `resource`.
    #[cfg(test)]
    pub(super) fn landed_places(&self, resource: usize) -> Option<Vec<u32>> {
        let delivering = self.state.delivering()?;
        let data = delivering.state.data.as_ref()?;
        let landed = (delivering.landed.iter())
            .find(|l| data.target(l.cap) == Some(Target::Resource(resource)))?;
        let Value::Record(landing) = &landed.landing else {
            return None;
        };
        let Value::List(places) = &landing[1] else {
            return None;
        };
        Some((places.iter().map(|p| p.as_number().unwrap() as u32)).collect())
    }
}
