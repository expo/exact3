// @exact/device real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses UIDevice, ProcessInfo, and Network.NWPathMonitor with 500 ms settle bound and zero globals.

import ExactModules
import Foundation
import Network
import UIKit

@_cdecl("exact_device_core_entry")
public func exact_device_core_entry() -> UInt32 {
  1
}

public enum DeviceConnectionKind: String, Sendable, Equatable {
  case unknown = "unknown"
  case none = "none"
  case wifi = "wifi"
  case cellular = "cellular"
  case ethernet = "ethernet"
}

public struct DeviceInfoRecord: Sendable, Equatable {
  public let os: String
  public let arch: String
  public let logicalCpus: Int

  public init(os: String, arch: String, logicalCpus: Int) {
    self.os = os
    self.arch = arch
    self.logicalCpus = logicalCpus
  }
}

public struct DeviceNetworkRecord: Sendable, Equatable {
  public let connection: DeviceConnectionKind
  public let isInternetReachable: Bool?
  public let saveData: Bool
  public let expensive: Bool

  public init(
    connection: DeviceConnectionKind,
    isInternetReachable: Bool?,
    saveData: Bool,
    expensive: Bool
  ) {
    self.connection = connection
    self.isInternetReachable = isInternetReachable
    self.saveData = saveData
    self.expensive = expensive
  }
}

public struct DeviceBatteryRecord: Sendable, Equatable {
  public let level: Double
  public let charging: Bool
  public let lowPowerMode: Bool

  public init(level: Double, charging: Bool, lowPowerMode: Bool) {
    self.level = level
    self.charging = charging
    self.lowPowerMode = lowPowerMode
  }
}

/// Per-session iOS device, battery, and NWPathMonitor adapter conforming to ExactModuleSlice.
@MainActor
public final class DeviceModule: ExactModuleSlice {
  public let packageId: String = "@exact/device"
  public let sliceName: String = "core"
  public static let networkSettleBoundNs: UInt64 = 500_000_000

  private let sessionId: UInt64
  private let monitorQueue: DispatchQueue
  private var monitor: NWPathMonitor?
  private var latestNetwork: DeviceNetworkRecord = DeviceNetworkRecord(
    connection: .unknown,
    isInternetReachable: nil,
    saveData: false,
    expensive: false
  )
  private var destroyed: Bool = false

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
    self.monitorQueue = DispatchQueue(label: "dev.exact.device.net.\(sessionId)")
  }

  public func getInfo(context: CallContext) async throws -> DeviceInfoRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let processInfo = ProcessInfo.processInfo
    let cpuCount = max(1, processInfo.processorCount)
    #if arch(arm64)
      let arch = "arm64"
    #elseif arch(x86_64)
      let arch = "x86_64"
    #else
      let arch = "unknown"
    #endif
    let osName = UIDevice.current.systemName.lowercased().contains("ios") ? "ios" : "ios"
    return DeviceInfoRecord(os: osName, arch: arch, logicalCpus: cpuCount)
  }

  public func getBattery(context: CallContext) async throws -> DeviceBatteryRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let device = UIDevice.current
    device.isBatteryMonitoringEnabled = true
    let rawLevel = Double(device.batteryLevel)
    let level = rawLevel < 0 ? 1.0 : min(1.0, max(0.0, rawLevel))
    let charging = device.batteryState == .charging || device.batteryState == .full
    let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
    return DeviceBatteryRecord(level: level, charging: charging, lowPowerMode: lowPower)
  }

  public func getNetwork(context: CallContext) async throws -> DeviceNetworkRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    ensureMonitorStarted()
    if latestNetwork.connection != .unknown {
      return latestNetwork
    }
    // Bounded 500 ms settle so callers never hang indefinitely on initial unknown NWPath.
    try? await Task.sleep(nanoseconds: Self.networkSettleBoundNs)
    if destroyed {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    if latestNetwork.connection != .unknown {
      return latestNetwork
    }
    return DeviceNetworkRecord(
      connection: .none,
      isInternetReachable: false,
      saveData: latestNetwork.saveData,
      expensive: latestNetwork.expensive
    )
  }

  private func ensureMonitorStarted() {
    guard monitor == nil, !destroyed else {
      return
    }
    let pathMonitor = NWPathMonitor()
    pathMonitor.pathUpdateHandler = { [weak self] path in
      let snapshot = Self.classify(path: path)
      Task { @MainActor [weak self] in
        guard let self, !self.destroyed else {
          return
        }
        self.latestNetwork = snapshot
      }
    }
    pathMonitor.start(queue: monitorQueue)
    monitor = pathMonitor
  }

  private nonisolated static func classify(path: NWPath) -> DeviceNetworkRecord {
    let reachable = path.status == .satisfied
    let kind: DeviceConnectionKind
    if !reachable {
      kind = .none
    } else if path.usesInterfaceType(.wifi) {
      kind = .wifi
    } else if path.usesInterfaceType(.cellular) {
      kind = .cellular
    } else if path.usesInterfaceType(.wiredEthernet) {
      kind = .ethernet
    } else {
      kind = .unknown
    }
    return DeviceNetworkRecord(
      connection: kind,
      isInternetReachable: reachable,
      saveData: path.isConstrained,
      expensive: path.isExpensive
    )
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    monitor?.cancel()
    monitor = nil
  }
}
