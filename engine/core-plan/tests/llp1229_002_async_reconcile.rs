//! W1 verification suite for `LLP 1229.002` S0–S2:
//! - S0(a)–(f): 5-step transport-faithful send/load settlement, L1 fault preserving L0 + firing L2
//!   refresh, gated load reset on `when -> false`, queue promotion exposing `s.ok && s.pending`,
//!   keyed-queue replacement on full queue, `latest` admission-time `sent` args, `A -> B -> A`
//!   `request_gen` fencing, and unified integer `beat_after`.
//! - S1(b)–(e): optimistic-only entity fencing (hold/promote/cancel on err or keyed replace),
//!   `HiddenPaused` held-slot occupancy + deferred re-keyed load dispatch + duplicate ticket reject
//!   + `Retired` drop, Step 3 modal unmount cancelling unsent queued sends before Step 4 promotion,
//!   and isolated nested `on mount:` journal (including synchronous `Opcode::Emit` rollback).
//! - S2(a)–(f): `evaluate_reopen_verdict`, `BlockedByReconcile` on slot-only turn while reading
//!   last committed snapshot, runner-minted `P14` `ReconcileCapability` rejecting wrong-session cap,
//!   `HeldBarrierCompletion` FIFO drain only when BOTH barrier clear AND frame `MountedVisible`
//!   (tested in both release orders), validate-before-`submit_edit` on `before_settlement` refusal,
//!   and post-commit `persist` strictly after `submit_edit` commits.

