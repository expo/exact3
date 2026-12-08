//! W1 verification suite for `LLP 1229.004` D2 / S1(c):
//! - Complete transitive `pic_def_requires_component_frames` (covering `context_providers`
//!   and `Opcode::LoadEnv` even with zero `component_uses` / `slots`);
//! - `requires_component_frames` hashed into `EnvelopeManifest::envelope_digest()`;
//! - Fail-closed `COMPONENT_FRAMES` admission across `admit_client`, `session_for_client`,
//!   `ScreenTemplate::compile_for_client`, `PushHub::subscribe_for_client` (connect & reconnect),
//!   and `RemoteRegion::admit_component_frames`;
//! - 1:1 `pic_defs[d].exported` <-> `sdui_exports` integrity + refusal of `slot_fills`/`event_bindings`;
//! - Export-qualified server action names (`Editor.save` vs `Profile.save`) keeping distinct signatures;
//! - Generated TypeScript SDK syntax & type accuracy (no stray `;` on 0-prop + slot exports,
//!   accurate `list`/`option`/`unit`/`Record` TS types) validated via `bun`.

use exact_core::sub_arena::SubArenaId;
use exact_kernel::{NodeType, PropId};
use exact_plan::asm::Asm;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport, SduiExportSpec};
use exact_plan::{
    ActionsRow, ArgsRange, BindingKind, BindingsRange, BindingsRow, ComponentDefsId,
    ComponentEventBindingsRange, ComponentEventBindingsRow, ComponentUsesRow, ContextProvidersRow,
    DeriveKind, DerivesId, DerivesRange, DerivesRow, EnvKey, EventBindingKind, EventParamMapsRange,
    FieldsRange, FieldsRow, ImportKind, NodesRow, ParamsRange, ParamsRow, Plan, RegionKind,
    RegionsId, RegionsRow, SlotFillsRange, SlotFillsRow, SlotOutletsRow, StackMemberKind,
    StackMembersRange, StackMembersRow, StacksRow, StrId, TypeKind, TypesId, TypesRow, ViewKind,
    ViewRow, WritesRange,
};
use exact_sdui_host::RemoteRegion;
use exact_sdui_server::contract_screen::compile_plan_to_screen;
use exact_sdui_server::push::PushHub;
use exact_sdui_server::sdk::ClientCapabilities;
use exact_sdui_server::ScreenTemplate;
use std::process::Command;

fn base_plan() -> (
    Plan,
    TypesId,
    TypesId,
    TypesId,
    TypesId,
    TypesId,
    TypesId,
    TypesId,
) {
    let mut base = Plan::default();
    base.kernel_schema_digest = exact_kernel::SCHEMA_DIGEST;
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
        base.stack_members
            .push(StackMembersRow { kind, family: None });
        base.stacks.push(StacksRow {
            members: StackMembersRange {
                start: i as u32,
                len: 1,
            },
        });
    }
    let intern = |p: &mut Plan, s: &str| {
        let id = StrId(p.strings.len() as u32);
        p.strings.push(s.to_owned());
        id
    };
    let s_str = intern(&mut base, "string");
    let s_int = intern(&mut base, "int");
    let s_unit = intern(&mut base, "unit");
    let s_opt = intern(&mut base, "option<string>");
    let s_list = intern(&mut base, "list<int>");
    let s_rec = intern(&mut base, "Note");
    let s_f = intern(&mut base, "id");
    let s_bool = intern(&mut base, "bool");

    let t_str = TypesId(0);
    let t_int = TypesId(1);
    let t_unit = TypesId(2);
    let t_opt = TypesId(3);
    let t_list = TypesId(4);
    let t_rec = TypesId(5);
    let t_bool = TypesId(6);

    base.fields.push(FieldsRow {
        name: s_f,
        ty: t_str,
    });
    base.types.extend([
        TypesRow {
            kind: TypeKind::String,
            elem: None,
            fields: FieldsRange::default(),
            name: s_str,
        },
        TypesRow {
            kind: TypeKind::Int,
            elem: None,
            fields: FieldsRange::default(),
            name: s_int,
        },
        TypesRow {
            kind: TypeKind::Unit,
            elem: None,
            fields: FieldsRange::default(),
            name: s_unit,
        },
        TypesRow {
            kind: TypeKind::Option,
            elem: Some(t_str),
            fields: FieldsRange::default(),
            name: s_opt,
        },
        TypesRow {
            kind: TypeKind::List,
            elem: Some(t_int),
            fields: FieldsRange::default(),
            name: s_list,
        },
        TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: FieldsRange { start: 0, len: 1 },
            name: s_rec,
        },
        TypesRow {
            kind: TypeKind::Bool,
            elem: None,
            fields: FieldsRange::default(),
            name: s_bool,
        },
    ]);
    (base, t_str, t_int, t_unit, t_opt, t_list, t_rec, t_bool)
}

