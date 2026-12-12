import UIKit
import os

func sinceProcessStart() -> Double {
  (Date().timeIntervalSince1970 - exact_process_start()) * 1000
}

class LaunchAppDelegate: TransportAppDelegate {
  let initialized = sinceProcessStart()
}
class LaunchScreen: TransportScreen {
  let connected = sinceProcessStart()
  var foreground: Double?
}

extension SceneDelegate {
  func sceneWillEnterForeground(_ scene: UIScene) {
    guard let screen = window?.rootViewController as? ScreenController, screen.foreground == nil
    else { return }
    screen.foreground = sinceProcessStart()
    for view in screen.sessions { writeLaunch(view) }
  }
}

final class LaunchObservation {
  var opened = 0.0, pumped = 0.0
  var committed: Double?, content: Double?
  var firstWait: Double?, firstStart: Double?
  var requested: Bool?
  var replyReady = false
}

@MainActor func observeLaunchCommit(_ view: SessionView, _ revision: UInt64) {
  guard let launch = view.transport?.launch else { return }
  let content = launch.replyReady
  guard launch.committed == nil || content && launch.content == nil else { return }
  afterFrameCommit { [weak view, weak launch] in
    guard let view, let launch, view.transport?.launch === launch,
      view.snapshot?.header.revision == revision
    else { return }
    let time = sinceProcessStart()
    if launch.committed == nil { launch.committed = time }
    if content, launch.content == nil { launch.content = time }
    writeLaunch(view)
  }
}

@MainActor private func writeLaunch(_ view: SessionView) {
  guard let launch = view.transport?.launch, let commit = launch.committed,
    let requested = launch.requested, !requested || launch.content != nil,
    let wait = launch.firstWait,
    let screen = view.window?.rootViewController as? ScreenController,
    let foreground = screen.foreground,
    let delegate = UIApplication.shared.delegate as? LaunchAppDelegate
  else { return }
  view.transport?.launch = nil
  let content = launch.content.map { ",\($0)" } ?? ""
  let contentSource = launch.content == nil ? "none" : "reply"
  let start = launch.firstStart.map { String($0) } ?? "null"
  Logger(subsystem: "org.exact.launch", category: "marks").log(
    """
    {"event":"launch","session":\(view.identity, privacy: .public),"origin":\(exact_process_start(), privacy: .public),"firstWait":\(wait, privacy: .public),"firstStart":\(start, privacy: .public),"content":"\(contentSource, privacy: .public)","marks":[0,\(delegate.initialized, privacy: .public),\(screen.connected, privacy: .public),\(foreground, privacy: .public),\(launch.opened, privacy: .public),\(launch.pumped, privacy: .public),\(commit, privacy: .public)\(content, privacy: .public)]}
    """)
  readLaunchAudit(view)
}

func observeLaunchTransport(_ owner: TransportOwner) {
  let launch = LaunchObservation()
  owner.launch = launch
  owner.carrier.didPump = { requests, time in
    launch.pumped = (time - exact_process_start()) * 1000
    launch.requested = requests
  }
  owner.carrier.didWait = { launch.firstWait = ($0 - exact_process_start()) * 1000 }
  owner.carrier.didStart = { [weak launch, weak owner] time in
    if let launch, launch.firstStart == nil {
      launch.firstStart = (time - exact_process_start()) * 1000
    }
    owner?.carrier.didStart = nil
  }
  owner.carrier.didDeliver = { [weak owner] in
    launch.replyReady = true
    owner?.carrier.didDeliver = nil
  }
}
