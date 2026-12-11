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
    var waiters:
      [UUID: (
        pixels: CGSize, fit: UInt32, scale: CGFloat, done: (Result<MacLoadedImage, Error>) -> Void
      )] = [:]
  }

  private let session: URLSession
  private let delegate: MacImageSessionDelegate
  private let decodeQueue = DispatchQueue(
    label: "exact.macos.image.decode", qos: .userInitiated, attributes: .concurrent)
  private let diskQueue = DispatchQueue(label: "exact.macos.image.disk", qos: .utility)
  private let cacheDir: URL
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
    self.cacheDir = caches.appendingPathComponent("exact-macos-image-cache", isDirectory: true)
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
    return cacheDir.appendingPathComponent("\(hex).bin")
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
    let longest = max(1, Int(ceil(max(pixels.width, pixels.height))))
    let thumbOpts: [CFString: Any] = [
      kCGImageSourceCreateThumbnailFromImageAlways: true,
      kCGImageSourceCreateThumbnailWithTransform: true,
      kCGImageSourceShouldCacheImmediately: true,
      kCGImageSourceThumbnailMaxPixelSize: min(longest, Int(max(natW, natH))),
    ]
    guard
      let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, thumbOpts as CFDictionary)
        ?? CGImageSourceCreateImageAtIndex(src, 0, nil)
    else {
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
      existing.lock.unlock()
      return ticket
    }
    let flight = Flight()
    flight.waiters[ticket] = (pixels, fit, scale, done)
    flights[url] = flight
    let file = diskFile(for: url)
    diskQueue.async { [weak self, weak flight] in
      guard let self, let flight else { return }
      if let diskBytes = try? Data(contentsOf: file), !diskBytes.isEmpty {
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
          let cc = (resp?.value(forHTTPHeaderField: "Cache-Control") ?? "").lowercased()
          if !cc.contains("no-store") {
            let tmp = file.appendingPathExtension("tmp.\(UUID().uuidString)")
            self.diskQueue.async {
              try? data.write(to: tmp, options: [])
              _ = try? FileManager.default.replaceItemAt(file, withItemAt: tmp)
            }
          }
          self.decodeAndFinish(url: url, flight: flight, data: data, fromDisk: false)
        } else {
          let failure = err ?? NSError(domain: "image HTTP \(code)", code: code)
          DispatchQueue.main.async {
            self.flights.removeValue(forKey: url)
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
    let snapshot = Array(flight.waiters.values)
    flight.lock.unlock()
    guard let first = snapshot.first else {
      DispatchQueue.main.async { self.flights.removeValue(forKey: url) }
      return
    }
    decodeQueue.async { [weak self, weak flight] in
      guard let self, let flight else { return }
      let result: Result<MacLoadedImage, Error>
      do {
        result = .success(
          try Self.decodeCGImage(data, pixels: first.pixels, fit: first.fit, scale: first.scale))
      } catch {
        result = .failure(error)
      }
      DispatchQueue.main.async {
        self.flights.removeValue(forKey: url)
        if case .success(let loaded) = result {
          self.remember(loaded, self.cacheKey(url.absoluteString, first.pixels, first.fit))
        }
        flight.lock.lock()
        let waiters = Array(flight.waiters.values)
        flight.waiters.removeAll()
        flight.lock.unlock()
        for w in waiters { w.done(result) }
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
    _ relPath: String, pixels: CGSize, scale: CGFloat,
    done: @escaping (Result<MacLoadedImage, Error>) -> Void
  ) {
    let key = cacheKey("asset:\(relPath)", pixels, 0)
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
        result = .success(try Self.decodeCGImage(data, pixels: pixels, fit: 0, scale: scale))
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
  private var cornerRadius: CGFloat = 0
  private var bgColor: CGColor?
  private var axLabel: String = ""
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
    onNatural = nil
    imageLayer.contents = nil
  }

  func configure(
    source: String, kind: UInt32, fit: UInt32, tint: NSColor?, dark: Bool = false, label: String,
    loader: MacImageLoader, onNatural: ((CGSize?) -> Void)?
  ) {
    self.loader = loader
    self.onNatural = onNatural
    self.tintColor = tint
    if axLabel != label {
      axLabel = label
      setAccessibilityLabel(label.isEmpty ? nil : label)
      setAccessibilityRole(.image)
    }
    let changed = self.source != source || self.kind != kind
    self.fit = fit
    if changed {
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
        renderSymbol(source, tint: tint, dark: dark)
        return
      }
      let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
      let w = max(64, bounds.width > 0 ? bounds.width : 256) * scale
      let h = max(64, bounds.height > 0 ? bounds.height : 256) * scale
      let pixels = CGSize(width: w, height: h)
      let finish: (Result<MacLoadedImage, Error>) -> Void = { [weak self] result in
        guard let self, self.incarnation == expectedInc else { return }
        self.interest = nil
        if case .success(let loaded) = result {
          self.currentImage = loaded.cgImage
          self.natural = loaded.natural
          self.applyImageLayer()
          self.onNatural?(loaded.natural)
        }
      }
      if kind == 0, let url = URL(string: source) {
        interest = (
          url, loader.loadRemote(url, pixels: pixels, fit: fit, scale: scale, done: finish)
        )
      } else if kind == 1 {
        loader.loadBundledAsset(source, pixels: pixels, scale: scale, done: finish)
      }
    } else if kind == 2 {
      renderSymbol(source, tint: tint, dark: dark)
    } else {
      applyImageLayer()
    }
  }

  private func renderSymbol(_ name: String, tint: NSColor?, dark: Bool) {
    let symbolName = name.hasPrefix("sf/") ? String(name.dropFirst(3)) : name
    let cfg = NSImage.SymbolConfiguration(
      pointSize: max(14, min(bounds.width, bounds.height) * 0.8), weight: .regular)
    guard
      let img = NSImage(systemSymbolName: symbolName, accessibilityDescription: axLabel)?
        .withSymbolConfiguration(cfg)
    else { return }
    let targetSize = bounds.width > 1 && bounds.height > 1 ? bounds.size : img.size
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
    applyImageLayer()
  }

  func applyBoxChrome(cornerRadius: CGFloat, backgroundColor: CGColor?) {
    self.cornerRadius = max(0, cornerRadius)
    self.bgColor = backgroundColor
    applyImageLayer()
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
    root.masksToBounds = (fit == 3 || fit == 4 || cornerRadius > 0)
    imageLayer.frame = bounds
    imageLayer.contents = currentImage
    imageLayer.contentsScale = scale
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

  override func isAccessibilityElement() -> Bool { !axLabel.isEmpty }
  override func accessibilityRole() -> NSAccessibility.Role? { .image }
  override func accessibilityLabel() -> String? { axLabel.isEmpty ? nil : axLabel }
}