fn build_context_or_env_pic_plan(with_context_provider: bool, with_load_env: bool) -> Plan {
    let (mut base, t_str, ..) = base_plan();
    let s_hello = StrId(base.strings.len() as u32);
    base.strings.push("hello");
    let s_theme = StrId(base.strings.len() as u32);
    base.strings.push("theme");

    let mut root = PicDefArtifact::default();
    root.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange::default(),
        handlers: exact_plan::HandlersRange::default(),
        surface: None,
    });
    root.component_uses.push(ComponentUsesRow {
        def: ComponentDefsId(1),
        args: ArgsRange::default(),
        anchor_id: 1,
        capture_layout: ArgsRange::default(),
        event_bindings: ComponentEventBindingsRange::default(),
        slot_fills: SlotFillsRange::default(),
    });
    root.view.extend([
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 2,
        },
    ]);

    let mut leaf = PicDefArtifact::default();
    leaf.exported = true;
    leaf.sdui_export = Some(SduiExportSpec {
        name: "LeafBanner".into(),
        prop_names: vec![],
        action_names: vec![],
    });
    leaf.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_hello".into(),
            global_target: s_hello.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_theme".into(),
            global_target: s_theme.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: t_str.0,
        },
    ]);
    leaf.canonicalize_imports();

    let mut text_a = Asm::new();
    if with_load_env {
        text_a.load_env(EnvKey::Locale);
    } else {
        text_a.str(StrId(0));
    }
    let text_c = leaf.push_code(text_a);
    if with_context_provider {
        let mut prov_a = Asm::new();
        prov_a.str(StrId(1));
        let prov_c = leaf.push_code(prov_a);
        leaf.derives.push(DerivesRow {
            name: StrId(1),
            ty: TypesId(0),
            body: prov_c,
            owner: None,
            kind: DeriveKind::Ordinary,
            unsettled: false,
        });
        leaf.ordinary_derives_end = 1;
        leaf.regions.push(RegionsRow {
            kind: RegionKind::WithContext,
            subject: prov_c,
            key: prov_c,
        });
        leaf.arms.push(exact_plan::ArmsRow {
            region: RegionsId(0),
        });
        leaf.context_providers.push(ContextProvidersRow {
            region: RegionsId(0),
            context_id: 0,
            value_derive: DerivesId(0),
        });
    }
    leaf.bindings.push(BindingsRow {
        kind: BindingKind::Prop,
        id: PropId::Text as u16,
        expr: text_c,
        written: false,
    });
    leaf.nodes.push(NodesRow {
        node_type: NodeType::Text as u8,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: exact_plan::HandlersRange::default(),
        surface: None,
    });
    if with_context_provider {
        leaf.view.extend([
            ViewRow {
                kind: ViewKind::Region,
                payload: 0,
                subtree_end: 3,
            },
            ViewRow {
                kind: ViewKind::Arm,
                payload: 0,
                subtree_end: 3,
            },
            ViewRow {
                kind: ViewKind::Node,
                payload: 0,
                subtree_end: 3,
            },
        ]);
    } else {
        leaf.view.push(ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 1,
        });
    }

    let linked = link_pic_plan(base, root, vec![leaf]).expect("link context/env PIC plan");
    Plan::decode(&linked.encode()).expect("decode plan")
}

