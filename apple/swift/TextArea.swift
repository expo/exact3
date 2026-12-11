import UIKit

/// Multiline `textarea` control backed by `UITextView` (`LLP 1245.000` S2).
///
/// Linked only when a plan declares a `textarea` (`P9`: `0 B` in `apps/hello`, `apps/shop`, and
/// `apps/caltrain`), counted honestly in `applier_lines`, and sharing controlled-value settlement,
/// IME `markedTextRange != nil` composition fencing, styling, and input/change/blur delivery with
/// `UITextField` via `TextInputView` (`P11`).
@MainActor
final class SceneTextArea: UITextView, TextInputView {
  private let placeholderLabel = UILabel()
  private var editingActive = false

  override init(frame: CGRect, textContainer: NSTextContainer?) {
    super.init(frame: frame, textContainer: textContainer)
    backgroundColor = .clear
    textContainerInset = UIEdgeInsets(top: 8, left: 6, bottom: 8, right: 6)
    self.textContainer.lineFragmentPadding = 4
    (isScrollEnabled, alwaysBounceVertical) = (true, false)
    (placeholderLabel.numberOfLines, placeholderLabel.textColor) = (0, .placeholderText)
    (placeholderLabel.isUserInteractionEnabled, placeholderLabel.isAccessibilityElement) = (
      false, false
    )
    addSubview(placeholderLabel)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create a SceneTextArea from scene revision state")
  }

  override var text: String! { didSet { syncPlaceholderVisibility() } }
  override var font: UIFont? {
    didSet {
      placeholderLabel.font = font
      setNeedsLayout()
    }
  }
  override var textAlignment: NSTextAlignment {
    didSet { placeholderLabel.textAlignment = textAlignment }
  }
  override var semanticContentAttribute: UISemanticContentAttribute {
    didSet { placeholderLabel.semanticContentAttribute = semanticContentAttribute }
  }
  override var textContainerInset: UIEdgeInsets { didSet { setNeedsLayout() } }

  override func layoutSubviews() {
    super.layoutSubviews()
    let pad = textContainer.lineFragmentPadding
    let inset = textContainerInset
    let availW = max(0, bounds.width - inset.left - inset.right - pad * 2)
    let size = placeholderLabel.sizeThatFits(
      CGSize(width: availW, height: .greatestFiniteMagnitude))
    placeholderLabel.frame = CGRect(
      x: inset.left + pad, y: inset.top, width: availW,
      height: min(size.height, max(0, bounds.height - inset.top - inset.bottom)))
  }

  func syncPlaceholderVisibility() {
    placeholderLabel.isHidden = !(text?.isEmpty ?? true) || (placeholderLabel.text?.isEmpty ?? true)
  }
  func setEditingActive(_ active: Bool) { editingActive = active }

  var textInputText: String {
    get { text ?? "" }
    set {
      if text != newValue { text = newValue }
      syncPlaceholderVisibility()
    }
  }
  var textInputIsEditing: Bool { editingActive || isFirstResponder }
  var textInputIsEnabled: Bool { isUserInteractionEnabled && isEditable }
  var textInputHost: SessionView? { delegate as? SessionView }
  var textInputIsSecure: Bool { isSecureTextEntry }
  func textInputResetRecycled() {
    editingActive = false
    isEditable = true
    isUserInteractionEnabled = true
    contentOffset = .zero
    textInputSetPlaceholder("", colour: nil)
  }
  func textInputApplyStyle(
    font: UIFont, adjustsFont: Bool, color: UIColor, alignment: NSTextAlignment?
  ) {
    (adjustsFontForContentSizeCategory, self.font, textColor) = (adjustsFont, font, color)
    if let alignment { textAlignment = alignment }
  }

  func textInputSetPlaceholder(_ value: String, colour: UIColor?) {
    placeholderLabel.text = value
    placeholderLabel.textColor = colour ?? .placeholderText
    placeholderLabel.font = font
    syncPlaceholderVisibility()
    setNeedsLayout()
  }

  func textInputApplyTraits(
    _ cap: UITextAutocapitalizationType, _ inputView: UIView?, _ kb: UIKeyboardType,
    _ ret: UIReturnKeyType, _ content: UITextContentType?, _ corr: UITextAutocorrectionType,
    _ spell: UITextSpellCheckingType, _ secure: Bool
  ) -> Bool {
    let changed =
      isFirstResponder
      && (textContentType != content || isSecureTextEntry != secure || keyboardType != kb
        || returnKeyType != ret || autocapitalizationType != cap || autocorrectionType != corr
        || spellCheckingType != spell)
    (autocapitalizationType, self.inputView, keyboardType, returnKeyType, textContentType) = (
      cap, inputView, kb, ret, content
    )
    (autocorrectionType, spellCheckingType, isSecureTextEntry) = (corr, spell, secure)
    return changed
  }

  func textInputApplyEnabled(_ enabled: Bool, editable: Bool, readonly: Bool) {
    let interactive = enabled && (editable || isScrollEnabled)
    if isUserInteractionEnabled != interactive { isUserInteractionEnabled = interactive }
    let canEdit = enabled && editable && !readonly
    if isEditable != canEdit { isEditable = canEdit }
  }
  func textInputRetireDelegate() { delegate = nil }
}

extension SessionView: UITextViewDelegate {
  func installTextArea(_ area: SceneTextArea) { area.delegate = self }
  func textView(
    _ textView: UITextView, shouldChangeTextIn _: NSRange, replacementText _: String
  ) -> Bool {
    guard let area = textView as? SceneTextArea else { return false }
    return textInputPermitsEdit(area, continuingComposition: true)
  }
  func textViewDidBeginEditing(_ textView: UITextView) {
    guard let area = textView as? SceneTextArea else { return }
    area.setEditingActive(true)
    textInputDidBegin(area)
  }
  func textViewDidChange(_ textView: UITextView) {
    guard let area = textView as? SceneTextArea else { return }
    area.syncPlaceholderVisibility()
    if listensToFieldEdits() { textInputDidEdit(area) }
  }
  func textViewDidChangeSelection(_ textView: UITextView) {
    guard let area = textView as? SceneTextArea else { return }
    textInputDidChangeSelection(area)
  }
  func textViewDidEndEditing(_ textView: UITextView) {
    guard let area = textView as? SceneTextArea else { return }
    area.setEditingActive(false)
    textInputDidEnd(area)
  }
}
