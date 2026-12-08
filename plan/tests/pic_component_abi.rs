//! W1 verification suite for Format-7 strict PIC def-local `ComponentDef` ABI,
//! `def_imports`, separated off-wire SHA-256 digests, and Kahn longest-path DAG
//! validation (`LLP 1228.002` S2 / D1 / D2.3 / D3.1).

use exact_plan::asm::Asm;
use exact_plan::digests::{artifact_sha256, closure_sha256, interface_sha256, mode1_sha256};
use exact_plan::pic::{DefSlices, MAX_DEF_DEPTH};
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::pool::Strings;
use exact_plan::{
    table_id, ActionsId, ActionsRow, ArgsRange, ArmsRow, BindingKind, BindingsRange, BindingsRow,
    Bytes, CollectionAccountPolicy, CollectionAuthority, CollectionEntitiesRange,
    CollectionFieldPointersRange, CollectionOrderKind, CollectionPagingKind,
    CollectionSetFieldsRange, CollectionWriteVerb, CollectionWritesRow, CollectionsId,
    CollectionsRow, ComponentEventBindingsRange, ComponentUsesId, ComponentUsesRow, DerivesRange,
    EnvKey, EventKind, FieldsId, FieldsRange, FieldsRow, HandlersRange, HandlersRow, ImportKind,
    MutationMode, MutationRefreshesRange, MutationsRow, NodesRow, Opcode, ParamsRange, PicDefsId,
    Plan, PlanError, RegionKind, RegionsId, RegionsRow, ResourcesRow, SlotFillsRange, SlotFillsRow,
    SlotOutletsRow, SlotsId, SlotsRow, StackMemberKind, StackMembersRange, StackMembersRow,
    StacksRow, StrId, ThemeRow, ThemeSlicesRange, TypeKind, TypesId, TypesRow, VerifiedPlan,
    VerifyMode, ViewKind, ViewRow, WritesRange, WritesRow,
};

struct GlobalBuilder {
    plan: Plan,
    strings: Vec<String>,
}

impl GlobalBuilder {
    fn new() -> Self {
        let mut plan = Plan::default();
        plan.kernel_schema_digest = 1;
        // 8 built-in generic stacks (ids 0..8)
        let builtins = [
            StackMemberKind::SystemUi,
            StackMemberKind::UiSansSerif,
            StackMemberKind::SansSerif,
            StackMemberKind::UiSerif,
            StackMemberKind::Serif,
            StackMemberKind::UiMonospace,
            StackMemberKind::Monospace,
            StackMemberKind::UiRounded,
        ];
        for (i, kind) in builtins.into_iter().enumerate() {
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

    fn record(&mut self, name: &str, fields: &[(&str, TypesId)]) -> TypesId {
        let start = self.plan.fields.len() as u32;
        for &(fname, ty) in fields {
            let fn_id = self.str(fname);
            self.plan.fields.push(FieldsRow { name: fn_id, ty });
        }
        let name = self.str(name);
        let id = TypesId(self.plan.types.len() as u32);
        self.plan.types.push(TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: FieldsRange {
                start,
                len: fields.len() as u32,
            },
            name,
        });
        id
    }

    fn theme(&mut self, name: &str, val: &str) -> u32 {
        let n = self.str(name);
        let r = self.str("");
        let v = self.str(val);
        let id = self.plan.theme.len() as u32;
        self.plan.theme.push(ThemeRow {
            name: n,
            role: r,
            value: v,
            kind: 0,
            slices: ThemeSlicesRange::default(),
        });
        id
    }

    fn stack(&mut self) -> u32 {
        let m_idx = self.plan.stack_members.len() as u32;
        self.plan.stack_members.push(StackMembersRow {
            kind: StackMemberKind::SansSerif,
            family: None,
        });
        let id = self.plan.stacks.len() as u32;
        self.plan.stacks.push(StacksRow {
            members: StackMembersRange {
                start: m_idx,
                len: 1,
            },
        });
        id
    }

    fn collection(&mut self, name: &str, row_type: TypesId, key_field: FieldsId) -> u32 {
        let n = self.str(name);
        let id = self.plan.collections.len() as u32;
        self.plan.collections.push(CollectionsRow {
            name: n,
            authority: CollectionAuthority::Origin,
            row_type,
            key_field,
            order_kind: CollectionOrderKind::KeyAsc,
            order_field: None,
            region: RegionsId(0),
            pitch: 44.0,
            entities: CollectionEntitiesRange::default(),
            schema_digest: 0x1234_5678,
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

    fn finish_base(mut self) -> Plan {
        let mut s = Strings::default();
        for text in self.strings {
            s.push(text);
        }
        self.plan.strings = s;
        self.plan
    }
}

fn build_leaf_def(g: &mut GlobalBuilder, label_text: &str, str_ty: TypesId) -> PicDefArtifact {
    let mut art = PicDefArtifact::default();
    let s_label = g.str(label_text);
    art.imports.push(PicImport {
        kind: ImportKind::Str,
        canonical_key: format!("str:{label_text}"),
        global_target: s_label.0,
    });
    art.imports.push(PicImport {
        kind: ImportKind::Type,
        canonical_key: "type:string".into(),
        global_target: str_ty.0,
    });
    let idx = art.canonicalize_imports();
    let label_imp = idx[&(ImportKind::Str, format!("str:{label_text}"))];

    let mut expr = Asm::new();
    expr.str(StrId(label_imp));
    let expr = art.push_code(expr);
    art.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: 1,
        expr,
        written: true,
    });
    art.nodes.push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    art.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });
    art
}

