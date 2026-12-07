# Platform integration: copy an invite link

Build a screen that shares an invite link through the platform.

- `link` shows `https://example.com/invite/42`.
- A button `copy` with the text `Copy link`, labelled `Copy invite link`
  for assistive technology. Pressing it asks the platform to put the link on
  the clipboard (`copyText`) and to play the success haptic
  (`haptic("success")`), in that order, and shows `copied` with `Copied`.
- `copied` goes away by itself two seconds after the latest press: a press
  while it shows keeps it two seconds from that press.
- A button `open` with the text `Open in browser` asks the platform to open
  the link (`openURL`).