#[test]
fn s1c_context_provider_and_load_env_fence_delivery_reconnect_and_digest() {
    let plain_plan = build_context_or_env_pic_plan(false, false);
    let ctx_plan = build_context_or_env_pic_plan(true, false);
    let env_plan = build_context_or_env_pic_plan(false, true);

    let plain_bundle = compile_plan_to_screen(&plain_plan, "s", "Plain", 1).unwrap();
    let ctx_bundle = compile_plan_to_screen(&ctx_plan, "s", "Ctx", 1).unwrap();
    let env_bundle = compile_plan_to_screen(&env_plan, "s", "Env", 1).unwrap();

    assert!(
        !plain_bundle.requires_component_frames,
        "pure leaf without context/env/slots/uses needs no COMPONENT_FRAMES"
    );
    assert!(
        ctx_bundle.requires_component_frames,
        "context_providers with 0 uses/slots MUST set requires_component_frames == true"
    );
    assert!(
        env_bundle.requires_component_frames,
        "Opcode::LoadEnv with 0 uses/slots MUST set requires_component_frames == true"
    );

    // `requires_component_frames` MUST hash into `EnvelopeManifest::envelope_digest()`!
    let mut m_false = plain_bundle.manifest.clone();
    let mut m_true = plain_bundle.manifest.clone();
    m_false.requires_component_frames = false;
    m_true.requires_component_frames = true;
    assert_ne!(
        m_false.envelope_digest(),
        m_true.envelope_digest(),
        "requires_component_frames must change envelope_digest"
    );

    // Fail-closed capability enforcement at delivery (`session_for_client`, `compile_for_client`),
    // `PushHub` connect + reconnect (`subscribe_for_client`), AND `RemoteRegion`!
    let caps_no = ClientCapabilities::from_header("X3RS");
    let caps_yes = ClientCapabilities::from_header("X3RS, COMPONENT_FRAMES");

    assert_eq!(
        ctx_bundle.session_for_client(caps_no).unwrap_err().code,
        "MISSING_COMPONENT_FRAMES"
    );
    let session = ctx_bundle
        .session_for_client(caps_yes)
        .expect("compatible client admitted");

    let mut tpl = ScreenTemplate::new("s", "Ctx", ctx_bundle.manifest.envelope_digest());
    tpl.requires_component_frames = true;
    assert_eq!(
        tpl.compile_for_client(1, caps_no).unwrap_err().code,
        "MISSING_COMPONENT_FRAMES"
    );
    tpl.compile_for_client(1, caps_yes).unwrap();

    let hub = PushHub::new();
    let epoch = hub.attach_session("orders", session);
    assert_eq!(
        hub.subscribe_for_client("orders", caps_no, None, None, 0)
            .err()
            .expect("must reject client missing COMPONENT_FRAMES")
            .code,
        "MISSING_COMPONENT_FRAMES",
        "initial connect without COMPONENT_FRAMES must be refused"
    );
    let _sub = hub
        .subscribe_for_client("orders", caps_yes, None, None, 0)
        .expect("initial connect with COMPONENT_FRAMES admitted");
    assert_eq!(
        hub.subscribe_for_client(
            "orders",
            caps_no,
            Some(epoch),
            Some(ctx_bundle.screen.skeleton_id),
            0
        )
        .err()
        .expect("reconnect dropping COMPONENT_FRAMES must fail")
        .code,
        "MISSING_COMPONENT_FRAMES",
        "reconnect dropping COMPONENT_FRAMES must be refused fail-closed"
    );

    let remote_no = RemoteRegion::new(
        SubArenaId(1),
        ctx_bundle.manifest.envelope_digest(),
        ["LeafBanner".to_string()],
        [],
    )
    .with_component_frames(false);
    assert_eq!(
        remote_no.admit_component_frames(ctx_bundle.requires_component_frames),
        Err("MISSING_COMPONENT_FRAMES")
    );
    let remote_yes = RemoteRegion::new(
        SubArenaId(1),
        ctx_bundle.manifest.envelope_digest(),
        ["LeafBanner".to_string()],
        [],
    )
    .with_component_frames(true);
    assert!(remote_yes
        .admit_component_frames(ctx_bundle.requires_component_frames)
        .is_ok());
}

