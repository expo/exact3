//! Closed exhaustive-destructuring canonical state projection for `CoreSession`
//! (LLP 1201 D3, Slice S3).
//!
//! Compiled only under `#[cfg(debug_assertions)]` so release builds ship `0 B`
//! of verification hashing code (P9) with zero extra dependencies or cargo
//! features.

#[cfg(debug_assertions)]
use crate::{
    door::{CapabilityClass, CapabilityRecord, OwnerKind, ScopeId, SessionLifecycle},
    journal::{Limits, TurnRecord},
    layout_seam::LayoutOutput,
    scene_delta::TextNode,
    CoreFault, CoreSession, RefusalCause,
};
#[cfg(debug_assertions)]
use alloc::vec::Vec;

/// Canonical projection of a [`crate::CoreSession`].
///
/// Carries both:
/// - `exact_digest`: full session state including monotonic turn clocks,
///   slot identities, and outcome history (useful for rollback/replay identity).
/// - `semantic_digest`: observable scene, capability, lifecycle, effect, and
///   limit state abstracting away ephemeral `session_id`, monotonic turn
///   counters, and allocator free-list order (used by W9 `Merge::ExactState`
///   merge-yield measurements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalCoreState {
    pub exact_digest: u128,
    pub semantic_digest: u128,
    pub live_nodes: u32,
    pub revision: u64,
    pub ui_generation: u64,
    pub suspended: bool,
    pub pending_effects: usize,
    pub pending_timers: usize,
    pub outcomes_len: usize,
    pub settled_records: usize,
    pub has_last_refusal: bool,
}

#[cfg(debug_assertions)]
pub(crate) fn project(session: &CoreSession) -> CanonicalCoreState {
    // Exhaustive destructuring of `CoreSession` without `..`: adding any field
    // to `CoreSession` fails to compile until it is explicitly hashed or
    // documented as non-semantic scratch/instrumentation state (LLP 1201 D3).
    let CoreSession {
        keyed,
        layout,
        layout_links,
        demand,
        evaluation,
        door,
        arena,
        nodes,
        properties,
        texts,
        scene,
        scratch,
        protocol,
        refusal_end,
        settled_records,
        effects,
        timers,
        limits,
        table,
        text_bindings,
        counters,
        #[cfg(test)]
        seeds,
    } = session;

    // Non-semantic scratch and development telemetry fields explicitly ignored:
    // - `scratch`: per-turn scratch buffer cleared on every turn boundary
    // - `table`, `counters`: development-only instrumentation counters
    // - `evaluation`: ephemeral per-turn demand scratch
    // - `properties`, `texts`, `arena`, `nodes`, `layout`, `layout_links`, `demand`, `keyed`,
    //   `text_bindings`: backing arenas/caches/indexes whose live observable projection is
    //   materialized in `scene.reader`, `door`, `effects`, and `timers` (free-list order and
    //   spare pool capacity are intentionally excluded from canonical identity).
    let _ = (
        keyed,
        layout,
        layout_links,
        demand,
        evaluation,
        arena,
        nodes,
        properties,
        texts,
        scratch,
        table,
        text_bindings,
        counters,
    );
    #[cfg(test)]
    let _ = seeds;

    let mut exact = Hasher128::new(0x1197_0001);
    let mut semantic = Hasher128::new(0x1197_0002);

    // 1. Observable scene tree (ordered live nodes).
    let live_nodes = scene.reader.len();
    exact.u32(live_nodes);
    semantic.u32(live_nodes);
    for idx in 0..live_nodes {
        if let Some(node) = scene.reader.node_at(idx) {
            hash_node(&node, &mut exact, true);
            hash_node(&node, &mut semantic, false);
        }
    }
    exact.u64(scene.reader.epoch());
    exact.u64(scene.splice_base().acknowledged);
    exact.bool(scene.pending.any());
    semantic.bool(scene.pending.any());

    // 2. Completion door (lifecycle, UI generation, live timer count; excludes ephemeral `session_id`).
    let ui_generation = match door.ui_scope() {
        ScopeId::UiGeneration(g) => g,
        ScopeId::Durable { op_id, .. } => op_id,
    };
    let suspended = matches!(door.lifecycle(), SessionLifecycle::Suspended);
    let live_timers = door.live_timers();
    for h in [&mut exact, &mut semantic] {
        h.u64(ui_generation);
        h.bool(suspended);
        h.u32(live_timers);
    }

    // 3. Pending effects and scheduled timers (semantic fields without ephemeral `session_id`).
    for h in [&mut exact, &mut semantic] {
        h.usize(effects.len());
        for &effect in effects {
            h.u64(effect);
        }
        h.usize(timers.len());
        for cap in timers {
            hash_capability(*cap, h, false);
        }
    }

    // 4. Configured session limits.
    hash_limits(*limits, &mut exact);
    hash_limits(*limits, &mut semantic);

    // 5. Protocol clocks, turn outcome log, settlement watermark, and last refusal.
    let (rev, dedup) = protocol.clocks();
    let outcomes = protocol.records();
    exact.u64(rev.0);
    exact.u64(dedup.0);
    exact.usize(outcomes.len());
    for rec in outcomes {
        hash_turn_record(*rec, &mut exact);
    }
    exact.usize(*settled_records);
    exact.usize(*refusal_end);
    let has_last_refusal = *refusal_end > 0;
    semantic.bool(has_last_refusal);
    if let Some(idx) = refusal_end.checked_sub(1) {
        if let Some(rec) = outcomes.get(idx) {
            hash_opt_refusal(rec.refusal, &mut semantic);
        }
    }

    CanonicalCoreState {
        exact_digest: exact.finish(),
        semantic_digest: semantic.finish(),
        live_nodes,
        revision: rev.0,
        ui_generation,
        suspended,
        pending_effects: effects.len(),
        pending_timers: timers.len(),
        outcomes_len: outcomes.len(),
        settled_records: *settled_records,
        has_last_refusal,
    }
}

