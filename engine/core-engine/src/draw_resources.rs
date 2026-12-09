//! App resource calls that must settle before a Canvas uses their values.
#![cfg(all(exact_canvas_draw, feature = "canvas-draw", not(exact_core_no_std)))]

use exact_engine_api::Ticket;
use exact_plan::Plan;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Resources {
    drawers: BTreeMap<String, BTreeSet<String>>,
    resources: BTreeMap<String, Resource>,
    issued: u64,
    tickets: BTreeMap<Ticket, String>,
    pub(super) ready: BTreeSet<String>,
    #[cfg(test)]
    pub(super) seed_bypass: bool,
    #[cfg(test)]
    pub(super) reads: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(super) seed_resource_reads: bool,
}

#[derive(Default)]
struct Resource {
    pending: usize,
    stamp: u64,
}

impl Resources {
    pub(super) fn new(plan: &Plan, drawers: &[&str]) -> Self {
        let mut out = Self::default();
        for surface in &plan.surfaces {
            let name = plan.str(surface.name);
            if !drawers.contains(&name) {
                continue;
            }
            let reads = exact_core_plan::surface_resource_reads(
                plan,
                surface.args.iter().map(|id| plan.surface_arg(id).expr),
            );
            out.drawers
                .entry(name.to_owned())
                .and_modify(|kept| kept.retain(|resource| reads.contains(resource)))
                .or_insert(reads);
        }
        out.resources.extend(
            out.drawers
                .values()
                .flatten()
                .map(|name| (name.clone(), Resource::default())),
        );
        out
    }

    #[allow(dead_code)]
    pub(super) fn issued(&mut self, ticket: Ticket, target: &str) {
        if let Some(resource) = self.resources.get_mut(target) {
            self.issued = self
                .issued
                .checked_add(1)
                .expect("Canvas resource stamps exhausted");
            resource.pending += 1;
            resource.stamp = self.issued;
            self.tickets.insert(ticket, target.to_owned());
        }
    }

    #[allow(dead_code)]
    pub(super) fn settled(&mut self, ticket: Ticket) {
        if let Some(name) = self.tickets.remove(&ticket) {
            if let Some(resource) = self.resources.get_mut(&name) {
                resource.pending = resource.pending.saturating_sub(1);
                if resource.pending == 0 {
                    self.ready.insert(name);
                }
            }
        }
    }

    #[allow(dead_code)]
    pub(super) fn status(&self, drawer: &str) -> (u64, Option<&str>) {
        let mut stamp = 0;
        let mut blocking = None;
        if let Some(names) = self.drawers.get(drawer) {
            let read = |name: &str| {
                #[cfg(test)]
                self.reads.update(|count| count + 1);
                &self.resources[name]
            };
            for name in names {
                let resource = read(name);
                stamp = stamp.max(resource.stamp);
                if resource.pending != 0 && blocking.is_none() {
                    blocking = Some(name.as_str());
                }
            }
            #[cfg(test)]
            if self.seed_resource_reads {
                for name in names {
                    std::hint::black_box(read(name));
                }
            }
        }
        #[cfg(test)]
        if self.seed_bypass {
            blocking = None;
        }
        (stamp, blocking)
    }
}
