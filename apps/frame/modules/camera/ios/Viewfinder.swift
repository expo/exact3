import AVFoundation
import UIKit

final class Viewfinder: UIView {
  let preview = AVCaptureVideoPreviewLayer()
  let still = UIImageView()
  let grid = CAShapeLayer()
  let count = UILabel()
  private let marker = UIView()

  override init(frame: CGRect) {
    super.init(frame: frame)
    backgroundColor = .black
    clipsToBounds = true
    layer.cornerRadius = 26
    layer.cornerCurve = .continuous
    preview.videoGravity = .resizeAspectFill
    layer.addSublayer(preview)
    still.contentMode = .scaleAspectFill
    addSubview(still)
    grid.strokeColor = UIColor.white.withAlphaComponent(0.65).cgColor
    grid.lineWidth = 1 / traitCollection.displayScale
    layer.addSublayer(grid)
    count.font = .systemFont(ofSize: 96, weight: .bold)
    count.textColor = .white
    count.textAlignment = .center
    count.shadowColor = UIColor.black.withAlphaComponent(0.35)
    addSubview(count)
    marker.bounds.size = CGSize(width: 34, height: 34)
    marker.layer.borderWidth = 3
    marker.layer.borderColor = UIColor.white.cgColor
    marker.layer.cornerRadius = 17
    marker.layer.shadowColor = UIColor.black.cgColor
    marker.layer.shadowOpacity = 0.45
    marker.layer.shadowOffset = .zero
    marker.layer.shadowRadius = 3
    marker.isHidden = true
    addSubview(marker)
  }

  required init?(coder: NSCoder) { nil }

  var angle: CGFloat {
    switch window?.windowScene?.interfaceOrientation {
    case .landscapeLeft: 180
    case .landscapeRight: 0
    case .portraitUpsideDown: 270
    default: 90
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    preview.frame = bounds
    preview.connection?.align(angle)
    still.frame = bounds
    count.frame = bounds
    let path = UIBezierPath()
    for f in [1.0 / 3, 2.0 / 3] {
      path.move(to: CGPoint(x: bounds.width * f, y: 0))
      path.addLine(to: CGPoint(x: bounds.width * f, y: bounds.height))
      path.move(to: CGPoint(x: 0, y: bounds.height * f))
      path.addLine(to: CGPoint(x: bounds.width, y: bounds.height * f))
    }
    grid.frame = bounds
    grid.path = path.cgPath
    CATransaction.commit()
  }

  func mark(_ point: CGPoint, focus: Bool) {
    marker.layer.removeAllAnimations()
    marker.center = point
    marker.alpha = 1
    marker.isHidden = false
    if focus {
      UIView.animate(withDuration: 0.3, delay: 0.6, options: []) { self.marker.alpha = 0 }
    }
  }

  func clear() {
    marker.isHidden = true
    count.text = nil
  }

  /// Keep only the visible crop, in a known orientation and at display resolution.
  func freeze(_ image: UIImage) {
    let size = bounds.size
    let scale = max(size.width / image.size.width, size.height / image.size.height)
    let w = image.size.width * scale
    let h = image.size.height * scale
    let format = UIGraphicsImageRendererFormat()
    format.preferredRange = .standard
    format.opaque = true
    still.image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
      image.draw(in: CGRect(x: (size.width - w) / 2, y: (size.height - h) / 2, width: w, height: h))
    }
  }

  func sample(_ point: CGPoint) -> String? {
    guard let image = still.image?.cgImage, !bounds.isEmpty else { return nil }
    let scale = max(bounds.width / CGFloat(image.width), bounds.height / CGFloat(image.height))
    let x = CGFloat(image.width) / 2 + (point.x - bounds.midX) / scale
    let y = CGFloat(image.height) / 2 + (point.y - bounds.midY) / scale
    guard let region = image.cropping(to: CGRect(x: x - 2, y: y - 2, width: 5, height: 5)),
      let color = CGColorSpace(name: CGColorSpace.sRGB),
      let context = CGContext(
        data: nil, width: 1, height: 1, bitsPerComponent: 8,
        bytesPerRow: 4, space: color, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return nil }
    context.interpolationQuality = .high
    context.draw(region, in: CGRect(x: 0, y: 0, width: 1, height: 1))
    guard let pixel = context.data?.assumingMemoryBound(to: UInt8.self) else { return nil }
    return String(format: "#%02X%02X%02X", pixel[0], pixel[1], pixel[2])
  }
}
