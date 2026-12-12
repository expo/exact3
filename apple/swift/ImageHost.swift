import UIKit

extension SessionView {
  #if CANVAS
    func imageSource(_ snapshot: Snapshot, _ id: UInt32) -> String {
      stringBytes {
        exact_snapshot_side_text(snapshot.raw, SceneTable.imagesource.rawValue, UInt64(id), $0)
      }
    }

    func flushCanvasImageSizes() {
      if !pendingImageSizes.isEmpty { reportImageSizes() }
    }
  #endif

  func refreshImages() {
    for id in views.keys { imageFace(id) }
  }

  func currentImageSource(_ snapshot: Snapshot, _ id: UInt32) -> String {
    #if CANVAS
      imageSource(snapshot, id)
    #else
      stringBytes { exact_images_snapshot_source(snapshot.raw, id, $0) }
    #endif
  }

  func reportNaturalImageSize(
    id: UInt32, generation: UInt32, kind: UInt32, source: String, size: CGSize?
  ) {
    guard let applied = self.snapshot, let mounted = applied.node(id),
      mounted.generation == generation
    else { return }
    guard self.currentImageSource(applied, id) == source else { return }
    let current: ExactSceneImageSource? = applied.row(id, .imagesource)
    guard current?.kind == kind else { return }
    let r = ExactSceneNaturalImageSize(
      session: applied.header.session, revision: applied.header.revision, node: id,
      generation: mounted.generation, width: Float(size?.width ?? 0),
      height: Float(size?.height ?? 0), source_offset: 0, source_count: 0)
    self.pendingImageSizes[id] = (r, source)
    if !self.imageSizePosted {
      self.imageSizePosted = true
      DispatchQueue.main.async { [weak self] in self?.reportImageSizes() }
    }
    syncImageLoadSourceHook(self, id, generation, kind, source)
    if let size, size.width > 0, size.height > 0 {
      notifyImageLoadedHook(self, id, generation, kind, source, nil)
    }
  }

