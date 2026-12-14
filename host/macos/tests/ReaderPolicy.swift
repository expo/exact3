import Foundation
import WebKit

@main
struct ReaderPolicy {
  @MainActor static func main() async {
    precondition(
      ExactWebViewReader.decode("data:text/html,First%20%2B%20second") == "First + second")
    precondition(ExactWebViewReader.decode("data:text/html;base64,SGk=") == "Hi")
    for bad in [
      "https://example.invalid", "file:///tmp/body.html", "data:text/html,%ff",
      "data:text/html;base64,%%", "data:text/plain,Hi", "data:text/html;charset=utf-16,Hi",
    ] {
      precondition(ExactWebViewReader.decode(bad) == nil)
    }
    let blank = URL(string: "about:blank")!
    let external = URL(string: "https://example.invalid")!
    let gate = ExactWebViewNavigationGate(localPolicy: { true }, height: { _ in })
    let network = await gate.decision(external, .other, mainFrame: true)
    let link = await gate.decision(blank, .linkActivated, mainFrame: true)
    let nested = await gate.decision(blank, .other, mainFrame: false)
    precondition(network == .cancel && link == .cancel && nested == .cancel)
    let once = await gate.decision(blank, .other, mainFrame: true)
    let twice = await gate.decision(blank, .other, mainFrame: true)
    precondition(once == .allow && twice == .cancel)
    let stale = ExactWebViewNavigationGate(localPolicy: { false }, height: { _ in })
    let denied = await stale.decision(blank, .other, mainFrame: true)
    precondition(denied == .cancel)
    final class Holder { weak var value: ExactWebViewNavigationGate? }
    let holder = Holder()
    let detached = ExactWebViewNavigationGate(
      localPolicy: {
        holder.value?.detach()
        return true
      }, height: { _ in })
    holder.value = detached
    let late = await detached.decision(blank, .other, mainFrame: true)
    precondition(late == .cancel)
    let missing = await detached.decision(blank, .other, mainFrame: true)
    precondition(missing == .cancel)
  }
}
