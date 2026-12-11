import AppKit
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import QuartzCore

/// Multi-session-safe persistent encoded image disk cache (`EXIC` v1, RFC 9111) + bounded
/// concurrent off-main `CGImageSource` decoder + native `SceneImageView` (`CALayer.contents`)
/// for macOS (`LLP 1240.003`, `LLP 1240.005`, `LLP 1252` Slice 1c).
///
/// Owns zero global state (`P12`) and installs zero per-node tracking areas (`D3.2`).
final class MacImageSessionDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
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

final class MacLoadedImage {
  let cgImage: CGImage
  let natural: CGSize
  let isTemplate: Bool
  let decodedOnMain: Bool

  init(cgImage: CGImage, natural: CGSize, isTemplate: Bool = false, decodedOnMain: Bool = false) {
    self.cgImage = cgImage
    self.natural = natural
    self.isTemplate = isTemplate
    self.decodedOnMain = decodedOnMain
  }

  var bytes: Int { cgImage.bytesPerRow * cgImage.height }
}

final class MacImageLoader {
  private final class Flight {
    let lock = NSLock()
    var task: URLSessionDataTask?
    var cancelled = false
    var decoding = false
    var data: Data?
    var pendingMeta: DiskMeta?
    var diskFile: URL?
    var waiters:
      [UUID: (
        pixels: CGSize, fit: UInt32, scale: CGFloat, done: (Result<MacLoadedImage, Error>) -> Void
      )] = [:]
  }

  private struct DiskMeta {
    let url: String
    let storedAtWallMs: Int64
    let maxAgeMs: Int64
    let noCache: Bool
    let mustRevalidate: Bool
    let immutable: Bool
  }

  private let session: URLSession
  private let delegate: MacImageSessionDelegate
  private let decodeQueue = DispatchQueue(
    label: "exact.macos.image.decode", qos: .userInitiated, attributes: .concurrent)
  private let diskQueue = DispatchQueue(label: "exact.macos.image.disk", qos: .utility)
  private let cacheDir: URL
  private let diskLimitBytes: Int64 = 128 * 1024 * 1024
  private var diskWriteCount = 0
  private var flights: [URL: Flight] = [:]
  private var decoded: [NSString: MacLoadedImage] = [:]
  private var decodedOrder: [NSString] = []
  private var decodedBytes = 0
  private let decodedLimit: Int
  var originOverride: String = ""

  init(decodedLimit: Int = 48 * 1024 * 1024) {
    self.decodedLimit = max(1, decodedLimit)
    let caches =
      FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
      ?? FileManager.default.temporaryDirectory
    let bundlePart = Self.sanitizeCachePart(Bundle.main.bundleIdentifier ?? "exact-macos")
    self.cacheDir =
      caches
      .appendingPathComponent("exact-macos-image-cache", isDirectory: true)
      .appendingPathComponent(bundlePart, isDirectory: true)
    let dir = self.cacheDir
    diskQueue.async {
      try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }
    let del = MacImageSessionDelegate(maxBytes: 16 * 1024 * 1024)
    self.delegate = del
    let cfg = URLSessionConfiguration.ephemeral
    cfg.urlCache = nil
    cfg.httpCookieStorage = nil
    cfg.urlCredentialStorage = nil
    cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
    cfg.timeoutIntervalForRequest = 20
    cfg.timeoutIntervalForResource = 60
    cfg.httpMaximumConnectionsPerHost = 12
    self.session = URLSession(configuration: cfg, delegate: del, delegateQueue: nil)
  }

  deinit {
    session.invalidateAndCancel()
  }

  private static func sanitizeCachePart(_ raw: String) -> String {
    let clean = raw.lowercased().filter {
      ($0 >= "a" && $0 <= "z") || ($0 >= "0" && $0 <= "9") || $0 == "." || $0 == "-" || $0 == "_"
    }
    return clean.isEmpty ? "exact-macos" : String(clean.prefix(64))
  }

  private func cacheKey(_ url: String, _ pixels: CGSize, _ fit: UInt32) -> NSString {
    let w = Int(ceil(pixels.width))
    let h = Int(ceil(pixels.height))
    return "\(url):\(w)x\(h):\(fit)" as NSString
  }

