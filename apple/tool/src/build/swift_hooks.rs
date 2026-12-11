use std::fmt::Write;
#[path = "row_raster.rs"]
mod row_raster;
pub use row_raster::emit_row_raster_list_links;
pub(super) use row_raster::{
    attach_optional_bridges, worker_engine_enabled, WORKER_ENGINE_C_HEADER,
};
#[path = "window_hooks.rs"]
mod window_hooks;
pub(super) use window_hooks::{attach_development_sources, attach_navigation_hosts};

/// C header declarations for the opt-in `ibex3` app carrier (`exact-apple-session --features ibex-carrier`).
pub const IBEX_CARRIER_C_HEADER: &str = "\
void *exact_ibex_carrier_create(const uint8_t *, size_t, const uint8_t *, size_t);\n\
bool exact_ibex_carrier_call(void *, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t **, size_t *);\n\
const uint8_t *exact_ibex_carrier_error(void *, size_t *);\n\
void exact_ibex_carrier_free(void *);\n\
bool exact_ibex_carrier_pump_session(void *, void *);\n";

/// Delivery hooks for an app with `delivery.json`. They outrank the session view's private
/// generic fallbacks: a launch the host refuses runs the embedded plan (LLP 1172.014 E5).
const DELIVERY_HOOKS: &str = "\
func prepareScreenDeliveryPlan(_ screen: ScreenController) -> Data? {
  if DeliveryHost.attached(to: screen) == nil { DeliveryHost.attach(DeliveryHost.launchBundled(), to: screen) }
  return DeliveryHost.loadPlan(attachedTo: screen)
}
func prepareDeliveryHost(_ view: SessionView) {
  if DeliveryHost.attached(to: view) != nil { return }
  if let screen = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.keyWindow?.rootViewController as? ScreenController }).first(where: { DeliveryHost.attached(to: $0) != nil }) {
    DeliveryHost.transfer(from: screen, to: view)
    return
  }
  DeliveryHost.attach(DeliveryHost.launchBundled(), to: view)
}
func loadDeliveryPlan(_ view: SessionView) -> Data? {
  DeliveryHost.loadPlan(attachedTo: view)
}
func markDeliveryFirstPixel(_ view: SessionView) { DeliveryHost.attached(to: view)?.notifyFirstPixelAndScheduleHealth() }
func closeDeliveryHost(_ view: SessionView) { DeliveryHost.detach(from: view) }
";

/// Delivery hooks for an origin product with `delivery.json`: the start reads the active
/// release's envelope, and the mounted view takes the host for first pixel and the update check.
const ORIGIN_DELIVERY_HOOKS: &str = "\
func originDeliveryPlan(_ startup: OriginStartup) -> String? { DeliveryHost.originPlanPath(attachedTo: startup) }
func transferOriginDelivery(_ startup: OriginStartup, to view: SessionView) { DeliveryHost.transfer(from: startup, to: view) }
func closeOriginDelivery(_ startup: OriginStartup) { DeliveryHost.detach(from: startup) }
";

/// The delivery hooks of an account product's scene (`account_origin.rs`).
pub(super) fn account_delivery_hooks() -> String {
    super::account_origin::DELIVERY_HOOKS.to_owned()
}

/// Emit image-loader Swift hooks into `source` for test fixtures compiled without a session.
pub fn emit_image_loader_hooks(source: &mut String) {
    SwiftHooks {
        images: true,
        ..Default::default()
    }
    .emit(source);
}

/// C header declarations for the opt-in Tier-2 CoreText glyph renderer (`exact-apple-session --features tier2-text`).
pub const TIER2_TEXT_C_HEADER: &str = "\
const void *exact_session_font_ref(void *, uint32_t, uint32_t);\n\
uint64_t exact_session_tier2_invalidate_env(void *);\n";

/// C header declarations for the opt-in Tier-2 Stress Lab & benchmark (`exact-apple-session --features tier2-stress-lab`).
pub const TIER2_STRESS_LAB_C_HEADER: &str = "\
const uint8_t *exact_session_tier2_benchmark(void *, size_t *);\n\
size_t exact_tier2_benchmark_into(uint32_t, uint8_t *, size_t);\n\
const uint8_t *exact_session_stress_prepare(void *, uint32_t, size_t *);\n\
const uint8_t *exact_session_stress_reflow(void *, float, float, float, uint32_t, size_t *);\n";

#[path = "gesture_hooks.rs"]
mod gesture_hooks;
pub use gesture_hooks::GESTURE_BRIDGE_C_HEADER;
pub(super) use gesture_hooks::{plan_uses_gestures, plan_uses_reorder};

/// Returns `true` when `plan` binds any declarative gesture commit handler (`LLP 1215.003` D1, `LLP 1215.004`).
pub(super) fn plan_uses_gesture_commits(plan: &exact_plan::Plan) -> bool {
    use exact_plan::EventKind;
    plan.handlers.iter().any(|h| {
        matches!(
            h.event,
            EventKind::Swiperight
                | EventKind::Swipeleft
                | EventKind::Detentrelease
                | EventKind::Heightrelease
                | EventKind::Transformrelease
                | EventKind::Longpress
                | EventKind::Dblclick
                | EventKind::Panrelease
                | EventKind::Reorderdrop
        )
    })
}

impl SwiftHooks {
    pub(super) fn configure_window_hosts(
        &mut self,
        plan: &exact_plan::Plan,
        navigation: bool,
        in_app_abi: bool,
        styled: bool,
        development: bool,
        dynamic_core: bool,
    ) {
        self.window_host = navigation;
        self.in_app_abi = in_app_abi;
        self.in_app_styled = styled;
        self.route_split = !plan.route_splits.is_empty();
        self.modal_sheets = navigation
            && (self.resident
                || dynamic_core
                || plan.routes.iter().any(|r| {
                    matches!(
                        r.presentation,
                        exact_plan::RoutePresentation::Sheet
                            | exact_plan::RoutePresentation::ModalOnCompact
                    )
                }));
        self.route_splits = window_hooks::route_split_specs(plan);
        self.route_detents = window_hooks::route_detent_specs(plan);
        self.window_split_acceptance = navigation && development && self.route_split;
    }
}

/// Selects the prebuilt Rust scene catalogue directory name for an Apple build.
pub fn scene_catalogue(
    vectors: bool,
    scene_admission: bool,
    native_hints: bool,
    typography: bool,
    images: bool,
) -> String {
    let base = if vectors && scene_admission {
        "rust-vectors-admission"
    } else if vectors && native_hints {
        "rust-vectors-native"
    } else if vectors && typography {
        "rust-vectors-typography"
    } else if vectors {
        "rust-vectors"
    } else if scene_admission {
        "rust-admission"
    } else if native_hints {
        "rust-native"
    } else if typography {
        "rust-typography"
    } else {
        "rust"
    };
    if vectors && images {
        format!("{base}-images")
    } else {
        base.into()
    }
}

/// Builds the opt-in feature-enabled staticlib for plans that declare `gesture="..."` and/or
/// bundle an `app.ibc` carrier (`LLP 1215.002` D2, `LLP 1208` D4; P9: default prebuilt catalogues
/// never compile `exact-motion` or `exact-js-ibex`).
pub(super) fn optional_feature_archive_args(
    target: &str,
    catalogue: &str,
    piece: &str,
    gestures: bool,
    ibex_carrier: bool,
) -> (String, String, Vec<String>) {
    let suffix = match (gestures, ibex_carrier) {
        (true, true) => "gestures-ibex",
        (true, false) => "gestures",
        (false, true) => "ibex",
        (false, false) => unreachable!("optional_feature_archive requires at least one feature"),
    };
    let dir = format!("target/skelios/{catalogue}-{suffix}");
    let package = format!("exact-apple-{}", piece.replace('_', "-"));
    let mut features = Vec::new();
    let prefix = if piece == "session" || piece == "image_reports" {
        ""
    } else {
        "exact-apple-session/"
    };
    if gestures {
        features.push(format!("{prefix}gestures"));
    }
    if ibex_carrier {
        features.push(format!("{prefix}ibex-carrier"));
    }
    let joined_features = features.join(",");
    let mut args = super::strings(&[
        "rustc",
        "--locked",
        "-p",
        &package,
        "--features",
        &joined_features,
        "--release",
        "--lib",
        "--target",
        target,
        "--crate-type",
        "staticlib",
        "--target-dir",
        &dir,
        "--config",
        super::catalogue::RELEASE_CONFIG,
        "--message-format=json-render-diagnostics",
    ]);
    let mut cfgs = Vec::new();
    if catalogue.contains("vectors") {
        cfgs.push("'--cfg','exact_vectors'");
    }
    if catalogue.contains("admission") {
        cfgs.push(
            "'--cfg','exact_typography','--cfg','exact_native','--cfg','exact_scene_admission'",
        );
    } else if catalogue.contains("native") {
        cfgs.push("'--cfg','exact_typography','--cfg','exact_native'");
    } else if catalogue.contains("typography") {
        cfgs.push("'--cfg','exact_typography'");
    }
    if catalogue.ends_with("-images") {
        cfgs.push("'--cfg','exact_vector_images'");
    }
    if !cfgs.is_empty() {
        args.push("--config".into());
        args.push(format!("build.rustflags=[{}]", cfgs.join(",")));
    }
    (package, format!("exact_apple_{piece}"), args)
}

pub(super) fn optional_feature_session_archive(
    target: &str,
    catalogue: &str,
    piece: &str,
    gestures: bool,
    ibex_carrier: bool,
) -> crate::Result<std::path::PathBuf> {
    let (package, library, args) =
        optional_feature_archive_args(target, catalogue, piece, gestures, ibex_carrier);
    let messages = super::run("cargo", &args)?;
    super::core_product::artifact_archive(&messages, &library).ok_or_else(|| {
        crate::Failure::Internal(format!("Cargo did not report the {package} archive"))
    })
}

