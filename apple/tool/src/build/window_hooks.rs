//! Multi-window (`ExactApp` / `WindowHost`) and adaptive split (`SplitHost`) Swift hook
//! generation for `Links.swift` (`LLP 1212.003` D2, `P9`).
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Extracts `(route_one_based, width, min_pane, max_pane)` entries for `Links.swift`.
pub(super) fn route_split_specs(plan: &exact_plan::Plan) -> Vec<(u32, u32, u32, u32)> {
    plan.route_splits
        .iter()
        .map(|s| (s.route.0 + 1, s.width, s.min_pane, s.max_pane))
        .collect()
}

/// Extracts `(route_one_based, detent_words)` entries for modal routes declaring `detents="..."`
/// (`LLP 1212` D3, P9/P18: build-generated per-route sheet detents table, zero bytes when unused).
pub(super) fn route_detent_specs(plan: &exact_plan::Plan) -> Vec<(u32, Vec<String>)> {
    plan.routes
        .iter()
        .enumerate()
        .filter_map(|(idx, route)| {
            let raw = plan.str(route.detents).trim();
            if raw.is_empty() {
                return None;
            }
            let words: Vec<String> = raw
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect();
            (!words.is_empty()).then_some((idx as u32 + 1, words))
        })
        .collect()
}

fn swift_detent_expr(word: &str, route: u32, idx: usize) -> Option<String> {
    if word == "medium" {
        return Some(".medium()".into());
    }
    if word == "large" {
        return Some(".large()".into());
    }
    if word == "fit-content" {
        return Some(format!(
            ".custom(identifier: .init(\"exact.route.{route}.fit.{idx}\")) {{ [weak self] ctx in let n = self?.snapshot?.entries.first(where: {{ $0.visit == visit }})?.node ?? 0; let h = n != 0 ? (self?.snapshot?.node(n)?.height ?? 0) : 0; return h > 0 ? min(max(1, CGFloat(h).rounded(.up)), ctx.maximumDetentValue) : ctx.maximumDetentValue }}"
        ));
    }
    if let Some(pct) = word.strip_suffix('%') {
        if let Ok(v) = pct.parse::<f64>() {
            if v.is_finite() && v > 0.0 && v <= 100.0 {
                let frac = v / 100.0;
                return Some(format!(
                    ".custom(identifier: .init(\"exact.route.{route}.pct.{idx}\")) {{ ctx in max(1, ctx.maximumDetentValue * CGFloat({frac:e})) }}"
                ));
            }
        }
    }
    if let Ok(h) = word.parse::<f64>() {
        if h.is_finite() && h > 0.0 {
            return Some(format!(
                ".custom(identifier: .init(\"exact.route.{route}.pt.{idx}\")) {{ ctx in min(max(1, CGFloat({h:e})), ctx.maximumDetentValue) }}"
            ));
        }
    }
    None
}

#[cfg(test)]
#[path = "window_hooks_tests.rs"]
mod tests;

/// Attaches `WindowHost.swift` (all routed apps), `SplitHost.swift` (split-route apps only, `P9`),
/// and `WindowSplitChecks.swift` in development builds.
pub(crate) fn attach_navigation_hosts(
    navigation: bool,
    route_split: bool,
    development: bool,
    root: &Path,
    sources: &mut Vec<PathBuf>,
) {
    if navigation {
        sources.push(root.join("apple/swift/Navigation.swift"));
        sources.push(root.join("apple/swift/ModalPresent.swift"));
        sources.push(root.join("apple/swift/WindowHost.swift"));
    }
    if navigation && route_split {
        sources.push(root.join("apple/swift/SplitHost.swift"));
        if development {
            sources.push(root.join("apple/tests/swift/WindowSplitChecks.swift"));
        }
    }
}