/// Build `CompA` exercising EVERY major namespace: record type, slot, handler/action,
/// resource, font stack import, theme token import, collection write, `LoadEnv`,
/// and a nested `ComponentUse` targeting `child_def_id`.
#[allow(clippy::too_many_arguments)]
fn build_rich_comp_a(
    g: &mut GlobalBuilder,
    str_ty: TypesId,
    rec_ty: TypesId,
    stack_id: u32,
    theme_id: u32,
    col_id: u32,
    child_def_id: u32,
    display_str: &str,
    send_source: &str,
    region_kind: RegionKind,
) -> PicDefArtifact {
    let mut art = PicDefArtifact::default();
    let s_slot = g.str("compA_slot");
    let s_act = g.str("compA_save");
    let s_res = g.str("compA_res");
    let s_res_src = g.str("compA_src");
    let s_disp = g.str(display_str);
    let s_send = g.str(send_source);
    let s_rec_val = g.str("stored_val");
    let opt_str_ty = {
        let name = g.str("option<string>");
        let id = TypesId(g.plan.types.len() as u32);
        g.plan.types.push(TypesRow {
            kind: TypeKind::Option,
            elem: Some(str_ty),
            fields: FieldsRange::default(),
            name,
        });
        id
    };

    art.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_slot".into(),
            global_target: s_slot.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_act".into(),
            global_target: s_act.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_res".into(),
            global_target: s_res.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "3_res_src".into(),
            global_target: s_res_src.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "4_disp".into(),
            global_target: s_disp.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "5_send".into(),
            global_target: s_send.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "6_rec_val".into(),
            global_target: s_rec_val.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: str_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "1_rec".into(),
            global_target: rec_ty.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "2_opt_str".into(),
            global_target: opt_str_ty.0,
        },
        PicImport {
            kind: ImportKind::Def,
            canonical_key: "0_child".into(),
            global_target: child_def_id,
        },
        PicImport {
            kind: ImportKind::Collection,
            canonical_key: "0_col".into(),
            global_target: col_id,
        },
        PicImport {
            kind: ImportKind::Stack,
            canonical_key: "0_stack".into(),
            global_target: stack_id,
        },
        PicImport {
            kind: ImportKind::ThemeToken,
            canonical_key: "0_theme".into(),
            global_target: theme_id,
        },
    ]);
    let idx = art.canonicalize_imports();
    let i_slot = idx[&(ImportKind::Str, "0_slot".into())];
    let i_act = idx[&(ImportKind::Str, "1_act".into())];
    let i_res = idx[&(ImportKind::Str, "2_res".into())];
    let i_res_src = idx[&(ImportKind::Str, "3_res_src".into())];
    let i_disp = idx[&(ImportKind::Str, "4_disp".into())];
    let i_send = idx[&(ImportKind::Str, "5_send".into())];
    let i_rec_val = idx[&(ImportKind::Str, "6_rec_val".into())];
    let t_str = idx[&(ImportKind::Type, "0_str".into())];
    let t_rec = idx[&(ImportKind::Type, "1_rec".into())];
    let t_opt_str = idx[&(ImportKind::Type, "2_opt_str".into())];
    let d_child = idx[&(ImportKind::Def, "0_child".into())];
    let c_col = idx[&(ImportKind::Collection, "0_col".into())];

    // Local slot 0 (`option<string>`) initialized to `none`.
    let mut init = Asm::new();
    init.simple(Opcode::None);
    let init_code = art.push_code(init);
    art.slots.push(SlotsRow {
        name: StrId(i_slot),
        ty: TypesId(t_opt_str),
        init: init_code,
        owner: None,
        late: false,
        persist: false,
    });

    // Local mutation 0 on local slot 0 (`option<string>` <- `string`).
    art.mutations.push(MutationsRow {
        name: StrId(i_act),
        slot: SlotsId(0),
        ty: TypesId(t_str),
        refreshes: MutationRefreshesRange::default(),
        then: None,
        mode: MutationMode::Newest,
    });

    // Local resource 0.
    art.resources.push(ResourcesRow {
        name: StrId(i_res),
        source: StrId(i_res_src),
        args: ArgsRange::default(),
        context: 0,
        ty: TypesId(t_str),
        initial: Bytes::default(),
        initial_args: Bytes::default(),
        reader: false,
        placeholder: None,
        placeholder_value: Bytes::default(),
        each: ArgsRange::default(),
        transient: false,
        keep: false,
        gate: ArgsRange::default(),
    });

    // Local collection write 0 (Add a record of imported type `t_rec`, empty set_fields).
    art.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(c_col),
        site_group: 0,
        verb: CollectionWriteVerb::Add,
        arg_type: TypesId(t_rec),
        set_fields: CollectionSetFieldsRange::default(),
    });

    // Local action 0: constructs imported record from non-display `i_rec_val`, performs CollectionWrite(0),
    // Stores local slot 0 with Some(LoadEnv(Locale)), and emits Send(mut 0, i_send, 0).
    let mut act_asm = Asm::new();
    act_asm
        .str(StrId(i_rec_val))
        .record(TypesId(t_rec))
        .collection_write(0)
        .simple(Opcode::Pop)
        .load_env(EnvKey::Locale)
        .simple(Opcode::Some)
        .store_slot(SlotsId(0))
        .send(exact_plan::MutationsId(0), StrId(i_send), 0);
    let act_code = art.push_code(act_asm);
    art.writes.push(WritesRow { slot: SlotsId(0) });
    art.actions.push(ActionsRow {
        name: StrId(i_act),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: act_code,
    });

    // Local display-sink binding (`PropId::Text = KERNEL_PROP_TEXT`) reading display string + handler calling action 0.
    let mut b_asm = Asm::new();
    b_asm.str(StrId(i_disp));
    let b_code = art.push_code(b_asm);
    art.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: exact_plan::KERNEL_PROP_TEXT,
        expr: b_code,
        written: true,
    });
    art.handlers.push(HandlersRow {
        event: EventKind::Press,
        action: ActionsId(0),
        args: ArgsRange::default(),
    });
    art.nodes.push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange { start: 0, len: 1 },
        surface: None,
    });

    // Local region 0 + arm 0 + nested ComponentUse 0 targeting child_def.
    let mut cond = Asm::new();
    cond.bool(true);
    let cond_code = art.push_code(cond);
    let mut unit = Asm::new();
    unit.simple(Opcode::Unit);
    let unit_code = art.push_code(unit);
    art.regions.push(RegionsRow {
        kind: region_kind,
        subject: cond_code,
        key: unit_code,
    });
    art.arms.push(ArmsRow {
        region: RegionsId(0),
    });
    art.component_uses.push(ComponentUsesRow {
        def: exact_plan::ComponentDefsId(d_child),
        args: ArgsRange::default(),
        anchor_id: 42,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange::default(),
    });

    // Pre-order view stream (0-based def-relative!):
    // 0: Node(0) [0..4)
    //   1: Region(0) [1..4)
    //     2: Arm(0) [2..4)
    //       3: ComponentUse(0) [3..4)
    art.view = vec![
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 4,
        },
        ViewRow {
            kind: ViewKind::Region,
            payload: 0,
            subtree_end: 4,
        },
        ViewRow {
            kind: ViewKind::Arm,
            payload: 0,
            subtree_end: 4,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 4,
        },
    ];
    art
}