  func scheduleImagePriorityRebalance() {
    let hasDeferred = views.values.contains { ($0 as? SceneImageView)?.hasDeferredLazyLoad == true }
    guard !imageLoader.flights.isEmpty || hasDeferred, !imageLoader.priorityRebalancePending else {
      return
    }
    imageLoader.priorityRebalancePending = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.imageLoader.priorityRebalancePending = false
      let port = self.contentRect
      for case let view as SceneImageView in self.views.values
      where view.hasActiveImageInterest || view.hasDeferredLazyLoad {
        let frame = view.window != nil ? view.convert(view.bounds, to: self) : view.frame
        view.setImagePriority(
          classifyImagePriority(frame: frame, contentRect: port, inWindow: view.window != nil))
      }
    }
  }

  func resetRecycledImage(_ id: UInt32, _ view: UIView) {
    pendingImageSizes.removeValue(forKey: id)
    resetImageLoadHook(self, id)
    (view as? SceneImageView)?.resetRecycledImage()
  }

  func imageFace(_ id: UInt32) {
    guard let snapshot = snapshot, let n = snapshot.node(id),
      let view = views[id] as? SceneImageView
    else { return }
    let row: ExactSceneImageSource? = snapshot.row(id, .imagesource)
    #if DEVELOPMENT
      configuredImages.append(id)
    #endif
    configureImageMountProbe(view)
    let source = row == nil ? "" : currentImageSource(snapshot, id)
    let style: ExactSceneImageStyle? = snapshot.row(id, .imagestyle)
    #if COLOUR_SCOPES
      let tint: UIColor? = style.flatMap { style in
        guard style.tint == 1 else { return nil }
        return packedControlColour(style.light, style.dark)
      }
    #else
      let value = traitCollection.userInterfaceStyle == .dark ? style?.dark : style?.light
      let tint =
        style?.tint == 1
        ? value.map { n in
          UIColor(
            red: CGFloat(n >> 24 & 255) / 255, green: CGFloat(n >> 16 & 255) / 255,
            blue: CGFloat(n >> 8 & 255) / 255, alpha: CGFloat(n & 255) / 255)
        } : nil
    #endif
    #if !CANVAS
      let revision = snapshot.header.revision
    #endif
    let initialSize =
      (view.superview == nil || view.recycledImage || (n.frame.width > 0 && n.frame.height > 0))
      ? n.frame.size : nil
    view.recycledImage = false
    let lazy = n.flags & SceneFlag.imageLazy != 0
    let frameInHost = view.window != nil ? view.convert(view.bounds, to: self) : n.frame
    let mountPriority = classifyImagePriority(
      frame: frameInHost, contentRect: contentRect, inWindow: true)
    view.setImagePriority(
      lazy ? mountPriority : (mountPriority == .visible ? .visible : .lookahead))
    syncImageLoadSourceHook(self, id, n.generation, row?.kind ?? 0, source)
    view.configure(
      source: source, kind: row?.kind ?? 0, fit: style?.fit ?? 0, tint: tint,
      label: snapshot.name(id), loader: imageLoader, initialSize: initialSize, lazy: lazy
    ) { [weak self, weak view] size in
      guard let self = self, let view = view, self.views[id] === view else { return }
      #if CANVAS
        guard let applied = self.snapshot, let mounted = applied.node(id),
          mounted.generation == n.generation, self.imageSource(applied, id) == source
        else { return }
        let current: ExactSceneImageSource? = applied.row(id, .imagesource)
        guard current?.kind == row?.kind else { return }
        let r = ExactSceneNaturalImageSize(
          session: applied.header.session, revision: applied.header.revision, node: id,
          generation: mounted.generation, width: Float(size?.width ?? 0),
          height: Float(size?.height ?? 0), source_offset: 0, source_count: 0)
      #else
        let r = ExactSceneNaturalImageSize(
          session: snapshot.header.session, revision: revision, node: id, generation: n.generation,
          width: Float(size?.width ?? 0), height: Float(size?.height ?? 0), source_offset: 0,
          source_count: 0)
      #endif
      self.pendingImageSizes[id] = (r, source)
      if !self.imageSizePosted {
        self.imageSizePosted = true
        DispatchQueue.main.async { [weak self] in self?.reportImageSizes() }
      }
      if let size, size.width > 0, size.height > 0 {
        notifyImageLoadedHook(self, id, n.generation, view.loadedKind, source, view)
      }
    }
  }
  #if RESIDENT
    func releaseHeldImageReport() -> String? {
      guard let (held, source) = heldImageReport else { return nil }
      heldImageReport = nil
      var record = held
      record.session = 0
      pendingImageSizes[record.node] = (record, source)
      var refusal: String?
      reportImageSizes { refusal = $0 }
      return refusal
    }
  #endif
  private func reportImageSizes(onRefusal: (String) -> Void = { _ in }) {
    imageSizePosted = false
    #if CANVAS
      guard acknowledgement == nil, let snapshot else { return }
    #endif
    let pending = pendingImageSizes
    pendingImageSizes.removeAll()
    guard let session = session, !pending.isEmpty else { return }
    var arena: [UInt8] = []
    var records: [ExactSceneNaturalImageSize] = []
    for (record, source) in pending.values {
      var r = record
      r.source_offset = UInt32(arena.count)
      r.source_count = UInt32(source.utf8.count)
      arena.append(contentsOf: source.utf8)
      records.append(r)
    }
    let accepted = records.withUnsafeBufferPointer { rows in
      arena.withUnsafeBufferPointer { bytes in
        #if CANVAS
          exact_canvas_image_sizes(
            session, snapshot.raw, rows.baseAddress, rows.count, bytes.baseAddress, bytes.count)
        #else
          exact_images_sizes(session, rows.baseAddress, rows.count, bytes.baseAddress, bytes.count)
        #endif
      }
    }
    if !accepted {
      let error = sessionError()
      refuse(error)
      onRefusal(error)
    }
    take()
  }
}

@MainActor @inline(__always)
private func syncImageLoadSourceHook<T: UIView>(
  _: T, _: UInt32, _: UInt32, _: UInt32, _: String
) {}
@MainActor @inline(__always)
private func notifyImageLoadedHook<T: UIView>(
  _: T, _: UInt32, _: UInt32, _: UInt32, _: String, _: UIView?
) {}
@MainActor @inline(__always)
private func resetImageLoadHook<T: UIView>(_: T, _: UInt32) {}
