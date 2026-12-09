<!--
`contract vocab` with no name prints the card (LLP 1116.010 D1, LLP 1230.001 D3): what a builder looks up
one call at a time, in one read, at most 12 KB (`contract/cli/tests/it/vocab.rs` holds it). `card.rs`
generates it from the tables: the functions from the roster and the grammar, the parts from
`exact:content`'s calls, the steps from docs/recipes/tests.md, the agent's operations from
scripts/help.mjs, the symbols from the schema. This file holds what no table says, and a test checks it
against them: every tag, attribute and event named below exists, every function it rewrites exists, every
`contract` block parses as canonical Contract Slate v1 (`contract_slate::parse_module`) and compiles.

A section is `## name`. `functions`: `name: text` replaces that function's generated line, `name: (text)`
adds words to it. `tags`: `tag tag | attribute attribute | event event`, checked word by word. `how`: a
`### title`, its rule, one fence: canonical Slate v1 lines of an app without its frame (a test puts the
file-level lines, the component's and the view's in place, parses with `contract_slate`, and compiles it)
or `contract-test` (parsed); the `--flags` a rule names are checked against scripts/help.mjs.
-->

## intro
Look up: `contract vocab <name> …`; list: `--all`.

## functions
at: xs.at(i) -> T?  (-1 is last)
calendarDiff: calendarDiff(from, to, "years"|"months") -> int?  (YYYY-MM-DD)
clamp: clamp(x, lo, hi) -> int|float
concat: xs.concat(ys) -> T[]
filter: xs.filter(x => bool) -> T[]
flat: xs.flat() -> T[]
first: first(xs) -> T?
formatDate: formatDate(msOrDay, off, "medium"|"month-year"|"month-day"|"iso") -> string
formatDay: formatDay(then, now, off, "day"|"day-time"|"list"|"section") -> string
formatDecimal: (cents -> "12.34")
formatNumber: formatNumber(n, "compact"|"decimal"|"percent"|"currency", "USD"|d) -> string
formatTime: formatTime(ms, off, "short"|"2-digit") -> string  (off: min E of UTC)
frame: (def)
includes: s.includes(x) -> bool  (str/list)
indexOf: s.indexOf(x) -> int  (-1 none)
isEmpty: s.isEmpty() -> bool
join: xs.join(sep) -> string
length: xs.length -> int  (list; str: .scalars/.utf16Length/.utf8Bytes)
map: xs.map(x => U) -> U[]
measure: (def)
parseNumber: (none for "12px")
performanceNow: (ms since launch)
rangeFrame: (def)
reset: reset(r, url) -> Router
round: (half up)
scalars: s.scalars -> int
slice: s.slice(start, end?) -> str|list
sortBy: sortBy(xs, x => key, "desc"?) -> T[]  (stable)
t: t("key", name=val) -> string
toFixed: (literal digits)
toString: x.toString() -> string
utf16Length: s.utf16Length -> int
utf8Bytes: s.utf8Bytes -> int

## tags
view box row column main nav article aside section header footer hr table caption thead tbody tfoot tr th td dl dt dd | id testId role title tabindex | press hover keydown keyup focus blur contextmenu dblclick
text | markup | selectionchange
image | alt | load
button | disabled buttonStyle destructive | press
link | href | press
input | value type inputmode min max step maxlength placeholder enterkeyhint autocomplete autocapitalize autofocus disabled readonly checked name accept multiple | input change submit select selectionchange beforeinput
textarea | value placeholder maxlength enterkeyhint | input change select selectionchange beforeinput
select | value disabled | change
option | value
time | datetime format
progress | value max start end
list | listStyle virtualized refreshing scroll-start | reachstart reachend refresh
scroll | scrollTop navigationScroll keyboardDismissMode | scroll scrollend
dialog | closedby | cancel close

## rules
- Slate v1: 2-space `:` blocks, `fn` (pure) vs `def` (handler), `int`/`float` (`IntToFloat`), `"{expr}"`, `/-`, `?`, `state`/`persist`/`session`/`url`/`entry`, `load`/`send`/`start`, `style Name:` (`when env.reducedMotion:` / `when env.scheme == "dark":`), `preview`, `assert`.
- Event payload follows captured args: str (field/`select`/date), bool (checkbox), num (range), none (`press`/`submit`). `change=set(i.id)` calls `set(id, payload)`.

