import AVFoundation
import UIKit

/// Native UIKit `<video>` player view (`LLP 1042`, `P9` opt-in link unit, `P12` session-scoped).
///
/// Hosts an `AVPlayerLayer` sublayer clipped to the view's bounds so `object-fit` modes
/// (`fill`, `contain`, `cover`, `none`, `scale-down`) size and clip the video accurately using
/// the current item's `presentationSize`, supports seamless looping via `AVQueuePlayer` +
/// `AVPlayerLooper`, dynamic `src` switching, dynamic `paused` / `muted` / `loop` / `object-fit`
/// updates, rounded-corner clipping from the painted layer, foreground resume, and clean teardown
/// on retirement/disposal.
final class SceneVideoView: UIView {
  private let playerLayer = AVPlayerLayer()
  private var player: AVQueuePlayer?
  private var looper: AVPlayerLooper?
  private var foregroundObserver: NSObjectProtocol?
  private var currentItemObserver: NSKeyValueObservation?
  private var presentationSizeObserver: NSKeyValueObservation?
  private var statusObserver: NSKeyValueObservation?
  private var source = ""
  private var isBundled = false
  private var isPaused = true
  private var isLooping = false
  private var isMuted = true
  private var fit: UInt32 = 0
  private var hasCornerClip = false
  private var audioSessionActivated = false

  override init(frame: CGRect) {
    super.init(frame: frame)
    isUserInteractionEnabled = false
    clipsToBounds = true
    playerLayer.videoGravity = .resizeAspect
    playerLayer.frame = bounds
    layer.addSublayer(playerLayer)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("init(coder:) has not been implemented")
  }

