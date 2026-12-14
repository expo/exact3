#[path = "../navigation_forms/observer.rs"]
mod observer;

use exact_apple_tool::{
    build::{self, Options},
    root,
    simulator::{simctl, Simulator},
    Result,
};
use std::{collections::BTreeMap, fs, path::Path};

#[test]
#[ignore = "reads the routed and plain iOS automation trees through XCTest"]
fn tagged_buttons_have_one_native_scroll_path() -> Result<()> {
    super::hourly::catalogue(true)?;
    let out = root().join("target/accessibility-duplicate");
    let mut products = Vec::new();
    for (kind, body) in [
        ("routed", include_str!("duplicate-screen.contract")),
        ("plain", include_str!("duplicate-plain.contract")),
        ("painted", include_str!("duplicate-painted.contract")),
        ("barred", include_str!("duplicate-painted.contract")),
    ] {
        let name = format!("accessibility-duplicate-{kind}");
        let source = out.join(&name);
        fs::create_dir_all(&source).map_err(|error| error.to_string())?;
        fs::copy(root().join("apps/hello/app.json"), source.join("app.json"))
            .map_err(|error| error.to_string())?;
        let contract = source.join("app.contract");
        // The barred product is the painted screen with its navigation bar shown.
        let body = if kind == "barred" {
            body.replace(" navigationBar=\"none\"", "")
        } else {
            body.to_owned()
        };
        fs::write(&contract, format!("fn stripCount() -> number = 3\n{body}"))
            .map_err(|error| error.to_string())?;
        if kind == "painted" {
            products.push(build::build_scroll_only_automation_seed(
                "accessibility-duplicate-painted-seed",
                &contract,
            )?);
        }
        for development in [true, false] {
            products.push(build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                &name,
                &contract,
            )?);
        }
    }
    let mut device = Simulator::named(&format!("accessibility-duplicate-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for product in &products {
            observer::install(&device.id, &product.bundle)?;
        }
        observer::observe(
            &device.id,
            &out.join(std::process::id().to_string()),
            include_str!("DuplicateSnapshot.swift"),
            "AX ",
        )?;
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "verifies nested testId containers, wrapped viewless groups, and modal sheets expose each descendant once via XCTest"]
fn nested_test_id_containers_expose_each_descendant_once() -> Result<()> {
    super::hourly::catalogue(true)?;
    let out = root().join(format!(
        "target/accessibility-duplicate-containers-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    let source = out.join("accessibility-duplicate-containers");
    fs::create_dir_all(&source).map_err(|error| error.to_string())?;
    fs::copy(root().join("apps/hello/app.json"), source.join("app.json"))
        .map_err(|error| error.to_string())?;
    let contract = source.join("app.contract");
    fs::write(&contract, include_str!("duplicate-containers.contract"))
        .map_err(|error| error.to_string())?;

    let mut products = Vec::new();
    products.push(build::build_scroll_only_automation_seed(
        "accessibility-duplicate-containers-seed",
        &contract,
    )?);
    products.push(build::build_app_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "accessibility-duplicate-containers",
        &contract,
    )?);

    let mut device = Simulator::named(&format!(
        "accessibility-duplicate-containers-{}",
        std::process::id()
    ))?;
    let result = (|| -> Result<()> {
        for product in &products {
            observer::install(&device.id, &product.bundle)?;
        }
        observer::observe(
            &device.id,
            &out.join("observe"),
            include_str!("ContainersSnapshot.swift"),
            "AX ",
        )?;
        Ok(())
    })();
    let deleted = device.delete();
    let _ = fs::remove_dir_all(&out);
    result?;
    deleted
}

fn parse_duplicate_counts(output: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let Some(line) = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("DUPLICATE_AUTOMATION_VISITS:"))
    else {
        return counts;
    };
    let list = line.split(" (").next().unwrap_or(line);
    for entry in list.split(',') {
        let Some((id, raw)) = entry.trim().split_once('=') else {
            continue;
        };
        if let Ok(count) = raw.trim().parse::<usize>() {
            counts.insert(id.trim().to_owned(), count);
        }
    }
    counts
}

fn assert_duplicates(counts: &BTreeMap<String, usize>, expected: &[&str], label: &str, raw: &str) {
    for &id in expected {
        let seen = counts.get(id).copied().unwrap_or(0);
        assert!(
            seen > 1,
            "{label}: expected {id} to have count > 1, got {seen}; counts={counts:?}\noutput={raw}"
        );
    }
}

fn assert_missing(counts: &BTreeMap<String, usize>, expected: &[&str], label: &str, raw: &str) {
    for &id in expected {
        let seen = counts.get(id).copied().unwrap_or(usize::MAX);
        assert_eq!(
            seen, 0,
            "{label}: expected {id} to drop to 0, got {seen}; counts={counts:?}\noutput={raw}"
        );
    }
}

fn spawn_expect_seed_failure(device_id: &str, bin: &Path, label: &str) -> String {
    let path = bin.to_str().expect("UTF-8 probe binary path");
    match simctl(&["spawn", device_id, path]) {
        Ok(stdout) => panic!("{label}: expected non-zero exit with duplicates, got Ok({stdout})"),
        Err(error) => error.to_string(),
    }
}

