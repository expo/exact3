import AVFoundation
import ExactModules
import Foundation

public enum ExactCapturePermission: Sendable {
  case camera
  case microphone
}

extension ExactModuleContext {
  /// Admission checks both the module's grant and the final app purpose string.
  /// The system owns a prompt once shown. A retired request drops the answer.
  public func request(_ permission: ExactCapturePermission, for call: CallContext) async throws
    -> Bool
  {
    let grant: String
    let key: String
    let type: AVMediaType
    switch permission {
    case .camera:
      (grant, key, type) = ("media.camera", "NSCameraUsageDescription", .video)
    case .microphone:
      (grant, key, type) = ("media.microphone", "NSMicrophoneUsageDescription", .audio)
    }
    _ = try sdk(call, grant: grant)
    guard let purpose = Bundle.main.object(forInfoDictionaryKey: key) as? String, !purpose.isEmpty
    else {
      throw ModuleCallError.grantDenied(capability: grant)
    }
    return try await present(call) { _, reply in
      AVCaptureDevice.requestAccess(for: type) { granted in
        Task { @MainActor in reply.send(granted) }
      }
      return {}
    }
  }
}