use exact_core::layout_seam::Constraints;
use exact_core_eval::{CollectionWriteIntent, Trap};
use exact_core_plan::frames::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, Env, FrameArena, FrameId,
    FrameLoadPhase, FrameMutationOutcome, FrameStep, LoadSettlementOutcome, MountSpec, ReadDomain,
    ScopeId, SendAdmission, SendQueueMode,
};
use exact_core_plan::{
    evaluate_reopen_verdict, ActionError, Admitted, CollectionEditDelivery, CollectionPort,
    HeldBarrierCompletion, OriginHead, ReconcileVerdict, ReopenOutcome,
};
use exact_plan::asm::Asm;
use exact_plan::collection_v7::collection_schema_digest;
use exact_plan::numeric::{beat_after_ms, beat_after_phase};
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::{
    ActionsId, ActionsRow, ArgsRange, Code, CollectionAccountPolicy, CollectionAuthority,
    CollectionOrderKind, CollectionPagingKind, CollectionWriteVerb, CollectionWritesRow,
    CollectionsId, CollectionsRow, ComponentDefsId, ComponentEventBindingsRange,
    ComponentEventBindingsRow, EventBindingKind, EventParamMapsRange, FieldsId, FieldsRange,
    FieldsRow, ImportKind, Opcode, ParamsRange, Plan, PlanView, RegionKind, SlotFillsRange,
    SlotsId, SlotsRow, StackMemberKind, StackMembersRange, StackMembersRow, StacksRow, StrId,
    TypeKind, TypesId, TypesRow, Value, ViewKind, ViewRow, WritesRange, WritesRow,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

struct Harness {
    plan: Plan,
    strings: Vec<String>,
}

impl Harness {
    fn new() -> Self {
        let mut plan = Plan::default();
        plan.kernel_schema_digest = 1;
        for (i, kind) in [
            StackMemberKind::SystemUi,
            StackMemberKind::UiSansSerif,
            StackMemberKind::SansSerif,
            StackMemberKind::UiSerif,
            StackMemberKind::Serif,
            StackMemberKind::UiMonospace,
            StackMemberKind::Monospace,
            StackMemberKind::UiRounded,
        ]
        .into_iter()
        .enumerate()
        {
            plan.stack_members
                .push(StackMembersRow { kind, family: None });
            plan.stacks.push(StacksRow {
                members: StackMembersRange {
                    start: i as u32,
                    len: 1,
                },
            });
        }
        Self {
            plan,
            strings: Vec::new(),
        }
    }

    fn str(&mut self, s: &str) -> StrId {
        if let Some(pos) = self.strings.iter().position(|x| x == s) {
            return StrId(pos as u32);
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_owned());
        id
    }

    fn finish(mut self) -> Plan {
        for s in self.strings {
            self.plan.strings.push(s);
        }
        self.plan
    }
}

fn build_async_pic_plan() -> Plan {
    let mut h = Harness::new();
    let int_name = h.str("int");
    let str_name = h.str("string");
    let slot_val_name = h.str("val");
    let parent_slot_name = h.str("parentCount");
    let ok_fault_name = h.str("on_ok_fault");
    let ok_set_name = h.str("on_ok_set");
    let mount_fault_name = h.str("on_mount_fault");
    let parent_inc_name = h.str("parent_inc");

    h.plan.types.push(TypesRow {
        kind: TypeKind::Int,
        elem: None,
        fields: FieldsRange::default(),
        name: int_name,
    });
    h.plan.types.push(TypesRow {
        kind: TypeKind::String,
        elem: None,
        fields: FieldsRange::default(),
        name: str_name,
    });

    // Root def 0:
    // - slot 0 (`parentCount`: int, init 10)
    // - action 0 (`parent_inc`): parentCount = parentCount + 1
    // - component_use 0 -> def 1 (`Modal`) with event_binding 0 -> Action 0 (`parent_inc`)
    let mut root = PicDefArtifact::default();
    let mut a = Asm::new();
    a.int(10);
    let r_init = root.push_code(a);
    let mut a = Asm::new();
    a.load_slot(SlotsId(0))
        .int(1)
        .simple(Opcode::I53Add)
        .store_slot(SlotsId(0));
    let r_inc_body = root.push_code(a);

    root.slots.push(SlotsRow {
        name: parent_slot_name,
        ty: TypesId(0),
        init: r_init,
        late: false,
        persist: false,
        owner: None,
    });
    root.writes.push(WritesRow { slot: SlotsId(0) });
    root.actions.push(ActionsRow {
        name: parent_inc_name,
        params: ParamsRange::default(),
        body: r_inc_body,
        writes: WritesRange { start: 0, len: 1 },
    });
    root.component_event_bindings
        .push(ComponentEventBindingsRow {
            kind: EventBindingKind::Action,
            target_id: 0,
            bound_args: ArgsRange::default(),
            param_map: EventParamMapsRange::default(),
            has_guard: false,
            guard_expr: Code::default(),
        });
    root.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange { start: 0, len: 1 },
        slot_fills: SlotFillsRange::default(),
    });
    root.view.push(ViewRow {
        kind: ViewKind::ComponentUse,
        payload: 0,
        subtree_end: 1,
    });

    // Modal def 1:
    // - slot 0 (`val`: int, init 100)
    // - action 0 (`on_ok_fault`): val = 999; AbortTurn! (tests L1 fault preserving L0 + firing L2)
    // - action 1 (`on_ok_set`): val = 200 (clean L1 handler)
    // - action 2 (`on_mount_fault`): val = 555; Emit(event 0); AbortTurn! (tests nested mount rollback)
    let mut modal = PicDefArtifact::default();
    // Modal def_imports:
    //   0: Str(slot_val_name), 1: Str(ok_fault_name), 2: Str(ok_set_name),
    //   3: Str(mount_fault_name), 4: Type(0 = int)
    modal.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "str:val".into(),
            global_target: slot_val_name.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "str:on_ok_fault".into(),
            global_target: ok_fault_name.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "str:on_ok_set".into(),
            global_target: ok_set_name.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "str:on_mount_fault".into(),
            global_target: mount_fault_name.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "type:int".into(),
            global_target: 0,
        },
    ]);
    modal.canonicalize_imports();
    let mut a = Asm::new();
    a.int(100);
    let m_init = modal.push_code(a);
    let mut a = Asm::new();
    a.int(999).store_slot(SlotsId(0)).abort_turn();
    let m_fault_body = modal.push_code(a);
    let mut a = Asm::new();
    a.int(200).store_slot(SlotsId(0));
    let m_set_body = modal.push_code(a);
    let mut a = Asm::new();
    a.int(555)
        .store_slot(SlotsId(0))
        .emit_event(0, 0)
        .abort_turn();
    let m_mount_fault_body = modal.push_code(a);

    modal.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: m_init,
        late: false,
        persist: false,
        owner: None,
    });
    modal.writes.push(WritesRow { slot: SlotsId(0) });
    // Action 0 is the declared outgoing event (`events_end = 1`), actions 1..=3 are modal handlers.
    let mut unit = Asm::new();
    unit.simple(Opcode::Unit);
    let m_unit = modal.push_code(unit);
    modal.events_end = 1;
    modal.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        body: m_unit,
        writes: WritesRange::default(),
    });
    modal.actions.push(ActionsRow {
        name: StrId(1),
        params: ParamsRange::default(),
        body: m_fault_body,
        writes: WritesRange { start: 0, len: 1 },
    });
    modal.actions.push(ActionsRow {
        name: StrId(2),
        params: ParamsRange::default(),
        body: m_set_body,
        writes: WritesRange { start: 0, len: 1 },
    });
    modal.actions.push(ActionsRow {
        name: StrId(3),
        params: ParamsRange::default(),
        body: m_mount_fault_body,
        writes: WritesRange { start: 0, len: 1 },
    });

    let base = h.finish();
    let linked = link_pic_plan(base, root, vec![modal]).expect("link async PIC plan");
    Plan::decode(&linked.encode()).expect("decode linked async PIC plan")
}

