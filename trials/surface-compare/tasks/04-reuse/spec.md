# Reuse: one stepper component, used three times

Build a booking summary from one reusable stepper.

- A stepper shows a label, its value as `<id>-value`, a button `<id>-less`
  (`−`) and a button `<id>-more` (`+`). `more` adds one; `less` takes one
  away but never below the stepper's minimum. A button `<id>-help` (`?`)
  shows or hides `<id>-hint` with `Tap + or − to change it.`; each
  stepper's hint is its own.
- Three steppers: `adults` (`Adults`, from 2, minimum 1), `children`
  (`Children`, from 0, minimum 0) and `rooms` (`Rooms`, from 1, minimum 1).
  The steppers own no booking state: the screen holds the three numbers.
- A reusable card titled `Summary` (`card-title`) wraps whatever is put in
  it; it holds `summary`, which reads `<adults + children> guests in
  <rooms> room` with an `s` after `room` when there is more than one.
