//! W1 security, codec, PIC ABI, SCNF, and Mode-1 display-sink tests for
//! `LLP 1229.003` S0–S2.

use exact_plan::asm::Asm;
use exact_plan::collection_v7::{collection_schema_digest, validate_collections};
use exact_plan::digests::{
    analyze_display_sinks, artifact_sha256, closure_sha256, mode1_sha256, normalize_site_for_mode1,
};
use exact_plan::pic::{DefImportsTable, DefSlices};
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::scnf::{check_scnf_bytes, ScnfError, MAX_CFG_DEPTH};
use exact_plan::verify::{VerifiedPlan, VerifyError, VerifyMode};
use exact_plan::view::{PlanView, ViewChild};
use exact_plan::{
    ActionsId, ActionsRow, ArgsRange, BindingKind, BindingsRange, BindingsRow, BodyKind, Code,
    CodeSite, CollectionAccountPolicy, CollectionAuthority, CollectionEntitiesRange,
    CollectionFieldPointersRange, CollectionOrderKind, CollectionPagingKind,
    CollectionSetFieldsRange, CollectionSetFieldsRow, CollectionWriteVerb, CollectionWritesRow,
    CollectionsId, CollectionsRow, ComponentDefsId, ComponentEventBindingsRange,
    ComponentEventBindingsRow, ComponentUsesRow, DefImportsRow, DeriveKind, DerivesId,
    DerivesRange, DerivesRow, EventBindingKind, EventParamMapsRange, FacesRow, FieldsId,
    FieldsRange, FieldsRow, HandlersRange, ImportKind, NodesId, NodesRow, Opcode, ParamsRange,
    Plan, PlanError, RegionKind, RegionsId, RegionsRow, ResultArity, SlotFillsRange, SlotFillsRow,
    SlotOutletsRow, SlotsId, SlotsRow, StrId, ThemeRow, ThemeSlicesRange, TimersRow, TypeKind,
    TypesId, TypesRow, ViewKind, ViewRow, WritesRange, CORE_ABI_DIGEST, CORE_STYLE_COUNT,
    FORMAT_DIGEST, HEADER_EXT_FEATURES, KERNEL_PROP_ID, KERNEL_PROP_TEXT, MAX_SITE_DEPTH,
    PROVISIONAL_V7, PROVISIONAL_V7_DIGEST,
};
use std::borrow::Cow;
use std::path::Path;

fn intern_str(base: &mut Plan, s: &str) -> StrId {
    if let Some(pos) = base.strings.iter().position(|x| x == s) {
        return StrId(pos as u32);
    }
    let id = StrId(base.strings.len() as u32);
    base.strings.push(s.to_owned());
    id
}

fn push_code(plan: &mut Plan, asm: Asm) -> Code {
    let bytes = asm.finish();
    let offset = plan.code.len() as u32;
    plan.code.to_mut().extend_from_slice(&bytes);
    Code {
        offset,
        len: bytes.len() as u32,
    }
}

fn add_prim(base: &mut Plan, kind: TypeKind, name: &str) -> TypesId {
    let name_id = intern_str(base, name);
    let id = TypesId(base.types.len() as u32);
    base.types.push(TypesRow {
        kind,
        name: name_id,
        elem: None,
        fields: FieldsRange::default(),
    });
    id
}

fn add_record(base: &mut Plan, name: &str, fields: &[(&str, TypesId)]) -> TypesId {
    let name_id = intern_str(base, name);
    let start = base.fields.len() as u32;
    for (fname, fty) in fields {
        let fn_id = intern_str(base, fname);
        base.fields.push(FieldsRow {
            name: fn_id,
            ty: *fty,
        });
    }
    let id = TypesId(base.types.len() as u32);
    base.types.push(TypesRow {
        kind: TypeKind::Record,
        name: name_id,
        elem: None,
        fields: FieldsRange {
            start,
            len: fields.len() as u32,
        },
    });
    id
}

fn minimal_pic_base_and_defs() -> (Plan, PicDefArtifact, PicDefArtifact) {
    let mut base = Plan::default();
    base.seed_generic_stacks();
    let _empty = intern_str(&mut base, "");
    let s_disp = intern_str(&mut base, "Hello");
    let _str_ty = add_prim(&mut base, TypeKind::String, "string");

    let mut child = PicDefArtifact::default();
    child.imports.push(PicImport {
        kind: ImportKind::Str,
        canonical_key: "Hello".into(),
        global_target: s_disp.0,
    });
    let mut b_asm = Asm::new();
    b_asm.str(StrId(0));
    let b_code = child.push_code(b_asm);
    child.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: KERNEL_PROP_TEXT,
        expr: b_code,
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

    let mut root = PicDefArtifact::default();
    root.component_uses.push(ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 0,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange::default(),
    });
    root.view.push(ViewRow {
        kind: ViewKind::ComponentUse,
        payload: 0,
        subtree_end: 1,
    });
    (base, root, child)
}

