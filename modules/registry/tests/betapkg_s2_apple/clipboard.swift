import ExactModules
import Foundation
import UIKit

@MainActor
func code(_ body: () async throws -> Void) async -> String? {
  do {
    try await body()
    return nil
  } catch ModuleCallError.custom(let code, _) {
    return code
  } catch {
    return "\(error)"
  }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    let session = ExactClipboardSession()
    let app = context()
    let gesture = context(gesture: true)
    let background = CallContext(
      sessionId: 1, generation: 1, owner: 1, requestId: 3, origin: .userGesture,
      userActivation: true, foreground: false)

    let wrote = await code {
      try await session.writeText(context: app, args: .init(text: "probe text"))
    }
    // A spawned process has no app pasteboard: what is written is not read back here.
    checks.that(wrote == nil, "writeText was refused: \(String(describing: wrote))")
    let ungestured = await code { _ = try await session.readText(context: app, args: .init()) }
    checks.that(
      ungestured == "USER_ACTIVATION_REQUIRED", "readText without a user gesture was served")
    let read = await code { _ = try await session.readText(context: gesture, args: .init()) }
    checks.that(read == nil, "readText with a gesture was refused")
    let hidden = await code { _ = try await session.readText(context: background, args: .init()) }
    checks.that(hidden == "FOREGROUND_REQUIRED", "readText in the background was served")

    let html = "<b>bold</b><script>alert(1)</script><a href=\"javascript:alert(2)\">x</a>"
    let clean = try? await session.writeHtml(context: app, args: .init(html: html))
    checks.that(
      clean.map { !$0.contains("script") && !$0.contains("alert") && $0.contains("<b>bold</b>") }
        == true,
      "the HTML written kept its script: \(String(describing: clean))")

    let image = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).pngData { ctx in
      UIColor.red.setFill()
      ctx.fill(CGRect(x: 0, y: 0, width: 2, height: 2))
    }
    let png = await code {
      try await session.writePng(context: app, args: .init(png: [UInt8](image)))
    }
    checks.that(png == nil, "a valid PNG was refused: \(String(describing: png))")
    let junk = await code { try await session.writePng(context: app, args: .init(png: [1, 2, 3])) }
    checks.that(junk == "INVALID_PNG", "bytes that are not a PNG were accepted")

    let huge = String(repeating: "a", count: ExactClipboardSession.maxClipboardBytes + 1)
    let over = await code { try await session.writeText(context: app, args: .init(text: huge)) }
    checks.that(over == "PAYLOAD_TOO_LARGE", "text over the cap was accepted")

    let dir = FileManager.default.temporaryDirectory
    let kept = dir.appendingPathComponent("exact-clipboard-probe-kept-\(getpid())")
    let stale = dir.appendingPathComponent("exact-clipboard-probe-stale-\(getpid())")
    FileManager.default.createFile(atPath: kept.path, contents: Data([1]))
    FileManager.default.createFile(atPath: stale.path, contents: Data([2]))
    try? session.trackTempFile(url: kept, expiresAtMs: 10_000)
    try? session.trackTempFile(url: stale, expiresAtMs: 10)
    checks.that(
      session.sweepExpiredTempFiles(nowMs: 100) == 1
        && !FileManager.default.fileExists(atPath: stale.path)
        && FileManager.default.fileExists(atPath: kept.path),
      "the sweep did not remove exactly the expired temp file")

    await session.destroy(sessionId: 1)
    checks.that(
      !FileManager.default.fileExists(atPath: kept.path),
      "destroy left a tracked temp file on disk")
    let after = await code {
      try await session.writeText(context: app, args: .init(text: "after destroy"))
    }
    checks.that(after == "SESSION_DESTROYED", "a write after destroy was not refused")
    let order = await code { _ = try await session.readText(context: app, args: .init()) }
    checks.that(order == "SESSION_DESTROYED", "a destroyed session was not refused first")
    checks.that(
      (try? session.trackTempFile(url: kept, expiresAtMs: 1)) == nil,
      "a temp file was tracked after destroy")
    await session.destroy(sessionId: 1)
    checks.finish()
  }
}
