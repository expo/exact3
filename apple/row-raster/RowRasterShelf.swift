import CoreGraphics
import Foundation

/// Atomic cancellation token shared between main and one queued off-main raster job (`P12`).
final class RasterCancelToken: @unchecked Sendable {
  private let lock = NSLock()
  private var _cancelled = false
  func cancel() {
    lock.lock()
    _cancelled = true
    lock.unlock()
  }
  var isCancelled: Bool {
    lock.lock()
    let v = _cancelled
    lock.unlock()
    return v
  }
}

/// Admitted static node kinds for off-main list-row rasterization (LLP 1238.000 D1).
public enum RowRasterNodeKind: UInt8, Sendable {
  case box = 0
  case text = 1
  case disqualified = 255
}

/// Fail-closed eligibility input captured from one committed scene node.
public struct RowRasterEligibilityInput: Sendable {
  public let kind: RowRasterNodeKind
  public let hasDisqualifyingFlag: Bool
  public let hasDisqualifyingSideTable: Bool
  public let hasUnsupportedPaintOrTypography: Bool

  public init(
    kind: RowRasterNodeKind,
    hasDisqualifyingFlag: Bool = false,
    hasDisqualifyingSideTable: Bool = false,
    hasUnsupportedPaintOrTypography: Bool = false
  ) {
    self.kind = kind
    self.hasDisqualifyingFlag = hasDisqualifyingFlag
    self.hasDisqualifyingSideTable = hasDisqualifyingSideTable
    self.hasUnsupportedPaintOrTypography = hasUnsupportedPaintOrTypography
  }
}

/// Closed allow-list classifier: admits only non-interactive `.box` and `.text` subtrees.
public enum RowRasterEligibility {
  public static func isEligible(_ nodes: [RowRasterEligibilityInput]) -> Bool {
    guard !nodes.isEmpty else { return false }
    for node in nodes {
      switch node.kind {
      case .box, .text:
        if node.hasDisqualifyingFlag || node.hasDisqualifyingSideTable
          || node.hasUnsupportedPaintOrTypography
        {
          return false
        }
      case .disqualified:
        return false
      }
    }
    return true
  }
}

/// Content + paint-environment key decoupled from unrelated global scene revisions (P1).
public struct RowRasterKey: Hashable, Sendable {
  public let contentDigest: UInt64
  public let envEpoch: UInt64
  public let widthPx: Int32
  public let heightPx: Int32

  public init(contentDigest: UInt64, envEpoch: UInt64, widthPx: Int32, heightPx: Int32) {
    self.contentDigest = contentDigest
    self.envEpoch = envEpoch
    self.widthPx = widthPx
    self.heightPx = heightPx
  }

  /// Checked 16-byte aligned RGBA8 backing size (`align16(widthPx * 4) * heightPx`).
  public var alignedByteCount: Int? {
    guard widthPx > 0, heightPx > 0 else { return nil }
    let (rawStride, mulOverflow) = Int(widthPx).multipliedReportingOverflow(by: 4)
    guard !mulOverflow, rawStride > 0 else { return nil }
    let (alignedPlus, addOverflow) = rawStride.addingReportingOverflow(15)
    guard !addOverflow else { return nil }
    let bytesPerRow = alignedPlus & ~15
    let (total, totalOverflow) = bytesPerRow.multipliedReportingOverflow(by: Int(heightPx))
    guard !totalOverflow, total > 0 else { return nil }
    return total
  }
}

/// Host-local presentation stamp validating off-main completions (zero runner capability minting).
public struct RowRasterStamp: Equatable, Sendable {
  public let sessionId: UInt64
  public let ownerEpoch: UInt64
  public let jobId: UInt64
  public let node: UInt32
  public let nodeGeneration: UInt32
  public let key: RowRasterKey

  public init(
    sessionId: UInt64,
    ownerEpoch: UInt64,
    jobId: UInt64,
    node: UInt32,
    nodeGeneration: UInt32,
    key: RowRasterKey
  ) {
    self.sessionId = sessionId
    self.ownerEpoch = ownerEpoch
    self.jobId = jobId
    self.node = node
    self.nodeGeneration = nodeGeneration
    self.key = key
  }
}