#[test]
fn s0_provisional_digest_ext_features_and_kernel_digest_negotiation() {
    assert!(PROVISIONAL_V7);
    assert_eq!(FORMAT_DIGEST, PROVISIONAL_V7_DIGEST);
    assert_ne!(CORE_ABI_DIGEST, PROVISIONAL_V7_DIGEST);

    // 1. Root-only core plan emits 0 B EXT_FEATURES overhead (`header_mask` bit 6 == 0).
    let mut root_core = Plan::default();
    root_core.seed_generic_stacks();
    let s0 = intern_str(&mut root_core, "Hello");
    let mut b_asm = Asm::new();
    b_asm.str(s0);
    let b_code = push_code(&mut root_core, b_asm);
    root_core.bindings.to_mut().push(BindingsRow {
        kind: BindingKind::Prop,
        id: KERNEL_PROP_TEXT,
        expr: b_code,
        written: true,
    });
    root_core.nodes.to_mut().push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    root_core.view.to_mut().push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });
    let core_bytes = root_core.encode();
    let mask_idx = 28 + root_core.app_id.len();
    assert_eq!(
        core_bytes[mask_idx] & HEADER_EXT_FEATURES,
        0,
        "core root-only plan must emit 0 B EXT_FEATURES"
    );

    // 2. Kernel digest mismatch is refused fail-closed before reading any table.
    let err = Plan::decode_for_kernel(&core_bytes, root_core.kernel_schema_digest ^ 1)
        .expect_err("mismatched kernel_schema_digest must be refused");
    assert!(
        matches!(err, PlanError::KernelDigestMismatch { .. }),
        "{err:?}"
    );
    Plan::decode_for_kernel(&core_bytes, root_core.kernel_schema_digest)
        .expect("matching kernel_schema_digest must decode");

    // 3. Optional v1.1 style ordinal (`CORE_STYLE_COUNT`) flips `HEADER_EXT_FEATURES`
    //    and an older reader with unsupported kernel_ext bit refuses it cleanly.
    let mut ext_plan = root_core.clone();
    ext_plan.bindings.to_mut()[0].kind = BindingKind::Style;
    ext_plan.bindings.to_mut()[0].id = CORE_STYLE_COUNT;
    let ext_bytes = ext_plan.encode();
    assert_ne!(
        ext_bytes[mask_idx] & HEADER_EXT_FEATURES,
        0,
        "v1.1 optional style ordinal must set HEADER_EXT_FEATURES"
    );
    let err = Plan::decode(&ext_bytes)
        .expect_err("unsupported v1.1 kernel_ext bit must be refused by current reader");
    assert!(
        matches!(
            err,
            PlanError::UnsupportedFeature {
                kind: "kernel_ext",
                id: 128
            }
        ),
        "expected UnsupportedFeature(kernel_ext, 128), got {err:?}"
    );

    // 4. Optional opcode (`Opcode::I53Add` + `Opcode::Int`) sets HEADER_EXT_FEATURES and round-trips.
    let mut opt_op_plan = Plan::default();
    opt_op_plan.seed_generic_stacks();
    let int_ty = add_prim(&mut opt_op_plan, TypeKind::Int, "int");
    let d_name = intern_str(&mut opt_op_plan, "sum");
    let mut asm = Asm::new();
    asm.int(1);
    asm.int(2);
    asm.simple(Opcode::I53Add);
    let code = push_code(&mut opt_op_plan, asm);
    opt_op_plan.derives.push(DerivesRow {
        name: d_name,
        ty: int_ty,
        body: code,
        owner: None,
        unsettled: false,
        kind: DeriveKind::Ordinary,
    });
    let opt_bytes = opt_op_plan.encode();
    assert_ne!(
        opt_bytes[28 + opt_op_plan.app_id.len()] & HEADER_EXT_FEATURES,
        0
    );
    let decoded = Plan::decode(&opt_bytes).expect("supported optional opcode decodes");
    assert_eq!(decoded.encode(), opt_bytes);
}

#[test]
fn s0_pic_structure_is_invariant_to_theme_color_edits() {
    let build = |hex: &str| -> Plan {
        let (mut base, root, mut child) = minimal_pic_base_and_defs();
        let name_id = intern_str(&mut base, "accent");
        let role_empty = intern_str(&mut base, "");
        let color = intern_str(&mut base, hex);
        base.theme.push(ThemeRow {
            name: name_id,
            kind: 0,
            role: role_empty,
            value: color,
            slices: ThemeSlicesRange::default(),
        });
        child.imports.push(PicImport {
            kind: ImportKind::ThemeToken,
            canonical_key: "accent".into(),
            global_target: 0,
        });
        link_pic_plan(base, root, vec![child]).expect("link themed pic plan")
    };
    let plan_a = build("#112233");
    let plan_b = build("#ff00aa");

    assert_eq!(
        plan_a.structure(),
        plan_b.structure(),
        "PIC Plan::structure() must erase theme color values"
    );
}

#[test]
fn s1a_gate_from_build_verified_aot_has_no_unauthorized_callers() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    let mut offenders = Vec::new();
    let mut legacy_hits = Vec::new();

    fn walk(dir: &Path, root: &Path, offenders: &mut Vec<String>, legacy_hits: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if name_s == "target" || name_s == ".git" || name_s == "node_modules" {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, offenders, legacy_hits);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel == "plan/tests/llp1229_003_security.rs" {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                if text.contains("from_aot_linked") {
                    legacy_hits.push(rel.clone());
                }
                if text.contains("from_build_verified_aot")
                    && rel != "plan/src/v7/verify.rs"
                    && rel != "engine/core-plan/src/codec.rs"
                {
                    offenders.push(rel);
                }
            }
        }
    }

    walk(repo_root, repo_root, &mut offenders, &mut legacy_hits);
    assert!(
        legacy_hits.is_empty(),
        "removed unsafe-bypass constructor `from_aot_linked` still referenced in: {legacy_hits:?}"
    );
    assert!(
        offenders.is_empty(),
        "`from_build_verified_aot` called outside plan/src/v7/verify.rs and engine/core-plan/src/codec.rs: {offenders:?}"
    );
}

