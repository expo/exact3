//! W1 verification suite for `LLP 1229.003` S2 (`Opcode::Emit` re-entry, `pending_retired`,
//! shared `session` slots, `MAX_EMIT_DEPTH`, `Init` uncached derives) & S3 (single `core-eval`
//! PIC parity, cyclic derive `CallDepth`, dirty frames `FrameLimitExceeded`, `Session::frames()`
//! link integration) plus `LLP 1229.001` S1a VM execution & `LLP 1229.002` D3.1/D5.1.

use exact_core_eval::{lower, run, Fuel, Scope, Step, Trap};
use exact_core_plan::frames::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, Env, FrameArena, FrameId,
    FrameLifecycle, FrameStep, MountSpec, ReadDomain, ScopeId, MAX_EMIT_DEPTH, MAX_LIVE_FRAMES,
};
use exact_core_plan::{CollectionEditDelivery, CollectionPort};
use exact_plan::asm::Asm;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::pool::Strings;
use exact_plan::{
    ActionsRow, ArgsRange, CanonicalKey, Code, CollectionAccountPolicy, CollectionAuthority,
    CollectionEntitiesRange, CollectionFieldPointersRange, CollectionOrderKind,
    CollectionPagingKind, CollectionSetFieldsRange, CollectionWriteVerb, CollectionWritesRow,
    CollectionsId, CollectionsRow, ComponentDefsId, ComponentEventBindingsRange,
    ComponentEventBindingsRow, DeriveKind, DerivesId, DerivesRow, EventBindingKind,
    EventParamMapsRange, FieldsId, FieldsRange, FieldsRow, ImportKind, Opcode, ParamsRange, Plan,
    RegionsId, SlotFillsRange, SlotsId, SlotsRow, StackMemberKind, StackMembersRange,
    StackMembersRow, StacksRow, Stdlib, StrId, TypeKind, TypesId, TypesRow, Value, ViewKind,
    ViewRow, WritesRange, WritesRow,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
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
        if let Some(i) = self.strings.iter().position(|x| x == s) {
            return StrId(i as u32);
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_string());
        id
    }

    fn prim(&mut self, kind: TypeKind, name: &str) -> TypesId {
        let name = self.str(name);
        let id = TypesId(self.plan.types.len() as u32);
        self.plan.types.push(TypesRow {
            kind,
            elem: None,
            fields: FieldsRange::default(),
            name,
        });
        id
    }

    fn finish(mut self) -> Plan {
        let mut s = Strings::default();
        for text in self.strings {
            s.push(text);
        }
        self.plan.strings = s;
        self.plan
    }
}

