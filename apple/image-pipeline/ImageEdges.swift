// LLP 1263.001 D2. This hook is linked only for images requesting extended paint.
#if os(macOS)
  import AppKit
  typealias EdgeView = NSView
  typealias EdgePhoto = NSView
#else
  import UIKit
  typealias EdgeView = UIView
  typealias EdgePhoto = UIImageView

  // Symbol alignment guides belong to text layout. Pin the actual image bounds.
  private final class SharpPhoto: UIImageView {
    override var alignmentRectInsets: UIEdgeInsets { .zero }
  }
#endif

// Measure the bands in the nearest scrolling or controller coordinate space.
// Only the background grows. The native content view follows the sharp box.
@MainActor
func mountImageEdges(_ box: SceneImageView, _ edges: UInt32) -> (EdgeView, EdgePhoto)? {
  guard #available(iOS 26, tvOS 26, visionOS 26, macOS 26, *),
    edges != 0, box.window != nil, var owner = box.superview
  else { return nil }
  #if os(macOS)
    while !(owner is NSScrollView), !(owner.nextResponder is NSViewController),
      owner !== box.window?.contentView, let parent = owner.superview
    {
      owner = parent
    }
    let background = NSBackgroundExtensionView()
    let photo = NSView()
    photo.wantsLayer = true
    photo.layer?.masksToBounds = true
    photo.setAccessibilityElement(false)
    background.setAccessibilityElement(false)
    let top = owner.topAnchor
    let right = owner.rightAnchor
    let bottom = owner.bottomAnchor
    let left = owner.leftAnchor
  #else
    while !(owner is UIScrollView), !(owner.next is UIViewController),
      let parent = owner.superview
    {
      owner = parent
    }
    let background = UIBackgroundExtensionView()
    background.isUserInteractionEnabled = false
    background.accessibilityElementsHidden = true
    let photo = SharpPhoto()
    photo.clipsToBounds = true
    let frame = (owner as? UIScrollView)?.frameLayoutGuide
    let top = frame?.topAnchor ?? owner.topAnchor
    let right = frame?.rightAnchor ?? owner.rightAnchor
    let bottom = frame?.bottomAnchor ?? owner.bottomAnchor
    let left = frame?.leftAnchor ?? owner.leftAnchor
  #endif
  background.automaticallyPlacesContentView = false
  background.contentView = photo
  background.translatesAutoresizingMaskIntoConstraints = false
  photo.translatesAutoresizingMaskIntoConstraints = false
  box.addSubview(background)
  let safe = owner.safeAreaLayoutGuide
  func band(_ bit: UInt32, _ gap: NSLayoutDimension, _ inset: NSLayoutDimension)
    -> NSLayoutConstraint
  {
    guard edges & bit != 0 else { return gap.constraint(equalToConstant: 0) }
    let constraint = gap.constraint(equalTo: inset)
    // Reparenting an ancestor detaches all constraints crossing the old owner.
    // Any one requested band lets the image detect this on the next layout.
    box.edgeBinding = constraint
    return constraint
  }
  NSLayoutConstraint.activate([
    band(
      1, background.topAnchor.anchorWithOffset(to: box.topAnchor),
      top.anchorWithOffset(to: safe.topAnchor)),
    band(
      2, box.rightAnchor.anchorWithOffset(to: background.rightAnchor),
      safe.rightAnchor.anchorWithOffset(to: right)),
    band(
      4, box.bottomAnchor.anchorWithOffset(to: background.bottomAnchor),
      safe.bottomAnchor.anchorWithOffset(to: bottom)),
    band(
      8, background.leftAnchor.anchorWithOffset(to: box.leftAnchor),
      left.anchorWithOffset(to: safe.leftAnchor)),
    photo.topAnchor.constraint(equalTo: box.topAnchor),
    photo.rightAnchor.constraint(equalTo: box.rightAnchor),
    photo.bottomAnchor.constraint(equalTo: box.bottomAnchor),
    photo.leftAnchor.constraint(equalTo: box.leftAnchor),
  ])
  return (background, photo)
}