#[test]
fn s1b_crafted_pic_plans_are_refused() {
    // 1. Path traversal in `faces.source` on a PIC plan.
    {
        let (mut base, root, child) = minimal_pic_base_and_defs();
        let bad_src = intern_str(&mut base, "../escape.woff2");
        base.faces.push(FacesRow {
            source: bad_src,
            weight: 400,
            weight_max: 400,
            stretch_min: 100,
            stretch_max: 100,
            italic: false,
        });
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("PIC plan with ../ face source must be refused");
        assert!(matches!(err, PlanError::FaceSource { .. }), "{err:?}");
    }

    // 2. Timer with `interval_ms == 0` in a PIC def.
    {
        let (base, root, mut child) = minimal_pic_base_and_defs();
        let mut a_asm = Asm::new();
        a_asm.simple(Opcode::Unit);
        let a_code = child.push_code(a_asm);
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: a_code,
        });
        let mut gate_asm = Asm::new();
        gate_asm.bool(true);
        let gate_code = child.push_code(gate_asm);
        let mut key_asm = Asm::new();
        key_asm.str(StrId(0));
        let key_code = child.push_code(key_asm);
        child.timers.push(TimersRow {
            change: false,
            wait: 0,
            max_ms: 0,
            tolerance_ms: 0,
            interval_ms: 0,
            action: ActionsId(0),
            once: false,
            frame: false,
            name: StrId(0),
            gated: false,
            gate: gate_code,
            keyed: false,
            key: key_code,
        });
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("PIC def with interval_ms == 0 timer must be refused");
        assert!(matches!(err, PlanError::ZeroInterval { .. }), "{err:?}");
    }

    // 3. OOB `ImportKind::Data` target (`offset >= plan.data.len()`).
    {
        let (mut base, root, mut child) = minimal_pic_base_and_defs();
        base.data = Cow::Owned(vec![1, 2, 3, 4]);
        child.imports.push(PicImport {
            kind: ImportKind::Data,
            canonical_key: "oob".into(),
            global_target: 4, // out of bounds for non-empty/slice import
        });
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("OOB ImportKind::Data offset must be refused");
        assert!(matches!(err, PlanError::BadReference { .. }), "{err:?}");
    }

    // 4. Stack underflow in a PIC def action body is refused by `VerifiedPlan::verify`.
    {
        let (base, root, mut child) = minimal_pic_base_and_defs();
        let bad = [Opcode::Pop as u8, Opcode::Return as u8];
        let code = Code {
            offset: child.code.len() as u32,
            len: bad.len() as u32,
        };
        child.code.extend_from_slice(&bad);
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: code,
        });
        let plan = link_pic_plan(base, root, vec![child]).expect("decode succeeds");
        let err = VerifiedPlan::verify(plan, VerifyMode::Strict)
            .expect_err("stack underflow in PIC def must fail VerifiedPlan::verify");
        assert!(matches!(err, VerifyError::StackUnderflow { .. }), "{err:?}");
    }

    // 5. `StoreSlot` inside `Map` callback in a PIC def is refused.
    {
        let (mut base, root, mut child) = minimal_pic_base_and_defs();
        let num_ty = add_prim(&mut base, TypeKind::Number, "number");
        child.imports.push(PicImport {
            kind: ImportKind::Type,
            canonical_key: "number".into(),
            global_target: num_ty.0,
        });
        let mut init_asm = Asm::new();
        init_asm.number(0.0);
        let init_code = child.push_code(init_asm);
        child.slots.push(SlotsRow {
            name: StrId(0),
            ty: TypesId(0),
            init: init_code,
            owner: None,
            late: false,
            persist: false,
        });
        // Action: List(0), Map(end) { Number(1), StoreSlot(0), Number(2) }, Pop, Return
        let mut act = Asm::new();
        let end = act.label();
        act.list(0);
        act.each_item(Opcode::Map, end);
        act.number(1.0);
        act.store_slot(SlotsId(0));
        act.number(2.0);
        act.place(end);
        act.simple(Opcode::Pop);
        let a_code = child.push_code(act);
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: a_code,
        });
        let plan = link_pic_plan(base, root, vec![child]).expect("decode succeeds");
        let err = VerifiedPlan::verify(plan, VerifyMode::Strict)
            .expect_err("StoreSlot inside Map callback in PIC def must be refused");
        assert!(
            matches!(err, VerifyError::EffectInCallback { .. }),
            "{err:?}"
        );
    }

    // 6. Jump targeting `bytes.len()` (end-of-code sentinel) is refused at decode.
    {
        let mut plan = Plan::default();
        plan.seed_generic_stacks();
        let num_ty = add_prim(&mut plan, TypeKind::Number, "number");
        let d_name = intern_str(&mut plan, "d");
        let mut bytes = Vec::new();
        bytes.push(Opcode::Jump as u8);
        bytes.extend_from_slice(&5u32.to_le_bytes());
        let code = Code {
            offset: plan.code.len() as u32,
            len: bytes.len() as u32,
        };
        plan.code.to_mut().extend_from_slice(&bytes);
        plan.derives.push(DerivesRow {
            name: d_name,
            ty: num_ty,
            body: code,
            owner: None,
            unsettled: false,
            kind: DeriveKind::Ordinary,
        });
        let err = Plan::decode(&plan.encode())
            .expect_err("jump to bytes.len() must be refused during decode");
        assert!(matches!(err, PlanError::BadCode { .. }), "{err:?}");
    }

    // 7. Non-adjacent duplicate imports `[Str(0), Str(1), Str(0)]` are refused.
    {
        let (mut base, root, child) = minimal_pic_base_and_defs();
        let s2 = intern_str(&mut base, "Other");
        let mut plan = link_pic_plan(base, root, vec![child]).expect("link");
        let target0 = plan.def_imports[0].target;
        plan.def_imports.push(DefImportsRow {
            kind: ImportKind::Str,
            target: s2.0,
        });
        plan.def_imports.push(DefImportsRow {
            kind: ImportKind::Str,
            target: target0,
        });
        plan.pic_defs[1].imports.len = 3;
        let err = Plan::decode(&plan.encode())
            .expect_err("non-adjacent duplicate imports must be refused");
        assert!(matches!(err, PlanError::BadReference { .. }), "{err:?}");
    }

    // 8. `SlotFill -> SlotOutlet -> SlotFill` nesting exceeding `MAX_SITE_DEPTH` is refused.
    {
        let (base, mut root, child) = minimal_pic_base_and_defs();
        let depth = MAX_SITE_DEPTH + 4;
        root.view.clear();
        root.slot_fills.clear();
        root.slot_outlets.clear();
        root.component_uses.clear();
        for i in 0..depth {
            if i % 2 == 0 {
                let sf = root.slot_fills.len() as u32;
                root.slot_fills.push(SlotFillsRow {
                    callee_outlet_ordinal: (i / 2) as u16,
                    param_binders: DerivesRange::default(),
                });
                root.view.push(ViewRow {
                    kind: ViewKind::SlotFill,
                    payload: sf,
                    subtree_end: depth as u32,
                });
            } else {
                let so = root.slot_outlets.len() as u32;
                root.slot_outlets.push(SlotOutletsRow {
                    outlet_ordinal: (i / 2) as u16,
                    param_args: ArgsRange::default(),
                    outlet_multi_mount: false,
                });
                root.view.push(ViewRow {
                    kind: ViewKind::SlotOutlet,
                    payload: so,
                    subtree_end: depth as u32,
                });
            }
        }
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("SlotFill/SlotOutlet nesting > MAX_SITE_DEPTH must be refused");
        assert!(matches!(err, PlanError::BadReference { .. }), "{err:?}");
    }
}