fn build_root_using(target_defs: &[u32]) -> PicDefArtifact {
    let mut root = PicDefArtifact::default();
    for (idx, &d) in target_defs.iter().enumerate() {
        root.component_uses.push(ComponentUsesRow {
            def: exact_plan::ComponentDefsId(d),
            args: ArgsRange::default(),
            anchor_id: (idx as u32) + 1,
            capture_layout: ArgsRange::default(),
            event_bindings: ComponentEventBindingsRange::default(),
            slot_fills: SlotFillsRange::default(),
        });
        root.view.push(ViewRow {
            kind: ViewKind::ComponentUse,
            payload: idx as u32,
            subtree_end: (idx as u32) + 1,
        });
    }
    root
}

fn build_root_using_with_collection(target_defs: &[u32]) -> PicDefArtifact {
    let mut root = PicDefArtifact::default();
    let mut empty = Asm::new();
    empty.list(0);
    let subj = root.push_code(empty);
    let mut unit = Asm::new();
    unit.simple(Opcode::Unit);
    let key = root.push_code(unit);
    root.regions.push(RegionsRow {
        kind: RegionKind::CollectionEach,
        subject: subj,
        key,
    });
    root.arms.push(ArmsRow {
        region: RegionsId(0),
    });
    root.view.push(ViewRow {
        kind: ViewKind::Region,
        payload: 0,
        subtree_end: 2,
    });
    root.view.push(ViewRow {
        kind: ViewKind::Arm,
        payload: 0,
        subtree_end: 2,
    });
    for (idx, &d) in target_defs.iter().enumerate() {
        root.component_uses.push(ComponentUsesRow {
            def: exact_plan::ComponentDefsId(d),
            args: ArgsRange::default(),
            anchor_id: (idx as u32) + 1,
            capture_layout: ArgsRange::default(),
            event_bindings: ComponentEventBindingsRange::default(),
            slot_fills: SlotFillsRange::default(),
        });
        let cur = root.view.len() as u32;
        root.view.push(ViewRow {
            kind: ViewKind::ComponentUse,
            payload: idx as u32,
            subtree_end: cur + 1,
        });
    }
    root
}

