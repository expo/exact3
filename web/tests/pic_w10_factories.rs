//! W1 and W10 scaling gate tests for Format-7 PIC Web factories, memoized static HTML,
//! and incremental byte-identical linking (`LLP 1228.002` D3.2, S3; `LLP 1227.003` D4, D5.3).

use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::asm::Asm;
use exact_plan::digests::artifact_sha256;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::{
    ArgsRange, ArgsRow, BindingKind, BindingsRange, BindingsRow, ComponentDefsId,
    ComponentEventBindingsRange, ComponentUsesRow, DeriveKind, DerivesRange, DerivesRow,
    HandlersRange, ImportKind, NodesRow, Opcode, Plan, SlotFillsRange, SlotFillsRow,
    SlotOutletsRow, SlotsRow, StrId, TypeKind, TypesId, TypesRow, ViewKind, ViewRow,
};
use exact_static_web::pic_factories::{
    compile_pic_web, count_nested_closures_ge, PicWebOptions, HOIST_FILL_BYTE_LIMIT,
    MAX_BODY_SPAN_RATIO,
};

fn base_plan_with_strings(extra_strings: &[&str]) -> Plan {
    let mut plan = Plan::default();
    plan.seed_generic_stacks();
    let _ = plan.strings.push("");
    for &s in extra_strings {
        let _ = plan.strings.push(s);
    }
    plan.types.push(TypesRow {
        kind: TypeKind::String,
        elem: None,
        fields: Default::default(),
        name: StrId(0),
    });
    plan.types.push(TypesRow {
        kind: TypeKind::Number,
        elem: None,
        fields: Default::default(),
        name: StrId(0),
    });
    plan
}

fn find_str(plan: &Plan, s: &str) -> u32 {
    for i in 0..plan.strings.len() {
        if plan.str(StrId(i as u32)) == s {
            return i as u32;
        }
    }
    panic!("string {s:?} not in pool");
}

fn push_text_node(
    art: &mut PicDefArtifact,
    def_id: u32,
    plan: &Plan,
    text: &str,
    style_color: Option<&str>,
) -> u32 {
    let b_start = art.bindings.len() as u32;
    let text_code = {
        let mut a = Asm::new();
        let idx = if def_id == 0 {
            find_str(plan, text)
        } else {
            let sid = find_str(plan, text);
            add_or_find_import(art, ImportKind::Str, format!("str:{text}"), sid)
        };
        a.str(StrId(idx));
        art.push_code(a)
    };
    art.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: PropId::Text as u16,
        expr: text_code,
        written: false,
    });
    if let Some(color) = style_color {
        let color_code = {
            let mut a = Asm::new();
            let idx = if def_id == 0 {
                find_str(plan, color)
            } else {
                let sid = find_str(plan, color);
                add_or_find_import(art, ImportKind::Str, format!("str:{color}"), sid)
            };
            a.str(StrId(idx));
            art.push_code(a)
        };
        art.bindings.push(BindingsRow {
            kind: BindingKind::Style,
            id: StyleId::TextColor as u16,
            expr: color_code,
            written: false,
        });
    }
    let b_len = art.bindings.len() as u32 - b_start;
    let nid = art.nodes.len() as u32;
    art.nodes.push(NodesRow {
        node_type: NodeType::Text as u8,
        bindings: BindingsRange {
            start: b_start,
            len: b_len,
        },
        handlers: HandlersRange { start: 0, len: 0 },
        surface: None,
    });
    nid
}

fn add_or_find_import(
    art: &mut PicDefArtifact,
    kind: ImportKind,
    key: String,
    global_target: u32,
) -> u32 {
    let mut ordinal = 0u32;
    for imp in &art.imports {
        if imp.kind == kind {
            if imp.canonical_key == key && imp.global_target == global_target {
                return ordinal;
            }
            ordinal += 1;
        }
    }
    art.imports.push(PicImport {
        kind,
        canonical_key: key,
        global_target,
    });
    ordinal
}