#[test]
fn s1c_pic_record_arity_uses_def_local_type_import_not_global_type_zero() {
    let (mut base, root, mut child) = minimal_pic_base_and_defs();
    let num_ty = add_prim(&mut base, TypeKind::Number, "number");
    // Global type 0 is `string` (0 fields); Pair has 2 fields at global index `pair_ty`.
    let pair_ty = add_record(&mut base, "Pair", &[("a", num_ty), ("b", num_ty)]);
    assert_ne!(pair_ty.0, 0);
    child.imports.push(PicImport {
        kind: ImportKind::Type,
        canonical_key: "Pair".into(),
        global_target: pair_ty.0,
    });
    let mut asm = Asm::new();
    asm.number(1.0);
    asm.number(2.0);
    asm.record(TypesId(0)); // Def-local import 0 -> Pair (arity 2), NOT global type 0!
    let body = child.push_code(asm);
    child.derives.push(DerivesRow {
        name: StrId(0),
        ty: TypesId(0),
        body,
        owner: None,
        unsettled: false,
        kind: DeriveKind::Ordinary,
    });
    child.ordinary_derives_end = 1;
    let plan = link_pic_plan(base, root, vec![child]).expect("link PIC record plan");
    VerifiedPlan::verify(plan, VerifyMode::Strict)
        .expect("PIC Opcode::Record with def-local imported type arity must pass Strict SCNF");
}