/// Outcome of attempting to reserve bytes for an off-main raster job.
public enum RowRasterAdmission: Equatable, Sendable {
  case admitted(RowRasterStamp)
  case hitCached
  case alreadyInFlight
  case refusedOversized
  case refusedBudgetDuringScroll
  case refusedPinnedBudget
}

/// Session-owned, byte-budgeted presentation shelf (P12, LLP 1172.002 E10, LLP 1238.000 D2).
public final class RowRasterShelf {
  public let sessionId: UInt64
  public let maxBytes: Int
  public private(set) var ownerEpoch: UInt64 = 1
  public private(set) var envEpoch: UInt64 = 1
  public private(set) var reservedBytes: Int = 0
  public private(set) var residentBytes: Int = 0
  public var isScrolling: Bool = false

  private struct ResidentEntry {
    let image: CGImage
    let bytes: Int
    var lruTick: UInt64
  }

  private struct InFlightEntry {
    let stamp: RowRasterStamp
    let bytes: Int
    var cancelled: Bool
  }

  private var nextJobId: UInt64 = 0
  private var lruClock: UInt64 = 0
  private var resident: [RowRasterKey: ResidentEntry] = [:]
  private var inFlight: [UInt64: InFlightEntry] = [:]
  private var activeInFlightKeys: [RowRasterKey: UInt64] = [:]
  private var pinnedKeys: [RowRasterKey: Int] = [:]

  public init(sessionId: UInt64, maxBytes: Int = 16 * 1024 * 1024) {
    self.sessionId = sessionId
    self.maxBytes = max(0, maxBytes)
  }

  public var totalChargedBytes: Int { reservedBytes + residentBytes }
  public var cachedCount: Int { resident.count }
  public var inFlightCount: Int { inFlight.count }

  public func cachedImage(for key: RowRasterKey) -> CGImage? {
    guard var entry = resident[key] else { return nil }
    lruClock &+= 1
    entry.lruTick = lruClock
    resident[key] = entry
    return entry.image
  }

  public func pin(_ key: RowRasterKey) { pinnedKeys[key, default: 0] += 1 }
  public func unpin(_ key: RowRasterKey) {
    guard let count = pinnedKeys[key] else { return }
    if count <= 1 {
      pinnedKeys.removeValue(forKey: key)
    } else {
      pinnedKeys[key] = count - 1
    }
  }
  private func isPinned(_ key: RowRasterKey) -> Bool { (pinnedKeys[key] ?? 0) > 0 }

  public func advanceEnvironmentEpoch() {
    envEpoch &+= 1
    activeInFlightKeys.removeAll()
    for (jobId, var entry) in inFlight {
      entry.cancelled = true
      inFlight[jobId] = entry
    }
  }

  public func reserve(node: UInt32, nodeGeneration: UInt32, key: RowRasterKey) -> RowRasterAdmission
  {
    if resident[key] != nil {
      _ = cachedImage(for: key)
      return .hitCached
    }
    if activeInFlightKeys[key] != nil {
      return .alreadyInFlight
    }
    guard let bytes = key.alignedByteCount, bytes <= maxBytes else {
      return .refusedOversized
    }
    if reservedBytes + residentBytes + bytes > maxBytes {
      if isScrolling {
        // LLP 1172.002 E10: zero ordinary eviction while scrolling.
        return .refusedBudgetDuringScroll
      }
      if !evictUnpinnedToFit(neededBytes: bytes) {
        return .refusedPinnedBudget
      }
    }
    nextJobId &+= 1
    let stamp = RowRasterStamp(
      sessionId: sessionId,
      ownerEpoch: ownerEpoch,
      jobId: nextJobId,
      node: node,
      nodeGeneration: nodeGeneration,
      key: key
    )
    inFlight[stamp.jobId] = InFlightEntry(stamp: stamp, bytes: bytes, cancelled: false)
    activeInFlightKeys[key] = stamp.jobId
    reservedBytes += bytes
    return .admitted(stamp)
  }

  /// Marks an in-flight job cancelled without releasing `reservedBytes` early; bytes stay
  /// charged until `finishWorker` confirms the worker dropped its backing store.
  public func markCancelled(jobId: UInt64) {
    guard var entry = inFlight[jobId] else { return }
    entry.cancelled = true
    inFlight[jobId] = entry
    if activeInFlightKeys[entry.stamp.key] == jobId {
      activeInFlightKeys.removeValue(forKey: entry.stamp.key)
    }
  }