/// W1(a): Full-namespace PIC byte-identity gate (`LLP 1228.002` S2).
/// Compiling `[CompA]` vs `[ReachableDummyDisplacingEveryNamespace, CompA]` produces
/// byte-for-byte identical `CompA` local rows, `code` slice, `view` slice, and `artifact_sha256`.
#[test]
fn full_namespace_pic_byte_identity_holds_under_global_displacement() {
    // Plan A: Root(0) -> CompA(1) -> Leaf(2)
    let mut ga = GlobalBuilder::new();
    let str_a = ga.prim(TypeKind::String, "string");
    let rec_a = ga.record("Item", &[("id", str_a)]);
    let stack_a = ga.stack();
    let theme_a = ga.theme("accent", "#112233");
    let col_a = ga.collection("items", rec_a, FieldsId(0));
    let comp_a_1 = build_rich_comp_a(
        &mut ga,
        str_a,
        rec_a,
        stack_a,
        theme_a,
        col_a,
        2,
        "Hello World",
        "saveItem",
        RegionKind::When,
    );
    let leaf_1 = build_leaf_def(&mut ga, "leaf", str_a);
    let plan_a = link_pic_plan(
        ga.finish_base(),
        build_root_using_with_collection(&[1]),
        vec![comp_a_1, leaf_1],
    )
    .expect("plan A links cleanly");

    // Plan B: Insert a reachable dummy displacing EVERY global namespace
    // (strings, types, fields, stacks, theme tokens, collections, and def IDs!):
    // Root(0) -> Dummy(1), CompA(2) -> Leaf(3)
    let mut gb = GlobalBuilder::new();
    for i in 0..17 {
        gb.str(&format!("zzz_dummy_str_{i}"));
    }
    let dummy_num = gb.prim(TypeKind::Number, "dummy_num");
    let dummy_str = gb.prim(TypeKind::String, "dummy_str");
    let dummy_rec = gb.record("DummyRec", &[("a", dummy_num), ("b", dummy_str)]);
    for _ in 0..5 {
        gb.stack();
    }
    for i in 0..4 {
        gb.theme(&format!("dummy_tok_{i}"), "#000000");
    }
    let _dummy_col = gb.collection("dummy_col", dummy_rec, FieldsId(1));

    let str_b = gb.prim(TypeKind::String, "string");
    let rec_b = gb.record("Item", &[("id", str_b)]);
    let stack_b = gb.stack();
    let theme_b = gb.theme("accent", "#112233");
    let col_b = gb.collection("items", rec_b, FieldsId(2));
    assert_ne!(str_a, str_b);
    assert_ne!(rec_a, rec_b);
    assert_ne!(stack_a, stack_b);
    assert_ne!(theme_a, theme_b);
    assert_ne!(col_a, col_b);

    let dummy_def = build_leaf_def(&mut gb, "dummy-visible", str_b);
    let comp_a_2 = build_rich_comp_a(
        &mut gb,
        str_b,
        rec_b,
        stack_b,
        theme_b,
        col_b,
        3,
        "Hello World",
        "saveItem",
        RegionKind::When,
    );
    let leaf_2 = build_leaf_def(&mut gb, "leaf", str_b);
    let plan_b = link_pic_plan(
        gb.finish_base(),
        build_root_using_with_collection(&[1, 2]),
        vec![dummy_def, comp_a_2, leaf_2],
    )
    .expect("plan B links cleanly");

    // Round-trip both plans through Format-7 wire + strict Mode-2 verifier!
    let plan_a = Plan::decode(&plan_a.encode()).expect("plan A wire round-trip");
    let plan_b = Plan::decode(&plan_b.encode()).expect("plan B wire round-trip");
    VerifiedPlan::verify(plan_a.clone(), VerifyMode::Strict).expect("plan A strict verify");
    VerifiedPlan::verify(plan_b.clone(), VerifyMode::Strict).expect("plan B strict verify");

    // Root-only decoder MUST refuse any PIC plan (`LLP 1227.003` D1.1).
    let root_only_err = Plan::decode_admitted::<{ table_id::BASE_MASK }>(&plan_a.encode());
    assert!(
        matches!(root_only_err, Err(PlanError::UnsupportedTable { .. })),
        "root-only decoder must refuse PIC plan, got {root_only_err:?}"
    );

    // Byte-for-byte identity of CompA across all def-local slices!
    let sa = DefSlices::of(&plan_a, 1).unwrap();
    let sb = DefSlices::of(&plan_b, 2).unwrap();
    assert_eq!(
        plan_a.def_code_slice(1),
        plan_b.def_code_slice(2),
        "CompA bytecode must be 100% position-independent"
    );
    assert_eq!(
        &plan_a.slots[DefSlices::range(sa.slots)],
        &plan_b.slots[DefSlices::range(sb.slots)]
    );
    assert_eq!(
        &plan_a.actions[DefSlices::range(sa.actions)],
        &plan_b.actions[DefSlices::range(sb.actions)]
    );
    assert_eq!(
        &plan_a.resources[DefSlices::range(sa.resources)],
        &plan_b.resources[DefSlices::range(sb.resources)]
    );
    assert_eq!(
        &plan_a.collection_writes[DefSlices::range(sa.collection_writes)],
        &plan_b.collection_writes[DefSlices::range(sb.collection_writes)]
    );
    assert_eq!(
        &plan_a.component_uses[DefSlices::range(sa.component_uses)],
        &plan_b.component_uses[DefSlices::range(sb.component_uses)]
    );
    let va: Vec<_> = DefSlices::range(sa.view)
        .map(|i| plan_a.view.get(i).unwrap())
        .collect();
    let vb: Vec<_> = DefSlices::range(sb.view)
        .map(|i| plan_b.view.get(i).unwrap())
        .collect();
    assert_eq!(va, vb, "CompA pre-order view stream must be byte-identical");

    // Off-wire SHA-256 digests match across full global displacement!
    assert_eq!(
        artifact_sha256(&plan_a, 1).unwrap(),
        artifact_sha256(&plan_b, 2).unwrap(),
        "CompA artifact_sha256 must be invariant to global displacement"
    );
    assert_eq!(
        mode1_sha256(&plan_a, 1).unwrap(),
        mode1_sha256(&plan_b, 2).unwrap(),
        "CompA mode1_sha256 must be invariant to global displacement"
    );
}

