// @exact/in-app-browser real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Presents SFSafariViewController with HTTP(S) URL validation, failure recovery, and zero globals.

import ExactModules
import Foundation
import SafariServices
import UIKit

@_cdecl("exact_pkg_in_app_browser_core_entry")
public func exact_pkg_in_app_browser_core_entry() -> UInt32 {
  1
}

/// Per-session iOS SFSafariViewController sheet adapter conforming to ExactModuleSlice.
@MainActor
public final class InAppBrowserModule: NSObject, ExactModuleSlice, SFSafariViewControllerDelegate {
  public let packageId: String = "@exact/in-app-browser"
  public let sliceName: String = "core"

  private let sessionId: UInt64
  private weak var presenter: UIViewController?
  private var destroyed: Bool = false
  private var activeRequestId: UInt64?
  private weak var activeController: SFSafariViewController?
  private var activeContinuation: CheckedContinuation<Void, Error>?

  public init(sessionId: UInt64, presenter: UIViewController? = nil) {
    self.sessionId = sessionId
    self.presenter = presenter
    super.init()
  }

  public func open(
    context: CallContext,
    url rawUrl: String,
    entersReaderIfAvailable: Bool = false
  ) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground, context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "in-app-browser.open")
    }
    guard activeRequestId == nil else {
      throw ModuleCallError.busy(resource: "browser-sheet")
    }
    guard rawUrl.utf8.count <= 4096,
      let parsed = URL(string: rawUrl),
      let scheme = parsed.scheme?.lowercased(),
      scheme == "https" || scheme == "http"
    else {
      throw ModuleCallError.custom(
        code: "UnsafeUrl",
        message: "in-app-browser accepts only http:// or https:// URLs"
      )
    }
    guard let hostController = resolvePresenter() else {
      throw ModuleCallError.custom(
        code: "PresentationFailed",
        message: "no active UIViewController to present SFSafariViewController"
      )
    }

    let config = SFSafariViewController.Configuration()
    config.entersReaderIfAvailable = entersReaderIfAvailable
    let safari = SFSafariViewController(url: parsed, configuration: config)
    safari.delegate = self

    let requestId = context.requestId
    try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation {
        (continuation: CheckedContinuation<Void, Error>) in
        self.activeRequestId = requestId
        self.activeController = safari
        self.activeContinuation = continuation
        hostController.present(safari, animated: true)
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  nonisolated public func safariViewControllerDidFinish(_ controller: SFSafariViewController) {
    Task { @MainActor [weak self] in
      guard let self else {
        return
      }
      let continuation = self.activeContinuation
      self.activeRequestId = nil
      self.activeController = nil
      self.activeContinuation = nil
      continuation?.resume(returning: ())
    }
  }

  private func resolvePresenter() -> UIViewController? {
    if let presenter {
      return presenter
    }
    for scene in UIApplication.shared.connectedScenes {
      if let windowScene = scene as? UIWindowScene,
        let root = windowScene.windows.first(where: { $0.isKeyWindow })?.rootViewController
      {
        return root
      }
    }
    return nil
  }

  public func cancel(requestId: UInt64) {
    guard activeRequestId == requestId else {
      return
    }
    let controller = activeController
    let continuation = activeContinuation
    activeRequestId = nil
    activeController = nil
    activeContinuation = nil
    controller?.dismiss(animated: true)
    continuation?.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    if let requestId = activeRequestId {
      cancel(requestId: requestId)
    }
  }
}
