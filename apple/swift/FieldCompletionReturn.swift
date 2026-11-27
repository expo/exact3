import UIKit

extension SessionView {
  @objc func textFieldShouldReturn(_ field: UITextField) -> Bool {
    fieldCompletion(field, .returnKey)
    return true
  }
}