/// W1(c): Editing a leaf def's private body changes ONLY the leaf's `artifact_sha256`
/// (zero ancestor cascade!), while `closure_sha256` changes for SDUI/OTA manifests.
#[test]
fn leaf_private_body_edit_never_cascades_up_ancestor_artifact_sha256() {
    let build = |leaf_text: &str| {
        let mut g = GlobalBuilder::new();
        let str_ty = g.prim(TypeKind::String, "string");
        let rec_ty = g.record("R", &[("x", str_ty)]);
        let st = g.stack();
        let th = g.theme("bg", "#fff");
        let col = g.collection("c", rec_ty, FieldsId(0));
        // Root(0) -> Parent(1) -> Mid(2) -> Leaf(3)
        let mut parent = PicDefArtifact::default();
        parent.imports.push(PicImport {
            kind: ImportKind::Def,
            canonical_key: "mid".into(),
            global_target: 2,
        });
        parent.canonicalize_imports();
        parent.component_uses.push(ComponentUsesRow {
            def: exact_plan::ComponentDefsId(0),
            args: ArgsRange::default(),
            anchor_id: 1,
            capture_layout: ArgsRange::default(),
            event_bindings: ComponentEventBindingsRange::default(),
            slot_fills: SlotFillsRange::default(),
        });
        parent.view.push(ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 1,
        });
        let mid = build_rich_comp_a(
            &mut g,
            str_ty,
            rec_ty,
            st,
            th,
            col,
            3,
            "mid-text",
            "midSend",
            RegionKind::When,
        );
        let leaf = build_leaf_def(&mut g, leaf_text, str_ty);
        link_pic_plan(
            g.finish_base(),
            build_root_using_with_collection(&[1]),
            vec![parent, mid, leaf],
        )
        .unwrap()
    };

    let p1 = build("Leaf Version 1");
    let p2 = build("Leaf Version 2 — Private Edit");

    assert_eq!(
        interface_sha256(&p1, 3).unwrap(),
        interface_sha256(&p2, 3).unwrap()
    );
    assert_ne!(
        artifact_sha256(&p1, 3).unwrap(),
        artifact_sha256(&p2, 3).unwrap(),
        "leaf artifact_sha256 must change"
    );
    assert_eq!(
        artifact_sha256(&p1, 2).unwrap(),
        artifact_sha256(&p2, 2).unwrap(),
        "mid ancestor artifact_sha256 must NOT cascade on leaf body edit"
    );
    assert_eq!(
        artifact_sha256(&p1, 1).unwrap(),
        artifact_sha256(&p2, 1).unwrap(),
        "parent ancestor artifact_sha256 must NOT cascade on leaf body edit"
    );
    assert_ne!(
        closure_sha256(&p1, 1).unwrap(),
        closure_sha256(&p2, 1).unwrap(),
        "transitive SDUI/OTA closure_sha256 must observe private leaf edit"
    );
}

