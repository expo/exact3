import CoreFoundation
import CryptoKit
import Dispatch
import Foundation

private func carrierText(_ get: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var n = 0
  guard let p = get(&n) else {
    fatalError("transport boundary returned no bytes; inspect the session")
  }
  return String(decoding: UnsafeBufferPointer(start: p, count: n), as: UTF8.self)
}
#if !CARRIER_CHECK && !DEVELOPMENT
  private struct PreloadKey: Hashable {
    let method: String
    let url: String
    let headers: [String]
    let body: Data
  }
  private final class PreloadEntry {
    var task: URLSessionDataTask?
    var done = false
    var response: HTTPURLResponse?
    var body = Data()
    var message: String?
    var kind: UInt32 = 0
  }
  private final class CollectedLaunchRequests {
    var items: [(String, String, [(String, String)], Data)] = []
  }
#endif
public final class URLCarrier: NSObject, URLSessionDataDelegate, @unchecked Sendable {
  private var engine: UnsafeMutableRawPointer?, changed: (() -> Void)?
  let queue: DispatchQueue
  private let wire = DispatchQueue(label: "Exact URLSession")
  private let admission = NSLock()
  private var live: Set<UInt64> = []
  let turn = DispatchSpecificKey<Bool>()
  private var client: URLSession!, observer: CFRunLoopObserver?
  private var closed = false
  private var tasks: [UInt64: URLSessionDataTask] = [:]
  private var requests: [Int: UnsafeMutableRawPointer] = [:]
  private var bodies: [Int: Data] = [:], responses: [Int: HTTPURLResponse] = [:],
    refusals: [Int: String] = [:]
  #if !CARRIER_CHECK && !DEVELOPMENT
    private var preloadsByKey: [PreloadKey: PreloadEntry] = [:]
    private var preloadsByTask: [Int: PreloadEntry] = [:]
  #endif
  #if CARRIER_CHECK || DEVELOPMENT
    public var origin = ""
    public var didPump: ((Bool, Double) -> Void)?, didDeliver: (() -> Void)?
    public var didWait: ((Double) -> Void)?, didStart: ((Double) -> Void)?
    public var seed = "", released: [[String: Any]] = [], cancelled: [UInt64] = [],
      deliveries: [String] = [], answers: [String] = [], violations: [String] = []
    public var waiter: (() -> Void)?, delivered = 0, waited = 0
  #endif
  public init(queue: DispatchQueue) {
    self.queue = queue
    super.init()
    queue.setSpecific(key: turn, value: true)
    wire.async { [self] in
      let configuration = URLSessionConfiguration.ephemeral
      configuration.urlCache = nil
      configuration.httpCookieStorage = nil
      configuration.urlCredentialStorage = nil
      configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
      configuration.timeoutIntervalForRequest = 30
      configuration.timeoutIntervalForResource = 120
      let delegates = OperationQueue()
      delegates.maxConcurrentOperationCount = 1
      delegates.underlyingQueue = wire
      client = URLSession(configuration: configuration, delegate: self, delegateQueue: delegates)
    }
  }
  #if CARRIER_CHECK || DEVELOPMENT
    public convenience init(
      session: UnsafeMutableRawPointer, queue: DispatchQueue, changed: @escaping () -> Void
    ) {
      self.init(queue: queue)
      attach(session: session, changed: changed)
    }
  #endif
  public func attach(session: UnsafeMutableRawPointer, changed: @escaping () -> Void) {
    precondition(engine == nil && !closed, "attach a fresh transport to one session")
    engine = session
    self.changed = changed
  }
  public func install() {
    observer = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 0
    ) { [weak self] _, _ in
      guard let self else { return }
      #if CARRIER_CHECK || DEVELOPMENT
        if let first = self.didWait {
          self.didWait = nil
          first(Date().timeIntervalSince1970)
        }
      #endif
      self.pump()
    }
    CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
  }
  public func close() {
    guard !closed else { return }
    admission.withLock { live.removeAll() }
    closed = true
    if let observer = observer { CFRunLoopObserverInvalidate(observer) }
    observer = nil
    wire.async { [self] in
      #if !CARRIER_CHECK && !DEVELOPMENT
        preloadsByKey.removeAll()
        preloadsByTask.removeAll()
      #endif
      client.invalidateAndCancel()
      client = nil
    }
  }
  #if !CARRIER_CHECK && !DEVELOPMENT
    public func preload(planURL: URL?, location: String) {
      guard let planURL else { return }
      wire.async { [self] in
        guard !closed, let data = try? Data(contentsOf: planURL), !data.isEmpty else {
          return
        }
        preloadPlanData(data, location: location)
      }
    }
    public func preload(planData: Data, location: String) {
      guard !planData.isEmpty else { return }
      wire.async { [self] in
        guard !closed else { return }
        preloadPlanData(planData, location: location)
      }
    }
    /// Fire pre-URL, guard-safe requests directly from baked `launch.exls` bytes (`LLP 1240.002` D3).
    /// When `planURL` is supplied, verifies the 8-byte SHA-256 plan digest prefix fail-closed.
    public func preload(exlsURL: URL?, planURL: URL? = nil) {
      guard let exlsURL else { return }
      wire.async { [self] in
        guard !closed, let client, let data = try? Data(contentsOf: exlsURL) else { return }
        let planBytes = planURL.flatMap { try? Data(contentsOf: $0) }
        guard let rows = Self.decodeExls(data, planData: planBytes) else { return }
        for (method, address, hdrs, reqBody) in rows {
          startPreload(
            client: client, method: method, address: address, hdrs: hdrs, reqBody: reqBody)
        }
      }
    }
    private func preloadPlanData(_ data: Data, location: String) {
      guard !closed, let client else { return }
      let collected = CollectedLaunchRequests()
      let loc = Array(location.utf8)
      data.withUnsafeBytes { rawPlan in
        loc.withUnsafeBufferPointer { rawLoc in
          exact_carrier_launch_requests(
            rawPlan.bindMemory(to: UInt8.self).baseAddress, data.count, rawLoc.baseAddress,
            rawLoc.count, Unmanaged.passUnretained(collected).toOpaque()
          ) { ctx, m, mLen, u, uLen, h, hLen, b, bLen in
            guard let ctx, let m, let u else { return }
            let method = String(
              decoding: UnsafeBufferPointer(start: m, count: mLen), as: UTF8.self)
            let url = String(decoding: UnsafeBufferPointer(start: u, count: uLen), as: UTF8.self)
            var pairs: [(String, String)] = []
            if let h, hLen > 0 {
              let parts = UnsafeBufferPointer(start: h, count: hLen).split(
                separator: 0, omittingEmptySubsequences: false)
              var i = 0
              while i + 1 < parts.count {
                let k = String(decoding: parts[i], as: UTF8.self)
                let v = String(decoding: parts[i + 1], as: UTF8.self)
                if !k.isEmpty { pairs.append((k, v)) }
                i += 2
              }
            }
            let body = (b != nil && bLen > 0) ? Data(bytes: b!, count: bLen) : Data()
            Unmanaged<CollectedLaunchRequests>.fromOpaque(ctx).takeUnretainedValue().items.append(
              (method, url, pairs, body))
          }
        }
      }
      for (method, address, hdrs, reqBody) in collected.items {
        startPreload(client: client, method: method, address: address, hdrs: hdrs, reqBody: reqBody)
      }
    }
    private func startPreload(
      client: URLSession,
      method: String,
      address: String,
      hdrs: [(String, String)],
      reqBody: Data
    ) {
      guard let url = URL(string: address),
        ["https", "http"].contains(url.scheme?.lowercased() ?? "")
      else { return }
      let key = PreloadKey(
        method: method,
        url: address,
        headers: hdrs.compactMap {
          let lower = $0.0.lowercased()
          return (lower == "if-none-match" || lower == "if-modified-since")
            ? nil : "\(lower):\($0.1)"
        }.sorted(),
        body: reqBody)
      guard preloadsByKey[key] == nil else { return }
      var req = URLRequest(url: url)
      req.httpMethod = method
      for (k, v) in hdrs { req.addValue(v, forHTTPHeaderField: k) }
      if !reqBody.isEmpty { req.httpBody = reqBody }
      let task = client.dataTask(with: req)
      task.priority = 0.7
      let entry = PreloadEntry()
      entry.task = task
      preloadsByKey[key] = entry
      preloadsByTask[task.taskIdentifier] = entry
      bodies[task.taskIdentifier] = Data()
      task.resume()
      wire.asyncAfter(deadline: .now() + .seconds(10)) { [weak self, weak entry] in
        guard let self, let entry, self.preloadsByKey[key] === entry else { return }
        self.preloadsByKey.removeValue(forKey: key)
        if let t = entry.task {
          self.preloadsByTask.removeValue(forKey: t.taskIdentifier)
          self.bodies.removeValue(forKey: t.taskIdentifier)
          self.responses.removeValue(forKey: t.taskIdentifier)
          self.refusals.removeValue(forKey: t.taskIdentifier)
          t.cancel()
          entry.task = nil
        }
      }
    }
    private static func isAllowedExlsURL(
      _ raw: String,
      allowArbitraryLoads: Bool
    ) -> Bool {
      guard !raw.isEmpty,
        !raw.utf8.contains(where: { $0 < 0x21 || $0 == 0x7F || $0 == 0x5C }),
        let components = URLComponents(string: raw),
        let scheme = components.scheme?.lowercased(),
        scheme == "https" || scheme == "http",
        components.user == nil,
        components.password == nil,
        let host = components.host,
        !host.isEmpty
      else { return false }
      guard raw.lowercased().hasPrefix("\(scheme)://") else { return false }
      let afterScheme = raw.dropFirst(scheme.count + 3)
      let authority = afterScheme.prefix { $0 != "/" && $0 != "?" && $0 != "#" }
      guard !authority.isEmpty, !authority.contains("@") else { return false }
      if authority.hasPrefix("[") {
        guard let close = authority.firstIndex(of: "]") else { return false }
        let afterBracket = authority[authority.index(after: close)...]
        if !afterBracket.isEmpty {
          guard afterBracket.hasPrefix(":") else { return false }
          let portStr = afterBracket.dropFirst()
          guard !portStr.isEmpty, portStr.allSatisfy({ $0 >= "0" && $0 <= "9" }),
            let port = Int(portStr), (0...65535).contains(port)
          else { return false }
        }
      } else {
        guard !authority.contains("["), !authority.contains("]") else { return false }
        if let colon = authority.firstIndex(of: ":") {
          let portStr = authority[authority.index(after: colon)...]
          guard !portStr.isEmpty, portStr.allSatisfy({ $0 >= "0" && $0 <= "9" }),
            let port = Int(portStr), (0...65535).contains(port)
          else { return false }
        }
      }
      if scheme == "https" { return true }
      if allowArbitraryLoads { return true }
      // Foundation can retain the brackets around an IPv6 literal
      if host == "[::1]" { return true }
      var normalized = host.lowercased()
      while normalized.last == "." { normalized.removeLast() }
      return normalized == "localhost" || normalized == "127.0.0.1" || normalized == "::1"
    }
    private static func decodeExls(
      _ data: Data, planData: Data? = nil
    ) -> [(String, String, [(String, String)], Data)]? {
      guard data.count >= 17, data.count <= 65_536,
        data[0] == 0x45, data[1] == 0x58, data[2] == 0x4C, data[3] == 0x53
      else { return nil }
      let ver = UInt16(data[4]) | (UInt16(data[5]) << 8)
      let flags = UInt16(data[6]) | (UInt16(data[7]) << 8)
      guard ver == 1, (flags & ~3) == 0 else { return nil }
      if let planData {
        let digest = Array(SHA256.hash(data: planData).prefix(8))
        guard Array(data[8..<16]) == digest else { return nil }
      }
      let count = Int(data[16])
      guard count <= 8 else { return nil }
      var pos = 17
      func readStr() -> String? {
        guard pos + 2 <= data.count else { return nil }
        let len = Int(data[pos]) | (Int(data[pos + 1]) << 8)
        pos += 2
        guard pos + len <= data.count else { return nil }
        let s = String(data: data[pos..<(pos + len)], encoding: .utf8)
        pos += len
        return s
      }
      let allowArbitraryLoads =
        (Bundle.main.object(forInfoDictionaryKey: "NSAppTransportSecurity") as? [String: Any])?[
          "NSAllowsArbitraryLoads"] as? Bool == true
      var rows: [(String, String, [(String, String)], Data)] = []
      for _ in 0..<count {
        guard let method = readStr(), method == "GET" || method == "POST",
          let url = readStr(),
          Self.isAllowedExlsURL(url, allowArbitraryLoads: allowArbitraryLoads),
          pos < data.count
        else { return nil }
        let hcount = Int(data[pos])
        pos += 1
        guard hcount <= 16 else { return nil }
        var hdrs: [(String, String)] = []
        for _ in 0..<hcount {
          guard let k = readStr(), let v = readStr(), !k.isEmpty,
            !v.contains("\r"), !v.contains("\n"), !v.contains("\0")
          else { return nil }
          hdrs.append((k, v))
        }
        guard pos + 4 <= data.count else { return nil }
        let blen =
          Int(data[pos]) | (Int(data[pos + 1]) << 8) | (Int(data[pos + 2]) << 16)
          | (Int(data[pos + 3]) << 24)
        pos += 4
        guard blen <= 32_768, pos + blen <= data.count else { return nil }
        let body = blen > 0 ? Data(data[pos..<(pos + blen)]) : Data()
        pos += blen
        rows.append((method, url, hdrs, body))
      }
      return pos == data.count ? rows : nil
    }
  #endif
  #if !CARRIER_CHECK
    public func openKept(location: String, kept: Data) -> Bool {
      guard !closed, let engine else { return false }
      let bytes = Array(location.utf8)
      return bytes.withUnsafeBufferPointer { u in
        kept.withUnsafeBytes { k in
          exact_carrier_open_kept(
            engine, u.baseAddress, u.count, k.bindMemory(to: UInt8.self).baseAddress, k.count)
        }
      }
    }
    public func takeKept() -> Data? {
      guard !closed, let engine else { return nil }
      var count = 0
      guard let raw = exact_carrier_take_kept(engine, &count), count > 0 else { return nil }
      let data = Data(bytes: raw, count: count)
      exact_carrier_free_bytes(UnsafeMutablePointer(mutating: raw), count)
      return data
    }
  #endif
  public func pump() {
    guard !closed, let engine else { return }
    #if CARRIER_CHECK || DEVELOPMENT
      let before = didPump.map { _ in (released.count, Date().timeIntervalSince1970) }
    #endif
    exact_carrier_poll(
      engine, Unmanaged.passUnretained(self).toOpaque(),
      { ctx, request in
        Unmanaged<URLCarrier>.fromOpaque(ctx!).takeUnretainedValue().start(request!)
      },
      { ctx, ticket in
        let c = Unmanaged<URLCarrier>.fromOpaque(ctx!).takeUnretainedValue()
        #if CARRIER_CHECK || DEVELOPMENT
          c.cancelled.append(ticket)
          if c.seed == "no-cancel" { return }
        #endif
        _ = c.retire(ticket)
        c.wire.async { c.tasks.removeValue(forKey: ticket)?.cancel() }
      })
    #if CARRIER_CHECK || DEVELOPMENT
      if let before, let first = didPump {
        didPump = nil
        first(released.count > before.0, before.1)
      }
    #endif
  }
  private func retire(_ ticket: UInt64) -> Bool {
    admission.withLock { live.remove(ticket) != nil }
  }
  private func start(_ raw: UnsafeMutableRawPointer) {
    let ticket = exact_carrier_ticket(raw)
    _ = admission.withLock { live.insert(ticket) }
    #if CARRIER_CHECK || DEVELOPMENT
      var debugCount = 0
      let p = exact_carrier_request_debug(raw, &debugCount)!
      released.append(
        try! JSONSerialization.jsonObject(with: Data(bytes: p, count: debugCount)) as! [String: Any]
      )
      exact_carrier_debug_free(UnsafeMutablePointer(mutating: p), debugCount)
      let overrideOrigin = origin
      let started = didStart
    #else
      let overrideOrigin = ""
    #endif
    wire.async { [self] in
      let sent = send(raw, ticket: ticket, overrideOrigin: overrideOrigin)
      #if CARRIER_CHECK || DEVELOPMENT
        if sent, let started {
          let time = Date().timeIntervalSince1970
          queue.async { started(time) }
        }
      #endif
    }
  }
  private func send(_ raw: UnsafeMutableRawPointer, ticket: UInt64, overrideOrigin: String) -> Bool
  {
    var address = carrierText { exact_carrier_url(raw, $0) }
    #if CARRIER_CHECK || DEVELOPMENT
      if !overrideOrigin.isEmpty {
        address = address.replacingOccurrences(of: "https://notes.example", with: overrideOrigin)
        address = address.replacingOccurrences(of: "https://shop.example", with: overrideOrigin)
      }
    #endif
    guard let url = URL(string: address),
      ["https", "http"].contains(url.scheme?.lowercased() ?? "")
    else {
      queue.async { [self] in
        defer { exact_carrier_release(raw) }
        guard !closed else { return }
        let live = retire(ticket)
        #if CARRIER_CHECK || DEVELOPMENT
          if !live && seed != "late" { return }
        #else
          guard live else { return }
        #endif
        finish(raw, nil, Data(), "request-url: supply an absolute HTTP URL", 1)
        changed?()
      }
      return false
    }
    let method = carrierText { exact_carrier_method(raw, $0) }
    var hdrs: [(String, String)] = []
    for i in 0..<exact_carrier_header_count(raw) {
      hdrs.append(
        (
          carrierText { exact_carrier_header_name(raw, i, $0) },
          carrierText { exact_carrier_header_value(raw, i, $0) }
        ))
    }
    var n = 0
    let bytes = exact_carrier_request_body(raw, &n)
    let bodyData = (bytes != nil && n > 0) ? Data(bytes: bytes!, count: n) : Data()
    #if !CARRIER_CHECK && !DEVELOPMENT
      if method == "GET" || method == "POST" {
        let key = PreloadKey(
          method: method,
          url: address,
          headers: hdrs.compactMap {
            let lower = $0.0.lowercased()
            return (lower == "if-none-match" || lower == "if-modified-since")
              ? nil : "\(lower):\($0.1)"
          }.sorted(),
          body: bodyData)
        if let entry = preloadsByKey.removeValue(forKey: key) {
          if entry.done {
            guard admission.withLock({ live.contains(ticket) }) else {
              exact_carrier_release(raw)
              return false
            }
            let (resp, body, msg, kind) = (entry.response, entry.body, entry.message, entry.kind)
            queue.async { [self] in
              defer { exact_carrier_release(raw) }
              guard !closed, retire(ticket) else { return }
              finish(raw, resp, body, msg, kind)
              changed?()
            }
            return true
          } else if let task = entry.task {
            preloadsByTask.removeValue(forKey: task.taskIdentifier)
            guard admission.withLock({ live.contains(ticket) }) else {
              task.cancel()
              bodies.removeValue(forKey: task.taskIdentifier)
              responses.removeValue(forKey: task.taskIdentifier)
              refusals.removeValue(forKey: task.taskIdentifier)
              exact_carrier_release(raw)
              return false
            }
            task.priority = 0.7
            tasks[ticket] = task
            requests[task.taskIdentifier] = raw
            return true
          }
        }
      }
    #endif
    var request = URLRequest(url: url)
    request.httpMethod = method
    for (k, v) in hdrs { request.addValue(v, forHTTPHeaderField: k) }
    if n > 0 { request.httpBody = Data(bytes: bytes!, count: n) }
    let task = client.dataTask(with: request)
    if (ticket & (UInt64(1) << 63)) != 0 {
      task.priority = 0.3
    } else if method == "GET" || method == "HEAD" {
      task.priority = 0.7
    } else {
      task.priority = 0.9
    }
    guard
      admission.withLock({
        guard live.contains(ticket) else { return false }
        task.resume()
        return true
      })
    else {
      task.cancel()
      exact_carrier_release(raw)
      return false
    }
    tasks[ticket] = task
    requests[task.taskIdentifier] = raw
    bodies[task.taskIdentifier] = Data()
    return true
  }
  public func urlSession(
    _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
  ) {
    responses[dataTask.taskIdentifier] = response as? HTTPURLResponse
    completionHandler(.allow)
  }
  public func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data)
  {
    let id = dataTask.taskIdentifier
    guard refusals[id] == nil else { return }
    let count = (bodies[id]?.count ?? 0) + data.count
    var bounded = count > exact_carrier_body_ceiling()
    #if CARRIER_CHECK || DEVELOPMENT
      if seed == "no-bound" { bounded = false }
    #endif
    if bounded {
      refusals[id] =
        "body-ceiling: \(count) bytes exceeds bound \(exact_carrier_body_ceiling()); reduce the reply or raise the loader body ceiling"
      dataTask.cancel()
      return
    }
    bodies[id, default: Data()].append(data)
  }
  public func urlSession(
    _ session: URLSession, task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
    completionHandler: @escaping (URLRequest?) -> Void
  ) {
    #if CARRIER_CHECK || DEVELOPMENT
      if seed == "redirect" {
        completionHandler(request)
        return
      }
    #endif
    refusals[task.taskIdentifier] =
      "redirect-admission: the engine must admit the next hop before a redirect; request the destination explicitly"
    completionHandler(nil)
  }
  public func urlSession(
    _ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?
  ) {
    let id = task.taskIdentifier
    guard let raw = requests.removeValue(forKey: id) else {
      #if !CARRIER_CHECK && !DEVELOPMENT
        if let entry = preloadsByTask.removeValue(forKey: id) {
          entry.task = nil
          entry.done = true
          entry.body = bodies.removeValue(forKey: id) ?? Data()
          entry.response = responses.removeValue(forKey: id)
          let refusal = refusals.removeValue(forKey: id)
          entry.message = refusal ?? error?.localizedDescription
          entry.kind = refusal != nil ? 1 : (error as NSError?)?.code == NSURLErrorTimedOut ? 2 : 0
        }
      #endif
      return
    }
    let ticket = exact_carrier_ticket(raw)
    tasks.removeValue(forKey: ticket)
    let body = bodies.removeValue(forKey: id) ?? Data()
    let response = responses.removeValue(forKey: id)
    let refusal = refusals.removeValue(forKey: id)
    let message = refusal ?? error?.localizedDescription
    let kind: UInt32 = refusal != nil ? 1 : (error as NSError?)?.code == NSURLErrorTimedOut ? 2 : 0
    let complete = { [self] in
      defer { exact_carrier_release(raw) }
      guard !closed else { return }
      let live = retire(ticket)
      #if CARRIER_CHECK || DEVELOPMENT
        if body.count > exact_carrier_body_ceiling() {
          violations.append("body-ceiling: excess retained")
        }
        if !live && seed != "late" { return }
      #else
        guard live else { return }
      #endif
      finish(raw, response, body, message, kind)
      changed?()
    }
    #if CARRIER_CHECK || DEVELOPMENT
      if seed == "off-turn" {
        complete()
        return
      }
    #endif
    queue.async(execute: complete)
  }
  private func finish(
    _ raw: UnsafeMutableRawPointer, _ response: HTTPURLResponse?, _ body: Data, _ message: String?,
    _ kind: UInt32
  ) {
    guard DispatchQueue.getSpecific(key: turn) == true else {
      fatalError("engine-turn: delegate completion must be posted")
    }
    let reply: UnsafeMutableRawPointer
    if let message = message {
      reply = message.withCString { exact_carrier_failure($0, kind)! }
    } else if let response = response {
      guard let status = UInt16(exactly: response.statusCode) else {
        reply = "invalid-status: HTTP status \(response.statusCode) out of range".withCString {
          exact_carrier_failure($0, 0)!
        }
        let verdict = carrierText { exact_carrier_deliver(engine!, raw, reply, $0) }
        #if CARRIER_CHECK || DEVELOPMENT
          if verdict == "Cancelled" { violations.append("retired request delivered") }
          answers.append("network")
          deliveries.append(verdict)
          delivered += 1
        #endif
        return
      }
      reply = exact_carrier_response(status)!
      for (name, value) in response.allHeaderFields {
        String(describing: name).withCString { n in
          String(describing: value).withCString { exact_carrier_header(reply, n, $0) }
        }
      }
      body.withUnsafeBytes {
        exact_carrier_body(reply, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
      }
    } else {
      reply = "response-missing: retry the request".withCString { exact_carrier_failure($0, 0)! }
    }
    let verdict = carrierText { exact_carrier_deliver(engine!, raw, reply, $0) }
    #if CARRIER_CHECK || DEVELOPMENT
      if verdict == "Cancelled" {
        violations.append("retired request delivered")
      }
      answers.append(
        message?.hasPrefix("body-ceiling") == true
          ? "body-ceiling"
          : message?.hasPrefix("redirect-admission") == true
            ? "redirect-admission" : message != nil ? "network" : "status-\(response!.statusCode)")
      if verdict == "Accepted" { didDeliver?() }
      deliveries.append(verdict)
      delivered += 1
      if seed == "twice" {
        let duplicate = exact_carrier_response(200)!
        deliveries.append(carrierText { exact_carrier_deliver(engine!, raw, duplicate, $0) })
      }
      if let waiter = waiter {
        self.waiter = nil
        waited = delivered
        waiter()
      }
    #else
      if verdict != "Accepted" { NSLog("Exact transport delivery: %@", verdict) }
    #endif
  }
  #if CARRIER_CHECK || DEVELOPMENT
    public func waitForDelivery(_ action: @escaping () -> Void) {
      if delivered > waited {
        waited = delivered
        action()
        return
      }
      waiter = action
      queue.asyncAfter(deadline: .now() + 10) { [weak self] in
        guard let self = self, let waiter = self.waiter else { return }
        self.waiter = nil
        self.violations.append("delivery timeout")
        waiter()
      }
    }
  #endif
}
