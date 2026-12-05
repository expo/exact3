use crate::*;
use alloc::collections::{BTreeMap, BTreeSet};
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    address: Vec<String>,
    destination: Destination,
}
#[derive(Clone)]
struct Ticket {
    key: Key,
    generation: u64,
    request: u64,
}
#[derive(Default)]
struct Owners {
    live: BTreeMap<Key, u64>,
    next_generation: u64,
    next_request: u64,
    consumed: BTreeSet<u64>,
}
fn keys(table: &Routes, value: &Location, address: Vec<String>, result: &mut BTreeSet<Key>) {
    for destination in table.declared_chain(value).unwrap() {
        result.insert(Key {
            address: address.clone(),
            destination,
        });
    }
    for (name, child) in value.outlets() {
        let mut address = address.clone();
        address.push(name.clone());
        keys(table, child, address, result);
    }
}
impl Owners {
    fn transition(&mut self, table: &Routes, value: Option<&Location>) {
        let mut present = BTreeSet::new();
        if let Some(v) = value {
            keys(table, v, Vec::new(), &mut present);
        }
        self.live.retain(|key, _| present.contains(key));
        for key in present {
            if !self.live.contains_key(&key) {
                self.next_generation += 1;
                self.live.insert(key, self.next_generation);
            }
        }
    }
    fn issue(&mut self, key: &Key) -> Ticket {
        self.next_request += 1;
        Ticket {
            key: key.clone(),
            generation: self.live[key],
            request: self.next_request,
        }
    }
    fn deliver(&mut self, ticket: &Ticket) -> bool {
        if self.live.get(&ticket.key) != Some(&ticket.generation)
            || !self.consumed.insert(ticket.request)
        {
            return false;
        }
        true
    }
}
/// Every owner leaves, returns at the same key, then receives the old completion.
/// The new generation accepts a fresh completion exactly once.
pub fn measure(table: &Routes, value: &Location) -> usize {
    let mut model = Owners::default();
    model.transition(table, Some(value));
    let keys: Vec<_> = model.live.keys().cloned().collect();
    let tickets: Vec<_> = keys.iter().map(|k| model.issue(k)).collect();
    model.transition(table, None);
    for ticket in &tickets {
        assert!(!model.deliver(ticket));
    }
    model.transition(table, Some(value));
    for ticket in &tickets {
        assert!(!model.deliver(ticket));
    }
    for key in &keys {
        let ticket = model.issue(key);
        assert!(model.deliver(&ticket));
        assert!(!model.deliver(&ticket));
    }
    keys.len()
}
#[test]
fn same_destination_in_two_outlets_has_independent_lifetimes() {
    use super::cases::*;
    let table = design();
    let child = leaf(&table, "document", &[("document", text("a"))]);
    let value = loc(
        &table,
        child.destination.clone(),
        None,
        &[("secondary", child.clone())],
    );
    let mut model = Owners::default();
    model.transition(&table, Some(&value));
    let keys: Vec<_> = model.live.keys().cloned().collect();
    assert_eq!(keys.len(), 2);
    let main = keys.iter().find(|k| k.address.is_empty()).unwrap();
    let secondary = keys.iter().find(|k| !k.address.is_empty()).unwrap();
    let main_ticket = model.issue(main);
    let secondary_ticket = model.issue(secondary);
    model.transition(&table, Some(&child));
    assert!(model.deliver(&main_ticket));
    assert!(!model.deliver(&secondary_ticket));
    model.transition(&table, Some(&value));
    assert!(!model.deliver(&secondary_ticket));
}