```contract
component App:
  state low: string = ""
  state on: bool = false
  def setLow(v: string):
    low = v
  def setOn(b: bool):
    on = b
  view:
    column:
      input(value=low, input=setLow, inputmode="decimal", min=-40, aria-label="Low")
      input(type="checkbox", checked=on, change=setOn, aria-label="On")
```
- `select(value=v, change=set)` holds `option("Label", value="x")`. Tabs: `row(role="tablist")` + `button(role="tab", aria-controls="p", aria-selected=…, press=…)`, panel `column(role="tabpanel", id="p")`; `routes nav:`, `tab`, `select(nav, name)`.
- `min`/`max`/`step` are numeric; `inputmode="decimal"` + negative `min` gives the pad its ± key.
- Sugar: `T?`, `x?.f`, `x ?? d`, `.find`/`.some`/`.every`, `&&`/`||`/`!`, view `let`, `style=[...]`, `api`, `assert`, `preview`.
- Symbols: `"symbol:<role>"` below (`symbol:sf/<name>` Apple-only).
- Not in Contract (`vocab <name>`): abs pow sqrt sort reduce contains padStart parseInt.

## how
### a second screen, a sheet
Route, not `if`; sheets use `navigationPresentation="modal"`, Cancel matches `navigationBack`.
```contract
routes nav:
  home "/":
    edit "/edit"
def open():
  go nav.edit
def close():
  back
def save():
  back
main(navigationKey="{nav.current.id}", navigationBack="back"):
  for e in stack(nav) key=e.id:
    if e.name == "home":
      column(navigationKey="{e.id}", position="absolute", inset=0):
        header:
          text("Notes", role="heading", aria-level=1)
          button("New", press=open)
    if e.name == "edit":
      column(navigationKey="{e.id}", navigationPresentation="modal", position="absolute", inset=0):
        header:
          button(id="back", press=close, aria-label="Cancel"):
            image("symbol:close")
          text("New", role="heading")
          button(press=save, buttonStyle="bordered-prominent", aria-label="Save"):
            image("symbol:checkmark")
```
### a confirmation
Confirm destructive actions (`aria-label`). Handlers run `press` + `command="close"`; Cancel omits `press`. Open via `command="show-modal"`.
```contract
state n: int = 1
def remove():
  n = 0
button("Remove", commandfor="remove", command="show-modal")
dialog(id="remove", role="alertdialog", aria-label="Delete it?"):
  button("Delete", press=remove, destructive=true, commandfor="remove", command="close")
  button("Cancel", commandfor="remove", command="close")
```
### a timer
`every(ms, act)` repeats; `after(ms, act)` once (`wait=frame|update|scrollend|idle`, `contract vocab timers`).
```contract
state now: float = 0.0
task tick mount:
  every(1000, step)
def step():
  now = performanceNow()
text("{now}")
```
### keeping a value
Root `persist` only (scalar/option/list, ≤ 16 KB); records use a source.
```contract
persist units key="units": string = "C"
```
### colour
Leave accent unsaid (app.forma); use roles: `label`/`secondary-label`, `secondary-background`, `secondary-fill`, `system-red`…. No hex.
```contract
main:
  text("Total", color="-exact-secondary-label")
  view(padding=12, background-color="-exact-secondary-background"):
    text("Over", color="-exact-system-red")
```
### reading and writing data
Group transport in `api`; match `load`/`send` with `ok`/`pending`/`err`. Controls auto-withdraw at send capacity (`!added.atCapacity`).
```contract
type Reply = {
  ok: bool
}
api store:
  url "https://api.example/items"
  source items() -> string[]:
    method "GET"
  source add(name: string) -> Reply:
    method "POST"
load items = store.items()
send added = store.add("Milk") refreshes items
def save():
  start added()
column:
  match items:
    ok xs:
      text(xs.join(", "))
    pending:
      text("Loading…")
    err e:
      text(e.message)
```
### a dated record
Read clock on write (`performanceNow()` starts at 0); `"iso"` is the day key, `formatDay` formats Today/Yesterday.
```contract
type Time = {
  epochAtZero: float
  utcOffset: int
}
state days: string[] = []
load time: Time = exactTime()
def log():
  if time.current:
    let at = time.value.epochAtZero + performanceNow()
    days = days.concat([formatDate(at, time.value.utcOffset, "iso")])
```
### a test, and verify
Tests start empty; `clock data`/`settle`/`held` land replies, `reload` keeps storage. `exact verify` checks screens (`exact verify ios` last; `--shots <dir>`).
```contract-test
test "a pick survives a relaunch"
  tap "pick"
  clock data
  reload
  expect text "n" == "1"
```
### composing a screen
One focal point; emphasis via `buttonStyle="filled"`. Search: `input(type="search")` in `header`. Empty lists: `EmptyState` with indented `button`.
```contract
use SummaryCard from "exact:content"
column(gap=16, padding=16):
  SummaryCard(label="Streak", value="12", detail="days in a row", progress=none, symbol=none)
  button("Log today", buttonStyle="filled")
```
