import ExactTransport
import UIKit

final class TransportOwner {
  let carrier = URLCarrier(queue: .main)
  #if DEVELOPMENT
    var launch: LaunchObservation?
  #endif

  func install(_ host: SessionView, session: UnsafeMutableRawPointer) {
    carrier.attach(session: session, changed: { [weak host] in host?.take() })
    #if DEVELOPMENT
      carrier.origin = argument("--transport-origin") ?? ""
    #endif
    carrier.install()
  }

  func close() { carrier.close() }
  deinit { carrier.close() }
}

class TransportScreen: UIViewController {
  var launchTransports: [TransportOwner] = []
}

extension SessionView {
  func installTransport(_ owner: TransportOwner) {
    guard let session else { return }
    transport?.close()
    owner.install(self, session: session)
    transport = owner
  }
}

func prepareAppTransport(_ screen: ScreenController) {
  if screen.shouldAttachTransport() {
    let count = CommandLine.arguments.contains("--two") ? 2 : 1
    screen.launchTransports = (0..<count).map { _ in TransportOwner() }
    #if !DEVELOPMENT
      if count == 1, let owner = screen.launchTransports.first {
        owner.carrier.preload(
          planURL: Bundle.main.url(forResource: "hello", withExtension: "plan"),
          location: screen.location)
      }
    #endif
  }
}
func installAppTransport(_ screen: ScreenController, _ view: SessionView) {
  guard let owner = screen.launchTransports.popLast() else { return }
  view.installTransport(owner)
  #if DEVELOPMENT
    observeLaunchTransport(owner)
  #endif
}
func pumpAppTransport(_ view: SessionView) {
  #if DEVELOPMENT
    view.transport?.launch?.opened = sinceProcessStart()
  #endif
  view.transport?.carrier.pump()
}
