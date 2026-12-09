import AVFoundation
import AudioToolbox
import CoreMedia
import CoreVideo
import Darwin
import Foundation
import UIKit

final class ScreenVideoRecorder {
  private var writer: AVAssetWriter?
  private var input: AVAssetWriterInput?
  private var adaptor: AVAssetWriterInputPixelBufferAdaptor?
  private var displayLink: CADisplayLink?
  private weak var targetView: UIView?
  private var frameIndex: Int64 = 0
  private let fps: Int32 = 30
  private var pixelWidth: Int = 0
  private var pixelHeight: Int = 0
  private var scale: CGFloat = 2.0
  private var isStopping = false
  let outputURL: URL

  init(filename: String) {
    let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    self.outputURL = docs.appendingPathComponent(filename)
  }

  func start(capturing view: UIView) {
    try? FileManager.default.removeItem(at: outputURL)
    self.targetView = view
    self.scale = 2.0
    let rawW = Int((view.bounds.width * scale).rounded())
    let rawH = Int((view.bounds.height * scale).rounded())
    self.pixelWidth = max(2, rawW - (rawW % 2))
    self.pixelHeight = max(2, rawH - (rawH % 2))

    guard let writer = try? AVAssetWriter(outputURL: outputURL, fileType: .mp4) else {
      return
    }
    let videoSettings: [String: Any] = [
      AVVideoCodecKey: AVVideoCodecType.h264,
      AVVideoWidthKey: pixelWidth,
      AVVideoHeightKey: pixelHeight,
      AVVideoCompressionPropertiesKey: [
        AVVideoAverageBitRateKey: 3_500_000,
        AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
      ],
    ]
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: videoSettings)
    input.expectsMediaDataInRealTime = true
    let attrs: [String: Any] = [
      kCVPixelBufferPixelFormatTypeKey as String: Int(kCVPixelFormatType_32BGRA),
      kCVPixelBufferWidthKey as String: pixelWidth,
      kCVPixelBufferHeightKey as String: pixelHeight,
      kCVPixelBufferCGImageCompatibilityKey as String: true,
      kCVPixelBufferCGBitmapContextCompatibilityKey as String: true,
    ]
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(
      assetWriterInput: input,
      sourcePixelBufferAttributes: attrs
    )
    guard writer.canAdd(input) else { return }
    writer.add(input)
    writer.startWriting()
    writer.startSession(atSourceTime: .zero)

    self.writer = writer
    self.input = input
    self.adaptor = adaptor
    self.frameIndex = 0
    self.isStopping = false

    let dl = CADisplayLink(target: self, selector: #selector(captureFrame))
    dl.preferredFramesPerSecond = Int(fps)
    dl.add(to: .main, forMode: .common)
    self.displayLink = dl
  }

  @objc private func captureFrame() {
    guard !isStopping,
      let view = targetView,
      let input = input,
      let adaptor = adaptor,
      let pool = adaptor.pixelBufferPool,
      input.isReadyForMoreMediaData
    else { return }

    var pbOpt: CVPixelBuffer?
    let status = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, pool, &pbOpt)
    guard status == kCVReturnSuccess, let pb = pbOpt else { return }

    CVPixelBufferLockBaseAddress(pb, [])
    defer { CVPixelBufferUnlockBaseAddress(pb, []) }

    guard let base = CVPixelBufferGetBaseAddress(pb) else { return }
    let bytesPerRow = CVPixelBufferGetBytesPerRow(pb)
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo =
      CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue

    if let ctx = CGContext(
      data: base,
      width: pixelWidth,
      height: pixelHeight,
      bitsPerComponent: 8,
      bytesPerRow: bytesPerRow,
      space: colorSpace,
      bitmapInfo: bitmapInfo
    ) {
      ctx.setFillColor(UIColor.white.cgColor)
      ctx.fill(CGRect(x: 0, y: 0, width: pixelWidth, height: pixelHeight))
      ctx.translateBy(x: 0, y: CGFloat(pixelHeight))
      ctx.scaleBy(x: scale, y: -scale)
      view.layer.render(in: ctx)
    }

    let pts = CMTime(value: frameIndex, timescale: fps)
    if adaptor.append(pb, withPresentationTime: pts) {
      frameIndex += 1
    }
  }

  func stop(completion: @escaping (Int64) -> Void) {
    isStopping = true
    displayLink?.invalidate()
    displayLink = nil
    let frames = frameIndex
    guard let writer = writer, let input = input else {
      completion(frames)
      return
    }
    input.markAsFinished()
    writer.finishWriting {
      DispatchQueue.main.async {
        completion(frames)
      }
    }
  }
}

private func rgbaColor(_ rgba: UInt32) -> UIColor {
  let r = CGFloat((rgba >> 24) & 0xff) / 255.0
  let g = CGFloat((rgba >> 16) & 0xff) / 255.0
  let b = CGFloat((rgba >> 8) & 0xff) / 255.0
  let a = CGFloat(rgba & 0xff) / 255.0
  return UIColor(red: r, green: g, blue: b, alpha: a)
}

private func physFootprintBytes() -> UInt64 {
  var info = task_vm_info_data_t()
  var count = mach_msg_type_number_t(
    MemoryLayout<task_vm_info_data_t>.stride / MemoryLayout<natural_t>.stride
  )
  let kr = withUnsafeMutablePointer(to: &info) { ptr in
    ptr.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { intPtr in
      task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), intPtr, &count)
    }
  }
  return kr == KERN_SUCCESS ? info.phys_footprint : 0
}

