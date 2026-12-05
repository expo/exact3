// @exact/location real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Uses CoreLocation (CLLocationManager, CLCircularRegion) across separate foreground and geofencing slices.

import CoreLocation
import ExactModules
import Foundation

@_cdecl("exact_pkg_location_foreground_entry")
public func exact_pkg_location_foreground_entry() -> UInt32 {
  1
}

@_cdecl("exact_pkg_location_geofencing_entry")
public func exact_pkg_location_geofencing_entry() -> UInt32 {
  1
}

public struct LocationFixRecord: Sendable, Equatable {
  public let latitude: Double
  public let longitude: Double
  public let timestampMs: Int64

  public init(latitude: Double, longitude: Double, timestampMs: Int64) {
    self.latitude = latitude
    self.longitude = longitude
    self.timestampMs = timestampMs
  }
}

/// Foreground position query slice (`exact_pkg_location_foreground`).
@MainActor
public final class LocationForegroundModule: NSObject, ExactModuleSlice, CLLocationManagerDelegate {
  public let packageId: String = "@exact/location"
  public let sliceName: String = "foreground"

  private let sessionId: UInt64
  private let manager: CLLocationManager
  private var destroyed: Bool = false
  private var pendingContinuations: [UInt64: CheckedContinuation<LocationFixRecord, Error>] = [:]

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
    self.manager = CLLocationManager()
    super.init()
    self.manager.delegate = self
    self.manager.desiredAccuracy = kCLLocationAccuracyBest
  }

  public func getCurrentPosition(context: CallContext) async throws -> LocationFixRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "ForegroundRequired",
        message: "getCurrentPosition requires a foreground session"
      )
    }
    let status = manager.authorizationStatus
    if status == .denied || status == .restricted {
      throw ModuleCallError.custom(
        code: "PermissionDenied",
        message: "CoreLocation authorization denied"
      )
    }
    if status == .notDetermined {
      manager.requestWhenInUseAuthorization()
    }
    let requestId = context.requestId
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        self.pendingContinuations[requestId] = continuation
        self.manager.requestLocation()
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  nonisolated public func locationManager(
    _ manager: CLLocationManager,
    didUpdateLocations locations: [CLLocation]
  ) {
    guard let latest = locations.last else {
      return
    }
    let fix = LocationFixRecord(
      latitude: latest.coordinate.latitude,
      longitude: latest.coordinate.longitude,
      timestampMs: max(0, Int64((latest.timestamp.timeIntervalSince1970 * 1000.0).rounded()))
    )
    Task { @MainActor [weak self] in
      guard let self, !self.destroyed else {
        return
      }
      let continuations = self.pendingContinuations
      self.pendingContinuations.removeAll()
      for continuation in continuations.values {
        continuation.resume(returning: fix)
      }
    }
  }

  nonisolated public func locationManager(
    _ manager: CLLocationManager,
    didFailWithError error: Error
  ) {
    let message = error.localizedDescription
    Task { @MainActor [weak self] in
      guard let self else {
        return
      }
      let continuations = self.pendingContinuations
      self.pendingContinuations.removeAll()
      for continuation in continuations.values {
        continuation.resume(
          throwing: ModuleCallError.custom(code: "Unavailable", message: message)
        )
      }
    }
  }

  public func cancel(requestId: UInt64) {
    if let continuation = pendingContinuations.removeValue(forKey: requestId) {
      continuation.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
    }
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    manager.stopUpdatingLocation()
    manager.delegate = nil
    let continuations = pendingContinuations
    pendingContinuations.removeAll()
    for (reqId, continuation) in continuations {
      continuation.resume(throwing: ModuleCallError.cancelled(requestId: reqId))
    }
  }
}

/// Geofence monitoring slice (`exact_pkg_location_geofencing`).
@MainActor
public final class LocationGeofencingModule: NSObject, ExactModuleSlice, CLLocationManagerDelegate {
  public let packageId: String = "@exact/location"
  public let sliceName: String = "geofencing"

  private let sessionId: UInt64
  private let manager: CLLocationManager
  private var destroyed: Bool = false
  private var registeredIds: Set<String> = []

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
    self.manager = CLLocationManager()
    super.init()
    self.manager.delegate = self
  }

  public func registerGeofence(
    context: CallContext,
    id: String,
    latitude: Double = 0.0,
    longitude: Double = 0.0,
    radiusM: Double = 100.0
  ) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let trimmed = id.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty, trimmed.utf8.count <= 128 else {
      throw ModuleCallError.invalidArgument(field: "id", detail: "geofence id must be 1..128 bytes")
    }
    guard latitude.isFinite, longitude.isFinite,
      (-90.0...90.0).contains(latitude), (-180.0...180.0).contains(longitude)
    else {
      throw ModuleCallError.invalidArgument(field: "coordinate", detail: "out of WGS-84 bounds")
    }
    guard radiusM.isFinite, (10.0...100_000.0).contains(radiusM) else {
      throw ModuleCallError.custom(
        code: "InvalidRadius",
        message: "geofence radius must be in 10..100000 meters"
      )
    }
    let status = manager.authorizationStatus
    if status == .denied || status == .restricted {
      throw ModuleCallError.grantDenied(capability: "location.background")
    }
    if status == .notDetermined {
      manager.requestAlwaysAuthorization()
    }
    let region = CLCircularRegion(
      center: CLLocationCoordinate2D(latitude: latitude, longitude: longitude),
      radius: min(radiusM, manager.maximumRegionMonitoringDistance),
      identifier: trimmed
    )
    region.notifyOnEntry = true
    region.notifyOnExit = true
    manager.startMonitoring(for: region)
    registeredIds.insert(trimmed)
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    for region in manager.monitoredRegions where registeredIds.contains(region.identifier) {
      manager.stopMonitoring(for: region)
    }
    registeredIds.removeAll()
    manager.delegate = nil
  }
}