#[test]
#[ignore = "verifies AutomationList, SceneContent, wrapped viewless groups, modal SceneContent isolation, and setContainerElements with paired W1 seeds"]
fn container_automation_list_independently_guards_scene_content_and_containers() -> Result<()> {
    let app_src =
        fs::read_to_string(root().join("apple/swift/App.swift")).map_err(|e| e.to_string())?;
    assert!(
        app_src.contains(
            "containerAutomationList(self, $0.accessibleContent(UInt32(tag), forAutomation: true))"
        ),
        "App.swift SceneContent.automationElements must prune via containerAutomationList"
    );
    assert!(
        !app_src.contains("automationList("),
        "App.swift must not bypass containerAutomationList with scroll-only automationList"
    );

    let dir = root().join(format!(
        "target/accessibility-container-probe-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("Scene.h"), exact_scene::ADMISSION_HEADERS[0].0)
        .map_err(|e| e.to_string())?;
    fs::write(dir.join("Scene.swift"), exact_scene::ADMISSION_HEADERS[0].1)
        .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("SceneAccessibility.swift"),
        exact_scene::ACCESSIBILITY_SWIFT,
    )
    .map_err(|e| e.to_string())?;
    let bridge_h = r#"#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "Scene.h"
struct ExactIdentifierCursor;
typedef void (*ExactIdentifierCallback)(void *, uint32_t, uint32_t, const uint8_t *, size_t);
struct ExactIdentifierCursor *exact_session_identifiers(void *session, struct ExactIdentifierCursor *cursor, void *context, ExactIdentifierCallback cb);
"#;
    let stubs_c = r#"#include "Probe.h"
struct ExactIdentifierCursor *exact_session_identifiers(void *session, struct ExactIdentifierCursor *cursor, void *context, ExactIdentifierCallback cb) {
    (void)session; (void)context; (void)cb;
    return cursor;
}
"#;
    fs::write(dir.join("Probe.h"), bridge_h).map_err(|e| e.to_string())?;
    fs::write(dir.join("stubs.c"), stubs_c).map_err(|e| e.to_string())?;

    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;
    let triple = "arm64-apple-ios16.0-simulator";
    let stub_obj = dir.join("stubs.o");
    exact_apple_tool::run(
        "xcrun",
        &[
            "clang".into(),
            "-isysroot".into(),
            sdk.clone(),
            "-target".into(),
            triple.into(),
            "-c".into(),
            dir.join("stubs.c").display().to_string(),
            "-I".into(),
            dir.display().to_string(),
            "-o".into(),
            stub_obj.display().to_string(),
        ],
    )?;

    let harness_swift = r#"import Foundation
import UIKit

@inline(__always) func isSceneContentPublisher(_ view: UIView) -> Bool { view is SceneContent }
func argument(_ name: String) -> String? { nil }

final class Revision {
  var nodes: [ExactSceneNode] = []
  var roles: [ExactSceneAuthored] = []
  var texts: [ExactSceneText] = []
  var removals: [ExactSceneRemoval] = []
}

final class Snapshot {
  var nodesMap: [UInt32: ExactSceneNode] = [:]
  var parents: [UInt32: Int64] = [:]
  var childrenMap: [UInt32: [UInt32]] = [:]
  var rolesMap: [UInt32: SceneRole] = [:]
  var namesMap: [UInt32: String] = [:]
  var textsMap: [UInt32: String] = [:]
  var authoredMap: [UInt32: ExactSceneAuthored] = [:]
  var orderList: [UInt32] = []

  var all: [UInt32] { orderList }
  var order: [UInt32] { orderList }
  var hasModal: Bool { false }
  func node(_ id: UInt32) -> ExactSceneNode? { nodesMap[id] }
  func parent(_ id: UInt32) -> Int64 { parents[id] ?? -1 }
  func children(_ id: UInt32) -> [UInt32] { childrenMap[id] ?? [] }
  func place(_ id: UInt32) -> Int? { orderList.firstIndex(of: id) }
  func role(_ id: UInt32) -> SceneRole { rolesMap[id] ?? .none }
  func name(_ id: UInt32) -> String { namesMap[id] ?? "" }
  func text(_ id: UInt32) -> String { textsMap[id] ?? "" }
  func inert(_ id: UInt32) -> Bool { false }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    guard table == .authored else { return nil }
    return authoredMap[id] as? T
  }
  func subtree(_ roots: [UInt32]) -> [UInt32] { roots }
  func add(
    _ id: UInt32, parent: Int64, role: SceneRole, name: String = "", text: String = "",
    kind: SceneKind = .box
  ) {
    nodesMap[id] = ExactSceneNode(
      node: id, generation: 1, kind: kind.rawValue, flags: 0,
      x: 0, y: Float(id * 20), width: 200, height: 40,
      children_offset: 0, children_count: 0)
    parents[id] = parent
    if parent >= 0 { childrenMap[UInt32(parent), default: []].append(id) }
    rolesMap[id] = role
    namesMap[id] = name
    textsMap[id] = text
    if role != .none {
      authoredMap[id] = ExactSceneAuthored(node: id, role: role.rawValue, state: 0, value: 0)
    }
    orderList.append(id)
  }
}

final class SessionView: UIView {
  var snapshot: Snapshot?
  var views: [UInt32: UIView] = [:]
  var accessObjects: [UInt32: (UInt32, UIAccessibilityElement)] = [:]
  var presentedStates: [UInt32: UInt32] = [:]
  var containerAccess = Set<ObjectIdentifier>()
  var liveRegionCadence: [UInt32: (TimeInterval, String)] = [:]
  var openModal: UInt32?
  var announcements: [[String: Any]] = []
  var testIdentifiers = TestIdentifiers()
  var sceneContents: [UInt32: SceneContent] = [:]

  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    guard let snapshot, let n = snapshot.node(id) else { return nil }
    var at = snapshot.parent(id)
    while at >= 0 {
      let ancestor = UInt32(at)
      if let content = sceneContents[ancestor] { return (content, n.frame) }
      if let view = views[ancestor] { return (view, n.frame) }
      at = snapshot.parent(ancestor)
    }
    return (self, n.frame)
  }
  func accessibleContent(_ root: UInt32?, forAutomation: Bool = false) -> [Any] {
    accessibleTree(root, forAutomation: forAutomation)
  }
  @available(iOS 17.0, *)
  override var automationElements: [Any]? {
    get { containerAutomationList(self, accessibleContent(nil, forAutomation: true)) }
    set { super.automationElements = newValue }
  }
}