/// The delivery hooks of an app with `delivery.json` (LLP 1172.014): the session view's, and
/// for an origin product (`defersAppSession`) also its start's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DeliveryHooks {
    #[default]
    None,
    View,
    Origin,
    /// An account product's start, whose scene is the account origin's.
    Account,
}

/// Optional Swift host hooks emitted into generated `Links.swift`.
///
/// Unselected features and acceptance suites compile to `@inline(__always)` empty
/// methods so `-Osize -whole-module-optimization` removes their call sites without
/// scattering `#if` guards through `apple/swift/`.
#[derive(Default)]
pub(super) struct SwiftHooks {
    pub appearance: bool,
    pub heading: bool,
    pub text_styles: bool,
    pub typography: bool,
    pub button: bool,
    pub field: bool,
    pub field_input: bool,
    pub field_keys: bool,
    pub textarea: bool,
    pub native_hints: bool,
    pub vectors: bool,
    pub hrefs: bool,
    pub images: bool,
    pub video: bool,
    pub native_views: bool,
    pub select_control: bool,
    pub material: bool,
    pub box_shadow: bool,
    pub transform: bool,
    pub native_tab_bar: bool,
    pub custom_fonts: bool,
    pub hover: bool,
    pub visual_effects: bool,
    pub document_head: bool,
    pub test_identifiers: bool,
    pub scene_content: bool,
    pub scroll_only_automation_seed: bool,
    pub accessibility: bool,
    pub colour_scopes: bool,
    pub row_recycle: bool,
    pub row_raster: bool,
    pub worker_engine: bool,
    pub scroll: bool,
    pub scroll_touch: bool,
    pub viewport: bool,
    pub fold_env: bool,
    pub clock: bool,
    pub alerts: bool,
    pub captured_shown: bool,
    pub captured_clock: bool,
    pub canvas: bool,
    pub worlds: bool,
    pub world_surface: Option<String>,
    pub sdui: bool,
    pub canvas_field_events: bool,
    pub resident: bool,
    pub development: bool,
    pub observation: bool,
    pub simulator_nav_walk: bool,
    pub notes_acceptance: bool,
    pub tabs_acceptance: bool,
    pub navigation_acceptance: bool,
    pub appearance_acceptance: bool,
    pub alerts_acceptance: bool,
    pub fields_acceptance: bool,
    pub image_acceptance: bool,
    pub list_acceptance: bool,
    pub image_accessibility_acceptance: bool,
    pub accessibility_acceptance: bool,
    pub vector_acceptance: bool,
    pub scene_admission_acceptance: bool,
    pub canvas_acceptance: bool,
    pub captured_input_acceptance: bool,
    pub nested_paging_fixture: bool,
    pub dialog_access_fixture: bool,
    pub nav_pop_acceptance: bool,
    pub native_callback_acceptance: bool,
    pub ibex_carrier: bool,
    pub delivery: DeliveryHooks,
    /// The sign-in hooks of an app whose manifest signs in, for its callback (`auth.rs`).
    pub auth: Option<String>,
    pub gestures: bool,
    pub gesture_commits: bool,
    pub window_host: bool,
    pub in_app_abi: bool,
    pub in_app_styled: bool,
    pub route_split: bool,
    pub modal_sheets: bool,
    pub route_splits: Vec<(u32, u32, u32, u32)>,
    pub route_detents: Vec<(u32, Vec<String>)>,
    pub window_split_acceptance: bool,
    pub tier2_text: bool,
    pub tier2_stress_lab: bool,
}

/// The Swift function a host calls to create its session. A session keeps its turn
/// records when `keepTurnRecords` says so; a resident's constructor does that itself.
pub(super) fn create_app_session(create: &str, measure: &str, resident: bool) -> String {
    let (links, keep) = if resident {
        ("appLinks()", "")
    } else {
        (
            "appLinks(openAtCreation)",
            "if let made { keepTurnRecords(made) }; ",
        )
    };
    format!(
        "func createAppSession(_ b: UnsafePointer<UInt8>?, _ n: Int, _ id: UInt64, _ w: Float, _ h: Float, _ font: Float, _ openAtCreation: Bool = true) -> UnsafeMutableRawPointer? {{ let made = {create}(b,n,id,w,h,font,{measure},{links}); {keep}return made }}\n"
    )
}

pub(super) fn launch_hooks(
    marks: bool,
    audit: bool,
    transport: bool,
    origin_observation: bool,
    observed_unmarked: bool,
) -> String {
    let mut out = String::from("import UIKit\n");
    if !marks {
        let screen = if transport {
            "TransportScreen"
        } else {
            "UIViewController"
        };
        let delegate = if transport {
            "TransportAppDelegate"
        } else {
            "UIResponder"
        };
        let _ = writeln!(out, "typealias LaunchScreen = {screen}");
        let _ = writeln!(out, "typealias LaunchAppDelegate = {delegate}");
        out += if origin_observation {
            "@MainActor @inline(__always) func observeLaunchCommit(_ view: SessionView, _ revision: UInt64) { originEditApplied(view, revision) }\n"
        } else {
            "@inline(__always) func observeLaunchCommit(_ view: SessionView, _ revision: UInt64) {}\n"
        };
    } else if !audit {
        out += "@inline(__always) func readLaunchAudit(_ view: SessionView) {}\n";
    }
    if !transport {
        out += r#"@inline(__always) func prepareAppTransport(_ screen: ScreenController) {}
@inline(__always) func installAppTransport(_ screen: ScreenController, _ view: SessionView) {}
@inline(__always) func pumpAppTransport(_ view: SessionView) {}
@inline(__always) func openAppSession(_ view: SessionView, _ session: UnsafeMutableRawPointer, _ location: String, launching: Bool) -> Bool {
  let bytes = Array(location.utf8)
  return bytes.withUnsafeBufferPointer { exact_session_open(session, $0.baseAddress, $0.count) }
}
"#;
    }
    // An observed link without `LaunchMark.swift` calls nothing in its place.
    if observed_unmarked {
        out += "extension ScreenController { @inline(__always) func armLaunchMark() {} }\n";
        out += "extension FrameObserver { @inline(__always) func reportLaunchMark() {} }\n";
    }
    out
}

impl SwiftHooks {
    pub(super) fn has_acceptance(&self) -> bool {
        self.tabs_acceptance
            || self.navigation_acceptance
            || self.appearance_acceptance
            || self.alerts_acceptance
            || self.fields_acceptance
            || self.image_acceptance
            || self.list_acceptance
            || self.image_accessibility_acceptance
            || self.accessibility_acceptance
            || self.vector_acceptance
            || self.scene_admission_acceptance
            || self.canvas_acceptance
            || self.captured_input_acceptance
            || self.nested_paging_fixture
            || self.dialog_access_fixture
            || self.nav_pop_acceptance
            || self.native_callback_acceptance
            || self.window_split_acceptance
    }

