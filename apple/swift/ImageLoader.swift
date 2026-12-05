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
// URLSession owns the encoded bytes. Main owns interests; the decode queue owns immutable work.
final class ImageLoader {
  struct Demand {
    let pixels: CGSize
    let fit: UInt32
    let scale: CGFloat
    let done: (Result<LoadedImage, Error>) -> Void
  }
  // A flight stays registered through its decodes and a same-turn gap between waiters.
  final class Flight {
    var task: URLSessionDataTask?
    var demands: [UUID: Demand] = [:]
    var data: Data?, statusError: Error?, decoding = false
    var cancellationPosted = false
  }
  let session: URLSession
  private let worker = DispatchQueue(label: "exact.image.decode", qos: .userInitiated)
  private var flights: [URL: Flight] = [:]
  private var delivered: NSMutableSet?
  private var decoded: [NSString: LoadedImage] = [:]
  private var decodedOrder: [NSString] = []
  private(set) var decodedBytes = 0
  let decodedLimit: Int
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
  init(decodedLimit: Int = 32 * 1024 * 1024) {
    precondition(decodedLimit > 0)
    self.decodedLimit = decodedLimit
    let config = URLSessionConfiguration.default
    config.urlCache = URLCache(
      memoryCapacity: 0, diskCapacity: 64 * 1024 * 1024, diskPath: "exact-images")
    config.requestCachePolicy = .useProtocolCachePolicy
    session = URLSession(configuration: config)
  }
  deinit { session.invalidateAndCancel() }
  @discardableResult func load(
    _ url: URL, pixels: CGSize, fit: UInt32, scale: CGFloat = 1,
    done: @escaping (Result<LoadedImage, Error>) -> Void
  ) -> UUID {
    dispatchPrecondition(condition: .onQueue(.main))
    let ticket = UUID()
    let demand = Demand(pixels: pixels, fit: fit, scale: scale, done: done)
    if let cached = decoded[key(url, demand)] {
      done(.success(cached))
      return ticket
    }
    if let flight = flights[url] {
      flight.demands[ticket] = demand
      decodeNext(url, flight)
      return ticket
    }
    let flight = Flight()
    flight.demands[ticket] = demand
    flights[url] = flight
    #if DEVELOPMENT
      requests += 1
      requestCounts[url.absoluteString, default: 0] += 1
    #endif
    let policy: URLRequest.CachePolicy =
      delivered?.contains(url as NSURL) == true
      ? .returnCacheDataElseLoad : .useProtocolCachePolicy
    let request = URLRequest(url: url, cachePolicy: policy)
    flight.task = session.dataTask(with: request) {
      [weak self, weak flight] data, response, error in
      DispatchQueue.main.async {
        guard let self = self, let flight = flight, self.flights[url] === flight else { return }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 200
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
    flight.task?.resume()
    return ticket
  }
  // One decode per key at a time: every demand that shares the key when it finishes receives it.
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
    guard let first = flight.demands.values.first else {
      flight.decoding = false
      return
    }
    let key = self.key(url, first)
    let statusError = flight.statusError
    let work = {
      let result = Result {
        try Self.decode(data, pixels: first.pixels, fit: first.fit, scale: first.scale)
      }.mapError { statusError ?? $0 }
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
    worker.async(execute: work)
  }
  func cancel(_ url: URL, _ ticket: UUID) {
    dispatchPrecondition(condition: .onQueue(.main))
    guard let flight = flights[url], flight.demands.removeValue(forKey: ticket) != nil,
      flight.demands.isEmpty, !flight.cancellationPosted
    else { return }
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
    worker.async {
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
    guard
      let source = CGImageSourceCreateWithData(
        data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
      let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
      let width = props[kCGImagePropertyPixelWidth] as? CGFloat,
      let height = props[kCGImagePropertyPixelHeight] as? CGFloat, width > 0, height > 0
    else {
      throw NSError(domain: "image header cannot be decoded", code: 1)
    }
    let orientation = (props[kCGImagePropertyOrientation] as? Int) ?? 1
    let natural =
      orientation >= 5 ? CGSize(width: height, height: width) : CGSize(width: width, height: height)
    let x = pixels.width / natural.width
    let y = pixels.height / natural.height
    let factor = fit == 4 ? 1 : min(1, fit == 2 || fit == 5 ? min(x, y) : max(x, y))
    let longest = max(1, ceil(max(natural.width, natural.height) * factor))
    guard
      let cg = CGImageSourceCreateThumbnailAtIndex(
        source, 0,
        [
          kCGImageSourceCreateThumbnailFromImageAlways: true,
          kCGImageSourceCreateThumbnailWithTransform: true,
          kCGImageSourceShouldCacheImmediately: true,
          kCGImageSourceThumbnailMaxPixelSize: longest,
        ] as CFDictionary)
    else {
      throw NSError(domain: "image pixels cannot be decoded", code: 1)
    }
    if fit == 4 {
      // No scaling: crop the natural image before retaining only the visible pixel backing.
      let size = CGSize(
        width: min(natural.width, pixels.width / scale),
        height: min(natural.height, pixels.height / scale))
      let rect = CGRect(
        x: (natural.width - size.width) / 2, y: (natural.height - size.height) / 2,
        width: size.width, height: size.height
      ).integral
      guard let crop = cg.cropping(to: rect),
        let context = CGContext(
          data: nil, width: max(1, Int(ceil(size.width * scale))),
          height: max(1, Int(ceil(size.height * scale))), bitsPerComponent: 8, bytesPerRow: 0,
          space: CGColorSpaceCreateDeviceRGB(),
          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
      else { throw NSError(domain: "image crop cannot be allocated", code: 1) }
      context.draw(crop, in: CGRect(x: 0, y: 0, width: context.width, height: context.height))
      guard let visible = context.makeImage() else {
        throw NSError(domain: "image crop cannot be retained", code: 1)
      }
      return LoadedImage(
        image: UIImage(cgImage: visible, scale: scale, orientation: .up).withRenderingMode(
          .alwaysOriginal), natural: natural, decodedOnMain: Thread.isMainThread)
    }
    // Logical dimensions stay natural when scale-down selects center.
    let image = UIImage(cgImage: cg, scale: CGFloat(cg.width) / natural.width, orientation: .up)
      .withRenderingMode(.alwaysOriginal)
    return LoadedImage(image: image, natural: natural, decodedOnMain: Thread.isMainThread)
  }
}