#[test]
fn s1d_mode1_display_sink_whitelist_refuses_authority_edits_and_allows_copy_splits_and_merges() {
    let build = |labels: [&str; 3], url: &str, cmp_rhs: &str, slot_s: &str| -> Plan {
        let mut p = Plan::default();
        p.seed_generic_stacks();
        let str_ty = add_prim(&mut p, TypeKind::String, "string");
        let num_ty = add_prim(&mut p, TypeKind::Number, "number");
        let open_url_name = intern_str(&mut p, "openURL");
        let url_s = intern_str(&mut p, url);
        let admin_s = intern_str(&mut p, "admin");
        let rhs_s = intern_str(&mut p, cmp_rhs);
        let slot_str = intern_str(&mut p, slot_s);

        let mut s_asm = Asm::new();
        s_asm.str(slot_str);
        let s_code = push_code(&mut p, s_asm);
        let role_name = intern_str(&mut p, "role");
        p.slots.push(SlotsRow {
            name: role_name,
            ty: str_ty,
            init: s_code,
            owner: None,
            late: false,
            persist: false,
        });

        let mut d_asm = Asm::new();
        let l_else = d_asm.label();
        let l_end = d_asm.label();
        d_asm.str(admin_s);
        d_asm.str(rhs_s);
        d_asm.simple(Opcode::Eq);
        d_asm.jump_if_false(l_else);
        d_asm.number(1.0);
        d_asm.jump(l_end);
        d_asm.place(l_else);
        d_asm.number(0.0);
        d_asm.place(l_end);
        let d_code = push_code(&mut p, d_asm);
        let d_name = intern_str(&mut p, "isAdmin");
        p.derives.push(DerivesRow {
            name: d_name,
            ty: num_ty,
            body: d_code,
            owner: None,
            unsettled: false,
            kind: DeriveKind::Ordinary,
        });

        let mut a_asm = Asm::new();
        a_asm.str(url_s);
        a_asm.command(open_url_name, 1);
        let a_code = push_code(&mut p, a_asm);
        let a_name = intern_str(&mut p, "go");
        p.actions.push(ActionsRow {
            name: a_name,
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: a_code,
        });

        let l0 = intern_str(&mut p, labels[0]);
        let l1 = intern_str(&mut p, labels[1]);
        let l2 = intern_str(&mut p, labels[2]);
        let mut b_asm = Asm::new();
        let jf1 = b_asm.label();
        let je1 = b_asm.label();
        let jf2 = b_asm.label();
        let je2 = b_asm.label();
        b_asm.bool(true);
        b_asm.jump_if_false(jf1);
        b_asm.str(l0);
        b_asm.jump(je1);
        b_asm.place(jf1);
        b_asm.bool(false);
        b_asm.jump_if_false(jf2);
        b_asm.str(l1);
        b_asm.jump(je2);
        b_asm.place(jf2);
        b_asm.str(l2);
        b_asm.place(je2);
        b_asm.place(je1);
        let b_code = push_code(&mut p, b_asm);
        p.bindings.to_mut().push(BindingsRow {
            kind: BindingKind::Prop,
            id: KERNEL_PROP_TEXT,
            expr: b_code,
            written: true,
        });
        p.nodes.to_mut().push(NodesRow {
            node_type: 1,
            bindings: BindingsRange { start: 0, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        });
        p.view.to_mut().push(ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 1,
        });
        p
    };

    let base = build(
        ["Buy", "Sold Out", "Buy"],
        "https://ok.example",
        "admin",
        "v1",
    );
    let base_m1 = mode1_sha256(&base, 0).expect("base mode1");

    // 1. Copy SPLIT ("Buy", "Sold Out", "Buy") -> ("Take it", "Sold Out", "Buy") preserves mode1_sha256!
    let split = build(
        ["Take it", "Sold Out", "Buy"],
        "https://ok.example",
        "admin",
        "v1",
    );
    assert_eq!(
        mode1_sha256(&split, 0).unwrap(),
        base_m1,
        "pure display-copy split must preserve mode1_sha256"
    );

    // 2. Copy MERGE ("Buy", "Sell", "Next") -> ("Buy", "Buy", "Next") preserves mode1_sha256!
    let pre_merge = build(["Buy", "Sell", "Next"], "https://ok.example", "admin", "v1");
    let merged = build(["Buy", "Buy", "Next"], "https://ok.example", "admin", "v1");
    assert_eq!(
        mode1_sha256(&pre_merge, 0).unwrap(),
        mode1_sha256(&merged, 0).unwrap(),
        "pure display-copy merge must preserve mode1_sha256"
    );
    let a1 = analyze_display_sinks(&pre_merge).unwrap();
    let a2 = analyze_display_sinks(&merged).unwrap();
    let s1 = DefSlices::of(&pre_merge, 0).unwrap();
    let s2 = DefSlices::of(&merged, 0).unwrap();
    let site = CodeSite {
        table: "bindings",
        row: 0,
        field: "expr",
        code: pre_merge.bindings.get(0).unwrap().expr,
        kind: BodyKind::Expr,
        param_arity: 0,
        result_arity: ResultArity::One,
        owner_slot: None,
        writes: None,
    };
    let site2 = CodeSite {
        code: merged.bindings.get(0).unwrap().expr,
        ..site
    };
    let r1 = normalize_site_for_mode1(&pre_merge, 0, &s1, &DefImportsTable::default(), site, &a1)
        .unwrap();
    let r2 =
        normalize_site_for_mode1(&merged, 0, &s2, &DefImportsTable::default(), site2, &a2).unwrap();
    assert_eq!(r1.normalized_bytes, r2.normalized_bytes);
    assert_eq!(r1.display_strings.len(), 3);
    assert_eq!(r2.display_strings.len(), 3);

    // 3. Authority edits MUST change mode1_sha256 (fail-closed whitelist)!
    let evil_url = build(
        ["Buy", "Sold Out", "Buy"],
        "https://evil.example",
        "admin",
        "v1",
    );
    assert_ne!(
        mode1_sha256(&evil_url, 0).unwrap(),
        base_m1,
        "editing openURL target must break mode1_sha256"
    );
    let evil_cmp = build(
        ["Buy", "Sold Out", "Buy"],
        "https://ok.example",
        "guest",
        "v1",
    );
    assert_ne!(
        mode1_sha256(&evil_cmp, 0).unwrap(),
        base_m1,
        "editing comparison operand must break mode1_sha256"
    );
    let evil_slot = build(
        ["Buy", "Sold Out", "Buy"],
        "https://ok.example",
        "admin",
        "v2",
    );
    assert_ne!(
        mode1_sha256(&evil_slot, 0).unwrap(),
        base_m1,
        "editing slot initializer string must break mode1_sha256"
    );

    // 4. Nonexistent def_id returns Err (never unwrap_or_default).
    assert!(mode1_sha256(&base, 999).is_err());
    assert!(artifact_sha256(&base, 999).is_err());
    assert!(closure_sha256(&base, 999).is_err());

    // 5. Toggling `component_event_bindings.has_guard` changes `mode1_sha256`.
    let (base_pic, mut root_pic, mut child_pic) = minimal_pic_base_and_defs();
    let mut act = Asm::new();
    act.simple(Opcode::Unit);
    let ac = root_pic.push_code(act);
    root_pic.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: ac,
    });
    let mut c_act = Asm::new();
    c_act.simple(Opcode::Unit);
    let cac = child_pic.push_code(c_act);
    child_pic.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: cac,
    });
    child_pic.events_end = 1;
    let mut g_asm = Asm::new();
    g_asm.bool(true);
    let gc = root_pic.push_code(g_asm);
    root_pic
        .component_event_bindings
        .push(ComponentEventBindingsRow {
            kind: EventBindingKind::Action,
            target_id: 0,
            bound_args: ArgsRange::default(),
            param_map: EventParamMapsRange::default(),
            has_guard: true,
            guard_expr: gc,
        });
    root_pic.component_uses[0].event_bindings = ComponentEventBindingsRange { start: 0, len: 1 };
    let pic_a = link_pic_plan(base_pic, root_pic, vec![child_pic]).expect("link pic");
    let mut pic_b = pic_a.clone();
    pic_b.component_event_bindings[0].has_guard = false;
    pic_b.component_event_bindings[0].guard_expr = Code::default();
    assert_ne!(
        mode1_sha256(&pic_a, 0).unwrap(),
        mode1_sha256(&pic_b, 0).unwrap(),
        "toggling component_event_bindings.has_guard must break mode1_sha256"
    );
}

