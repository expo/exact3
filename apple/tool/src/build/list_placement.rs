//! The UIKit consumer of windowed lists' placement requests (LLP 1172.002.001),
//! linked only into a product whose list opens at or follows its end (P9).
use super::*;

/// Concrete overloads that outrank the no-op stubs in the applier and the reports.
pub(super) const HOOKS: &str = "\
@MainActor @inline(__always) func enableListPlacement(_ session: UnsafeMutableRawPointer) { let scale = UITraitCollection.current.displayScale; exact_session_place_lists(session, scale > 0 ? 1 / Double(scale) : 0) }
@MainActor @inline(__always) func noteListPlacementsHook(_ view: SessionView, _ revision: Revision) { view.noteListPlacements(revision.presented) }
@MainActor @inline(__always) func applyListPlacementsHook(_ view: SessionView) { view.applyListPlacements() }
@MainActor @inline(__always) func beginListGestureHook(_ view: SessionView, _ scroll: UIScrollView) { view.beginListGesture(scroll) }
@MainActor @inline(__always) func resumeListPlacementsHook(_ view: SessionView, _ scroll: UIScrollView) { view.resumeListPlacements(scroll) }
";

/// Only a captured session without an image companion can answer a placement request.
pub(super) fn select(
    plan: &exact_plan::Plan,
    captured: bool,
    companion: bool,
    resident: bool,
    sources: &mut Vec<PathBuf>,
) -> crate::Result<bool> {
    if !captured || companion || resident {
        if let Some((key, message)) = exact_apple_stamp::classify::unlinked_list_placement(plan) {
            return Err(format!("{key}: {message}").into());
        }
        return Ok(false);
    }
    let selected = exact_core_plan::lists::places(plan);
    if selected {
        sources.push(root().join("apple/list-placement/ListPlacement.swift"));
    }
    Ok(selected)
}

/// The session entries the consumer calls, under the captured family's prefix.
pub(super) fn emit(prefix: &str, header: &mut String, swift: &mut String) {
    *header += &format!(
        "bool {prefix}placed(void *, uint64_t, uint32_t, const ExactSceneTarget *, uint32_t, uint32_t, uint32_t, double, double, bool);\nvoid {prefix}place_lists(void *, double);\n"
    );
    *swift += &format!(
        "let exact_session_placed = {prefix}placed\nlet exact_session_place_lists = {prefix}place_lists\n"
    );
    *swift += HOOKS;
}

#[cfg(test)]
mod tests {
    fn source(list: &str) -> String {
        format!(
            "component App\n  view\n    list virtualized=true listStyle=\"none\" height=200 {list}\n      for i in range(40) key=i\n        row height=40\n          text `Row ${{i}}`\n"
        )
    }

    fn plan(list: &str) -> exact_plan::Plan {
        contract::compile(&source(list)).unwrap()
    }

    #[test]
    fn only_a_list_that_opens_at_or_follows_its_end_links_the_consumer() {
        for (list, places) in [
            ("", false),
            ("scrollFollowEnd=true", true),
            ("scroll-start=\"end\"", true),
        ] {
            let mut sources = Vec::new();
            let selected = super::select(&plan(list), true, false, false, &mut sources).unwrap();
            assert_eq!(selected, places, "{list}");
            assert_eq!(
                sources
                    .iter()
                    .any(|s| s.ends_with("apple/list-placement/ListPlacement.swift")),
                places
            );
            assert_eq!(
                crate::selection::native_hints(&plan(list)),
                places,
                "{list}"
            );
        }
        let hello = contract::compile(include_str!("../../../../apps/hello/app.contract")).unwrap();
        assert!(!super::select(&hello, true, false, false, &mut Vec::new()).unwrap());
    }

    #[test]
    fn a_product_without_the_consumer_refuses_a_list_that_starts_at_its_end() {
        let end = plan("scroll-start=\"end\"");
        let follow = plan("scrollFollowEnd=true");
        for (captured, companion, resident) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let mut sources = Vec::new();
            let refused =
                super::select(&end, captured, companion, resident, &mut sources).unwrap_err();
            assert!(
                refused.to_string().contains("list.window-policy"),
                "{refused}"
            );
            assert!(!super::select(&follow, captured, companion, resident, &mut sources).unwrap());
            assert!(sources.is_empty());
        }
    }

    #[test]
    fn resident_and_origin_lists_can_follow_but_cannot_open_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path();
        std::fs::write(
            app.join("app.json"),
            r#"{"app":{"id":"com.example.list","name":"List"}}"#,
        )
        .unwrap();
        for (attr, end) in [
            ("scrollFollowEnd=true", false),
            ("scroll-start=\"end\"", true),
        ] {
            std::fs::write(app.join("app.contract"), source(attr)).unwrap();
            let resident = super::super::resident::Resident::preflight("list", app);
            let origin = crate::admit_ios_plan(&plan(attr), app, true);
            if end {
                let error = resident.unwrap_err();
                assert!(error.to_string().contains("scroll-start"), "{error}");
                assert!(origin
                    .unwrap_err()
                    .iter()
                    .any(|r| r.key.as_deref() == Some("list.window-policy")));
            } else {
                resident.unwrap();
                origin.unwrap();
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn seeded_late_gesture_callbacks_cannot_move_a_recycled_list() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("main.swift");
        let harness = include_str!("../../tests/list/Placement.swift");
        let hooks = super::HOOKS
            .lines()
            .filter(|line| line.contains("Hook("))
            .collect::<Vec<_>>()
            .join("\n");
        let host =
            include_str!("../../../list-placement/ListPlacement.swift").replace("import UIKit", "");
        std::fs::write(&script, format!("{harness}\n{hooks}\n{host}")).unwrap();
        let output = std::process::Command::new("xcrun")
            .args(["swift", "-swift-version", "6", "-warnings-as-errors"])
            .arg(script)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn the_hooks_call_the_captured_entries() {
        let (mut header, mut swift) = (String::new(), String::new());
        super::emit("exact_clock_shown_", &mut header, &mut swift);
        assert!(header.contains("bool exact_clock_shown_placed(void *, uint64_t, uint32_t, const ExactSceneTarget *, uint32_t, uint32_t, uint32_t, double, double, bool);"));
        assert!(swift.contains("let exact_session_place_lists = exact_clock_shown_place_lists\n"));
        assert!(swift.contains(
            "func applyListPlacementsHook(_ view: SessionView) { view.applyListPlacements() }"
        ));
    }
}
