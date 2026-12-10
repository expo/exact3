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
    let priority: ImagePriority
    let seq: UInt64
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

extension ImageLoader {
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
    flight.task?.priority = flight.effectivePriority.taskPriority
  }
}