private func hardwareModel() -> String {
  var size = 0
  sysctlbyname("hw.machine", nil, &size, nil, 0)
  var buf = [CChar](repeating: 0, count: max(size, 1))
  sysctlbyname("hw.machine", &buf, &size, nil, 0)
  return String(cString: buf)
}

final class ExactSceneView: UIView, UITextFieldDelegate {
  var session: OpaquePointer?
  weak var hostController: UIViewController?
  private var imageCache = NSCache<NSString, UIImage>()
  private var inFlightURLs = Set<String>()
  private var scrollY: Float = 0.0
  private var panStartScrollY: Float = 0.0
  private var tapRipplePoint: CGPoint?
  private var tapRippleAlpha: CGFloat = 0.0
  private var rippleTimer: Timer?
  private var spinnerPhase: CGFloat = 0.0
  private var hasSpinnersVisible = false
  private var activeFieldNode: UInt32 = 0
  private var nativeTextField: UITextField?
  private var bannerAlertText: String?
  private var bannerTimer: Timer?

  override init(frame: CGRect) {
    super.init(frame: frame)
    backgroundColor = UIColor(red: 0.949, green: 0.949, blue: 0.969, alpha: 1.0)
    let tap = UITapGestureRecognizer(target: self, action: #selector(handleTap(_:)))
    addGestureRecognizer(tap)
    let pan = UIPanGestureRecognizer(target: self, action: #selector(handlePan(_:)))
    addGestureRecognizer(pan)
  }

  required init?(coder: NSCoder) { fatalError("unsupported") }

  func stepFrame(nowMs: Double) {
    guard let sess = session else { return }
    var needsRedraw = false
    if exact_rn_has_timers(sess) != 0 {
      if exact_rn_tick(sess, nowMs) != 0 {
        needsRedraw = true
      }
    }
    if hasSpinnersVisible {
      spinnerPhase += 0.14
      needsRedraw = true
    }
    drainNativeCommands()
    if needsRedraw {
      setNeedsDisplay()
    }
  }

  func setScrollY(_ y: Float) {
    guard let sess = session else { return }
    let maxY = exact_rn_scroll_max_y(sess)
    scrollY = max(0.0, min(y, maxY))
    exact_rn_set_scroll_y(sess, scrollY)
    setNeedsDisplay()
  }

  func showTapIndicator(at rect: CRect) {
    guard rect.found != 0 else { return }
    tapRipplePoint = CGPoint(
      x: CGFloat(rect.x + rect.w * 0.5),
      y: CGFloat(rect.y + rect.h * 0.5)
    )
    tapRippleAlpha = 0.85
    setNeedsDisplay()
    rippleTimer?.invalidate()
    rippleTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) {
      [weak self] t in
      guard let self = self else {
        t.invalidate()
        return
      }
      self.tapRippleAlpha -= 0.06
      if self.tapRippleAlpha <= 0 {
        self.tapRipplePoint = nil
        self.tapRippleAlpha = 0
        t.invalidate()
      }
      self.setNeedsDisplay()
    }
  }

  func showNativeAlertBanner(_ text: String) {
    bannerAlertText = text
    setNeedsDisplay()
    bannerTimer?.invalidate()
    bannerTimer = Timer.scheduledTimer(withTimeInterval: 1.8, repeats: false) { [weak self] _ in
      self?.bannerAlertText = nil
      self?.setNeedsDisplay()
    }
  }

  func drainNativeCommands(autoDismissDialogs: Bool = false) {
    guard let sess = session else { return }
    while let raw = exact_rn_pop_native_cmd(sess) {
      let jsonStr = String(cString: raw)
      exact_rn_free_string(raw)
      guard let data = jsonStr.data(using: .utf8),
        let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let cmd = obj["cmd"] as? String
      else { continue }
      switch cmd {
      case "alert":
        let title = (obj["title"] as? String) ?? "Alert"
        let message = (obj["message"] as? String) ?? ""
        let buttons = (obj["buttons"] as? [[String: Any]]) ?? []
        if autoDismissDialogs {
          showNativeAlertBanner(
            "UIAlertController: \(title)\(message.isEmpty ? "" : " — " + message)")
        } else if let vc = hostController {
          let ac = UIAlertController(title: title, message: message, preferredStyle: .alert)
          for b in buttons {
            let bt = (b["text"] as? String) ?? "OK"
            let st = (b["style"] as? String) ?? "default"
            let cbId = (b["cbId"] as? NSNumber)?.uint32Value ?? 0
            let uiStyle: UIAlertAction.Style =
              st == "cancel" ? .cancel : (st == "destructive" ? .destructive : .default)
            ac.addAction(
              UIAlertAction(title: bt, style: uiStyle) { [weak self] _ in
                guard let self = self, let s = self.session, cbId != 0 else { return }
                exact_rn_fire_callback(s, cbId, "")
                self.setNeedsDisplay()
              })
          }
          vc.present(ac, animated: true)
        }
      case "actionSheet":
        let title = (obj["title"] as? String)
        let message = (obj["message"] as? String)
        let options = (obj["options"] as? [String]) ?? []
        let cbId = (obj["cbId"] as? NSNumber)?.uint32Value ?? 0
        if let vc = hostController, !autoDismissDialogs {
          let ac = UIAlertController(title: title, message: message, preferredStyle: .actionSheet)
          for (idx, opt) in options.enumerated() {
            ac.addAction(
              UIAlertAction(title: opt, style: .default) { [weak self] _ in
                guard let self = self, let s = self.session, cbId != 0 else { return }
                exact_rn_fire_callback(s, cbId, "\(idx)")
                self.setNeedsDisplay()
              })
          }
          vc.present(ac, animated: true)
        }
      case "vibrate":
        AudioServicesPlaySystemSound(kSystemSoundID_Vibrate)
      case "openURL":
        if let uStr = obj["url"] as? String, let url = URL(string: uStr), !autoDismissDialogs {
          UIApplication.shared.open(url)
        }
      case "share":
        let msg = (obj["message"] as? String) ?? ""
        if let vc = hostController, !autoDismissDialogs, !msg.isEmpty {
          let avc = UIActivityViewController(activityItems: [msg], applicationActivities: nil)
          vc.present(avc, animated: true)
        }
      case "dismissKeyboard":
        dismissNativeTextField()
      case "fetch":
        let uStr = (obj["url"] as? String) ?? ""
        let cbId =
          (obj["cbId"] as? NSNumber)?.uint32Value
          ?? (obj["callbackId"] as? NSNumber)?.uint32Value ?? 0
        if let url = URL(string: uStr), cbId != 0 {
          var req = URLRequest(url: url)
          req.httpMethod = (obj["method"] as? String) ?? "GET"
          if let hdrs = obj["headers"] as? [String: String] {
            for (k, v) in hdrs { req.setValue(v, forHTTPHeaderField: k) }
          }
          if let bodyStr = obj["body"] as? String, !bodyStr.isEmpty {
            req.httpBody = bodyStr.data(using: .utf8)
          }
          URLSession.shared.dataTask(with: req) { [weak self] data, resp, err in
            DispatchQueue.main.async {
              guard let self = self, let s = self.session else { return }
              let http = resp as? HTTPURLResponse
              let status = http?.statusCode ?? (err == nil ? 200 : 0)
              let body = data.flatMap { String(data: $0, encoding: .utf8) } ?? ""
              var respHeaders: [String: String] = [:]
              if let all = http?.allHeaderFields {
                for (k, v) in all {
                  respHeaders[String(describing: k).lowercased()] = String(describing: v)
                }
              }
              let payload: [String: Any] = [
                "status": status,
                "body": String(body.prefix(2 * 1024 * 1024)),
                "headers": respHeaders,
                "error": err?.localizedDescription ?? NSNull(),
              ]
              if let d = try? JSONSerialization.data(withJSONObject: payload),
                let js = String(data: d, encoding: .utf8)
              {
                exact_rn_fire_callback(s, cbId, js)
                self.setNeedsDisplay()
              }
            }
          }.resume()
        }
      default:
        break
      }
    }
  }

  private func showNativeTextField(for rect: CRect) {
    dismissNativeTextField()
    activeFieldNode = rect.node
    let tf = UITextField(
      frame: CGRect(
        x: CGFloat(rect.x) + 8,
        y: CGFloat(rect.y),
        width: max(CGFloat(rect.w) - 16, 40),
        height: max(CGFloat(rect.h), 32)
      ))
    tf.font = UIFont.systemFont(ofSize: 15)
    tf.backgroundColor = .clear
    tf.delegate = self
    tf.addTarget(self, action: #selector(nativeFieldChanged(_:)), for: .editingChanged)
    addSubview(tf)
    tf.becomeFirstResponder()
    nativeTextField = tf
  }

  private func dismissNativeTextField() {
    nativeTextField?.resignFirstResponder()
    nativeTextField?.removeFromSuperview()
    nativeTextField = nil
    activeFieldNode = 0
  }

  @objc private func nativeFieldChanged(_ tf: UITextField) {
    guard let sess = session, activeFieldNode != 0 else { return }
    exact_rn_set_node_text(sess, activeFieldNode, tf.text ?? "")
    setNeedsDisplay()
  }

  func textFieldShouldReturn(_ textField: UITextField) -> Bool {
    dismissNativeTextField()
    return true
  }

  @objc private func handleTap(_ gr: UITapGestureRecognizer) {
    guard let sess = session else { return }
    let pt = gr.location(in: self)
    let hit = exact_rn_tap(sess, Float(pt.x), Float(pt.y))
    if hit.found != 0 {
      if hit.is_field != 0 {
        showNativeTextField(for: hit)
      } else {
        dismissNativeTextField()
        drainNativeCommands(autoDismissDialogs: false)
        setNeedsDisplay()
      }
    } else {
      dismissNativeTextField()
    }
  }

  @objc private func handlePan(_ gr: UIPanGestureRecognizer) {
    guard session != nil else { return }
    if gr.state == .began {
      panStartScrollY = scrollY
    }
    let dy = Float(gr.translation(in: self).y)
    setScrollY(panStartScrollY - dy)
  }

  private func loadImage(_ uri: String, tint: UInt32) -> UIImage? {
    if uri.hasPrefix("sf://") {
      let name = String(uri.dropFirst(5))
      let cfg = UIImage.SymbolConfiguration(pointSize: 21, weight: .regular)
      guard let img = UIImage(systemName: name, withConfiguration: cfg) else { return nil }
      if (tint & 0xff) != 0 {
        return img.withTintColor(rgbaColor(tint), renderingMode: .alwaysOriginal)
      }
      return img
    }
    let key = uri as NSString
    if let cached = imageCache.object(forKey: key) {
      return (tint & 0xff) != 0
        ? cached.withTintColor(rgbaColor(tint), renderingMode: .alwaysOriginal)
        : cached
    }
    if uri.hasPrefix("svg:") {
      if let img = SvgRenderer.render(uri: uri) {
        imageCache.setObject(img, forKey: key)
        return img
      }
      return nil
    }
    if uri.hasPrefix("assets/"), let resPath = Bundle.main.resourcePath {
      let full = (resPath as NSString).appendingPathComponent(uri)
      if let img = UIImage(contentsOfFile: full) {
        imageCache.setObject(img, forKey: key)
        return img
      }
    }
    if uri.hasPrefix("https://") || uri.hasPrefix("http://"), !inFlightURLs.contains(uri),
      let url = URL(string: uri)
    {
      inFlightURLs.insert(uri)
      URLSession.shared.dataTask(with: url) { [weak self] data, _, _ in
        guard let self = self, let data = data, let img = UIImage(data: data) else { return }
        DispatchQueue.main.async {
          self.imageCache.setObject(img, forKey: key)
          self.inFlightURLs.remove(uri)
          self.setNeedsDisplay()
        }
      }.resume()
    }
    return nil
  }

  private func makeFont(_ item: CDrawItem) -> UIFont {
    let sz = CGFloat(item.font_size) * 0.96
    let weight: UIFont.Weight
    switch item.font_weight {
    case 0: weight = .regular
    case ..<250: weight = .ultraLight
    case ..<350: weight = .light
    case ..<450: weight = .regular
    case ..<550: weight = .medium
    case ..<650: weight = .semibold
    case ..<750: weight = .bold
    default: weight = .heavy
    }
    var base: UIFont
    switch item.font_family {
    case 1:
      base = UIFont.monospacedSystemFont(ofSize: sz, weight: weight)
    case 2:
      let desc = UIFont.systemFont(ofSize: sz, weight: weight).fontDescriptor.withDesign(.serif)
      base =
        desc.map { UIFont(descriptor: $0, size: sz) }
        ?? UIFont.systemFont(ofSize: sz, weight: weight)
    case 3:
      let desc = UIFont.systemFont(ofSize: sz, weight: weight).fontDescriptor.withDesign(.rounded)
      base =
        desc.map { UIFont(descriptor: $0, size: sz) }
        ?? UIFont.systemFont(ofSize: sz, weight: weight)
    default:
      base = UIFont.systemFont(ofSize: sz, weight: weight)
    }
    if item.italic != 0,
      let italicDesc = base.fontDescriptor.withSymbolicTraits(.traitItalic)
    {
      base = UIFont(descriptor: italicDesc, size: sz)
    }
    return base
  }

  private func drawPerSideBorders(
    _ ctx: CGContext, box: CGRect, item: CDrawItem, path: UIBezierPath
  ) {
    let wt = CGFloat(item.border_w_t)
    let wr = CGFloat(item.border_w_r)
    let wb = CGFloat(item.border_w_b)
    let wl = CGFloat(item.border_w_l)
    let uniformW = (wt == wr && wr == wb && wb == wl)
    let uniformC =
      (item.border_c_t == item.border_c_r && item.border_c_r == item.border_c_b
        && item.border_c_b == item.border_c_l)

    ctx.saveGState()
    if item.border_style == 1 {
      let dash: [CGFloat] = [6, 4]
      ctx.setLineDash(phase: 0, lengths: dash)
      path.setLineDash(dash, count: 2, phase: 0)
    } else if item.border_style == 2 {
      let dot: [CGFloat] = [2, 3]
      ctx.setLineDash(phase: 0, lengths: dot)
      path.setLineDash(dot, count: 2, phase: 0)
    }

    if uniformW && uniformC {
      let w = max(CGFloat(item.border_width), wt)
      let c = item.border_c_t != 0 ? item.border_c_t : item.border_rgba
      if w > 0 && (c & 0xff) != 0 {
        rgbaColor(c).setStroke()
        path.lineWidth = w
        path.stroke()
      }
    } else {
      let sides: [(CGFloat, UInt32, CGPoint, CGPoint)] = [
        (
          wt, item.border_c_t != 0 ? item.border_c_t : item.border_rgba,
          CGPoint(x: box.minX, y: box.minY), CGPoint(x: box.maxX, y: box.minY)
        ),
        (
          wr, item.border_c_r != 0 ? item.border_c_r : item.border_rgba,
          CGPoint(x: box.maxX, y: box.minY), CGPoint(x: box.maxX, y: box.maxY)
        ),
        (
          wb, item.border_c_b != 0 ? item.border_c_b : item.border_rgba,
          CGPoint(x: box.minX, y: box.maxY), CGPoint(x: box.maxX, y: box.maxY)
        ),
        (
          wl, item.border_c_l != 0 ? item.border_c_l : item.border_rgba,
          CGPoint(x: box.minX, y: box.minY), CGPoint(x: box.minX, y: box.maxY)
        ),
      ]
      for (sw, sc, p0, p1) in sides where sw > 0 && (sc & 0xff) != 0 {
        ctx.setStrokeColor(rgbaColor(sc).cgColor)
        ctx.setLineWidth(sw)
        ctx.move(to: p0)
        ctx.addLine(to: p1)
        ctx.strokePath()
      }
    }
    ctx.restoreGState()
  }

  override func draw(_ rect: CGRect) {
    guard let sess = session, let ctx = UIGraphicsGetCurrentContext() else { return }
    let count = exact_rn_draw_count(sess)
    guard count > 0, let items = exact_rn_draw_items(sess) else { return }

    var foundSpinner = false

    for i in 0..<count {
      let item = items[i]
      let box = CGRect(
        x: CGFloat(item.x),
        y: CGFloat(item.y),
        width: CGFloat(item.w),
        height: CGFloat(item.h)
      )
      if box.width <= 0.5 || box.height <= 0.5 {
        continue
      }

      ctx.saveGState()
      if item.has_clip != 0 {
        let clipRect = CGRect(
          x: CGFloat(item.clip_x),
          y: CGFloat(item.clip_y),
          width: CGFloat(item.clip_w),
          height: CGFloat(item.clip_h)
        )
        ctx.clip(to: clipRect)
      }

      if item.opacity < 0.999 {
        ctx.setAlpha(CGFloat(max(0.0, min(1.0, item.opacity))))
      }

      let hasTransform =
        item.translate_x != 0 || item.translate_y != 0
        || item.scale_x != 1 || item.scale_y != 1 || item.rotate_deg != 0
      if hasTransform {
        ctx.translateBy(
          x: box.midX + CGFloat(item.translate_x), y: box.midY + CGFloat(item.translate_y))
        if item.rotate_deg != 0 {
          ctx.rotate(by: CGFloat(item.rotate_deg) * .pi / 180.0)
        }
        if item.scale_x != 1 || item.scale_y != 1 {
          ctx.scaleBy(x: CGFloat(item.scale_x), y: CGFloat(item.scale_y))
        }
        ctx.translateBy(x: -box.midX, y: -box.midY)
      }

      let radius = min(CGFloat(item.border_radius), min(box.width, box.height) * 0.5)
      let path = UIBezierPath(roundedRect: box, cornerRadius: radius)

      if (item.bg_rgba & 0xff) != 0 {
        ctx.saveGState()
        if (item.shadow_rgba & 0xff) != 0 {
          ctx.setShadow(
            offset: CGSize(width: CGFloat(item.shadow_ox), height: CGFloat(item.shadow_oy)),
            blur: CGFloat(item.shadow_radius),
            color: rgbaColor(item.shadow_rgba).cgColor
          )
        } else if item.bg_rgba == 0xffff_ffff && item.border_radius >= 6.0 && item.is_field == 0 {
          ctx.setShadow(
            offset: CGSize(width: 0, height: 1.5),
            blur: 4.5,
            color: UIColor(white: 0, alpha: 0.14).cgColor
          )
        }
        rgbaColor(item.bg_rgba).setFill()
        path.fill()
        ctx.restoreGState()
      }

      // Native iOS Switch capsule thumb
      if item.is_switch != 0 {
        let pad: CGFloat = 2.0
        let thumbD = max(box.height - pad * 2, 10)
        let thumbX = item.switch_on != 0 ? (box.maxX - pad - thumbD) : (box.minX + pad)
        let thumbRect = CGRect(x: thumbX, y: box.minY + pad, width: thumbD, height: thumbD)
        ctx.saveGState()
        ctx.setShadow(
          offset: CGSize(width: 0, height: 1.5), blur: 3,
          color: UIColor(white: 0, alpha: 0.22).cgColor)
        rgbaColor(item.switch_thumb_rgba).setFill()
        UIBezierPath(ovalIn: thumbRect).fill()
        ctx.restoreGState()
        ctx.restoreGState()
        continue
      }

      // Native rotating iOS ActivityIndicator spinner (8/12-spoke UIActivityIndicatorView look)
      if item.is_spinner != 0 {
        foundSpinner = true
        let center = CGPoint(x: box.midX, y: box.midY)
        let outerR = min(box.width, box.height) * 0.46
        let innerR = outerR * 0.46
        let spokes = 8
        let baseColor = rgbaColor(item.spinner_rgba)
        for k in 0..<spokes {
          let angle = CGFloat(k) * (2.0 * .pi / CGFloat(spokes)) + spinnerPhase
          let alpha = 0.25 + 0.75 * CGFloat(k + 1) / CGFloat(spokes)
          ctx.setStrokeColor(baseColor.withAlphaComponent(alpha).cgColor)
          ctx.setLineWidth(max(outerR * 0.20, 2.0))
          ctx.setLineCap(.round)
          ctx.move(
            to: CGPoint(x: center.x + cos(angle) * innerR, y: center.y + sin(angle) * innerR))
          ctx.addLine(
            to: CGPoint(x: center.x + cos(angle) * outerR, y: center.y + sin(angle) * outerR))
          ctx.strokePath()
        }
        ctx.restoreGState()
        continue
      }

      drawPerSideBorders(ctx, box: box, item: item, path: path)

      if let imgPtr = item.image_ptr {
        let uri = String(cString: imgPtr)
        if let img = loadImage(uri, tint: item.tint_rgba) {
          ctx.saveGState()
          path.addClip()
          let imgSz = img.size
          if imgSz.width > 0 && imgSz.height > 0 && item.resize_mode != 2 {
            let sx = box.width / imgSz.width
            let sy = box.height / imgSz.height
            let scaleF =
              item.resize_mode == 1 ? min(sx, sy) : (item.resize_mode == 3 ? 1.0 : max(sx, sy))
            let dw = imgSz.width * scaleF
            let dh = imgSz.height * scaleF
            let target = CGRect(
              x: box.midX - dw * 0.5, y: box.midY - dh * 0.5, width: dw, height: dh)
            img.draw(in: target)
          } else {
            img.draw(in: box)
          }
          ctx.restoreGState()
        } else if uri.hasPrefix("http") {
          rgbaColor(0xe2e8_f0ff).setFill()
          path.fill()
        }
      }

      if let textPtr = item.text_ptr {
        let text = String(cString: textPtr)
        if !text.isEmpty {
          let font = makeFont(item)
          let style = NSMutableParagraphStyle()
          style.alignment =
            item.is_button != 0
            ? .center
            : (item.text_align == 1 ? .center : (item.text_align == 2 ? .right : .left))
          style.lineBreakMode = .byWordWrapping
          var attrs: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: rgbaColor(item.text_rgba),
            .paragraphStyle: style,
          ]
          if item.text_decoration == 1 {
            attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
          } else if item.text_decoration == 2 {
            attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
          }
          let isSingleLine = box.height <= font.lineHeight * 1.65
          let maxRight =
            item.has_clip != 0
            ? CGFloat(item.clip_x + item.clip_w) - 10.0
            : bounds.width - 10.0
          let drawRect: CGRect
          if item.is_button != 0 {
            drawRect = CGRect(
              x: box.minX + 2,
              y: box.midY - font.lineHeight * 0.5,
              width: max(box.width - 4, 1),
              height: font.lineHeight + 2
            )
          } else if item.is_field != 0 {
            drawRect = CGRect(
              x: box.minX + 34,
              y: box.midY - font.lineHeight * 0.5,
              width: max(box.width - 42, 1),
              height: font.lineHeight + 2
            )
          } else if isSingleLine {
            let expandedW = min(
              max(box.width + 90.0, box.width), max(maxRight - box.minX, box.width))
            drawRect = CGRect(
              x: box.minX,
              y: box.minY,
              width: max(expandedW, 1),
              height: max(box.height + 6, font.lineHeight + 3)
            )
          } else {
            drawRect = CGRect(
              x: box.minX,
              y: box.minY,
              width: max(min(box.width + 12.0, maxRight - box.minX), 1),
              height: max(box.height + 10, font.lineHeight + 4)
            )
          }
          let drawOpts: NSStringDrawingOptions =
            item.number_of_lines > 0
            ? [.usesLineFragmentOrigin, .truncatesLastVisibleLine]
            : [.usesLineFragmentOrigin]
          (text as NSString).draw(
            with: drawRect,
            options: drawOpts,
            attributes: attrs,
            context: nil
          )
        }
      }

      ctx.restoreGState()
    }

    hasSpinnersVisible = foundSpinner

    if let banner = bannerAlertText {
      let bRect = CGRect(x: 16, y: 52, width: bounds.width - 32, height: 42)
      let bPath = UIBezierPath(roundedRect: bRect, cornerRadius: 12)
      ctx.saveGState()
      ctx.setShadow(
        offset: CGSize(width: 0, height: 3), blur: 8, color: UIColor(white: 0, alpha: 0.25).cgColor)
      UIColor(red: 0.11, green: 0.11, blue: 0.13, alpha: 0.94).setFill()
      bPath.fill()
      ctx.restoreGState()
      let style = NSMutableParagraphStyle()
      style.alignment = .center
      let attrs: [NSAttributedString.Key: Any] = [
        .font: UIFont.systemFont(ofSize: 12.5, weight: .semibold),
        .foregroundColor: UIColor.white,
        .paragraphStyle: style,
      ]
      (banner as NSString).draw(
        in: bRect.insetBy(dx: 10, dy: 12),
        withAttributes: attrs
      )
    }

    if let pt = tapRipplePoint, tapRippleAlpha > 0 {
      ctx.saveGState()
      let r: CGFloat = 18.0 + (1.0 - tapRippleAlpha) * 14.0
      let circle = UIBezierPath(
        ovalIn: CGRect(x: pt.x - r, y: pt.y - r, width: r * 2, height: r * 2)
      )
      UIColor(red: 0.0, green: 0.478, blue: 1.0, alpha: tapRippleAlpha * 0.30).setFill()
      circle.fill()
      UIColor(red: 0.0, green: 0.478, blue: 1.0, alpha: tapRippleAlpha * 0.85).setStroke()
      circle.lineWidth = 2.0
      circle.stroke()
      ctx.restoreGState()
    }
  }
}

final class RootViewController: UIViewController {
  private var sceneView: ExactSceneView!
  private var session: OpaquePointer?
  private var demoStarted = false
  private var scrollTimer: Timer?
  private var frameLink: CADisplayLink?
  private var actionTimings: [[String: Any]] = []
  private let videoRecorder = ScreenVideoRecorder(filename: "rntester_recording.mp4")

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .white
    sceneView = ExactSceneView(frame: .zero)
    sceneView.hostController = self
    sceneView.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(sceneView)
    NSLayoutConstraint.activate([
      sceneView.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
      sceneView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
      sceneView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
      sceneView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
    ])
  }