final class SceneContent: UIView {
  weak var host: SessionView?
  @available(iOS 17.0, *)
  override var automationElements: [Any]? {
    get {
      #if SEED_SCENE_SCROLL_ONLY
        return host.map { automationList($0.accessibleContent(UInt32(tag), forAutomation: true)) }
      #else
        return host.map {
          containerAutomationList(self, $0.accessibleContent(UInt32(tag), forAutomation: true))
        }
      #endif
    }
    set { super.automationElements = newValue }
  }
}

final class AXScrollView: UIScrollView {
  private var authoredContainerType: UIAccessibilityContainerType = .none
  override var accessibilityContainerType: UIAccessibilityContainerType {
    get {
      authoredContainerType == .none
        ? (UIAccessibilityContainerType(rawValue: 12) ?? .none)
        : authoredContainerType
    }
    set { authoredContainerType = newValue }
  }
}

@available(iOS 17.0, *)
@MainActor
func walkAutomation(_ object: NSObject, visits: inout [String: Int]) {
  let id =
    (object as? UIView)?.accessibilityIdentifier
    ?? (object as? UIAccessibilityElement)?.accessibilityIdentifier
  if let id, !id.isEmpty {
    visits[id, default: 0] += 1
  }
  if let view = object as? UIView {
    if view.isHidden || view.accessibilityElementsHidden { return }
    let semanticContainer: Bool
    switch view.accessibilityContainerType {
    case .semanticGroup, .landmark, .list, .dataTable: semanticContainer = true
    case .none: semanticContainer = view.accessibilityTraits.contains(.tabBar)
    @unknown default: semanticContainer = view.accessibilityTraits.contains(.tabBar)
    }
    if let own = view.automationElements,
      !own.isEmpty || semanticContainer
    {
      for child in own {
        if let childObj = child as? NSObject { walkAutomation(childObj, visits: &visits) }
      }
      return
    }
    if !view.isAccessibilityElement {
      for sub in view.subviews { walkAutomation(sub, visits: &visits) }
    }
  } else if let own = object.automationElements {
    for child in own {
      if let childObj = child as? NSObject { walkAutomation(childObj, visits: &visits) }
    }
  }
}

