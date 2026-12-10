import ImageIO
import UIKit

final class LoadedImage {
  let image: UIImage
  let natural: CGSize
  let decodedOnMain: Bool
  init(image: UIImage, natural: CGSize, decodedOnMain: Bool) {
    self.image = image
    self.natural = natural
    self.decodedOnMain = decodedOnMain
  }
  var bytes: Int { image.cgImage.map { $0.bytesPerRow * $0.height } ?? 0 }
}

// URLSession + ImageDiskCache own encoded bytes; bounded concurrent priority scheduler owns decodes.
final class ImageLoader {
  struct Demand {
    let pixels: CGSize
    let fit: UInt32
    let scale: CGFloat
    let priority: ImagePriority
    let done: (Result<LoadedImage, Error>) -> Void
  }
  // A flight stays registered through its decodes and a same-turn gap between waiters.
  final class Flight {
    let lock = NSLock()
    var task: URLSessionDataTask?, cancelled = false, trackedPriority: ImagePriority = .visible
    var demands: [UUID: Demand] = [:], decodeJobId: UUID?
    var data: Data?, statusError: Error?, response: HTTPURLResponse?, decoding = false
    var fromDisk = false, cancellationPosted = false
    var revalidating: ImageDiskCache.CachedEntry?

    var effectivePriority: ImagePriority {
      demands.values.map(\.priority).max() ?? .visible
    }
  }
  let session: URLSession
  let diskCache: ImageDiskCache
  let delegate: ImageSessionDelegate
  let scheduler: ImageDecodeScheduler
  let backoffEnabled: Bool
  var flights: [URL: Flight] = [:]
  var failureBackoff = ImageFailureBackoff()
  var priorityRebalancePending = false
  private var delivered: NSMutableSet?
  private var decoded: [NSString: LoadedImage] = [:]
  private var decodedOrder: [NSString] = []
  private(set) var decodedBytes = 0
  private var memoryObserver: NSObjectProtocol?
  private var foregroundObserver: NSObjectProtocol?
  private(set) var decodedLimit: Int
  private func remember(_ image: LoadedImage, _ key: NSString) {
    if let old = decoded.removeValue(forKey: key) {
      decodedBytes -= old.bytes
      decodedOrder.removeAll { $0 == key }
    }
    guard image.bytes <= decodedLimit else { return }
    while decodedBytes + image.bytes > decodedLimit, !decodedOrder.isEmpty {
      if let old = decoded.removeValue(forKey: decodedOrder.removeFirst()) {
        decodedBytes -= old.bytes
      }
    }
    decoded[key] = image
    decodedOrder.append(key)
    decodedBytes += image.bytes
  }
  private func touch(_ key: NSString) {
    if let idx = decodedOrder.firstIndex(of: key), idx + 1 < decodedOrder.count {
      decodedOrder.remove(at: idx)
      decodedOrder.append(key)
    }
  }
  func setDecodedLimit(_ bytes: Int) {
    dispatchPrecondition(condition: .onQueue(.main))
    decodedLimit = max(1, bytes)
    trimDecodedCache(to: decodedLimit)
  }
  func trimDecodedCache(to targetBytes: Int) {
    dispatchPrecondition(condition: .onQueue(.main))
    let limit = max(0, targetBytes)
    while decodedBytes > limit, !decodedOrder.isEmpty {
      if let old = decoded.removeValue(forKey: decodedOrder.removeFirst()) {
        decodedBytes -= old.bytes
      }
    }
  }
  // The cache and a flight's coalesced decode share this key; a backing at one display scale is not another's.
  private func key(_ url: URL, _ pixels: CGSize, _ fit: UInt32, _ scale: CGFloat) -> NSString {
    return "\(url.absoluteString):\(pixels.width)x\(pixels.height):\(fit):\(scale)" as NSString
  }
  private func key(_ url: URL, _ demand: Demand) -> NSString {
    key(url, demand.pixels, demand.fit, demand.scale)
  }
  #if DEVELOPMENT
    var beforeDecode: ((URL) -> Void)?
    private(set) var decodes = 0
    private(set) var requests = 0
    private(set) var requestCounts: [String: Int] = [:]
    private(set) var decodeMain = false
    private let statsLock = NSLock()
  #endif
  func recordNetworkRequest(_ url: URL) {
    #if DEVELOPMENT
      statsLock.lock()
      requests += 1
      requestCounts[url.absoluteString, default: 0] += 1
      statsLock.unlock()
    #endif
  }
  init(
    decodedLimit: Int = 32 * 1024 * 1024,
    partition: String = "public",
    maxConcurrentDecodes: Int? = nil,
    backoffEnabled: Bool = true
  ) {
    precondition(decodedLimit > 0)
    self.decodedLimit = decodedLimit
    self.backoffEnabled = backoffEnabled
    self.diskCache = ImageDiskCache(partition: partition)
    self.scheduler = ImageDecodeScheduler(maxConcurrent: maxConcurrentDecodes)
    let del = ImageSessionDelegate(maxBytes: 16 * 1024 * 1024)
    self.delegate = del
    let config = URLSessionConfiguration.ephemeral
    config.urlCache = nil
    config.httpCookieStorage = nil
    config.urlCredentialStorage = nil
    config.requestCachePolicy = .reloadIgnoringLocalCacheData
    config.timeoutIntervalForRequest = 20
    config.timeoutIntervalForResource = 60
    config.httpMaximumConnectionsPerHost = 12
    session = URLSession(configuration: config, delegate: del, delegateQueue: nil)
    memoryObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification,
      object: nil, queue: .main
    ) { [weak self] _ in self?.trimDecodedCache(to: 0) }
    foregroundObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.willEnterForegroundNotification,
      object: nil, queue: .main
    ) { [weak self] _ in self?.clearFailureBackoff() }
  }
  deinit {
    memoryObserver.map(NotificationCenter.default.removeObserver)
    foregroundObserver.map(NotificationCenter.default.removeObserver)
    session.invalidateAndCancel()
  }
  @discardableResult func load(
    _ url: URL, pixels: CGSize, fit: UInt32, scale: CGFloat = 1,
    priority: ImagePriority = .visible,
    done: @escaping (Result<LoadedImage, Error>) -> Void
  ) -> UUID {
    dispatchPrecondition(condition: .onQueue(.main))
    let ticket = UUID()
    let demand = Demand(pixels: pixels, fit: fit, scale: scale, priority: priority, done: done)
    let cacheKey = key(url, demand)
    if let cached = decoded[cacheKey] {
      touch(cacheKey)
      done(.success(cached))
      return ticket
    }
    if let flight = flights[url] {
      flight.demands[ticket] = demand
      flight.setEffectivePriority(flight.effectivePriority)
      decodeNext(url, flight)
      return ticket
    }
    if backoffEnabled,
      let wait = failureBackoff.remainingSeconds(
        for: url, now: ProcessInfo.processInfo.systemUptime)
    {
      DispatchQueue.main.async {
        done(.failure(NSError(domain: "image backoff (\(Int(ceil(wait)))s)", code: 503)))
      }
      return ticket
    }
    let flight = Flight()
    flight.trackedPriority = priority
    flight.demands[ticket] = demand
    flights[url] = flight
    beforeLookup(url)
    startLookupAndFetch(url, flight, inSession: delivered?.contains(url as NSURL) == true)
    return ticket
  }
  private func beforeLookup(_ url: URL) {
    let _ = url
  }
  // One decode per key at a time: picks the highest-priority pending demand first (`LLP 1240.003` D1).
  func decodeNext(_ url: URL, _ flight: Flight) {
    guard flights[url] === flight, !flight.decoding, let data = flight.data else { return }
    guard !flight.demands.isEmpty else {
      if !flight.cancellationPosted { flights.removeValue(forKey: url) }
      return
    }
    flight.decoding = true
    #if DEVELOPMENT
      beforeDecode?(url)
    #endif
    guard let first = flight.demands.values.max(by: { $0.priority < $1.priority }) else {
      flight.decoding = false
      return
    }
    let key = self.key(url, first)
    let statusError = flight.statusError
    let priority = first.priority
    let fromDisk = flight.fromDisk
    let response = flight.response
    let work = {
      let result = Result {
        try Self.decode(data, pixels: first.pixels, fit: first.fit, scale: first.scale)
      }.mapError { statusError ?? $0 }
      if !fromDisk, statusError == nil, case .success = result {
        self.diskCache.store(url, response: response, data: data)
      }
      DispatchQueue.main.async {
        flight.decoding = false
        flight.decodeJobId = nil
        let tickets = flight.demands.compactMap { ticket, demand in
          self.key(url, demand) == key ? ticket : nil
        }
        // Waiters that all cancelled during the decode leave nothing in the cache.
        if !tickets.isEmpty {
          let accepted = result
          #if DEVELOPMENT
            if case .success(let image) = accepted {
              self.decodeMain = self.decodeMain || image.decodedOnMain
            }
          #endif
          if case .success(let loaded) = accepted {
            self.failureBackoff.clear(url)
            self.remember(loaded, key)
            // Further URLs use normal HTTP freshness after decoded eviction.
            if statusError == nil, (self.delivered?.count ?? 0) < 1024 {
              self.rememberDelivery(url)
            }
          } else if self.backoffEnabled, let err = statusError {
            self.failureBackoff.recordFailure(
              for: url, statusCode: (err as NSError).code, now: ProcessInfo.processInfo.systemUptime
            )
          }
          for ticket in tickets { flight.demands.removeValue(forKey: ticket)?.done(accepted) }
        }
        self.decodeNext(url, flight)
      }
    }
    #if DEVELOPMENT
      decodes += 1
    #endif
    flight.decodeJobId = scheduler.enqueue(priority: priority, work: work)
  }
  func cancel(_ url: URL, _ ticket: UUID) {
    dispatchPrecondition(condition: .onQueue(.main))
    guard let flight = flights[url], flight.demands.removeValue(forKey: ticket) != nil else {
      return
    }
    if !flight.demands.isEmpty {
      flight.setEffectivePriority(flight.effectivePriority)
      return
    }
    guard !flight.cancellationPosted else { return }
    flight.cancellationPosted = true
    DispatchQueue.main.async { [weak self, weak flight] in
      guard let self, let flight, self.flights[url] === flight else { return }
      flight.cancellationPosted = false
      if flight.demands.isEmpty {
        flight.cancelAndTakeTask()?.cancel()
        if let jobId = flight.decodeJobId { self.scheduler.cancel(jobId) }
        self.flights.removeValue(forKey: url)
      }
    }
  }
  private func rememberDelivery(_ url: URL) {
    let delivered = delivered ?? NSMutableSet()
    delivered.add(url as NSURL)
    self.delivered = delivered
  }
  // UIKit permits off-main named asset lookup on iOS 9 and later. Immutable images are safe on any thread.
  // https://developer.apple.com/documentation/uikit/uiimage/init(named:)
  func loadAsset(
    _ name: String, pixels: CGSize, done: @escaping (Result<LoadedImage, Error>) -> Void
  ) {
    scheduler.enqueue(priority: .visible) {
      let result: Result<LoadedImage, Error> = Result {
        guard let image = UIImage(named: name),
          let prepared = image.preparingThumbnail(
            of: CGSize(
              width: min(pixels.width, image.size.width * image.scale),
              height: min(pixels.height, image.size.height * image.scale))),
          let cg = prepared.cgImage
        else { throw NSError(domain: "bundled image \(name) is missing", code: 1) }
        return LoadedImage(
          image: UIImage(cgImage: cg, scale: CGFloat(cg.width) / image.size.width, orientation: .up)
            .withRenderingMode(image.renderingMode), natural: image.size,
          decodedOnMain: Thread.isMainThread)
      }
      DispatchQueue.main.async { done(result) }
    }
  }
  static func decode(_ data: Data, pixels: CGSize, fit: UInt32, scale: CGFloat) throws
    -> LoadedImage
  {
    let d = try ImageDiskCache.decodeImage(data, pixels: pixels, fit: fit, scale: scale)
    return LoadedImage(image: d.image, natural: d.natural, decodedOnMain: d.decodedOnMain)
  }
}
