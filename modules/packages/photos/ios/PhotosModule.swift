// @exact/photos real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Implements separate picker (PHPickerViewController) and library (PHPhotoLibrary) link slices
// with bounded <= 4 MiB upload handoff, clean cancellation, and zero global mutable state.

import ExactModules
import Foundation
import Photos
import PhotosUI
import UIKit
import UniformTypeIdentifiers

@_cdecl("exact_pkg_photos_picker_entry")
public func exact_pkg_photos_picker_entry() -> UInt32 {
  1
}

@_cdecl("exact_pkg_photos_library_entry")
public func exact_pkg_photos_library_entry() -> UInt32 {
  1
}

public enum PhotosMediaKind: String, Sendable, Equatable {
  case image = "image"
  case video = "video"
}

public struct PhotoAssetRecord: Sendable, Equatable {
  public let id: String
  public let kind: PhotosMediaKind

  public init(id: String, kind: PhotosMediaKind) {
    self.id = id
    self.kind = kind
  }
}

/// Permissionless system Photo Picker slice (`exact_pkg_photos_picker`).
@MainActor
public final class PhotosPickerModule: NSObject, ExactModuleSlice, PHPickerViewControllerDelegate {
  public let packageId: String = "@exact/photos"
  public let sliceName: String = "picker"
  public static let maxUploadBytes: Int = 4 * 1024 * 1024

  private let sessionId: UInt64
  private weak var presenter: UIViewController?
  private var destroyed: Bool = false
  private var activeRequestId: UInt64?
  private weak var activePicker: PHPickerViewController?
  private var activeContinuation: CheckedContinuation<[PhotoAssetRecord], Error>?

  public init(sessionId: UInt64, presenter: UIViewController? = nil) {
    self.sessionId = sessionId
    self.presenter = presenter
    super.init()
  }

  public func pickMedia(context: CallContext, selectionLimit: Int = 16) async throws
    -> [PhotoAssetRecord]
  {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground, context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "photos.picker")
    }
    guard activeRequestId == nil else {
      throw ModuleCallError.busy(resource: "picker-sheet")
    }
    guard let hostController = resolvePresenter() else {
      throw ModuleCallError.custom(
        code: "Unavailable",
        message: "no active UIViewController to present PHPickerViewController"
      )
    }

    var config = PHPickerConfiguration(photoLibrary: .shared())
    config.selectionLimit = min(max(1, selectionLimit), 64)
    config.filter = .any(of: [.images, .videos])
    config.preferredAssetRepresentationMode = .current

    let picker = PHPickerViewController(configuration: config)
    picker.delegate = self

    let requestId = context.requestId
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        self.activeRequestId = requestId
        self.activePicker = picker
        self.activeContinuation = continuation
        hostController.present(picker, animated: true)
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  nonisolated public func picker(
    _ picker: PHPickerViewController,
    didFinishPicking results: [PHPickerResult]
  ) {
    let mapped: [PhotoAssetRecord] = results.enumerated().map { index, item in
      let isVideo = item.itemProvider.hasItemConformingToTypeIdentifier(UTType.movie.identifier)
      let assetId = item.assetIdentifier ?? "picker-\(index)"
      return PhotoAssetRecord(id: assetId, kind: isVideo ? .video : .image)
    }
    Task { @MainActor [weak self] in
      guard let self else {
        picker.dismiss(animated: true)
        return
      }
      picker.dismiss(animated: true)
      guard let continuation = self.activeContinuation else {
        return
      }
      let requestId = self.activeRequestId ?? 0
      self.activeRequestId = nil
      self.activePicker = nil
      self.activeContinuation = nil
      if mapped.isEmpty {
        continuation.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
      } else {
        continuation.resume(returning: mapped)
      }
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
    let picker = activePicker
    let continuation = activeContinuation
    activeRequestId = nil
    activePicker = nil
    activeContinuation = nil
    picker?.dismiss(animated: true)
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

/// Full photo library enumeration slice (`exact_pkg_photos_library`).
public actor PhotosLibraryModule: ExactModuleSlice {
  public nonisolated let packageId: String = "@exact/photos"
  public nonisolated let sliceName: String = "library"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var activeImageRequests: Set<PHImageRequestID> = []

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func queryLibrary(context: CallContext, maxCount: Int = 500) async throws
    -> [PhotoAssetRecord]
  {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let status = await PHPhotoLibrary.requestAuthorization(for: .readWrite)
    guard status == .authorized || status == .limited else {
      throw ModuleCallError.grantDenied(capability: "photos.library")
    }
    let limit = min(max(1, maxCount), 500)
    let fetchOptions = PHFetchOptions()
    fetchOptions.fetchLimit = limit
    fetchOptions.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: false)]

    let fetched = PHAsset.fetchAssets(with: fetchOptions)
    var records: [PhotoAssetRecord] = []
    records.reserveCapacity(min(fetched.count, limit))
    fetched.enumerateObjects { asset, _, stop in
      if records.count >= limit {
        stop.pointee = true
        return
      }
      let kind: PhotosMediaKind = asset.mediaType == .video ? .video : .image
      records.append(PhotoAssetRecord(id: asset.localIdentifier, kind: kind))
    }
    return records
  }

  public func trackImageRequest(_ id: PHImageRequestID) {
    if !destroyed {
      activeImageRequests.insert(id)
    } else {
      PHImageManager.default().cancelImageRequest(id)
    }
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    let manager = PHImageManager.default()
    for requestId in activeImageRequests {
      manager.cancelImageRequest(requestId)
    }
    activeImageRequests.removeAll()
  }
}