fn make_interactive_def(
    plan: &Plan,
    def_id: u32,
    label: &str,
    child_defs: &[(u32, u32)], // (child_global_def_id, anchor_id)
) -> PicDefArtifact {
    let mut art = PicDefArtifact::default();
    let ty_num_imp = add_or_find_import(&mut art, ImportKind::Type, "ty:num".into(), 1);
    let slot_name_imp = add_or_find_import(
        &mut art,
        ImportKind::Str,
        format!("str:{label}"),
        find_str(plan, label),
    );
    let init_code = {
        let mut a = Asm::new();
        a.number(0.0);
        art.push_code(a)
    };
    art.slots.push(SlotsRow {
        name: StrId(slot_name_imp),
        ty: TypesId(ty_num_imp),
        init: init_code,
        owner: None,
        late: false,
        persist: false,
    });
    let root_nid = art.nodes.len() as u32;
    art.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange { start: 0, len: 0 },
        handlers: HandlersRange { start: 0, len: 0 },
        surface: None,
    });
    let txt_nid = push_text_node(&mut art, def_id, plan, label, Some("#111"));
    let total_view_entries = 2 + child_defs.len() as u32;
    art.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: root_nid,
        subtree_end: total_view_entries,
    });
    art.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: txt_nid,
        subtree_end: 2,
    });
    for &(child_def, anchor) in child_defs {
        let def_imp = add_or_find_import(
            &mut art,
            ImportKind::Def,
            format!("def:{child_def:04}"),
            child_def,
        );
        let uid = art.component_uses.len() as u32;
        art.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(def_imp),
            args: ArgsRange { start: 0, len: 0 },
            anchor_id: anchor,
            capture_layout: ArgsRange { start: 0, len: 0 },
            event_bindings: ComponentEventBindingsRange { start: 0, len: 0 },
            slot_fills: SlotFillsRange { start: 0, len: 0 },
        });
        let next_pos = art.view.len() as u32 + 1;
        art.view.push(ViewRow {
            kind: ViewKind::ComponentUse,
            payload: uid,
            subtree_end: next_pos,
        });
    }
    art.canonicalize_imports();
    art
}

fn make_root_calling(child_uses: &[(u32, u32)]) -> PicDefArtifact {
    let mut root = PicDefArtifact::default();
    root.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange { start: 0, len: 0 },
        handlers: HandlersRange { start: 0, len: 0 },
        surface: None,
    });
    root.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1 + child_uses.len() as u32,
    });
    for &(target_def, anchor) in child_uses {
        let uid = root.component_uses.len() as u32;
        root.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(target_def),
            args: ArgsRange { start: 0, len: 0 },
            anchor_id: anchor,
            capture_layout: ArgsRange { start: 0, len: 0 },
            event_bindings: ComponentEventBindingsRange { start: 0, len: 0 },
            slot_fills: SlotFillsRange { start: 0, len: 0 },
        });
        let next_pos = root.view.len() as u32 + 1;
        root.view.push(ViewRow {
            kind: ViewKind::ComponentUse,
            payload: uid,
            subtree_end: next_pos,
        });
    }
    root
}

