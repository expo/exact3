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
    var task: URLSessionDataTask?
    var demands: [UUID: Demand] = [:]
    var data: Data?, statusError: Error?, response: HTTPURLResponse?, decoding = false
    var fromDisk = false
    var cancellationPosted = false
    var revalidating: ImageDiskCache.CachedEntry?

    var effectivePriority: ImagePriority {
      demands.values.map(\.priority).max() ?? .visible
    }
  }
  let session: URLSession
  let diskCache: ImageDiskCache
  private let delegate: ImageSessionDelegate
  let scheduler: ImageDecodeScheduler
  private var flights: [URL: Flight] = [:]
  private var delivered: NSMutableSet?
  private var decoded: [NSString: LoadedImage] = [:]
  private var decodedOrder: [NSString] = []
  private(set) var decodedBytes = 0
  private var memoryObserver: NSObjectProtocol?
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
  #endif
  init(
    decodedLimit: Int = 32 * 1024 * 1024,
    partition: String = "public",
    maxConcurrentDecodes: Int? = nil
  ) {
    precondition(decodedLimit > 0)
    self.decodedLimit = decodedLimit
    self.diskCache = ImageDiskCache(partition: partition)
    self.scheduler = ImageDecodeScheduler(maxConcurrent: maxConcurrentDecodes)
    let del = ImageSessionDelegate(maxBytes: 16 * 1024 * 1024)
    self.delegate = del
    let config = URLSessionConfiguration.ephemeral
    config.urlCache = nil
    config.httpCookieStorage = nil
    config.urlCredentialStorage = nil
    config.requestCachePolicy = .reloadIgnoringLocalCacheData
    session = URLSession(configuration: config, delegate: del, delegateQueue: nil)
    memoryObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.trimDecodedCache(to: 0)
    }
  }
  deinit {
    if let observer = memoryObserver {
      NotificationCenter.default.removeObserver(observer)
    }
    session.invalidateAndCancel()
  }
  func prefetch(_ urls: [URL], priority: ImagePriority = .prefetch) {
    dispatchPrecondition(condition: .onQueue(.main))
    for url in urls {
      if diskCache.cachedByteCount(for: url) != nil || flights[url] != nil { continue }
      let task = session.dataTask(with: ImageDiskCache.makeRequest(url))
      task.priority = priority.taskPriority
      delegate.register(task) { [weak self] data, response, error in
        guard let self, error == nil, let data, !data.isEmpty,
          let http = response, (200..<300).contains(http.statusCode)
        else { return }
        self.scheduler.enqueue(priority: priority) {
          if (try? Self.decode(data, pixels: CGSize(width: 64, height: 64), fit: 2, scale: 1))
            != nil
          {
            self.diskCache.store(url, response: http, data: data)
          }
        }
      }
      task.resume()
    }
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
      flight.task?.priority = flight.effectivePriority.taskPriority
      decodeNext(url, flight)
      return ticket
    }
    let flight = Flight()
    flight.demands[ticket] = demand
    flights[url] = flight
    let inSession = delivered?.contains(url as NSURL) == true
    var revalidating: ImageDiskCache.CachedEntry?
    if let disk = diskCache.lookup(url) {
      let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
      switch diskCache.freshness(disk.meta, nowWallMs: nowMs, inSessionDelivered: inSession) {
      case .fresh:
        flight.fromDisk = true
        flight.data = disk.data
        decodeNext(url, flight)
        return ticket
      case .staleWhileRevalidate:
        flight.fromDisk = true
        flight.data = disk.data
        decodeNext(url, flight)
        revalidateBackground(url, existing: disk)
        return ticket
      case .revalidate:
        revalidating = disk
      case .expired:
        break
      }
    }
    flight.revalidating = revalidating
    #if DEVELOPMENT
      requests += 1
      requestCounts[url.absoluteString, default: 0] += 1
    #endif
    let task = session.dataTask(with: ImageDiskCache.makeRequest(url, revalidating: revalidating))
    task.priority = priority.taskPriority
    flight.task = task
    delegate.register(task) { [weak self, weak flight] data, response, error in
      DispatchQueue.main.async {
        guard let self = self, let flight = flight, self.flights[url] === flight else { return }
        let status = response?.statusCode ?? 200
        if status == 304, let rev = flight.revalidating {
          self.diskCache.refreshMetadata(url, existing: rev, response: response)
          flight.fromDisk = true
          flight.statusError = nil
          flight.data = rev.data
          self.decodeNext(url, flight)
          return
        }
        flight.response = response
        flight.statusError =
          (200..<300).contains(status) ? nil : NSError(domain: "image HTTP \(status)", code: status)
        guard error == nil, let data = data else {
          self.flights.removeValue(forKey: url)
          flight.demands.values.forEach {
            $0.done(
              .failure(
                error ?? flight.statusError ?? NSError(domain: "image has no bytes", code: 1)))
          }
          return
        }
        flight.data = data
        self.decodeNext(url, flight)
      }
    }
    task.resume()
    return ticket
  }
  private func revalidateBackground(_ url: URL, existing: ImageDiskCache.CachedEntry) {
    let task = session.dataTask(with: ImageDiskCache.makeRequest(url, revalidating: existing))
    task.priority = ImagePriority.prefetch.taskPriority
    delegate.register(task) { [weak self] data, response, error in
      guard let self, error == nil, let http = response else { return }
      if http.statusCode == 304 {
        self.diskCache.refreshMetadata(url, existing: existing, response: http)
      } else if (200..<300).contains(http.statusCode), let data, !data.isEmpty {
        self.scheduler.enqueue(priority: .prefetch) {
          if (try? Self.decode(data, pixels: CGSize(width: 64, height: 64), fit: 2, scale: 1))
            != nil
          {
            self.diskCache.store(url, response: http, data: data)
          }
        }
      }
    }
    task.resume()
  }
  // One decode per key at a time: picks the highest-priority pending demand first (`LLP 1240.003` D1).
  private func decodeNext(_ url: URL, _ flight: Flight) {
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
            self.remember(loaded, key)
            // Further URLs use normal HTTP freshness after decoded eviction.
            if statusError == nil, (self.delivered?.count ?? 0) < 1024 {
              self.rememberDelivery(url)
            }
          }
          for ticket in tickets { flight.demands.removeValue(forKey: ticket)?.done(accepted) }
        }
        self.decodeNext(url, flight)
      }
    }
    #if DEVELOPMENT
      decodes += 1
    #endif
    scheduler.enqueue(priority: priority, work: work)
  }
  func cancel(_ url: URL, _ ticket: UUID) {
    dispatchPrecondition(condition: .onQueue(.main))
    guard let flight = flights[url], flight.demands.removeValue(forKey: ticket) != nil else {
      return
    }
    if !flight.demands.isEmpty {
      flight.task?.priority = flight.effectivePriority.taskPriority
      return
    }
    guard !flight.cancellationPosted else { return }
    flight.cancellationPosted = true
    DispatchQueue.main.async { [weak self, weak flight] in
      guard let self, let flight, self.flights[url] === flight else { return }
      flight.cancellationPosted = false
      if flight.demands.isEmpty {
        flight.task?.cancel()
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