  private func remember(_ img: MacLoadedImage, _ key: NSString) {
    if let old = decoded.removeValue(forKey: key) {
      decodedBytes -= old.bytes
      decodedOrder.removeAll { $0 == key }
    }
    guard img.bytes <= decodedLimit else { return }
    while decodedBytes + img.bytes > decodedLimit, !decodedOrder.isEmpty {
      if let old = decoded.removeValue(forKey: decodedOrder.removeFirst()) {
        decodedBytes -= old.bytes
      }
    }
    decoded[key] = img
    decodedOrder.append(key)
    decodedBytes += img.bytes
  }

  private func diskFile(for url: URL) -> URL {
    let digest = SHA256.hash(data: Data(url.absoluteString.utf8))
    let hex = digest.map { String(format: "%02x", $0) }.joined()
    return cacheDir.appendingPathComponent("\(hex).exic")
  }

  private static func parseDiskMeta(
    url: String, response: HTTPURLResponse?, nowWallMs: Int64
  ) -> DiskMeta? {
    var noStore = false
    var noCache = false
    var mustRevalidate = false
    var immutable = false
    var maxAgeMs: Int64 = 0
    var ageMs: Int64 = 0
    if let fields = response?.allHeaderFields {
      for (rawK, rawV) in fields {
        let k = String(describing: rawK).lowercased()
        let v = String(describing: rawV)
        if k == "vary" {
          for tok in v.split(separator: ",") {
            let t = tok.trimmingCharacters(in: .whitespaces).lowercased()
            if t == "*" || t == "authorization" || t == "cookie" { return nil }
          }
        } else if k == "cache-control" {
          for part in v.split(separator: ",") {
            let d = part.trimmingCharacters(in: .whitespaces)
            let dl = d.lowercased()
            if dl == "no-store" {
              noStore = true
            } else if dl == "no-cache" {
              noCache = true
            } else if dl == "must-revalidate" {
              mustRevalidate = true
            } else if dl == "immutable" {
              immutable = true
            } else if let eq = d.firstIndex(of: "=") {
              let dk = d[..<eq].trimmingCharacters(in: .whitespaces).lowercased()
              let dv = d[d.index(after: eq)...].trimmingCharacters(
                in: CharacterSet.whitespaces.union(CharacterSet(charactersIn: "\"")))
              if dk == "no-cache" {
                noCache = true
              } else if dk == "max-age", let secs = UInt64(dv) {
                let (ms, ov) = secs.multipliedReportingOverflow(by: 1000)
                maxAgeMs = (ov || ms > UInt64(Int64.max)) ? Int64.max : Int64(ms)
              }
            }
          }
        } else if k == "age", let secs = UInt64(v.trimmingCharacters(in: .whitespaces)) {
          let (ms, ov) = secs.multipliedReportingOverflow(by: 1000)
          ageMs = (ov || ms > UInt64(Int64.max)) ? Int64.max : Int64(ms)
        }
      }
    }
    if noStore { return nil }
    let effectiveMaxAge = maxAgeMs > ageMs ? (maxAgeMs - ageMs) : 0
    if !immutable && (noCache || effectiveMaxAge <= 0) { return nil }
    return DiskMeta(
      url: url, storedAtWallMs: nowWallMs, maxAgeMs: effectiveMaxAge,
      noCache: noCache, mustRevalidate: mustRevalidate, immutable: immutable)
  }

  private static func encodeExic(meta: DiskMeta, body: Data) -> Data {
    let flags =
      "\(meta.mustRevalidate ? "1" : "0")\(meta.noCache ? "1" : "0")\(meta.immutable ? "1" : "0")"
    let metaStr = "\(meta.url)\n\(meta.storedAtWallMs)\n\(meta.maxAgeMs)\n\(flags)"
    let metaBytes = Data(metaStr.utf8)
    var out = Data(capacity: 10 + metaBytes.count + body.count)
    out.append(contentsOf: [0x45, 0x58, 0x49, 0x43])
    var ver: UInt16 = 1
    withUnsafeBytes(of: &ver) { out.append(contentsOf: $0) }
    var mlen = UInt32(metaBytes.count).littleEndian
    withUnsafeBytes(of: &mlen) { out.append(contentsOf: $0) }
    out.append(metaBytes)
    out.append(body)
    return out
  }