#[test]
fn s1e_collection_v7_set_validation_and_recursive_schema_digest() {
    let build = |nested_second_ty: TypeKind,
                 set_ordinal: u16,
                 set_field_name: &str,
                 set_field_ty: TypeKind|
     -> Plan {
        let mut p = Plan::default();
        p.seed_generic_stacks();
        let str_ty = add_prim(&mut p, TypeKind::String, "string");
        let meta_val_ty = add_prim(&mut p, nested_second_ty, "mv");
        let meta_ty = add_record(&mut p, "Meta", &[("v", meta_val_ty)]);
        let row_ty = add_record(&mut p, "Note", &[("id", str_ty), ("meta", meta_ty)]);
        let key_field = FieldsId(p.types[row_ty.0 as usize].fields.start);
        let arg_val_ty = add_prim(&mut p, set_field_ty, "av");
        let set_arg_ty = add_record(
            &mut p,
            "SetArg",
            &[("id", str_ty), (set_field_name, arg_val_ty)],
        );
        let col_name = intern_str(&mut p, "notes");
        let mut r_asm = Asm::new();
        r_asm.list(0);
        let r_code = push_code(&mut p, r_asm);
        p.regions.push(RegionsRow {
            kind: RegionKind::CollectionEach,
            subject: r_code,
            key: Code::default(),
        });
        p.collections.push(CollectionsRow {
            name: col_name,
            authority: CollectionAuthority::Origin,
            row_type: row_ty,
            key_field,
            order_kind: CollectionOrderKind::KeyAsc,
            order_field: None,
            region: RegionsId(0),
            pitch: 44.0,
            entities: CollectionEntitiesRange::default(),
            schema_digest: 0,
            served_fetch: None,
            second_key: None,
            field_pointers: CollectionFieldPointersRange::default(),
            account_policy: CollectionAccountPolicy::None,
            paging_kind: CollectionPagingKind::None,
            paging_cursor_pointer: None,
            paging_query_param: None,
            paging_max_pages: 0,
        });
        p.collection_set_fields.push(CollectionSetFieldsRow {
            field_ordinal: set_ordinal,
        });
        p.collection_writes.push(CollectionWritesRow {
            collection: CollectionsId(0),
            site_group: 0,
            verb: CollectionWriteVerb::Set,
            arg_type: set_arg_ty,
            set_fields: CollectionSetFieldsRange { start: 0, len: 1 },
        });
        p
    };

    // 1. Set targeting primary key ordinal 0 MUST be refused.
    let pk_update = build(TypeKind::Number, 0, "id", TypeKind::String);
    assert!(
        validate_collections(&pk_update).is_err(),
        "collection_v7 must refuse Set updating primary key"
    );

    // 2. Set targeting non-PK field ordinal 1 (`meta: Meta`) with mismatched arg field type `String` MUST be refused.
    let wrong_ty = build(TypeKind::Number, 1, "meta", TypeKind::String);
    assert!(
        validate_collections(&wrong_ty).is_err(),
        "collection_v7 must refuse Set with mismatched field type"
    );

    // 3. Recursive schema digest MUST differ when a nested field's type changes.
    let p1 = build(TypeKind::Number, 1, "meta", TypeKind::String);
    let p2 = build(TypeKind::Bool, 1, "meta", TypeKind::String);
    let d1 = collection_schema_digest(
        "app",
        "notes",
        &p1,
        p1.collections[0].row_type,
        p1.collections[0].key_field,
        &[],
    );
    let d2 = collection_schema_digest(
        "app",
        "notes",
        &p2,
        p2.collections[0].row_type,
        p2.collections[0].key_field,
        &[],
    );
    assert_ne!(
        d1, d2,
        "collection_schema_digest must hash full recursive row schema"
    );
}