/// Attaches development and acceptance Swift sources (`Visibility`, `Input`, `Listener`, `Notes`).
pub(crate) fn attach_development_sources(
    resident: bool,
    navigation_acceptance: bool,
    development: bool,
    notes_checks: bool,
    app: &str,
    root: &Path,
    sources: &mut Vec<PathBuf>,
) {
    if resident || navigation_acceptance || development && matches!(app, "notes" | "apple-tabs") {
        sources.push(root.join("apple/development/Visibility.swift"));
    }
    if resident {
        sources.extend(
            ["Input", "Listener"].map(|name| root.join(format!("apple/development/{name}.swift"))),
        );
    }
    if development && app == "apple-tabs" {
        sources.push(root.join("apple/development/Input.swift"));
    }
    if notes_checks {
        sources.push(root.join("apple/development/Input.swift"));
        sources.extend(
            [
                "Notes",
                "Comparison",
                "Fixtures",
                "Drawing",
                "SceneChecks",
                "Buttons",
                "Fields",
                "Timing",
                "Back",
                "WireNotes",
            ]
            .map(|name| root.join(format!("apple/tests/swift/{name}.swift"))),
        );
    }
}

/// Emit `SessionView` extension methods for `WindowHost`, `SplitHost`, and `ExactApp` session
/// creation (compiling to `@inline(__always)` zero-cost stubs when unselected, `P9`).
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_session_hooks(
    out: &mut String,
    window_host: bool,
    in_app_abi: bool,
    in_app_styled: bool,
    resident: bool,
    route_split: bool,
    route_splits: &[(u32, u32, u32, u32)],
    route_detents: &[(u32, Vec<String>)],
) {
    if window_host {
        let cases: Vec<String> = route_detents
            .iter()
            .filter_map(|(route, words)| {
                let exprs: Vec<String> = words
                    .iter()
                    .enumerate()
                    .filter_map(|(i, w)| swift_detent_expr(w, *route, i))
                    .collect();
                (!exprs.is_empty())
                    .then(|| format!("    case {route}: return [{}]", exprs.join(", ")))
            })
            .collect();
        if cases.is_empty() {
            out.push_str("  @inline(__always) func declaredRouteDetents(_ route: UInt32, visit: UInt64) -> [UISheetPresentationController.Detent]? { nil }\n");
        } else {
            out.push_str("  func declaredRouteDetents(_ route: UInt32, visit: UInt64) -> [UISheetPresentationController.Detent]? {\n    switch route {\n");
            for line in cases {
                let _ = writeln!(out, "{line}");
            }
            out.push_str("    default: return nil\n    }\n  }\n");
        }
        out.push_str("  private func ensureWindowHost() -> WindowHost { if let h = windowHost as? WindowHost { return h }; let h = WindowHost(); windowHost = h; return h }\n");
        out.push_str(
            "  func publishWindowActivity() { ensureWindowHost().publishActivity(self) }\n",
        );
        out.push_str("  func drainWindowIntents() { ensureWindowHost().drainIntents(self) }\n");
        out.push_str("  func syncWindowAuthFence() { ensureWindowHost().syncAuthFence(self) }\n");
        out.push_str("  func exportWindowRestorationActivity() -> NSUserActivity? { ensureWindowHost().exportRestorationActivity(self) }\n");
        out.push_str("  func restoreWindowActivity(_ activity: NSUserActivity) -> Bool { ensureWindowHost().restoreActivity(self, activity) }\n");
        out.push_str("  func isWindowAtURL(_ url: String) -> Bool { ensureWindowHost().committedWebpageURL == url }\n");
    } else {
        out.push_str("  @inline(__always) func declaredRouteDetents(_ route: UInt32, visit: UInt64) -> [UISheetPresentationController.Detent]? { nil }\n");
        out.push_str("  @inline(__always) func publishWindowActivity() {}\n");
        out.push_str("  @inline(__always) func drainWindowIntents() {}\n");
        out.push_str("  @inline(__always) func syncWindowAuthFence() {}\n");
        out.push_str("  @inline(__always) func exportWindowRestorationActivity() -> NSUserActivity? { nil }\n");
        out.push_str("  @inline(__always) func restoreWindowActivity(_ activity: NSUserActivity) -> Bool { false }\n");
        out.push_str("  @inline(__always) func isWindowAtURL(_ url: String) -> Bool { false }\n");
    }
    if window_host && route_split {
        let mut entries = String::new();
        for (route, w, min_p, max_p) in route_splits {
            if !entries.is_empty() {
                entries.push_str(", ");
            }
            let _ = write!(entries, "{route}: (width: {w}, min: {min_p}, max: {max_p})");
        }
        let table = if entries.is_empty() {
            "[:]".to_string()
        } else {
            format!("[{entries}]")
        };
        let _ = writeln!(
            out,
            "  func routeSplitWidths() -> [UInt32: (width: CGFloat, min: CGFloat, max: CGFloat)] {{ {table} }}"
        );
        out.push_str("  private func ensureSplitHost() -> SplitHost { if let h = splitHost as? SplitHost { return h }; let h = SplitHost(); splitHost = h; return h }\n");
        out.push_str("  func syncSplitColumns(_ outlet: UInt32, _ entries: [ExactSceneEntry], _ build: (ExactSceneEntry) -> UIViewController, _ makeNav: (UInt32) -> UINavigationController) -> Bool { ensureSplitHost().syncColumns(self, outlet: outlet, entries: entries, buildController: build, makeNavController: makeNav) }\n");
        out.push_str("  func splitColumnCount(_ outlet: UInt32) -> Int { (splitHost as? SplitHost)?.columnCount(outlet: outlet) ?? 0 }\n");
        out.push_str("  func layoutSplitColumns(_ outlet: UInt32) { (splitHost as? SplitHost)?.layoutColumns(self, outlet: outlet) }\n");
        out.push_str("  func splitColumnNavs() -> [UINavigationController] { (splitHost as? SplitHost)?.allSecondaryNavs() ?? [] }\n");
        out.push_str("  func splitColumnOwner(_ nav: UINavigationController) -> (outlet: UInt32, column: UInt32)? { (splitHost as? SplitHost)?.owner(of: nav) }\n");
        out.push_str("  func splitColumnNav(_ outlet: UInt32, _ column: UInt32) -> UINavigationController? { (splitHost as? SplitHost)?.nav(outlet: outlet, column: column) }\n");
        out.push_str("  func teardownSplitColumns(_ outlet: UInt32) { (splitHost as? SplitHost)?.teardownSecondaryColumns(outlet: outlet) }\n");
        out.push_str(
            "  func disposeSplitHost() { (splitHost as? SplitHost)?.dispose(); splitHost = nil }\n",
        );
    } else {
        out.push_str("  @inline(__always) func routeSplitWidths() -> [UInt32: (width: CGFloat, min: CGFloat, max: CGFloat)] { [:] }\n");
        out.push_str("  @inline(__always) func syncSplitColumns(_ outlet: UInt32, _ entries: [ExactSceneEntry], _ build: (ExactSceneEntry) -> UIViewController, _ makeNav: (UInt32) -> UINavigationController) -> Bool { false }\n");
        out.push_str("  @inline(__always) func splitColumnCount(_ outlet: UInt32) -> Int { 0 }\n");
        out.push_str("  @inline(__always) func layoutSplitColumns(_ outlet: UInt32) {}\n");
        out.push_str(
            "  @inline(__always) func splitColumnNavs() -> [UINavigationController] { [] }\n",
        );
        out.push_str("  @inline(__always) func splitColumnOwner(_ nav: UINavigationController) -> (outlet: UInt32, column: UInt32)? { nil }\n");
        out.push_str("  @inline(__always) func splitColumnNav(_ outlet: UInt32, _ column: UInt32) -> UINavigationController? { nil }\n");
        out.push_str("  @inline(__always) func teardownSplitColumns(_ outlet: UInt32) {}\n");
        out.push_str("  @inline(__always) func disposeSplitHost() {}\n");
    }
    if window_host && in_app_abi {
        let create_in_app = if in_app_styled {
            "exact_session_create_styled_in_app"
        } else {
            "exact_session_create_in_app"
        };
        let measure = if in_app_styled {
            "measureStyledText"
        } else {
            "measureText"
        };
        let links = if resident {
            "appLinks()"
        } else {
            "appLinks(openAtCreation)"
        };
        let keep = if resident {
            ""
        } else {
            "if let made { keepTurnRecords(made) }; "
        };
        let _ = writeln!(
            out,
            "  func createSessionInApp(_ app: UnsafeMutableRawPointer, _ id: UInt64, _ primary: Bool, _ rooted: Bool, _ w: Float, _ h: Float, _ font: Float, _ openAtCreation: Bool) -> UnsafeMutableRawPointer? {{\n    let box = Unmanaged.passRetained(WeakSessionBox(self)).toOpaque()\n    let made = {create_in_app}(app, id, primary, rooted, w, h, font, {measure}, {links}, nil, 0, box, exactWakeSessionBox, exactDropSessionBox)\n    {keep}return made\n  }}"
        );
    } else {
        out.push_str("  @inline(__always) func createSessionInApp(_ app: UnsafeMutableRawPointer, _ id: UInt64, _ primary: Bool, _ rooted: Bool, _ w: Float, _ h: Float, _ font: Float, _ openAtCreation: Bool) -> UnsafeMutableRawPointer? { nil }\n");
    }
}