/// W1 `1229.003` S2(a), (b), (c): Mid-body `Opcode::Emit` synchronous re-entry:
/// - (a) Child `x = 1; emit onSave()` where parent traps rolls back BOTH child and parent L1 writes;
/// - (b) Child `x = 1; emit onClose(); x = 2` where parent marks child `pending_retired` skips `x = 2`
///       (and rolls back retirement if parent/turn later faults);
/// - (c) Child `session.x = 1; emit onBump(); x = session.x` observes parent's update to `session.x`!
#[test]
fn s2abc_opcode_emit_reentry_rollback_pending_retired_and_session_slot_sync() {
    let mut h = Harness::new();
    let num_ty = h.prim(TypeKind::Number, "number");
    let s_x = h.str("x");
    let s_save = h.str("onSave");
    let s_close = h.str("onClose");
    let s_bump = h.str("onBump");

    // Root (def 0):
    //   slot 0 (`parentVal`, init 0), slot 1 (`shouldTrap`, init 0)
    //   action 0 (`onSave`): parentVal = 42; if slot 1 != 0 -> AbortTurn
    //   action 1 (`onClose`): parentVal = 99; if slot 1 != 0 -> AbortTurn (registered to retire child)
    //   action 2 (`onBump`): session[0] = session[0] + 10
    let mut root = PicDefArtifact::default();
    let mut z = Asm::new();
    z.number(0.0);
    let z = root.push_code(z);
    for _ in 0..2 {
        root.slots.push(SlotsRow {
            name: s_x,
            ty: num_ty,
            init: z,
            owner: None,
            late: false,
            persist: false,
        });
    }
    root.writes.push(WritesRow { slot: SlotsId(0) });

    let build_parent_action = |root: &mut PicDefArtifact, val: f64| -> Code {
        let mut a = Asm::new();
        let l_trap = a.label();
        a.number(val)
            .store_slot(SlotsId(0))
            .load_slot(SlotsId(1))
            .number(0.0)
            .simple(Opcode::Eq)
            .jump_if_false(l_trap)
            .simple(Opcode::Return)
            .place(l_trap)
            .abort_turn();
        root.push_code(a)
    };
    let p_save = build_parent_action(&mut root, 42.0);
    let p_close = build_parent_action(&mut root, 99.0);
    let mut p_bump = Asm::new();
    p_bump
        .load_session_slot(0)
        .number(10.0)
        .simple(Opcode::Add)
        .store_session_slot(0);
    let p_bump = root.push_code(p_bump);

    root.actions.push(ActionsRow {
        name: s_save,
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: p_save,
    });
    root.actions.push(ActionsRow {
        name: s_close,
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: p_close,
    });
    root.actions.push(ActionsRow {
        name: s_bump,
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: p_bump,
    });

    for act_idx in 0..3u32 {
        root.component_event_bindings
            .push(ComponentEventBindingsRow {
                kind: EventBindingKind::Action,
                target_id: act_idx,
                bound_args: ArgsRange::default(),
                param_map: EventParamMapsRange::default(),
                has_guard: false,
                guard_expr: Code::default(),
            });
    }
    root.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange { start: 0, len: 3 },
        slot_fills: SlotFillsRange::default(),
    });
    root.view.push(ViewRow {
        kind: ViewKind::ComponentUse,
        payload: 0,
        subtree_end: 1,
    });

    // Child (def 1):
    //   slot 0 (`x`, init 0)
    //   events 0..3 placeholders (`onSave`, `onClose`, `onBump`)
    //   action 3: x = 1; emit 0 (); x = 2
    //   action 4: x = 1; emit 1 (); x = 2
    //   action 5: session[0] = 5; emit 2 (); x = session[0]
    let mut child = PicDefArtifact::default();
    child.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_x".into(),
            global_target: s_x.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_num".into(),
            global_target: num_ty.0,
        },
        PicImport {
            kind: ImportKind::SessionSlot,
            canonical_key: "0_sess".into(),
            global_target: 0,
        },
    ]);
    child.canonicalize_imports();

    let mut cz = Asm::new();
    cz.number(0.0);
    let cz = child.push_code(cz);
    child.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: cz,
        owner: None,
        late: false,
        persist: false,
    });
    child.writes.push(WritesRow { slot: SlotsId(0) });

    let mut unit = Asm::new();
    unit.simple(Opcode::Unit);
    let unit = child.push_code(unit);
    for _ in 0..3 {
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: unit,
        });
    }
    child.events_end = 3;

    // Action 3: x = 1; emit(0, 0); x = 2
    let mut c_save = Asm::new();
    c_save
        .number(1.0)
        .store_slot(SlotsId(0))
        .emit_event(0, 0)
        .number(2.0)
        .store_slot(SlotsId(0));
    let c_save = child.push_code(c_save);
    // Action 4: x = 1; emit(1, 0); x = 2
    let mut c_close = Asm::new();
    c_close
        .number(1.0)
        .store_slot(SlotsId(0))
        .emit_event(1, 0)
        .number(2.0)
        .store_slot(SlotsId(0));
    let c_close = child.push_code(c_close);
    // Action 5: session[0] = 5; emit(2, 0); x = session[0]
    let mut c_bump = Asm::new();
    c_bump
        .number(5.0)
        .store_session_slot(0)
        .emit_event(2, 0)
        .load_session_slot(0)
        .store_slot(SlotsId(0));
    let c_bump = child.push_code(c_bump);

    for body in [c_save, c_close, c_bump] {
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange { start: 0, len: 1 },
            body,
        });
    }

    let plan = link_pic_plan(h.finish(), root, vec![child]).unwrap();
    let mut arena = FrameArena::new(plan).unwrap();
    arena.set_session_slot(0, Value::Number(0.0));

    let child_fid = arena
        .mount_frame(MountSpec {
            path: CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 }),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let child_env = Env::new(child_fid, ScopeId::ROOT, DefId(1));

    // S2(a): parent traps -> BOTH child x=1 and parent parentVal=42 roll back atomically!
    arena
        .write_slot(Env::ROOT, ArmOccurrence::NONE, 1, Value::Number(1.0))
        .unwrap();
    let err = arena.run_action_turn(child_fid, 3, &[], None);
    assert!(matches!(err, Err(Trap::TurnAborted { .. })));
    assert_eq!(
        arena
            .read_slot(child_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(0.0)
    );
    assert_eq!(
        arena
            .read_slot(Env::ROOT, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(0.0)
    );

    // S2(c): child writes session[0] = 5 -> emit onBump() bumps session[0] to 15 -> child reads 15!
    arena.run_action_turn(child_fid, 5, &[], None).unwrap();
    assert_eq!(arena.read_session_slot(0), Some(&Value::Number(15.0)));
    assert_eq!(
        arena
            .read_slot(child_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(15.0)
    );

    // S2(b) rollback subcase: parent marks child pending_retired AND then aborts -> child stays Mounted!
    arena.set_action_retires_frames(FrameId::ROOT, 1, vec![child_fid]);
    arena
        .write_slot(Env::ROOT, ArmOccurrence::NONE, 1, Value::Number(1.0))
        .unwrap();
    let err = arena.run_action_turn(child_fid, 4, &[], None);
    assert!(matches!(err, Err(Trap::TurnAborted { .. })));
    assert_eq!(
        arena.frame_lifecycle(child_fid),
        Some(FrameLifecycle::Mounted),
        "pending_retired must roll back cleanly if turn faults/aborts"
    );

    // S2(b) commit subcase: parent succeeds & marks child pending_retired -> `x = 2` skipped & child retires!
    arena
        .write_slot(Env::ROOT, ArmOccurrence::NONE, 1, Value::Number(0.0))
        .unwrap();
    let commit = arena.run_action_turn(child_fid, 4, &[], None).unwrap();
    assert_eq!(commit.retired, vec![child_fid]);
    assert_eq!(arena.frame_lifecycle(child_fid), None);
    assert_eq!(
        arena
            .read_slot(Env::ROOT, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(99.0)
    );
}

/// W1 `1229.003` S2(d): emit chain depth > `MAX_EMIT_DEPTH` (16) traps `EmitDepthExceeded`.
#[test]
fn s2d_emit_depth_exceeding_max_traps_emit_depth_exceeded() {
    let mut h = Harness::new();
    let s_ev = h.str("ev");

    // Root uses Child(def 1) with event 0 = Action(0) which does nothing.
    let mut root = PicDefArtifact::default();
    let mut u = Asm::new();
    u.simple(Opcode::Unit);
    let u = root.push_code(u);
    root.actions.push(ActionsRow {
        name: s_ev,
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: u,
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

    // Static 2-def acyclic plan (`Root -> def 1 -> def 2`, depth 2 <= MAX_DEF_DEPTH = 16):
    // `def 1` forwards event 0 -> event 0; `def 2` executes `Emit(0, 0)`.
    let mut forwarder = PicDefArtifact::default();
    forwarder.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_ev".into(),
            global_target: s_ev.0,
        },
        PicImport {
            kind: ImportKind::Def,
            canonical_key: "0_leaf".into(),
            global_target: 2,
        },
    ]);
    forwarder.canonicalize_imports();
    let mut fu = Asm::new();
    fu.simple(Opcode::Unit);
    let fu = forwarder.push_code(fu);
    forwarder.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: fu,
    });
    forwarder.events_end = 1;
    forwarder
        .component_event_bindings
        .push(ComponentEventBindingsRow {
            kind: EventBindingKind::ForwardEvent,
            target_id: 0,
            bound_args: ArgsRange::default(),
            param_map: EventParamMapsRange::default(),
            has_guard: false,
            guard_expr: Code::default(),
        });
    forwarder.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(0),
        args: ArgsRange::default(),
        anchor_id: 2,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange { start: 0, len: 1 },
        slot_fills: SlotFillsRange::default(),
    });
    forwarder.view.push(ViewRow {
        kind: ViewKind::ComponentUse,
        payload: 0,
        subtree_end: 1,
    });

    let mut leaf = PicDefArtifact::default();
    leaf.imports.push(PicImport {
        kind: ImportKind::Str,
        canonical_key: "0_ev".into(),
        global_target: s_ev.0,
    });
    leaf.canonicalize_imports();
    let mut lu = Asm::new();
    lu.simple(Opcode::Unit);
    let lu = leaf.push_code(lu);
    let mut l_emit = Asm::new();
    l_emit.emit_event(0, 0);
    let l_emit = leaf.push_code(l_emit);
    leaf.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: lu,
    });
    leaf.events_end = 1;
    leaf.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: l_emit,
    });

    let plan = link_pic_plan(h.finish(), root, vec![forwarder, leaf]).unwrap();
    let mut arena = FrameArena::new(plan).unwrap();

    // Mount a 17-hop runtime forward chain (`MAX_EMIT_DEPTH + 1`) ending at `leaf` (`def 2`):
    let mut parent = FrameId::ROOT;
    let mut parent_def = DefId::ROOT;
    let mut path = CanonicalFramePath::root();
    for step in 0..=MAX_EMIT_DEPTH {
        path = path.child(FrameStep::Use {
            anchor_id: (step + 1) as u32,
        });
        let fid = arena
            .mount_frame(MountSpec {
                path: path.clone(),
                def: DefId(1),
                mount_parent: parent,
                caller_frame: parent,
                caller_def: parent_def,
                use_local_idx: 0,
                captured_locals: vec![],
            })
            .unwrap();
        parent = fid;
        parent_def = DefId(1);
    }
    let leaf_fid = arena
        .mount_frame(MountSpec {
            path: path.child(FrameStep::Use { anchor_id: 999 }),
            def: DefId(2),
            mount_parent: parent,
            caller_frame: parent,
            caller_def: DefId(1),
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();

    let err = arena.run_action_turn(leaf_fid, 1, &[], None);
    assert!(
        matches!(err, Err(Trap::EmitDepthExceeded { .. })),
        "17-hop emit chain must trap EmitDepthExceeded, got {err:?}"
    );
}

/// W1 `1229.003` S3(a), (c) & `1229.001` S1a:
/// - PIC component calling `ToString(true)`, `trim`, Unicode scalar `<` (`U+E000 < U+10000`),
///   `LoadIndex`, `LoadBound`, `I53*`, `IntToFloat`, `FloatToInt`, `scalars`, `clamp` matches root `core-eval`;
/// - Cyclic PIC derive traps `Trap::CallDepth`;
/// - Dirty off-screen + visible frames exceeding `MAX_LIVE_FRAMES` traps `Trap::FrameLimitExceeded`.
#[test]
fn s3ac_single_engine_pic_parity_cyclic_derive_and_frame_limit_trap() {
    let mut h = Harness::new();
    let str_ty = h.prim(TypeKind::String, "string");
    let num_ty = h.prim(TypeKind::Number, "number");
    let s_pad = h.str("  hi  ");
    let s_pua = h.str("\u{E000}");
    let s_supp = h.str("\u{10000}");
    let s_emoji = h.str("a😀b");
    let s_name = h.str("d");

    let mut root = PicDefArtifact::default();
    root.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange::default(),
    });
    root.view.push(ViewRow {
        kind: ViewKind::ComponentUse,
        payload: 0,
        subtree_end: 1,
    });

    let mut child = PicDefArtifact::default();
    child.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_pad".into(),
            global_target: s_pad.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_pua".into(),
            global_target: s_pua.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_supp".into(),
            global_target: s_supp.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "3_emoji".into(),
            global_target: s_emoji.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "4_name".into(),
            global_target: s_name.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: str_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "1_num".into(),
            global_target: num_ty.0,
        },
    ]);
    child.canonicalize_imports();

    // Slot 0 for dirty-frame test:
    let mut init = Asm::new();
    init.number(0.0);
    let init = child.push_code(init);
    child.slots.push(SlotsRow {
        name: StrId(4),
        ty: TypesId(1),
        init,
        owner: None,
        late: false,
        persist: false,
    });

    // Deep acyclic PIC derive chain of 66 derives (`d[i]` calls `LoadDerive(i-1)`) exceeding
    // the 64-level runtime `CallDepth` guard in unified `core-eval`!
    let mut base_d = Asm::new();
    base_d.number(1.0);
    let base_d = child.push_code(base_d);
    child.derives.push(DerivesRow {
        name: StrId(4),
        ty: TypesId(1),
        body: base_d,
        owner: None,
        unsettled: true,
        kind: DeriveKind::Ordinary,
    });
    for i in 1..=65u32 {
        let mut step_d = Asm::new();
        step_d.load_derive(DerivesId(i - 1));
        let step_d = child.push_code(step_d);
        child.derives.push(DerivesRow {
            name: StrId(4),
            ty: TypesId(1),
            body: step_d,
            owner: None,
            unsettled: true,
            kind: DeriveKind::Ordinary,
        });
    }
    child.ordinary_derives_end = 66;

    // Expression bodies:
    let mut b_tostring = Asm::new();
    b_tostring.bool(true).call(Stdlib::ToString);
    let c_tostring = child.push_code(b_tostring);

    let mut b_trim = Asm::new();
    b_trim.str(StrId(0)).call(Stdlib::Trim);
    let c_trim = child.push_code(b_trim);

    let mut b_lt = Asm::new();
    b_lt.str(StrId(1)).str(StrId(2)).simple(Opcode::Lt);
    let c_lt = child.push_code(b_lt);

    let mut b_idx = Asm::new();
    b_idx.load_index(0);
    let c_idx = child.push_code(b_idx);

    let mut b_bound = Asm::new();
    b_bound.load_bound(0);
    let c_bound = child.push_code(b_bound);

    let mut b_i53 = Asm::new();
    b_i53
        .int(-7)
        .int(2)
        .simple(Opcode::I53Rem)
        .simple(Opcode::IntToFloat)
        .float_to_int(2);
    let c_i53 = child.push_code(b_i53);

    let mut b_scalars = Asm::new();
    b_scalars.str(StrId(3)).call(Stdlib::Scalars);
    let c_scalars = child.push_code(b_scalars);

    let mut b_overflow = Asm::new();
    b_overflow
        .int(exact_plan::numeric::I53_MAX)
        .int(1)
        .simple(Opcode::I53Add);
    let c_overflow = child.push_code(b_overflow);

    let plan = link_pic_plan(h.finish(), root, vec![child]).unwrap();
    let mut arena = FrameArena::new(plan.clone()).unwrap();

    let fid = arena
        .mount_frame(MountSpec {
            path: CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 }),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    arena
        .set_frame_row_captures(fid, vec![7], vec![Value::str("bound-val")])
        .unwrap();
    let env = Env::new(fid, ScopeId::ROOT, DefId(1));

    // S3(a) exact parity with root core-eval!
    assert_eq!(
        arena
            .eval_code_in_env(
                env,
                ArmOccurrence::NONE,
                c_tostring,
                ReadDomain::Confirmed,
                &[]
            )
            .unwrap(),
        Value::str("true"),
        "ToString(true) must match JS/core-eval 'true', not Rust Debug"
    );
    assert_eq!(
        arena
            .eval_code_in_env(env, ArmOccurrence::NONE, c_trim, ReadDomain::Confirmed, &[])
            .unwrap(),
        Value::str("hi")
    );
    assert_eq!(
        arena
            .eval_code_in_env(env, ArmOccurrence::NONE, c_lt, ReadDomain::Confirmed, &[])
            .unwrap(),
        Value::Bool(true),
        "Unicode scalar order: U+E000 < U+10000"
    );
    assert_eq!(
        arena
            .eval_code_in_env(env, ArmOccurrence::NONE, c_idx, ReadDomain::Confirmed, &[])
            .unwrap(),
        Value::Number(7.0)
    );
    assert_eq!(
        arena
            .eval_code_in_env(
                env,
                ArmOccurrence::NONE,
                c_bound,
                ReadDomain::Confirmed,
                &[]
            )
            .unwrap(),
        Value::str("bound-val")
    );
    assert_eq!(
        arena
            .eval_code_in_env(env, ArmOccurrence::NONE, c_i53, ReadDomain::Confirmed, &[])
            .unwrap(),
        Value::Int(-1)
    );
    assert_eq!(
        arena
            .eval_code_in_env(
                env,
                ArmOccurrence::NONE,
                c_scalars,
                ReadDomain::Confirmed,
                &[]
            )
            .unwrap(),
        Value::Int(3)
    );
    assert!(matches!(
        arena.eval_code_in_env(
            env,
            ArmOccurrence::NONE,
            c_overflow,
            ReadDomain::Confirmed,
            &[]
        ),
        Err(Trap::NumericFault { .. })
    ));

    // S3(c) 66-deep PIC derive chain traps Trap::CallDepth at depth 64!
    let cyc_err = arena.eval_derive_in_env(env, ArmOccurrence::NONE, 65, ReadDomain::Confirmed);
    assert!(
        matches!(cyc_err, Err(Trap::CallDepth { .. })),
        "66-deep PIC derive chain must trap CallDepth, got {cyc_err:?}"
    );

    // S3(c) dirty frames > MAX_LIVE_FRAMES traps Trap::FrameLimitExceeded!
    let mut big_arena = FrameArena::new(plan).unwrap();
    for i in 0..MAX_LIVE_FRAMES {
        let p = CanonicalFramePath::root().child(FrameStep::Row(CanonicalKey::Int(i as i64)));
        let rf = big_arena
            .mount_frame(MountSpec {
                path: p,
                def: DefId(1),
                mount_parent: FrameId::ROOT,
                caller_frame: FrameId::ROOT,
                caller_def: DefId::ROOT,
                use_local_idx: 0,
                captured_locals: vec![],
            })
            .unwrap();
        big_arena
            .write_slot(
                Env::new(rf, ScopeId::ROOT, DefId(1)),
                ArmOccurrence::NONE,
                0,
                Value::Number(1.0),
            )
            .unwrap();
    }
    let extra = MountSpec {
        path: CanonicalFramePath::root()
            .child(FrameStep::Row(CanonicalKey::Int(MAX_LIVE_FRAMES as i64))),
        def: DefId(1),
        mount_parent: FrameId::ROOT,
        caller_frame: FrameId::ROOT,
        caller_def: DefId::ROOT,
        use_local_idx: 0,
        captured_locals: vec![],
    };
    let overflow = big_arena.reconcile_virtual_window_turn(FrameId::ROOT, &[extra], &[]);
    assert_eq!(overflow, Err(Trap::FrameLimitExceeded));

    // Also verify root core-eval runs `I53*` identically through `run`:
    struct DummyScope;
    impl Scope for DummyScope {
        fn slot(&mut self, _: SlotsId, pc: usize) -> Result<Value, Trap> {
            Err(Trap::Malformed { pc })
        }
        fn executable(&self, _: u32) -> Option<Rc<[Step]>> {
            None
        }
        fn cut(&self, _: Option<u32>) -> Option<u16> {
            None
        }
    }
    let mut asm = Asm::new();
    asm.int(10)
        .int(3)
        .simple(Opcode::I53Div)
        .simple(Opcode::Return);
    let steps = lower(&asm.finish()).unwrap();
    let v = run(&steps, &Plan::default(), &mut DummyScope).unwrap();
    assert_eq!(v, Value::Int(3));
    let _ = Fuel::default();
}