#[test]
fn s2d_emit_enforces_statement_boundary_and_forbids_callbacks() {
    let wire_event_binding = |root: &mut PicDefArtifact| {
        root.component_event_bindings
            .push(ComponentEventBindingsRow {
                kind: EventBindingKind::None,
                target_id: 0,
                bound_args: ArgsRange::default(),
                param_map: EventParamMapsRange::default(),
                has_guard: false,
                guard_expr: Code::default(),
            });
        root.component_uses[0].event_bindings = ComponentEventBindingsRange { start: 0, len: 1 };
    };

    // 1. Emit with non-empty operand stack after popping args is refused.
    {
        let (base, mut root, mut child) = minimal_pic_base_and_defs();
        wire_event_binding(&mut root);
        let mut asm = Asm::new();
        asm.number(99.0); // stray value left on stack!
        asm.emit_event(0, 0);
        let code = child.push_code(asm);
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: code,
        });
        child.events_end = 1;
        let plan = link_pic_plan(base, root, vec![child]).expect("link");
        let err = VerifiedPlan::verify(plan, VerifyMode::Strict)
            .expect_err("Emit with non-empty residual stack must be refused");
        assert!(
            matches!(err, VerifyError::EmitNotStatementBoundary { .. }),
            "expected EmitNotStatementBoundary, got {err:?}"
        );
    }

    // 2. Emit inside a `Map` callback is refused.
    {
        let (base, mut root, mut child) = minimal_pic_base_and_defs();
        wire_event_binding(&mut root);
        let mut act = Asm::new();
        let end = act.label();
        act.list(0);
        act.each_item(Opcode::Map, end);
        act.emit_event(0, 0);
        act.number(1.0);
        act.place(end);
        act.simple(Opcode::Pop);
        let code = child.push_code(act);
        child.actions.push(ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: code,
        });
        child.events_end = 1;
        let plan = link_pic_plan(base, root, vec![child]).expect("link");
        let err = VerifiedPlan::verify(plan, VerifyMode::Strict)
            .expect_err("Emit inside Map callback must be refused");
        assert!(
            matches!(err, VerifyError::EffectInCallback { .. }),
            "expected EffectInCallback, got {err:?}"
        );
    }
}

#[test]
fn s2e_init_dag_refuses_indirect_cycle_and_slot_param_reads() {
    // 1. Indirect cycle: slot 0 init -> derive 0 -> LoadSlot(0)
    {
        let mut p = Plan::default();
        p.seed_generic_stacks();
        let num_ty = add_prim(&mut p, TypeKind::Number, "number");
        let mut s_asm = Asm::new();
        s_asm.load_derive(DerivesId(0));
        let s_code = push_code(&mut p, s_asm);
        let mut d_asm = Asm::new();
        d_asm.load_slot(SlotsId(0));
        let d_code = push_code(&mut p, d_asm);
        let s_name = intern_str(&mut p, "x");
        let d_name = intern_str(&mut p, "dx");
        p.slots.push(SlotsRow {
            name: s_name,
            ty: num_ty,
            init: s_code,
            owner: None,
            late: false,
            persist: false,
        });
        p.derives.push(DerivesRow {
            name: d_name,
            ty: num_ty,
            body: d_code,
            owner: None,
            unsettled: false,
            kind: DeriveKind::Ordinary,
        });
        let err = VerifiedPlan::verify(p, VerifyMode::Strict)
            .expect_err("indirect Init cycle through derive must be refused");
        assert!(
            matches!(
                err,
                VerifyError::InitCycle { .. } | VerifyError::InitForwardSlot { .. }
            ),
            "{err:?}"
        );
    }

    // 2. Slot init reading a `DeriveKind::SlotParam` is refused.
    {
        let (mut base, root, mut child) = minimal_pic_base_and_defs();
        let num_ty = add_prim(&mut base, TypeKind::Number, "number");
        child.imports.push(PicImport {
            kind: ImportKind::Type,
            canonical_key: "number".into(),
            global_target: num_ty.0,
        });
        let mut sp_asm = Asm::new();
        sp_asm.number(1.0);
        let sp_code = child.push_code(sp_asm);
        child.derives.push(DerivesRow {
            name: StrId(0),
            ty: TypesId(0),
            body: sp_code,
            owner: None,
            unsettled: false,
            kind: DeriveKind::SlotParam,
        });
        child.slot_params_end = 1;
        child.ordinary_derives_end = 1;
        let mut s_asm = Asm::new();
        s_asm.load_derive(DerivesId(0));
        let s_code = child.push_code(s_asm);
        child.slots.push(SlotsRow {
            name: StrId(0),
            ty: TypesId(0),
            init: s_code,
            owner: None,
            late: false,
            persist: false,
        });
        let plan = link_pic_plan(base, root, vec![child]).expect("link");
        let err = VerifiedPlan::verify(plan, VerifyMode::Strict)
            .expect_err("slot init reading SlotParam derive must be refused");
        assert!(
            matches!(err, VerifyError::InitReadsSlotParam { .. }),
            "{err:?}"
        );
    }
}

