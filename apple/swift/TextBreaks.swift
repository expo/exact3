import CoreText
import Foundation

// Matches measurement_width in the Apple bridge
let minContentOffer = -Float.infinity

// Resolve min-content before asking UIKit for a size. A narrow sizeThatFits proposal
// can force breaks inside words. Tokenize the whole paragraph so a change of font
// inside a word never introduces a break.
func textLayoutWidth(_ offer: Float, _ content: @autoclosure () -> CFAttributedString?) -> Float {
  guard offer == minContentOffer else { return offer }
  guard let content = content(), let text = CFAttributedStringGetString(content) else { return 0 }
  let length = CFStringGetLength(text)
  guard length > 0 else { return 0 }
  guard
    let breaks = CFStringTokenizerCreate(
      nil, text, CFRange(location: 0, length: length), kCFStringTokenizerUnitLineBreak, nil)
  else { return .infinity }
  let typesetter = CTTypesetterCreateWithAttributedString(content)
  var widest = 0.0
  while CFStringTokenizerAdvanceToNextToken(breaks).rawValue != 0 {
    var range = CFStringTokenizerGetCurrentTokenRange(breaks)
    // A line break consumes its trailing spaces. Nonbreaking spaces stay with the text.
    while range.length > 0 {
      let unit = CFStringGetCharacterAtIndex(text, range.location + range.length - 1)
      guard unit == 0x20 || (0x09...0x0D).contains(unit) || unit == 0x200B else { break }
      range.length -= 1
    }
    guard range.length > 0 else { continue }
    let line = CTTypesetterCreateLine(typesetter, range)
    widest = max(widest, CTLineGetTypographicBounds(line, nil, nil, nil))
  }
  return Float(ceil(widest))
}
