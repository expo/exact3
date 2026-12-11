import AVFoundation
import AppKit
import Foundation
import QuartzCore

/// Native macOS `<video>` player view (`LLP 1042`, `LLP 1252` Slice 3, `P9` opt-in, `P12` session-owned).
/// Hosts an `AVPlayerLayer` sublayer preserving `object-fit` `fill`, `contain`, `cover`, `none`,
/// and `scale-down`, and loading bundled `.mp4`/`.m4v` from `Contents/Resources/`.
final class SceneVideoView: NSView {
  var nodeId: UInt32
  var incarnation: UInt64 = 1
  private let playerLayer = AVPlayerLayer()
  private let snapshotStillLayer = CALayer()
  private var player: AVQueuePlayer?
  private var looper: AVPlayerLooper?
  private var currentItemObserver: NSKeyValueObservation?
  private var sizeObserver: NSKeyValueObservation?
  private var source = ""
  private var isBundled = false
  private var isPaused = true
  private var isLooping = false
  private var isMuted = true
  private var fit: UInt32 = 0
  private var resolvedAssetURL: URL?
  private var boxPaint: ExactScenePaint?
  var axHidden: Bool = false

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    layer?.masksToBounds = true
    snapshotStillLayer.contentsGravity = .resizeAspect
    snapshotStillLayer.actions = [
      "position": NSNull(), "bounds": NSNull(), "frame": NSNull(), "contents": NSNull(),
    ]
    playerLayer.videoGravity = .resizeAspect
    playerLayer.frame = bounds
    playerLayer.actions = ["position": NSNull(), "bounds": NSNull(), "frame": NSNull()]
    layer?.addSublayer(snapshotStillLayer)
    layer?.addSublayer(playerLayer)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneVideoView programmatically")
  }

  deinit {
    teardown()
  }

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    incarnation &+= 1
    teardown()
    source = ""
    resolvedAssetURL = nil
    boxPaint = nil
    snapshotStillLayer.contents = nil
    layer?.backgroundColor = nil
    layer?.cornerRadius = 0
    layer?.borderWidth = 0
    layer?.borderColor = nil
    isBundled = false
    isPaused = true
    isLooping = false
    isMuted = true
    fit = 0
    axHidden = false
    setAccessibilityLabel(nil)
    setAccessibilityIdentifier("")
    appearance = nil
  }

  private func teardown() {
    currentItemObserver?.invalidate()
    currentItemObserver = nil
    sizeObserver?.invalidate()
    sizeObserver = nil
    looper?.disableLooping()
    looper = nil
    player?.pause()
    player?.removeAllItems()
    playerLayer.player = nil
    player = nil
  }

  func configure(
    source: String, flags: UInt32, fit: UInt32, label: String, paint: ExactScenePaint? = nil
  ) {
    let paused = (flags & (1 << 0)) != 0
    let loop = (flags & (1 << 1)) != 0
    let muted = (flags & (1 << 2)) != 0
    let bundled = (flags & (1 << 4)) != 0

    boxPaint = paint
    applyBoxChrome()
    setAccessibilityLabel(label.isEmpty ? nil : label)
    setAccessibilityRole(.group)
    if self.fit != fit {
      self.fit = fit
      updateVideoLayout()
    }
    let sourceChanged = self.source != source || self.isBundled != bundled
    let loopChanged = self.isLooping != loop
    self.isPaused = paused
    self.isLooping = loop
    self.isMuted = muted
    if sourceChanged || loopChanged {
      self.source = source
      self.isBundled = bundled
      rebuildPlayer()
    } else if let player {
      player.isMuted = muted
      if paused { player.pause() } else { player.play() }
    }
  }

  private func applyBoxChrome() {
    guard let layer else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    if let p = boxPaint {
      let dark = macViewIsDark(self)
      let bg = dark ? p.background_dark : p.background_light
      layer.backgroundColor = (bg & 255) != 0 ? packedNSColor(bg).cgColor : nil
      let r = min(CGFloat(max(0, p.top_left_x)), min(bounds.width, bounds.height) * 0.5)
      layer.cornerRadius = r
      layer.cornerCurve = .continuous
      let bw = CGFloat(max(p.top, max(p.right, max(p.bottom, p.left))))
      layer.borderWidth = bw
      let bc = dark ? p.top_dark : p.top_light
      layer.borderColor = (bw > 0 && (bc & 255) != 0) ? packedNSColor(bc).cgColor : nil
    } else {
      layer.backgroundColor = nil
      layer.cornerRadius = 0
      layer.borderWidth = 0
      layer.borderColor = nil
    }
    layer.masksToBounds = true
  }

  /// Populate `snapshotStillLayer` synchronously with the current (or first) decoded video frame
  /// before `NSView.cacheDisplay` runs, since macOS `AVPlayerLayer` IOSurface frames are not
  /// captured by software `cacheDisplay` (`Wave 5c V1`).
  func prepareForSnapshot() {
    applyBoxChrome()
    guard let url = resolvedAssetURL, url.isFileURL else {
      snapshotStillLayer.contents = nil
      return
    }
    let asset = AVURLAsset(url: url)
    let gen = AVAssetImageGenerator(asset: asset)
    gen.appliesPreferredTrackTransform = true
    gen.requestedTimeToleranceBefore = .zero
    gen.requestedTimeToleranceAfter = CMTime(seconds: 0.25, preferredTimescale: 600)
    let at = player?.currentTime() ?? .zero
    let targetTime = at.isValid && at.isNumeric && at.seconds > 0 ? at : .zero
    if let cg = try? gen.copyCGImage(at: targetTime, actualTime: nil) {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      snapshotStillLayer.contents = cg
      updateVideoLayout()
      CATransaction.commit()
    }
  }

  private func resolveURL() -> URL? {
    guard !source.isEmpty else { return nil }
    if !isBundled {
      guard let url = URL(string: source),
        let scheme = url.scheme?.lowercased(),
        scheme == "https" || scheme == "http",
        let host = url.host, !host.isEmpty
      else { return nil }
      return url
    }
    var rel = source.trimmingCharacters(in: .whitespacesAndNewlines)
    while rel.hasPrefix("./") { rel.removeFirst(2) }
    while rel.hasPrefix("/") { rel.removeFirst() }
    guard !rel.isEmpty, !rel.contains("\\"), !rel.contains("%") else { return nil }
    let segments = rel.split(separator: "/", omittingEmptySubsequences: false)
    guard
      !segments.contains(where: {
        $0.isEmpty || $0 == "." || $0 == ".." || $0.hasPrefix(".")
      })
    else { return nil }
    let lower = rel.lowercased()
    guard lower.hasSuffix(".mp4") || lower.hasSuffix(".m4v") else { return nil }
    guard let resDir = Bundle.main.resourceURL else { return nil }
    let path = rel.hasPrefix("assets/") ? rel : "assets/\(rel)"
    let assetsRoot =
      resDir
      .appendingPathComponent("assets")
      .resolvingSymlinksInPath()
      .standardizedFileURL
    let candidate =
      resDir
      .appendingPathComponent(path)
      .resolvingSymlinksInPath()
      .standardizedFileURL
    guard candidate.path.hasPrefix(assetsRoot.path + "/") else { return nil }
    return FileManager.default.fileExists(atPath: candidate.path) ? candidate : nil
  }

  private func observeItem(_ item: AVPlayerItem?) {
    sizeObserver?.invalidate()
    sizeObserver = nil
    guard let item else { return }
    sizeObserver = item.observe(\.presentationSize, options: [.initial, .new]) { [weak self] _, _ in
      DispatchQueue.main.async { self?.updateVideoLayout() }
    }
  }

  private func rebuildPlayer() {
    teardown()
    snapshotStillLayer.contents = nil
    resolvedAssetURL = resolveURL()
    guard let url = resolvedAssetURL else { return }
    let item = AVPlayerItem(url: url)
    let queuePlayer = AVQueuePlayer()
    queuePlayer.isMuted = isMuted
    if isLooping {
      looper = AVPlayerLooper(player: queuePlayer, templateItem: item)
    } else {
      queuePlayer.insert(item, after: nil)
    }
    player = queuePlayer
    playerLayer.player = queuePlayer
    currentItemObserver = queuePlayer.observe(\.currentItem, options: [.initial, .new]) {
      [weak self] qPlayer, _ in
      DispatchQueue.main.async {
        guard let self, self.player === qPlayer else { return }
        self.observeItem(qPlayer.currentItem)
      }
    }
    updateVideoLayout()
    if !isPaused { queuePlayer.play() }
  }

  override func layout() {
    super.layout()
    updateVideoLayout()
  }

  private func updateVideoLayout() {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    let natural = player?.currentItem?.presentationSize ?? .zero
    let hasIntrinsic =
      natural.width > 0 && natural.height > 0 && natural.width.isFinite && natural.height.isFinite
    let centeredIntrinsicFrame = CGRect(
      x: bounds.midX - natural.width * 0.5,
      y: bounds.midY - natural.height * 0.5,
      width: natural.width,
      height: natural.height)
    switch fit {
    case 1:  // fill
      playerLayer.videoGravity = .resize
      playerLayer.frame = bounds
      snapshotStillLayer.contentsGravity = .resize
      snapshotStillLayer.frame = bounds
    case 3:  // cover
      playerLayer.videoGravity = .resizeAspectFill
      playerLayer.frame = bounds
      snapshotStillLayer.contentsGravity = .resizeAspectFill
      snapshotStillLayer.frame = bounds
    case 4:  // none (natural unscaled points centered and clipped to bounds)
      playerLayer.videoGravity = .resizeAspect
      playerLayer.frame = hasIntrinsic ? centeredIntrinsicFrame : bounds
      snapshotStillLayer.contentsGravity = .center
      snapshotStillLayer.frame = bounds
    case 5:  // scale-down
      playerLayer.videoGravity = .resizeAspect
      if hasIntrinsic && natural.width <= bounds.width && natural.height <= bounds.height {
        playerLayer.frame = centeredIntrinsicFrame
        snapshotStillLayer.contentsGravity = .center
        snapshotStillLayer.frame = bounds
      } else {
        playerLayer.frame = bounds
        snapshotStillLayer.contentsGravity = .resizeAspect
        snapshotStillLayer.frame = bounds
      }
    default:  // contain
      playerLayer.videoGravity = .resizeAspect
      playerLayer.frame = bounds
      snapshotStillLayer.contentsGravity = .resizeAspect
      snapshotStillLayer.frame = bounds
    }
  }

  override func isAccessibilityElement() -> Bool {
    !axHidden && !(accessibilityLabel() ?? "").isEmpty
  }
}