/// W10 Control A: Flat vs 6-level chained 3× reuse DAG (exact same 6 declarations and 18 uses).
/// Syntactic expansion blows up 81×–243×; PIC stays <= 2.0× on PlanBytes, WebJsBytes, and work_ops,
/// and editing leaf C5 produces byte-identical output to a clean build with zero ancestor cascade.
#[test]
fn w10_control_a_flat_vs_six_level_chained_reuse_and_incremental_byte_identity() {
    let labels = ["C0", "C1", "C2", "C3", "C4", "C5", "C5_edited", "#111"];
    let base_flat = base_plan_with_strings(&labels);
    let base_chained = base_plan_with_strings(&labels);

    // Flat (depth 2): Root calls each of C0..C5 3 times (6 defs, 18 uses total).
    let mut flat_uses = Vec::new();
    let mut anchor = 1u32;
    for d in 1u32..=6 {
        for _ in 0..3 {
            flat_uses.push((d, anchor));
            anchor += 1;
        }
    }
    let flat_root = make_root_calling(&flat_uses);
    let flat_defs: Vec<_> = (0..6)
        .map(|i| make_interactive_def(&base_flat, (i + 1) as u32, labels[i], &[]))
        .collect();
    let flat_plan = link_pic_plan(base_flat, flat_root, flat_defs).expect("link flat plan");

    // Chained (depth 6): Root -> 3× C0 -> 3× C1 -> 3× C2 -> 3× C3 -> 3× C4 -> 3× C5 (6 defs, 18 uses total!).
    let chained_root = make_root_calling(&[(1, 1), (1, 2), (1, 3)]);
    let mut chained_defs = Vec::with_capacity(6);
    for i in 0..6 {
        let def_id = (i + 1) as u32;
        let children: Vec<(u32, u32)> = if i < 5 {
            vec![(def_id + 1, 1), (def_id + 1, 2), (def_id + 1, 3)]
        } else {
            vec![]
        };
        chained_defs.push(make_interactive_def(
            &base_chained,
            def_id,
            labels[i],
            &children,
        ));
    }
    let chained_plan =
        link_pic_plan(base_chained, chained_root, chained_defs.clone()).expect("link chained plan");

    let flat_bytes = flat_plan.encode().len();
    let chained_bytes = chained_plan.encode().len();
    let flat_web = compile_pic_web(&flat_plan, PicWebOptions::default()).expect("flat web");
    let chained_web =
        compile_pic_web(&chained_plan, PicWebOptions::default()).expect("chained web");

    let plan_ratio = chained_bytes as f64 / flat_bytes as f64;
    let js_ratio = chained_web.metrics.js_bytes as f64 / flat_web.metrics.js_bytes as f64;
    let work_ratio = chained_web.metrics.work_ops as f64 / flat_web.metrics.work_ops as f64;
    assert!(
        plan_ratio <= 2.0,
        "W10 Control A PlanBytes ratio exceeded 2.0×: chained={chained_bytes} flat={flat_bytes} ({plan_ratio:.2}×)"
    );
    assert!(
        js_ratio <= 2.0,
        "W10 Control A WebJsBytes ratio exceeded 2.0×: chained={} flat={} ({js_ratio:.2}×)",
        chained_web.metrics.js_bytes,
        flat_web.metrics.js_bytes
    );
    assert!(
        work_ratio <= 2.0,
        "W10 Control A work_ops ratio exceeded 2.0×: chained={} flat={} ({work_ratio:.2}×)",
        chained_web.metrics.work_ops,
        flat_web.metrics.work_ops
    );
    assert_eq!(chained_web.metrics.defs_emitted, 6);
    assert!(chained_web.metrics.js_byte_law_holds);
    assert_eq!(chained_web.metrics.nested_closures_ge_4096_bytes, 0);
    assert!(chained_web.metrics.body_span_ratio <= MAX_BODY_SPAN_RATIO);

    // Incremental private leaf edit on C5: relinking cached C0..C4 + new C5 matches clean build
    // byte-for-byte, and C0..C4 artifact_sha256 digests remain 100% unchanged!
    let orig_digests: Vec<[u8; 32]> = (1..=6)
        .map(|d| artifact_sha256(&chained_plan, d).unwrap())
        .collect();

    let base_inc = base_plan_with_strings(&labels);
    let mut inc_defs = chained_defs;
    inc_defs[5] = make_interactive_def(&base_inc, 6, "C5_edited", &[]);
    let inc_plan = link_pic_plan(
        base_inc,
        make_root_calling(&[(1, 1), (1, 2), (1, 3)]),
        inc_defs,
    )
    .expect("incremental relink");

    // Clean build from scratch of the same edited program.
    let base_clean = base_plan_with_strings(&labels);
    let mut clean_defs = Vec::with_capacity(6);
    for i in 0..6 {
        let def_id = (i + 1) as u32;
        let lbl = if i == 5 { "C5_edited" } else { labels[i] };
        let children: Vec<(u32, u32)> = if i < 5 {
            vec![(def_id + 1, 1), (def_id + 1, 2), (def_id + 1, 3)]
        } else {
            vec![]
        };
        clean_defs.push(make_interactive_def(&base_clean, def_id, lbl, &children));
    }
    let clean_plan = link_pic_plan(
        base_clean,
        make_root_calling(&[(1, 1), (1, 2), (1, 3)]),
        clean_defs,
    )
    .expect("clean build");

    assert_eq!(
        inc_plan.encode(),
        clean_plan.encode(),
        "incremental leaf edit must match clean build byte-for-byte"
    );
    for d in 1..=5 {
        assert_eq!(
            artifact_sha256(&inc_plan, d).unwrap(),
            orig_digests[(d - 1) as usize],
            "private leaf edit must NOT cascade to ancestor def {d}"
        );
    }
    assert_ne!(
        artifact_sha256(&inc_plan, 6).unwrap(),
        orig_digests[5],
        "edited leaf def 6 must change its own artifact_sha256"
    );

    // Seeded W1 failure: expanding 3^5 = 243 unshared copies blows up PlanBytes far past 2.0×.
    let base_seeded = base_plan_with_strings(&labels);
    let seeded_uses: Vec<(u32, u32)> = (1u32..=243).map(|i| (i, i)).collect();
    let seeded_defs: Vec<_> = (1u32..=243)
        .map(|i| make_interactive_def(&base_seeded, i, "C5", &[]))
        .collect();
    let seeded_plan = link_pic_plan(base_seeded, make_root_calling(&seeded_uses), seeded_defs)
        .expect("seeded expanded plan");
    let seeded_ratio = seeded_plan.encode().len() as f64 / flat_bytes as f64;
    assert!(
        seeded_ratio > 2.0,
        "seeded exponential expansion must violate the 2.0× Control A bound (got {seeded_ratio:.2}×)"
    );
}

