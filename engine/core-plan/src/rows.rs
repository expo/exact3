//! Admission row accounting and source-kind classification.

use crate::support::{self, Lower};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_core::vm::Admission;
use exact_plan::Plan;

/// What admission counts a key against: the table's rows and the links' opcode names.
pub(crate) struct Rows<'a, L> {
    pub(crate) admission: &'a mut Admission,
    pub(crate) lookup: &'a L,
    pub(crate) opcodes: fn(&str) -> bool,
    /// The mutation work book's keys have rows.
    pub(crate) work: bool,
    /// The viewport's resource and completion have rows.
    pub(crate) viewport: bool,
    /// The terminal surface resource and completion have rows.
    pub(crate) terminal_surface: bool,
    /// Host-owned fact resources and activity mutations have rows.
    pub(crate) host_facts: bool,
    /// Account sources (`exactAccount`, `exactSignIn`, `exactSignOut`) have rows.
    pub(crate) accounts: bool,
    /// Plan declares `routes`, admitting routed commands like `openWindow` (`LLP 1212.000` D3).
    pub(crate) routed: bool,
    /// Opt-in hostless/SSR/difftest admission (`CONTROLS` bit).
    pub(crate) hostless: bool,
}

impl<L: Fn(&str) -> Option<Lower>> Rows<'_, L> {
    /// An instruction's opcode is admitted by the links' names, any other key by its
    /// row. One call for each key, so that no call site holds a copy of the rule.
    #[inline(never)]
    pub(crate) fn count(&mut self, key: String, n: usize) {
        let supported = match key.strip_prefix("opcode.") {
            Some(name) => (self.opcodes)(name),
            None => {
                (self.lookup)(&key).is_some()
                    || (self.work && support::MUTATION_WORK.contains(&key.as_str()))
                    || (self.viewport
                        && matches!(
                            key.as_str(),
                            "resource.exactViewport" | "completion.exactViewport"
                        ))
                    || (self.routed && key == "command.openWindow")
                    || (self.hostless
                        && (key.starts_with("style.")
                            || key.starts_with("value.style.")
                            || key.starts_with("style-binding.")
                            || key.starts_with("handlers.event.")
                            || key.starts_with("node.")
                            || key.starts_with("nodes.")
                            || key.starts_with("prop.")
                            || key.starts_with("value.prop.")
                            || key.starts_with("regions.")
                            || key.starts_with("timers.")
                            || key.starts_with("completion.timers.")
                            || key.starts_with("list.")
                            || key.starts_with("resources.")
                            || key.starts_with("table.")
                            || key.starts_with("theme.")))
                    || (self.terminal_surface
                        && matches!(
                            key.as_str(),
                            "resource.exactSurface" | "completion.exactSurface"
                        ))
                    || (self.host_facts
                        && matches!(
                            key.as_str(),
                            "resource.exactSurface"
                                | "completion.exactSurface"
                                | "resource.exactTime"
                                | "completion.exactTime"
                                | "resource.exactDelivery"
                                | "completion.exactDelivery"
                                | "resource.exactActivities"
                                | "completion.exactActivities"
                                | "resource.exactPage"
                                | "completion.exactPage"
                        ))
                    || (self.host_facts
                        && self.work
                        && matches!(
                            key.as_str(),
                            "send.startActivity"
                                | "completion.startActivity"
                                | "send.updateActivity"
                                | "completion.updateActivity"
                                | "send.endActivity"
                                | "completion.endActivity"
                        ))
                    || (self.accounts
                        && matches!(
                            key.as_str(),
                            "resource.exactAccount"
                                | "completion.exactAccount"
                                | "send.exactSignIn"
                                | "completion.exactSignIn"
                                | "send.exactSignOut"
                                | "completion.exactSignOut"
                        ))
            }
        };
        self.admission.count(key, n, supported);
    }
}

pub(crate) struct Sources<'a>(BTreeMap<&'a str, &'static str>);

impl<'a> Sources<'a> {
    pub(crate) fn new(p: &'a Plan) -> Self {
        let mut kinds = BTreeMap::new();
        for f in &p.fetches {
            kinds.insert(p.str(p.sources[f.source.0 as usize].name), "fetches");
        }
        for m in &p.modules {
            let kind = if m.live { "modules.live" } else { "modules" };
            kinds.insert(p.str(p.sources[m.source.0 as usize].name), kind);
        }
        Self(kinds)
    }

    pub(crate) fn kind<'b>(&self, source: &'b str) -> &'b str {
        if exact_plan::host_owned_source(source) {
            source
        } else {
            self.0.get(source).copied().unwrap_or("sources")
        }
    }
}
