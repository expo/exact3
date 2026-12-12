//! Plan-level capability selection for macOS Core products (`LLP 1252`, `LLP 1258.001`, `P9`).

use crate::MacosAppConfig;
use exact_apple_tool::{
    build::{scene_catalogue, CapturedInputs, CoreArchivePlan},
    selection,
};
use exact_plan::Plan;
use exact_schema::{NodeType, PropId};

/// Resolved single-archive build selection for a macOS Core product (`P11`).
#[derive(Clone, Debug)]
pub struct SelectedPlan {
    pub archive_plan: CoreArchivePlan,
    pub typography: bool,
    pub custom_fonts: bool,
    pub native_hints: bool,
    pub scene_admission: bool,
    pub appearance: bool,
    pub visual_effects: bool,
    pub snap: bool,
    pub scroll: bool,
    pub viewport: bool,
    pub field: bool,
    pub textarea: bool,
    pub form_controls: bool,
    pub tab_strips: bool,
    pub choice_states: bool,
    pub vectors: bool,
    pub transport: bool,
    pub clock: bool,
    pub frame_timers: bool,
    pub heading: bool,
    pub test_identifiers: bool,
    pub router: bool,
    pub menus: bool,
    pub tooltips: bool,
    pub dialogs: bool,
    pub dialog_commands: bool,
    pub shortcuts: bool,
    pub context_menus: bool,
    pub multi_window: bool,
    pub host_commands: bool,
    pub nav_chrome: bool,
    pub hrefs: bool,
    pub material: bool,
    pub box_shadow: bool,
    pub hover: bool,
    pub field_keys: bool,
    pub video: bool,
    pub webview: bool,
    pub worlds: bool,
    pub origin: bool,
    pub workspace: bool,
    pub captured: Option<CapturedInputs>,
    pub styled_measure: bool,
    pub worker_engine: bool,
    pub no_std: bool,
    pub tier2: bool,
}

/// Target triple for native Apple Silicon / Intel macOS builds.
pub fn macos_target_triple() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64-apple-darwin"
    } else {
        "aarch64-apple-darwin"
    }
}

/// Swift target triple for `xcrun --sdk macosx swiftc`.
pub fn swift_target_triple(minimum_os: &str) -> String {
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "arm64"
    };
    format!("{arch}-apple-macos{minimum_os}")
}

fn plan_uses_form_controls(plan: &Plan) -> bool {
    plan.nodes.iter().any(|n| {
        if n.node_type != NodeType::Control as u8 {
            return false;
        }
        let ty = n
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .filter(|b| b.kind == exact_plan::BindingKind::Prop && b.id == PropId::Type as u16)
            .last()
            .and_then(|b| {
                let (bytes, _) = plan.read_code(plan.code(b.expr));
                let mut r = exact_plan::bytes::Reader::new(bytes);
                let op = r.u8().ok().and_then(exact_plan::Opcode::from_wire)?;
                if op == exact_plan::Opcode::Str {
                    r.u32().ok().map(|s| plan.str(exact_plan::StrId(s)))
                } else {
                    None
                }
            });
        !matches!(ty, Some("button" | "progress"))
    })
}

// The scene carries the role and selection, but no per-node appearance override.
// Leave a plan with custom tab faces in charge of its own presentation.
fn plan_uses_tab_strips(plan: &Plan) -> bool {
    use exact_plan::BindingKind;
    if !plan_uses_prop(plan, PropId::AccessibilitySelected) {
        return false;
    }
    let mut has_group = false;
    for node in plan.nodes.iter() {
        for role in node
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .filter(|b| b.kind == BindingKind::Prop && b.id == PropId::AccessibilityRole as u16)
        {
            let name = selection::literal_string(plan, role.expr);
            if matches!(name, Some("tablist" | "tab") | None) {
                if node.bindings.iter().any(|id| {
                    let b = plan.binding(id);
                    b.kind == BindingKind::Style
                        && b.id == exact_schema::StyleId::Appearance as u16
                        && selection::literal_string(plan, b.expr) != Some("auto")
                }) {
                    return false;
                }
                has_group |= name != Some("tab");
            }
        }
    }
    has_group
}

fn plan_uses_prop(plan: &Plan, prop: PropId) -> bool {
    plan.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Prop && b.id == prop as u16)
}