#[cfg(debug_assertions)]
fn hash_node(node: &TextNode, h: &mut Hasher128, include_slot_id: bool) {
    if include_slot_id {
        h.u32(node.id.slot);
        h.u32(node.id.generation);
    }
    if let Ok(text) = node.text.try_string() {
        h.bytes(text.as_bytes());
    } else {
        h.u8(0xff);
    }
    let mut prop_bytes = Vec::new();
    node.properties.encode(&mut prop_bytes);
    h.bytes(&prop_bytes);
    if let Some(layout) = node.layout {
        h.u8(1);
        hash_layout(layout, h, include_slot_id);
    } else {
        h.u8(0);
    }
}

#[cfg(debug_assertions)]
fn hash_layout(layout: LayoutOutput, h: &mut Hasher128, include_slot_id: bool) {
    h.u8(layout.appearance);
    h.bool(layout.relative);
    if include_slot_id {
        if let Some(parent) = layout.parent {
            h.u8(1);
            h.u32(parent.slot);
            h.u32(parent.generation);
        } else {
            h.u8(0);
        }
    } else {
        h.bool(layout.parent.is_some());
    }
    h.i32(layout.rect.x);
    h.i32(layout.rect.y);
    h.i32(layout.rect.width);
    h.i32(layout.rect.height);
    h.i32(layout.baseline);
    h.u32(layout.color);
    h.i32(layout.font_size);
}

#[cfg(debug_assertions)]
fn hash_capability(cap: CapabilityRecord, h: &mut Hasher128, include_session_id: bool) {
    if include_session_id {
        h.u64(cap.session_id);
        h.u32(cap.ticket_slot);
        h.u32(cap.ticket_gen);
    }
    h.u8(match cap.owner_kind {
        OwnerKind::Ui => 1,
        OwnerKind::Durable => 2,
    });
    match cap.scope_id {
        ScopeId::UiGeneration(g) => {
            h.u8(1);
            h.u64(g);
        }
        ScopeId::Durable {
            session_lineage,
            op_id,
        } => {
            h.u8(2);
            if include_session_id {
                h.u64(session_lineage);
            }
            h.u64(op_id);
        }
    }
    h.u8(match cap.class {
        CapabilityClass::Timer => 1,
        CapabilityClass::Resource => 2,
        CapabilityClass::Subscription => 3,
    });
    match cap.expected_seq {
        Some(seq) => {
            h.u8(1);
            h.u64(seq);
        }
        None => h.u8(0),
    }
}

#[cfg(debug_assertions)]
fn hash_limits(limits: Limits, h: &mut Hasher128) {
    h.u64(limits.clock_ceiling);
    h.u32(limits.query_writes);
    h.usize(limits.outcome_records);
    h.usize(limits.committed_effects);
}

#[cfg(debug_assertions)]
fn hash_turn_record(rec: TurnRecord, h: &mut Hasher128) {
    h.u64(rec.revision.0);
    if let Some(cap) = rec.completion {
        h.u8(1);
        hash_capability(cap, h, false);
    } else {
        h.u8(0);
    }
    hash_opt_refusal(rec.refusal, h);
}

#[cfg(debug_assertions)]
fn hash_opt_refusal(refusal: Option<RefusalCause>, h: &mut Hasher128) {
    match refusal {
        None => h.u8(0),
        Some(RefusalCause::Fault(fault)) => {
            h.u8(1);
            h.u8(fault_code(fault));
        }
    }
}

#[cfg(debug_assertions)]
fn fault_code(fault: CoreFault) -> u8 {
    match fault {
        CoreFault::DivByZero => 1,
        CoreFault::CycleDetected => 2,
        CoreFault::InvalidPhase => 3,
        CoreFault::StepBudgetExceeded => 4,
        CoreFault::DepthBudgetExceeded => 5,
        CoreFault::InvalidOpcode => 6,
        CoreFault::UnsupportedOpcode => 7,
        CoreFault::TypeMismatch => 8,
        CoreFault::StackUnderflow => 9,
        CoreFault::OutOfBounds => 10,
        CoreFault::AllocationRefused => 11,
        CoreFault::ResourceExhausted => 12,
        CoreFault::InvalidPlan => 13,
        CoreFault::MalformedRecord => 14,
        CoreFault::MalformedStyle => 15,
        CoreFault::IntegerOverflow => 16,
        CoreFault::StaleSlot => 17,
        CoreFault::StaleBase => 18,
        CoreFault::BudgetExceeded => 19,
        CoreFault::StaleScope => 20,
        CoreFault::LayoutRefused(_) => 21,
    }
}