  private static func decodeFreshExic(_ raw: Data, expectedURL: String, nowWallMs: Int64) -> Data? {
    guard raw.count >= 10,
      raw[0] == 0x45, raw[1] == 0x58, raw[2] == 0x49, raw[3] == 0x43
    else { return nil }
    let ver = UInt16(raw[4]) | (UInt16(raw[5]) << 8)
    guard ver == 1 else { return nil }
    let metaLen =
      Int(raw[6]) | (Int(raw[7]) << 8) | (Int(raw[8]) << 16) | (Int(raw[9]) << 24)
    guard metaLen > 0, 10 + metaLen < raw.count else { return nil }
    guard let metaStr = String(data: raw.subdata(in: 10..<(10 + metaLen)), encoding: .utf8) else {
      return nil
    }
    let lines = metaStr.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    guard lines.count >= 4, lines[0] == expectedURL, lines[3].count >= 3,
      let storedAt = Int64(lines[1]), let maxAge = Int64(lines[2])
    else { return nil }
    let flags = Array(lines[3])
    let noCache = flags[1] == "1"
    let immutable = flags[2] == "1"
    if !immutable {
      if noCache || maxAge <= 0 { return nil }
      let (delta, overflow) = nowWallMs.subtractingReportingOverflow(storedAt)
      if overflow || delta < 0 || delta >= maxAge { return nil }
    }
    return raw.subdata(in: (10 + metaLen)..<raw.count)
  }