  override func viewDidLayoutSubviews() {
    super.viewDidLayoutSubviews()
    let size = sceneView.bounds.size
    guard size.width > 0 && size.height > 0 else { return }
    if session == nil {
      let footprintBefore = physFootprintBytes()
      session = exact_rn_create(Float(size.width), Float(size.height))
      sceneView.session = session
      sceneView.setNeedsDisplay()
      let footprintAfterBoot = physFootprintBytes()

      let dl = CADisplayLink(target: self, selector: #selector(onDisplayFrame))
      dl.add(to: .main, forMode: .common)
      self.frameLink = dl

      if !demoStarted {
        demoStarted = true
        let osVer = UIDevice.current.systemVersion
        let hz =
          view.window?.windowScene?.screen.maximumFramesPerSecond
          ?? UIScreen.main.maximumFramesPerSecond
        if let captureTarget = view.window ?? view {
          videoRecorder.start(capturing: captureTarget)
        }
        startScriptedWalkthrough(
          footprintBefore: footprintBefore,
          footprintAfterBoot: footprintAfterBoot,
          osVer: osVer,
          hz: hz
        )
      }
    } else if let sess = session {
      exact_rn_resize(sess, Float(size.width), Float(size.height))
      sceneView.setNeedsDisplay()
    }
  }

  override func traitCollectionDidChange(_ previousTraitCollection: UITraitCollection?) {
    super.traitCollectionDidChange(previousTraitCollection)
    guard let sess = session else { return }
    let isDark: UInt32 = traitCollection.userInterfaceStyle == .dark ? 1 : 0
    exact_rn_set_color_scheme(sess, isDark)
    sceneView.setNeedsDisplay()
  }

  @objc private func onDisplayFrame() {
    let nowMs = CACurrentMediaTime() * 1000.0
    sceneView.stepFrame(nowMs: nowMs)
  }

  private func animateScroll(from: Float, to: Float, duration: TimeInterval) {
    scrollTimer?.invalidate()
    let start = CACurrentMediaTime()
    scrollTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) {
      [weak self] t in
      guard let self = self else {
        t.invalidate()
        return
      }
      let raw = Float(min(1.0, (CACurrentMediaTime() - start) / duration))
      let ease = raw < 0.5 ? 2 * raw * raw : 1 - pow(-2 * raw + 2, 2) / 2
      self.sceneView.setScrollY(from + (to - from) * ease)
      if raw >= 1.0 {
        t.invalidate()
      }
    }
  }