/// W10 Control B: Distinct-module linear scaling across N = 16, 64, 256 defs.
#[test]
fn w10_control_b_distinct_module_linear_scaling() {
    let mut works = Vec::new();
    for &n in &[16usize, 64, 256] {
        let mut names = vec!["#111".to_string()];
        for i in 0..n {
            names.push(format!("Mod_{i:03}"));
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let base = base_plan_with_strings(&refs);
        let uses: Vec<(u32, u32)> = (1..=n as u32).map(|i| (i, i)).collect();
        let defs: Vec<_> = (0..n)
            .map(|i| make_interactive_def(&base, (i + 1) as u32, &names[i + 1], &[]))
            .collect();
        let plan = link_pic_plan(base, make_root_calling(&uses), defs).expect("link N defs");
        assert_eq!(plan.pic_defs.len(), n + 1);
        let web = compile_pic_web(&plan, PicWebOptions::default()).expect("compile web N defs");
        assert_eq!(web.metrics.defs_emitted, n);
        assert!(web.metrics.js_byte_law_holds);
        works.push(web.metrics.work_ops);
    }
    let step1 = works[1] as f64 / works[0] as f64;
    let step2 = works[2] as f64 / works[1] as f64;
    assert!(
        step1 <= 5.0 && step2 <= 5.0,
        "W10 Control B linear scaling violated: N=16/64/256 works={works:?} ratios=({step1:.2}×, {step2:.2}×)"
    );
}

/// W10 Control C + D3.2 + D4:
/// (1) 200-row zero-JS static page memoizes in O(N) with 0 B JS and zero refusal;
/// (2) interactive route over 32 KiB switches to shared `_cN` factories, hoists `>= 4,096 B`
///     `SlotFill` to top-level `_f0`, keys `data_split` by `CanonicalFramePath`, and obeys byte laws.
#[test]
fn w10_control_c_memoized_200_row_static_html_and_factory_hoisting_laws() {
    let long_payload = "x".repeat(4_200);
    let base_static = base_plan_with_strings(&["Row Item", "#222"]);

    // Pure-static card def (no slots/actions/handlers).
    let mut card = PicDefArtifact::default();
    let txt_nid = push_text_node(&mut card, 1, &base_static, "Row Item", Some("#222"));
    card.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: txt_nid,
        subtree_end: 1,
    });

    // 200 uses in Root -> zero-JS page!
    let uses_200: Vec<(u32, u32)> = (1u32..=200).map(|i| (1, i)).collect();
    let static_plan = link_pic_plan(
        base_static,
        make_root_calling(&uses_200),
        vec![card.clone()],
    )
    .expect("link 200-row static plan");
    let static_web =
        compile_pic_web(&static_plan, PicWebOptions::default()).expect("memoized 200-row HTML");
    assert_eq!(
        static_web.metrics.js_bytes, 0,
        "200-row pure static page must emit 0 B JS"
    );
    assert_eq!(static_web.metrics.memo_misses, 1);
    assert_eq!(
        static_web.metrics.memo_hits, 199,
        "200 identical uses must hit HTML memo cache 199 times"
    );
    assert_eq!(
        static_web.css.matches("[data-exact-d=\"1-0\"]").count(),
        1,
        "scoped CSS must be emitted once per (def_id, node_id)"
    );

    // Interactive route exceeding 32 KiB expanded bound with a >= 4,096 B SlotFill!
    let base_inter = base_plan_with_strings(&["Row Item", "#222", &long_payload, "label"]);
    let mut shell = PicDefArtifact::default();
    let ty_str = add_or_find_import(&mut shell, ImportKind::Type, "ty:str".into(), 0);
    let label_str = add_or_find_import(
        &mut shell,
        ImportKind::Str,
        "str:label".into(),
        find_str(&base_inter, "label"),
    );
    let unit_code = {
        let mut a = Asm::new();
        a.op(Opcode::Unit, &[]);
        shell.push_code(a)
    };
    shell.derives.push(DerivesRow {
        name: StrId(label_str),
        ty: TypesId(ty_str),
        body: unit_code,
        owner: None,
        unsettled: true,
        kind: DeriveKind::Prop,
    });
    shell.props_end = 1;
    shell.contexts_end = 1;
    shell.slot_params_end = 1;
    shell.ordinary_derives_end = 1;
    shell.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange { start: 0, len: 0 },
        handlers: HandlersRange { start: 0, len: 0 },
        surface: None,
    });
    shell.slot_outlets.push(SlotOutletsRow {
        outlet_ordinal: 0,
        param_args: ArgsRange { start: 0, len: 0 },
        outlet_multi_mount: false,
    });
    shell.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 2,
    });
    shell.view.push(ViewRow {
        kind: ViewKind::SlotOutlet,
        payload: 0,
        subtree_end: 2,
    });
    shell.canonicalize_imports();

    // Root uses `shell` 10 times with a 4,200-byte SlotFill on use 0 (expanded bound > 32 KiB).
    let mut root = PicDefArtifact::default();
    root.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange { start: 0, len: 0 },
        handlers: HandlersRange { start: 0, len: 0 },
        surface: None,
    });
    let big_txt = push_text_node(&mut root, 0, &base_inter, &long_payload, None);
    root.slot_fills.push(SlotFillsRow {
        callee_outlet_ordinal: 0,
        param_binders: DerivesRange { start: 0, len: 0 },
    });
    let arg_code = {
        let mut a = Asm::new();
        a.str(StrId(find_str(&base_inter, &long_payload)));
        root.push_code(a)
    };
    let mut root_view = vec![ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 0, // patched below
    }];
    for k in 0u32..10 {
        let arg_start = root.args.len() as u32;
        root.args.push(ArgsRow { expr: arg_code });
        let uid = root.component_uses.len() as u32;
        let fills = if k == 0 {
            SlotFillsRange { start: 0, len: 1 }
        } else {
            SlotFillsRange { start: 0, len: 0 }
        };
        root.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(1),
            args: ArgsRange {
                start: arg_start,
                len: 1,
            },
            anchor_id: 100 + k,
            capture_layout: ArgsRange { start: 0, len: 0 },
            event_bindings: ComponentEventBindingsRange { start: 0, len: 0 },
            slot_fills: fills,
        });
        let start_idx = root_view.len() as u32;
        if k == 0 {
            root_view.push(ViewRow {
                kind: ViewKind::ComponentUse,
                payload: uid,
                subtree_end: start_idx + 3,
            });
            root_view.push(ViewRow {
                kind: ViewKind::SlotFill,
                payload: 0,
                subtree_end: start_idx + 3,
            });
            root_view.push(ViewRow {
                kind: ViewKind::Node,
                payload: big_txt,
                subtree_end: start_idx + 3,
            });
        } else {
            root_view.push(ViewRow {
                kind: ViewKind::ComponentUse,
                payload: uid,
                subtree_end: start_idx + 1,
            });
        }
    }
    root_view[0].subtree_end = root_view.len() as u32;
    root.view = root_view;

    let inter_plan = link_pic_plan(base_inter, root, vec![shell]).expect("link interactive route");
    let inter_web = compile_pic_web(
        &inter_plan,
        PicWebOptions {
            force_interactive_route: true,
            ..Default::default()
        },
    )
    .expect("compile interactive route");

    assert!(
        inter_web.metrics.expanded_html_bound > 32 * 1024,
        "expanded bound should exceed 32 KiB: {}",
        inter_web.metrics.expanded_html_bound
    );
    assert_eq!(inter_web.metrics.defs_emitted, 1);
    assert_eq!(
        inter_web.metrics.hoisted_fills, 1,
        ">= 4,096 B SlotFill must hoist to a top-level sibling function _f0"
    );
    assert!(inter_web.js.contains("function _c1(s,f,p,ev,fl,cur)"));
    assert!(inter_web.js.contains("function _f0(s,f,p,ev,cur)"));
    assert_eq!(
        inter_web.metrics.nested_closures_ge_4096_bytes, 0,
        "zero nested closures >= 4,096 B permitted"
    );
    assert!(inter_web.metrics.body_span_ratio <= MAX_BODY_SPAN_RATIO);
    assert!(inter_web.metrics.js_byte_law_holds);
    assert!(
        inter_web.data_split.contains_key("u100") && inter_web.data_split.contains_key("u109"),
        "data_split payloads must be keyed by CanonicalFramePath anchors: {:?}",
        inter_web.data_split.keys().collect::<Vec<_>>()
    );

    // Seeded W1 refusal: an unhoisted 4,200-byte nested closure is caught by the scanner!
    let seeded_bad_js = format!(
        "function outer(){{var h=function(){{return \"{}\";}};return h;}}",
        "y".repeat(HOIST_FILL_BYTE_LIMIT + 64)
    );
    assert_eq!(
        count_nested_closures_ge(&seeded_bad_js, HOIST_FILL_BYTE_LIMIT),
        1,
        "seeded >= 4,096 B nested closure must be detected"
    );
}
