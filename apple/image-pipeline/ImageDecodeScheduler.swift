import CoreGraphics
import Dispatch
import Foundation

/// Session-owned `URLSessionDataDelegate` enforcing unified fail-closed redirect refusal
/// (`LLP 1172.000` E18) and a streaming 16 MiB body ceiling (`E15`) for Apple images (`LLP 1240.003` D1).
final class ImageSessionDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
  private let lock = NSLock()
  private var buffers: [Int: Data] = [:]
  private var responses: [Int: HTTPURLResponse] = [:]
  private var refusals: [Int: Error] = [:]
  private var handlers: [Int: (Data?, HTTPURLResponse?, Error?) -> Void] = [:]
  private let maxBytes: Int

  init(maxBytes: Int = 16 * 1024 * 1024) {
    self.maxBytes = maxBytes
  }

  func register(
    _ task: URLSessionDataTask, done: @escaping (Data?, HTTPURLResponse?, Error?) -> Void
  ) {
    lock.lock()
    handlers[task.taskIdentifier] = done
    buffers[task.taskIdentifier] = Data()
    lock.unlock()
  }

  func urlSession(
    _ session: URLSession, task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
    completionHandler: @escaping (URLRequest?) -> Void
  ) {
    lock.lock()
    refusals[task.taskIdentifier] = NSError(
      domain: "redirect-admission: image redirect refused", code: response.statusCode)
    lock.unlock()
    completionHandler(nil)
  }

  func urlSession(
    _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
  ) {
    lock.lock()
    responses[dataTask.taskIdentifier] = response as? HTTPURLResponse
    lock.unlock()
    completionHandler(.allow)
  }

  func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
    let id = dataTask.taskIdentifier
    lock.lock()
    if refusals[id] != nil {
      lock.unlock()
      return
    }
    let next = (buffers[id]?.count ?? 0) + data.count
    if next > maxBytes {
      refusals[id] = NSError(
        domain: "body-ceiling: image response \(next) exceeds \(maxBytes)", code: 413)
      buffers.removeValue(forKey: id)
      lock.unlock()
      dataTask.cancel()
      return
    }
    buffers[id, default: Data()].append(data)
    lock.unlock()
  }

  func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
    let id = task.taskIdentifier
    lock.lock()
    let done = handlers.removeValue(forKey: id)
    let buf = buffers.removeValue(forKey: id)
    let resp = responses.removeValue(forKey: id)
    let refusal = refusals.removeValue(forKey: id)
    lock.unlock()
    done?(refusal == nil && error == nil ? buf : nil, resp, refusal ?? error)
  }
}

/// Viewport priority ranking for image fetches and decodes (`LLP 1240.003` D1).
enum ImagePriority: Int, Comparable {
  case prefetch = 0
  case behind = 1
  case lookahead = 2
  case visible = 3

  static func < (lhs: ImagePriority, rhs: ImagePriority) -> Bool {
    lhs.rawValue < rhs.rawValue
  }

  var taskPriority: Float {
    switch self {
    case .visible: return 0.85
    case .lookahead: return 0.55
    case .behind: return 0.25
    case .prefetch: return 0.10
    }
  }
}

/// Session-owned bounded concurrent priority decode scheduler (`LLP 1240.003` D1, `P12`).
/// Replaces a single serial decode queue with `maxConcurrent` parallel workers while ranking
/// queued jobs by viewport priority (LIFO within equal priority) and skipping cancelled jobs.
final class ImageDecodeScheduler: @unchecked Sendable {
  private struct Job {
    let id: UUID
    var priority: ImagePriority
    var seq: UInt64
    let isCancelled: () -> Bool
    let run: () -> Void
  }

  private let lock = NSLock()
  private let queue = DispatchQueue(
    label: "exact.image.decode", qos: .userInitiated, attributes: .concurrent)
  private var pending: [Job] = []
  private var active = 0
  private var seq: UInt64 = 0
  private(set) var maxConcurrent: Int

  init(maxConcurrent: Int? = nil) {
    let cores = max(2, ProcessInfo.processInfo.activeProcessorCount)
    let defaultCap = min(4, max(2, cores / 2))
    self.maxConcurrent = max(1, maxConcurrent ?? defaultCap)
  }

  func setMaxConcurrent(_ limit: Int) {
    lock.lock()
    maxConcurrent = max(1, limit)
    lock.unlock()
    drain()
  }

  @discardableResult
  func enqueue(
    priority: ImagePriority,
    isCancelled: @escaping () -> Bool = { false },
    work: @escaping () -> Void
  ) -> UUID {
    let id = UUID()
    lock.lock()
    seq &+= 1
    let job = Job(id: id, priority: priority, seq: seq, isCancelled: isCancelled, run: work)
    pending.append(job)
    lock.unlock()
    drain()
    return id
  }