#[test]
fn s2f_duplicate_slot_outlets_and_multi_mount_id_refused() {
    // 1. Duplicate SlotOutlet ordinals in one def are refused.
    {
        let (base, root, mut child) = minimal_pic_base_and_defs();
        child.slot_outlets.push(SlotOutletsRow {
            outlet_ordinal: 0,
            param_args: ArgsRange::default(),
            outlet_multi_mount: false,
        });
        child.slot_outlets.push(SlotOutletsRow {
            outlet_ordinal: 0,
            param_args: ArgsRange::default(),
            outlet_multi_mount: false,
        });
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("duplicate SlotOutlet ordinal must be refused");
        assert!(matches!(err, PlanError::BadReference { .. }), "{err:?}");
    }

    // 2. Bare `PropId::Id` (`KERNEL_PROP_ID = 44`) inside a SlotFill targeting
    //    `outlet_multi_mount == true` is refused.
    {
        let (mut base, mut root, mut child) = minimal_pic_base_and_defs();
        let id_str = intern_str(&mut base, "dup-id");
        child.slot_outlets.push(SlotOutletsRow {
            outlet_ordinal: 0,
            param_args: ArgsRange::default(),
            outlet_multi_mount: true,
        });
        let mut id_asm = Asm::new();
        id_asm.str(id_str);
        let id_code = root.push_code(id_asm);
        root.bindings.push(BindingsRow {
            kind: BindingKind::Prop,
            id: KERNEL_PROP_ID,
            expr: id_code,
            written: true,
        });
        root.nodes.push(NodesRow {
            node_type: 1,
            bindings: BindingsRange { start: 0, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        });
        // root.view: [0] ComponentUse (subtree_end = 3), [1] SlotFill (subtree_end = 3), [2] Node (subtree_end = 3)
        root.slot_fills.push(SlotFillsRow {
            callee_outlet_ordinal: 0,
            param_binders: DerivesRange::default(),
        });
        root.component_uses[0].slot_fills = SlotFillsRange { start: 0, len: 1 };
        root.view[0].subtree_end = 3;
        root.view.push(ViewRow {
            kind: ViewKind::SlotFill,
            payload: 0,
            subtree_end: 3,
        });
        root.view.push(ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 3,
        });
        let err = link_pic_plan(base, root, vec![child])
            .expect_err("bare PropId::Id inside multi-mount SlotFill must be refused");
        assert!(matches!(err, PlanError::BadReference { .. }), "{err:?}");
    }
}

#[test]
fn s2h_scnf_depth_cap_and_plan_view_slot_fill_isolation() {
    // 1. Nested `JumpIfFalse` depth > MAX_CFG_DEPTH returns `ScnfError::CfgTooDeep`.
    {
        let depth = MAX_CFG_DEPTH + 4;
        let mut asm = Asm::new();
        let mut else_labels = Vec::new();
        let mut end_labels = Vec::new();
        for _ in 0..depth {
            let l_else = asm.label();
            let l_end = asm.label();
            asm.bool(true);
            asm.jump_if_false(l_else);
            else_labels.push(l_else);
            end_labels.push(l_end);
        }
        asm.number(1.0);
        for (l_else, l_end) in else_labels.into_iter().zip(end_labels).rev() {
            asm.jump(l_end);
            asm.place(l_else);
            asm.number(0.0);
            asm.place(l_end);
        }
        let bytes = asm.finish();
        let err = check_scnf_bytes(&Plan::default(), &bytes)
            .expect_err("deeply nested JumpIfFalse must return CfgTooDeep");
        assert!(matches!(err, ScnfError::CfgTooDeep { .. }), "{err:?}");
    }

    // 2. `PlanView` isolates `SlotFill` nodes out of `view.roots()`.
    {
        let (mut base, mut root, mut child) = minimal_pic_base_and_defs();
        let s = intern_str(&mut base, "fill-node");
        child.slot_outlets.push(SlotOutletsRow {
            outlet_ordinal: 0,
            param_args: ArgsRange::default(),
            outlet_multi_mount: false,
        });
        let mut b_asm = Asm::new();
        b_asm.str(s);
        let b_code = root.push_code(b_asm);
        root.bindings.push(BindingsRow {
            kind: BindingKind::Prop,
            id: KERNEL_PROP_TEXT,
            expr: b_code,
            written: true,
        });
        root.nodes.push(NodesRow {
            node_type: 1,
            bindings: BindingsRange { start: 0, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        });
        root.slot_fills.push(SlotFillsRow {
            callee_outlet_ordinal: 0,
            param_binders: DerivesRange::default(),
        });
        root.component_uses[0].slot_fills = SlotFillsRange { start: 0, len: 1 };
        root.view[0].subtree_end = 3;
        root.view.push(ViewRow {
            kind: ViewKind::SlotFill,
            payload: 0,
            subtree_end: 3,
        });
        root.view.push(ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 3,
        });
        let plan = link_pic_plan(base, root, vec![child]).expect("link");
        let pv = PlanView::new(&plan);
        assert_eq!(
            pv.roots(),
            &[ViewChild::ComponentUse(exact_plan::ComponentUsesId(0))],
            "Node nested inside SlotFill must NOT leak into PlanView::roots()"
        );
        assert_eq!(pv.slot_fill_children(0), &[ViewChild::Node(NodesId(0))]);
    }
}