  private func recordAction(_ label: String) {
    guard let sess = session else { return }
    actionTimings.append([
      "action": label,
      "us": exact_rn_last_action_us(sess),
    ])
  }

  private func startScriptedWalkthrough(
    footprintBefore: UInt64,
    footprintAfterBoot: UInt64,
    osVer: String,
    hz: Int
  ) {
    func after(_ sec: TimeInterval, _ block: @escaping () -> Void) {
      DispatchQueue.main.asyncAfter(deadline: .now() + sec, execute: block)
    }

    #if BSKY_APP
      // Unmodified `bluesky-social/social-app` v1.140.0 (ATProto + Alf + Lingui + React Navigation) 20.6s showcase!
      after(3.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_testid(sess, "signInButton")
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("open:SignIn")
      }
      after(5.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_type_testid(sess, "loginUsernameInput", "bsky.app")
        self.sceneView.setNeedsDisplay()
        self.recordAction("type:Username")
      }
      after(7.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Forgot password?")
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("open:ForgotPassword")
      }
      after(9.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Go back")
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("back:ForgotPassword")
      }
      after(11.0) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Go back")
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("back:Landing")
      }
      after(12.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_testid(sess, "createAccountButton")
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("open:CreateAccount")
      }
      after(15.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_set_color_scheme(sess, 1)
        self.sceneView.setNeedsDisplay()
        self.recordAction("theme:Dark")
      }
      after(17.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        let hit = exact_rn_tap_text(sess, "Back")
        if hit.found == 0 {
          _ = exact_rn_tap_label(sess, "Go back")
        }
        self.sceneView.setScrollY(0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("back:LandingDark")
      }
    #elseif PAPER_APP
      // Unmodified `callstack/react-native-paper` v6 (MD3 + @react-navigation v8) 22s showcase!
      after(1.2) { [weak self] in
        self?.animateScroll(from: 0, to: 380, duration: 0.9)
      }
      after(2.4) { [weak self] in
        self?.animateScroll(from: 380, to: 0, duration: 0.7)
      }
      after(3.5) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Button")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Button")
      }
      after(4.8) { [weak self] in
        self?.animateScroll(from: 0, to: 320, duration: 0.8)
      }
      after(6.1) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Back")
        self.sceneView.setScrollY(0)
        self.recordAction("back:Button")
      }
      after(6.9) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Card")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Card")
      }
      after(8.2) { [weak self] in
        self?.animateScroll(from: 0, to: 360, duration: 0.9)
      }
      after(9.7) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Back")
        self.sceneView.setScrollY(0)
        self.recordAction("back:Card")
      }
      after(10.5) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Chip")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Chip")
      }
      after(12.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Back")
        self.sceneView.setScrollY(0)
        self.recordAction("back:Chip")
      }
      after(13.0) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Data Table")
        self.sceneView.setScrollY(0)
        self.recordAction("open:DataTable")
      }
      after(14.8) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Back")
        self.sceneView.setScrollY(0)
        self.recordAction("back:DataTable")
      }
      after(15.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Switch")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Switch")
      }
      after(16.8) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_scroll_button(sess, 0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("toggle:Switch#0")
      }
      after(17.9) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_label(sess, "Back")
        self.sceneView.setScrollY(0)
        self.recordAction("back:Switch")
      }
      after(18.7) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_tap_text(sess, "Avatar")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Avatar")
      }
    #else
      // Synchronized 20.6s walkthrough matching real RN 0.89 RNTester timeline frame-for-frame!
      after(1.5) { [weak self] in
        self?.animateScroll(from: 0, to: 480, duration: 0.42)
      }
      after(2.9) { [weak self] in
        self?.animateScroll(from: 480, to: 0, duration: 0.42)
      }
      after(4.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_open_url(sess, "rntester://example/ActivityIndicatorExample")
        self.sceneView.setScrollY(0)
        self.recordAction("open:ActivityIndicator")
      }
      after(6.0) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_back(sess)
        self.sceneView.setScrollY(0)
      }
      after(6.8) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_open_url(sess, "rntester://example/SwitchExample")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Switch")
      }
      after(7.8) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_scroll_button(sess, 0)
        self.sceneView.setNeedsDisplay()
        self.recordAction("toggle:Switch#0")
      }
      after(8.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_scroll_button(sess, 1)
        self.sceneView.setNeedsDisplay()
        self.recordAction("toggle:Switch#1")
      }
      after(9.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_back(sess)
        self.sceneView.setScrollY(0)
      }
      after(10.4) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_open_url(sess, "rntester://example/ButtonExample")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Button")
      }
      after(11.6) { [weak self] in
        self?.animateScroll(from: 0, to: 220, duration: 0.42)
      }
      after(12.8) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_back(sess)
        self.sceneView.setScrollY(0)
      }
      after(13.6) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_open_url(sess, "rntester://example/ViewExample")
        self.sceneView.setScrollY(0)
        self.recordAction("open:View")
      }
      after(14.6) { [weak self] in
        self?.animateScroll(from: 0, to: 460, duration: 0.42)
      }
      after(16.2) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        _ = exact_rn_press_back(sess)
        self.sceneView.setScrollY(0)
      }
      after(17.0) { [weak self] in
        guard let self = self, let sess = self.session else { return }
        exact_rn_open_url(sess, "rntester://example/BorderExample")
        self.sceneView.setScrollY(0)
        self.recordAction("open:Border")
      }
      after(18.0) { [weak self] in
        self?.animateScroll(from: 0, to: 460, duration: 0.42)
      }
    #endif

    // Finish recording & print metrics
    after(20.6) { [weak self] in
      guard let self = self, let sess = self.session else { return }
      let footprintEnd = physFootprintBytes()
      self.videoRecorder.stop { recordedFrames in
        #if BSKY_APP
          let sourceStr =
            "bluesky-social/social-app v1.140.0 (unmodified) on Exact3 (ibex3 + exact-core-layout)"
        #elseif PAPER_APP
          let sourceStr =
            "callstack/react-native-paper v6 Example (unmodified) on Exact3 (ibex3 + exact-core-layout)"
        #else
          let sourceStr = "upstream RNTester on Exact3 (ibex3 + exact-core-layout)"
        #endif
        let report: [String: Any] = [
          "source": sourceStr,
          "device_hw": hardwareModel(),
          "ios_version": osVer,
          "max_fps": hz,
          "ibc_bytes": exact_rn_ibc_bytes(),
          "boot_ms": exact_rn_boot_ms(sess),
          "recorded_frames": recordedFrames,
          "phys_footprint_before_boot_bytes": footprintBefore,
          "phys_footprint_after_boot_bytes": footprintAfterBoot,
          "phys_footprint_after_walkthrough_bytes": footprintEnd,
          "actions": self.actionTimings,
        ]
        if let data = try? JSONSerialization.data(
          withJSONObject: report, options: [.prettyPrinted]),
          let str = String(data: data, encoding: .utf8)
        {
          print("EXACT_UPSTREAM_RNTESTER_BEGIN")
          print(str)
          print("EXACT_UPSTREAM_RNTESTER_END")
          fflush(stdout)
        }
      }
    }
  }

  deinit {
    scrollTimer?.invalidate()
    frameLink?.invalidate()
    if let sess = session {
      exact_rn_destroy(sess)
    }
  }
}

@objc(SceneDelegate)
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?

  func scene(
    _ scene: UIScene,
    willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions
  ) {
    guard let windowScene = scene as? UIWindowScene else { return }
    let win = UIWindow(windowScene: windowScene)
    win.rootViewController = RootViewController()
    win.makeKeyAndVisible()
    self.window = win
  }
}

final class AppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
  ) -> Bool {
    return true
  }

  func application(
    _ application: UIApplication,
    configurationForConnecting connectingSceneSession: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let cfg = UISceneConfiguration(
      name: "Default Configuration",
      sessionRole: connectingSceneSession.role
    )
    cfg.delegateClass = SceneDelegate.self
    return cfg
  }
}

UIApplicationMain(
  CommandLine.argc,
  CommandLine.unsafeArgv,
  nil,
  NSStringFromClass(AppDelegate.self)
)
