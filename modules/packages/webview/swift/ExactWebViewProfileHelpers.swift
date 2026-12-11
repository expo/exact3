// Partition identity and the persisted partition index shared by the `embed` and
// `partitioned` slices of `@exact/webview` (LLP 1172.008.000 §3.1). Both slices declare
// this file among their implementation inputs.

import CryptoKit
import ExactModules
import Foundation

/// Deterministic UUIDv5 derived strictly from `(appId, partitionId)` so every app/partition
/// maps to an isolated `WKWebsiteDataStore(forIdentifier:)`.
public func exactPartitionUUID(appId: String, partitionId: String) throws -> UUID {
  let valid = CharacterSet(
    charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_."
  )
  for (label, value) in [("appId", appId), ("partitionId", partitionId)] {
    guard !value.isEmpty, value.utf8.count <= 128,
      !value.hasPrefix("."), !value.hasSuffix("."), !value.contains(".."),
      value.unicodeScalars.allSatisfy({ valid.contains($0) })
    else {
      throw ModuleCallError.invalidArgument(
        field: label,
        detail: "identifier must be 1..=128 safe ASCII characters without leading/trailing `.` or `..`"
      )
    }
  }
  let material = Data("exact.webview.partition.v1:\(appId):\(partitionId)".utf8)
  let digest = SHA256.hash(data: material)
  var bytes = Array(digest.prefix(16))
  // Set RFC 4122 version 5 / variant 1 bits.
  bytes[6] = (bytes[6] & 0x0F) | 0x50
  bytes[8] = (bytes[8] & 0x3F) | 0x80
  let tuple: uuid_t = (
    bytes[0], bytes[1], bytes[2], bytes[3],
    bytes[4], bytes[5], bytes[6], bytes[7],
    bytes[8], bytes[9], bytes[10], bytes[11],
    bytes[12], bytes[13], bytes[14], bytes[15]
  )
  return UUID(uuid: tuple)
}

/// An app's persistent partitions, persisted across launches because WebKit cannot
/// enumerate identified data stores. Each partition is its own key, so sessions recording
/// or removing partitions concurrently never overwrite each other's entries.
struct ExactPartitionIndex {
  private let appId: String
  private let defaults: UserDefaults
  private let prefix: String

  init(appId: String, defaults: UserDefaults) {
    self.appId = appId
    self.defaults = defaults
    self.prefix = "exact.webview.partition.v1:\(appId):"
  }

  func record(_ partitionId: String) {
    defaults.set(true, forKey: prefix + partitionId)
  }

  func remove(_ partitionId: String) {
    defaults.removeObject(forKey: prefix + partitionId)
  }

  /// Valid identifiers exclude `:`, so validating each suffix drops keys of any app
  /// whose ID merely begins with this one's.
  func list() -> [String] {
    defaults.dictionaryRepresentation().keys
      .filter { $0.hasPrefix(prefix) }
      .map { String($0.dropFirst(prefix.count)) }
      .filter { (try? exactPartitionUUID(appId: appId, partitionId: $0)) != nil }
      .sorted()
  }
}