#[test]
fn s1c_export_integrity_refusals_qualified_actions_and_validated_typescript_sdk() {
    let (mut base, t_str, t_int, t_unit, t_opt, t_list, t_rec, _t_bool) = base_plan();
    let intern = |p: &mut Plan, s: &str| {
        let id = StrId(p.strings.len() as u32);
        p.strings.push(s.to_owned());
        id
    };
    let s_save = intern(&mut base, "save");
    let s_title = intern(&mut base, "title");
    let s_age = intern(&mut base, "age");
    let s_tags = intern(&mut base, "tags");
    let s_note = intern(&mut base, "note");
    let s_opt_sub = intern(&mut base, "subtitle");
    let s_done = intern(&mut base, "done");

    let mut root = PicDefArtifact::default();
    root.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange::default(),
        handlers: exact_plan::HandlersRange::default(),
        surface: None,
    });
    for d in 2..=3u32 {
        root.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(d),
            args: ArgsRange::default(),
            anchor_id: d,
            capture_layout: ArgsRange::default(),
            event_bindings: ComponentEventBindingsRange::default(),
            slot_fills: SlotFillsRange::default(),
        });
    }
    root.view.extend([
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 3,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 1,
            subtree_end: 3,
        },
    ]);

    // Def 1 (`Editor`): props `(tags: list<int>, subtitle: option<string>, note: Note, done: unit)`
    // + action `save(title: string)`!
    let mut editor = PicDefArtifact::default();
    editor.exported = true;
    editor.sdui_export = Some(SduiExportSpec {
        name: "Editor".into(),
        prop_names: vec![
            "tags".into(),
            "subtitle".into(),
            "note".into(),
            "done".into(),
        ],
        action_names: vec!["save".into()],
    });
    editor.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_save".into(),
            global_target: s_save.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_title".into(),
            global_target: s_title.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_tags".into(),
            global_target: s_tags.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "3_sub".into(),
            global_target: s_opt_sub.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "4_note".into(),
            global_target: s_note.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "5_done".into(),
            global_target: s_done.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_str".into(),
            global_target: t_str.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "1_list".into(),
            global_target: t_list.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "2_opt".into(),
            global_target: t_opt.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "3_rec".into(),
            global_target: t_rec.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "4_unit".into(),
            global_target: t_unit.0,
        },
    ]);
    editor.canonicalize_imports();
    let mut ua = Asm::new();
    ua.simple(exact_plan::Opcode::Unit);
    let uc = editor.push_code(ua);
    editor.props_end = 4;
    editor.contexts_end = 4;
    editor.slot_params_end = 4;
    editor.ordinary_derives_end = 4;
    for (si, ti) in [(2u32, 1u32), (3, 2), (4, 3), (5, 4)] {
        editor.derives.push(DerivesRow {
            name: StrId(si),
            ty: TypesId(ti),
            body: uc,
            owner: None,
            kind: DeriveKind::Prop,
            unsettled: false,
        });
    }
    editor.params.push(ParamsRow {
        name: StrId(1),
        ty: TypesId(0),
    });
    editor.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange { start: 0, len: 1 },
        writes: WritesRange::default(),
        body: uc,
    });
    editor.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange::default(),
        handlers: exact_plan::HandlersRange::default(),
        surface: None,
    });
    editor.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });

    // Def 2 (`Profile`): ALSO declares action `save`, with DIFFERENT signature `save(age: int)`!
    let mut profile = PicDefArtifact::default();
    profile.exported = true;
    profile.sdui_export = Some(SduiExportSpec {
        name: "Profile".into(),
        prop_names: vec![],
        action_names: vec!["save".into()],
    });
    profile.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_save".into(),
            global_target: s_save.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_age".into(),
            global_target: s_age.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_int".into(),
            global_target: t_int.0,
        },
    ]);
    profile.canonicalize_imports();
    let mut ua2 = Asm::new();
    ua2.simple(exact_plan::Opcode::Unit);
    let uc2 = profile.push_code(ua2);
    profile.params.push(ParamsRow {
        name: StrId(1),
        ty: TypesId(0),
    });
    profile.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange { start: 0, len: 1 },
        writes: WritesRange::default(),
        body: uc2,
    });
    profile.nodes.push(NodesRow {
        node_type: NodeType::View as u8,
        bindings: BindingsRange::default(),
        handlers: exact_plan::HandlersRange::default(),
        surface: None,
    });
    profile.view.push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });

    // Def 3 (`SlotOnly`): 0 props + 1 slot outlet (tests zero stray leading `;` in TS interface!)
    let mut slot_only = PicDefArtifact::default();
    slot_only.exported = true;
    slot_only.sdui_export = Some(SduiExportSpec {
        name: "SlotOnly".into(),
        prop_names: vec![],
        action_names: vec![],
    });
    slot_only.slot_outlets.push(SlotOutletsRow {
        outlet_ordinal: 0,
        param_args: ArgsRange::default(),
        outlet_multi_mount: false,
    });
    slot_only.view.push(ViewRow {
        kind: ViewKind::SlotOutlet,
        payload: 0,
        subtree_end: 1,
    });

    let plan = link_pic_plan(base, root, vec![editor, profile, slot_only])
        .expect("link multi-export SDUI plan");
    let bundle = compile_plan_to_screen(&plan, "app", "App", 1).expect("compile screen");

    // 1. Export-qualified server actions keep `Editor.save` and `Profile.save` distinct!
    assert!(bundle
        .manifest
        .server_actions
        .contains(&"Editor.save".to_string()));
    assert!(bundle
        .manifest
        .server_actions
        .contains(&"Profile.save".to_string()));
    assert_eq!(
        bundle.manifest.server_action_params.get("Editor.save"),
        Some(&vec![("title".into(), "string".into())])
    );
    assert_eq!(
        bundle.manifest.server_action_params.get("Profile.save"),
        Some(&vec![("age".into(), "int".into())])
    );

    // 2. Generated TypeScript SDK has NO stray leading `;` and maps list/option/unit/Record accurately!
    let ts = bundle.typescript_sdk();
    assert!(
        ts.contains("export interface SlotOnlyProps { slot?: \"slot_0\" }"),
        "0-prop + 1-slot interface must NOT have stray leading `;`: {ts}"
    );
    assert!(
        ts.contains("tags: readonly (number)[]"),
        "list<int> must map to readonly (number)[]: {ts}"
    );
    assert!(
        ts.contains("subtitle: (string) | null"),
        "option<string> must map to (string) | null: {ts}"
    );
    assert!(
        ts.contains("note: Record<string, unknown>"),
        "Record must map to Record<string, unknown>: {ts}"
    );
    assert!(ts.contains("done: void"), "unit must map to void: {ts}");
    assert!(ts.contains("\"Editor.save\": { title: string };"));
    assert!(ts.contains("\"Profile.save\": { age: number };"));

    // 3. Validate generated TypeScript SDK via `bun` transpiler + runtime consumer check!
    let tmp = std::env::temp_dir().join("exact_sdui_sdk_1229_004.ts");
    let consumer = format!(
        r#"{ts}
const okEditor = islandEditor({{ tags: [1, 2], subtitle: null, note: {{ id: "n1" }}, done: undefined }});
const okSlot = islandSlotOnly({{ slot: "slot_0" }});
const okPayloadA: ActionPayloads["Editor.save"] = {{ title: "hi" }};
const okPayloadB: ActionPayloads["Profile.save"] = {{ age: 42 }};
console.log(JSON.stringify({{ e: okEditor.componentId, s: okSlot.componentId, a: okPayloadA.title, b: okPayloadB.age }}));
"#
    );
    std::fs::write(&tmp, &consumer).expect("write temp ts");
    let out = Command::new("bun")
        .arg(&tmp)
        .output()
        .expect("bun must execute generated TypeScript SDK");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        out.status.success(),
        "bun rejected valid TS consumer:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"e":"Editor","s":"SlotOnly","a":"hi","b":42}"#
    );

    // 4. Refuse missing `sdui_exports` (`INVALID_SDUI_EXPORT_MAP`), unsupported `slot_fills`,
    //    and unsupported `event_bindings`!
    let mut bad_export = plan.clone();
    bad_export.sdui_exports.pop();
    assert_eq!(
        compile_plan_to_screen(&bad_export, "x", "X", 1)
            .unwrap_err()
            .code,
        "INVALID_SDUI_EXPORT_MAP"
    );

    let mut bad_fills = plan.clone();
    bad_fills.slot_fills.push(SlotFillsRow {
        callee_outlet_ordinal: 0,
        param_binders: DerivesRange::default(),
    });
    bad_fills.component_uses[0].slot_fills = SlotFillsRange { start: 0, len: 1 };
    assert_eq!(
        compile_plan_to_screen(&bad_fills, "x", "X", 1)
            .unwrap_err()
            .code,
        "UNSUPPORTED_COMPONENT_SLOT_FILLS"
    );

    let mut bad_events = plan.clone();
    bad_events
        .component_event_bindings
        .push(ComponentEventBindingsRow {
            kind: EventBindingKind::Action,
            target_id: 0,
            bound_args: ArgsRange::default(),
            param_map: EventParamMapsRange::default(),
            has_guard: false,
            guard_expr: exact_plan::Code::default(),
        });
    bad_events.component_uses[0].event_bindings = ComponentEventBindingsRange { start: 0, len: 1 };
    assert_eq!(
        compile_plan_to_screen(&bad_events, "x", "X", 1)
            .unwrap_err()
            .code,
        "UNSUPPORTED_COMPONENT_EVENT_BINDINGS"
    );
}
