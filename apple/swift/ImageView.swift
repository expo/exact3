import UIKit

final class SceneImageView: UIImageView {
  #if IMAGE_CONTROL_HIT
    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
      // A picture inside a control contributes its pixels and size. The enclosing control takes the tap.
      if seeded("image-takes-control-hit") { return super.point(inside: point, with: event) }
      var ancestor = superview
      while let view = ancestor {
        if view is UIControl { return false }
        ancestor = view.superview
      }
      return super.point(inside: point, with: event)
    }
  #endif
  private weak var loader: ImageLoader?
  private var interest: (URL, UUID)?
  private var identity = UUID()
  private var source = "", label: String?, kind: UInt32 = 0, fit: UInt32 = 0
  private var pixels = CGSize.zero, natural = CGSize.zero
  var renewed = false
  #if ACCEPTANCE
    weak var mountProbe: AnyObject?
  #endif
  #if DEVELOPMENT
    private var seed = ""
    private var loadFailure = ""
    private func clearLoadFailure() { loadFailure = "" }
  #else
    private func clearLoadFailure() {}
  #endif
  private func seeded(_ name: String) -> Bool {
    #if DEVELOPMENT
      return seed == name
    #else
      return false
    #endif
  }
  private var onNatural: ((CGSize?) -> Void)?
  private var decodedOnMain = false
  private var authoredTint: UIColor?
  private var hasCornerClip = false
  #if COLOUR_SCOPES
    var scopeTint: UIColor? { didSet { applyImageTint() } }
    func clearImageScopeTint() { scopeTint = nil }
    private func applyImageTint() {
      tintColor =
        (kind == 2 || image?.renderingMode == .alwaysTemplate ? authoredTint : nil) ?? scopeTint
    }
  #endif
  deinit { if let (url, ticket) = interest { loader?.cancel(url, ticket) } }
  var recycledImage = false
  /// The view goes to another item: it returns to what a newly made view holds, whatever its
  /// previous source, so the entering item asks as a new view asks. The leaving item's request
  /// and natural-size callback are dropped by identity.
  func resetRecycledImage() {
    recycledImage = true
    frame = .zero
    cancelImage()
    source = ""
    kind = 0
    fit = 0
    loader = nil
    onNatural = nil
    decodedOnMain = false
    authoredTint = nil
    tintColor = nil
    clipCorners(from: nil)
    clearImageScopeTint()
    clearLoadFailure()
  }
  func clipCorners(from layer: CALayer?) {
    if let m = layer?.mask as? CAShapeLayer, let p = m.path {
      let c = (self.layer.mask as? CAShapeLayer) ?? CAShapeLayer()
      (c.frame, c.contentsScale, c.path) = (m.frame, m.contentsScale, p)
      if self.layer.mask !== c { self.layer.mask = c }
      if self.layer.cornerRadius != 0 { self.layer.cornerRadius = 0 }
      hasCornerClip = true
    } else if let l = layer, l.cornerRadius > 0 {
      if self.layer.mask != nil { self.layer.mask = nil }
      if self.layer.cornerRadius != l.cornerRadius { self.layer.cornerRadius = l.cornerRadius }
      if self.layer.cornerCurve != l.cornerCurve { self.layer.cornerCurve = l.cornerCurve }
      if self.layer.maskedCorners != l.maskedCorners { self.layer.maskedCorners = l.maskedCorners }
      hasCornerClip = true
    } else if hasCornerClip {
      (hasCornerClip, self.layer.cornerRadius, self.layer.mask) = (false, 0, nil)
    }
    updateMode()
  }
  func cancelImage() {
    cancelImageRequest()
    (source, image, pixels, natural) = ("", nil, .zero, .zero)
  }
  #if BACK_GUARDS
    func retireImage(keepingDisplay: Bool) {
      if !keepingDisplay {
        cancelImage()
        return
      }
      cancelImageRequest()
      loader = nil
      onNatural = nil
    }
  #endif
  private func cancelImageRequest() {
    if !source.isEmpty { notifyImageMountRemoved(cancelled: interest != nil) }
    identity = UUID()
    if !seeded("image-stale-response"), let (url, ticket) = interest { loader?.cancel(url, ticket) }
    interest = nil
  }
  func configure(
    source: String, kind: UInt32, fit: UInt32, tint: UIColor?, label: String,
    loader: ImageLoader, seed: String = "", initialSize: CGSize? = nil,
    onNatural: ((CGSize?) -> Void)? = nil
  ) {
    let refit = self.fit != fit
    self.onNatural = onNatural
    #if DEVELOPMENT
      self.seed = seed
    #endif
    self.fit = fit
    if self.label != label {
      self.label = label
      accessibilityLabel = label
      isAccessibilityElement = !label.isEmpty || seeded("image-decorative-accessible")
      accessibilityTraits = .image
    }
    authoredTint = tint
    #if !COLOUR_SCOPES
      let nextTint = kind == 2 || image?.renderingMode == .alwaysTemplate ? tint : nil
      if tintColor != nextTint { tintColor = nextTint }
    #endif
    let (changed, wasRenewed) = (self.source != source || self.kind != kind, renewed)
    renewed = false
    if changed {
      let previous = image
      let previousSize = natural
      let retain = !wasRenewed && !source.isEmpty && self.kind != 2 && kind != 2
      cancelImage()
      self.source = source
      self.kind = kind
      self.loader = loader
      if retain {
        image = previous
        natural = previousSize
      }
      if source.isEmpty && !seeded("image-clear-unreported") { onNatural?(nil) }
      if kind == 2 {
        image = UIImage(systemName: source)
        if image == nil {
          NSLog(
            "Exact refused image: unknown system symbol %@; choose an installed system symbol",
            source)
        }
        natural = image?.size ?? .zero
        if natural.width > 0 && natural.height > 0 { onNatural?(natural) }
      }
    }
    #if COLOUR_SCOPES
      applyImageTint()
    #endif
    updateMode()
    if kind != 2 {
      requestIfSized(changed || refit, in: (kind == 0 ? initialSize : nil) ?? bounds.size)
    }
  }
  override func layoutSubviews() {
    super.layoutSubviews()
    if kind != 2 { requestIfSized(false, in: bounds.size) }
    updateMode()
  }
  private func updateMode() {
    let chosen = seeded("image-fit-swapped") ? (fit == 2 ? 3 : fit == 3 ? 2 : fit) : fit
    let mode: UIView.ContentMode
    switch chosen {
    case 2: mode = .scaleAspectFit
    case 3: mode = .scaleAspectFill
    case 4: mode = .center
    case 5:
      mode =
        natural.width <= bounds.width && natural.height <= bounds.height ? .center : .scaleAspectFit
    default: mode = .scaleToFill
    }
    if contentMode != mode { contentMode = mode }
    let clip = chosen == 3 || chosen == 4 || hasCornerClip
    if clipsToBounds != clip { clipsToBounds = clip }
  }
  private func requestIfSized(_ changed: Bool, in points: CGSize) {
    guard let loader = loader, !source.isEmpty else { return }
    let scale = window?.screen.scale ?? UIScreen.main.scale
    let size = CGSize(
      width: max(1, ceil((points.width > 0 ? points.width : 512) * scale)),
      height: max(1, ceil((points.height > 0 ? points.height : 512) * scale)))
    guard changed || size != pixels else { return }
    if kind == 0 {
      notifyImageMountRequested(from: pixels, to: size, replacing: interest != nil)
    }
    pixels = size
    identity = UUID()
    let expected = identity
    let finish: (Result<LoadedImage, Error>) -> Void = { [weak self] result in
      guard let self = self, self.identity == expected || self.seeded("image-stale-response") else {
        return
      }
      self.interest = nil
      switch result {
      case .success(let loaded):
        self.image =
          self.seeded("image-full-colour-tint")
          ? loaded.image.withRenderingMode(.alwaysTemplate) : loaded.image
        #if COLOUR_SCOPES
          self.applyImageTint()
        #else
          self.tintColor = self.image?.renderingMode == .alwaysTemplate ? self.authoredTint : nil
        #endif
        self.natural = loaded.natural
        self.decodedOnMain = loaded.decodedOnMain
        if self.fit == 5 { self.updateMode() }
        self.onNatural?(loaded.natural)
      case .failure(let error):
        #if DEVELOPMENT
          self.loadFailure = error.localizedDescription
        #endif
        if self.seeded("image-failed-replacement-cleared") { self.image = nil }
        NSLog("Exact refused image: %@; check the source and response", error.localizedDescription)
      }
    }
    if kind == 0, let url = URL(string: source) {
      if !seeded("image-stale-response"), let (old, ticket) = interest {
        loader.cancel(old, ticket)
      }
      interest = (url, loader.load(url, pixels: size, fit: fit, scale: scale, done: finish))
    } else if kind == 1 {
      loader.loadAsset(source, pixels: size, done: finish)
    }
  }
  #if DEVELOPMENT
    func readback() -> [String: Any] {
      [
        "loadFailure": loadFailure, "source": source, "kind": kind, "fit": fit,
        "natural": [natural.width, natural.height],
        "imageTrait": accessibilityTraits.contains(.image),
        "class": String(describing: type(of: self)),
        "frame": [frame.minX, frame.minY, frame.width, frame.height],
        "mode": contentMode.rawValue, "clips": clipsToBounds, "accessible": isAccessibilityElement,
        "label": accessibilityLabel ?? "", "hasImage": image != nil,
        "pixelWidth": image?.cgImage?.width ?? 0, "pixelHeight": image?.cgImage?.height ?? 0,
        "decodeMain": decodedOnMain, "renderingMode": image?.renderingMode.rawValue ?? -1,
        "tintRed": tintColor == .red,
      ]
    }
  #endif
}
