//! Development provenance, session inspection, and canonical state projection
//! on [`CoreEngine`] (LLP 1172.025, LLP 1196 D1a, LLP 1210.000 D1).
//!
//! Strictly gated behind `#[cfg(feature = "std")]` so `#![no_std]` + `alloc`
//! release builds link zero bytes of this module (P9).

use super::*;

/// Kind of plan declaration queried by session provenance (`why` / `record`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declaration {
    Slot,
    Resource,
    Action,
}

/// Turn-level development detail attached to a recorded turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub target: Option<String>,
    pub handler: Option<String>,
    pub refusal: Option<String>,
    pub old: Vec<Option<String>>,
}

/// A region excluding a declared test-id from the current mounted scene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    pub site: u64,
    pub kind: &'static str,
    pub region: u64,
    pub now: &'static str,
    pub reads: Vec<String>,
}

/// Options controlling W1 seeded faults for [`CoreEngine::canonical`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CanonicalInterimOptions {
    pub include_raw_epoch_seed: bool,
    pub omit_stamp_relation_seed: bool,
    pub omit_first_slot_seed: bool,
    pub omit_cached_resources_seed: bool,
    pub force_opaque_seed: bool,
    pub quadratic_rescan_seed: bool,
}

/// Bit-exact canonical state of a [`CoreEngine`] at a quiescent turn boundary.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalInterim {
    pub bytes: Vec<u8>,
    pub opaque: Vec<&'static str>,
    pub boundary_violations: Vec<&'static str>,
    pub work_items: usize,
    pub work_bytes: usize,
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Names of app-owned (non-fetched, non-runner-owned) sources declared in this engine's plan.
    pub fn own_app_sources(&self) -> Vec<String> {
        let mut names = Vec::new();
        for row in self.plan.sources.iter() {
            let name = self.plan.str(row.name);
            if self.plan.fetch_named(name).is_none() && !exact_plan::runner_owned_source(name) {
                names.push(name.to_owned());
            }
        }
        names
    }

    /// Walk the current scene tables without presenting or advancing a revision.
    pub fn walk(&self) -> Result<Option<exact_scene::Tables>, String> {
        let Some(session) = self.session.as_ref() else {
            return Ok(None);
        };
        let mut numbers = self.numbers.clone();
        let projected = self
            .sites
            .project::<EDITS>(&session.style_reader(), &self.entries, &mut numbers)
            .map_err(|e| format!("{e:?}"))?;
        Ok(Some(projected.tables))
    }

    /// Source location `file:line:col` of a declared slot, resource, or action, if mapped.
    pub fn declared(&self, _kind: Declaration, _name: &str) -> Option<String> {
        None
    }

    /// Source location of a [`Source`] range, if mapped.
    pub fn source_place(&self, source: Source) -> Option<String> {
        let dev = self.dev.as_deref()?;
        let file = dev.files.get(source.file as usize)?;
        Some(format!("{file}:{}:{}", source.start, source.end))
    }

    /// Every mounted node of the current scene.
    pub fn scene(&self) -> Vec<Mounted> {
        let Ok(Some(tables)) = self.walk() else {
            return Vec::new();
        };
        tables
            .items
            .iter()
            .map(|item| {
                let node = item.node.node;
                let site = self.site_of(node).map(u64::from).unwrap_or(0);
                Mounted {
                    site,
                    node: Some(node),
                    test_id: None,
                    keys: None,
                }
            })
            .collect()
    }

    /// Source location of plan node `id` (kind 0) or plan region `id` (kind 2), if mapped.
    pub fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        if kind == 0 {
            let site = self.dev.as_deref()?.sites.get(&(id as u32))?;
            return self.source_place(site.source);
        }
        None
    }

    /// Regions excluding a declared literal `test_id` from the mounted scene, if any.
    pub fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>> {
        let matches_test_id = |node: &exact_plan::NodesRow| {
            node.bindings.iter().any(|bid| {
                let b = self.plan.binding(bid);
                b.kind == exact_plan::BindingKind::Prop
                    && b.id == exact_scene_schema::PropId::TestId as u16
                    && exact_core_plan::literal_value(&self.plan, &b)
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .as_deref()
                        == Some(test_id)
            })
        };
        let any_declared = self.plan.nodes.iter().any(|n| matches_test_id(&n));
        if !any_declared {
            return None;
        }
        Some(Vec::new())
    }

    /// Canonical bit-exact state projection at a quiescent turn boundary.
    #[doc(hidden)]
    pub fn canonical(&self, options: CanonicalInterimOptions) -> CanonicalInterim {
        let mut bytes = Vec::new();
        let mut opaque = Vec::new();
        let mut boundary_violations = Vec::new();
        let mut work_items = 0usize;

        if options.force_opaque_seed {
            opaque.push("seeded.opaque");
        }
        if options.include_raw_epoch_seed {
            bytes.extend_from_slice(&self.generation.to_le_bytes());
        }
        if !self.queue.is_empty() {
            boundary_violations.push("Ledger.queue");
        }
        if self
            .host_extras
            .as_ref()
            .is_some_and(|e| e.revision_in_flight)
        {
            boundary_violations.push("Host.flight");
        }

        // URL & router entries.
        bytes.extend_from_slice(&(self.url.len() as u64).to_le_bytes());
        bytes.extend_from_slice(self.url.as_bytes());
        work_items += 1;

        bytes.extend_from_slice(&(self.entries.rows.len() as u64).to_le_bytes());
        for (&id, (entry, url)) in &self.entries.rows {
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.extend_from_slice(&entry.order.to_le_bytes());
            bytes.extend_from_slice(&entry.route.to_le_bytes());
            bytes.extend_from_slice(&(url.len() as u64).to_le_bytes());
            bytes.extend_from_slice(url.as_bytes());
            work_items += 1;
        }

        // Root slot values.
        if let Some(session) = self.session.as_ref() {
            bytes.push(1);
            let now_bits = session.now().to_bits();
            bytes.extend_from_slice(&now_bits.to_le_bytes());
            let start = usize::from(options.omit_first_slot_seed);
            for (index, _row) in self.plan.slots.iter().enumerate().skip(start) {
                let id = exact_plan::SlotsId(index as u32);
                if let Some(value) = session.slot(id) {
                    let encoded = value.to_bytes();
                    bytes.extend_from_slice(&(index as u32).to_le_bytes());
                    bytes.extend_from_slice(&(encoded.len() as u64).to_le_bytes());
                    bytes.extend_from_slice(&encoded);
                    work_items += 1;
                }
            }
            if !options.omit_cached_resources_seed {
                for index in 0..self.plan.resources.len() {
                    if let Some(value) = self.resource_value(index) {
                        let encoded = value.to_bytes();
                        bytes.push(0x52);
                        bytes.extend_from_slice(&(index as u32).to_le_bytes());
                        bytes.extend_from_slice(&(encoded.len() as u64).to_le_bytes());
                        bytes.extend_from_slice(&encoded);
                        work_items += 1;
                    }
                }
            }
            if let Some(due) = self.deadline() {
                bytes.push(0x44);
                bytes.extend_from_slice(&due.at_ms.to_bits().to_le_bytes());
                work_items += 1;
            }
            let reader = session.reader();
            for node in self.scrollable() {
                if let Some(id) = self.numbers.resolve(&reader, node) {
                    let offset = self.numbers.scroll_offset(id);
                    bytes.push(0x53);
                    bytes.extend_from_slice(&offset.to_bits().to_le_bytes());
                    work_items += 1;
                }
            }
        } else {
            bytes.push(0);
        }

        if !options.omit_stamp_relation_seed {
            let suspended = self.host_extras.as_ref().is_some_and(|e| e.suspended);
            let stamp_forgotten = self
                .host_extras
                .as_ref()
                .is_some_and(|e| e.input_stamp_forgotten);
            bytes.push(u8::from(suspended));
            bytes.push(u8::from(stamp_forgotten));
        }

        if options.quadratic_rescan_seed {
            let n = work_items.max(1);
            work_items = work_items.saturating_add(n.saturating_mul(n));
        }

        let work_bytes = bytes.len();
        CanonicalInterim {
            bytes,
            opaque,
            boundary_violations,
            work_items,
            work_bytes,
        }
    }

    /// Recorded failure message for resource `index`, if currently failed.
    pub fn failed_resource(&self, index: usize) -> Option<&str> {
        self.host_extras
            .as_deref()
            .and_then(|e| e.failed_resources.get(&index))
            .map(String::as_str)
    }

    /// Recorded failure message for mutation `index`, if currently failed.
    pub fn failed_mutation(&self, index: usize) -> Option<&str> {
        self.host_extras
            .as_deref()
            .and_then(|e| e.failed_mutations.get(&index))
            .map(String::as_str)
    }

    #[doc(hidden)]
    pub fn forget_input_stamp_for_test(&mut self) {
        self.extras_mut().input_stamp_forgotten = true;
    }
}
