import ExactModules
import Foundation
import PhotosUI
import UIKit

/// The picker each pick presented, held instead of shown.
@MainActor
final class Presented {
  var pickers: [PHPickerViewController] = []
}

/// The result a pick settled with, if it has.
final class Outcome: @unchecked Sendable {
  let lock = NSLock()
  var result: Result<[PhotoAsset], Error>?
  func set(_ value: Result<[PhotoAsset], Error>) { lock.withLock { result = value } }
  var value: Result<[PhotoAsset], Error>? { lock.withLock { result } }
}

func gesture(_ session: UInt64, _ request: UInt64) -> CallContext {
  context(session: session, request: request, gesture: true)
}

func isCancelled(_ outcome: Outcome) -> Bool {
  if case .failure(let error) = outcome.value, case .cancelled = error as? ModuleCallError {
    return true
  }
  return false
}

@MainActor
func settles(_ outcome: Outcome) async -> Bool {
  for _ in 0..<200 {
    if outcome.value != nil { return true }
    try? await Task.sleep(nanoseconds: 10_000_000)
  }
  return outcome.value != nil
}

/// Lets a pick started on the main actor reach its presenter.
@MainActor
func presenting() async {
  try? await Task.sleep(nanoseconds: 50_000_000)
}

@MainActor
func pick(_ session: ExactPhotosSession, _ ctx: CallContext) -> (Task<Void, Never>, Outcome) {
  let outcome = Outcome()
  let task = Task { @MainActor in
    do {
      outcome.set(
        .success(try await session.pickMedia(context: ctx, args: ExactPhotos_PickMediaArgs())))
    } catch {
      outcome.set(.failure(error))
    }
  }
  return (task, outcome)
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    let base = FileManager.default.temporaryDirectory.appendingPathComponent(
      "photos-\(UUID().uuidString)")
    let presented = Presented()
    let session = ExactPhotosSession(
      sessionId: 4, generation: 1, tempBaseDir: base,
      presentPicker: { presented.pickers.append($0) })

    // MIME policy.
    let imagesOnly = ExactPhotoPickPolicy(allowVideos: false)
    checks.that(
      exactAllowedPhotoMime(" IMAGE/PNG ", policy: imagesOnly) == "image"
        && exactAllowedPhotoMime("video/mp4", policy: imagesOnly) == nil
        && exactAllowedPhotoMime("image/svg+xml", policy: ExactPhotoPickPolicy()) == nil,
      "the MIME policy admitted a type it excludes")

    // A pick needs this session's context and a user gesture in the foreground.
    var stale: Error?
    do {
      _ = try session.makePickerViewController(context: gesture(5, 1)) { _ in }
    } catch { stale = error }
    checks.that(
      stale as? ModuleCallError == .staleLease(leaseId: 1),
      "a pick from another session's context was accepted")
    var noGesture: Error?
    do {
      _ = try session.makePickerViewController(context: context(session: 4)) { _ in }
    } catch { noGesture = error }
    checks.that(noGesture != nil, "a pick without user activation was accepted")
    let unpresented = ExactPhotosSession(sessionId: 6, generation: 1, tempBaseDir: base)
    var noPresenter: Error?
    do {
      _ = try await unpresented.pickMedia(context: gesture(6, 1), args: ExactPhotos_PickMediaArgs())
    } catch { noPresenter = error }
    checks.that(
      noPresenter as? ModuleCallError
        == .custom(
          code: "NoPresenter",
          message: "configure presentPicker on ExactPhotosSession to present PHPickerViewController"
        ),
      "a pick with no presenter did not fail by name")

    // One pick at a time; an empty selection settles it as cancelled.
    let (_, first) = pick(session, gesture(4, 10))
    await presenting()
    checks.that(presented.pickers.count == 1, "the pick was not presented")
    var busy: Error?
    do {
      _ = try session.makePickerViewController(context: gesture(4, 11)) { _ in }
    } catch { busy = error }
    checks.that(
      busy as? ModuleCallError == .busy(resource: "picker-sheet"),
      "a second pick while one is pending was accepted")
    if let picker = presented.pickers.first {
      picker.delegate?.picker(picker, didFinishPicking: [])
    }
    checks.that(await settles(first) && isCancelled(first), "an empty selection did not cancel")

    // A cancelled task settles its pick and frees the sheet.
    let (cancelledTask, second) = pick(session, gesture(4, 12))
    await presenting()
    cancelledTask.cancel()
    checks.that(await settles(second) && isCancelled(second), "a cancelled pick did not settle")
    var free: Error?
    do {
      _ = try session.makePickerViewController(context: gesture(4, 13)) { _ in }
    } catch { free = error }
    checks.that(free == nil, "a settled pick kept the sheet busy: \(String(describing: free))")
    session.destroy()  // retires the pick held by the call above

    // Destroy settles a pending pick and deletes only this session's staging directory.
    let destroying = ExactPhotosSession(
      sessionId: 7, generation: 1, tempBaseDir: base,
      presentPicker: { presented.pickers.append($0) })
    let neighbour = base.appendingPathComponent("exact-photos-8-1")
    let staging = base.appendingPathComponent("exact-photos-7-1")
    for dir in [staging, neighbour] {
      try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
      try? Data("x".utf8).write(to: dir.appendingPathComponent("picked-1.jpg"))
    }
    let (_, pending) = pick(destroying, gesture(7, 1))
    await presenting()
    await destroying.destroy(sessionId: 7)
    checks.that(
      await settles(pending) && isCancelled(pending), "destroy() left a pending pick unsettled")
    checks.that(
      !FileManager.default.fileExists(atPath: staging.path),
      "destroy left the staging directory")
    checks.that(
      FileManager.default.fileExists(atPath: neighbour.appendingPathComponent("picked-1.jpg").path),
      "destroy deleted another session's staged file")
    var afterDestroy: Error?
    do {
      _ = try destroying.makePickerViewController(context: gesture(7, 2)) { _ in }
    } catch { afterDestroy = error }
    checks.that(
      afterDestroy as? ModuleCallError == .cancelled(requestId: 2),
      "a destroyed session presented a picker")

    try? FileManager.default.removeItem(at: base)
    checks.finish()
  }
}
