#![forbid(unsafe_code)]
//! Build inputs for the optional platform units (LLP 1189 E7, E9).
use exact_js_vm_api::{
    platform::{self, HostEntry},
    BuiltinUnit,
};

pub struct Unit {
    pub bit: BuiltinUnit,
    pub module: &'static str,
    pub source: &'static str,
    pub entries: &'static [HostEntry<'static>],
    /// Units whose modules this unit imports.
    pub requires: u32,
}

impl Unit {
    const fn new(bit: BuiltinUnit, source: &'static str) -> Self {
        Self {
            bit,
            module: platform::module(bit),
            source,
            entries: platform::entries(bit),
            requires: platform::requires(bit),
        }
    }
}
pub const UNITS: &[Unit] = &[
    Unit::new(BuiltinUnit::Crypto, include_str!("crypto.mjs")),
    Unit::new(BuiltinUnit::Performance, include_str!("performance.mjs")),
    Unit::new(BuiltinUnit::Base64, include_str!("base64.mjs")),
    Unit::new(BuiltinUnit::Intervals, include_str!("intervals.mjs")),
    Unit::new(BuiltinUnit::Events, include_str!("events.mjs")),
    Unit::new(BuiltinUnit::Abort, include_str!("abort.mjs")),
    Unit::new(BuiltinUnit::Streams, include_str!("streams.mjs")),
    Unit::new(BuiltinUnit::Bodies, include_str!("bodies.mjs")),
    Unit::new(BuiltinUnit::Request, include_str!("request.mjs")),
    Unit::new(BuiltinUnit::Fetch, include_str!("fetch.mjs")),
    Unit::new(BuiltinUnit::FetchText, include_str!("fetch-text.mjs")),
    Unit::new(BuiltinUnit::Url, include_str!("url.mjs")),
    Unit::new(BuiltinUnit::Console, include_str!("console.mjs")),
    Unit::new(BuiltinUnit::TextEncoding, include_str!("text-encoding.mjs")),
    Unit::new(BuiltinUnit::Timers, include_str!("timers.mjs")),
    Unit::new(BuiltinUnit::WebSocket, include_str!("socket.mjs")),
    Unit::new(BuiltinUnit::SocketEvents, include_str!("socket-events.mjs")),
];

/// The units `mask` names and the units they import.
pub fn selected(mask: u32) -> impl Iterator<Item = &'static Unit> {
    let mask = platform::with_dependencies(mask);
    UNITS.iter().filter(move |unit| mask & unit.bit as u32 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn seeded_registry_is_unique_and_selects_each_unit_independently() {
        let mut modules = BTreeSet::new();
        let mut operations = BTreeSet::new();
        let mut mask = 0;
        for unit in UNITS {
            let bit = unit.bit as u32;
            assert_eq!(mask & bit, 0);
            mask |= bit;
            assert!(modules.insert(unit.module));
            let selected: Vec<_> = selected(bit).map(|unit| unit.bit as u32).collect();
            let selected = selected.iter().fold(0, |a, b| a | b);
            assert_eq!(selected, platform::with_dependencies(bit));
            assert_eq!(selected & (bit | unit.requires), bit | unit.requires);
            for entry in unit.entries {
                assert_eq!(entry.module, unit.module);
                assert!(operations.insert(entry.operation));
            }
        }
        assert_eq!(mask, platform::AUTHOR_UNITS);
        assert_eq!(selected(0).count(), 0);
    }
}
