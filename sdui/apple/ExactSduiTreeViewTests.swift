// Behavioral UIKit reconciliation tests for `ExactSduiTreeView` + `ExactSduiSessionBridge`
// (`LLP 1219.002`, `LLP 1222.000`–`1222.002`).
//
// Compiled and launched on iOS Simulator by `native_bridge_contract.rs` using real binary
// `X3WD`, `X3RS`, `PRJ1`, and `SDV1` fixtures emitted by Rust.
import ExactVectors
import Foundation
import UIKit

private func expect(_ cond: @autoclosure () -> Bool, _ msg: String) {
  if !cond() {
    fputs("IOS_UI_TEST_FAIL: \(msg)\n", stderr)
    fflush(stderr)
    exit(1)
  }
}

private func loadFixture(_ name: String) -> Data {
  guard let url = Bundle.main.url(forResource: name, withExtension: nil, subdirectory: "fixtures"),
    let data = try? Data(contentsOf: url)
  else {
    fputs("IOS_UI_TEST_FAIL: missing bundled fixture \(name)\n", stderr)
    fflush(stderr)
    exit(1)
  }
  return data
}

private func collectSubviews(_ root: UIView) -> [UIView] {
  var out: [UIView] = [root]
  for child in root.subviews {
    out.append(contentsOf: collectSubviews(child))
  }
  return out
}

