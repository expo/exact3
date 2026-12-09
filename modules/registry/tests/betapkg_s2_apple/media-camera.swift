import ExactModules
import Foundation

func code(_ error: Error?) -> String? {
  if case .custom(let code, _) = error as? ModuleCallError { return code }
  return nil
}

@main
struct Probe {
  static func main() async {
    let checks = Checks()
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(
      "media-camera-\(UUID().uuidString)")
    let session = ExactMediaCameraSession(tempDirectory: dir)

    // A capture needs the foreground.
    var background: Error?
    do {
      _ = try await session.takePhoto(
        context: CallContext(
          sessionId: 1, generation: 1, owner: 1, requestId: 1, origin: .app,
          userActivation: false, foreground: false),
        args: ExactMedia_TakePhotoArgs())
    } catch { background = error }
    checks.that(code(background) == "FOREGROUND_REQUIRED", "a background capture was attempted")

    // The Simulator has no camera: the capture is refused by name, twice, so a refused
    // capture leaves the camera free rather than busy.
    for attempt in 1...2 {
      var unavailable: Error?
      do {
        _ = try await session.takePhoto(context: context(), args: ExactMedia_TakePhotoArgs())
      } catch { unavailable = error }
      checks.that(
        code(unavailable) == "CameraUnavailable",
        "capture \(attempt) without a camera was not refused as CameraUnavailable: \(String(describing: unavailable))"
      )
    }
    checks.that(
      !FileManager.default.fileExists(atPath: dir.path)
        || ((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []).isEmpty,
      "a refused capture left a file")

    // After destroy every capture is refused as destroyed.
    await session.destroy(sessionId: 1)
    var destroyed: Error?
    do {
      _ = try await session.takePhoto(context: context(), args: ExactMedia_TakePhotoArgs())
    } catch { destroyed = error }
    checks.that(code(destroyed) == "SESSION_DESTROYED", "a destroyed camera session captured")
    checks.finish()
  }
}