/// Emit top-level `ExactApp` lifecycle and RAII `WeakSessionBox` callbacks when linked.
pub(super) fn emit_app_hooks(out: &mut String, window_host: bool, in_app_abi: bool) {
    if !(window_host && in_app_abi) {
        return;
    }
    out.push_str(
        "final class WeakSessionBox {\n  weak var view: SessionView?\n  init(_ view: SessionView) { self.view = view }\n}\n",
    );
    out.push_str(
        "func exactWakeSessionBox(_ ctx: UnsafeMutableRawPointer?) {\n  guard let ctx else { return }\n  let box = Unmanaged<WeakSessionBox>.fromOpaque(ctx).takeUnretainedValue()\n  DispatchQueue.main.async { box.view?.syncWindowAuthFence() }\n}\n",
    );
    out.push_str(
        "func exactDropSessionBox(_ ctx: UnsafeMutableRawPointer?) {\n  guard let ctx else { return }\n  Unmanaged<WeakSessionBox>.fromOpaque(ctx).release()\n}\n",
    );
    out.push_str(
        "func ensureSharedExactApp(_ delegate: AppDelegate, _ slot: inout UnsafeMutableRawPointer?) -> UnsafeMutableRawPointer? {\n  if let existing = slot { return existing }\n  guard let data = try? loadBundledPlan() else { return nil }\n  let created = data.withUnsafeBytes { exact_app_create($0.bindMemory(to: UInt8.self).baseAddress, $0.count) }\n  slot = created\n  return created\n}\n",
    );
    out.push_str(
        "func destroySharedExactApp(_ delegate: AppDelegate, _ slot: inout UnsafeMutableRawPointer?) {\n  if let existing = slot { exact_app_destroy(existing) }\n  slot = nil\n}\n",
    );
}