private func runExactSduiUiTests() {
  let digest: UInt64 = 0x1222_BEEF_CAFE
  let bridge = ExactSduiSessionBridge(
    sessionId: 4242, envelopeDigest: digest, viewportHeight: 844.0)
  expect(bridge.registerComponent("IslandA") == ExactSduiSessionBridge.ok, "register IslandA")
  expect(bridge.registerComponent("IslandB") == ExactSduiSessionBridge.ok, "register IslandB")
  expect(bridge.registerAction("act_ok") == ExactSduiSessionBridge.ok, "register act_ok")

  // 1. 10x identical X3WD remounts never trip false quarantine (-6) + live slider/KPI update.
  let widgetA = loadFixture("widget_text.x3wd")
  for i in 0..<10 {
    let rc = bridge.mountSandboxedWidget(
      arenaId: 10, messageId: 100, widgetHash: 0xAA01, frame: widgetA, fallback: "fb"
    )
    expect(rc == ExactSduiSessionBridge.ok, "healthy remount #\(i) returned \(rc)")
  }
  let widgetTree = ExactSduiTreeView(profile: .sandboxed, bridge: bridge, arenaId: 10)
  widgetTree.frame = CGRect(x: 0, y: 0, width: 360, height: 600)
  expect(widgetTree.refreshFromBridge(), "initial widget PRJ1 render")
  let initLabels = collectSubviews(widgetTree).compactMap { ($0 as? UILabel)?.text }
  expect(initLabels.contains("PlainText"), "expected PlainText in \(initLabels)")
  expect(
    bridge.setWidgetNumberCell(arenaId: 10, cellIndex: 0, value: 42.0) == ExactSduiSessionBridge.ok,
    "setWidgetNumberCell")
  expect(widgetTree.refreshFromBridge(), "refresh after cell update")
  let updatedLabels = collectSubviews(widgetTree).compactMap { ($0 as? UILabel)?.text }
  expect(updatedLabels.contains("42"), "expected updated cell value 42 in \(updatedLabels)")

  // 2. Kind-swap reconciliation (`column -> row` and `text -> button` at same nodeIdx).
  let widgetSwap = loadFixture("widget_button_row.x3wd")
  expect(
    bridge.mountSandboxedWidget(
      arenaId: 10, messageId: 101, widgetHash: 0xAA02, frame: widgetSwap, fallback: "fb"
    ) == ExactSduiSessionBridge.ok,
    "mount kind-swap widget")
  expect(widgetTree.refreshFromBridge(), "render kind-swap widget")
  let swappedViews = collectSubviews(widgetTree)
  let hasRowStack = swappedViews.contains { ($0 as? UIStackView)?.axis == .horizontal }
  let hasSwapButton = swappedViews.contains { ($0 as? UIButton)?.configuration?.title == "TapNow" }
  expect(hasRowStack, "expected horizontal UIStackView after column->row kind swap")
  expect(hasSwapButton, "expected UIButton(TapNow) after text->button kind swap")

  // 3. FirstParty Client Island identity preservation AND Island A -> Island B swap at same nodeIdx.
  let remoteTree = ExactSduiTreeView(profile: .firstParty, bridge: bridge, arenaId: 20)
  remoteTree.frame = CGRect(x: 0, y: 0, width: 360, height: 600)
  let islandAView = UIView()
  islandAView.accessibilityIdentifier = "island-a-view"
  let islandBView = UIView()
  islandBView.accessibilityIdentifier = "island-b-view"
  var islandABuilds = 0
  var islandBBuilds = 0
  remoteTree.registerIsland(component: "IslandA", slot: "main") {
    islandABuilds += 1
    return ExactSduiIslandHost(rootView: islandAView)
  }
  remoteTree.registerIsland(component: "IslandB", slot: "alt") {
    islandBBuilds += 1
    return ExactSduiIslandHost(rootView: islandBView)
  }
  let remoteA = loadFixture("remote_island_a.x3rs")
  expect(
    bridge.deliverRemoteStream(arenaId: 20, streamId: 1, stream: remoteA)
      == ExactSduiSessionBridge.ok,
    "deliver remote A")
  expect(remoteTree.refreshFromBridge(), "render remote A #1")
  expect(islandABuilds == 1, "IslandA built once")
  expect(
    collectSubviews(remoteTree).contains { $0 === islandAView },
    "IslandA instance mounted")
  // Re-deliver same skeleton stream: IslandA view instance must stay identical (===), not rebuilt.
  expect(
    bridge.deliverRemoteStream(arenaId: 20, streamId: 2, stream: remoteA)
      == ExactSduiSessionBridge.ok,
    "re-deliver remote A")
  expect(remoteTree.refreshFromBridge(), "render remote A #2")
  expect(islandABuilds == 1, "IslandA preserved across refresh")
  expect(
    collectSubviews(remoteTree).contains { $0 === islandAView },
    "IslandA exact instance preserved")

  // Swap to IslandB at the SAME (nodeIdx, tag): IslandA must be replaced by IslandB!
  let remoteB = loadFixture("remote_island_b.x3rs")
  expect(
    bridge.deliverRemoteStream(arenaId: 20, streamId: 3, stream: remoteB)
      == ExactSduiSessionBridge.ok,
    "deliver remote B")
  expect(remoteTree.refreshFromBridge(), "render remote B")
  expect(islandBBuilds == 1, "IslandB built once")
  let remoteBViews = collectSubviews(remoteTree)
  expect(remoteBViews.contains { $0 === islandBView }, "IslandB instance mounted after swap")
  expect(!remoteBViews.contains { $0 === islandAView }, "IslandA detached after swap")

  // 4. Native SDV1 `<math>` and `<diagram>` vector + positioned UILabel overlay rendering!
  let mathDiag = loadFixture("widget_math_diag.x3wd")
  expect(
    bridge.mountSandboxedWidget(
      arenaId: 30, messageId: 300, widgetHash: 0x3300, frame: mathDiag, fallback: "fb"
    ) == ExactSduiSessionBridge.ok,
    "mount math+diagram widget")
  let stemTree = ExactSduiTreeView(profile: .sandboxed, bridge: bridge, arenaId: 30)
  stemTree.frame = CGRect(x: 0, y: 0, width: 360, height: 700)
  expect(stemTree.refreshFromBridge(), "render math+diagram widget")
  stemTree.setNeedsLayout()
  stemTree.layoutIfNeeded()
  let stemViews = collectSubviews(stemTree)
  let mathLeaf = stemViews.first { $0.accessibilityIdentifier == "sdui-leaf-math" }
  let diagLeaf = stemViews.first { $0.accessibilityIdentifier == "sdui-leaf-diagram" }
  expect(mathLeaf != nil, "expected sdui-leaf-math view")
  expect(diagLeaf != nil, "expected sdui-leaf-diagram view")
  let mathSub = collectSubviews(mathLeaf!)
  expect(mathSub.contains { $0 is VectorView }, "math leaf must mount VectorView")
  let mathTexts = mathSub.compactMap { ($0 as? UILabel)?.text }
  expect(mathTexts.contains { $0.contains("b") }, "math leaf missing 'b': \(mathTexts)")
  expect(mathTexts.contains { $0.contains("4") }, "math leaf missing '4': \(mathTexts)")
  let diagSub = collectSubviews(diagLeaf!)
  expect(diagSub.contains { $0 is VectorView }, "diagram leaf must mount VectorView")
  let diagTexts = diagSub.compactMap { ($0 as? UILabel)?.text }
  expect(diagTexts.contains("Start"), "diagram leaf missing Start: \(diagTexts)")
  expect(diagTexts.contains("End"), "diagram leaf missing End: \(diagTexts)")
  expect(diagTexts.contains("next"), "diagram leaf missing next: \(diagTexts)")

  // 5. Security & fail-closed guards: profile mismatch, reserved tag, >512 sandboxed ceiling.
  let widgetPrj1 = bridge.copyArenaProjectedSceneBin(arenaId: 10, sinceRevision: 0)
  expect(widgetPrj1 != nil, "widget PRJ1 bytes available")
  expect(
    !remoteTree.render(projectedSceneBin: widgetPrj1!),
    "firstParty tree must refuse sandboxed PRJ1")
  let bannerTexts = collectSubviews(remoteTree).compactMap { ($0 as? UILabel)?.text }
  expect(
    bannerTexts.contains { $0.contains("Profile mismatch refused") },
    "expected profile mismatch banner in \(bannerTexts)")
  let badReserved = loadFixture("bad_reserved_tag.prj1")
  expect(
    !widgetTree.render(projectedSceneBin: badReserved),
    "must refuse reserved unrendered tag 10")
  let bad513 = loadFixture("bad_513_nodes.prj1")
  expect(
    !widgetTree.render(projectedSceneBin: bad513),
    "sandboxed tree must refuse 513-node PRJ1 payload")

  // 6. Clean unmount of all arenas.
  expect(bridge.unmountArena(arenaId: 10) == ExactSduiSessionBridge.ok, "unmount 10")
  expect(bridge.unmountArena(arenaId: 20) == ExactSduiSessionBridge.ok, "unmount 20")
  expect(bridge.unmountArena(arenaId: 30) == ExactSduiSessionBridge.ok, "unmount 30")

  print("IOS_SDUI_TREE_VIEW_TESTS_PASSED")
  fflush(stdout)
}

@main
final class SduiUiTestAppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ application: UIApplication,
    configurationForConnecting connectingSceneSession: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let cfg = UISceneConfiguration(
      name: "Default Configuration",
      sessionRole: connectingSceneSession.role
    )
    cfg.delegateClass = SduiUiTestSceneDelegate.self
    return cfg
  }
}

final class SduiUiTestSceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?

  func scene(
    _ scene: UIScene,
    willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions
  ) {
    if let windowScene = scene as? UIWindowScene {
      let win = UIWindow(windowScene: windowScene)
      win.rootViewController = UIViewController()
      self.window = win
      win.makeKeyAndVisible()
    }
    runExactSduiUiTests()
    exit(0)
  }
}