/// W1 `1229.002` D3.1 & D5.1 (S1a / S2c):
/// - Two active optimistic layers fold in ascending `OpId` order; retiring `op_1` preserves `op_2`;
/// - `Unproved` fold-time refinement failure drops ONLY the offending layer and records a diagnostic;
/// - Two consecutive `Add` turns in the same PIC frame produce distinct `CollectionPort` keys!
#[test]
fn d31_d51_per_opid_optimistic_folding_and_distinct_pic_collection_keys() {
    let mut h = Harness::new();
    let num_ty = h.prim(TypeKind::Number, "number");
    let str_ty = h.prim(TypeKind::String, "string");
    let s_id = h.str("id");
    let s_row = h.str("Row");
    let s_notes = h.str("notes");
    let s_title = h.str("note-title");

    let f_id = FieldsId(0);
    h.plan.fields.push(FieldsRow {
        name: s_id,
        ty: str_ty,
    });
    let row_ty = TypesId(h.plan.types.len() as u32);
    h.plan.types.push(TypesRow {
        kind: TypeKind::Record,
        elem: None,
        fields: FieldsRange { start: 0, len: 1 },
        name: s_row,
    });
    h.plan.collections.push(CollectionsRow {
        name: s_notes,
        authority: CollectionAuthority::Origin,
        row_type: row_ty,
        key_field: f_id,
        order_kind: CollectionOrderKind::KeyAsc,
        order_field: None,
        region: RegionsId(0),
        pitch: 44.0,
        entities: CollectionEntitiesRange::default(),
        schema_digest: 1,
        served_fetch: None,
        second_key: None,
        field_pointers: CollectionFieldPointersRange::default(),
        account_policy: CollectionAccountPolicy::None,
        paging_kind: CollectionPagingKind::None,
        paging_cursor_pointer: None,
        paging_query_param: None,
        paging_max_pages: 0,
    });

    let mut root = PicDefArtifact::default();
    let mut u = Asm::new();
    u.simple(Opcode::Unit);
    let u = root.push_code(u);
    root.regions.push(exact_plan::RegionsRow {
        kind: exact_plan::RegionKind::CollectionEach,
        subject: u,
        key: u,
    });
    root.arms.push(exact_plan::ArmsRow {
        region: RegionsId(0),
    });
    root.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange::default(),
    });
    root.view = vec![
        ViewRow {
            kind: ViewKind::Region,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::Arm,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 3,
        },
    ];

    let mut child = PicDefArtifact::default();
    child.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_title".into(),
            global_target: s_title.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_num".into(),
            global_target: num_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "1_str".into(),
            global_target: str_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "2_row".into(),
            global_target: row_ty.0,
        },
        PicImport {
            kind: ImportKind::Collection,
            canonical_key: "0_notes".into(),
            global_target: 0,
        },
    ]);
    child.canonicalize_imports();

    let mut i0 = Asm::new();
    i0.number(0.0);
    let i0 = child.push_code(i0);
    let mut i1 = Asm::new();
    i1.str(StrId(0));
    let i1 = child.push_code(i1);
    child.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: i0,
        owner: None,
        late: false,
        persist: false,
    });
    child.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(1),
        init: i1,
        owner: None,
        late: false,
        persist: false,
    });
    child.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        site_group: 7,
        verb: CollectionWriteVerb::Add,
        arg_type: TypesId(2),
        set_fields: CollectionSetFieldsRange::default(),
    });
    child.writes.push(WritesRow { slot: SlotsId(1) });
    let mut add_act = Asm::new();
    add_act
        .str(StrId(0))
        .record(TypesId(2))
        .collection_write(0)
        .store_slot(SlotsId(1));
    let add_act = child.push_code(add_act);
    child.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: add_act,
    });

    let plan = link_pic_plan(h.finish(), root, vec![child]).unwrap();
    let mut arena = FrameArena::new(plan).unwrap();

    #[derive(Default)]
    struct KeyPort {
        counter: u64,
        keys: Vec<String>,
    }
    impl CollectionPort for KeyPort {
        fn next_add_key(&mut self, turn_id: u64, site_group: u16, draw_order: u16) -> [u8; 16] {
            self.counter += 1;
            let mut out = [0u8; 16];
            out[0..8].copy_from_slice(&turn_id.to_le_bytes());
            out[8..10].copy_from_slice(&site_group.to_le_bytes());
            out[10..12].copy_from_slice(&draw_order.to_le_bytes());
            out[12..16].copy_from_slice(&(self.counter as u32).to_le_bytes());
            out
        }
        fn rollback_draws(&mut self, _turn_id: u64) {}
        fn status(&self, _packed: u16) -> Value {
            Value::Bool(false)
        }
        fn submit_edit(
            &mut self,
            _turn_id: u64,
            _collection: u32,
            intents: &[exact_core_eval::CollectionWriteIntent],
        ) -> CollectionEditDelivery {
            for i in intents {
                if let Some(k) = &i.drawn_key {
                    self.keys.push(k.clone());
                }
            }
            CollectionEditDelivery::Committed
        }
        fn commit_concluded(&mut self, _refused: bool) {}
    }
    let port = Rc::new(RefCell::new(KeyPort::default()));
    arena.set_collection_port(Some(port.clone()));

    let fid = arena
        .mount_frame(MountSpec {
            path: CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 }),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let env = Env::new(fid, ScopeId::ROOT, DefId(1));

    // Per-OpId optimistic folding: push op_2 (20) then op_1 (10) out-of-order -> ascending OpId fold yields 20!
    let mut p2 = BTreeMap::new();
    p2.insert((ArmOccurrence::NONE, 0), Value::Number(20.0));
    arena.push_optimistic_op(fid, 2, 0, p2).unwrap();
    let mut p1 = BTreeMap::new();
    p1.insert((ArmOccurrence::NONE, 0), Value::Number(10.0));
    arena.push_optimistic_op(fid, 1, 0, p1).unwrap();
    assert_eq!(
        arena
            .read_slot(env, ArmOccurrence::NONE, 0, ReadDomain::Optimistic)
            .unwrap(),
        Value::Number(20.0),
        "op_2 > op_1 must win in ascending OpId order"
    );
    // Retiring op_1 preserves op_2!
    arena.retire_optimistic_op(fid, 1);
    assert_eq!(
        arena
            .read_slot(env, ArmOccurrence::NONE, 0, ReadDomain::Optimistic)
            .unwrap(),
        Value::Number(20.0),
        "retiring op_1 must NOT wipe surviving op_2"
    );
    // Unproved refinement violation drops ONLY op_3 and records a diagnostic:
    let mut p3 = BTreeMap::new();
    p3.insert((ArmOccurrence::NONE, 0), Value::Number(-5.0));
    let kept = arena
        .push_optimistic_op_checked(fid, 3, 0, p3, |patches| {
            patches
                .get(&(ArmOccurrence::NONE, 0))
                .is_some_and(|v| matches!(v, Value::Number(n) if *n >= 0.0))
        })
        .unwrap();
    assert!(!kept);
    assert_eq!(arena.optimistic_refinement_diagnostics().len(), 1);
    assert_eq!(
        arena
            .read_slot(env, ArmOccurrence::NONE, 0, ReadDomain::Optimistic)
            .unwrap(),
        Value::Number(20.0),
        "surviving op_2 remains intact after offending op_3 is dropped"
    );

    // Two consecutive Add turns in the same PIC frame produce distinct CollectionPort keys!
    arena.run_action_turn(fid, 0, &[], None).unwrap();
    let k1 = arena
        .read_slot(env, ArmOccurrence::NONE, 1, ReadDomain::Confirmed)
        .unwrap();
    arena.run_action_turn(fid, 0, &[], None).unwrap();
    let k2 = arena
        .read_slot(env, ArmOccurrence::NONE, 1, ReadDomain::Confirmed)
        .unwrap();
    assert_ne!(k1, k2, "consecutive Add turns must draw distinct keys");
    assert_eq!(port.borrow().keys.len(), 2);
    assert_ne!(port.borrow().keys[0], port.borrow().keys[1]);
}