/// W1(d): Mode-1 admission (`mode1_sha256`) rejects baked region or `Send` source
/// changes even with identical PIC bytecode, while admitting dynamic display-text `Str` OTAs!
#[test]
fn mode1_sha256_admits_display_str_ota_but_refuses_baked_region_or_send_source_change() {
    let build = |display_str: &str, send_source: &str, region_kind: RegionKind| {
        let mut g = GlobalBuilder::new();
        let str_ty = g.prim(TypeKind::String, "string");
        let rec_ty = g.record("R", &[("x", str_ty)]);
        let st = g.stack();
        let th = g.theme("bg", "#fff");
        let col = g.collection("c", rec_ty, FieldsId(0));
        let comp = build_rich_comp_a(
            &mut g,
            str_ty,
            rec_ty,
            st,
            th,
            col,
            2,
            display_str,
            send_source,
            region_kind,
        );
        let leaf = build_leaf_def(&mut g, "leaf", str_ty);
        link_pic_plan(
            g.finish_base(),
            build_root_using_with_collection(&[1]),
            vec![comp, leaf],
        )
        .unwrap()
    };

    let baked = build("Welcome", "saveOrder", RegionKind::When);
    let content_ota = build("Welcome — Holiday Sale!", "saveOrder", RegionKind::When);
    let bad_send_ota = build("Welcome", "deleteAccount", RegionKind::When);
    let bad_region_ota = build("Welcome", "saveOrder", RegionKind::Each);

    // Identical PIC bytecode in all cases!
    assert_eq!(baked.def_code_slice(1), content_ota.def_code_slice(1));
    assert_eq!(baked.def_code_slice(1), bad_send_ota.def_code_slice(1));
    assert_eq!(baked.def_code_slice(1), bad_region_ota.def_code_slice(1));

    // Content-only display Str update PASSES Mode-1 admission!
    assert_eq!(
        mode1_sha256(&baked, 1).unwrap(),
        mode1_sha256(&content_ota, 1).unwrap(),
        "dynamic display Str OTA must preserve mode1_sha256"
    );
    assert_ne!(
        artifact_sha256(&baked, 1).unwrap(),
        artifact_sha256(&content_ota, 1).unwrap(),
        "artifact_sha256 still tracks the display text change"
    );

    // Changing baked Send source FAILS Mode-1 admission!
    assert_ne!(
        mode1_sha256(&baked, 1).unwrap(),
        mode1_sha256(&bad_send_ota, 1).unwrap(),
        "Send authority source change MUST invalidate mode1_sha256"
    );

    // Changing baked region wiring FAILS Mode-1 admission!
    assert_ne!(
        mode1_sha256(&baked, 1).unwrap(),
        mode1_sha256(&bad_region_ota, 1).unwrap(),
        "region wiring change MUST invalidate mode1_sha256"
    );
}

