//! The contact list every tier returns.

use exact_game_core::data::{shared_sort_by, DecodeError, Reader, SavedField, Shape, Writer};
use exact_game_core::{Data, Entity};

/// Whether a pair began touching or stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.collide.contact_phase")]
pub enum Phase {
    Began,
    Ended,
}

/// A pair of entities, the lower first, that began or stopped touching.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.collide.contact")]
pub struct Contact {
    /// The lesser entity handle; this does not mean self or subject.
    pub low: Entity,
    /// The greater entity handle; this does not mean other or object.
    pub high: Entity,
    /// Whether this ordered pair began or ended contact.
    pub phase: Phase,
}

impl Contact {
    /// The pair in its order.
    ///
    /// # Panics
    /// On an entity paired with itself.
    pub fn new(a: Entity, b: Entity, phase: Phase) -> Contact {
        if a == b {
            crate::refusal::contact_self(a.index, a.generation);
        }
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        Contact { low, high, phase }
    }
}

/// The pairs that began or stopped touching since a tier last reported, in order
/// of the lower entity, then the higher; a pair that goes on touching is not in
/// it. A pair may be in it more than once, as a body that crosses a sensor
/// within a step is: its entries are in the order they happened, and alternate,
/// `Began` then `Ended` or `Ended` then `Began`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contacts(Vec<Contact>);

impl Contacts {
    /// The list of these contacts, in its order: sorted by pair, and within a
    /// pair kept in the order given.
    ///
    /// # Panics
    /// Naming the pair, when it is given the same way twice in a row.
    pub fn new(list: Vec<Contact>) -> Contacts {
        Contacts::sorted(list, false)
    }

    /// [`Contacts::new`] with its sort broken on purpose (LLP 1177.010 W1):
    /// within a pair, `Began` first.
    #[doc(hidden)]
    pub fn new_seeded(list: Vec<Contact>, by_phase: bool) -> Contacts {
        Contacts::sorted(list, by_phase)
    }

    fn sorted(mut list: Vec<Contact>, _by_phase: bool) -> Contacts {
        let by_pair: fn(&Contact, &Contact) -> std::cmp::Ordering =
            |a, b| (a.low, a.high).cmp(&(b.low, b.high));
        #[cfg(debug_assertions)]
        let cmp = if _by_phase {
            Ord::cmp as fn(&Contact, &Contact) -> _
        } else {
            by_pair
        };
        #[cfg(not(debug_assertions))]
        let cmp = by_pair;
        shared_sort_by(&mut list, cmp);
        for pair in list.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if (a.low, a.high) == (b.low, b.high) && a.phase == b.phase {
                let p = if a.phase == Phase::Began {
                    "Began"
                } else {
                    "Ended"
                };
                crate::refusal::contact_repeat(
                    a.low.index,
                    a.low.generation,
                    a.high.index,
                    a.high.generation,
                    p,
                );
            }
        }
        Contacts(list)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Contact> {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a Contacts {
    type Item = &'a Contact;
    type IntoIter = std::slice::Iter<'a, Contact>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Data for Contacts {
    fn encode(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let at = r.position();
        let events = Vec::<Contact>::decode(r)?;
        let mut previous = None;
        for event in &events {
            let pair = (event.low, event.high);
            if event.low >= event.high
                || previous
                    .is_some_and(|(key, phase)| key > pair || (key == pair && phase == event.phase))
            {
                return Err(DecodeError::Invalid {
                    at,
                    what: "expected ordered contact transitions",
                });
            }
            previous = Some((pair, event.phase));
        }
        Ok(Self(events))
    }

    fn shape() -> Shape {
        Vec::<Contact>::shape()
    }
}

impl SavedField for Contacts {
    const INLINE: bool = false;
}