    pub(super) fn emit(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "typealias PlatformControl = {}\ntypealias PlatformScroll = {}\ntypealias PlatformBox = {}\ntypealias PlatformLabel = {}",
            if self.appearance {
                "SceneControl"
            } else if self.scroll_touch {
                "PlainSceneTapControl"
            } else {
                "UIControl"
            },
            if self.appearance {
                "SceneScroll"
            } else if self.scroll_touch {
                "SceneTapScroll"
            } else {
                "UIScrollView"
            },
            if self.appearance {
                "SceneBox"
            } else {
                "UIView"
            },
            if self.typography {
                "TypographyLabel"
            } else if self.button || self.field {
                "ControlLabel"
            } else {
                "UILabel"
            }
        );
        if self.appearance {
            let base = if self.scroll_touch {
                "SceneTapScroll"
            } else {
                "UIScrollView"
            };
            let _ = writeln!(out, "typealias SceneScrollBase = {base}");
        }
        if self.scroll_touch {
            if self.appearance {
                out.push_str("extension SceneControl: SceneTapTarget {}\n");
            } else {
                out.push_str("final class PlainSceneTapControl: UIControl, SceneTapTarget {}\n");
            }
            if self.button {
                out.push_str("extension SceneButton: SceneTapTarget {}\n");
            }
            if self.hrefs {
                out.push_str("extension LinkTextControl: SceneTapTarget {}\n");
            }
        }
        if !self.row_recycle {
            out.push_str("typealias RowRecyclePlan = Void\ntypealias RecycledViews = Void\n");
        }
        if self.sdui {
            out.push_str("typealias ExactSduiHostRef = ExactSduiSessionBridge\n");
            out.push_str("@inline(__always) func makeExactSduiBridge(_ sessionId: UInt64, _ envelopeDigest: UInt64, _ viewportHeight: CGFloat) -> ExactSduiSessionBridge {\n");
            out.push_str("  ExactSduiSessionBridge(sessionId: sessionId, envelopeDigest: envelopeDigest, viewportHeight: viewportHeight)\n");
            out.push_str("}\n");
        } else {
            out.push_str("typealias ExactSduiHostRef = Void\n");
            out.push_str("@inline(__always) func makeExactSduiBridge(_ sessionId: UInt64, _ envelopeDigest: UInt64, _ viewportHeight: CGFloat) -> ExactSduiHostRef {}\n");
        }
        out.push_str("extension SessionView {\n");
        let _ = writeln!(
            out,
            "  @inline(__always) func controlFace(_ id: UInt32) {{ {} {} }}",
            if self.field { "fieldFace(id);" } else { "" },
            if self.button { "buttonFace(id)" } else { "" }
        );
        if !self.text_styles {
            out.push_str("  @inline(__always) func styledFont(_ id: UInt32, _ font: UIFont) -> UIFont { font }\n");
            out.push_str("  @inline(__always) func styleText(_ label: UILabel, _ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func applyLabel(_ label: UILabel, _ id: UInt32) {\n");
            out.push_str("    let f = platformFont(id); if label.font != f { label.font = f }\n");
            out.push_str(
                "    let t = snapshot?.text(id) ?? \"\"; if label.text != t { label.text = t }\n",
            );
            out.push_str("  }\n");
        }
        if !self.appearance {
            out.push_str("  @inline(__always) func style(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func refreshAppearance() {}\n");
            out.push_str("  @inline(__always) func mountOrder(_ roots: [UInt32]) -> [UInt32] { snapshot?.subtree(roots) ?? [] }\n");
        }
        let canvas_type = if self.worlds {
            "WorldView.self"
        } else if self.canvas {
            "SceneCanvas.self"
        } else {
            "nil"
        };
        let _ = writeln!(
            out,
            "  @inline(__always) func canvasViewType() -> UIView.Type? {{ {canvas_type} }}"
        );
        super::world::emit_swift_hooks(out, self.worlds, self.world_surface.as_deref());
        if self.tier2_text {
            out.push_str("  func tier2TextViewType(_ id: UInt32) -> UIView.Type? { (snapshot?.row(id, .glyphlines) as ExactSceneGlyphLines?) != nil ? GlyphTextView.self : nil }\n");
            out.push_str("  func isNonInteractiveTextView(_ view: UIView) -> Bool {\n");
            out.push_str("    if view is UILabel { return true }\n");
            out.push_str("    guard view is GlyphTextView else { return false }\n");
            out.push_str("    var cur = view.superview\n");
            out.push_str("    while let ancestor = cur {\n");
            out.push_str("      if ancestor is UIControl { return true }\n");
            out.push_str("      if ancestor === self { return false }\n");
            out.push_str("      cur = ancestor.superview\n");
            out.push_str("    }\n");
            out.push_str("    return false\n");
            out.push_str("  }\n");
            out.push_str("  func glyphTextFace(_ id: UInt32) { syncGlyphTextFace(id) }\n");
            out.push_str("  func addGlyphTextTouched(_ touched: inout Set<UInt32>, _ revision: Revision) { touched.formUnion(revision.glyph_lines.map(\\.node)) }\n");
            if self.tier2_stress_lab {
                out.push_str("  func runTier2BenchIfNeeded(_ raw: UnsafeMutableRawPointer) { runTier2BenchIfRequested(raw) }\n");
                out.push_str(
                    "  func bringTier2OverlayToFront() { bringTier2StressLabToFront() }\n",
                );
            } else {
                out.push_str("  @inline(__always) func runTier2BenchIfNeeded(_ raw: UnsafeMutableRawPointer) {}\n");
                out.push_str("  @inline(__always) func bringTier2OverlayToFront() {}\n");
            }
        } else {
            out.push_str("  @inline(__always) func tier2TextViewType(_ id: UInt32) -> UIView.Type? { nil }\n");
            out.push_str("  @inline(__always) func isNonInteractiveTextView(_ view: UIView) -> Bool { view is UILabel }\n");
            out.push_str("  @inline(__always) func glyphTextFace(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func addGlyphTextTouched(_ touched: inout Set<UInt32>, _ revision: Revision) {}\n");
            out.push_str("  @inline(__always) func resetRecycledGlyphText(_ view: UIView) {}\n");
            out.push_str("  @inline(__always) func runTier2BenchIfNeeded(_ raw: UnsafeMutableRawPointer) {}\n");
            out.push_str("  @inline(__always) func bringTier2OverlayToFront() {}\n");
        }
        if !self.heading {
            out.push_str("  @inline(__always) func headingFont(_ id: UInt32) -> UIFont? { nil }\n");
        }
        if self.gestures {
            let paint = if self.appearance { "layers[id]" } else { "nil" };
            let commit_arg = if self.gesture_commits {
                ", onCommit: { [weak self] nid, wire, payload in self?.dispatchGestureCommit(nid, wire, payload) }"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "  @MainActor func gestureFace(_ id: UInt32) {{ guard let view = views[id], let s = snapshot else {{ return }}; let row: ExactSceneGesture? = s.row(id, .gesture); let dsl: String? = row.map {{ _ in stringBytes {{ exact_snapshot_side_text(s.raw, SceneTable.gesture.rawValue, UInt64(id), $0) }} }}; ExactGestureBridge.sync(view, in: self, nodeId: UInt64(id), dsl: dsl, paintLayer: {paint}{commit_arg}, styleMask: row?.style_mask ?? 0, tx: Double(row?.tx ?? 0), ty: Double(row?.ty ?? 0), scale: Double(row?.scale ?? 1), rotate: Double(row?.rotate ?? 0), opacity: Double(row?.opacity ?? 1), height: Double(row?.height ?? 0)) }}"
            );
            let _ = writeln!(
                out,
                "  @MainActor func syncReorderScene() {{ ExactGestureBridge.syncReorder(in: self{}) }}",
                if self.gesture_commits {
                    ", onCommit: { [weak self] nid, wire, payload in self?.dispatchGestureCommit(nid, wire, payload) }"
                } else {
                    ""
                }
            );
            let _ = writeln!(
                out,
                "  @inline(__always) func reorderPaintLayer(_ id: UInt32) -> CALayer? {{ {paint} }}"
            );
            if self.row_recycle {
                out.push_str("  @MainActor func reorderEnqueueScroll(_ scroll: UIScrollView, interactive: Bool) { enqueueReorderAutoScroll(scroll, interactive: interactive) }\n");
            } else {
                out.push_str("  @inline(__always) func reorderEnqueueScroll(_ scroll: UIScrollView, interactive: Bool) {}\n");
            }
            if self.gesture_commits {
                out.push_str("  @MainActor func dispatchGestureCommit(_ nodeId: UInt64, _ wire: UInt32, _ payload: String) {\n");
                out.push_str("    guard let target = snapshot?.nativeTarget(UInt32(nodeId)), let kind = SceneNativeEvent(rawValue: wire) else {\n");
                out.push_str(
                    "      if wire == 17 { ExactGestureBridge.rejectReorderHold(in: self) }\n",
                );
                out.push_str("      return\n");
                out.push_str("    }\n");
                out.push_str(
                    "    let ok = nativeInput(target, kind, value: payload, reportError: false)\n",
                );
                out.push_str(
                    "    if wire == 17 && !ok { ExactGestureBridge.rejectReorderHold(in: self) }\n",
                );
                out.push_str("  }\n");
            }
            out.push_str("  @MainActor func resetRecycledGesture(_ view: UIView) { ExactGestureBridge.resetRecycled(view, in: self) }\n");
            let _ = writeln!(
                out,
                "  @MainActor func syncGestureBridge(_ id: UInt32, dsl: String?) {{ if let view = views[id] {{ ExactGestureBridge.sync(view, in: self, nodeId: UInt64(id), dsl: dsl, paintLayer: {paint}) }} }}"
            );
            out.push_str("  @MainActor func detachGestureBridge(_ id: UInt32) { if let view = views[id] { ExactGestureBridge.detach(view) } }\n");
            out.push_str("  @MainActor func detachAllGestureBridges() { views.values.forEach { ExactGestureBridge.detach($0) }; ExactGestureBridge.closeSession(self) }\n");
        } else {
            out.push_str("  @inline(__always) func gestureFace(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func syncReorderScene() {}\n");
            out.push_str("  @inline(__always) func resetRecycledGesture(_ view: UIView) {}\n");
            out.push_str(
                "  @inline(__always) func syncGestureBridge(_ id: UInt32, dsl: String?) {}\n",
            );
            out.push_str("  @inline(__always) func detachGestureBridge(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func detachAllGestureBridges() {}\n");
        }
        if self.gestures || self.transform {
            out.push_str("  @inline(__always) func frameView(_ v: UIView, _ f: CGRect) { if CATransform3DIsIdentity(v.layer.transform) { if v.frame != f { v.frame = f } } else { (v.bounds.size, v.center) = (f.size, CGPoint(x: f.midX, y: f.midY)) } }\n");
            out.push_str("  @inline(__always) func frameLayer(_ l: CALayer, _ f: CGRect) { if CATransform3DIsIdentity(l.transform) { if l.frame != f { l.frame = f } } else { (l.bounds.size, l.position) = (f.size, CGPoint(x: f.midX, y: f.midY)) } }\n");
        } else {
            out.push_str("  @inline(__always) func frameView(_ v: UIView, _ f: CGRect) { if v.frame != f { v.frame = f } }\n");
            out.push_str("  @inline(__always) func frameLayer(_ l: CALayer, _ f: CGRect) { if l.frame != f { l.frame = f } }\n");
        }
        self.emit_feature_hooks(out);
        self.emit_acceptance_hooks(out);
        out.push_str("}\n");
        self.emit_host_hooks(out);
    }

    fn emit_feature_hooks(&self, out: &mut String) {
        if self.vectors {
            out.push_str("  @inline(__always) func addVectorTouched(_ touched: inout Set<UInt32>, _ revision: Revision, _ snapshot: Snapshot) {\n");
            out.push_str("    touched.formUnion(vectorRoots(revision.vectors.map { $0.node }))\n");
            if self.vector_acceptance {
                out.push_str("    if seeded(\"vector-extra-work\") { touched.formUnion(vectorRoots(snapshot.all)) }\n");
            }
            out.push_str("  }\n");
        } else {
            out.push_str("  @inline(__always) func loadVectorsIfNeeded() throws {}\n");
            out.push_str("  @inline(__always) func vectorFace(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func addVectorTouched(_ touched: inout Set<UInt32>, _ revision: Revision, _ snapshot: Snapshot) {}\n");
        }
        if !self.vector_acceptance {
            out.push_str("  @inline(__always) func vectorAccessibilitySeed(_ view: UIView) {}\n");
        }
        if !self.hrefs {
            out.push_str("  @inline(__always) func hrefFace(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) @discardableResult func followHref(_ id: UInt32) -> Bool { false }\n");
        }
        if !self.images {
            out.push_str("  @inline(__always) func imageFace(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func refreshImages() {}\n");
        }
        if !self.hover {
            out.push_str(
                "  @inline(__always) func updateHover(_ view: UIView, _ node: ExactSceneNode) {}\n",
            );
        }
        if !self.visual_effects {
            out.push_str("  @inline(__always) func applyNativeAppearances(_ touched: Set<UInt32>, _ gates: Set<UInt32>) {}\n");
        }
        if !self.document_head {
            out.push_str("  @inline(__always) func presentDocumentTitle() {}\n");
            out.push_str("  @inline(__always) func updateDocumentTitle(whole: Bool, rootsChanged: Bool, reordered: [UInt32], revision: Revision) {}\n");
        }
        if !self.test_identifiers {
            out.push_str(
                "  @inline(__always) func testIdentifier(_ id: UInt32) -> String? { nil }\n",
            );
            out.push_str("  @inline(__always) func updateTestIdentifier(_ id: UInt32) {}\n");
            out.push_str("  @inline(__always) func syncTestIdentifiers(_ session: UnsafeMutableRawPointer) {}\n");
        }
        if !self.accessibility {
            out.push_str("  @inline(__always) func presentAccess(_ view: UIView, _ id: UInt32, inert: @autoclosure () -> Bool? = nil) {}\n");
            out.push_str("  @inline(__always) func announceModal() {}\n");
        }
        window_hooks::emit_session_hooks(
            out,
            self.window_host,
            self.in_app_abi,
            self.in_app_styled,
            self.resident,
            self.route_split,
            &self.route_splits,
            &self.route_detents,
        );
        self.emit_row_recycle_hooks(out);
        if !(self.scroll && self.viewport) {
            out.push_str("  @inline(__always) func locateScrollInset(_ id: UInt32, under parent: UIView) {}\n");
        }
        if !(self.scene_admission_acceptance && self.viewport) {
            out.push_str("  @inline(__always) func captureViewportFrame(_ revision: UInt64) {}\n");
        }
        if self.field {
            let listens = self.field_input
                || self.development
                || self.navigation_acceptance
                || self.captured_input_acceptance;
            let _ = writeln!(
                out,
                "  @inline(__always) func listensToFieldEdits() -> Bool {{ {listens} }}"
            );
            if self.field_input || self.captured_input_acceptance {
                out.push_str("  @inline(__always) func deliverFieldInput(_ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ delivered: String, _ capture: FieldCapture) {\n");
                if self.captured_shown || self.canvas_field_events {
                    out.push_str("    guard let shown = snapshot?.shown(target) else { settleFields(); return }\n");
                    out.push_str("    deliverText(shown, delivered, capture: capture)\n");
                } else {
                    out.push_str("    var target = target\n");
                    out.push_str("    let bytes = Array(delivered.utf8)\n");
                    out.push_str("    let queued = bytes.withUnsafeBufferPointer { exact_session_text(session, &target, $0.baseAddress, $0.count) }\n");
                    out.push_str("    if !queued { refuse(sessionError()) }\n");
                    out.push_str("    runPosted()\n");
                }
                out.push_str("  }\n");
            } else {
                out.push_str("  @inline(__always) func deliverFieldInput(_ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ delivered: String, _ capture: FieldCapture) {}\n");
            }
            if self.textarea {
                if self.field_keys {
                    out.push_str(
                        "  func clearTextInputHeldKeys(_ id: UInt32) { heldKeys = heldKeys.filter { $0.value != id } }\n",
                    );
                }
                if self.development {
                    out.push_str("  func clearTextInputPrivateCapture(_ id: UInt32) { privateFieldCaptures.remove(id) }\n");
                    if self.resident {
                        out.push_str("  func recordTextInputSink(_ target: ExactSceneTarget) { textSink?(target); hostWitness.delivered() }\n");
                    } else {
                        out.push_str("  func recordTextInputSink(_ target: ExactSceneTarget) { textSink?(target) }\n");
                    }
                }
                if self.native_hints {
                    out.push_str(
                        "  func applyTextInputHints(_ id: UInt32, _ input: TextInputView) -> Bool {\n\
                         \x20   guard let snapshot, let r: ExactSceneFieldHints = snapshot.row(id, .fieldhints) else { return false }\n\
                         \x20   let value = stringBytes { count in exact_snapshot_side_text(snapshot.raw, SceneTable.fieldhints.rawValue, UInt64(id), count) }\n\
                         \x20   let colour = r.coloured != 0 ? packedControlColour(r.light, r.dark) : nil\n\
                         \x20   input.textInputSetPlaceholder(value, colour: colour)\n\
                         \x20   return input.textInputApplyTraits(\n\
                         \x20     field_capitalization(r.capitalization),\n\
                         \x20     r.keyboard == 1 ? UIView(frame: .zero) : nil, field_keyboard(r.keyboard),\n\
                         \x20     field_returnkey(r.returnkey), fieldContent(r.content),\n\
                         \x20     r.correction_off != 0 ? .no : .default, r.spelling_off != 0 ? .no : .default,\n\
                         \x20     r.secure != 0)\n\
                         \x20 }\n",
                    );
                }
                if self.text_styles {
                    out.push_str(
                        "  func textInputAlignmentFor(_ id: UInt32) -> NSTextAlignment? { textStyle(id).map { $0.alignment == 0 ? .natural : textAlignment($0.alignment - 1) } ?? .natural }\n",
                    );
                }
                if self.typography {
                    out.push_str(
                        "  func applyTextInputDirection(_ id: UInt32, _ input: TextInputView) {\n\
                         \x20   switch writingDirection(id) {\n\
                         \x20   case .rightToLeft: input.semanticContentAttribute = .forceRightToLeft\n\
                         \x20   case .leftToRight: input.semanticContentAttribute = .forceLeftToRight\n\
                         \x20   default: input.semanticContentAttribute = .unspecified\n\
                         \x20   }\n\
                         \x20 }\n",
                    );
                }
            }
        }
        let sdui = self.sdui;
        let _ = writeln!(
            out,
            "  @inline(__always) func hasSduiBridge() -> Bool {{ {sdui} }}"
        );
        if self.sdui {
            out.push_str("  @inline(__always) func attachSduiBridgeIfSelected(_ sessionId: UInt64, _ envelopeDigest: UInt64) -> ExactSduiHostRef {\n");
            out.push_str("    ExactSduiSessionBridge(sessionId: sessionId, envelopeDigest: envelopeDigest, viewportHeight: bounds.height)\n");
            out.push_str("  }\n");
        } else {
            out.push_str("  @inline(__always) func attachSduiBridgeIfSelected(_ sessionId: UInt64, _ envelopeDigest: UInt64) -> ExactSduiHostRef {}\n");
        }
    }

    fn emit_acceptance_hooks(&self, out: &mut String) {
        let suites = [
            (self.tabs_acceptance, "--tabs-suite", "TabChecks"),
            (
                self.navigation_acceptance,
                "--navigation-suite",
                "NavigationChecks",
            ),
            (
                self.appearance_acceptance,
                "--appearance-suite",
                "AppearanceChecks",
            ),
            (self.alerts_acceptance, "--alerts-suite", "AlertChecks"),
            (self.fields_acceptance, "--fields-suite", "FieldChecks"),
            (self.image_acceptance, "--image-suite", "ImageProductChecks"),
            (self.list_acceptance, "--list-suite", "ListChecks"),
            (
                self.image_accessibility_acceptance,
                "--image-accessibility-suite",
                "MixedChecks",
            ),
            (
                self.accessibility_acceptance,
                "--accessibility-suite",
                "AccessibilityChecks",
            ),
            (
                self.window_split_acceptance,
                "--window-split-suite",
                "WindowSplitChecks",
            ),
        ];
        if suites.iter().any(|(enabled, _, _)| *enabled) {
            out.push_str("  func attachAcceptanceSuites() {\n");
            for (enabled, flag, class) in suites {
                if enabled {
                    let _ = writeln!(
                        out,
                        "    if acceptanceSuite({class}.self) == nil && CommandLine.arguments.contains(\"{flag}\") {{ acceptanceSuites.append({class}(self)) }}"
                    );
                }
            }
            out.push_str("  }\n");
        } else {
            out.push_str("  @inline(__always) func attachAcceptanceSuites() {}\n");
        }
        super::seed_patches::emit_release_session_stubs(
            out,
            !self.development && (self.has_acceptance() || self.simulator_nav_walk),
        );
        if self.navigation_acceptance && self.development {
            out.push_str("  @inline(__always) func allowZeroScrollSeed() -> Bool { seeded(\"chrome-zero-scroll\") }\n");
        } else {
            out.push_str("  @inline(__always) func allowZeroScrollSeed() -> Bool { false }\n");
        }
        if self.navigation_acceptance {
            out.push_str("  func notifyLateScrollFrame() { acceptanceSuite(NavigationChecks.self)?.captureFirstLateScrollFrame() }\n");
            out.push_str("  func notifyExternalHrefCompleted(_ destination: String, _ opened: Bool) { acceptanceSuite(NavigationChecks.self)?.externalCompleted(destination, opened) }\n");
        } else {
            out.push_str("  @inline(__always) func notifyLateScrollFrame() {}\n");
            out.push_str("  @inline(__always) func notifyExternalHrefCompleted(_ destination: String, _ opened: Bool) {}\n");
        }
        if self.list_acceptance {
            out.push_str("  func listPostsClose() -> Bool { acceptanceSuite(ListChecks.self)?.postsClose == true }\n");
            let armed = if self.clock {
                "wake.timer != nil"
            } else {
                "false"
            };
            let _ = writeln!(
                out,
                "  func recordListCloseWake() {{ acceptanceSuite(ListChecks.self)?.recordCloseWake({armed}) }}"
            );
        } else {
            out.push_str("  @inline(__always) func listPostsClose() -> Bool { false }\n");
            out.push_str("  @inline(__always) func recordListCloseWake() {}\n");
        }
        if self.images {
            if self.image_acceptance {
                out.push_str("  func configureImageMountProbe(_ view: SceneImageView) {\n");
                out.push_str(
                    "    let probe = acceptanceSuite(ImageProductChecks.self)?.mountProbe\n",
                );
                out.push_str("    view.mountProbe = probe\n");
                out.push_str("    probe?.configured(view)\n");
                out.push_str("  }\n");
            } else {
                out.push_str("  @inline(__always) func configureImageMountProbe(_ view: SceneImageView) {}\n");
            }
        }
        if self.canvas_acceptance {
            out.push_str("  var canvasPixels: ResidentCanvasPixels {\n");
            out.push_str("    if let existing = acceptanceSuite(ResidentCanvasPixels.self) { return existing }\n");
            out.push_str("    let created = ResidentCanvasPixels(self)\n");
            out.push_str("    acceptanceSuites.append(created)\n");
            out.push_str("    return created\n");
            out.push_str("  }\n");
            out.push_str(
                "  func prepareAcceptanceTraitsOnMount() { canvasPixels.prepareTraitsOnMount() }\n",
            );
            out.push_str("  func seedCanvasRevision(_ revision: inout Revision) {\n");
            out.push_str("    if canvasPixels.refuseNextDrawing(revision) { revision = Revision(exact_revision_wrong_base(revision.raw)!) }\n");
            out.push_str("  }\n");
            out.push_str("  func notifyCanvasPublished() { canvasPixels.published() }\n");
            out.push_str(
                "  func notifyCanvasRefused(_ error: Error) { canvasPixels.refused(error) }\n",
            );
        } else {
            if self.has_acceptance() {
                out.push_str("  @inline(__always) func prepareAcceptanceTraitsOnMount() {}\n");
            }
            out.push_str(
                "  @inline(__always) func seedCanvasRevision(_ revision: inout Revision) {}\n",
            );
            out.push_str("  @inline(__always) func notifyCanvasPublished() {}\n");
            out.push_str("  @inline(__always) func notifyCanvasRefused(_ error: Error) {}\n");
        }
        if self.canvas_acceptance && self.images && self.resident {
            out.push_str(
                "  func exerciseDeferredCanvasOpen() { canvasPixels.exerciseDeferredOpen() }\n",
            );
        } else {
            out.push_str("  @inline(__always) func exerciseDeferredCanvasOpen() {}\n");
        }
        if self.canvas_acceptance && self.images {
            out.push_str("  func notifyCanvasImageMountAcknowledged() { canvasPixels.acknowledgedImageMount() }\n");
        } else {
            out.push_str("  @inline(__always) func notifyCanvasImageMountAcknowledged() {}\n");
        }
    }

    fn emit_host_hooks(&self, out: &mut String) {
        if self.test_identifiers {
            if self.scroll_only_automation_seed {
                out.push_str(
                    "@available(iOS 17.0, *) extension SessionView {\n  func rootAutomationList(_ elements: [Any]) -> [Any] { automationList(elements) }\n}\n",
                );
            } else {
                let publisher = if self.scene_content {
                    "view is SceneContent"
                } else {
                    "false"
                };
                let _ = writeln!(
                    out,
                    "@inline(__always) func isSceneContentPublisher(_ view: UIView) -> Bool {{ {publisher} }}"
                );
                out.push_str(include_str!("../../../swift/AutomationList.swift"));
            }
            if self.scroll {
                out.push_str(include_str!("../../../swift/AutomationScroll.swift"));
            } else {
                out.push_str("@available(iOS 17.0, *) extension UIView {\n");
                out.push_str("  @inline(__always) func automationList(_ elements: [Any]) -> [Any] { elements }\n");
                out.push_str("}\n");
            }
        }
        if self.appearance {
            let surface = if self.scroll || self.notes_acceptance {
                "view is SceneScroll"
            } else {
                "false"
            };
            let _ = writeln!(
                out,
                "@inline(__always) func isSceneScrollSurface(_ view: UIView) -> Bool {{ {surface} }}"
            );
            let gesture = if self.gestures {
                "view.gestureRecognizers?.contains(where: { $0 is ExactGestureBridge || $0 is ExactReorderRecognizer }) == true"
            } else {
                "false"
            };
            let _ = writeln!(
                out,
                "@inline(__always) func hasGestureBridge(_ view: UIView) -> Bool {{ {gesture} }}"
            );
        }
        // The drive entry and the development listener read turn records from the
        // first. Only a development or acceptance product compiles either, so only
        // its session keeps them.
        let keeps = self.development || self.has_acceptance();
        let _ = writeln!(
            out,
            "@inline(__always) func keepTurnRecords(_ session: UnsafeMutableRawPointer) {{ {} }}",
            if keeps {
                "exact_session_keep_turns(session)"
            } else {
                ""
            }
        );
        if self.typography {
            out.push_str(
                "@MainActor @inline(__always) func clearAttributedForTypography(_ view: SessionView, _ label: UILabel) { view.clearAttributedWithoutKernScan(label) }\n",
            );
        }
        if self.typography && self.row_recycle {
            out.push_str(
                "@MainActor @inline(__always) func resetRecycledLabel(_ view: SessionView, _ child: UIView) { view.resetRecycledTypography(child) }\n",
            );
        }
        if self.typography && (self.button || self.field || self.select_control) {
            // A native control draws its own title; a label it holds draws nothing.
            let owners: Vec<_> = [
                (self.button || self.select_control, "UIButton"),
                (self.field, "UITextField"),
                (self.field && self.textarea, "UITextView"),
            ]
            .into_iter()
            .filter_map(|(selected, class)| selected.then(|| format!("view is {class}")))
            .collect();
            let _ = writeln!(
                out,
                "@inline(__always) func drawsItsOwnText(_ view: UIView) -> Bool {{ {} }}",
                owners.join(" || ")
            );
        }
        if self.field && self.textarea {
            out.push_str(
                "@MainActor @inline(__always) func textAreaViewType(_ view: SessionView) -> UIView.Type? { SceneTextArea.self }\n\
                 @MainActor @inline(__always) func installTextAreaView(_ view: SessionView, _ child: UIView) { if let area = child as? SceneTextArea { view.installTextArea(area) } }\n\
                 @MainActor @inline(__always) func retireTextArea(_ view: SessionView, _ id: UInt32, _ child: UIView) { if let area = child as? SceneTextArea { view.retireTextInput(id, area) } }\n\
                 @MainActor @inline(__always) func disposeTextArea(_ view: SessionView, _ id: UInt32, _ child: UIView) { if let area = child as? SceneTextArea { area.textInputRetireDelegate(); view.retireTextInput(id, area) } }\n\
                 @MainActor @inline(__always) func applyTextAreaGate(_ view: SessionView, _ child: UIView, enabled: Bool, node: ExactSceneNode) { if let area = child as? SceneTextArea { area.textInputApplyEnabled(enabled, editable: node.flags & SceneFlag.editable != 0, readonly: node.flags & SceneFlag.fieldReadonly != 0) } }\n",
            );
        }
        if self.select_control {
            let deliver = if self.captured_shown || self.canvas_field_events {
                "guard let shown = snapshot.shown(target) else { return }; var t = shown.target; var queued = false; let ok = Array(value.utf8).withUnsafeBufferPointer { exact_session_text(session, &t, shown.authority.raw, $0.baseAddress, $0.count, &queued) }; if !ok { refuse(sessionError()) }; if queued { runPosted(shown: true) }"
            } else {
                "var t = target; let ok = Array(value.utf8).withUnsafeBufferPointer { exact_session_text(session, &t, $0.baseAddress, $0.count) }; if !ok { refuse(sessionError()) }; runPosted()"
            };
            let _ = writeln!(
                out,
                "@MainActor @inline(__always) func selectViewType(_ view: SessionView) -> UIView.Type? {{ SceneSelect.self }}\n                 @MainActor @inline(__always) func makeSelectViewHook(_ view: SessionView, _ type: UIView.Type) -> UIView? {{ guard type == SceneSelect.self else {{ return nil }}; let s = SceneSelect(type: .system); s.host = view; return s }}\n                 @MainActor @inline(__always) func selectFaceHook(_ view: SessionView, _ id: UInt32) {{ view.syncSelectFace(id) }}\n                 @MainActor @inline(__always) func resetRecycledSelectHook(_ view: SessionView, _ child: UIView) {{ view.resetRecycledSelect(child) }}\n                 extension SessionView {{ func deliverSelectValue(_ id: UInt32, _ value: String) {{ guard let session, let snapshot, let n = snapshot.node(id), !snapshot.inert(n.node), n.flags & SceneFlag.disabled == 0 else {{ return }}; let target = ExactSceneTarget(revision: snapshot.header.revision, node: n.node, generation: n.generation); {deliver} }} }}"
            );
        }
        if self.video {
            out.push_str(
                "@MainActor @inline(__always) func videoViewType(_ view: SessionView) -> UIView.Type? { SceneVideoView.self }\n\
                 @MainActor @inline(__always) func videoFace(_ view: SessionView, _ id: UInt32) { view.syncVideoFace(id) }\n\
                 @MainActor @inline(__always) func clipVideoCornersHook(_ view: SessionView, _ id: UInt32, _ layer: CALayer?) { view.clipVideoCorners(id, layer) }\n\
                 @MainActor @inline(__always) func isVideoViewHook(_ view: SessionView, _ child: UIView) -> Bool { child is SceneVideoView }\n\
                 @MainActor @inline(__always) func retireVideo(_ view: SessionView, _ child: UIView) { view.retireVideoView(child) }\n\
                 @MainActor @inline(__always) func disposeVideoViews(_ view: SessionView) { view.disposeAllVideoViews() }\n\
                 @MainActor @inline(__always) func resetRecycledVideo(_ view: SessionView, _ child: UIView) { view.resetRecycledVideoView(child) }\n",
            );
        }
        if self.native_views {
            out.push_str(
                "@MainActor @inline(__always) func nativeViewType(_ view: SessionView) -> UIView.Type? { SceneNativeViewContainer.self }\n\
                 @MainActor @inline(__always) func nativeViewFace(_ view: SessionView, _ id: UInt32) { view.syncNativeViewFace(id, moduleType: exactModule) }\n\
                 @MainActor @inline(__always) func clipNativeViewCornersHook(_ view: SessionView, _ id: UInt32, _ layer: CALayer?) { view.clipNativeViewCorners(id, layer) }\n\
                 @MainActor @inline(__always) func isNativeViewHook(_ view: SessionView, _ child: UIView) -> Bool { child is SceneNativeViewContainer }\n\
                 @MainActor @inline(__always) func retireNativeView(_ view: SessionView, _ child: UIView) { view.retireNativeView(child) }\n\
                 @MainActor @inline(__always) func disposeNativeViews(_ view: SessionView) { view.disposeAllNativeViews() }\n\
                 @MainActor @inline(__always) func resetRecycledNativeView(_ view: SessionView, _ child: UIView) { view.resetRecycledNativeView(child) }\n",
            );
        }
        if self.material {
            out.push_str(
                "@MainActor @inline(__always) func materialFace(_ view: SessionView, _ id: UInt32) { view.syncMaterialFace(id) }\n\
                 @MainActor @inline(__always) func prepareButtonMaterialHook(_ view: SessionView, _ id: UInt32) { view.prepareButtonMaterial(id) }\n\
                 @MainActor @inline(__always) func materialMountTargetHook(_ view: SessionView, _ child: UIView) -> UIView { view.materialMountTarget(for: child) }\n\
                 @MainActor @inline(__always) func clipMaterialCornersHook(_ view: SessionView, _ id: UInt32, _ layer: CALayer?) { view.clipMaterialCorners(id, layer) }\n\
                 @MainActor @inline(__always) func retireMaterial(_ view: SessionView, _ id: UInt32, _ child: UIView) { view.retireMaterialView(id, child) }\n\
                 @MainActor @inline(__always) func resetRecycledMaterial(_ view: SessionView, _ id: UInt32, _ child: UIView) { view.resetRecycledMaterialView(id, child) }\n\
                 @MainActor @inline(__always) func refreshMaterialAppearanceHook(_ view: SessionView) { view.refreshMaterialAppearance() }\n\
                 @MainActor @inline(__always) func closeMaterialHost(_ view: SessionView) { view.detachMaterialHost() }\n",
            );
        }
        if self.box_shadow {
            out.push_str(
                "@MainActor @inline(__always) func boxShadowFaceHook(_ view: SessionView, _ id: UInt32) { view.syncBoxShadow(id) }\n\
                 @MainActor @inline(__always) func mountBoxShadowHook(_ view: SessionView, _ id: UInt32) { view.syncBoxShadow(id) }\n\
                 @MainActor @inline(__always) func retireBoxShadowHook(_ view: SessionView, _ id: UInt32) { view.retireBoxShadow(id) }\n\
                 @MainActor @inline(__always) func resetRecycledBoxShadow(_ view: SessionView, _ id: UInt32) { view.retireBoxShadow(id) }\n\
                 @MainActor @inline(__always) func boxShadowLayerHook(_ view: SessionView, _ id: UInt32) -> CALayer? { view.boxShadowLayer(id) }\n\
                 @MainActor @inline(__always) func refreshBoxShadowAppearanceHook(_ view: SessionView) { view.refreshBoxShadowAppearance() }\n\
                 @MainActor @inline(__always) func closeBoxShadowHost(_ view: SessionView) { view.detachBoxShadowHost() }\n",
            );
        }
        if self.transform {
            out.push_str(
                "@MainActor @inline(__always) func applyTransformOnlyHook(_ view: SessionView, _ revision: SceneRevision, _ tables: UInt64, _ whole: Bool) -> Bool { view.tryApplyTransformOnly(revision, tables: tables, whole: whole) }\n\
                 @MainActor @inline(__always) func applyTransformDeltaHook(_ view: SessionView, _ revision: SceneRevision) { view.applyTransformDelta(revision) }\n\
                 @MainActor @inline(__always) func syncTransformHook(_ view: SessionView, _ id: UInt32) { view.syncTransform(id) }\n\
                 @MainActor @inline(__always) func retireTransformHook(_ view: SessionView, _ id: UInt32) { view.retireTransform(id) }\n\
                 @MainActor @inline(__always) func resetRecycledTransform(_ view: SessionView, _ id: UInt32, _ child: UIView) { view.resetRecycledTransformView(id, child) }\n\
                 @MainActor @inline(__always) func closeTransformHost(_ view: SessionView) { view.detachTransformHost() }\n",
            );
        }
        if self.native_tab_bar {
            out.push_str(
                "@MainActor @inline(__always) func syncTabBarHostHook(_ view: SessionView) { view.syncTabBarHost() }\n\
                 @MainActor @inline(__always) func layoutTabBarHostHook(_ view: SessionView) { view.layoutTabBarHost() }\n\
                 @MainActor @inline(__always) func attachTabBarControllerHook(_ view: SessionView, _ owner: UIViewController) { view.attachTabBarController(to: owner) }\n\
                 @MainActor @inline(__always) func tabBarOwnsOutletHook(_ view: SessionView, _ outlet: UInt32) -> Bool { view.tabBarOwnsOutlet(outlet) }\n\
                 @MainActor @inline(__always) func mountTabBarAccessoryHook(_ view: SessionView, _ id: UInt32, _ child: UIView, _ frame: CGRect, _ framing: Bool) -> Bool { view.mountTabBarAccessory(id, child, frame, framing) }\n\
                 @MainActor @inline(__always) func retireTabBarAccessoryHook(_ view: SessionView, _ id: UInt32) { view.retireTabBarAccessory(id) }\n\
                 @MainActor @inline(__always) func tabBarContentRectHook(_ view: SessionView) -> CGRect? { view.tabBarContentRect() }\n\
                 @MainActor @inline(__always) func appendTabBarAccessibility(_ view: SessionView, _ base: [Any]) -> [Any] { if let bar = view.tabBarAccessibleView() { return base + [bar] }; return base }\n\
                 @MainActor @inline(__always) func updateTabBarTestIdentifierHook(_ view: SessionView, _ id: UInt32, _ identifier: String?) { view.updateTabBarTestIdentifier(id, identifier) }\n\
                 @MainActor @inline(__always) func closeTabBarHost(_ view: SessionView) { view.detachTabBarHost() }\n",
            );
        }
        if self.custom_fonts {
            out.push_str(
                "@MainActor @inline(__always) func prepareCustomFontsHook(_ view: SessionView) { view.prepareCustomFontsHost() }\n\
                 @MainActor @inline(__always) func resolveFontFamilyHook(_ view: SessionView, _ id: UInt32, _ fallback: UIFont) -> UIFont { view.resolveSessionFontFamily(id, fallback: fallback) }\n\
                 @MainActor @inline(__always) func closeCustomFontsHook(_ view: SessionView) { view.detachCustomFontsHost() }\n",
            );
            if self.text_styles {
                out.push_str(
                    "@inline(__always) func resolveCustomMeasureFontHook(_ measurer: StyledTextMeasurer, _ family: UInt32, _ size: CGFloat, _ weight: UInt32, _ slant: UInt32) -> UIFont? { measurerCustomFontsHost(for: measurer).resolveUIFont(family: family, size: size, weight: weight, slant: slant) }\n",
                );
            }
            if self.worker_engine {
                out.push_str(
                    "@inline(__always) func resolveWorkerCustomFontHook(_ measurer: WorkerCoreTextMeasurer, _ family: UInt32, _ size: CGFloat, _ weight: UInt32, _ slant: UInt32) -> CTFont? { workerCustomFontsHost(for: measurer).resolveCTFont(family: family, size: size, weight: weight, slant: slant) }\n",
                );
            }
        }
        if self.fold_env {
            out.push_str(
                "@MainActor func prepareFoldHost(_ view: SessionView) { FoldHost.ensure(on: view) }\n\
                 @MainActor func foldSampleNeedsReport(_ view: SessionView) -> Bool { FoldHost.ensure(on: view).needsReport(for: view) }\n\
                 @MainActor func sendViewportSample(_ view: SessionView, _ session: UnsafeMutableRawPointer, _ size: CGSize, _ font: Float, _ insets: ExactSafeAreaInsets) -> Int32 { FoldHost.ensure(on: view).sendSample(session: session, view: view, size: size, font: font, insets: insets) }\n\
                 @MainActor func engineSplitColumnFrames(_ view: SessionView, activeCols: [UInt32], height: CGFloat) -> [CGRect] { FoldHost.columnFrames(session: view.session, activeCols: activeCols, height: height) }\n\
                 @MainActor func closeFoldHost(_ view: SessionView) { FoldHost.detach(from: view) }\n",
            );
        }
        if self.field || self.fold_env || self.native_views {
            out.push_str(
                "@MainActor @inline(__always) func prepareKeyboardHost(_ screen: ScreenController) { KeyboardHost.ensure(on: screen) }\n\
                 @MainActor @inline(__always) func recordKeyboardLayout(_ screen: ScreenController, _ base: CGRect, _ minY: CGFloat?) { KeyboardHost.recordLayout(on: screen, base: base, minY: minY) }\n\
                 @MainActor @inline(__always) func observedKeyboardOverlap(_ host: UIView) -> CGRect? { KeyboardHost.overlapRect(in: host) }\n",
            );
        }
        if self.images && self.row_recycle {
            out.push_str(
                "func rebalanceImagePriorities(_ view: SessionView) { view.scheduleImagePriorityRebalance() }\n",
            );
        }
        if self.images && self.appearance {
            out.push_str(
                "@MainActor @inline(__always) func notifyScrollRebalanceImages(_ view: SessionView) { view.scheduleImagePriorityRebalance() }\n",
            );
        }
        if self.worker_engine {
            out.push_str(row_raster::WORKER_ENGINE_HOOKS);
        }
        if self.row_raster {
            row_raster::emit_row_raster_hooks(
                out,
                self.heading,
                self.typography,
                self.text_styles,
                self.images,
            );
        }
        // Without delivery the session view's private generic fallbacks compile to nothing.
        if self.delivery != DeliveryHooks::None {
            out.push_str(DELIVERY_HOOKS);
        }
        match self.delivery {
            DeliveryHooks::Origin => out.push_str(ORIGIN_DELIVERY_HOOKS),
            DeliveryHooks::Account => out.push_str(&account_delivery_hooks()),
            DeliveryHooks::None | DeliveryHooks::View => {}
        }
        if let Some(hooks) = &self.auth {
            out.push_str(hooks);
        }
        if self.window_host && self.modal_sheets {
            out.push_str(
                "@MainActor @inline(__always) func sceneContentDidLayoutHook(_ view: SessionView, _ content: UIView) { if let c = content as? SceneContent { view.sceneContentDidLayout(c) } }\n\
                 @MainActor @inline(__always) func scheduleModalBoundsSyncHook(_ view: SessionView) { view.scheduleModalBoundsSync() }\n",
            );
        }
        if self.ibex_carrier {
            out.push_str(
                "func installIbexCarrier(_ screen: ScreenController, _ view: SessionView) { IbexCarrierHost.attach(screen.prepareIbexCarrier() as? IbexCarrierHost, to: view) }\n\
                 func pumpIbexCarrier(_ view: SessionView) -> Bool { IbexCarrierHost.attached(to: view)?.pumpSession(view.session) ?? false }\n\
                 func closeIbexCarrierHost(_ view: SessionView) { IbexCarrierHost.detach(from: view) }\n",
            );
        }
        window_hooks::emit_app_hooks(out, self.window_host, self.in_app_abi);
        out.push_str("extension ScreenController {\n");
        if self.ibex_carrier {
            if self.delivery != DeliveryHooks::None {
                let plan_name = match self.delivery {
                    DeliveryHooks::Origin | DeliveryHooks::Account => "origin.plan",
                    DeliveryHooks::View | DeliveryHooks::None => "hello.plan",
                };
                let _ = writeln!(
                    out,
                    "  func prepareIbexCarrier() -> AnyObject? {{\n\
                     \x20   if let view = sessions.first, DeliveryHost.attached(to: view) != nil {{\n\
                     \x20     guard let pair = DeliveryHost.loadPlanAndAsset(attachedTo: view, planName: \"{plan_name}\", assetName: \"app.ibc\") else {{\n\
                     \x20       return (try? loadBundledPlan()).flatMap {{ IbexCarrierHost.loadBundled(plan: $0) }}\n\
                     \x20     }}\n\
                     \x20     let carrier = IbexCarrierHost(plan: pair.plan, ibc: pair.asset)\n\
                     \x20     if let host = DeliveryHost.attached(to: view) {{\n\
                     \x20       host.onDemoted = {{ [weak host, weak carrier] _ in\n\
                     \x20         guard let carrier else {{ return }}\n\
                     \x20         if let host, let recovered = try? host.openAssets([\"{plan_name}\", \"app.ibc\"]), let p = recovered[\"{plan_name}\"], let b = recovered[\"app.ibc\"] {{\n\
                     \x20           carrier.reload(plan: p, ibc: b)\n\
                     \x20         }} else {{\n\
                     \x20           carrier.close()\n\
                     \x20         }}\n\
                     \x20       }}\n\
                     \x20     }}\n\
                     \x20     return carrier\n\
                     \x20   }}\n\
                     \x20   return (try? loadBundledPlan()).flatMap {{ IbexCarrierHost.loadBundled(plan: $0) }}\n\
                     \x20 }}"
                );
            } else {
                out.push_str("  func prepareIbexCarrier() -> AnyObject? { (try? loadBundledPlan()).flatMap { IbexCarrierHost.loadBundled(plan: $0) } }\n");
            }
            out.push_str("  func closeIbexCarrier(_ carrier: AnyObject?) { (carrier as? IbexCarrierHost)?.close() }\n");
        } else {
            out.push_str("  @inline(__always) func prepareIbexCarrier() -> AnyObject? { nil }\n");
            out.push_str("  @inline(__always) func closeIbexCarrier(_ carrier: AnyObject?) {}\n");
        }
        if self.gestures {
            out.push_str("  @MainActor func attachGestureBridge(_ view: UIView, nodeId: UInt64, dsl: String) -> AnyObject { let g = ExactGestureBridge(nodeId: nodeId, dsl: dsl); view.addGestureRecognizer(g); return g }\n");
            out.push_str("  @MainActor func detachGestureBridge(_ bridge: AnyObject?) { (bridge as? ExactGestureBridge)?.close() }\n");
        } else {
            out.push_str("  @inline(__always) func attachGestureBridge(_ view: UIView, nodeId: UInt64, dsl: String) -> AnyObject? { nil }\n");
            out.push_str("  @inline(__always) func detachGestureBridge(_ bridge: AnyObject?) {}\n");
        }
        if self.tabs_acceptance {
            out.push_str("  @inline(__always) func shouldAttachTransport() -> Bool { false }\n");
        } else {
            out.push_str("  @inline(__always) func shouldAttachTransport() -> Bool {\n");
            if self.list_acceptance {
                out.push_str(
                    "    if CommandLine.arguments.contains(\"--list-suite\") { return false }\n",
                );
            }
            if self.captured_input_acceptance {
                out.push_str("    if CommandLine.arguments.contains(\"--captured-inputs-suite\") { return false }\n");
            }
            let attach = if self.notes_acceptance {
                "!CommandLine.arguments.contains(\"--notes-suite\")"
            } else {
                "true"
            };
            let _ = writeln!(out, "    return {attach}");
            out.push_str("  }\n");
        }
        if self.has_acceptance() {
            if self.dialog_access_fixture {
                out.push_str("  func runAcceptanceAfterAppear() {\n");
                out.push_str("    guard let session = sessions.first else { return }\n");
                out.push_str("    dialogAccessAudit(\"launch\", [])\n");
                out.push_str("    presentUnrelatedAccessory(self, session)\n");
                out.push_str("  }\n");
            } else {
                out.push_str("  @inline(__always) func runAcceptanceAfterAppear() {}\n");
            }
            if self.vector_acceptance || self.captured_input_acceptance {
                out.push_str("  func attachScreenAcceptanceSuites(in area: CGRect) {\n");
                if self.vector_acceptance {
                    out.push_str("    if CommandLine.arguments.contains(\"--vectors-suite\"), let first = sessions.first { acceptanceChecks.append(VectorProductChecks(first)) }\n");
                }
                if self.captured_input_acceptance {
                    out.push_str("    if CommandLine.arguments.contains(\"--captured-inputs-suite\") { Task { @MainActor in await capturedInputChecks(view, frame: area) } }\n");
                }
                out.push_str("  }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func attachScreenAcceptanceSuites(in area: CGRect) {}\n",
                );
            }
        }
        out.push_str("}\n");
        if self.has_acceptance() {
            out.push_str("extension SceneDelegate {\n");
            if self.scene_admission_acceptance || self.canvas_acceptance {
                out.push_str("  func configureAcceptanceWindow(_ window: UIWindow) {\n");
                if self.scene_admission_acceptance {
                    out.push_str("    if CommandLine.arguments.contains(\"--scene-admission\") { window.tintColor = UIColor(red: 27.0 / 255, green: 110.0 / 255, blue: 71.0 / 255, alpha: 1) }\n");
                }
                if self.canvas_acceptance {
                    out.push_str("    if Bundle.main.url(forResource: \"canvas-witness\", withExtension: \"json\", subdirectory: \"assets\") != nil { window.overrideUserInterfaceStyle = .light }\n");
                }
                out.push_str("  }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func configureAcceptanceWindow(_ window: UIWindow) {}\n",
                );
            }
            out.push_str("}\n");
        }
        if self.alerts {
            out.push_str("extension DialogHost {\n");
            if self.alerts_acceptance {
                out.push_str("  @inline(__always) func allowsRetiredAlertHandler() -> Bool { CommandLine.arguments.contains(\"--retired-alert-handler\") }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func allowsRetiredAlertHandler() -> Bool { false }\n",
                );
            }
            if self.dialog_access_fixture {
                out.push_str("  func auditDialogDetached(_ host: SessionView) { auditDialogTree(\"detached\", host) }\n");
                out.push_str("  func auditDialogInnerCover(_ content: SceneContent) { auditDialogTree(\"inner-cover\", content) }\n");
                out.push_str("  func auditDialogFocus(_ phase: String, _ labels: [String]) { dialogAccessAudit(phase, labels) }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func auditDialogDetached(_ host: SessionView) {}\n",
                );
                out.push_str(
                    "  @inline(__always) func auditDialogInnerCover(_ content: SceneContent) {}\n",
                );
                out.push_str("  @inline(__always) func auditDialogFocus(_ phase: String, _ labels: [String]) {}\n");
            }
            out.push_str("}\n");
        }
        if self.images {
            out.push_str("extension SceneImageView {\n");
            if self.image_acceptance {
                out.push_str("  @inline(__always) func notifyImageMountRemoved(cancelled: Bool) { (mountProbe as? ImageMountProbe)?.removed(self, cancelled: cancelled) }\n");
                out.push_str("  @inline(__always) func notifyImageMountRequested(from: CGSize, to: CGSize, replacing: Bool) { (mountProbe as? ImageMountProbe)?.requested(self, from: from, to: to, replacing: replacing) }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func notifyImageMountRemoved(cancelled: Bool) {}\n",
                );
                out.push_str("  @inline(__always) func notifyImageMountRequested(from: CGSize, to: CGSize, replacing: Bool) {}\n");
            }
            if !self.colour_scopes {
                out.push_str("  @inline(__always) func clearImageScopeTint() {}\n");
            }
            super::seed_patches::emit_release_image_stub(
                out,
                !self.development && self.image_accessibility_acceptance,
            );
            out.push_str("}\n");
        }
        if self.clock {
            out.push_str("extension Wake {\n");
            if self.captured_clock {
                if self.captured_input_acceptance || self.canvas_acceptance {
                    out.push_str(
                        "  func interceptWake(_ host: SessionView, next: WakeArm) -> Bool {\n",
                    );
                    out.push_str("    let canvasSeed = CommandLine.arguments.contains(\"--unscoped-canvas-wake\")\n");
                    out.push_str("    guard canvasSeed || CommandLine.arguments.contains(\"--relabel-wake\"), let current = self.arm, current !== next else { return false }\n");
                    out.push_str("    self.fire(host, current, now: canvasSeed ? max(current.due, hostNow()) : current.due)\n");
                    out.push_str("    return true\n");
                    out.push_str("  }\n");
                    out.push_str("  @inline(__always) func allowsRetiredWakeDrain() -> Bool { CommandLine.arguments.contains(\"--retired-wake-drains\") }\n");
                } else {
                    out.push_str("  @inline(__always) func interceptWake(_ host: SessionView, next: WakeArm) -> Bool { false }\n");
                    out.push_str(
                        "  @inline(__always) func allowsRetiredWakeDrain() -> Bool { false }\n",
                    );
                }
                if self.captured_input_acceptance {
                    out.push_str("  @inline(__always) func clearInstalledWake() { installedHandler = nil }\n");
                } else {
                    out.push_str("  @inline(__always) func clearInstalledWake() {}\n");
                }
            } else if self.canvas_acceptance {
                out.push_str("  @inline(__always) func allowsUnscopedCanvasWake() -> Bool { CommandLine.arguments.contains(\"--unscoped-canvas-wake\") }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func allowsUnscopedCanvasWake() -> Bool { false }\n",
                );
            }
            if (self.captured_clock && self.captured_input_acceptance) || self.canvas_acceptance {
                out.push_str("  func recordInstalledWake(_ host: SessionView, _ handler: @escaping () -> Void) {\n");
                if self.captured_clock && self.captured_input_acceptance {
                    out.push_str("    installedHandler = handler\n");
                }
                if self.canvas_acceptance {
                    out.push_str("    host.canvasPixels.captureWake(handler)\n");
                }
                out.push_str("  }\n");
            } else {
                out.push_str("  @inline(__always) func recordInstalledWake(_ host: SessionView, _ handler: @escaping () -> Void) {}\n");
            }
            if self.canvas_acceptance {
                out.push_str("  @inline(__always) func keepsCanvasClockOwnership() -> Bool { CommandLine.arguments.contains(\"--keep-canvas-clock-ownership\") }\n");
            } else {
                out.push_str(
                    "  @inline(__always) func keepsCanvasClockOwnership() -> Bool { false }\n",
                );
            }
            out.push_str("}\n");
        }
        if self.observation && self.has_acceptance() {
            out.push_str("extension FrameObserver {\n");
            if self.nested_paging_fixture {
                out.push_str("  func readPagingFixture(_ controller: ScreenController) -> Bool { acceptanceObject(PagingWitness.self, create: PagingWitness.init).read(self, controller) }\n");
            } else {
                out.push_str("  @inline(__always) func readPagingFixture(_ controller: ScreenController) -> Bool { false }\n");
            }
            if self.scene_admission_acceptance {
                out.push_str("  func readSceneAdmission(_ controller: ScreenController, _ name: String) -> Bool { acceptanceObject(SceneAdmissionObserver.self, create: SceneAdmissionObserver.init).read(self, controller, name) }\n");
                out.push_str("  func mergeSceneAdmissionObservation(into data: inout [String: Any], _ controller: ScreenController) { data.merge(acceptanceObject(SceneAdmissionObserver.self, create: SceneAdmissionObserver.init).observation(controller)) { kept, _ in kept } }\n");
            } else {
                out.push_str("  @inline(__always) func readSceneAdmission(_ controller: ScreenController, _ name: String) -> Bool { false }\n");
                out.push_str("  @inline(__always) func mergeSceneAdmissionObservation(into data: inout [String: Any], _ controller: ScreenController) {}\n");
            }
            out.push_str("}\n");
        }
    }

    fn emit_row_recycle_hooks(&self, out: &mut String) {
        if !self.row_recycle {
            out.push_str("  @inline(__always) func prepareRowRecycle(_ snapshot: Snapshot, _ revision: Revision, _ removed: [UInt32]) -> RowRecyclePlan {}\n");
            out.push_str("  @inline(__always) func detachRecycledViews(_ plan: RowRecyclePlan) -> RecycledViews {}\n");
            out.push_str(
                "  @inline(__always) func adoptRecycledViews(_ recycled: RecycledViews) {}\n",
            );
            out.push_str(
                "  @inline(__always) func recycledPairedChildren(_ plan: RowRecyclePlan, _ snapshot: Snapshot) -> Set<UInt32> { [] }\n",
            );
            out.push_str("  @inline(__always) func poolRemovedView(_ id: UInt32, _ view: UIView) -> Bool { false }\n");
            out.push_str(
                "  @inline(__always) func takePooledView(_ type: UIView.Type) -> UIView? { nil }\n",
            );
            out.push_str("  @inline(__always) func poolRemovedLayer(_ layer: CALayer) { layer.removeFromSuperlayer() }\n");
            out.push_str("  @inline(__always) func takePooledLayer() -> CALayer? { nil }\n");
            return;
        }
        let shape_flags = if self.hover {
            "SceneFlag.pressable | SceneFlag.scrolls | SceneFlag.nativeHover | SceneFlag.fieldMultiline"
        } else {
            "SceneFlag.pressable | SceneFlag.scrolls | SceneFlag.fieldMultiline"
        };
        let _ = writeln!(
            out,
            "  @inline(__always) func rowRecycleShapeFlags() -> UInt32 {{ {shape_flags} }}"
        );
        let poolable_label = if self.typography {
            "PlainTypographyLabel.self"
        } else {
            "PlatformLabel.self"
        };
        let _ = writeln!(
            out,
            "  @inline(__always) func isPoolableView(_ vt: UIView.Type) -> Bool {{ vt == {poolable_label} || vt == PlatformBox.self || vt == PlatformControl.self }}"
        );
        if self.colour_scopes {
            out.push_str("  @inline(__always) func canPoolLayer(_ layer: CALayer) -> Bool { guard let s = layer as? ScopedPaintLayer else { return false }; s.traitOwner = nil; return true }\n");
        } else {
            out.push_str("  @inline(__always) func canPoolLayer(_ layer: CALayer) -> Bool { type(of: layer) == CALayer.self }\n");
        }
        if self.appearance {
            out.push_str("  @inline(__always) func detachRecycledLayer(_ id: UInt32) -> CALayer? { layers.removeValue(forKey: id) }\n");
            out.push_str("  @inline(__always) func adoptRecycledLayer(_ id: UInt32, _ layer: CALayer) { layers[id] = layer }\n");
        } else {
            out.push_str(
                "  @inline(__always) func detachRecycledLayer(_ id: UInt32) -> CALayer? { nil }\n",
            );
            out.push_str(
                "  @inline(__always) func adoptRecycledLayer(_ id: UInt32, _ layer: CALayer) {}\n",
            );
        }
        if !self.hover {
            out.push_str("  @inline(__always) func resetRecycledHover(_ view: UIView) {}\n");
        }
        if !self.images {
            out.push_str(
                "  @inline(__always) func resetRecycledImage(_ id: UInt32, _ view: UIView) {}\n",
            );
        }
        if !self.accessibility {
            out.push_str(
                "  @inline(__always) func resetRecycledAccess(_ id: UInt32, _ view: UIView) {}\n",
            );
        }
        if !self.test_identifiers {
            out.push_str("  @inline(__always) func adoptRecycledTestIdentifier(_ id: UInt32, _ view: UIView) {}\n");
        }
        if !self.colour_scopes {
            out.push_str("  @inline(__always) func resetRecycledColourScope(_ id: UInt32, _ view: UIView) {}\n");
        }
        if !self.button {
            out.push_str("  @inline(__always) func resetRecycledButton(_ view: UIView) {}\n");
        }
        if !self.vectors {
            out.push_str(
                "  @inline(__always) func resetRecycledVector(_ id: UInt32, _ view: UIView) {}\n",
            );
        }
        if !self.field {
            out.push_str(
                "  @inline(__always) func resetRecycledInput(_ id: UInt32, _ view: UIView) {}\n",
            );
        }
    }
}

#[cfg(test)]
#[path = "swift_hooks_tests.rs"]
mod tests;