  func cancel(_ id: UUID) {
    lock.lock()
    pending.removeAll { $0.id == id }
    lock.unlock()
  }

  func updatePriority(_ id: UUID, to priority: ImagePriority) {
    lock.lock()
    if let idx = pending.firstIndex(where: { $0.id == id }) {
      pending[idx].priority = priority
      seq &+= 1
      pending[idx].seq = seq
    }
    lock.unlock()
  }

  private func drain() {
    while true {
      lock.lock()
      guard active < maxConcurrent else {
        lock.unlock()
        return
      }
      var bestIdx: Int?
      for i in pending.indices {
        if pending[i].isCancelled() { continue }
        if let cur = bestIdx {
          let a = pending[i]
          let b = pending[cur]
          if a.priority > b.priority || (a.priority == b.priority && a.seq > b.seq) {
            bestIdx = i
          }
        } else {
          bestIdx = i
        }
      }
      // Drop any cancelled jobs encountered when nothing live remains.
      guard let idx = bestIdx else {
        pending.removeAll { $0.isCancelled() }
        lock.unlock()
        return
      }
      let job = pending.remove(at: idx)
      active += 1
      lock.unlock()

      queue.async { [weak self] in
        if !job.isCancelled() {
          job.run()
        }
        guard let self else { return }
        self.lock.lock()
        self.active -= 1
        self.lock.unlock()
        self.drain()
      }
    }
  }
}

/// Pure viewport priority classifier shared by mount and scroll rebalancing (`LLP 1240.005` D2).
func classifyImagePriority(frame: CGRect, contentRect: CGRect, inWindow: Bool) -> ImagePriority {
  guard inWindow else { return .behind }
  if contentRect.insetBy(dx: -40, dy: -40).intersects(frame) { return .visible }
  if contentRect.insetBy(dx: -300, dy: -600).intersects(frame) { return .lookahead }
  return .behind
}

/// Bounded per-session remote image failure backoff (`LLP 1240.005` D2, `P11`, `P12`, `P13`).
/// Records only actual load failures (never cancellations, decoded `status-image` non-2xx replies,
/// or HTTP 200 corrupt-decode replies).
struct ImageFailureBackoff {
  private struct Entry {
    var attempts: Int
    var retryAfter: Double
  }

  private var entries: [URL: Entry] = [:]
  private let cap = 512

  func remainingSeconds(for url: URL, now: Double) -> Double? {
    guard let entry = entries[url] else { return nil }
    let left = entry.retryAfter - now
    return left > 0 ? left : nil
  }

  mutating func recordFailure(for url: URL, statusCode: Int?, now: Double) {
    if entries.count >= cap, entries[url] == nil {
      entries = entries.filter { $0.value.retryAfter > now }
      if entries.count >= cap,
        let oldest = entries.min(by: { $0.value.retryAfter < $1.value.retryAfter })?.key
      {
        entries.removeValue(forKey: oldest)
      }
    }
    let nextAttempts = (entries[url]?.attempts ?? 0) + 1
    let delay: Double
    if statusCode == 404 || statusCode == 410 {
      delay = 30.0
    } else {
      let shift = min(nextAttempts - 1, 4)
      delay = min(30.0, Double(2 << shift))
    }
    entries[url] = Entry(attempts: nextAttempts, retryAfter: now + delay)
  }

  mutating func clear(_ url: URL) {
    entries.removeValue(forKey: url)
  }

  mutating func clearAll() {
    entries.removeAll()
  }
}

extension ImageLoader.Flight {
  func isCancelled() -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return cancelled
  }

  func setEffectivePriority(_ priority: ImagePriority) {
    lock.lock()
    trackedPriority = priority
    let t = task
    lock.unlock()
    t?.priority = priority.taskPriority
  }

  func currentRevalidating() -> ImageDiskCache.CachedEntry? {
    lock.lock()
    defer { lock.unlock() }
    return revalidating
  }

  func attachTaskIfLive(
    revalidating: ImageDiskCache.CachedEntry?,
    make: (ImagePriority) -> URLSessionDataTask
  ) -> URLSessionDataTask? {
    lock.lock()
    guard !cancelled else {
      lock.unlock()
      return nil
    }
    let t = make(trackedPriority)
    self.task = t
    self.revalidating = revalidating
    lock.unlock()
    return t
  }

  func cancelAndTakeTask() -> URLSessionDataTask? {
    lock.lock()
    cancelled = true
    let t = task
    task = nil
    lock.unlock()
    return t
  }
}