#[test]
fn s0ab_5step_send_l1_fault_preserves_l0_and_fires_refresh_and_load_fault_preserves_fresh() {
    let plan = build_async_pic_plan();
    let mut arena = FrameArena::new(&plan).expect("create arena");
    let modal = arena
        .mount_frame(MountSpec {
            def: DefId(1),
            path: CanonicalFramePath(vec![FrameStep::Use { anchor_id: 1 }]),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId(0),
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .expect("mount modal");

    // S0(a): Send with `refreshes [0]` settles L0 ok, then `on s.ok:` (action 0) traps!
    // MUST preserve `s.ok == true`, `s.failed == false`, `s.faulted == true`, leave confirmed
    // `val == 100` unchanged, AND fire 1 refresh of local resource 0!
    let SendAdmission::Dispatched(op1) = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("payload-1")],
            vec![0],
            SendQueueMode::Exclusive,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected immediate dispatch");
    };
    let settled = arena
        .settle_frame_send_5step(op1, Ok(Value::str("server-saved")), Some(1), None)
        .expect("5-step settle succeeds even on L1 trap");
    assert!(settled.l1_faulted, "L1 fault must be reported");
    assert_eq!(settled.sent_args, vec![Value::str("payload-1")]);
    assert_eq!(
        settled.refreshed_resources,
        vec![0],
        "L2 refresh MUST fire on L0 ok even when L1 handler faults"
    );
    let m_state = arena.frame_mutation_state(modal, 0).expect("mut state");
    assert_eq!(
        m_state.last_outcome,
        FrameMutationOutcome::Ok(Value::str("server-saved")),
        "L0 ok preserved despite L1 fault"
    );
    assert!(m_state.faulted, "s.faulted must be true after L1 trap");
    assert!(!m_state.in_flight);
    let modal_env = Env::new(modal, ScopeId::ROOT, DefId(1));
    assert_eq!(
        arena
            .read_slot(modal_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(100)),
        "L1 fault must roll back confirmed slot writes"
    );

    // S0(b): `on load.ok(v):` fault preserves `load.current == Some(v)`, `load.fresh == true`,
    // `load.faulted == true`, and confirmed slot stays unchanged; then `when -> false` resets
    // gated load to `(Idle, None)` and drops stale replies!
    let gen1 = arena
        .request_frame_load(modal, 0, vec![Value::str("k1")], false)
        .unwrap()
        .expect("dispatched load");
    let out = arena
        .settle_frame_load(modal, 0, gen1, Ok(Value::str("notes-v1")), Some(1))
        .unwrap();
    assert_eq!(out, LoadSettlementOutcome::CommittedL0FaultedL1);
    let r = arena.inspect_frame_resource(modal, 0).expect("res state");
    assert_eq!(r.current, Some(Value::str("notes-v1")));
    assert_eq!(r.phase, FrameLoadPhase::Fresh);
    assert!(r.faulted);
    assert_eq!(
        arena
            .read_slot(modal_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(100))
    );

    let gen2 = arena
        .request_frame_load(modal, 0, vec![Value::str("k2")], true)
        .unwrap()
        .expect("rekeyed load");
    arena.gate_frame_load_false(modal, 0).unwrap();
    let r_idle = arena.inspect_frame_resource(modal, 0).expect("res state");
    assert_eq!(r_idle.phase, FrameLoadPhase::Idle);
    assert_eq!(r_idle.current, None);
    assert_eq!(
        arena
            .settle_frame_load(modal, 0, gen2, Ok(Value::str("late")), Some(2))
            .unwrap(),
        LoadSettlementOutcome::StaleDropped
    );
}

#[test]
fn s0cdf_queue_promotion_keyed_replace_latest_sent_args_aba_fencing_and_beat_after() {
    let plan = build_async_pic_plan();
    let mut arena = FrameArena::new(&plan).expect("create arena");
    let modal = arena
        .mount_frame(MountSpec {
            def: DefId(1),
            path: CanonicalFramePath(vec![FrameStep::Use { anchor_id: 1 }]),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId(0),
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .expect("mount modal");

    // S0(c1): Keyed queue (`cap = 1`): A in flight, B waiting under key "k1".
    // Queue is full for key "k2" (`.at_capacity("k2") == true`), but replacing already-waiting
    // key "k1" remains admitted (`.at_capacity("k1") == false`)!
    let mode = SendQueueMode::Queue {
        cap: 1,
        keyed: true,
    };
    let SendAdmission::Dispatched(op_a) = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("a1")],
            vec![],
            mode,
            Some("k1".into()),
            None,
        )
        .unwrap()
    else {
        panic!("expected A dispatched");
    };
    let SendAdmission::Queued {
        op_id: op_b1,
        replaced: None,
    } = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("b1")],
            vec![],
            mode,
            Some("k1".into()),
            None,
        )
        .unwrap()
    else {
        panic!("expected B1 queued");
    };
    assert!(arena.frame_send_at_capacity(modal, 0, mode, Some("k2")));
    assert!(!arena.frame_send_at_capacity(modal, 0, mode, Some("k1")));
    assert_eq!(
        arena
            .admit_frame_send(
                modal,
                0,
                "save".into(),
                vec![Value::str("other")],
                vec![],
                mode,
                Some("k2".into()),
                None,
            )
            .unwrap(),
        SendAdmission::AtCapacity
    );
    let SendAdmission::Queued {
        op_id: op_b2,
        replaced: Some(rep_id),
    } = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("b2")],
            vec![],
            mode,
            Some("k1".into()),
            None,
        )
        .unwrap()
    else {
        panic!("expected keyed replacement on full queue");
    };
    assert_eq!(rep_id, op_b1);

    // Settling A promotes B2 in the SAME turn -> exposes `s.ok && s.pending` AND exact `sent_args`!
    let res_a = arena
        .settle_frame_send_5step(op_a, Ok(Value::str("a_reply")), Some(2), None)
        .unwrap();
    assert_eq!(res_a.sent_args, vec![Value::str("a1")]);
    assert_eq!(res_a.promoted, Some((op_b2, vec![Value::str("b2")])));
    let ms = arena.frame_mutation_state(modal, 0).unwrap();
    assert_eq!(
        ms.last_outcome,
        FrameMutationOutcome::Ok(Value::str("a_reply"))
    );
    assert!(
        ms.in_flight,
        "promoted B2 keeps s.pending == true alongside s.ok == true"
    );
    let res_b2 = arena
        .settle_frame_send_5step(op_b2, Ok(Value::str("b2_reply")), None, None)
        .unwrap();
    assert_eq!(res_b2.sent_args, vec![Value::str("b2")]);
    assert!(res_b2.promoted.is_none());

    // S0(c2): `latest` delivers exact admission-time `sent_args` (A in flight, B replaced by C).
    let SendAdmission::Dispatched(lat_a) = arena
        .admit_frame_send(
            modal,
            1,
            "sync".into(),
            vec![Value::str("A")],
            vec![],
            SendQueueMode::Latest,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected latest A dispatched");
    };
    let SendAdmission::Queued {
        op_id: lat_b,
        replaced: None,
    } = arena
        .admit_frame_send(
            modal,
            1,
            "sync".into(),
            vec![Value::str("B")],
            vec![],
            SendQueueMode::Latest,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected latest B queued");
    };
    let SendAdmission::Queued {
        op_id: lat_c,
        replaced: Some(rep_b),
    } = arena
        .admit_frame_send(
            modal,
            1,
            "sync".into(),
            vec![Value::str("C")],
            vec![],
            SendQueueMode::Latest,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected latest C coalescing B");
    };
    assert_eq!(rep_b, lat_b);
    let sa = arena
        .settle_frame_send_5step(lat_a, Ok(Value::str("ok-A")), None, None)
        .unwrap();
    assert_eq!(sa.sent_args, vec![Value::str("A")]);
    assert_eq!(sa.promoted, Some((lat_c, vec![Value::str("C")])));
    let sc = arena
        .settle_frame_send_5step(lat_c, Ok(Value::str("ok-C")), None, None)
        .unwrap();
    assert_eq!(sc.sent_args, vec![Value::str("C")]);

    // S0(d): Rapid `A -> B -> A` re-key drops late first-`A` reply via `request_gen`!
    let gen_a1 = arena
        .request_frame_load(modal, 0, vec![Value::str("A")], true)
        .unwrap()
        .unwrap();
    let _gen_b = arena
        .request_frame_load(modal, 0, vec![Value::str("B")], true)
        .unwrap()
        .unwrap();
    let gen_a2 = arena
        .request_frame_load(modal, 0, vec![Value::str("A")], true)
        .unwrap()
        .unwrap();
    assert_eq!(
        arena
            .settle_frame_load(modal, 0, gen_a1, Ok(Value::str("stale-A")), None)
            .unwrap(),
        LoadSettlementOutcome::StaleDropped
    );
    assert_eq!(
        arena
            .settle_frame_load(modal, 0, gen_a2, Ok(Value::str("fresh-A")), None)
            .unwrap(),
        LoadSettlementOutcome::CommittedL0AndL1
    );
    assert_eq!(
        arena.inspect_frame_resource(modal, 0).unwrap().current,
        Some(Value::str("fresh-A"))
    );

    // S0(f): Unified exact integer `beat_after` without breaking fractional `performanceNow()`!
    assert_eq!(beat_after_ms(1000, 500), Some(1500));
    assert_eq!(beat_after_ms(999, 500), Some(1000));
    assert_eq!(beat_after_phase(0.0, 500.0, 1000.0), 1500.0);
    assert_eq!(beat_after_phase(0.3, 500.0, 1000.3), 1500.3);
}