@main
struct ProbeMain {
  @MainActor
  static func main() {
    guard #available(iOS 17.0, *) else { fatalError("iOS 17+ required") }

    // Cycle safety check for accessibilityContainerView.
    let cycA = UIAccessibilityElement(accessibilityContainer: UIView())
    let cycB = UIAccessibilityElement(accessibilityContainer: cycA)
    cycA.accessibilityContainer = cycB
    if accessibilityContainerView(cycA) != nil {
      fputs("CYCLE_GUARD_FAILED\n", stderr)
      exit(1)
    }

    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let s = Snapshot()
    // 1: <main testId="app-root"> (painted UIView) -> SceneContent (tag=2)
    s.add(1, parent: -1, role: .none)
    s.add(2, parent: 1, role: .none)
    // Nested testId UIView containers directly in SceneContent:
    s.add(3, parent: 2, role: .none)
    s.add(4, parent: 3, role: .none)
    s.add(5, parent: 4, role: .none)
    s.add(6, parent: 5, role: .button, name: "Menu", kind: .button)
    s.add(7, parent: 5, role: .button, name: "Continue", kind: .button)
    // Case (e): View-backed landmark region container inside SceneContent (with nested group):
    s.add(8, parent: 2, role: .region, name: "Workspace")
    s.add(9, parent: 8, role: .none)
    s.add(10, parent: 9, role: .none)
    s.add(11, parent: 10, role: .button, name: "Inspect", kind: .button)
    s.add(12, parent: 8, role: .group, name: "Region Group")
    s.add(13, parent: 12, role: .button, name: "Region Action", kind: .button)
    // Case (a): Direct viewless semantic group container inside SceneContent:
    s.add(14, parent: 2, role: .group, name: "Quick Actions")
    s.add(15, parent: 14, role: .none)
    s.add(16, parent: 15, role: .none)
    s.add(17, parent: 16, role: .button, name: "Deploy", kind: .button)
    // Case (b): Untagged painted column -> viewless group -> button:
    s.add(18, parent: 2, role: .none)
    s.add(19, parent: 18, role: .group, name: "Untagged Group")
    s.add(20, parent: 19, role: .button, name: "Untagged Action", kind: .button)
    // Case (b2): Untagged UIScrollView -> viewless radiogroup -> radio button:
    s.add(21, parent: 2, role: .none)
    s.add(22, parent: 21, role: .radiogroup, name: "Choices")
    s.add(23, parent: 22, role: .radio, name: "Radio 1", kind: .button)
    // Case (c): Tagged painted column -> viewless group -> nested views + viewless status:
    s.add(24, parent: 2, role: .none)
    s.add(25, parent: 24, role: .group, name: "Wrapped Group")
    s.add(26, parent: 25, role: .none)
    s.add(27, parent: 26, role: .none)
    s.add(28, parent: 27, role: .button, name: "Wrapped Action", kind: .button)
    s.add(29, parent: 25, role: .status, name: "Wrapped Note", text: "Wrapped Note")
    // Case (d): Tagged UIScrollView -> viewless group -> button:
    s.add(30, parent: 2, role: .none)
    s.add(31, parent: 30, role: .group, name: "Feed Group")
    s.add(32, parent: 31, role: .button, name: "Feed Action", kind: .button)
    // Case (f): Detached presented modal sheet SceneContent (tag=33) outside SessionView:
    s.add(33, parent: 1, role: .none)
    s.add(34, parent: 33, role: .none)
    s.add(35, parent: 34, role: .button, name: "Modal Action", kind: .button)
    s.add(36, parent: 34, role: .status, name: "Modal Note", text: "Modal Note")
    // Case (g): Semantic UIScrollView (role="region") -> viewless group -> button:
    s.add(37, parent: 2, role: .region, name: "Scroll Region")
    s.add(38, parent: 37, role: .group, name: "Scroll Region Group")
    s.add(39, parent: 38, role: .button, name: "Scroll Region", kind: .button)
    // Case (g2): Tagged outer wrapper -> untagged semantic UIScrollView -> viewless group -> button:
    s.add(40, parent: 2, role: .none)
    s.add(41, parent: 40, role: .region, name: "Outer Scroll Region")
    s.add(42, parent: 41, role: .group, name: "Outer Scroll Group")
    s.add(43, parent: 42, role: .button, name: "Outer Scroll", kind: .button)
    // Case (h): Untagged painted role="list" -> role="listitem" -> viewless group -> button:
    s.add(44, parent: 2, role: .list)
    s.add(45, parent: 44, role: .listitem)
    s.add(46, parent: 45, role: .group, name: "List Group")
    s.add(47, parent: 46, role: .button, name: "List Action", kind: .button)
    host.snapshot = s

    let mainView = UIView(frame: host.bounds)
    let sceneContent = SceneContent(frame: host.bounds)
    sceneContent.host = host
    sceneContent.tag = 2
    host.sceneContents[2] = sceneContent

    let drawerStage = UIView(frame: CGRect(x: 0, y: 0, width: 390, height: 100))
    let screenFrame = UIView(frame: drawerStage.bounds)
    let homeScreen = UIView(frame: screenFrame.bounds)
    let menuBtn = UIButton(type: .system)
    menuBtn.accessibilityLabel = "Menu"
    let continueBtn = UIButton(type: .system)
    continueBtn.accessibilityLabel = "Continue"

    let regionView = UIView(frame: CGRect(x: 0, y: 100, width: 390, height: 100))
    regionView.accessibilityLabel = "Workspace"
    let regionStage = UIView(frame: regionView.bounds)
    let regionCard = UIView(frame: regionStage.bounds)
    let regionBtn = UIButton(type: .system)
    regionBtn.accessibilityLabel = "Inspect"
    let regionGroupBtn = UIButton(type: .system)
    regionGroupBtn.accessibilityLabel = "Region Action"

    let groupWrap = UIView(frame: CGRect(x: 0, y: 200, width: 390, height: 60))
    let groupInner = UIView(frame: groupWrap.bounds)
    let groupBtn = UIButton(type: .system)
    groupBtn.accessibilityLabel = "Deploy"

    let untaggedCol = UIView(frame: CGRect(x: 0, y: 260, width: 390, height: 50))
    let untaggedGroupBtn = UIButton(type: .system)
    untaggedGroupBtn.accessibilityLabel = "Untagged Action"

    let untaggedScroll = AXScrollView(frame: CGRect(x: 0, y: 310, width: 390, height: 50))
    let untaggedRadioBtn = UIButton(type: .system)
    untaggedRadioBtn.accessibilityLabel = "Radio 1"

    let taggedOuter = UIView(frame: CGRect(x: 0, y: 360, width: 390, height: 60))
    let wrappedGroupWrap = UIView(frame: taggedOuter.bounds)
    let wrappedGroupInner = UIView(frame: wrappedGroupWrap.bounds)
    let wrappedGroupBtn = UIButton(type: .system)
    wrappedGroupBtn.accessibilityLabel = "Wrapped Action"

    let feedScroll = AXScrollView(frame: CGRect(x: 0, y: 420, width: 390, height: 60))
    let feedGroupBtn = UIButton(type: .system)
    feedGroupBtn.accessibilityLabel = "Feed Action"

    let scrollRegion = AXScrollView(frame: CGRect(x: 0, y: 480, width: 390, height: 48))
    scrollRegion.accessibilityLabel = "Scroll Region"
    let scrollRegionBtn = UIButton(type: .system)
    scrollRegionBtn.accessibilityLabel = "Scroll Region"

    let outerWrap = UIView(frame: CGRect(x: 0, y: 528, width: 390, height: 48))
    let outerScrollRegion = AXScrollView(frame: outerWrap.bounds)
    outerScrollRegion.accessibilityLabel = "Outer Scroll Region"
    let outerScrollBtn = UIButton(type: .system)
    outerScrollBtn.accessibilityLabel = "Outer Scroll"

    let untaggedList = UIView(frame: CGRect(x: 0, y: 576, width: 390, height: 48))
    let untaggedListItem = UIView(frame: untaggedList.bounds)
    let listGroupBtn = UIButton(type: .system)
    listGroupBtn.accessibilityLabel = "List Action"

    // Detached modal window subtree (simulates UIKit UITransitionView -> SceneContent outside SessionView).
    let modalTransition = UIView(frame: host.bounds)
    let modalSceneContent = SceneContent(frame: host.bounds)
    modalSceneContent.host = host
    modalSceneContent.tag = 33
    host.sceneContents[33] = modalSceneContent
    let modalCard = UIView(frame: CGRect(x: 0, y: 0, width: 390, height: 120))
    let modalActionBtn = UIButton(type: .system)
    modalActionBtn.accessibilityLabel = "Modal Action"

    host.addSubview(mainView)
    mainView.addSubview(sceneContent)
    sceneContent.addSubview(drawerStage)
    drawerStage.addSubview(screenFrame)
    screenFrame.addSubview(homeScreen)
    homeScreen.addSubview(menuBtn)
    homeScreen.addSubview(continueBtn)

    sceneContent.addSubview(regionView)
    regionView.addSubview(regionStage)
    regionStage.addSubview(regionCard)
    regionCard.addSubview(regionBtn)
    regionView.addSubview(regionGroupBtn)

    sceneContent.addSubview(groupWrap)
    groupWrap.addSubview(groupInner)
    groupInner.addSubview(groupBtn)

    sceneContent.addSubview(untaggedCol)
    untaggedCol.addSubview(untaggedGroupBtn)

    sceneContent.addSubview(untaggedScroll)
    untaggedScroll.addSubview(untaggedRadioBtn)

    sceneContent.addSubview(taggedOuter)
    taggedOuter.addSubview(wrappedGroupWrap)
    wrappedGroupWrap.addSubview(wrappedGroupInner)
    wrappedGroupInner.addSubview(wrappedGroupBtn)

    sceneContent.addSubview(feedScroll)
    feedScroll.addSubview(feedGroupBtn)

    sceneContent.addSubview(scrollRegion)
    scrollRegion.addSubview(scrollRegionBtn)

    sceneContent.addSubview(outerWrap)
    outerWrap.addSubview(outerScrollRegion)
    outerScrollRegion.addSubview(outerScrollBtn)

    sceneContent.addSubview(untaggedList)
    untaggedList.addSubview(untaggedListItem)
    untaggedListItem.addSubview(listGroupBtn)

    modalTransition.addSubview(modalSceneContent)
    modalSceneContent.addSubview(modalCard)
    modalCard.addSubview(modalActionBtn)

    host.views = [
      1: mainView,
      3: drawerStage, 4: screenFrame, 5: homeScreen, 6: menuBtn, 7: continueBtn,
      8: regionView, 9: regionStage, 10: regionCard, 11: regionBtn, 13: regionGroupBtn,
      15: groupWrap, 16: groupInner, 17: groupBtn,
      18: untaggedCol, 20: untaggedGroupBtn,
      21: untaggedScroll, 23: untaggedRadioBtn,
      24: taggedOuter, 26: wrappedGroupWrap, 27: wrappedGroupInner, 28: wrappedGroupBtn,
      30: feedScroll, 32: feedGroupBtn,
      34: modalCard, 35: modalActionBtn,
      37: scrollRegion, 39: scrollRegionBtn,
      40: outerWrap, 41: outerScrollRegion, 43: outerScrollBtn,
      44: untaggedList, 45: untaggedListItem, 47: listGroupBtn,
    ]
    for (nodeId, view) in host.views {
      view.tag = Int(nodeId)
    }
    let ids: [(UInt32, String)] = [
      (1, "app-root"),
      (3, "drawer-stage"), (4, "screen-frame"), (5, "home-screen"),
      (6, "menu"), (7, "onboarding-continue"),
      (8, "workspace-region"), (9, "region-stage"), (10, "region-card"), (11, "region-action"),
      (12, "region-group"), (13, "region-group-btn"),
      (14, "direct-group"), (15, "group-wrap"), (16, "group-inner"), (17, "group-action"),
      (19, "untagged-group"), (20, "untagged-group-btn"),
      (22, "untagged-radiogroup"), (23, "untagged-radio-btn"),
      (24, "tagged-outer"), (25, "wrapped-group"), (26, "wrapped-group-wrap"),
      (27, "wrapped-group-inner"), (28, "wrapped-group-action"), (29, "wrapped-group-note"),
      (30, "feed-scroll"), (31, "feed-group"), (32, "feed-group-btn"),
      (34, "modal-card"), (35, "modal-action"), (36, "modal-note"),
      (37, "scroll-region"), (38, "scroll-region-group"), (39, "scroll-region-btn"),
      (40, "outer-wrap"), (42, "outer-scroll-group"), (43, "outer-scroll-btn"),
      (46, "list-group"), (47, "list-group-btn"),
    ]
    for (slot, (nodeId, name)) in ids.enumerated() {
      host.testIdentifiers.names[nodeId] = (UInt32(slot + 1), name)
      host.views[nodeId]?.accessibilityIdentifier = name
    }
    host.presentAccess(regionView, 8)
    host.presentAccess(scrollRegion, 37)
    host.presentAccess(outerScrollRegion, 41)
    host.presentAccess(untaggedList, 44)
    host.presentAccess(untaggedListItem, 45)

    // Case (i): Viewless inline modal (alertdialog) inside tagged painted wrapper with direct
    // Cancel button, nested viewless group, and tagged card containing a nested viewless group.
    let inlineHost = SessionView(frame: CGRect(x: 0, y: 0, width: 390, height: 400))
    let ms = Snapshot()
    ms.add(1, parent: -1, role: .none)
    ms.add(2, parent: 1, role: .alertdialog, name: "Inline Dialog")
    ms.add(3, parent: 2, role: .button, name: "Cancel", kind: .button)
    ms.add(4, parent: 2, role: .group, name: "Dialog Group")
    ms.add(5, parent: 4, role: .button, name: "Group Action", kind: .button)
    ms.add(6, parent: 2, role: .none)
    ms.add(7, parent: 6, role: .group, name: "Dialog Card Group")
    ms.add(8, parent: 7, role: .button, name: "Card Action", kind: .button)
    inlineHost.snapshot = ms
    let modalHostView = UIView(frame: inlineHost.bounds)
    let dialogCancelBtn = UIButton(type: .system)
    dialogCancelBtn.accessibilityLabel = "Cancel"
    let dialogGroupBtn = UIButton(type: .system)
    dialogGroupBtn.accessibilityLabel = "Group Action"
    let dialogCardView = UIView(frame: CGRect(x: 0, y: 80, width: 390, height: 60))
    let dialogCardGroupBtn = UIButton(type: .system)
    dialogCardGroupBtn.accessibilityLabel = "Card Action"
    inlineHost.addSubview(modalHostView)
    modalHostView.addSubview(dialogCancelBtn)
    modalHostView.addSubview(dialogGroupBtn)
    modalHostView.addSubview(dialogCardView)
    dialogCardView.addSubview(dialogCardGroupBtn)
    inlineHost.views = [
      1: modalHostView, 3: dialogCancelBtn, 5: dialogGroupBtn,
      6: dialogCardView, 8: dialogCardGroupBtn,
    ]
    for (nodeId, view) in inlineHost.views {
      view.tag = Int(nodeId)
    }
    let modalIds: [(UInt32, String)] = [
      (1, "modal-host"), (2, "inline-dialog"), (3, "dialog-cancel"),
      (4, "dialog-group"), (5, "dialog-group-action"),
      (6, "dialog-card"), (7, "dialog-card-group"), (8, "dialog-card-group-btn"),
    ]
    for (slot, (nodeId, name)) in modalIds.enumerated() {
      inlineHost.testIdentifiers.names[nodeId] = (UInt32(slot + 1), name)
      inlineHost.views[nodeId]?.accessibilityIdentifier = name
    }

    var visits: [String: Int] = [:]
    walkAutomation(host, visits: &visits)
    walkAutomation(modalTransition, visits: &visits)
    walkAutomation(inlineHost, visits: &visits)
    let expected = ids.map(\.1) + [
      "inline-dialog", "dialog-cancel", "dialog-group", "dialog-group-action",
      "dialog-card", "dialog-card-group", "dialog-card-group-btn",
    ]
    var bad = expected.compactMap { id -> String? in
      let seen = visits[id, default: 0]
      return seen == 1 ? nil : "\(id)=\(seen)"
    }
    if visits["modal-host", default: 0] != 0 {
      bad.append("modal-host=\(visits["modal-host", default: 0])")
    }
    if !bad.isEmpty {
      let rootElems = host.automationElements ?? []
      let sceneElems = sceneContent.automationElements ?? []
      let modalElems = modalSceneContent.automationElements ?? []
      fputs(
        "DUPLICATE_AUTOMATION_VISITS: \(bad.joined(separator: ", ")) (root=\(rootElems.count) scene=\(sceneElems.count) modal=\(modalElems.count))\n",
        stderr)
      exit(1)
    }
    print("CONTAINER_AUTOMATION_OK: \(expected.count) unique nodes")
  }
}
"#;
    fs::write(dir.join("Harness.swift"), harness_swift).map_err(|e| e.to_string())?;

    let test_ids_path = root().join("apple/swift/TestIdentifiers.swift");
    let test_ids_src = fs::read_to_string(&test_ids_path).map_err(|e| e.to_string())?;
    let seed_raw_anchor = "container.automationElements = children.map {\n        if let view = container as? UIView { return containerAutomationList(view, $0) }\n        return viewlessAutomationList(\n          self as UIView, container, $0, modal: modal, publishes: isPublishedUntaggedContainer)\n      }";
    assert!(
        test_ids_src.contains(seed_raw_anchor),
        "TestIdentifiers.swift containerAutomationList anchor missing"
    );
    let seed_raw_path = dir.join("TestIdentifiersSeedRaw.swift");
    fs::write(
        &seed_raw_path,
        test_ids_src.replacen(
            seed_raw_anchor,
            "container.automationElements = children",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let seed_uiview_only_path = dir.join("TestIdentifiersSeedViewOnly.swift");
    fs::write(
        &seed_uiview_only_path,
        test_ids_src.replacen(
            seed_raw_anchor,
            "container.automationElements = children.map { kids in\n        (container as? UIView).map { containerAutomationList($0, kids) } ?? kids\n      }",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let seed_untagged_list_path = dir.join("TestIdentifiersSeedUntaggedList.swift");
    fs::write(
        &seed_untagged_list_path,
        test_ids_src.replacen(
            "publishes: isPublishedUntaggedContainer",
            "publishes: { _ in false }",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let auto_list_path = root().join("apple/swift/AutomationList.swift");
    let auto_list_src = fs::read_to_string(&auto_list_path).map_err(|e| e.to_string())?;

    let wrapped_group_anchor = "  return scope.rootAutomationList(elements, entered: entered)";
    assert!(
        auto_list_src.contains(wrapped_group_anchor),
        "AutomationList.swift wrapped viewless group anchor missing"
    );
    let seed_wrapped_group_path = dir.join("AutomationListSeedWrappedGroup.swift");
    fs::write(
        &seed_wrapped_group_path,
        auto_list_src.replacen(
            wrapped_group_anchor,
            "  _ = entered\n  return scope.rootAutomationList(elements)",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let semantic_scroll_anchor =
        "      if view.isAccessibilityElement || isSemanticContainer(view) {";
    assert!(
        auto_list_src.contains(semantic_scroll_anchor),
        "AutomationList.swift semantic scroll anchor missing"
    );
    let seed_semantic_scroll_path = dir.join("AutomationListSeedSemanticScroll.swift");
    fs::write(
        &seed_semantic_scroll_path,
        auto_list_src.replacen(
            semantic_scroll_anchor,
            "      if !(view is UIScrollView), view.isAccessibilityElement || isSemanticContainer(view) {",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let private_container_anchor = "  @unknown default:\n    // UIKit's accessibility bundle reports private container types (e.g. rawValue 12 on\n    // plain UIScrollView) for views that still traverse subviews instead of an explicit list.\n    return view.accessibilityTraits.contains(.tabBar)";
    assert!(
        auto_list_src.contains(private_container_anchor),
        "AutomationList.swift private container type anchor missing"
    );
    let seed_private_container_path = dir.join("AutomationListSeedPrivateContainer.swift");
    fs::write(
        &seed_private_container_path,
        auto_list_src.replacen(
            private_container_anchor,
            "  @unknown default:\n    return true",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let inline_modal_anchor = "  let entered =\n    isModal\n    ? false\n    : root.isTraversedBySubviews(scope, stoppingAt: boundary, publishes: publishes)";
    assert!(
        auto_list_src.contains(inline_modal_anchor),
        "AutomationList.swift inline modal anchor missing"
    );
    let seed_inline_modal_path = dir.join("AutomationListSeedInlineModal.swift");
    fs::write(
        &seed_inline_modal_path,
        auto_list_src.replacen(
            inline_modal_anchor,
            "  _ = (isModal, boundary)\n  let entered = root.isTraversedBySubviews(scope, publishes: publishes)",
            1,
        ),
    )
    .map_err(|e| e.to_string())?;

    let modal_scene_anchor = "      } else if isSceneContentPublisher(view) && !view.isDescendant(of: self) {\n        // A presented modal, popover, or external SceneContent lives outside self;\n        // UIKit always asks it directly for its subtree.\n        path = .scene\n";
    assert!(
        auto_list_src.contains(modal_scene_anchor),
        "AutomationList.swift external SceneContent anchor missing"
    );
    let seed_modal_scene_path = dir.join("AutomationListSeedModalScene.swift");
    fs::write(
        &seed_modal_scene_path,
        auto_list_src.replacen(modal_scene_anchor, "", 1),
    )
    .map_err(|e| e.to_string())?;

    let compile_probe = |out_name: &str,
                         swift_version: &str,
                         test_ids_file: &Path,
                         auto_list_file: &Path,
                         extra_defines: &[&str]|
     -> Result<std::path::PathBuf> {
        let bin = dir.join(out_name);
        let mut args = vec![
            "swiftc".into(),
            "-parse-as-library".into(),
            "-sdk".into(),
            sdk.clone(),
            "-target".into(),
            triple.into(),
            "-swift-version".into(),
            swift_version.into(),
            "-D".into(),
            "ACCESSIBILITY".into(),
            "-D".into(),
            "LANDMARKS".into(),
            "-D".into(),
            "TEST_IDENTIFIERS".into(),
            "-import-objc-header".into(),
            dir.join("Probe.h").display().to_string(),
        ];
        for def in extra_defines {
            args.push("-D".into());
            args.push((*def).into());
        }
        args.push(dir.join("Scene.swift").display().to_string());
        args.push(dir.join("SceneAccessibility.swift").display().to_string());
        args.push(
            root()
                .join("apple/swift/Accessibility.swift")
                .display()
                .to_string(),
        );
        args.push(test_ids_file.display().to_string());
        args.push(auto_list_file.display().to_string());
        args.push(
            root()
                .join("apple/swift/AutomationScroll.swift")
                .display()
                .to_string(),
        );
        args.push(dir.join("Harness.swift").display().to_string());
        args.push(stub_obj.display().to_string());
        args.push("-o".into());
        args.push(bin.display().to_string());
        exact_apple_tool::run_swift(&args, &dir)?;
        Ok(bin)
    };

    let control_bin = compile_probe("probe_control", "5", &test_ids_path, &auto_list_path, &[])?;
    let control_swift6 = compile_probe(
        "probe_control_swift6",
        "6",
        &test_ids_path,
        &auto_list_path,
        &[],
    )?;
    let seed_scene_bin = compile_probe(
        "probe_seed_scene",
        "5",
        &test_ids_path,
        &auto_list_path,
        &["SEED_SCENE_SCROLL_ONLY"],
    )?;
    let seed_raw_bin = compile_probe("probe_seed_raw", "5", &seed_raw_path, &auto_list_path, &[])?;
    let seed_view_only_bin = compile_probe(
        "probe_seed_view_only",
        "5",
        &seed_uiview_only_path,
        &auto_list_path,
        &[],
    )?;
    let seed_wrapped_group_bin = compile_probe(
        "probe_seed_wrapped_group",
        "5",
        &test_ids_path,
        &seed_wrapped_group_path,
        &[],
    )?;
    let seed_modal_scene_bin = compile_probe(
        "probe_seed_modal_scene",
        "5",
        &test_ids_path,
        &seed_modal_scene_path,
        &[],
    )?;
    let seed_semantic_scroll_bin = compile_probe(
        "probe_seed_semantic_scroll",
        "5",
        &test_ids_path,
        &seed_semantic_scroll_path,
        &[],
    )?;
    let seed_private_container_bin = compile_probe(
        "probe_seed_private_container",
        "5",
        &test_ids_path,
        &seed_private_container_path,
        &[],
    )?;
    let seed_untagged_list_bin = compile_probe(
        "probe_seed_untagged_list",
        "5",
        &seed_untagged_list_path,
        &auto_list_path,
        &[],
    )?;
    let seed_inline_modal_bin = compile_probe(
        "probe_seed_inline_modal",
        "5",
        &test_ids_path,
        &seed_inline_modal_path,
        &[],
    )?;

    // Standalone compilation check without AutomationList.swift (Swift 5 and Swift 6).
    let standalone_harness = dir.join("StandaloneCheck.swift");
    fs::write(
        &standalone_harness,
        harness_swift
            .replace(
                "containerAutomationList(self, accessibleContent(nil, forAutomation: true))",
                "accessibleContent(nil, forAutomation: true)",
            )
            .replace(
                "containerAutomationList(self, $0.accessibleContent(UInt32(tag), forAutomation: true))",
                "$0.accessibleContent(UInt32(tag), forAutomation: true)",
            ),
    )
    .map_err(|e| e.to_string())?;
    for version in ["5", "6"] {
        exact_apple_tool::run_swift(
            &[
                "swiftc".into(),
                "-parse-as-library".into(),
                "-sdk".into(),
                sdk.clone(),
                "-target".into(),
                triple.into(),
                "-swift-version".into(),
                version.into(),
                "-D".into(),
                "ACCESSIBILITY".into(),
                "-D".into(),
                "LANDMARKS".into(),
                "-D".into(),
                "TEST_IDENTIFIERS".into(),
                "-import-objc-header".into(),
                dir.join("Probe.h").display().to_string(),
                dir.join("Scene.swift").display().to_string(),
                dir.join("SceneAccessibility.swift").display().to_string(),
                root()
                    .join("apple/swift/Accessibility.swift")
                    .display()
                    .to_string(),
                test_ids_path.display().to_string(),
                standalone_harness.display().to_string(),
                stub_obj.display().to_string(),
                "-o".into(),
                dir.join(format!("probe_standalone_swift{version}"))
                    .display()
                    .to_string(),
            ],
            &dir,
        )?;
    }

    let mut device = Simulator::named(&format!(
        "container-automation-probe-{}",
        std::process::id()
    ))?;
    let outcome = (|| -> Result<()> {
        let control_out = simctl(&["spawn", &device.id, control_bin.to_str().unwrap()])?;
        assert!(
            control_out.contains("CONTAINER_AUTOMATION_OK: 47"),
            "control failed:\nstdout={control_out}"
        );
        let control_swift6_out = simctl(&["spawn", &device.id, control_swift6.to_str().unwrap()])?;
        assert!(
            control_swift6_out.contains("CONTAINER_AUTOMATION_OK: 47"),
            "Swift 6 control failed:\nstdout={control_swift6_out}"
        );

        let seed_scene_err =
            spawn_expect_seed_failure(&device.id, &seed_scene_bin, "W1 SceneContent scroll-only");
        let scene_counts = parse_duplicate_counts(&seed_scene_err);
        assert_duplicates(
            &scene_counts,
            &["screen-frame", "home-screen", "menu", "onboarding-continue"],
            "W1 SceneContent scroll-only",
            &seed_scene_err,
        );

        let seed_raw_err =
            spawn_expect_seed_failure(&device.id, &seed_raw_bin, "W1 raw setContainerElements");
        let raw_counts = parse_duplicate_counts(&seed_raw_err);
        assert_duplicates(
            &raw_counts,
            &[
                "region-card",
                "region-action",
                "group-inner",
                "group-action",
            ],
            "W1 raw setContainerElements",
            &seed_raw_err,
        );

        let seed_view_only_err = spawn_expect_seed_failure(
            &device.id,
            &seed_view_only_bin,
            "W1 UIView-only setContainerElements",
        );
        let view_only_counts = parse_duplicate_counts(&seed_view_only_err);
        assert!(
            !view_only_counts.contains_key("region-action"),
            "W1 UIView-only seed should keep region-action unique; got {view_only_counts:?}"
        );
        assert_duplicates(
            &view_only_counts,
            &["group-inner", "group-action"],
            "W1 UIView-only setContainerElements",
            &seed_view_only_err,
        );

        let seed_wrapped_err = spawn_expect_seed_failure(
            &device.id,
            &seed_wrapped_group_bin,
            "W1 wrapped viewless group",
        );
        let wrapped_counts = parse_duplicate_counts(&seed_wrapped_err);
        assert_duplicates(
            &wrapped_counts,
            &[
                "wrapped-group-wrap",
                "wrapped-group-inner",
                "wrapped-group-action",
                "feed-group-btn",
            ],
            "W1 wrapped viewless group",
            &seed_wrapped_err,
        );

        let seed_modal_err = spawn_expect_seed_failure(
            &device.id,
            &seed_modal_scene_bin,
            "W1 detached modal SceneContent",
        );
        let modal_counts = parse_duplicate_counts(&seed_modal_err);
        assert_duplicates(
            &modal_counts,
            &["modal-card", "modal-action", "modal-note"],
            "W1 detached modal SceneContent",
            &seed_modal_err,
        );

        let seed_semantic_scroll_err = spawn_expect_seed_failure(
            &device.id,
            &seed_semantic_scroll_bin,
            "W1 semantic UIScrollView drops group descendants",
        );
        let semantic_scroll_counts = parse_duplicate_counts(&seed_semantic_scroll_err);
        assert_missing(
            &semantic_scroll_counts,
            &["scroll-region-btn", "outer-scroll-btn"],
            "W1 semantic UIScrollView drops group descendants",
            &seed_semantic_scroll_err,
        );

        let seed_private_container_err = spawn_expect_seed_failure(
            &device.id,
            &seed_private_container_bin,
            "W1 private UIScrollView containerType duplicates plain scroll group descendants",
        );
        let private_container_counts = parse_duplicate_counts(&seed_private_container_err);
        assert_duplicates(
            &private_container_counts,
            &["feed-group-btn"],
            "W1 private UIScrollView containerType duplicates plain scroll group descendants",
            &seed_private_container_err,
        );

        let seed_untagged_list_err = spawn_expect_seed_failure(
            &device.id,
            &seed_untagged_list_bin,
            "W1 untagged list/listitem wrapper duplicates group descendants",
        );
        let untagged_list_counts = parse_duplicate_counts(&seed_untagged_list_err);
        assert_duplicates(
            &untagged_list_counts,
            &["list-group-btn"],
            "W1 untagged list/listitem wrapper duplicates group descendants",
            &seed_untagged_list_err,
        );

        let seed_inline_modal_err = spawn_expect_seed_failure(
            &device.id,
            &seed_inline_modal_bin,
            "W1 inline viewless modal inside tagged wrapper drops buttons",
        );
        let inline_modal_counts = parse_duplicate_counts(&seed_inline_modal_err);
        assert_missing(
            &inline_modal_counts,
            &["dialog-cancel", "dialog-group-action"],
            "W1 inline viewless modal inside tagged wrapper drops buttons",
            &seed_inline_modal_err,
        );
        Ok(())
    })();
    let deleted = device.delete();
    let _ = fs::remove_dir_all(&dir);
    outcome?;
    deleted
}