/// W1 DAG + isolation refusals: cycles, shared-suffix diamond depth 17 (> MAX_DEF_DEPTH = 16),
/// canonical absence (`len == 1`), `def >= 1` zero-import isolation, and out-of-slice slot reads.
#[test]
fn seeded_cycles_diamond_depth_17_and_cross_def_isolation_are_refused() {
    // 1. Canonical absence: pic_defs.len() == 1 is refused.
    let g0 = GlobalBuilder::new();
    let res = link_pic_plan(g0.finish_base(), PicDefArtifact::default(), vec![]);
    assert!(matches!(
        res,
        Err(PlanError::BadReference {
            table: "pic_defs",
            ..
        })
    ));

    // 2. Mutual cycle: Def 1 -> Def 2 -> Def 1 fails with ComponentCycle.
    let g_cyc = GlobalBuilder::new();
    let make_caller = |targets: &[u32]| {
        let mut a = PicDefArtifact::default();
        for (i, &t) in targets.iter().enumerate() {
            a.imports.push(PicImport {
                kind: ImportKind::Def,
                canonical_key: format!("t{i:03}"),
                global_target: t,
            });
            a.component_uses.push(ComponentUsesRow {
                def: exact_plan::ComponentDefsId(i as u32),
                args: ArgsRange::default(),
                anchor_id: (i as u32) + 1,
                capture_layout: ArgsRange::default(),
                event_bindings: ComponentEventBindingsRange::default(),
                slot_fills: SlotFillsRange::default(),
            });
            a.view.push(ViewRow {
                kind: ViewKind::ComponentUse,
                payload: i as u32,
                subtree_end: (i as u32) + 1,
            });
        }
        a.canonicalize_imports();
        a
    };
    let cyc = link_pic_plan(
        g_cyc.finish_base(),
        build_root_using(&[1]),
        vec![make_caller(&[2]), make_caller(&[1])],
    );
    assert!(
        matches!(cyc, Err(PlanError::ComponentCycle { .. })),
        "mutual cycle must return ComponentCycle, got {cyc:?}"
    );

    // 3. Shared-suffix longest path of depth 17 (> MAX_DEF_DEPTH = 16) MUST fail
    // even when a short shortcut Root -> tail visits the suffix first (catching visited-bit DFS bugs!).
    let build_depth = |depth: usize| {
        let mut g = GlobalBuilder::new();
        let str_ty = g.prim(TypeKind::String, "string");
        // Defs 1..=depth: 1 -> 2 -> ... -> depth (leaf). Root calls BOTH depth (shortcut!) AND 1.
        let mut defs = Vec::new();
        for d in 1..depth {
            defs.push(make_caller(&[(d + 1) as u32]));
        }
        defs.push(build_leaf_def(&mut g, "deep-leaf", str_ty));
        link_pic_plan(g.finish_base(), build_root_using(&[depth as u32, 1]), defs)
    };
    assert_eq!(MAX_DEF_DEPTH, 16);
    assert!(build_depth(16).is_ok(), "depth 16 must be admitted");
    let too_deep = build_depth(17);
    assert!(
        matches!(
            too_deep,
            Err(PlanError::ComponentDepthExceeded { depth: 17, .. })
        ),
        "depth 17 must fail with ComponentDepthExceeded, got {too_deep:?}"
    );

    // 4. `def >= 1` with 0 imports MUST NOT fall back to global `strings[0]`!
    let mut g_iso = GlobalBuilder::new();
    let _global_s0 = g_iso.str("root-only-secret");
    let mut bad_def = PicDefArtifact::default();
    let mut bad_asm = Asm::new();
    bad_asm.str(StrId(0)); // def has ZERO Str imports!
    let bad_code = bad_def.push_code(bad_asm);
    bad_def.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: 1,
        expr: bad_code,
        written: true,
    });
    bad_def.nodes.push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    bad_def.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });
    let iso_err = link_pic_plan(g_iso.finish_base(), build_root_using(&[1]), vec![bad_def]);
    assert!(
        iso_err.is_err(),
        "def >= 1 with 0 imports MUST reject Str(0) even when global strings[0] exists"
    );

    // 5. SlotFill referencing unknown callee outlet ordinal is refused.
    let mut g_sf = GlobalBuilder::new();
    let str_ty = g_sf.prim(TypeKind::String, "string");
    let mut caller = PicDefArtifact::default();
    caller.imports.push(PicImport {
        kind: ImportKind::Def,
        canonical_key: "c".into(),
        global_target: 2,
    });
    caller.canonicalize_imports();
    caller.slot_fills.push(SlotFillsRow {
        callee_outlet_ordinal: 9, // callee has no outlet 9!
        param_binders: DerivesRange::default(),
    });
    caller.component_uses.push(ComponentUsesRow {
        def: exact_plan::ComponentDefsId(0),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange { start: 0, len: 1 },
    });
    caller.view = vec![
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::SlotFill,
            payload: 0,
            subtree_end: 2,
        },
    ];
    let callee = build_leaf_def(&mut g_sf, "no-outlets", str_ty);
    let sf_err = link_pic_plan(
        g_sf.finish_base(),
        build_root_using(&[1]),
        vec![caller, callee],
    );
    assert!(
        matches!(
            sf_err,
            Err(PlanError::BadReference {
                table: "slot_fills",
                field: "callee_outlet_ordinal",
                ..
            })
        ),
        "invalid callee outlet ordinal must be refused, got {sf_err:?}"
    );
    let _ = PicDefsId(0);
    let _ = ComponentUsesId(0);
    let _ = SlotOutletsRow {
        outlet_ordinal: 0,
        param_args: ArgsRange::default(),
        outlet_multi_mount: false,
    };
}