  /// Called exactly once when the worker finishes and releases its `CGContext`.
  /// Returns `true` iff `image` was admitted to the resident shelf and matches current state.
  @discardableResult
  public func finishWorker(
    stamp: RowRasterStamp,
    image: CGImage?,
    currentNodeGeneration: UInt32?
  ) -> Bool {
    guard let entry = inFlight.removeValue(forKey: stamp.jobId) else {
      return false
    }
    if activeInFlightKeys[stamp.key] == stamp.jobId {
      activeInFlightKeys.removeValue(forKey: stamp.key)
    }
    reservedBytes -= entry.bytes
    guard !entry.cancelled,
      stamp.sessionId == sessionId,
      stamp.ownerEpoch == ownerEpoch,
      stamp.key.envEpoch == envEpoch,
      currentNodeGeneration == stamp.nodeGeneration,
      let image
    else {
      return false
    }
    if let existing = resident.removeValue(forKey: stamp.key) {
      residentBytes -= existing.bytes
    }
    lruClock &+= 1
    resident[stamp.key] = ResidentEntry(image: image, bytes: entry.bytes, lruTick: lruClock)
    residentBytes += entry.bytes
    return true
  }

  /// Purges off-screen (unpinned) cached tiles on OS memory warning.
  public func handleMemoryWarning() {
    var removedBytes = 0
    for (key, entry) in resident where !isPinned(key) {
      resident.removeValue(forKey: key)
      removedBytes += entry.bytes
    }
    residentBytes -= removedBytes
  }

  /// Explicitly reclaims unpinned LRU tiles so sustained high-velocity scrolling never stalls
  /// back to main-thread `UILabel` creation after filling the shelf budget (`LLP 1250.002`).
  public func trimUnpinnedForRefill(neededBytes: Int) {
    _ = evictUnpinnedToFit(neededBytes: max(0, neededBytes))
  }

  /// Stores a synchronously rendered tile into the resident shelf under the byte budget so
  /// direction reversals (`+96k -> -96k`) hit cache instead of re-rasterizing on main.
  public func storeRendered(key: RowRasterKey, image: CGImage) {
    guard resident[key] == nil, let bytes = key.alignedByteCount, bytes <= maxBytes else { return }
    if reservedBytes + residentBytes + bytes > maxBytes {
      guard evictUnpinnedToFit(neededBytes: bytes) else { return }
    }
    lruClock &+= 1
    resident[key] = ResidentEntry(image: image, bytes: bytes, lruTick: lruClock)
    residentBytes += bytes
  }

  /// Reclaims unpinned LRU tiles while resting (no-op while scrolling, LLP 1172.002 E10).
  public func trimRestingTo(targetBytes: Int) {
    guard !isScrolling else { return }
    let goal = max(0, targetBytes)
    guard residentBytes > goal else { return }
    let candidates =
      resident
      .filter { !isPinned($0.key) }
      .sorted { $0.value.lruTick < $1.value.lruTick }
    for (key, entry) in candidates {
      if residentBytes <= goal { break }
      resident.removeValue(forKey: key)
      residentBytes -= entry.bytes
    }
  }

  /// Invalidates all jobs and clears resident tiles on session teardown.
  public func teardown() {
    ownerEpoch &+= 1
    activeInFlightKeys.removeAll()
    for (jobId, var entry) in inFlight {
      entry.cancelled = true
      inFlight[jobId] = entry
    }
    resident.removeAll()
    residentBytes = 0
    pinnedKeys.removeAll()
  }

  private func evictUnpinnedToFit(neededBytes: Int) -> Bool {
    let candidates =
      resident
      .filter { !isPinned($0.key) }
      .sorted { $0.value.lruTick < $1.value.lruTick }
    for (key, entry) in candidates {
      if reservedBytes + residentBytes + neededBytes <= maxBytes { return true }
      resident.removeValue(forKey: key)
      residentBytes -= entry.bytes
    }
    return reservedBytes + residentBytes + neededBytes <= maxBytes
  }
}