extension ImageLoader {
  /// Off-main disk lookup and deadlock-free off-main cache-miss dispatch (`LLP 1240.005` D1).
  func startLookupAndFetch(_ url: URL, _ flight: Flight, inSession: Bool) {
    diskCache.lookupAsync(url) { [weak self, weak flight] disk in
      guard let self, let flight else { return }
      if flight.isCancelled() { return }
      var revalidating: ImageDiskCache.CachedEntry?
      if let disk {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        switch self.diskCache.freshness(disk.meta, nowWallMs: nowMs, inSessionDelivered: inSession)
        {
        case .fresh:
          DispatchQueue.main.async {
            guard self.flights[url] === flight, !flight.demands.isEmpty else { return }
            flight.fromDisk = true
            flight.data = disk.data
            self.decodeNext(url, flight)
          }
          return
        case .staleWhileRevalidate:
          DispatchQueue.main.async {
            guard self.flights[url] === flight, !flight.demands.isEmpty else { return }
            flight.fromDisk = true
            flight.data = disk.data
            self.decodeNext(url, flight)
            self.revalidateBackground(url, existing: disk)
          }
          return
        case .revalidate:
          revalidating = disk
        case .expired:
          break
        }
      }
      // Dispatch cache-miss task directly off-main under `flight.lock` so callers that block
      // the main thread waiting for initial HTTP arrival (`ImageReuse.sameTurn`) never deadlock.
      guard
        let task = flight.attachTaskIfLive(
          revalidating: revalidating,
          make: { prio in
            let t = self.session.dataTask(
              with: ImageDiskCache.makeRequest(url, revalidating: revalidating))
            t.priority = prio.taskPriority
            return t
          })
      else { return }
      self.recordNetworkRequest(url)
      self.delegate.register(task) { [weak self, weak flight] data, response, error in
        DispatchQueue.main.async {
          guard let self, let flight, self.flights[url] === flight else { return }
          self.finishFetch(url, flight, data: data, response: response, error: error)
        }
      }
      task.resume()
    }
  }

  func finishFetch(
    _ url: URL, _ flight: Flight, data: Data?, response: HTTPURLResponse?, error: Error?
  ) {
    let status = response?.statusCode ?? 200
    if status == 304, let rev = flight.currentRevalidating() {
      self.diskCache.refreshMetadata(url, existing: rev, response: response)
      self.failureBackoff.clear(url)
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
      let isCancelled =
        (error as? URLError)?.code == .cancelled
        || (error as NSError?)?.code == NSURLErrorCancelled
      if self.backoffEnabled && !isCancelled {
        self.failureBackoff.recordFailure(
          for: url, statusCode: response?.statusCode, now: ProcessInfo.processInfo.systemUptime)
      }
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

  func clearFailureBackoff() {
    dispatchPrecondition(condition: .onQueue(.main))
    failureBackoff.clearAll()
  }

  func prefetch(_ urls: [URL], priority: ImagePriority = .prefetch) {
    dispatchPrecondition(condition: .onQueue(.main))
    let now = ProcessInfo.processInfo.systemUptime
    for url in urls {
      if flights[url] != nil || prefetching.contains(url) { continue }
      if backoffEnabled, failureBackoff.remainingSeconds(for: url, now: now) != nil { continue }
      prefetching.insert(url)
      diskCache.lookupAsync(url) { [weak self] existing in
        guard let self else { return }
        var revalidating: ImageDiskCache.CachedEntry?
        if let existing {
          let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
          switch self.diskCache.freshness(
            existing.meta, nowWallMs: nowMs, inSessionDelivered: false)
          {
          case .fresh:
            DispatchQueue.main.async { self.prefetching.remove(url) }
            return
          case .staleWhileRevalidate, .revalidate:
            revalidating = existing
          case .expired:
            break
          }
        }
        let task = self.session.dataTask(
          with: ImageDiskCache.makeRequest(url, revalidating: revalidating))
        task.priority = priority.taskPriority
        self.delegate.register(task) { [weak self] data, response, error in
          guard let self else { return }
          defer { DispatchQueue.main.async { self.prefetching.remove(url) } }
          guard error == nil, let http = response else { return }
          if http.statusCode == 304, let rev = revalidating {
            self.diskCache.refreshMetadata(url, existing: rev, response: http)
            return
          }
          guard let data, !data.isEmpty, (200..<300).contains(http.statusCode) else { return }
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
  }

  func revalidateBackground(_ url: URL, existing: ImageDiskCache.CachedEntry) {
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

  func updatePriority(_ url: URL, _ ticket: UUID, to priority: ImagePriority) {
    dispatchPrecondition(condition: .onQueue(.main))
    guard let flight = flights[url], let demand = flight.demands[ticket],
      demand.priority != priority
    else { return }
    flight.demands[ticket] = Demand(
      pixels: demand.pixels, fit: demand.fit, scale: demand.scale, priority: priority,
      done: demand.done)
    let nextPriority = flight.effectivePriority
    flight.setEffectivePriority(nextPriority)
    if let jobId = flight.decodeJobId {
      scheduler.updatePriority(jobId, to: nextPriority)
    }
  }
}
