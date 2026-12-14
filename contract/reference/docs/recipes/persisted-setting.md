# Recipe: a remembered setting

A setting the app keeps across launches — a tip percentage, °C or °F — is a root
`state` that ends in `persist` (LLP 1116 D5). There is no data module, grant or
JSON to write: the runner reads the store before the first frame and writes it
after every commit that changes the state.

```contract
component App
  state tipPercent = 18 persist
  state units = "C" persist
  action tip(p: number)
    tipPercent = p
  action unit(u: string)
    units = u
  view
    column padding=16 gap=12
      text "Tip" role="heading" aria-level=2
      row role="radiogroup" aria-label="Tip"
        for p in [15, 18, 20, 25] key=p
          button role="radio" aria-checked=(tipPercent == p) press=tip(p) testId=`tip-${p}` flex=1
            text `${p}%`
      text "Temperature" role="heading" aria-level=2
      row role="radiogroup" aria-label="Temperature"
        button role="radio" aria-checked=(units == "C") press=unit("C") testId="unit-c" flex=1
          text "°C"
        button role="radio" aria-checked=(units == "F") press=unit("F") testId="unit-f" flex=1
          text "°F"
```

The test, in `app.test.contract`. Each test starts from an empty store, as a
fresh install does; `reload` relaunches on the store the test has so far:

```contract-test
test "the settings survive a relaunch"
  tap "tip-20"
  tap "unit-f"
  reload
  expect state tipPercent == 20
  expect state units == "F"

test "a fresh install starts from the declared values"
  expect state tipPercent == 18
  expect state units == "C"
```

Run it with `exact test` (hostless, one fresh session per test). To drive it
interactively in a session, run `exact open /`, `exact press tip-20`, and
`exact show` (or `exact open web /` / `exact open ios /` against a host).

### Sharing browser settings across publications

List the root settings that need stable keys in `app.json`. Two same-origin apps can share them by declaring the same namespace, version and slot names. Omit `namespace` to use the app's own ID.

```json
{
  "web_settings": {
    "namespace": "org.example.editor",
    "version": 1,
    "slots": {
      "maximum": { "from": [{ "key": "editor:renderScale", "path": ["max"] }] },
      "factor": { "from": [{ "key": "editor:renderScale", "path": ["factor"] }] }
    }
  }
}
```

Declare `state maximum = 1 persist` and `state factor = 1 persist` in the root component. An old JSON value `{"max":1,"factor":0.75}` initializes each setting independently. The slot's type checks each imported value. Omit the path to import a whole value, or use an empty slot declaration to start from its Contract initializer. The first valid import is kept separately from explicit choices, so a stale page or a later import cannot replace a user's choice for an unchanged slot. A version change starts new keys.

What to know:

- **The first frame.** A kept value of the state's type replaces the declared one.
  A missing value keeps the declared one, and so does a value of another shape
  (the state's type changed since it was kept); `logs` names that one.
- **Where.** The page's `localStorage`, `UserDefaults` on Apple, a file on Linux, keyed by the
  state's name: renaming the state forgets it.
- **Only small settings.** A number, string or bool, or an option or list of one,
  at most 16 KB as JSON. `persist` on a record or a list of records is refused
  (`type-persist-type`): keep app data in a source. A child component's state
  cannot persist (`type-persist-child`): keep the setting in the root and pass it
  down as a prop.
- **A derive is never persisted.** Persist what it reads (`syntax-persist-derive`).
- **A choice of one value** is a `radiogroup` of radios, each `aria-checked` when it is
  the value: the platform's segmented control, the arrows moving it on the web. A
  `tablist` is for switching panels.