#[test]
fn s1bcde_entity_fencing_hidden_paused_occupancy_step3_unmount_and_on_mount_nested_journal() {
    let plan = build_async_pic_plan();
    let mut arena = FrameArena::new(&plan).expect("create arena");
    let modal = arena
        .mount_frame(MountSpec {
            def: DefId(1),
            path: CanonicalFramePath(vec![FrameStep::Use { anchor_id: 1 }]),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId(0),
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .expect("mount modal");

    // S1(b): Dependent send on an optimistic-only row ID holds behind producer `op_create`
    // and cancels (releasing capacity) on producer `L0 err`, or promotes on producer `L0 ok`!
    let SendAdmission::Dispatched(op_create_fail) = arena
        .admit_frame_send(
            modal,
            0,
            "createNote".into(),
            vec![Value::str("draft-1")],
            vec![],
            SendQueueMode::Exclusive,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected producer dispatched");
    };
    let SendAdmission::Fenced {
        op_id: dep_op_1,
        producer_op,
    } = arena
        .admit_frame_send(
            modal,
            1,
            "starNote".into(),
            vec![Value::str("opt-id-1")],
            vec![],
            SendQueueMode::Exclusive,
            None,
            Some(op_create_fail),
        )
        .unwrap()
    else {
        panic!("expected dependent fenced behind producer");
    };
    assert_eq!(producer_op, op_create_fail);
    let fail_res = arena
        .settle_frame_send_5step(op_create_fail, Err(Value::str("409")), None, None)
        .unwrap();
    assert_eq!(fail_res.cancelled_dependents, vec![dep_op_1]);
    assert!(fail_res.promoted.is_none());
    assert!(
        !arena.frame_send_at_capacity(modal, 1, SendQueueMode::Exclusive, None),
        "cancelled fenced dependent must release capacity"
    );

    // Producer succeeds -> fenced dependent promotes!
    let SendAdmission::Dispatched(op_create_ok) = arena
        .admit_frame_send(
            modal,
            0,
            "createNote".into(),
            vec![Value::str("draft-2")],
            vec![],
            SendQueueMode::Exclusive,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected producer dispatched");
    };
    let SendAdmission::Fenced {
        op_id: dep_op_2, ..
    } = arena
        .admit_frame_send(
            modal,
            1,
            "starNote".into(),
            vec![Value::str("opt-id-2")],
            vec![],
            SendQueueMode::Exclusive,
            None,
            Some(op_create_ok),
        )
        .unwrap()
    else {
        panic!("expected dependent fenced");
    };
    let ok_res = arena
        .settle_frame_send_5step(op_create_ok, Ok(Value::str("real-id-2")), None, None)
        .unwrap();
    assert_eq!(
        ok_res.promoted,
        Some((dep_op_2, vec![Value::str("opt-id-2")]))
    );
    arena
        .settle_frame_send_5step(dep_op_2, Ok(Value::Bool(true)), None, None)
        .unwrap();

    // S1(c): `HiddenPaused` held-slot occupancy (`.at_capacity == true` for held send,
    // deferred re-keyed load dispatch while held L1 occupied, duplicate ticket rejected after resume)!
    let SendAdmission::Dispatched(hidden_op) = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("h1")],
            vec![0],
            SendQueueMode::Exclusive,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("dispatch hidden_op");
    };
    let load_gen = arena
        .request_frame_load(modal, 0, vec![Value::str("init")], false)
        .unwrap()
        .unwrap();
    arena.pause_frame(modal).unwrap();

    // Send settles L0 while HiddenPaused -> holds L1+L2, retains occupied send capacity!
    let held_s = arena
        .settle_frame_send_5step(hidden_op, Ok(Value::str("ok-hidden")), Some(2), None)
        .unwrap();
    assert!(
        held_s.refreshed_resources.is_empty(),
        "L2 refresh held until resume"
    );
    assert!(
        arena.frame_send_at_capacity(modal, 0, SendQueueMode::Exclusive, None),
        "occupied held L1 slot MUST keep .at_capacity true in HiddenPaused"
    );

    // Load settles L0 while HiddenPaused -> holds L1, defers re-keyed args (keeping latest only)!
    assert_eq!(
        arena
            .settle_frame_load(modal, 0, load_gen, Ok(Value::str("cached")), Some(2))
            .unwrap(),
        LoadSettlementOutcome::CommittedL0HeldL1
    );
    assert_eq!(
        arena
            .request_frame_load(modal, 0, vec![Value::str("stale-rekey")], true)
            .unwrap(),
        None,
        "re-key while HiddenPaused held_l1_occupied MUST defer"
    );
    assert_eq!(
        arena
            .request_frame_load(modal, 0, vec![Value::str("latest-rekey")], true)
            .unwrap(),
        None
    );

    // Resume drains held L1+L2 FIFO, releases capacity, and dispatches ONLY latest deferred load args!
    let ran = arena.resume_frame(modal).unwrap();
    assert_eq!(ran, 1);
    let modal_env = Env::new(modal, ScopeId::ROOT, DefId(1));
    let root_env = Env::new(FrameId::ROOT, ScopeId::ROOT, DefId(0));
    assert_eq!(
        arena
            .read_slot(modal_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(200))
    );
    assert!(!arena.frame_send_at_capacity(modal, 0, SendQueueMode::Exclusive, None));
    let deferred = arena
        .drain_deferred_frame_load(modal, 0)
        .unwrap()
        .expect("deferred rekey dispatches on resume");
    assert_eq!(deferred.1, vec![Value::str("latest-rekey")]);
    // Duplicate replay of already-consumed transport ticket after resume is rejected!
    assert_eq!(
        arena.settle_frame_send_5step(hidden_op, Ok(Value::str("dup")), Some(2), None),
        Err(Trap::Malformed { pc: 0 })
    );

    // S1(e): Faulting `on mount:` (including synchronous `Opcode::Emit` into parent!) rolls back
    // BOTH child write (`val = 555`) AND parent emitted write (`parentCount = 11`) without
    // corrupting parent state (`parentCount == 10`, `val == 200`)!
    assert_eq!(
        arena
            .read_slot(root_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(10))
    );
    let mount_err = arena.run_on_mount_hook(modal, 3, &[]);
    assert!(matches!(mount_err, Err(Trap::TurnAborted { .. })));
    assert_eq!(
        arena
            .read_slot(modal_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(200)),
        "faulting on mount must roll back child writes"
    );
    assert_eq!(
        arena
            .read_slot(root_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .ok(),
        Some(Value::Int(10)),
        "faulting on mount must roll back parent writes made via Opcode::Emit"
    );

    // S1(d): Step 3 modal unmount cancels unsent queued sends BEFORE Step 4 promotion!
    let q_mode = SendQueueMode::Queue {
        cap: 2,
        keyed: false,
    };
    let SendAdmission::Dispatched(m_in_flight) = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("m1")],
            vec![0],
            q_mode,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("dispatch m1");
    };
    let SendAdmission::Queued { .. } = arena
        .admit_frame_send(
            modal,
            0,
            "save".into(),
            vec![Value::str("m2")],
            vec![0],
            q_mode,
            None,
            None,
        )
        .unwrap()
    else {
        panic!("queue m2");
    };
    let unmount_res = arena
        .settle_frame_send_5step(m_in_flight, Ok(Value::str("done")), None, Some(modal))
        .unwrap();
    assert!(
        unmount_res.promoted.is_none(),
        "Step 3 unmount MUST cancel unsent queued sends before Step 4 promotion"
    );
    assert!(
        unmount_res.refreshed_resources.is_empty(),
        "Retired modal MUST skip L2 refreshes"
    );
    assert_eq!(arena.frame_lifecycle(modal), None);
}