/// Select the single staticlib archive, scene catalogue, and Swift feature flags for `plan`.
pub fn select_for_plan(plan: &Plan, config: &MacosAppConfig, release: bool) -> SelectedPlan {
    let vectors = selection::native(plan, "Svg");
    let images = selection::native(plan, "Image") || vectors;
    let custom_fonts = exact_core_link::plan_uses_custom_fonts(plan);
    let typography =
        selection::typography(plan) || exact_core_link::plan_uses_font_typography(plan);
    let host_commands = exact_core_link::plan_uses_host_commands(plan);
    let multi_window =
        exact_core_link::plan_uses_open_window(plan) || !plan.route_windows.is_empty();
    let scene_admission = selection::native(plan, "Head")
        || selection::landmarks(plan)
        || selection::colour_scopes(plan)
        || exact_core_link::plan_uses_set_scheme(plan);
    let appearance = selection::appearance(plan);
    let visual_effects = selection::visual_effects(plan);
    let snap = selection::snap(plan);
    let dialog_commands = exact_core_link::dialog_commands_required(plan);
    let context_popover = plan_uses_prop(plan, PropId::ContextPopover);
    let context_menus = context_popover
        || plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Contextmenu);
    let tooltips = plan_uses_prop(plan, PropId::Title);
    let menus = plan_uses_prop(plan, PropId::MenuPlacement)
        || plan_uses_prop(plan, PropId::AccessibilityKeyShortcuts);
    let shortcuts = plan_uses_prop(plan, PropId::AccessibilityKeyShortcuts);
    let dialogs = selection::alerts(plan) || dialog_commands || context_popover;
    let form_controls = plan_uses_form_controls(plan);
    let nav_chrome = selection::navigation_chrome(plan);
    let hrefs = selection::hrefs(plan);
    let material = exact_core_link::plan_uses_material(plan);
    let box_shadow = exact_core_link::plan_uses_box_shadow(plan);
    let webview = crate::reader::selected(plan);
    let video = exact_core_link::plan_uses_video(plan);
    let viewport = selection::viewport(plan);
    let hover = plan
        .handlers
        .iter()
        .any(|h| h.event == exact_plan::EventKind::Hover);
    let field_keys = plan.handlers.iter().any(|h| {
        matches!(
            h.event,
            exact_plan::EventKind::Key | exact_plan::EventKind::Focus | exact_plan::EventKind::Blur
        )
    });
    let has_secure_field = plan.nodes.iter().any(|n| {
        n.node_type == NodeType::TextInput as u8
            && n.bindings.iter().any(|id| {
                let b = plan.binding(id);
                b.kind == exact_plan::BindingKind::Prop
                    && PropId::from_wire(b.id) == Some(PropId::Type)
            })
    });
    let native_hints = config.store
        || selection::native_hints(plan)
        || has_secure_field
        || menus
        || tooltips
        || scene_admission
        || dialogs
        || form_controls
        || shortcuts
        || context_menus
        || host_commands
        || visual_effects
        || snap
        || nav_chrome
        || hrefs
        || material
        || box_shadow
        || webview
        || video
        || viewport
        || hover
        || field_keys;
    let scroll = selection::native(plan, "Scroll");
    let field = selection::native(plan, "Field");
    let textarea = selection::textarea(plan);
    let tier2 = selection::needs_tier2_text(plan);
    let heading = selection::heading(plan);
    let test_identifiers = selection::test_identifiers(plan);
    let router = plan.router.is_some();
    let clock = selection::clock(plan);
    let frame_timers = plan.timers.iter().any(|t| t.frame);
    let captured = CapturedInputs::for_plan(
        plan,
        clock || dialog_commands,
        scroll,
        false,
        dialogs || form_controls || context_menus || hover || field_keys || hrefs,
    );
    let transport = !plan.fetches.is_empty();
    let piece = match captured {
        Some(c) if c.clock || scroll || hover || field_keys || dialog_commands => "inputs",
        Some(_) => "shown",
        None if transport => "transport",
        None => "session",
    };
    let catalogue = scene_catalogue(vectors, scene_admission, native_hints, typography, images);
    let development = !release;
    let ibex_carrier = (!config.store || !config.store_sources.is_empty())
        && exact_core_plan::has_app_sources(plan);
    let archive_plan = CoreArchivePlan {
        target: macos_target_triple().to_owned(),
        deployment_target: Some(config.minimum_os.clone()),
        development,
        catalogue,
        piece: piece.to_owned(),
        images,
        worlds: false,
        tier2,
        gestures: false,
        tier2_stress_lab: false,
        literal_colours: true,
        debug_info: release,
        appkit_host: true,
        host_requires_std: webview
            || custom_fonts
            || multi_window
            || host_commands
            || test_identifiers,
        ibex_carrier,
        mac_store: config.store.then(|| "store.rs".into()),
        mac_store_sources: if config.store && config.store_sources.is_empty() {
            exact_core_plan::app_sources(plan)
        } else {
            config.store_sources.clone()
        },
    };
    let no_std = archive_plan.uses_no_std();
    // Every selected entry must accept a WorkerSession. Companions with
    // direct engine access stay on the ordinary captured session.
    let worker_engine = config.worker_engine
        && release
        && scroll
        && !no_std
        && exact_core_plan::lists::uses_window(plan)
        && !plan.handlers.iter().any(|handler| {
            matches!(
                handler.event,
                exact_plan::EventKind::Reachstart
                    | exact_plan::EventKind::Reachend
                    | exact_plan::EventKind::Scroll
            )
        })
        && !transport
        && !router
        && !multi_window
        && !host_commands
        && !images
        && !custom_fonts
        && !tier2
        && !video
        && !webview
        && !dialogs
        && !context_menus
        && !hover
        && !form_controls
        && !hrefs
        && !nav_chrome
        && config.workspace.is_none()
        && !archive_plan
            .mac_store_sources
            .iter()
            .any(|n| n == "discardDraft");
    SelectedPlan {
        worker_engine,
        archive_plan,
        typography,
        custom_fonts,
        native_hints,
        scene_admission,
        appearance,
        visual_effects,
        snap,
        scroll,
        viewport,
        field,
        textarea,
        form_controls,
        tab_strips: plan_uses_tab_strips(plan),
        choice_states: [
            PropId::AccessibilityChecked,
            PropId::AccessibilityPressed,
            PropId::AccessibilitySelected,
        ]
        .into_iter()
        .any(|id| plan_uses_prop(plan, id)),
        vectors,
        transport,
        clock,
        frame_timers,
        heading,
        test_identifiers,
        router,
        menus,
        tooltips,
        dialogs,
        dialog_commands,
        shortcuts,
        context_menus,
        multi_window,
        host_commands,
        nav_chrome,
        hrefs,
        material,
        box_shadow,
        hover,
        field_keys,
        video,
        webview,
        worlds: false,
        origin: false,
        workspace: config.workspace.is_some(),
        captured,
        styled_measure: !no_std,
        no_std,
        tier2,
    }
}