  // Never intercept touches unless a higher-level pressable/gesture host explicitly handles them.
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    nil
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    updateVideoLayout()
  }

  deinit {
    if let obs = foregroundObserver {
      NotificationCenter.default.removeObserver(obs)
      foregroundObserver = nil
    }
    clearItemObservers()
    currentItemObserver?.invalidate()
    currentItemObserver = nil
    looper?.disableLooping()
    looper = nil
    player?.pause()
    player?.removeAllItems()
    player = nil
  }

  var isAudiblyPlaying: Bool {
    !isPaused && !isMuted && player != nil
  }

  func configure(source: String, flags: UInt32, fit: UInt32, label: String) {
    let paused = (flags & (1 << 0)) != 0
    let loop = (flags & (1 << 1)) != 0
    let muted = (flags & (1 << 2)) != 0
    let bundled = (flags & (1 << 4)) != 0

    let axLabel = label.isEmpty ? nil : label
    if accessibilityLabel != axLabel {
      accessibilityLabel = axLabel
      isAccessibilityElement = axLabel != nil
    }

    if self.fit != fit {
      self.fit = fit
      updateVideoLayout()
    }

    let sourceChanged = self.source != source || self.isBundled != bundled
    let loopChanged = self.isLooping != loop
    let pausedChanged = self.isPaused != paused
    let mutedChanged = self.isMuted != muted
    let explicitResume = self.isPaused && !paused

    self.isPaused = paused
    self.isLooping = loop
    self.isMuted = muted

    if sourceChanged {
      self.source = source
      self.isBundled = bundled
      rebuildPlayer(seekTo: nil)
    } else if loopChanged && !source.isEmpty {
      let current = player?.currentTime()
      let validTime =
        (current != nil && current!.isValid && current!.isNumeric) ? current : nil
      rebuildPlayer(seekTo: validTime)
    } else if let player {
      if mutedChanged {
        player.isMuted = muted
      }
      if pausedChanged {
        if paused {
          player.pause()
        } else {
          if explicitResume && !loop, let item = player.currentItem {
            let dur = item.duration
            let cur = item.currentTime()
            if dur.isValid && dur.isNumeric && dur.seconds > 0 && cur.isValid && cur.isNumeric
              && cur.seconds >= dur.seconds - 0.05
            {
              player.seek(to: .zero)
            }
          }
          player.play()
        }
      }
    }
  }

  func clipCorners(from paintLayer: CALayer?, hasClipRect: Bool = false) {
    if hasClipRect {
      // `Style.clip` owns `self.layer.mask` when an `ExactSceneClipRect` is active (already
      // combining any rounded corners); never overwrite or clear that mask here.
      if hasCornerClip {
        hasCornerClip = false
        if self.layer.cornerRadius != 0 { self.layer.cornerRadius = 0 }
      }
      return
    }
    if let m = paintLayer?.mask as? CAShapeLayer, let p = m.path {
      let c = (self.layer.mask as? CAShapeLayer) ?? CAShapeLayer()
      (c.frame, c.contentsScale, c.path) = (m.frame, m.contentsScale, p)
      if self.layer.mask !== c { self.layer.mask = c }
      if self.layer.cornerRadius != 0 { self.layer.cornerRadius = 0 }
      hasCornerClip = true
    } else if let l = paintLayer, l.cornerRadius > 0 {
      if self.layer.mask != nil { self.layer.mask = nil }
      if self.layer.cornerRadius != l.cornerRadius { self.layer.cornerRadius = l.cornerRadius }
      if self.layer.cornerCurve != l.cornerCurve { self.layer.cornerCurve = l.cornerCurve }
      if self.layer.maskedCorners != l.maskedCorners { self.layer.maskedCorners = l.maskedCorners }
      hasCornerClip = true
    } else if hasCornerClip {
      (hasCornerClip, self.layer.cornerRadius, self.layer.mask) = (false, 0, nil)
    }
  }

  func resetRecycledVideo() {
    frame = .zero
    stop()
    source = ""
    isBundled = false
    isPaused = true
    isLooping = false
    isMuted = true
    fit = 0
    accessibilityLabel = nil
    isAccessibilityElement = false
    clipCorners(from: nil)
    updateVideoLayout()
  }

  func stop() {
    if let obs = foregroundObserver {
      NotificationCenter.default.removeObserver(obs)
      foregroundObserver = nil
    }
    clearItemObservers()
    currentItemObserver?.invalidate()
    currentItemObserver = nil
    looper?.disableLooping()
    looper = nil
    player?.pause()
    player?.removeAllItems()
    player = nil
    playerLayer.player = nil
    audioSessionActivated = false
    updateVideoLayout()
  }

  private func clearItemObservers() {
    presentationSizeObserver?.invalidate()
    presentationSizeObserver = nil
    statusObserver?.invalidate()
    statusObserver = nil
  }

  private func observeItem(_ item: AVPlayerItem?) {
    clearItemObservers()
    guard let item else {
      updateVideoLayout()
      return
    }
    presentationSizeObserver = item.observe(\.presentationSize, options: [.initial, .new]) {
      [weak self] observed, _ in
      DispatchQueue.main.async {
        guard let self, self.player?.currentItem === observed else { return }
        self.updateVideoLayout()
      }
    }
    statusObserver = item.observe(\.status, options: [.new]) { [weak self] observed, _ in
      DispatchQueue.main.async {
        guard let self, self.player?.currentItem === observed else { return }
        self.updateVideoLayout()
      }
    }
    updateVideoLayout()
  }

  /// Compute the `AVPlayerLayer` frame and video gravity for `fit` given `bounds` and the item's
  /// intrinsic `presentationSize`.
  ///
  /// Wire `fit` matches `SceneVideoMedia.fit`: 0 = default (`contain`), 1 = `fill`,
  /// 2 = `contain`, 3 = `cover`, 4 = `none`, 5 = `scale-down`.
  static func videoLayerLayout(
    fit: UInt32, bounds: CGRect, presentationSize: CGSize
  ) -> (frame: CGRect, gravity: AVLayerVideoGravity) {
    let hasIntrinsic =
      presentationSize.width > 0 && presentationSize.height > 0 && presentationSize.width.isFinite
      && presentationSize.height.isFinite
    let centeredIntrinsicFrame = CGRect(
      x: bounds.midX - presentationSize.width * 0.5,
      y: bounds.midY - presentationSize.height * 0.5,
      width: presentationSize.width,
      height: presentationSize.height)
    switch fit {
    case 1:
      return (bounds, .resize)
    case 3:
      return (bounds, .resizeAspectFill)
    case 4:
      if hasIntrinsic {
        return (centeredIntrinsicFrame, .resize)
      }
      return (bounds, .resizeAspect)
    case 5:
      if hasIntrinsic && presentationSize.width <= bounds.width
        && presentationSize.height <= bounds.height
      {
        return (centeredIntrinsicFrame, .resize)
      }
      return (bounds, .resizeAspect)
    default:
      return (bounds, .resizeAspect)
    }
  }

  private func updateVideoLayout() {
    let intrinsic = player?.currentItem?.presentationSize ?? .zero
    let layout = Self.videoLayerLayout(fit: fit, bounds: bounds, presentationSize: intrinsic)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    if playerLayer.videoGravity != layout.gravity {
      playerLayer.videoGravity = layout.gravity
    }
    if playerLayer.frame != layout.frame {
      playerLayer.frame = layout.frame
    }
    CATransaction.commit()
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
    else {
      return nil
    }
    let lower = rel.lowercased()
    guard lower.hasSuffix(".mp4") || lower.hasSuffix(".m4v") else { return nil }
    let path = rel.hasPrefix("assets/") ? rel : "assets/\(rel)"
    let assetsRoot = Bundle.main.bundleURL
      .appendingPathComponent("assets")
      .resolvingSymlinksInPath()
      .standardizedFileURL
    let candidate = Bundle.main.bundleURL
      .appendingPathComponent(path)
      .resolvingSymlinksInPath()
      .standardizedFileURL
    guard candidate.path.hasPrefix(assetsRoot.path + "/") else { return nil }
    if FileManager.default.fileExists(atPath: candidate.path) {
      return candidate
    }
    return nil
  }

  private func installForegroundObserverIfNeeded() {
    guard foregroundObserver == nil else { return }
    foregroundObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.willEnterForegroundNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      guard let self, !self.isPaused, let player = self.player else { return }
      player.play()
    }
  }

  private func rebuildPlayer(seekTo: CMTime?) {
    stop()
    guard let url = resolveURL() else { return }
    let item = AVPlayerItem(url: url)
    let queuePlayer = AVQueuePlayer()
    queuePlayer.actionAtItemEnd = .none
    queuePlayer.isMuted = isMuted
    if isLooping {
      looper = AVPlayerLooper(player: queuePlayer, templateItem: item)
    } else {
      queuePlayer.insert(item, after: nil)
    }
    player = queuePlayer
    playerLayer.player = queuePlayer
    currentItemObserver = queuePlayer.observe(\.currentItem, options: [.initial, .new]) {
      [weak self] player, _ in
      DispatchQueue.main.async {
        guard let self, self.player === player else { return }
        self.observeItem(player.currentItem)
      }
    }
    installForegroundObserverIfNeeded()
    if let seekTo {
      queuePlayer.seek(to: seekTo, toleranceBefore: .zero, toleranceAfter: .zero)
    }
    if isPaused {
      queuePlayer.pause()
    } else {
      queuePlayer.play()
    }
  }

  func ensurePlaybackAudioSessionIfAudible() {
    guard isAudiblyPlaying, !audioSessionActivated else { return }
    audioSessionActivated = true
    let session = AVAudioSession.sharedInstance()
    try? session.setCategory(.playback, options: [.mixWithOthers])
    try? session.setActive(true)
  }
}