fn build_origin_collection_session_plan() -> Plan {
    let mut plan = contract::compile(
        r#"component App
  state count = 0
  state draft = "hello"
  action add_note
    count = count + 1
    draft = ""
  action bump_only
    count = count + 10
  view
    column
      text `${count}/${draft}`
"#,
    )
    .expect("compile origin session fixture");
    // Mark `draft` (slot 1) as `persist = true`.
    plan.slots[1].persist = true;

    let intern = |plan: &mut Plan, s: &str| {
        let existing = plan.strings.iter().position(|x| x == s);
        if let Some(i) = existing {
            StrId(i as u32)
        } else {
            let id = StrId(plan.strings.len() as u32);
            plan.strings.push(s.to_owned());
            id
        }
    };
    let str_ty = TypesId(
        plan.types
            .iter()
            .position(|t| t.kind == TypeKind::String)
            .expect("string type") as u32,
    );
    let id_name = intern(&mut plan, "id");
    let title_name = intern(&mut plan, "title");
    let row_name = intern(&mut plan, "Note");
    let draft_name = intern(&mut plan, "#collection-add");
    let col_name = intern(&mut plan, "notes");
    let hello_str = intern(&mut plan, "hello");
    let empty_str = intern(&mut plan, "");

    let field_start = plan.fields.len() as u32;
    plan.fields.push(FieldsRow {
        name: id_name,
        ty: str_ty,
    });
    plan.fields.push(FieldsRow {
        name: title_name,
        ty: str_ty,
    });
    let row_ty = TypesId(plan.types.len() as u32);
    plan.types.push(TypesRow {
        kind: TypeKind::Record,
        elem: None,
        fields: FieldsRange {
            start: field_start,
            len: 2,
        },
        name: row_name,
    });
    let draft_field_start = plan.fields.len() as u32;
    plan.fields.push(FieldsRow {
        name: title_name,
        ty: str_ty,
    });
    let draft_ty = TypesId(plan.types.len() as u32);
    plan.types.push(TypesRow {
        kind: TypeKind::Record,
        elem: None,
        fields: FieldsRange {
            start: draft_field_start,
            len: 1,
        },
        name: draft_name,
    });

    // Add a CollectionEach region anchored on node 0.
    let mut pool: Vec<u8> = plan.code.to_vec();
    let unit_off = pool.len() as u32;
    let mut u = Asm::new();
    u.simple(Opcode::Unit);
    let unit_bytes = u.finish();
    pool.extend_from_slice(&unit_bytes);
    let unit_code = Code {
        offset: unit_off,
        len: unit_bytes.len() as u32,
    };

    let region_id = exact_plan::RegionsId(plan.regions.len() as u32);
    let arm_id = exact_plan::ArmsId(plan.arms.len() as u32);
    plan.arms.push(exact_plan::ArmsRow { region: region_id });
    let view = PlanView::new(&plan);
    let node_sites: Vec<_> = (0..plan.nodes.len())
        .map(|i| {
            let id = exact_plan::NodesId(i as u32);
            exact_plan::SitePlacement {
                parent: view.node_parent(id),
                arm: view.node_arm(id),
                order: view.node_order(id),
            }
        })
        .collect();
    let mut region_sites: Vec<_> = (0..plan.regions.len())
        .map(|i| {
            let id = exact_plan::RegionsId(i as u32);
            (
                exact_plan::SitePlacement {
                    parent: view.region_parent(id),
                    arm: view.region_arm(id),
                    order: view.region_order(id),
                },
                view.region_arms(id).to_vec(),
            )
        })
        .collect();
    plan.regions.push(exact_plan::RegionsRow {
        kind: RegionKind::CollectionEach,
        subject: unit_code,
        key: unit_code,
    });
    region_sites.push((
        exact_plan::SitePlacement {
            parent: Some(exact_plan::NodesId(0)),
            arm: None,
            order: 99,
        },
        vec![arm_id],
    ));
    plan.view = exact_plan::Rows::from(exact_plan::build_view_from_upward(
        &node_sites,
        &region_sites,
        &[],
    ));

    let key_field = FieldsId(field_start);
    let digest = collection_schema_digest(&plan.app_id, "notes", &plan, row_ty, key_field, &[]);
    plan.collections.push(CollectionsRow {
        name: col_name,
        authority: CollectionAuthority::Origin,
        row_type: row_ty,
        key_field,
        order_kind: CollectionOrderKind::KeyAsc,
        order_field: None,
        region: region_id,
        pitch: 48.0,
        entities: Default::default(),
        schema_digest: digest,
        served_fetch: None,
        second_key: None,
        field_pointers: Default::default(),
        account_policy: CollectionAccountPolicy::None,
        paging_kind: CollectionPagingKind::None,
        paging_cursor_pointer: None,
        paging_query_param: None,
        paging_max_pages: 0,
    });
    plan.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        verb: CollectionWriteVerb::Add,
        site_group: 0,
        arg_type: draft_ty,
        set_fields: Default::default(),
    });

    // Action 0 (`add_note`): CollectionWrite(0) + count = count + 1 + persist draft = ""
    let mut add_asm = Asm::new();
    add_asm
        .str(hello_str)
        .record(draft_ty)
        .collection_write(0)
        .simple(Opcode::Pop)
        .load_slot(SlotsId(0))
        .number(1.0)
        .simple(Opcode::Add)
        .store_slot(SlotsId(0))
        .str(empty_str)
        .store_slot(SlotsId(1));
    let add_bytes = add_asm.finish();
    let add_off = pool.len() as u32;
    pool.extend_from_slice(&add_bytes);
    plan.actions[0].body = Code {
        offset: add_off,
        len: add_bytes.len() as u32,
    };

    plan.code = pool.into();
    Plan::decode(&plan.encode()).expect("round-trip origin session plan")
}