/// Full-capability selection for the cached dynamic-core `ExactDevHost.app` template.
pub(crate) fn dynamic_dev_selection(minimum_os: &str) -> SelectedPlan {
    SelectedPlan {
        worker_engine: false,
        archive_plan: CoreArchivePlan {
            target: macos_target_triple().to_owned(),
            deployment_target: Some(minimum_os.to_owned()),
            development: true,
            catalogue: "rust-vectors-admission-images".to_owned(),
            piece: "inputs".to_owned(),
            images: true,
            worlds: false,
            tier2: false,
            gestures: false,
            tier2_stress_lab: false,
            literal_colours: true,
            debug_info: false,
            appkit_host: true,
            host_requires_std: true,
            ibex_carrier: false,
            mac_store: None,
            mac_store_sources: Vec::new(),
        },
        typography: true,
        custom_fonts: true,
        native_hints: true,
        scene_admission: true,
        appearance: true,
        visual_effects: true,
        snap: true,
        scroll: true,
        viewport: true,
        field: true,
        textarea: true,
        form_controls: true,
        tab_strips: true,
        choice_states: true,
        vectors: true,
        transport: true,
        clock: true,
        frame_timers: true,
        heading: true,
        test_identifiers: true,
        router: true,
        menus: true,
        tooltips: true,
        dialogs: true,
        dialog_commands: true,
        shortcuts: true,
        context_menus: true,
        multi_window: true,
        host_commands: true,
        nav_chrome: true,
        hrefs: true,
        material: true,
        box_shadow: true,
        hover: true,
        field_keys: true,
        video: true,
        webview: false,
        worlds: false,
        origin: false,
        workspace: true,
        captured: Some(CapturedInputs {
            clock: true,
            shown: true,
        }),
        styled_measure: true,
        no_std: false,
        tier2: false,
    }
}