  private func evictDiskCacheIfNeeded() {
    guard
      let urls = try? FileManager.default.contentsOfDirectory(
        at: cacheDir, includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey])
    else { return }
    var items: [(URL, Int64, Date)] = []
    var total: Int64 = 0
    for u in urls where u.pathExtension == "exic" {
      let rv = try? u.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
      let sz = max(0, Int64(rv?.fileSize ?? 0))
      let dt = rv?.contentModificationDate ?? .distantPast
      items.append((u, sz, dt))
      let (next, ov) = total.addingReportingOverflow(sz)
      total = ov ? Int64.max : next
    }
    guard total > diskLimitBytes else { return }
    let target = (diskLimitBytes / 5) * 4
    items.sort { $0.2 != $1.2 ? $0.2 < $1.2 : $0.0.lastPathComponent < $1.0.lastPathComponent }
    for (u, sz, _) in items {
      guard total > target else { break }
      if (try? FileManager.default.removeItem(at: u)) != nil {
        total = max(0, total - sz)
      }
    }
  }

  private func rewriteURL(_ url: URL) -> URL {
    guard !originOverride.isEmpty, let base = URL(string: originOverride),
      let comps = URLComponents(url: url, resolvingAgainstBaseURL: false)
    else { return url }
    var next = comps
    next.scheme = base.scheme
    next.host = base.host
    next.port = base.port
    return next.url ?? url
  }

  static func decodeCGImage(_ data: Data, pixels: CGSize, fit: UInt32, scale: CGFloat) throws
    -> MacLoadedImage
  {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil) else {
      throw NSError(domain: "image bytes cannot be parsed", code: 1)
    }
    let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any]
    let rawW = (props?[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue ?? 0
    let rawH = (props?[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue ?? 0
    let orient = (props?[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
    let swapped = orient >= 5 && orient <= 8
    let natW = swapped ? rawH : rawW
    let natH = swapped ? rawW : rawH
    guard natW > 0, natH > 0 else {
      throw NSError(domain: "image has zero natural dimensions", code: 2)
    }
    let natural = CGSize(width: natW, height: natH)
    let cg: CGImage?
    if fit == 4 {
      // `object-fit: none` renders 1:1 unscaled CSS pixels; never thumbnail-downsample before
      // `.center` cropping (`Wave 6b Bug #3`).
      let fullOpts: [CFString: Any] = [
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceThumbnailMaxPixelSize: max(1, Int(ceil(max(natW, natH)))),
      ]
      cg =
        CGImageSourceCreateThumbnailAtIndex(src, 0, fullOpts as CFDictionary)
        ?? CGImageSourceCreateImageAtIndex(src, 0, nil)
    } else {
      let longest = max(1, Int(ceil(max(pixels.width, pixels.height))))
      let thumbOpts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: min(longest, Int(max(natW, natH))),
      ]
      cg =
        CGImageSourceCreateThumbnailAtIndex(src, 0, thumbOpts as CFDictionary)
        ?? CGImageSourceCreateImageAtIndex(src, 0, nil)
    }
    guard let cg else {
      throw NSError(domain: "image pixels cannot be decoded", code: 3)
    }
    return MacLoadedImage(
      cgImage: cg, natural: natural, isTemplate: false, decodedOnMain: Thread.isMainThread)
  }

  @discardableResult
  func loadRemote(
    _ rawURL: URL, pixels: CGSize, fit: UInt32, scale: CGFloat,
    done: @escaping (Result<MacLoadedImage, Error>) -> Void
  ) -> UUID {
    let url = rewriteURL(rawURL)
    let key = cacheKey(url.absoluteString, pixels, fit)
    let ticket = UUID()
    if let cached = decoded[key] {
      done(.success(cached))
      return ticket
    }
    if let existing = flights[url] {
      existing.lock.lock()
      existing.waiters[ticket] = (pixels, fit, scale, done)
      let readyData = existing.data
      existing.lock.unlock()
      if readyData != nil {
        decodeNextWaiterGroup(url: url, flight: existing)
      }
      return ticket
    }
    let flight = Flight()
    flight.waiters[ticket] = (pixels, fit, scale, done)
    flights[url] = flight
    let file = diskFile(for: url)
    diskQueue.async { [weak self, weak flight] in
      guard let self, let flight else { return }
      let nowWallMs = Int64(Date().timeIntervalSince1970 * 1000)
      if let raw = try? Data(contentsOf: file),
        let diskBytes = Self.decodeFreshExic(
          raw, expectedURL: url.absoluteString, nowWallMs: nowWallMs),
        !diskBytes.isEmpty
      {
        self.decodeAndFinish(url: url, flight: flight, data: diskBytes, fromDisk: true)
        return
      }
      var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
      req.setValue(
        "image/avif,image/webp,image/png,image/jpeg,*/*;q=0.8", forHTTPHeaderField: "Accept")
      let task = self.session.dataTask(with: req)
      flight.lock.lock()
      if flight.cancelled {
        flight.lock.unlock()
        return
      }
      flight.task = task
      flight.lock.unlock()
      self.delegate.register(task) { [weak self, weak flight] data, resp, err in
        guard let self, let flight else { return }
        let code = resp?.statusCode ?? 0
        if err == nil, let data, !data.isEmpty, (200..<300).contains(code) {
          // Defer EXIC disk persistence until `decodeCGImage` succeeds so corrupt HTTP 200 bytes
          // can never poison `ImageDiskCache` across relaunches (`LLP 1240.003`, `Wave 6b Bug #1`).
          let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
          if let meta = Self.parseDiskMeta(
            url: url.absoluteString, response: resp, nowWallMs: nowMs)
          {
            flight.lock.lock()
            flight.pendingMeta = meta
            flight.diskFile = file
            flight.lock.unlock()
          }
          self.decodeAndFinish(url: url, flight: flight, data: data, fromDisk: false)
        } else {
          let failure = err ?? NSError(domain: "image HTTP \(code)", code: code)
          DispatchQueue.main.async {
            if self.flights[url] === flight {
              self.flights.removeValue(forKey: url)
            }
            flight.lock.lock()
            let waiters = Array(flight.waiters.values)
            flight.waiters.removeAll()
            flight.lock.unlock()
            for w in waiters { w.done(.failure(failure)) }
          }
        }
      }
      task.resume()
    }
    return ticket
  }

  private func decodeAndFinish(url: URL, flight: Flight, data: Data, fromDisk _: Bool) {
    flight.lock.lock()
    flight.data = data
    flight.lock.unlock()
    DispatchQueue.main.async { [weak self, weak flight] in
      guard let self, let flight else { return }
      self.decodeNextWaiterGroup(url: url, flight: flight)
    }
  }

  private func decodeNextWaiterGroup(url: URL, flight: Flight) {
    guard flights[url] === flight else { return }
    flight.lock.lock()
    if flight.decoding {
      flight.lock.unlock()
      return
    }
    guard let data = flight.data else {
      flight.lock.unlock()
      return
    }
    guard let first = flight.waiters.values.first else {
      flight.lock.unlock()
      if flights[url] === flight { flights.removeValue(forKey: url) }
      return
    }
    flight.decoding = true
    flight.lock.unlock()
    let targetKey = cacheKey(url.absoluteString, first.pixels, first.fit)
    if let cached = decoded[targetKey] {
      flight.lock.lock()
      flight.decoding = false
      let matchedIds = flight.waiters.compactMap { id, w in
        self.cacheKey(url.absoluteString, w.pixels, w.fit) == targetKey ? id : nil
      }
      let callbacks = matchedIds.compactMap { flight.waiters.removeValue(forKey: $0) }
      let remaining = !flight.waiters.isEmpty
      flight.lock.unlock()
      for w in callbacks { w.done(.success(cached)) }
      if remaining {
        decodeNextWaiterGroup(url: url, flight: flight)
      } else if flights[url] === flight {
        flights.removeValue(forKey: url)
      }
      return
    }
    decodeQueue.async { [weak self, weak flight] in
      guard let self, let flight else { return }
      let result: Result<MacLoadedImage, Error>
      do {
        let decodedImg =
          try Self.decodeCGImage(data, pixels: first.pixels, fit: first.fit, scale: first.scale)
        result = .success(decodedImg)
        flight.lock.lock()
        let meta = flight.pendingMeta
        let file = flight.diskFile
        flight.pendingMeta = nil
        flight.diskFile = nil
        flight.lock.unlock()
        if let meta, let file {
          let encoded = Self.encodeExic(meta: meta, body: data)
          let tmp = file.appendingPathExtension("tmp.\(UUID().uuidString)")
          self.diskQueue.async {
            try? FileManager.default.createDirectory(
              at: self.cacheDir, withIntermediateDirectories: true)
            try? encoded.write(to: tmp, options: [])
            _ = try? FileManager.default.replaceItemAt(file, withItemAt: tmp)
            self.diskWriteCount += 1
            if self.diskWriteCount == 1 || self.diskWriteCount % 32 == 0 {
              self.evictDiskCacheIfNeeded()
            }
          }
        }
      } catch {
        result = .failure(error)
      }
      DispatchQueue.main.async {
        flight.lock.lock()
        flight.decoding = false
        let matchedIds = flight.waiters.compactMap { id, w in
          self.cacheKey(url.absoluteString, w.pixels, w.fit) == targetKey ? id : nil
        }
        let callbacks = matchedIds.compactMap { flight.waiters.removeValue(forKey: $0) }
        let remaining = !flight.waiters.isEmpty
        flight.lock.unlock()
        if !callbacks.isEmpty, case .success(let loaded) = result {
          self.remember(loaded, targetKey)
        }
        for w in callbacks { w.done(result) }
        if remaining {
          self.decodeNextWaiterGroup(url: url, flight: flight)
        } else if self.flights[url] === flight {
          self.flights.removeValue(forKey: url)
        }
      }
    }
  }

  func cancel(_ rawURL: URL, _ ticket: UUID) {
    let url = rewriteURL(rawURL)
    guard let flight = flights[url] else { return }
    flight.lock.lock()
    flight.waiters.removeValue(forKey: ticket)
    let empty = flight.waiters.isEmpty
    let task = empty ? flight.task : nil
    if empty { flight.cancelled = true }
    flight.lock.unlock()
    if empty {
      flights.removeValue(forKey: url)
      task?.cancel()
    }
  }

  private var decodeWaiters = 0
  private var onDrain: [() -> Void] = []

  var hasPendingLoads: Bool { !flights.isEmpty || decodeWaiters > 0 }

  func whenIdle(_ block: @escaping () -> Void) {
    if !hasPendingLoads {
      block()
    } else {
      onDrain.append(block)
    }
  }

  private func checkDrained() {
    guard !hasPendingLoads, !onDrain.isEmpty else { return }
    let callbacks = onDrain
    onDrain.removeAll()
    for cb in callbacks { cb() }
  }

  func loadBundledAsset(
    _ relPath: String, pixels: CGSize, fit: UInt32 = 0, scale: CGFloat,
    done: @escaping (Result<MacLoadedImage, Error>) -> Void
  ) {
    let key = cacheKey("asset:\(relPath)", pixels, fit)
    if let cached = decoded[key] {
      done(.success(cached))
      return
    }
    guard let resDir = Bundle.main.resourceURL else {
      done(.failure(NSError(domain: "missing bundle Resources directory", code: 1)))
      return
    }
    let fileURL = resDir.appendingPathComponent(relPath)
    decodeWaiters += 1
    decodeQueue.async { [weak self] in
      guard let self else { return }
      let result: Result<MacLoadedImage, Error>
      do {
        let data = try Data(contentsOf: fileURL)
        result = .success(try Self.decodeCGImage(data, pixels: pixels, fit: fit, scale: scale))
      } catch {
        result = .failure(error)
      }
      DispatchQueue.main.async {
        self.decodeWaiters = max(0, self.decodeWaiters - 1)
        if case .success(let img) = result { self.remember(img, key) }
        done(result)
        self.checkDrained()
      }
    }
  }
}

/// Native macOS layer-backed image view supporting remote HTTP(S), bundled `Resources/assets/`,
/// SF Symbols (`symbol:sf/<name>`), all 5 `object-fit` modes, tinting, and `RowRecycle`.
final class SceneImageView: NSView {
  var nodeId: UInt32
  var incarnation: UInt64 = 1
  private weak var loader: MacImageLoader?
  private var interest: (URL, UUID)?
  private var source: String = ""
  private var kind: UInt32 = 0
  private var fit: UInt32 = 0
  private var natural: CGSize = .zero
  private var currentImage: CGImage?
  private var tintColor: NSColor?
  private var lastSymbolDark: Bool = false
  private var lastSymbolBounds: CGSize = .zero
  private var cornerRadius: CGFloat = 0
  private var bgColor: CGColor?
  private var borderWidth: CGFloat = 0
  private var borderColor: CGColor?
  private var axLabel: String = ""
  var axHidden: Bool = false
  private var imageLayer = CALayer()
  private var onNatural: ((CGSize?) -> Void)?

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
    imageLayer.actions = [
      "position": NSNull(), "bounds": NSNull(), "contents": NSNull(), "contentsGravity": NSNull(),
    ]
    layer?.addSublayer(imageLayer)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneImageView programmatically")
  }

  deinit {
    if let (url, ticket) = interest { loader?.cancel(url, ticket) }
  }

  override var isFlipped: Bool { true }
  override var isOpaque: Bool { false }

  override func hitTest(_ point: NSPoint) -> NSView? {
    // Non-interactive images pass clicks through to enclosing buttons (`apps/shop`, `apps/apple-images`).
    nil
  }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    incarnation &+= 1
    if let (url, ticket) = interest { loader?.cancel(url, ticket) }
    interest = nil
    source = ""
    kind = 0
    fit = 0
    natural = .zero
    currentImage = nil
    tintColor = nil
    lastSymbolDark = false
    lastSymbolBounds = .zero
    cornerRadius = 0
    bgColor = nil
    borderWidth = 0
    borderColor = nil
    axLabel = ""
    axHidden = false
    setAccessibilityLabel(nil)
    setAccessibilityIdentifier("")
    appearance = nil
    onNatural = nil
    imageLayer.contents = nil
    layer?.backgroundColor = nil
    layer?.cornerRadius = 0
    layer?.borderWidth = 0
    layer?.borderColor = nil
    layer?.masksToBounds = false
  }

  func configure(
    source: String, kind: UInt32, fit: UInt32, tint: NSColor?, dark: Bool = false, label: String,
    hintSize: CGSize = .zero, loader: MacImageLoader, onNatural: ((CGSize?) -> Void)?
  ) {
    self.loader = loader
    self.onNatural = onNatural
    self.tintColor = tint
    self.lastSymbolDark = dark
    if axLabel != label {
      axLabel = label
      setAccessibilityLabel(label.isEmpty ? nil : label)
      setAccessibilityRole(.image)
    }
    let changed = self.source != source || self.kind != kind
    let fitChanged = self.fit != fit
    self.fit = fit
    if changed || (fitChanged && kind == 0 && fit == 4) {
      if let (url, ticket) = interest { loader.cancel(url, ticket) }
      interest = nil
      self.source = source
      self.kind = kind
      self.incarnation &+= 1
      let expectedInc = self.incarnation
      if source.isEmpty {
        currentImage = nil
        imageLayer.contents = nil
        onNatural?(nil)
        return
      }
      if kind == 2 {
        renderSymbol(source, tint: tint, dark: dark, hintSize: hintSize)
        return
      }
      let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
      let refW = bounds.width > 0 ? bounds.width : (hintSize.width > 0 ? hintSize.width : 256)
      let refH = bounds.height > 0 ? bounds.height : (hintSize.height > 0 ? hintSize.height : 256)
      let w = max(64, refW) * scale
      let h = max(64, refH) * scale
      let pixels = CGSize(width: w, height: h)
      let finish: (Result<MacLoadedImage, Error>) -> Void = { [weak self] result in
        guard let self, self.incarnation == expectedInc else { return }
        self.interest = nil
        switch result {
        case .success(let loaded):
          self.currentImage = loaded.cgImage
          self.natural = loaded.natural
          self.applyImageLayer()
          self.onNatural?(loaded.natural)
        case .failure:
          // Clear stale bitmap when repointed to a broken/404 URL (`Wave 6b Bug #4`).
          self.currentImage = nil
          self.natural = .zero
          self.imageLayer.contents = nil
          self.onNatural?(nil)
        }
      }
      if kind == 0, let url = URL(string: source) {
        interest = (
          url, loader.loadRemote(url, pixels: pixels, fit: fit, scale: scale, done: finish)
        )
      } else if kind == 1 {
        loader.loadBundledAsset(source, pixels: pixels, fit: fit, scale: scale, done: finish)
      }
    } else if kind == 2 {
      renderSymbol(source, tint: tint, dark: dark, hintSize: hintSize)
    } else {
      applyImageLayer()
    }
  }

  private func renderSymbol(_ name: String, tint: NSColor?, dark: Bool, hintSize: CGSize = .zero) {
    let symbolName = name.hasPrefix("sf/") ? String(name.dropFirst(3)) : name
    let refSize =
      bounds.width > 1 && bounds.height > 1
      ? bounds.size : (hintSize.width > 1 && hintSize.height > 1 ? hintSize : .zero)
    lastSymbolBounds = refSize
    let ptSize =
      refSize.width > 1 && refSize.height > 1
      ? max(12, min(refSize.width, refSize.height) * 0.85) : 16
    let cfg = NSImage.SymbolConfiguration(pointSize: ptSize, weight: .regular)
    guard
      let img = NSImage(systemSymbolName: symbolName, accessibilityDescription: axLabel)?
        .withSymbolConfiguration(cfg)
    else { return }
    let targetSize = refSize.width > 1 && refSize.height > 1 ? refSize : img.size
    // Untinted template SF Symbols default to adaptive light/dark foreground ink instead of
    // hard black so they remain legible in dark mode (`Wave 3b Bug #6`).
    let effectiveTint =
      tint
      ?? (dark
        ? NSColor(srgbRed: 0.92, green: 0.93, blue: 0.96, alpha: 1)
        : NSColor(srgbRed: 0.12, green: 0.13, blue: 0.16, alpha: 1))
    let tinted = NSImage(size: targetSize, flipped: false) { rect in
      img.draw(in: rect)
      effectiveTint.set()
      rect.fill(using: .sourceAtop)
      return true
    }
    var rect = NSRect(origin: .zero, size: targetSize)
    if let cg = tinted.cgImage(forProposedRect: &rect, context: nil, hints: nil) {
      currentImage = cg
      natural = img.size
      applyImageLayer()
      if natural.width > 0 && natural.height > 0 { onNatural?(natural) }
    }
  }

  override func layout() {
    super.layout()
    if kind == 2 && !source.isEmpty && bounds.width > 1 && bounds.height > 1
      && bounds.size != lastSymbolBounds
    {
      renderSymbol(source, tint: tintColor, dark: lastSymbolDark, hintSize: bounds.size)
      return
    }
    applyImageLayer()
  }

  func applyBoxChrome(
    cornerRadius: CGFloat, backgroundColor: CGColor?, borderWidth: CGFloat = 0,
    borderColor: CGColor? = nil
  ) {
    self.cornerRadius = max(0, cornerRadius)
    self.bgColor = backgroundColor
    self.borderWidth = max(0, borderWidth)
    self.borderColor = borderColor
    applyImageLayer()
  }

  private func tintedRasterImage(_ cg: CGImage, tint: NSColor) -> CGImage {
    let w = cg.width
    let h = cg.height
    guard w > 0, h > 0,
      let cs = CGColorSpace(name: CGColorSpace.sRGB),
      let ctx = CGContext(
        data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return cg }
    let rect = CGRect(x: 0, y: 0, width: w, height: h)
    ctx.draw(cg, in: rect)
    ctx.setBlendMode(.sourceAtop)
    ctx.setFillColor(tint.cgColor)
    ctx.fill(rect)
    return ctx.makeImage() ?? cg
  }

  private func applyImageLayer() {
    guard let root = layer else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
    root.backgroundColor = bgColor
    root.cornerRadius = cornerRadius
    root.cornerCurve = .continuous
    root.borderWidth = borderWidth
    root.borderColor = borderWidth > 0 ? borderColor : nil
    root.masksToBounds = (fit == 3 || fit == 4 || cornerRadius > 0)
    imageLayer.frame = bounds
    let displayCG: CGImage?
    if let cg = currentImage, kind != 2, let tint = tintColor {
      displayCG = tintedRasterImage(cg, tint: tint)
    } else {
      displayCG = currentImage
    }
    imageLayer.contents = displayCG
    let usesCenter =
      fit == 4
      || (fit == 5 && natural.width <= bounds.width && natural.height <= bounds.height)
    // For `.center` (`object-fit: none` or unscaled `scale-down`), keep `contentsScale = 1.0`
    // so 1 image pixel maps 1:1 to 1 CSS point even on Retina 2x displays (`Wave 6b Bug #3`).
    imageLayer.contentsScale = usesCenter && kind != 2 ? 1.0 : scale
    // On a flipped NSView (`layer.isGeometryFlipped == true`), `CALayer.contents` CGImages
    // render upright when `imageLayer.isGeometryFlipped = false` (or inverted if true); explicitly
    // keep `imageLayer.isGeometryFlipped = false` so decoded photos and symbols are right-side-up.
    imageLayer.isGeometryFlipped = false
    switch fit {
    case 2:
      imageLayer.contentsGravity = .resizeAspect
    case 3:
      imageLayer.contentsGravity = .resizeAspectFill
    case 4:
      imageLayer.contentsGravity = .center
    case 5:
      imageLayer.contentsGravity =
        (natural.width <= bounds.width && natural.height <= bounds.height) ? .center : .resizeAspect
    default:
      imageLayer.contentsGravity = .resize
    }
  }

  override func isAccessibilityElement() -> Bool { !axHidden && !axLabel.isEmpty }
  override func accessibilityRole() -> NSAccessibility.Role? { .image }
  override func accessibilityLabel() -> String? { axLabel.isEmpty ? nil : axLabel }
}