#[test]
fn s2abde_reconcile_barrier_verdicts_p14_capability_validate_before_submit_and_post_commit_persist()
{
    // S2(a1): `evaluate_reopen_verdict` keeps barrier active on every unresolved reopen state!
    let h = OriginHead {
        seq: 7,
        last_op: 100,
    };
    assert_eq!(
        evaluate_reopen_verdict(h, 101, ReopenOutcome::RecoveryRequired),
        None
    );
    assert_eq!(
        evaluate_reopen_verdict(h, 101, ReopenOutcome::Timeout),
        None
    );
    assert_eq!(
        evaluate_reopen_verdict(h, 101, ReopenOutcome::IoError),
        None
    );
    assert_eq!(
        evaluate_reopen_verdict(
            h,
            101,
            ReopenOutcome::Confirmed {
                head: OriginHead {
                    seq: 8,
                    last_op: 101,
                },
                empty_strict_batch_ok: false,
            },
        ),
        None,
        "unconfirmed flush must keep ReconcileBarrier active"
    );
    assert_eq!(
        evaluate_reopen_verdict(
            h,
            101,
            ReopenOutcome::Confirmed {
                head: OriginHead {
                    seq: 9,
                    last_op: 101,
                },
                empty_strict_batch_ok: true,
            },
        ),
        None,
        "unexpected seq != H.seq + 1 must keep ReconcileBarrier active"
    );
    assert_eq!(
        evaluate_reopen_verdict(
            h,
            101,
            ReopenOutcome::Confirmed {
                head: OriginHead {
                    seq: 8,
                    last_op: 999,
                },
                empty_strict_batch_ok: true,
            },
        ),
        None,
        "mismatched last_op must keep ReconcileBarrier active"
    );
    assert_eq!(
        evaluate_reopen_verdict(
            h,
            101,
            ReopenOutcome::Confirmed {
                head: OriginHead {
                    seq: 8,
                    last_op: 101,
                },
                empty_strict_batch_ok: true,
            },
        ),
        Some(ReconcileVerdict::Applied)
    );
    assert!(matches!(
        evaluate_reopen_verdict(
            h,
            101,
            ReopenOutcome::Confirmed {
                head: h,
                empty_strict_batch_ok: true,
            },
        ),
        Some(ReconcileVerdict::Unapplied { .. })
    ));

    #[derive(Default)]
    struct TracePort {
        deliveries: VecDeque<CollectionEditDelivery>,
        events: Vec<String>,
        submitted: Vec<u64>,
        rolled_back: Vec<u64>,
        persist_applied: Vec<(SlotsId, Value)>,
        draw_seq: u8,
    }
    impl CollectionPort for TracePort {
        fn next_add_key(&mut self, _turn_id: u64, _site_group: u16, _draw_order: u16) -> [u8; 16] {
            self.draw_seq += 1;
            self.events.push(format!("draw:{}", self.draw_seq));
            [self.draw_seq; 16]
        }
        fn rollback_draws(&mut self, turn_id: u64) {
            self.events.push(format!("rollback:{turn_id}"));
            self.rolled_back.push(turn_id);
        }
        fn status(&self, _packed: u16) -> Value {
            Value::Bool(false)
        }
        fn submit_edit(
            &mut self,
            turn_id: u64,
            _collection: u32,
            _intents: &[CollectionWriteIntent],
        ) -> CollectionEditDelivery {
            self.events.push(format!("submit:{turn_id}"));
            self.submitted.push(turn_id);
            self.deliveries
                .pop_front()
                .unwrap_or(CollectionEditDelivery::Committed)
        }
        fn commit_concluded(&mut self, refused: bool) {
            self.events.push(format!("concluded:{refused}"));
        }
        fn apply_post_commit_persist(&mut self, writes: &[(SlotsId, Value)]) {
            self.events.push("apply_post_commit_persist".into());
            self.persist_applied.extend_from_slice(writes);
        }
    }

    let plan = build_origin_collection_session_plan();
    let links = exact_core_link::dynamic(exact_kernel::style::metrics::Column::Web);
    let admitted =
        Admitted::<false, { u32::MAX }>::new(&plan, links).expect("admit origin session plan");
    let space = Constraints::from_points(800., 600.).expect("valid constraints");

    // S2(d): Fallible `CoreSession`/settlement refusal rolls back draws BEFORE `submit_edit`!
    let port_d = Rc::new(RefCell::new(TracePort::default()));
    let mut sess_d = admitted.boot(1, space, "/", 0.).expect("boot sess_d");
    sess_d.set_collection_port(Some(port_d.clone()));
    sess_d.limits().clock_ceiling = 0;
    let err_d = sess_d.action(ActionsId(0), &[]);
    assert!(err_d.is_err());
    assert!(
        port_d.borrow().submitted.is_empty(),
        "settlement/core refusal MUST roll back draws before calling submit_edit"
    );
    assert_eq!(port_d.borrow().rolled_back.len(), 1);
    assert!(port_d.borrow().persist_applied.is_empty());

    // S2(e): Same-turn `CollectionWrite(Add)` + `persist draft = ""` applies `persist` strictly AFTER `submit_edit` commits!
    let port_e = Rc::new(RefCell::new(TracePort {
        deliveries: VecDeque::from([CollectionEditDelivery::Committed]),
        ..TracePort::default()
    }));
    let mut sess_e = admitted.boot(2, space, "/", 0.).expect("boot sess_e");
    sess_e.set_collection_port(Some(port_e.clone()));
    sess_e.action(ActionsId(0), &[]).unwrap();
    let evs = &port_e.borrow().events;
    let submit_idx = evs
        .iter()
        .position(|e| e.starts_with("submit:"))
        .expect("submit called");
    let persist_idx = evs
        .iter()
        .position(|e| e == "apply_post_commit_persist")
        .expect("post-commit persist called");
    assert!(
        persist_idx > submit_idx,
        "persist writes must apply strictly AFTER submit_edit commits: {evs:?}"
    );
    assert_eq!(
        port_e.borrow().persist_applied,
        vec![(SlotsId(1), Value::str(""))]
    );

    // S2(a2): ReconcileBarrier blocks slot-only turns with `BlockedByReconcile`, serves reads
    // from last committed snapshot, refuses wrong-session P14 cap, and drains held completions
    // ONLY when BOTH barrier is clear AND owning frame is `MountedVisible` (BOTH release orders!).
    let port_a = Rc::new(RefCell::new(TracePort {
        deliveries: VecDeque::from([
            CollectionEditDelivery::Reconcile { op: 501 },
            CollectionEditDelivery::Reconcile { op: 502 },
        ]),
        ..TracePort::default()
    }));
    let mut sess_a = admitted.boot(3, space, "/", 0.).expect("boot sess_a");
    sess_a.set_collection_port(Some(port_a.clone()));

    // Enter ReconcileBarrier (op 501).
    sess_a.action(ActionsId(0), &[]).unwrap();
    assert!(sess_a.is_reconcile_barrier_active());
    assert_eq!(
        sess_a.slot(SlotsId(0)),
        Some(&Value::Number(0.0)),
        "reads serve from last committed snapshot during ReconcileBarrier"
    );
    // Slot-only turn (`bump_only`) is blocked with `BlockedByReconcile`!
    assert!(matches!(
        sess_a.action(ActionsId(1), &[]),
        Err(ActionError::BlockedByReconcile)
    ));

    // Wrong-session P14 capability is refused WITHOUT clearing `sess_a`'s barrier!
    let port_other = Rc::new(RefCell::new(TracePort {
        deliveries: VecDeque::from([CollectionEditDelivery::Reconcile { op: 501 }]),
        ..TracePort::default()
    }));
    let mut sess_other = admitted.boot(4, space, "/", 0.).expect("boot sess_other");
    sess_other.set_collection_port(Some(port_other));
    sess_other.action(ActionsId(0), &[]).unwrap();
    let wrong_cap = sess_other.take_reconcile_capability().unwrap();
    assert!(sess_a
        .deliver_reconcile(wrong_cap, ReconcileVerdict::Applied)
        .is_err());
    assert!(
        sess_a.is_reconcile_barrier_active(),
        "wrong-session P14 capability must not clear barrier"
    );

    // Release order 1: enqueue held completion for hidden frame -> barrier clears FIRST ->
    // stays held (0 drained) while hidden -> frame becomes `MountedVisible` -> drains FIFO!
    assert!(sess_a.enqueue_barrier_completion(HeldBarrierCompletion {
        owner_frame: FrameId(1),
        action: ActionsId(1),
        args: vec![],
    }));
    let cap501 = sess_a.take_reconcile_capability().unwrap();
    sess_a
        .deliver_reconcile(cap501, ReconcileVerdict::Applied)
        .unwrap();
    assert!(!sess_a.is_reconcile_barrier_active());
    assert_eq!(sess_a.slot(SlotsId(0)), Some(&Value::Number(1.0)));
    assert_eq!(
        sess_a
            .drain_barrier_completions_for_visible(|_| false)
            .unwrap(),
        0,
        "release order 1: hidden frame stays held even after barrier clears"
    );
    assert_eq!(
        sess_a
            .drain_barrier_completions_for_visible(|f| f == FrameId(1))
            .unwrap(),
        1,
        "release order 1: drains FIFO once frame becomes MountedVisible"
    );
    assert_eq!(sess_a.slot(SlotsId(0)), Some(&Value::Number(11.0)));

    // Release order 2: enter ReconcileBarrier (op 502) -> enqueue held completion for ALREADY
    // `MountedVisible` frame -> stays held (0 drained) while barrier active -> barrier clears -> drains!
    sess_a.action(ActionsId(0), &[]).unwrap();
    assert!(sess_a.is_reconcile_barrier_active());
    assert!(sess_a.enqueue_barrier_completion(HeldBarrierCompletion {
        owner_frame: FrameId(2),
        action: ActionsId(1),
        args: vec![],
    }));
    assert_eq!(
        sess_a
            .drain_barrier_completions_for_visible(|_| true)
            .unwrap(),
        0,
        "release order 2: visible frame stays held while barrier is active"
    );
    let cap502 = sess_a.take_reconcile_capability().unwrap();
    sess_a
        .deliver_reconcile(cap502, ReconcileVerdict::Applied)
        .unwrap();
    assert_eq!(
        sess_a
            .drain_barrier_completions_for_visible(|f| f == FrameId(2))
            .unwrap(),
        1,
        "release order 2: drains FIFO once barrier clears"
    );
    // Count: 11 + 1 (op 502) + 10 (drained completion) = 22!
    assert_eq!(sess_a.slot(SlotsId(0)), Some(&Value::Number(22.0)));
}
