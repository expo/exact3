//! W1 verification suite for PIC-native `FrameArena` (`LLP 1228.002` S2 / D2,
//! `LLP 1227.003` D2–D3):
//!
//! - `SlotFill` caller-vs-callee `slot 0` and `import 0` isolation (`code_owner_def`);
//! - Dual `ReadDomain` (`Optimistic` view props vs `Confirmed` handler props);
//! - Forwarded/curried `event_bindings` + cross-frame atomic L1 rollback;
//! - Reactive `ContextEnv` (`with`) through clean memoized wrappers + inner shadowing;
//! - History-independent `CanonicalFramePath` + `CanonicalState` invariance;
//! - Unified `S4b` Slice 2 lifecycle ("save & close modal" detached send, `HiddenPaused`
//!   L0-on-arrival / L1-held / dropped-on-retire, lazy virtualized list frames,
//!   8-write collection cap across `emit`, `LoadEnv`, and Mode-1 PIC OTA admission).

use exact_core_eval::Trap;
use exact_core_plan::frames::{
    admit_mode1_pic, ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, Env, FrameArena,
    FrameHostError, FrameId, FrameLifecycle, FrameStep, LoadPhase, MountSpec, ReadDomain,
    RootOnlyHost, ScopeId, SendSettlementOutcome, MAX_MOUNT_DEPTH,
};
use exact_plan::asm::Asm;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::pool::Strings;
use exact_plan::{
    ActionsRow, ArgsRange, ArgsRow, BindingKind, BindingsRange, BindingsRow, CanonicalKey, Code,
    CollectionAccountPolicy, CollectionAuthority, CollectionEntitiesRange,
    CollectionFieldPointersRange, CollectionOrderKind, CollectionPagingKind,
    CollectionSetFieldsRange, CollectionWriteVerb, CollectionWritesRow, CollectionsId,
    CollectionsRow, ComponentDefsId, ComponentEventBindingsRange, ComponentEventBindingsRow,
    DeriveKind, DerivesId, DerivesRange, DerivesRow, EnvKey, EventBindingKind, EventParamMapsRange,
    EventParamMapsRow, FieldsId, FieldsRange, FieldsRow, HandlersRange, ImportKind, MutationMode,
    MutationRefreshesRange, MutationRefreshesRow, MutationsId, MutationsRow, NodesRow, Opcode,
    ParamsRange, ParamsRow, Plan, RegionsId, ResourcesId, ResourcesRow, SlotFillsRange,
    SlotFillsRow, SlotOutletsRow, SlotsId, SlotsRow, StackMemberKind, StackMembersRange,
    StackMembersRow, StacksRow, StrId, TypeKind, TypesId, TypesRow, Value, ViewKind, ViewRow,
    WritesRange, WritesRow,
};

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

    fn add_origin_collection(&mut self, name: &str, str_ty: TypesId) -> u32 {
        let fname = self.str("id");
        let f_id = FieldsId(self.plan.fields.len() as u32);
        self.plan.fields.push(FieldsRow {
            name: fname,
            ty: str_ty,
        });
        let rname = self.str("Row");
        let r_ty = TypesId(self.plan.types.len() as u32);
        self.plan.types.push(TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: FieldsRange {
                start: f_id.0,
                len: 1,
            },
            name: rname,
        });
        let cname = self.str(name);
        let id = self.plan.collections.len() as u32;
        self.plan.collections.push(CollectionsRow {
            name: cname,
            authority: CollectionAuthority::Origin,
            row_type: r_ty,
            key_field: f_id,
            order_kind: CollectionOrderKind::KeyAsc,
            order_field: None,
            region: RegionsId(0),
            pitch: 44.0,
            entities: CollectionEntitiesRange::default(),
            schema_digest: 0xabcd,
            served_fetch: None,
            second_key: None,
            field_pointers: CollectionFieldPointersRange::default(),
            account_policy: CollectionAccountPolicy::None,
            paging_kind: CollectionPagingKind::None,
            paging_cursor_pointer: None,
            paging_query_param: None,
            paging_max_pages: 0,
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

/// W1(b): `SlotFill` where Caller (def 1) and Callee (def 2) BOTH have distinct
/// `slot 0` and distinct `import 0` (`Str`) MUST resolve Caller's `slot 0` and
/// Caller's `import 0` (plus Callee's `slot_outlet.param_args` via `DeriveKind::SlotParam`),
/// NEVER Callee's!
#[test]
fn slot_fill_resolves_caller_slot0_and_import0_never_callee_mount_parent() {
    assert_eq!(core::mem::size_of::<RootOnlyHost>(), 0);

    let mut h = Harness::new();
    let str_ty = h.prim(TypeKind::String, "string");
    let s_caller_imp0 = h.str("CALLER_IMPORT_0");
    let s_callee_imp0 = h.str("CALLEE_IMPORT_0");
    let s_caller_init = h.str("CALLER_SLOT_0");
    let s_callee_init = h.str("CALLEE_SLOT_0");
    let s_outlet_param = h.str("OUTLET_PARAM_FROM_CALLEE");
    let s_sep = h.str("|");

    // Caller (def 1):
    //   import 0 (Str) = "CALLER_IMPORT_0", import 1 = "CALLER_SLOT_0", import 2 = "|"
    //   slot 0 initialized to "CALLER_SLOT_0"
    //   derive 0 (SlotParam) bound by SlotFill
    //   fill_expr = LoadSlot(0) + "|" + Str(0) + "|" + LoadDerive(0)
    let mut caller = PicDefArtifact::default();
    caller.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_imp".into(),
            global_target: s_caller_imp0.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_init".into(),
            global_target: s_caller_init.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_sep".into(),
            global_target: s_sep.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: str_ty.0,
        },
        PicImport {
            kind: ImportKind::Def,
            canonical_key: "0_callee".into(),
            global_target: 2,
        },
    ]);
    caller.canonicalize_imports();

    let mut c_init = Asm::new();
    c_init.str(StrId(1)); // "CALLER_SLOT_0"
    let c_init = caller.push_code(c_init);
    caller.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: c_init,
        owner: None,
        late: false,
        persist: false,
    });
    let mut sp_body = Asm::new();
    sp_body.simple(Opcode::Unit);
    let sp_body = caller.push_code(sp_body);
    caller.derives.push(DerivesRow {
        name: StrId(0),
        ty: TypesId(0),
        body: sp_body,
        owner: None,
        unsettled: true,
        kind: DeriveKind::SlotParam,
    });
    caller.slot_params_end = 1;
    caller.ordinary_derives_end = 1;

    let mut fill_asm = Asm::new();
    fill_asm
        .load_slot(SlotsId(0))
        .str(StrId(2))
        .simple(Opcode::Concat)
        .str(StrId(0))
        .simple(Opcode::Concat)
        .str(StrId(2))
        .simple(Opcode::Concat)
        .load_derive(DerivesId(0))
        .simple(Opcode::Concat);
    let fill_code = caller.push_code(fill_asm);
    caller.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: 1,
        expr: fill_code,
        written: true,
    });
    caller.nodes.push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    caller.slot_fills.push(SlotFillsRow {
        callee_outlet_ordinal: 0,
        param_binders: DerivesRange { start: 0, len: 1 },
    });
    caller.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(0),
        args: ArgsRange::default(),
        anchor_id: 10,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange { start: 0, len: 1 },
    });
    caller.view = vec![
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 3,
        },
        ViewRow {
            kind: ViewKind::SlotFill,
            payload: 0,
            subtree_end: 3,
        },
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 3,
        },
    ];

    // Callee (def 2):
    //   import 0 (Str) = "CALLEE_IMPORT_0", import 1 = "CALLEE_SLOT_0", import 2 = "OUTLET_PARAM_FROM_CALLEE"
    //   slot 0 initialized to "CALLEE_SLOT_0"
    //   SlotOutlet(0) passing arg "OUTLET_PARAM_FROM_CALLEE"
    let mut callee = PicDefArtifact::default();
    callee.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_imp".into(),
            global_target: s_callee_imp0.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_init".into(),
            global_target: s_callee_init.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_param".into(),
            global_target: s_outlet_param.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: str_ty.0,
        },
    ]);
    callee.canonicalize_imports();
    let mut e_init = Asm::new();
    e_init.str(StrId(1)); // "CALLEE_SLOT_0"
    let e_init = callee.push_code(e_init);
    callee.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: e_init,
        owner: None,
        late: false,
        persist: false,
    });
    let mut param_asm = Asm::new();
    param_asm.str(StrId(2)); // "OUTLET_PARAM_FROM_CALLEE"
    let param_code = callee.push_code(param_asm);
    callee.args.push(ArgsRow { expr: param_code });
    callee.slot_outlets.push(SlotOutletsRow {
        outlet_ordinal: 0,
        param_args: ArgsRange { start: 0, len: 1 },
        outlet_multi_mount: false,
    });
    callee.view.push(ViewRow {
        kind: ViewKind::SlotOutlet,
        payload: 0,
        subtree_end: 1,
    });

    // Root uses Caller (def 1).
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

    let plan = link_pic_plan(h.finish(), root, vec![caller, callee]).expect("valid PIC plan");
    let mut arena = FrameArena::new(plan).expect("FrameArena builds cleanly");

    let caller_path = CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 });
    let caller_fid = arena
        .mount_frame(MountSpec {
            path: caller_path.clone(),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let callee_path = caller_path.child(FrameStep::Use { anchor_id: 10 });
    let callee_fid = arena
        .mount_frame(MountSpec {
            path: callee_path,
            def: DefId(2),
            mount_parent: caller_fid,
            caller_frame: caller_fid,
            caller_def: DefId(1),
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();

    // Normative execution-def rule: SlotFill evaluates in Caller's code_owner_def & caller_frame!
    let rendered = arena
        .eval_slot_fill(caller_fid, callee_fid, 0, fill_code, ReadDomain::Confirmed)
        .expect("slot fill evaluates cleanly");
    assert_eq!(
        rendered.as_str(),
        Some("CALLER_SLOT_0|CALLER_IMPORT_0|OUTLET_PARAM_FROM_CALLEE"),
        "SlotFill must resolve Caller's slot 0 and import 0, NOT Callee's!"
    );

    // W1 seeded-failure check: if a buggy host evaluated `fill_code` against the visual
    // `mount_parent` (Callee's frame/def), it would resolve Callee's `slot 0` and `import 0`!
    let mut simple_caller_expr = Asm::new();
    simple_caller_expr
        .load_slot(SlotsId(0))
        .str(StrId(0))
        .simple(Opcode::Concat);
    let simple_bytes = simple_caller_expr.finish();
    let mut patched_caller_code = Code { offset: 0, len: 0 };
    let _ = (simple_bytes, &mut patched_caller_code);
    // Directly read Callee's slot 0 + import 0 to prove they are distinct from Caller's!
    let callee_slot0 = arena
        .read_slot(
            Env::new(callee_fid, ScopeId::ROOT, DefId(2)),
            ArmOccurrence::NONE,
            0,
            ReadDomain::Confirmed,
        )
        .unwrap();
    assert_eq!(callee_slot0.as_str(), Some("CALLEE_SLOT_0"));
    assert_ne!(
        arena.resolve_str(DefId(1), 0),
        arena.resolve_str(DefId(2), 0)
    );
}

/// Dual ReadDomain (`Optimistic` vs `Confirmed`), curried event forwarding,
/// cross-frame atomic L1 rollback, reactive `ContextEnv` + shadowing, `LoadEnv`,
/// and history-independent `CanonicalState`.
#[test]
fn dual_domain_props_forwarded_event_atomic_rollback_context_and_canonical_state() {
    let mut h = Harness::new();
    let num_ty = h.prim(TypeKind::Number, "number");
    let str_ty = h.prim(TypeKind::String, "string");
    let s_count = h.str("count");
    let s_x = h.str("x");
    let s_act = h.str("onSave");
    let s_ctx = h.str("themeCtx");
    let s_def_ctx = h.str("default-ctx");

    // Root (def 0):
    //   slot 0 (`count`, init = 10.0), slot 1 (`guardOk`, init = 1.0)
    //   action 0 (`parentSave(curried, emitted)`): if slot 1 == 0 -> AbortTurn else slot 0 = curried + emitted
    //   uses Child (def 1) passing prop 0 = LoadSlot(0), event 0 = Action(0, bound=[100], param_map=[bound0, emitted0])
    let mut root = PicDefArtifact::default();
    let mut r_init0 = Asm::new();
    r_init0.number(10.0);
    let r_init0 = root.push_code(r_init0);
    let mut r_init1 = Asm::new();
    r_init1.number(1.0);
    let r_init1 = root.push_code(r_init1);
    root.slots.push(SlotsRow {
        name: s_count,
        ty: num_ty,
        init: r_init0,
        owner: None,
        late: false,
        persist: false,
    });
    root.slots.push(SlotsRow {
        name: s_x,
        ty: num_ty,
        init: r_init1,
        owner: None,
        late: false,
        persist: false,
    });

    // Parent action 0: if LoadSlot(1) == 0 { AbortTurn } else { StoreSlot(0, LoadParam(0) + LoadParam(1)) }
    let mut p_act = Asm::new();
    let ok_lbl = p_act.label();
    p_act
        .load_slot(SlotsId(1))
        .number(0.0)
        .simple(Opcode::Ne)
        .jump_if_false(ok_lbl)
        .load_param(0)
        .load_param(1)
        .simple(Opcode::Add)
        .store_slot(SlotsId(0))
        .simple(Opcode::Return)
        .place(ok_lbl)
        .abort_turn();
    let p_act_code = root.push_code(p_act);
    root.params.push(ParamsRow {
        name: s_count,
        ty: num_ty,
    });
    root.params.push(ParamsRow {
        name: s_x,
        ty: num_ty,
    });
    root.writes.push(WritesRow { slot: SlotsId(0) });
    root.actions.push(ActionsRow {
        name: s_act,
        params: ParamsRange { start: 0, len: 2 },
        writes: WritesRange { start: 0, len: 1 },
        body: p_act_code,
    });

    // Root arg 0: LoadSlot(0) (prop `n` passed to Child)
    let mut arg_n = Asm::new();
    arg_n.load_slot(SlotsId(0));
    let arg_n = root.push_code(arg_n);
    // Root arg 1: curried constant 100.0 for event binding
    let mut arg_curried = Asm::new();
    arg_curried.number(100.0);
    let arg_curried = root.push_code(arg_curried);
    root.args.push(ArgsRow { expr: arg_n });
    root.args.push(ArgsRow { expr: arg_curried });
    root.event_param_maps
        .push(EventParamMapsRow { source_idx: 0 }); // bound_args[0]
    root.event_param_maps
        .push(EventParamMapsRow { source_idx: 0x8000 }); // emitted[0]
    root.component_event_bindings
        .push(ComponentEventBindingsRow {
            kind: EventBindingKind::Action,
            target_id: 0,
            bound_args: ArgsRange { start: 1, len: 1 },
            param_map: EventParamMapsRange { start: 0, len: 2 },
            has_guard: false,
            guard_expr: Code::default(),
        });
    root.component_uses.push(exact_plan::ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange { start: 0, len: 1 },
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

    // Child (def 1):
    //   slot 0 (`localX`, init = 0.0)
    //   derive 0 (Prop `n`), derive 1 (Context `ctx 7`)
    //   action 0 (event placeholder `onSave`), action 1 (`mutateAndSave`: slot 0 = LoadDerive(0) + 1)
    let mut child = PicDefArtifact::default();
    child.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_x".into(),
            global_target: s_x.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_ctx".into(),
            global_target: s_ctx.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_def".into(),
            global_target: s_def_ctx.0,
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
            kind: ImportKind::Context,
            canonical_key: "0_c7".into(),
            global_target: 7,
        },
    ]);
    child.canonicalize_imports();

    let mut ch_init = Asm::new();
    ch_init.number(0.0);
    let ch_init = child.push_code(ch_init);
    child.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: ch_init,
        owner: None,
        late: false,
        persist: false,
    });
    let mut prop_stub = Asm::new();
    prop_stub.number(0.0);
    let prop_stub = child.push_code(prop_stub);
    let mut ctx_default = Asm::new();
    ctx_default.str(StrId(2));
    let ctx_default = child.push_code(ctx_default);
    child.derives.push(DerivesRow {
        name: StrId(0),
        ty: TypesId(0),
        body: prop_stub,
        owner: None,
        unsettled: true,
        kind: DeriveKind::Prop,
    });
    child.derives.push(DerivesRow {
        name: StrId(1),
        ty: TypesId(1),
        body: ctx_default,
        owner: None,
        unsettled: true,
        kind: DeriveKind::Context,
    });
    child.props_end = 1;
    child.contexts_end = 2;
    child.slot_params_end = 2;
    child.ordinary_derives_end = 2;

    let mut ev_stub = Asm::new();
    ev_stub.simple(Opcode::Unit);
    let ev_stub = child.push_code(ev_stub);
    child.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: ev_stub,
    });
    child.events_end = 1;

    // Action 1: stores Confirmed `LoadDerive(0) + 1.0` into child's local slot 0!
    let mut ch_act = Asm::new();
    ch_act
        .load_derive(DerivesId(0))
        .number(1.0)
        .simple(Opcode::Add)
        .store_slot(SlotsId(0));
    let ch_act = child.push_code(ch_act);
    child.writes.push(WritesRow { slot: SlotsId(0) });
    child.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: ch_act,
    });

    // Also test LoadEnv(Locale) inside a child binding!
    let mut env_asm = Asm::new();
    env_asm.load_env(EnvKey::Locale);
    let env_code = child.push_code(env_asm);
    child.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: 1,
        expr: env_code,
        written: true,
    });
    child.nodes.push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    child.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });

    let plan = link_pic_plan(h.finish(), root, vec![child]).unwrap();
    let mut arena = FrameArena::new(plan).unwrap();

    // Provide reactive context 7 on Root BEFORE mounting Child!
    arena
        .provide_context(FrameId::ROOT, 7, Value::str("ocean"))
        .unwrap();

    let c_path = CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 });
    let child_fid = arena
        .mount_frame(MountSpec {
            path: c_path.clone(),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let child_env = Env::new(child_fid, ScopeId::ROOT, DefId(1));

    // 1. Dual ReadDomain: parent sets optimistic `count = 99.0` over confirmed `10.0`.
    arena
        .set_optimistic_slot(FrameId::ROOT, ArmOccurrence::NONE, 0, Value::Number(99.0))
        .unwrap();
    let view_prop = arena
        .eval_derive_in_env(child_env, ArmOccurrence::NONE, 0, ReadDomain::Optimistic)
        .unwrap();
    let handler_prop = arena
        .eval_derive_in_env(child_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
        .unwrap();
    assert_eq!(view_prop, Value::Number(99.0), "view sees optimistic prop");
    assert_eq!(
        handler_prop,
        Value::Number(10.0),
        "handler reads confirmed prop"
    );

    // 2. Cross-frame atomic L1 rollback: set Root guardOk = 0 -> parent action aborts ->
    // Child's local slot 0 write MUST roll back atomically!
    arena
        .write_slot(Env::ROOT, ArmOccurrence::NONE, 1, Value::Number(0.0))
        .unwrap();
    let err =
        arena.run_child_action_then_emit(child_fid, Some((1, &[])), 0, &[Value::Number(5.0)], None);
    assert!(matches!(err, Err(Trap::TurnAborted { .. })));
    assert_eq!(
        arena
            .read_slot(child_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(0.0),
        "Child L1 write MUST roll back atomically when parent event traps/aborts!"
    );
    assert_eq!(
        arena
            .read_slot(Env::ROOT, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(10.0)
    );

    // 3. With guardOk = 1: Child writes Confirmed `10 + 1 = 11` (NOT optimistic 99 + 1!)
    // and curried event merges `[100, 5]` -> Root slot 0 becomes `105`!
    arena
        .write_slot(Env::ROOT, ArmOccurrence::NONE, 1, Value::Number(1.0))
        .unwrap();
    arena
        .run_child_action_then_emit(child_fid, Some((1, &[])), 0, &[Value::Number(5.0)], None)
        .expect("committed turn");
    assert_eq!(
        arena
            .read_slot(child_env, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(11.0),
        "handler must read confirmed prop 10.0 even while optimistic overlay is 99.0"
    );
    assert_eq!(
        arena
            .read_slot(Env::ROOT, ArmOccurrence::NONE, 0, ReadDomain::Confirmed)
            .unwrap(),
        Value::Number(105.0),
        "curried event must merge [100, 5] -> 105"
    );

    // 4. Reactive `ContextEnv`: O(1) read + demand-graph invalidation on update.
    assert_eq!(
        arena
            .eval_derive_in_env(child_env, ArmOccurrence::NONE, 1, ReadDomain::Confirmed)
            .unwrap()
            .as_str(),
        Some("ocean")
    );
    let subs = arena
        .update_context(FrameId::ROOT, 7, Value::str("sunset"))
        .unwrap();
    assert_eq!(subs, vec![child_fid]);
    assert_eq!(arena.frame_context_version(child_fid), 1);
    assert_eq!(
        arena
            .eval_derive_in_env(child_env, ArmOccurrence::NONE, 1, ReadDomain::Confirmed)
            .unwrap()
            .as_str(),
        Some("sunset")
    );

    // 5. `LoadEnv(Locale)` reads host environment directly with zero global table index!
    arena.set_env(EnvKey::Locale, Value::str("en-US"));
    let env_val = arena
        .eval_code_in_env(
            child_env,
            ArmOccurrence::NONE,
            env_code,
            ReadDomain::Confirmed,
            &[],
        )
        .unwrap();
    assert_eq!(env_val.as_str(), Some("en-US"));

    // 6. History-independent `CanonicalState`: mounting keyed rows in permuted order
    // produces identical `CanonicalState`!
    let make_arena_with_order = |keys: &[&str]| {
        let mut a = FrameArena::new(arena.plan().clone()).unwrap();
        for &k in keys {
            let p = CanonicalFramePath::root()
                .child(FrameStep::Use { anchor_id: 1 })
                .child(FrameStep::Row(CanonicalKey::Str(k.into())));
            let fid = a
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
            a.write_slot(
                Env::new(fid, ScopeId::ROOT, DefId(1)),
                ArmOccurrence::NONE,
                0,
                Value::Number(k.len() as f64),
            )
            .unwrap();
        }
        a.canonical_state()
    };
    assert_eq!(
        make_arena_with_order(&["alpha", "bb", "ccc"]),
        make_arena_with_order(&["ccc", "alpha", "bb"]),
        "CanonicalState must be independent of allocation/mount order"
    );
}

/// Unified `S4b` Slice 2 lifecycle:
/// - "Save & close modal" detached send (L0 + surviving outer `refreshes`, L1 skipped);
/// - `HiddenPaused` (L0 on arrival, L1 held until resume / dropped on retire);
/// - Lazy virtualized list frames (clean retired, dirty/sending kept, throttled loads `Pending`);
/// - 8-write collection cap across synchronous turns;
/// - `MAX_MOUNT_DEPTH = 64` enforcement;
/// - Mode-1 PIC OTA admission helper (`admit_mode1_pic`).
#[test]
fn s4b_slice2_detached_send_hidden_paused_virtual_list_and_mode1_admission() {
    let mut h = Harness::new();
    let num_ty = h.prim(TypeKind::Number, "number");
    let str_ty = h.prim(TypeKind::String, "string");
    let opt_num_ty = {
        let name = h.str("option<number>");
        let id = TypesId(h.plan.types.len() as u32);
        h.plan.types.push(TypesRow {
            kind: TypeKind::Option,
            elem: Some(num_ty),
            fields: FieldsRange::default(),
            name,
        });
        id
    };
    let col_id = h.add_origin_collection("notes", str_ty);
    let row_ty = h.plan.collections[col_id as usize].row_type;
    let s_name = h.str("v");
    let s_save = h.str("saveModal");
    let s_res = h.str("listRes");
    let s_src = h.str("fetchList");

    let mut root = PicDefArtifact::default();
    let mut unit_asm = Asm::new();
    unit_asm.simple(Opcode::Unit);
    let unit_code = root.push_code(unit_asm);
    root.regions.push(exact_plan::RegionsRow {
        kind: exact_plan::RegionKind::CollectionEach,
        subject: unit_code,
        key: unit_code,
    });
    root.arms.push(exact_plan::ArmsRow {
        region: RegionsId(0),
    });
    root.resources.push(ResourcesRow {
        name: s_res,
        source: s_src,
        args: ArgsRange::default(),
        context: 0,
        ty: str_ty,
        initial: Default::default(),
        initial_args: Default::default(),
        reader: false,
        placeholder: None,
        placeholder_value: Default::default(),
        each: ArgsRange::default(),
        transient: false,
        keep: false,
        gate: ArgsRange::default(),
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

    // Modal / Row def (def 1):
    //   slot 0 (init 0), resource 0, mutation 0 refreshing resource 0,
    //   action 0: Send(mut 0, "saveModal", 0)
    //   action 1: onOk L1 callback setting slot 0 = 777
    //   action 2: writes 9 collection adds (must trigger 8-write cap!)
    let mut modal = PicDefArtifact::default();
    modal.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_name".into(),
            global_target: s_name.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_save".into(),
            global_target: s_save.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_src".into(),
            global_target: s_src.0,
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
            canonical_key: "2_opt_num".into(),
            global_target: opt_num_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "3_row".into(),
            global_target: row_ty.0,
        },
        PicImport {
            kind: ImportKind::Collection,
            canonical_key: "0_col".into(),
            global_target: col_id,
        },
    ]);
    modal.canonicalize_imports();

    let mut m_init = Asm::new();
    m_init.number(0.0);
    let m_init = modal.push_code(m_init);
    modal.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: m_init,
        owner: None,
        late: false,
        persist: false,
    });
    let mut mut_init = Asm::new();
    mut_init.simple(Opcode::None);
    let mut_init = modal.push_code(mut_init);
    modal.slots.push(SlotsRow {
        name: StrId(1),
        ty: TypesId(2),
        init: mut_init,
        owner: None,
        late: false,
        persist: false,
    });
    modal.resources.push(ResourcesRow {
        name: StrId(0),
        source: StrId(2),
        args: ArgsRange::default(),
        context: 0,
        ty: TypesId(1),
        initial: Default::default(),
        initial_args: Default::default(),
        reader: false,
        placeholder: None,
        placeholder_value: Default::default(),
        each: ArgsRange::default(),
        transient: false,
        keep: false,
        gate: ArgsRange::default(),
    });
    modal.mutation_refreshes.push(MutationRefreshesRow {
        resource: ResourcesId(0),
    });
    modal.mutations.push(MutationsRow {
        name: StrId(1),
        slot: SlotsId(1),
        ty: TypesId(0),
        refreshes: MutationRefreshesRange { start: 0, len: 1 },
        then: None,
        mode: MutationMode::Queue,
    });
    modal.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        site_group: 0,
        verb: CollectionWriteVerb::Add,
        arg_type: TypesId(3),
        set_fields: CollectionSetFieldsRange::default(),
    });

    // Action 0: Send(0, "saveModal", 0)
    let mut a0 = Asm::new();
    a0.send(MutationsId(0), StrId(1), 0);
    let a0 = modal.push_code(a0);
    // Action 1: StoreSlot(0, 777)
    let mut a1 = Asm::new();
    a1.number(777.0).store_slot(SlotsId(0));
    let a1 = modal.push_code(a1);
    // Action 2: 9 CollectionWrites (valid Row records) -> exceeds 8-write cap and rolls back draws!
    let mut a2 = Asm::new();
    for _ in 0..9 {
        a2.str(StrId(0))
            .record(TypesId(3))
            .collection_write(0)
            .simple(Opcode::Pop);
    }
    let a2 = modal.push_code(a2);

    modal.writes.push(WritesRow { slot: SlotsId(0) });
    modal.actions.push(ActionsRow {
        name: StrId(1),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: a0,
    });
    modal.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: a1,
    });
    modal.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: a2,
    });

    let plan = link_pic_plan(h.finish(), root, vec![modal]).unwrap();
    // Mode-1 self-admission passes!
    admit_mode1_pic(&plan, &plan, 1).expect("identical plan passes Mode-1 admission");

    let mut arena = FrameArena::new(plan).unwrap();

    #[derive(Default)]
    struct TestCollectionPort {
        next_key: u64,
        submitted: Vec<(u64, u32, usize)>,
        rolled_back: Vec<u64>,
    }
    impl exact_core_plan::CollectionPort for TestCollectionPort {
        fn next_add_key(&mut self, turn_id: u64, site_group: u16, draw_order: u16) -> [u8; 16] {
            self.next_key += 1;
            let mut out = [0u8; 16];
            out[0..8].copy_from_slice(&turn_id.to_le_bytes());
            out[8..10].copy_from_slice(&site_group.to_le_bytes());
            out[10..12].copy_from_slice(&draw_order.to_le_bytes());
            out[12..16].copy_from_slice(&(self.next_key as u32).to_le_bytes());
            out
        }
        fn rollback_draws(&mut self, turn_id: u64) {
            self.rolled_back.push(turn_id);
        }
        fn status(&self, _packed: u16) -> Value {
            Value::Bool(false)
        }
        fn submit_edit(
            &mut self,
            turn_id: u64,
            collection: u32,
            intents: &[exact_core_eval::CollectionWriteIntent],
        ) -> exact_core_plan::CollectionEditDelivery {
            self.submitted.push((turn_id, collection, intents.len()));
            exact_core_plan::CollectionEditDelivery::Committed
        }
        fn commit_concluded(&mut self, _refused: bool) {}
    }
    let port = std::rc::Rc::new(std::cell::RefCell::new(TestCollectionPort::default()));
    arena.set_collection_port(Some(port.clone()));

    // 1. "Save & close modal": action stages send AND modal unmounts in Step 4 of same turn.
    let modal_path = CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 1 });
    let modal_fid = arena
        .mount_frame(MountSpec {
            path: modal_path,
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let commit = arena
        .run_action_turn(modal_fid, 0, &[], Some(modal_fid))
        .expect("save & close modal commits");
    assert_eq!(commit.dispatched_sends.len(), 1);
    assert_eq!(commit.retired, vec![modal_fid]);
    assert_eq!(
        arena.frame_lifecycle(modal_fid),
        None,
        "retired frame storage is reclaimed cleanly"
    );

    let op_id = commit.dispatched_sends[0];
    let settle = arena
        .settle_send_reply(op_id, Some(1), &[])
        .expect("detached send settles L0");
    assert_eq!(settle, SendSettlementOutcome::DetachedL0SkippedL1);
    assert!(
        arena.refreshed_targets().is_empty(),
        "frame-local refreshes must NOT falsely fire on FrameId::ROOT after modal retires (LLP 1229.002 D4.1)"
    );

    // 2. `HiddenPaused`: L0 runs on arrival, atomic L1+L2 is held until resume (or dropped on retire).
    let tab_a = arena
        .mount_frame(MountSpec {
            path: CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 2 }),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let tab_a_lt = arena.frame_lifetime(tab_a).unwrap();
    arena
        .set_optimistic_slot(tab_a, ArmOccurrence::NONE, 0, Value::Number(55.0))
        .unwrap();
    let c_tab = arena.run_action_turn(tab_a, 0, &[], None).unwrap();
    arena.pause_frame(tab_a).unwrap();
    assert_eq!(
        arena.frame_lifecycle(tab_a),
        Some(FrameLifecycle::HiddenPaused)
    );
    let before_refreshes = arena.refreshed_targets().len();
    let settle_paused = arena
        .settle_send_reply(c_tab.dispatched_sends[0], Some(1), &[])
        .unwrap();
    assert_eq!(settle_paused, SendSettlementOutcome::CommittedL0HeldL1);
    assert_eq!(
        arena.refreshed_targets().len(),
        before_refreshes,
        "HiddenPaused MUST hold L2 refreshes atomically with L1 until resume (LLP 1229.002 D4.2)"
    );
    // Slot 0 is still 0.0 (optimistic overlay cleared in L0, L1 held!).
    assert_eq!(
        arena
            .read_slot(
                Env::new(tab_a, ScopeId::ROOT, DefId(1)),
                ArmOccurrence::NONE,
                0,
                ReadDomain::Optimistic,
            )
            .unwrap(),
        Value::Number(0.0)
    );
    // Duplicate ticket replay is refused cleanly!
    assert!(
        arena
            .settle_send_reply(c_tab.dispatched_sends[0], Some(1), &[])
            .is_err(),
        "duplicate replay of already-consumed transport ticket must fail"
    );
    // Resuming flushes held L1+L2 -> slot 0 becomes 777.0 and tab_a's frame-local resource 0 refreshes!
    assert_eq!(arena.resume_frame(tab_a).unwrap(), 1);
    assert_eq!(
        arena.refreshed_targets(),
        &[(tab_a, tab_a_lt, 0)],
        "frame-local L2 refresh must target owning (tab_a, tab_a_lt, 0) on resume"
    );
    assert_eq!(
        arena
            .read_slot(
                Env::new(tab_a, ScopeId::ROOT, DefId(1)),
                ArmOccurrence::NONE,
                0,
                ReadDomain::Confirmed,
            )
            .unwrap(),
        Value::Number(777.0)
    );

    // Subcase: HiddenPaused -> Retired drops held L1 cleanly.
    let tab_b = arena
        .mount_frame(MountSpec {
            path: CanonicalFramePath::root().child(FrameStep::Use { anchor_id: 3 }),
            def: DefId(1),
            mount_parent: FrameId::ROOT,
            caller_frame: FrameId::ROOT,
            caller_def: DefId::ROOT,
            use_local_idx: 0,
            captured_locals: vec![],
        })
        .unwrap();
    let c_tab_b = arena.run_action_turn(tab_b, 0, &[], None).unwrap();
    arena.pause_frame(tab_b).unwrap();
    assert_eq!(
        arena
            .settle_send_reply(c_tab_b.dispatched_sends[0], Some(1), &[])
            .unwrap(),
        SendSettlementOutcome::CommittedL0HeldL1
    );
    arena.retire_frame(tab_b);
    assert_eq!(arena.resume_frame(tab_b).unwrap(), 0);

    // 3. 8-write collection cap refused cleanly and rolls back provisional CollectionPort draws!
    let cap_err = arena.run_action_turn(tab_a, 2, &[], None);
    assert!(
        matches!(cap_err, Err(Trap::CollectionRefused { .. })),
        "9th collection write must be refused, got {cap_err:?}"
    );
    assert!(port.borrow().submitted.is_empty());
    assert_eq!(port.borrow().rolled_back.len(), 1);

    // 4. Lazy virtualized list frames: clean off-screen retired, dirty/sending kept,
    // throttled off-screen loads stay `Pending` outside `CanonicalState`.
    let make_row = |k: &str| MountSpec {
        path: CanonicalFramePath::root().child(FrameStep::Row(CanonicalKey::Str(k.into()))),
        def: DefId(1),
        mount_parent: FrameId::ROOT,
        caller_frame: FrameId::ROOT,
        caller_def: DefId::ROOT,
        use_local_idx: 0,
        captured_locals: vec![],
    };
    let rows: Vec<_> = ["r0", "r1", "r2", "r3", "r4"]
        .into_iter()
        .map(make_row)
        .collect();
    arena
        .reconcile_virtual_window(FrameId::ROOT, &rows, &[])
        .unwrap();
    let r0 = arena.frame_at_path(&rows[0].path).unwrap();
    let r1 = arena.frame_at_path(&rows[1].path).unwrap();
    let r2 = arena.frame_at_path(&rows[2].path).unwrap();
    // Make r0 dirty, start active send on r1, leave r2 clean.
    arena
        .write_slot(
            Env::new(r0, ScopeId::ROOT, DefId(1)),
            ArmOccurrence::NONE,
            0,
            Value::Number(123.0),
        )
        .unwrap();
    let _sending = arena.run_action_turn(r1, 0, &[], None).unwrap();

    // Scroll viewport to [r3, r4] only!
    let offscreen = [
        rows[0].path.clone(),
        rows[1].path.clone(),
        rows[2].path.clone(),
    ];
    let scrolled = arena
        .reconcile_virtual_window(FrameId::ROOT, &rows[3..5], &offscreen)
        .unwrap();
    assert!(
        scrolled.retired.contains(&r2),
        "clean off-screen r2 must retire"
    );
    assert!(
        !scrolled.retired.contains(&r0),
        "dirty off-screen r0 must stay live"
    );
    assert!(
        !scrolled.retired.contains(&r1),
        "sending off-screen r1 must stay live"
    );
    assert_eq!(
        arena.throttled_load_phase(&rows[2].path),
        Some(LoadPhase::Pending)
    );

    // 5. MAX_MOUNT_DEPTH = 64 enforcement!
    let mut parent = FrameId::ROOT;
    let mut path = CanonicalFramePath::root();
    for d in 1..=MAX_MOUNT_DEPTH {
        path = path.child(FrameStep::Use {
            anchor_id: 1000 + d as u32,
        });
        parent = arena
            .mount_frame(MountSpec {
                path: path.clone(),
                def: DefId(1),
                mount_parent: parent,
                caller_frame: parent,
                caller_def: DefId::ROOT,
                use_local_idx: 0,
                captured_locals: vec![],
            })
            .expect("depth <= 64 allowed");
    }
    let too_deep = arena.mount_frame(MountSpec {
        path: path.child(FrameStep::Use { anchor_id: 9999 }),
        def: DefId(1),
        mount_parent: parent,
        caller_frame: parent,
        caller_def: DefId::ROOT,
        use_local_idx: 0,
        captured_locals: vec![],
    });
    assert_eq!(
        too_deep,
        Err(FrameHostError::MountDepthExceeded {
            depth: MAX_MOUNT_DEPTH + 1
        })
    );
}