/// Deterministic zero-dependency 128-bit dual-lane FNV-1a hasher (`#![no_std]`).
#[cfg(debug_assertions)]
struct Hasher128 {
    lo: u64,
    hi: u64,
}

#[cfg(debug_assertions)]
impl Hasher128 {
    const fn new(domain: u64) -> Self {
        Self {
            lo: 0xcbf2_9ce4_8422_2325 ^ domain,
            hi: 0x8422_2325_cbf2_9ce4 ^ domain.rotate_left(17),
        }
    }

    fn u8(&mut self, b: u8) {
        self.lo ^= u64::from(b);
        self.lo = self.lo.wrapping_mul(0x0000_0100_0000_01b3);
        self.hi ^= u64::from(b).wrapping_add(0x9e);
        self.hi = self.hi.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(7);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn u32(&mut self, v: u32) {
        for b in v.to_le_bytes() {
            self.u8(b);
        }
    }

    fn i32(&mut self, v: i32) {
        for b in v.to_le_bytes() {
            self.u8(b);
        }
    }

    fn u64(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.u8(b);
        }
    }

    fn usize(&mut self, v: usize) {
        self.u64(v as u64);
    }

    fn bytes(&mut self, slice: &[u8]) {
        self.usize(slice.len());
        for &b in slice {
            self.u8(b);
        }
    }

    fn finish(self) -> u128 {
        (u128::from(self.hi) << 64) | u128::from(self.lo)
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use crate::{door::SessionLifecycle, CoreFault, CoreSession};

    #[test]
    fn identical_scenes_under_different_session_ids_match_canonically() {
        let mut a = CoreSession::new(1);
        let mut b = CoreSession::new(99);
        a.turn(|t| {
            let id = t.create_text("hello")?;
            t.set_text(id, "world")
        })
        .expect("turn a");
        b.turn(|t| {
            let id = t.create_text("hello")?;
            t.set_text(id, "world")
        })
        .expect("turn b");

        let ca = a.canonical_state().expect("debug canonical state");
        let cb = b.canonical_state().expect("debug canonical state");
        assert_eq!(ca, cb);
        assert_eq!(ca.live_nodes, 1);

        // Mutating one byte of text changes both exact and semantic digests.
        let b_id = b.reader().node_at(0).unwrap().id;
        b.turn(|t| t.set_text(b_id, "world!")).expect("edit b");
        let cb2 = b.canonical_state().expect("debug canonical state");
        assert_ne!(ca.semantic_digest, cb2.semantic_digest);
        assert_ne!(ca.exact_digest, cb2.exact_digest);

        // Changing lifecycle state changes both digests.
        a.door().set_lifecycle(SessionLifecycle::Suspended);
        let ca_susp = a.canonical_state().expect("debug canonical state");
        assert!(ca_susp.suspended);
        assert_ne!(ca.semantic_digest, ca_susp.semantic_digest);
    }

    #[test]
    fn commuting_edits_merge_on_semantic_digest_while_exact_digest_tracks_revision() {
        let mut direct = CoreSession::new(1);
        direct
            .turn(|t| {
                let _ = t.create_text("ready")?;
                Ok(())
            })
            .expect("direct");

        let mut toggled = CoreSession::new(2);
        let id = toggled
            .turn(|t| t.create_text("ready"))
            .expect("initial create");
        toggled
            .turn(|t| t.set_text(id, "editing"))
            .expect("toggle 1");
        toggled.turn(|t| t.set_text(id, "ready")).expect("toggle 2");

        let c_direct = direct.canonical_state().expect("direct state");
        let c_toggled = toggled.canonical_state().expect("toggled state");

        assert_ne!(c_direct.revision, c_toggled.revision);
        assert_ne!(c_direct.exact_digest, c_toggled.exact_digest);
        assert_eq!(c_direct.semantic_digest, c_toggled.semantic_digest);
    }

    #[test]
    fn failed_turn_rollback_preserves_scene_semantic_state() {
        let mut session = CoreSession::new(7);
        let id = session.turn(|t| t.create_text("stable")).expect("create");
        let before = session.canonical_state().expect("before");

        let _ = session.turn::<()>(|t| {
            t.set_text(id, "mutated-before-fault")?;
            Err(CoreFault::DivByZero)
        });
        let after = session.canonical_state().expect("after");

        // Scene text rolled back cleanly, while refusal status is captured distinctly.
        assert_eq!(
            session
                .reader()
                .node_at(0)
                .unwrap()
                .text
                .try_string()
                .unwrap(),
            "stable"
        );
        assert!(after.has_last_refusal);
        assert_ne!(before.semantic_digest, after.semantic_digest);
    }
}
