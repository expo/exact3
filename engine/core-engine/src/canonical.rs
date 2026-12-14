//! Bit-exact canonical projection of [`CoreEngine`] for exact-state verification deduplication
//! (`Merge::ExactState`, LLP 1196 D1a). Compiled only when `feature = "development"` is active.
use super::*;
use std::collections::BTreeMap;

/// Options controlling W1 seeded faults for [`CoreEngine::canonical`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CanonicalCoreOptions {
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
pub struct CanonicalCore {
    pub bytes: Vec<u8>,
    pub opaque: Vec<&'static str>,
    pub boundary_violations: Vec<&'static str>,
    pub work_items: usize,
    pub work_bytes: usize,
}

impl CoreEngine {
    /// Project all future-relevant runtime state into a deterministic canonical byte sequence.
    #[doc(hidden)]
    pub fn canonical(&self, options: CanonicalCoreOptions) -> CanonicalCore {
        let mut bytes = Vec::with_capacity(1024);
        let mut opaque = Vec::new();
        let mut boundary_violations = Vec::new();
        let mut work_items = 1usize;

        bytes.extend_from_slice(b"EXC1");
        let vp = self.current_viewport();
        bytes.extend_from_slice(&vp.width.to_bits().to_le_bytes());
        bytes.extend_from_slice(&vp.height.to_bits().to_le_bytes());
        bytes.extend_from_slice(&vp.font.to_bits().to_le_bytes());
        bytes.extend_from_slice(&(self.url.len() as u64).to_le_bytes());
        bytes.extend_from_slice(self.url.as_bytes());
        let env = self.window.layout_env();
        bytes.push(u8::from(env.fold.cols >= 2));
        bytes.push(env.fold.posture);
        bytes.push(env.fold.cols);
        bytes.push(env.fold.rows);
        bytes.push(u8::from(env.fold.separating));
        bytes.push(u8::from(env.regions.present));
        bytes.extend_from_slice(&env.display_scale.to_bits().to_le_bytes());
        bytes.extend_from_slice(&env.keyboard_height.to_bits().to_le_bytes());
        bytes.push(u8::from(self.window.rooted) | (u8::from(self.window.back_to_first_tab) << 1));

        let (_visit_map, _ticket_map) = match self.session.as_ref() {
            None => {
                bytes.push(0);
                (BTreeMap::new(), BTreeMap::new())
            }
            Some(session) => {
                bytes.push(1);
                let plan_opts = exact_core_plan::CanonicalPlanOptions {
                    include_raw_epoch_seed: options.include_raw_epoch_seed,
                    omit_first_slot_seed: options.omit_first_slot_seed,
                    omit_cached_resources_seed: options.omit_cached_resources_seed,
                    force_opaque_seed: options.force_opaque_seed,
                    quadratic_rescan_seed: options.quadratic_rescan_seed,
                };
                session.canonical_encode(
                    &self.view.sites.roots,
                    plan_opts,
                    &mut bytes,
                    &mut opaque,
                    &mut boundary_violations,
                    &mut work_items,
                )
            }
        };

        if options.include_raw_epoch_seed {
            bytes.extend_from_slice(&self.view.generation.to_le_bytes());
            bytes.extend_from_slice(&self.next_turn_index().to_le_bytes());
        }

        #[cfg(not(exact_native))]
        let (acked, in_flight, input_stamp) = self.view.scene.canonical_stamp();
        #[cfg(exact_native)]
        let (acked, in_flight, input_stamp) = (false, false, false);

        if in_flight {
            boundary_violations.push("Host.flight");
        }
        if !options.omit_stamp_relation_seed {
            bytes.push(u8::from(acked));
            bytes.push(u8::from(in_flight));
            bytes.push(u8::from(input_stamp));
        }

        bytes.extend_from_slice(&(self.queue.len() as u64).to_le_bytes());
        if !self.queue.is_empty() {
            boundary_violations.push("Ledger.queue");
        }
        bytes.extend_from_slice(&(self.window.intents.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&(self.window.surface_messages.len() as u64).to_le_bytes());

        #[cfg(exact_native)]
        {
            opaque.push("CoreEngine.native");
        }

        let work_bytes = bytes.len();
        CanonicalCore {
            bytes,
            opaque,
            boundary_violations,
            work_items,
            work_bytes,
        }
    }
}