#[derive(Clone, Copy, Default)]
pub(crate) struct OwnerPolicy {
    pub enabled: bool,
    pub keep_height: bool,
    pub inset_padding: bool,
    pub routed: bool,
}

pub(crate) fn owner_policy(plan: &exact_plan::Plan) -> OwnerPolicy {
    let widget = plan
        .bindings
        .iter()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_schema::PropId::InteractiveWidget as u16
        })
        .and_then(|b| crate::selection::literal_string(plan, b.expr));
    OwnerPolicy {
        enabled: widget.is_some()
            || crate::selection::style_reads(plan, |s| {
                s.contains("--exact-safe-area-inset-")
                    || s.contains("--exact-keyboard-inset-bottom")
            }),
        routed: plan.router.is_some()
            && plan.bindings.iter().any(|b| {
                b.kind == exact_plan::BindingKind::Prop
                    && b.id == exact_schema::PropId::NavigationBack as u16
            }),
        inset_padding: crate::selection::style_reads(plan, |s| s.contains("env(safe-area-inset-")),
        keep_height: matches!(widget, Some("overlays-content" | "resizes-visual")),
    }
}

pub(super) fn emit_owner_hooks(out: &mut String, hooks: &super::SwiftHooks) {
    let owner = hooks.owner.enabled;
    if owner && hooks.window_host && hooks.owner.routed {
        out.push_str("@MainActor func usesOwnerViewport(_ view: SessionView) -> Bool { true }\n");
    }
    if hooks.owner.keep_height {
        out.push_str("@MainActor func keepsViewportHeight(_ view: SessionView) -> Bool { true }\n");
    }
    if hooks.owner.inset_padding && hooks.scroll && hooks.viewport {
        out.push_str(r#"@MainActor func usesScrollPadding(_ view: SessionView) -> Bool { true }
@MainActor func scrollPaddingHook(_ view: SessionView, _ revision: UInt64, _ node: UInt32) -> ExactSafeAreaInsets? {
  guard let session = view.session else { return nil }
  var insets = ExactSafeAreaInsets()
  return exact_session_scroll_padding(session, revision, node, &insets) ? insets : nil
}
"#);
    }
    if owner && hooks.scroll {
        out.push_str(r#"@MainActor func usesScrollTerms(_ view: SessionView) -> Bool { true }
@MainActor func refreshScrollTerms(_ view: SessionView) { view.applyReportedInsets() }
@MainActor func scrollTermsHook(_ view: SessionView, _ revision: UInt64, _ node: UInt32) -> ExactScrollTerms? {
  guard let session = view.session else { return nil }
  var terms = ExactScrollTerms()
  return exact_session_scroll_terms(session, revision, node, &terms) ? terms : nil
}
"#);
    }
    if !hooks.window_host || !(hooks.modal_sheets || owner) {
        return;
    }
    out.push_str("@MainActor func sceneContentDidLayoutHook(_ view: SessionView, _ content: UIView) {\n  guard let c = content as? SceneContent else { return }\n");
    if hooks.modal_sheets {
        out.push_str("  view.sceneContentDidLayout(c)\n");
    }
    if owner {
        out.push_str("  view.scheduleOwnerReport(c)\n");
    }
    out.push_str("}\n");
    if hooks.modal_sheets {
        out.push_str("@MainActor func scheduleModalBoundsSyncHook(_ view: SessionView) { view.scheduleModalBoundsSync() }\n");
    }
    let fit: Vec<_> = hooks
        .route_detents
        .iter()
        .filter_map(|(route, words)| {
            words
                .iter()
                .any(|word| word == "fit-content")
                .then_some(*route)
        })
        .collect();
    if !fit.is_empty() {
        let _ = writeln!(
            out,
            r#"@MainActor func refreshFitDetents(_ view: SessionView, _ geometry: [UInt32]) {{
  guard !view.modals.navigation.isEmpty else {{ return }}
  for id in geometry {{
    guard let entry = view.entryByNode[id], entry.modal_group != 0,
      ({fit:?} as [UInt32]).contains(entry.route),
      let nav = view.modals.navigation[entry.modal_group],
      !nav.isBeingDismissed else {{ continue }}
    nav.sheetPresentationController?.invalidateDetents()
  }}
}}"#
        );
    }
    if owner {
        out.push_str("@MainActor func acceptsOwner(_ view: SessionView, _ route: UInt32) -> Bool { route != 0 }\n");
    }
}
