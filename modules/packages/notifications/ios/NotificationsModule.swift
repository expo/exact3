// @exact/notifications real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Splits local (UNUserNotificationCenter) and push (APNs registration) slices without replacing
// UIApplication.delegate and with zero process-wide mutable state.

import ExactModules
import Foundation
import UIKit
import UserNotifications

@_cdecl("exact_pkg_notifications_local_entry")
public func exact_pkg_notifications_local_entry() -> UInt32 {
  1
}

@_cdecl("exact_pkg_notifications_push_entry")
public func exact_pkg_notifications_push_entry() -> UInt32 {
  1
}

public struct PushSubscriptionRecord: Sendable, Equatable {
  public let token: String
  public let apnsEnvironment: String?

  public init(token: String, apnsEnvironment: String?) {
    self.token = token
    self.apnsEnvironment = apnsEnvironment
  }
}

/// Local notification scheduling and cooperative tap handling slice (`exact_pkg_notifications_local`).
public actor NotificationsLocalModule: ExactModuleSlice {
  public nonisolated let packageId: String = "@exact/notifications"
  public nonisolated let sliceName: String = "local"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var scheduledIds: Set<String> = []

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func scheduleLocal(context: CallContext, id: String, title: String) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard !id.isEmpty, id.utf8.count <= 128 else {
      throw ModuleCallError.invalidArgument(field: "id", detail: "id must be 1..128 bytes")
    }
    guard !title.isEmpty, title.utf8.count <= 512 else {
      throw ModuleCallError.invalidArgument(field: "title", detail: "title must be 1..512 bytes")
    }

    let center = UNUserNotificationCenter.current()
    let granted = try await center.requestAuthorization(options: [.alert, .sound, .badge])
    guard granted else {
      throw ModuleCallError.grantDenied(capability: "notifications.deliver")
    }
    if Task.isCancelled || destroyed {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }

    let content = UNMutableNotificationContent()
    content.title = title
    content.sound = .default

    let trigger = UNTimeIntervalNotificationTrigger(timeInterval: 1, repeats: false)
    let request = UNNotificationRequest(identifier: id, content: content, trigger: trigger)
    try await center.add(request)
    scheduledIds.insert(id)
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    scheduledIds.removeAll()
  }
}

/// Remote push registration slice (`exact_pkg_notifications_push`).
@MainActor
public final class NotificationsPushModule: ExactModuleSlice {
  public let packageId: String = "@exact/notifications"
  public let sliceName: String = "push"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var subscribed: Bool = false
  private var pendingRequestId: UInt64?
  private var pendingContinuation: CheckedContinuation<PushSubscriptionRecord, Error>?

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func subscribePush(context: CallContext) async throws -> PushSubscriptionRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard pendingContinuation == nil else {
      throw ModuleCallError.busy(resource: "push-registration")
    }
    let granted = try await UNUserNotificationCenter.current().requestAuthorization(
      options: [.alert, .sound, .badge]
    )
    guard granted else {
      throw ModuleCallError.grantDenied(capability: "notifications.push")
    }

    let requestId = context.requestId
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        self.pendingRequestId = requestId
        self.pendingContinuation = continuation
        UIApplication.shared.registerForRemoteNotifications()
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  /// Cooperative hook invoked by host AppDelegate forwarding without replacing UIApplication.delegate.
  public func didRegisterForRemoteNotifications(
    deviceToken: Data,
    apnsEnvironment: String = "development"
  ) {
    guard !destroyed, let continuation = pendingContinuation else {
      return
    }
    pendingRequestId = nil
    pendingContinuation = nil
    subscribed = true
    let hexToken = deviceToken.map { String(format: "%02x", $0) }.joined()
    continuation.resume(
      returning: PushSubscriptionRecord(token: hexToken, apnsEnvironment: apnsEnvironment)
    )
  }

  public func didFailToRegisterForRemoteNotifications(error: Error) {
    guard let continuation = pendingContinuation else {
      return
    }
    pendingRequestId = nil
    pendingContinuation = nil
    continuation.resume(
      throwing: ModuleCallError.custom(
        code: "PushRegistrationFailed",
        message: error.localizedDescription
      )
    )
  }

  public func unsubscribePush(context: CallContext) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard subscribed else {
      throw ModuleCallError.custom(code: "NotSubscribed", message: "not registered for remote push")
    }
    subscribed = false
    UIApplication.shared.unregisterForRemoteNotifications()
  }

  public func cancel(requestId: UInt64) {
    guard pendingRequestId == requestId else {
      return
    }
    let continuation = pendingContinuation
    pendingRequestId = nil
    pendingContinuation = nil
    continuation?.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    if let requestId = pendingRequestId {
      cancel(requestId: requestId)
    }
  }
}