extension SessionView {
  func syncVideoFace(_ id: UInt32) {
    guard let snapshot = snapshot,
      let view = views[id] as? SceneVideoView
    else { return }
    let row: ExactSceneVideoMedia? = snapshot.row(id, .videomedia)
    let source =
      row == nil
      ? ""
      : stringBytes {
        exact_snapshot_side_text(snapshot.raw, SceneTable.videomedia.rawValue, UInt64(id), $0)
      }
    view.configure(
      source: source,
      flags: row?.flags ?? 1,
      fit: row?.fit ?? 0,
      label: snapshot.name(id))
    view.ensurePlaybackAudioSessionIfAudible()
  }

  func clipVideoCorners(_ id: UInt32, _ layer: CALayer?) {
    let hasClipRect: Bool = (snapshot?.row(id, .cliprect) as ExactSceneClipRect?) != nil
    (views[id] as? SceneVideoView)?.clipCorners(from: layer, hasClipRect: hasClipRect)
  }

  func retireVideoView(_ view: UIView) {
    (view as? SceneVideoView)?.stop()
  }

  func resetRecycledVideoView(_ view: UIView) {
    (view as? SceneVideoView)?.resetRecycledVideo()
  }

  func disposeAllVideoViews() {
    for view in views.values { (view as? SceneVideoView)?.stop() }
  }
}
