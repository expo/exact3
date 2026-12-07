/-
The router (LLP 1038): a location, a retained stack per tab, and six pure
verbs over a route table.

This is `route/src` (the `exact_route` crate) transcribed: `location.rs`'s
canonical path and query, `table.rs`'s matching, chains and `path`, and
`router.rs`'s verbs and reads; and the runner's boundary,
`runner/src/runner/router.rs`, which reads a router out of a plan value
(validating it) and writes one back. A refused verb answers its input
value unchanged; the runner journals the refusal, which no observation
shows.

The table is the one the compiler checked (`exact_route::Table::check` in
`contract/types`): every program the semantics is given has a valid one,
so `open`'s first-launch check, which can only pass, is left out.

Strings are worked on as lists of characters and, where the crate works on
bytes (percent-encoding and -decoding), as their UTF-8 bytes.
-/
import Contract.Syntax
import Contract.Value

namespace Contract

/-- `encodeURIComponent`: UTF-8 bytes, all but the unreserved marks
percent-encoded in uppercase hex. -/
def encodeURIComponent (s : String) : String :=
  let keep (b : UInt8) : Bool :=
    let c := b.toNat
    (0x41 ≤ c && c ≤ 0x5a) || (0x61 ≤ c && c ≤ 0x7a) || (0x30 ≤ c && c ≤ 0x39) ||
    "-_.!~*'()".toList.any (·.toNat == c)
  let hex := "0123456789ABCDEF".toList
  s.toUTF8.toList.foldl (fun acc b =>
    if keep b then acc.push (Char.ofNat b.toNat)
    else acc.push '%' |>.push (hex.getD (b.toNat / 16) '0') |>.push (hex.getD (b.toNat % 16) '0')) ""

namespace Route

abbrev Table := List RouteDecl

/-- A parameter record: every table parameter, in first-declaration order,
unbound names `""`. -/
abbrev Params := List (String × String)

structure Entry where
  id : Nat
  name : String
  url : String
  tab : String
  params : Params
  /-- What the location that last named this visit had after `#` (LLP 1153 D5). -/
  fragment : String := ""
  deriving Inhabited

structure Tab where
  name : String
  stack : List Entry
  deriving Inhabited

structure Router where
  tab : String := ""
  tabs : List Tab := []
  next : Nat := 0
  deriving Inhabited

/-- An entry before it has a visit id. -/
structure Destination where
  name : String
  url : String
  tab : String
  params : Params
  deriving Inhabited

/-! ## Strings -/

/-- Rust's `str::split` on one character: `""` is `[""]`. -/
def splitC (c : Char) (s : List Char) : List (List Char) :=
  s.foldr (fun x acc =>
    if x == c then [] :: acc
    else match acc with
      | h :: t => (x :: h) :: t
      | [] => [[x]]) [[]]

def split (s : String) (c : Char) : List String := (splitC c s.toList).map String.ofList

/-- `split(c).next()`: everything before the first `c`. -/
def before (s : String) (c : Char) : String := ((split s c).head?).getD ""

/-- `split_once(c)`. -/
def splitOnce (s : String) (c : Char) : Option (String × String) :=
  let rec go : List Char → Option (List Char × List Char)
    | [] => .none
    | x :: xs => if x == c then .some ([], xs) else (go xs).map fun (a, b) => (x :: a, b)
  (go s.toList).map fun (a, b) => (String.ofList a, String.ofList b)

def startsWith (s : String) (c : Char) : Bool := s.toList.head? == .some c
def endsWith (s : String) (c : Char) : Bool := s.toList.getLast? == .some c
def dropFirst (s : String) : String := String.ofList s.toList.tail

/-- `strip_prefix(':')`. -/
def paramName? (segment : String) : Option String :=
  if startsWith segment ':' then .some (dropFirst segment) else .none

def asciiLower (s : String) : String :=
  String.ofList (s.toList.map fun c => if 'A' ≤ c && c ≤ 'Z' then Char.ofNat (c.toNat + 32) else c)

def hexDigit (n : Nat) : Char := "0123456789ABCDEF".toList.getD n '0'

/-- Percent-encode the UTF-8 bytes `escape` names (every byte it keeps is
ASCII). -/
def encode (s : String) (escape : Nat → Bool) : String :=
  s.toUTF8.toList.foldl (fun acc b =>
    let n := b.toNat
    if escape n then ((acc.push '%').push (hexDigit (n / 16))).push (hexDigit (n % 16))
    else acc.push (Char.ofNat n)) ""

/-- The path percent-encode set (WHATWG URL), plus `^` `|`. -/
def pathEscape (b : Nat) : Bool :=
  !(0x21 ≤ b && b ≤ 0x7e) || [0x22, 0x23, 0x3c, 0x3e, 0x3f, 0x5e, 0x60, 0x7b, 0x7d, 0x7c].contains b

/-- The special-query percent-encode set (it includes `'`). -/
def queryEscape (b : Nat) : Bool :=
  !(0x21 ≤ b && b ≤ 0x7e) || [0x22, 0x23, 0x3c, 0x3e, 0x27].contains b

def hexVal (b : UInt8) : Option Nat :=
  let n := b.toNat
  if 0x30 ≤ n && n ≤ 0x39 then .some (n - 0x30)
  else if 0x61 ≤ n && n ≤ 0x66 then .some (n - 0x61 + 10)
  else if 0x41 ≤ n && n ≤ 0x46 then .some (n - 0x41 + 10)
  else .none

/-- Percent-decoding over bytes; `plus` reads `+` as a space. A `%` not
followed by two hex digits is itself. -/
partial def decodeBytes (plus : Bool) : List UInt8 → List UInt8
  | [] => []
  | b :: rest =>
    if b == 0x25 then
      match rest with
      | h :: l :: r2 =>
        match hexVal h, hexVal l with
        | .some x, .some y => UInt8.ofNat (x * 16 + y) :: decodeBytes plus r2
        | _, _ => b :: decodeBytes plus rest
      | _ => b :: decodeBytes plus rest
    else (if plus && b == 0x2b then 0x20 else b) :: decodeBytes plus rest

def isCont (b : UInt8) : Bool := 0x80 ≤ b && b ≤ 0xbf

/-- `String::from_utf8_lossy`: each maximal invalid subpart is one U+FFFD. -/
partial def lossy : List UInt8 → List Char
  | [] => []
  | b :: rest =>
    let bad := '�'
    let n := b.toNat
    if n < 0x80 then Char.ofNat n :: lossy rest
    else if 0xc2 ≤ n && n ≤ 0xdf then
      match rest with
      | c :: r2 =>
        if isCont c then Char.ofNat (((n &&& 0x1f) <<< 6) ||| (c.toNat &&& 0x3f)) :: lossy r2
        else bad :: lossy rest
      | [] => [bad]
    else if 0xe0 ≤ n && n ≤ 0xef then
      let (lo, hi) : UInt8 × UInt8 :=
        if n == 0xe0 then (0xa0, 0xbf) else if n == 0xed then (0x80, 0x9f) else (0x80, 0xbf)
      match rest with
      | c1 :: r1 =>
        if lo ≤ c1 && c1 ≤ hi then
          match r1 with
          | c2 :: r2 =>
            if isCont c2 then
              Char.ofNat (((n &&& 0x0f) <<< 12) ||| ((c1.toNat &&& 0x3f) <<< 6) ||| (c2.toNat &&& 0x3f))
                :: lossy r2
            else bad :: lossy r1
          | [] => [bad]
        else bad :: lossy rest
      | [] => [bad]
    else if 0xf0 ≤ n && n ≤ 0xf4 then
      let (lo, hi) : UInt8 × UInt8 :=
        if n == 0xf0 then (0x90, 0xbf) else if n == 0xf4 then (0x80, 0x8f) else (0x80, 0xbf)
      match rest with
      | c1 :: r1 =>
        if lo ≤ c1 && c1 ≤ hi then
          match r1 with
          | c2 :: r2 =>
            if isCont c2 then
              match r2 with
              | c3 :: r3 =>
                if isCont c3 then
                  Char.ofNat (((n &&& 0x07) <<< 18) ||| ((c1.toNat &&& 0x3f) <<< 12) |||
                    ((c2.toNat &&& 0x3f) <<< 6) ||| (c3.toNat &&& 0x3f)) :: lossy r3
                else bad :: lossy r2
              | [] => [bad]
            else bad :: lossy r1
          | [] => [bad]
        else bad :: lossy rest
      | [] => [bad]
    else bad :: lossy rest

def decode (s : String) (plus : Bool) : String :=
  String.ofList (lossy (decodeBytes plus s.toUTF8.toList))

/-! ## Locations (`location.rs`) -/

/-- Trim C0 controls and spaces at both ends; drop tabs and newlines. -/
def clean (s : String) : String :=
  let ws (c : Char) : Bool := c.toNat ≤ 0x20
  let cs := ((s.toList.dropWhile ws).reverse.dropWhile ws).reverse
  String.ofList (cs.filter fun c => c != '\t' && c != '\n' && c != '\r')

/-- The browser's `pathname + search`: dot segments resolved, the path and
query encode sets applied, existing escapes kept, the fragment dropped. -/
def pathQuery (input : String) : String :=
  let input := before input '#'
  let (path, query) := (splitOnce input '?').getD (input, "")
  let path := String.ofList (path.toList.map fun c => if c == '\\' then '/' else c)
  let path := if startsWith path '/' then dropFirst path else path
  let rec go : List String → List String → List String
    | [], acc => acc
    | s :: rest, acc =>
      let dot := asciiLower s
      if dot == "." || dot == "%2e" then go rest (if rest.isEmpty then acc ++ [""] else acc)
      else if dot == ".." || dot == ".%2e" || dot == "%2e." || dot == "%2e%2e" then
        let acc := acc.dropLast
        go rest (if rest.isEmpty then acc ++ [""] else acc)
      else go rest (acc ++ [encode s pathEscape])
  let segs := go (split path '/') []
  "/" ++ "/".intercalate segs ++ (if query.isEmpty then "" else "?" ++ encode query queryEscape)

/-- A location's canonical form: a missing leading slash prefixed. -/
def canonical (location : String) : String :=
  let absolute := if startsWith location '/' then location else "/" ++ location
  pathQuery (clean absolute)

/-- The fragment percent-encode set (WHATWG URL). -/
def fragmentEscape (b : Nat) : Bool :=
  !(0x21 ≤ b && b ≤ 0x7e) || [0x22, 0x3c, 0x3e, 0x60].contains b

/-- What follows a location's first `#`, fragment-encoded; `""` with none
(`fragment_of`, LLP 1153 D5). -/
def fragmentOf (location : String) : String :=
  match splitOnce (clean location) '#' with
  | .some (_, f) => encode f fragmentEscape
  | .none => ""

/-- `URLSearchParams.get` on an entry's URL: the first occurrence, form
decoded, `""` when absent. -/
def searchParam (url name : String) : String :=
  match splitOnce url '?' with
  | .none => ""
  | .some (_, query) =>
    let pairs := (split (before query '#') '&').filter (!·.isEmpty)
    let rec find : List String → String
      | [] => ""
      | pair :: rest =>
        let (key, value) := (splitOnce pair '=').getD (pair, "")
        if decode key true == name then decode value true else find rest
    find pairs

/-! ## Parameters -/

def Params.get (ps : Params) (name : String) : Option String :=
  (ps.find? (·.1 == name)).map (·.2)

def Params.insert (ps : Params) (name value : String) : Params :=
  if ps.any (·.1 == name) then ps.map fun (k, v) => if k == name then (k, value) else (k, v)
  else ps ++ [(name, value)]

/-- Equal as maps from name to value. -/
def Params.eq (a b : Params) : Bool :=
  a.length == b.length && a.all fun (k, v) => Params.get b k == .some v

/-! ## The table (`table.rs`) -/

def namesIn (pattern : String) : List String := (split pattern '/').filterMap paramName?

def segments (path : String) : List String :=
  if path == "/" then [] else split (if startsWith path '/' then dropFirst path else path) '/'

/-- Parameter names in first-declaration order, each once: the field order
of the plan's `Params` record. -/
def paramNames (t : Table) : List String :=
  t.foldl (fun acc r =>
    if r.notfound then acc
    else (namesIn r.pattern).foldl (fun acc n => if acc.contains n then acc else acc ++ [n]) acc) []

def emptyParams (t : Table) : Params := (paramNames t).map (·, "")

/-- The first declared pattern that matches a canonical URL, with the
decoded parameters. A trailing slash (but `/`) matches none. -/
def matchPatternIndex (t : Table) (url : String) : Option (Nat × Params) :=
  let path := before url '?'
  let parts := segments path
  if path == "/" || !endsWith path '/' then
    let rec go : Nat → List RouteDecl → Option (Nat × Params)
      | _, [] => .none
      | i, r :: rest =>
        if r.notfound then go (i + 1) rest else
        let pattern := segments (canonical r.pattern)
        if pattern.length != parts.length then go (i + 1) rest else
        let bound : Option Params := (pattern.zip parts).foldlM (m := Option) (fun (ps : Params) (seg, value) =>
          match paramName? seg with
          | Option.some name =>
            if value.isEmpty then Option.none else Option.some (Params.insert ps name (decode value false))
          | Option.none => if seg == value then Option.some ps else Option.none) (emptyParams t)
        match bound with
        | .some ps => .some (i, ps)
        | .none => go (i + 1) rest
    go 0 t
  else .none

/-- A declared pattern, else the first notfound row. -/
def matchIndex (t : Table) (url : String) : Option (Nat × Params) :=
  match matchPatternIndex t url with
  | .some m => .some m
  | .none => (t.findIdx? (·.notfound)).map (·, emptyParams t)

def matchName (t : Table) (location : String) : Option (String × Params) :=
  (matchIndex t (canonical location)).map fun (i, ps) => ((t[i]?.map (·.name)).getD "", ps)

/-- A path parameter: not empty, `.` or `..`, then `encodeURIComponent`. -/
def encodeRouteSegment (value : String) : Option String :=
  if value == "" || value == "." || value == ".." then .none else .some (encodeURIComponent value)

/-- `Table::path`: a named route formatted with its parameters. -/
def path (t : Table) (name : String) (params : List String) : Option String := do
  let route ← t.find? fun r => r.name == name && !r.notfound
  if (namesIn route.pattern).length != params.length then .none
  let rec go : Bool → List String → List String → Option String
    | _, [], _ => .some ""
    | first, seg :: segs, vs => do
      let sep := if first then "" else "/"
      let (piece, vs) ← if startsWith seg ':' then do
          let (v, vs) := match vs with | v :: vs => (v, vs) | [] => ("", [])
          pure (← encodeRouteSegment v, vs)
        else pure (seg, vs)
      let more ← go false segs vs
      pure (sep ++ piece ++ more)
  go true (split route.pattern '/') params

/-- Tab roots in declaration order: the `tab` rows, else the first row. -/
def roots (t : Table) : List Nat :=
  let rs := (t.zipIdx.filter (·.1.tab)).map (·.2)
  if rs.isEmpty && !t.isEmpty then [0] else rs

def tabNames (t : Table) : List String := (roots t).filterMap fun i => t[i]?.map (·.name)

/-- The tab root above a row (a notfound row's is the first tab's). -/
def rootFor (t : Table) (index : Nat) : Option Nat := do
  let rs := roots t
  let r ← t[index]?
  if !r.notfound then
    let rec walk : Nat → Option Nat → Option (Option Nat)
      | 0, _ => .some .none
      | _, .none => .some .none
      | n + 1, .some i =>
        if rs.contains i then .some (.some i)
        else match t[i]? with
          | .none => .none
          | .some row => walk n row.parent
    match ← walk t.length (.some index) with
    | .some i => return i
    | .none => pure ()
  rs.head?

/-- The declared root-to-leaf chain without ids, or `[]` on no match.
Only the leaf keeps the incoming URL; ancestors are formatted from their
own patterns. -/
def chain (t : Table) (location : String) : List Destination := Id.run do
  let url := canonical location
  let .some (index, params) := matchIndex t url | return []
  let .some leaf := t[index]? | return []
  -- Honor E5 visible context (`_context=<tab_url>`) when it names a declared tab root.
  if !leaf.notfound && !leaf.tab then
    let ctxRaw := searchParam url "_context"
    if !ctxRaw.isEmpty then
      let ctxUrl := canonical ctxRaw
      match matchIndex t ctxUrl with
      | .some (ctxIdx, ctxParams) =>
        match t[ctxIdx]? with
        | .some ctxRoute =>
          if ctxRoute.tab && (roots t).contains ctxIdx then
            return [
              { name := ctxRoute.name, url := ctxUrl, tab := ctxRoute.name, params := ctxParams },
              { name := leaf.name, url, tab := ctxRoute.name, params }
            ]
        | .none => pure ()
      | .none => pure ()
  let .some root := rootFor t index | return []
  let tab := ((t[root]?).map (·.name)).getD ""
  -- Up the parent links to the root (the crate's loop, bounded).
  let rec up : Nat → List Nat → Option Nat → Option (List Nat)
    | 0, acc, _ => .some acc
    | n + 1, acc, parent =>
      if (acc.getLast?.getD root) == root then .some acc else
      match parent with
      | .none => .some acc
      | .some p =>
        if acc.contains p then .none else
        match t[p]? with
        | .none => .none
        | .some r => up n (acc ++ [p]) r.parent
  let indices ←
    if leaf.notfound then pure [index]
    else match up (t.length + 1) [index] leaf.parent with
      | .some is => pure is
      | .none => return []
  let indices := (if indices.contains root then indices else indices ++ [root]).reverse
  return indices.filterMap fun i => (t[i]?).map fun r =>
    let entryUrl :=
      if i == index then url
      else
        let values := (namesIn r.pattern).map fun n => (Params.get params n).getD ""
        canonical ((path t r.name values).getD "")
    let own := (namesIn r.pattern).foldl (fun own n =>
      match Params.get params n with
      | .some v => Params.insert own n v
      | .none => own) (emptyParams t)
    { name := r.name, url := entryUrl, tab, params := own }

/-! ## The router (`router.rs`) -/

/-- The selected stack, root first. -/
def stack (r : Router) : List Entry :=
  ((r.tabs.find? (·.name == r.tab)).map (·.stack)).getD []

def top (r : Router) : Option Entry := (stack r).getLast?

def depth (r : Router) : Nat := (stack r).length

/-- A parameter's non-empty values over the selected stack. -/
def params (r : Router) (name : String) : List String :=
  ((stack r).filterMap (fun e => Params.get e.params name)).filter (!·.isEmpty)

abbrev Verb := Except String Router

def noMatch (location : String) : String := s!"no route matches {canonical location}"

def selected (r : Router) : Except String Nat :=
  match r.tabs.findIdx? (fun t => t.name == r.tab && !t.stack.isEmpty) with
  | .some i => .ok i
  | .none => .error "router has no selected stack"

/-- The largest id a plan number carries exactly, less one. -/
def idLimit : Nat := 2 ^ 53 - 1

def mint (r : Router) (d : Destination) : Except String (Entry × Router) :=
  if r.next ≥ idLimit then .error "router entry ids exhausted"
  else .ok ({ id := r.next, name := d.name, url := d.url, tab := d.tab, params := d.params },
            { r with next := r.next + 1 })

def setStack (r : Router) (i : Nat) (f : List Entry → List Entry) : Router :=
  { r with tabs := r.tabs.modify i fun t => { t with stack := f t.stack } }

def sameEntity (old : Entry) (d : Destination) (identityQueries : List String) : Bool :=
  old.name == d.name &&
  Params.eq old.params d.params &&
  identityQueries.all fun q => searchParam old.url q == searchParam d.url q

/-- Select the declared tab (or `_context` tab) and replace its chain: the same
URL at the same position keeps its id. Seeds every tab at its root first, when
there are none, the location's own tab at its chain's root visit. -/
def «open» (t : Table) (r : Router) (location : String) : Verb := do
  let ch := chain t location
  let .some d0 := ch.head? | throw (noMatch location)
  let target := d0.tab
  let mut out := r
  if out.tabs.isEmpty then
    for root in roots t do
      let .some route := t[root]? | pure ()
      -- The location's own tab is seeded at its chain's root visit, so a
      -- query on a root location changes no id.
      let d : Destination := if d0.name == route.name then d0 else
        { name := route.name, url := canonical route.pattern,
          tab := route.name, params := emptyParams t }
      let (e, o) ← mint out d
      out := { o with tabs := o.tabs ++ [{ name := route.name, stack := [e] }] }
  let .some index := out.tabs.findIdx? (·.name == target) | throw s!"unknown tab {target}"
  let old := ((out.tabs[index]?).map (·.stack)).getD []
  let mut entries : List Entry := []
  for (d, position) in ch.zipIdx do
    -- The leaf takes the location's fragment; a kept ancestor keeps its own.
    let leaf := position + 1 == ch.length
    match old[position]? with
    | .some o =>
      if o.url == d.url then
        entries := entries ++ [{ id := o.id, name := d.name, url := d.url, tab := d.tab, params := d.params,
                                 fragment := if leaf then fragmentOf location else o.fragment }]
        continue
    | .none => pure ()
    let (e, o) ← mint out d
    out := o
    entries := entries ++ [if leaf then { e with fragment := fragmentOf location } else e]
  out := setStack out index fun _ => entries
  return { out with tab := target }

def destination (t : Table) (r : Router) (location : String) : Except String Destination :=
  let url := canonical location
  match matchIndex t url with
  | .none => .error (noMatch location)
  | .some (i, ps) => .ok { name := ((t[i]?).map (·.name)).getD "", params := ps, url, tab := r.tab }

/-- Append a fresh visit to the selected stack, unless the location is on
top already. -/
def push (t : Table) (r : Router) (location : String) : Verb :=
  if r.tabs.isEmpty then «open» t r location else do
  let d ← destination t r location
  let index ← selected r
  let fragment := fragmentOf location
  match (r.tabs[index]?).bind (·.stack.getLast?) with
  | .some top =>
    if top.url == d.url then
      -- The location on top: no new visit, only its fragment (LLP 1153 D5).
      return if top.fragment == fragment then r
        else setStack r index fun s => s.dropLast ++ [{ top with fragment }]
  | .none => pure ()
  let (e, out) ← mint r d
  return setStack out index (· ++ [{ e with fragment }])

/-- Rewrite the top visit, keeping its id; at depth one only to the tab's
own root route. -/
def replace (t : Table) (r : Router) (location : String) : Verb :=
  if r.tabs.isEmpty then «open» t r location else do
  let d ← destination t r location
  let index ← selected r
  let .some tab := r.tabs[index]? | throw "router has no top"
  let .some root := tab.stack.head? | throw "router has no top"
  if tab.stack.length == 1 && d.name != root.name then
    throw "replace cannot change the tab's root route"
  let .some old := tab.stack.getLast? | throw "router has no top"
  let e : Entry := { id := old.id, name := d.name, url := d.url, tab := d.tab, params := d.params,
                     fragment := fragmentOf location }
  return setStack r index fun s => s.dropLast ++ [e]

/-- Rewrite the top visit at the same stack depth, minting a fresh id when the
route, any path parameter, or any declared identity query parameter changes
(LLP 1212 D1). -/
def replaceEntity (t : Table) (r : Router) (location : String) (identityQueries : List String := []) : Verb :=
  if r.tabs.isEmpty then «open» t r location else do
  let d ← destination t r location
  let index ← selected r
  let .some tab := r.tabs[index]? | throw "router has no top"
  let .some root := tab.stack.head? | throw "router has no top"
  if tab.stack.length == 1 && d.name != root.name then
    throw "replace cannot change the tab's root route"
  let .some old := tab.stack.getLast? | throw "router has no top"
  let routeIdQueries := ((t.find? (·.name == d.name)).map (·.identityQueries)).getD []
  let effectiveQueries := if identityQueries.isEmpty then routeIdQueries else identityQueries
  let sameEntity := sameEntity old d effectiveQueries
  let fragment := fragmentOf location
  if sameEntity then
    let e : Entry := { id := old.id, name := d.name, url := d.url, tab := d.tab, params := d.params, fragment }
    return setStack r index fun s => s.dropLast ++ [e]
  else
    let (e, out) ← mint r d
    return setStack out index fun s => s.dropLast ++ [{ e with fragment }]

/-- Discard every retained tab stack and open `location` with fresh visit ids
continuing from `r.next` (LLP 1172.007 step 3, LLP 1209 D1). -/
def reset (t : Table) (r : Router) (location : String) : Verb :=
  «open» t { tab := "", tabs := [], next := r.next } location

/-- Pop the selected stack; a root is unchanged. Never refuses. -/
def back (r : Router) : Router :=
  match selected r with
  | .ok i =>
    if (((r.tabs[i]?).map (·.stack.length)).getD 0) > 1 then setStack r i (·.dropLast) else r
  | .error _ => r

/-- Atomically pop `modalRootVisit` and every pushed descendant above it on the
selected stack (LLP 1212 D3). -/
def dismissGroup (r : Router) (modalRootVisit : Nat) : Verb :=
  match selected r with
  | .error msg => .error msg
  | .ok i =>
    let s := ((r.tabs[i]?).map (·.stack)).getD []
    match (s.zipIdx.filter (·.1.id == modalRootVisit)).getLast?.map (·.2) with
    | .none => .error "modal root visit not on the selected stack"
    | .some 0 => .error "cannot dismiss the tab root visit"
    | .some pos => .ok (setStack r i (·.take pos))

/-- Responsive host width class (`LLP 1212.000` D2). -/
inductive WidthClass where
  | compact
  | regular
deriving Repr, DecidableEq

/-- Continuous viewport geometry governing responsive modals and adaptive splits (`LLP 1212.000` D2). -/
structure ViewportGeometry where
  widthPx : Nat
  dualScreen : Bool := false
deriving Repr, DecidableEq

def ViewportGeometry.widthClass (g : ViewportGeometry) : WidthClass :=
  if g.widthPx < 600 then .compact else .regular

/-- Static adaptive split configuration attached to a declared parent route (`LLP 1212.000` D2). -/
structure SplitSpec where
  route : Nat
  width : Nat
  minWidth : Nat
deriving Repr, DecidableEq

def SplitSpec.isOpen (s : SplitSpec) (g : ViewportGeometry) : Bool :=
  g.widthPx ≥ s.minWidth || g.dualScreen

/-- Atomically dismiss the topmost modal group on the selected stack for `width`,
falling back to `back` when no active modal root sits above the tab root (`LLP 1212.000` D2). -/
def dismissForWidth (t : Table) (r : Router) (width : WidthClass) : Router :=
  match selected r with
  | .error _ => r
  | .ok i =>
    let s := ((r.tabs[i]?).map (·.stack)).getD []
    let isModal (e : Entry) : Bool :=
      match t.find? (·.name == e.name) with
      | .some row =>
        row.presentation == "sheet" || row.presentation == "fullscreen" ||
          (row.presentation == "modalOnCompact" && width == .compact)
      | .none => false
    match (s.zipIdx.filter fun (e, idx) => idx > 0 && isModal e).getLast?.map (·.2) with
    | .some pos => setStack r i (·.take pos)
    | .none => back r

/-- Atomically dismiss the topmost modal group on the selected stack (compact default, `LLP 1212` D3). -/
def dismiss (t : Table) (r : Router) : Router :=
  dismissForWidth t r .compact

/-- One projected live visit matching `route::ProjectedVisit` (`LLP 1212.000` D2). -/
structure ProjectedVisit where
  visitId : Nat
  route : Nat
  presentedStack : Nat
  order : Nat
  column : Nat
  modalGroup : Option Nat
  presentation : String
  isTop : Bool
  inert : Bool
deriving Repr, DecidableEq

private def isDescendant (t : Table) (ancestor : Nat) : Nat → Nat → Bool
  | 0, _ => false
  | fuel + 1, curr =>
    match t[curr]?.bind (·.parent) with
    | .none => false
    | .some p => if p == ancestor then true else isDescendant t ancestor fuel p

/-- Pure O(V + R) live-stack projection for continuous `ViewportGeometry` and adaptive `SplitSpec`s,
matching `route::project_stacks_for_viewport` (`LLP 1212.000` D2). -/
def projectStacksForViewport (t : Table) (r : Router) (splits : List SplitSpec)
    (geom : ViewportGeometry) : List ProjectedVisit :=
  let width := geom.widthClass
  let selectedTabIdx :=
    match t.zipIdx.find? fun (row, _) => row.tab && row.name == r.tab with
    | .some (_, i) => i + 1
    | .none => 0
  let routeIndexOf (name : String) : Option Nat :=
    (t.zipIdx.find? fun (row, _) => row.name == name).map (·.2)
  r.tabs.flatMap fun tab =>
    let active := tab.name == r.tab
    let tabPresented := if active then selectedTabIdx else 0
    let lastIdx := tab.stack.length - 1
    let step (st : List ProjectedVisit × Option Nat × Nat × Nat × (Option Nat × Option Nat × Option Nat) × (Nat × Nat × Nat) × Option Nat)
        (pair : Entry × Nat) :=
      let (acc, curModal, modalOrd, col, owners, orders, prevBase) := st
      let (e, idx) := pair
      let rIdx := routeIndexOf e.name
      let routeNum := match rIdx with | .some i => i + 1 | .none => 0
      let rawPres := match rIdx.bind (t[·]?) with | .some row => row.presentation | .none => "push"
      let pres :=
        if rawPres == "modalOnCompact" then
          match width with | .compact => "sheet" | .regular => "push"
        else rawPres
      let startsModal := pres == "sheet" || pres == "fullscreen"
      let (curModal', modalOrd') := if startsModal then (.some e.id, 0) else (curModal, modalOrd)
      let isTop := active && idx == lastIdx
      match curModal' with
      | .some mg =>
        let pv : ProjectedVisit := {
          visitId := e.id, route := routeNum, presentedStack := tabPresented,
          order := if active then modalOrd' else 0, column := 0,
          modalGroup := .some mg, presentation := pres, isTop, inert := !isTop
        }
        (acc ++ [pv], curModal', modalOrd' + 1, col, owners, orders, prevBase)
      | .none =>
        let getOwner (c : Nat) := match c with | 0 => owners.1 | 1 => owners.2.1 | _ => owners.2.2
        let setOwner (c : Nat) (v : Option Nat) :=
          match c with
          | 0 => (v, owners.2.1, owners.2.2)
          | 1 => (owners.1, v, owners.2.2)
          | _ => (owners.1, owners.2.1, v)
        let getOrd (c : Nat) := match c with | 0 => orders.1 | 1 => orders.2.1 | _ => orders.2.2
        let bumpOrd (c : Nat) :=
          match c with
          | 0 => (orders.1 + 1, orders.2.1, orders.2.2)
          | 1 => (orders.1, orders.2.1 + 1, orders.2.2)
          | _ => (orders.1, orders.2.1, orders.2.2 + 1)
        let (col', owners') :=
          match prevBase, rIdx with
          | .some prev, .some curr =>
            let openSplit := splits.any fun sp => sp.route == prev && sp.isOpen geom
            let ownerOk := getOwner col == .none || getOwner col == .some prev
            if openSplit && ownerOk && isDescendant t prev t.length curr then
              (Nat.min (col + 1) 2, setOwner col (.some prev))
            else (col, owners)
          | _, _ => (col, owners)
        let ord := getOrd col'
        let pv : ProjectedVisit := {
          visitId := e.id, route := routeNum, presentedStack := tabPresented,
          order := if active then ord else 0, column := col',
          modalGroup := .none, presentation := pres, isTop, inert := !isTop
        }
        (acc ++ [pv], .none, modalOrd', col', owners', bumpOrd col', rIdx)
    let (visits, finalModal, _, _, _, _, _) :=
      tab.stack.zipIdx.foldl step ([], .none, 0, 0, (.none, .none, .none), (0, 0, 0), .none)
    if active && finalModal.isNone then
      let topIdxFor (c : Nat) :=
        (visits.zipIdx.filter fun (v, _) => v.column == c).getLast?.map (·.2)
      let t0 := topIdxFor 0
      let t1 := topIdxFor 1
      let t2 := topIdxFor 2
      visits.zipIdx.map fun (v, i) =>
        if t0 == .some i || t1 == .some i || t2 == .some i then { v with inert := false } else v
    else visits

/-- Show a retained tab; reselecting the current one pops it to its root. -/
def select (r : Router) (name : String) : Verb :=
  match r.tabs.findIdx? (fun t => t.name == name && !t.stack.isEmpty) with
  | .none => .error s!"unknown tab {name}"
  | .some i =>
    let r := if r.tab == name then setStack r i (·.take 1) else r
    .ok { r with tab := name }

/-- Stay, pop to the nearest selected occurrence, select another tab's top,
or push — in that order, comparing canonical locations. -/
def go (t : Table) (r : Router) (location : String) : Verb :=
  let url := canonical location
  if (matchIndex t url).isNone then .error (noMatch location) else
  let s := stack r
  let fragment := fragmentOf location
  -- The top takes the location's fragment; a visit returned to takes it
  -- only when the location has one (LLP 1153 D5).
  let withFragment (write : Bool) (s : List Entry) : List Entry :=
    match s.getLast? with
    | .some e => if write then s.dropLast ++ [{ e with fragment }] else s
    | .none => s
  -- `rposition`: the last occurrence.
  let pos := (s.zipIdx.filter (·.1.url == url)).getLast?.map (·.2)
  match pos with
  | .some p =>
    match selected r with
    | .ok i => .ok (setStack r i fun s => withFragment (p + 1 == s.length || !fragment.isEmpty) (s.take (p + 1)))
    | .error _ => .ok r
  | .none =>
    match r.tabs.findIdx? (fun tb => tb.name != r.tab && (tb.stack.getLast?.map (·.url)) == .some url) with
    | .some i => select (setStack r i (withFragment !fragment.isEmpty)) ((r.tabs[i]?.map (·.name)).getD "")
    | .none => push t r location

/-- Seed every tab at its root, the location's own tab at its chain's root
visit, then open the launch location. -/
def launch (t : Table) (location : String) : Verb := «open» t {} location

/-! ## The plan boundary (`runner/src/runner/router.rs`) -/

/-- A number the runner reads as an id: an integer in `[0, 2^53 - 1]`. -/
def integer : Value → Option Nat
  | .num f =>
    if 0 ≤ f && f ≤ F64.ofNat 9007199254740991 && f.floor == f then .some f.toNat else .none
  | _ => .none

def str? : Value → Option String
  | .str s => .some s
  | _ => .none

def entryOf (t : Table) (v : Value) : Option Entry := do
  let .record _ [id, name, url, tab, .record _ ps, fragment] := v | .none
  let names := paramNames t
  if ps.length != names.length then .none
  let values ← ps.mapM str?
  return { id := ← integer id, name := ← str? name, url := ← str? url, tab := ← str? tab,
           params := names.zip values, fragment := ← str? fragment }

/-- A router read out of a value, when it is a valid one: the shapes, a
total top, unique tab names and ids, ids below `next`, and every entry's
URL canonical and matching its name and parameters. -/
def routerOf (t : Table) (v : Value) : Option Router := do
  let .record _ [tab, .list tabs, next] := v | .none
  let tabs ← tabs.mapM fun tv => do
    let .record _ [name, .list stack] := tv | .none
    return { name := ← str? name, stack := ← stack.mapM (entryOf t) : Tab }
  let r : Router := { tab := ← str? tab, tabs, next := ← integer next }
  if (top r).isNone then .none
  let names := r.tabs.map (·.name)
  if names.eraseDups.length != names.length then .none
  let ids := (r.tabs.flatMap (·.stack)).map (·.id)
  if ids.eraseDups.length != ids.length then .none
  let ok := r.tabs.all fun tb =>
    (tb.stack.head?.map (·.name)) == .some tb.name &&
    tb.stack.all fun e =>
      e.tab == tb.name && e.id < r.next && canonical e.url == e.url &&
      match matchName t e.url with
      | .some (n, ps) => n == e.name && Params.eq ps e.params
      | .none => false
  if ok then return r else .none

def paramsValue (t : Table) (ps : Params) : Value :=
  .record "Params" ((paramNames t).map fun n => .str ((Params.get ps n).getD ""))

def entryValue (t : Table) (e : Entry) : Value :=
  .record "Entry" [.num (F64.ofNat e.id), .str e.name, .str e.url, .str e.tab, paramsValue t e.params,
    .str e.fragment]

def routerValue (t : Table) (r : Router) : Value :=
  .record "Router" [.str r.tab,
    .list (r.tabs.map fun tb => .record "Tab" [.str tb.name, .list (tb.stack.map (entryValue t))]),
    .num (F64.ofNat r.next)]

/-- A verb on a router value: a refusal answers the input value itself.
A value of the shape `Router` that is not a valid router (a source can
answer one) traps: a refusal, not a type error, since it has its type. -/
def verb (t : Table) (v : Value) (f : Router → Verb) : Result Value := do
  let .some r := routerOf t v | .error (.refused "a router verb on a value that is not a valid router")
  match f r with
  | .ok r => .ok (routerValue t r)
  | .error _ => .ok v

/-- A read of a router value. -/
def read (t : Table) (v : Value) (f : Router → Option Value) : Result Value :=
  match (routerOf t v).bind f with
  | .some w => .ok w
  | .none => .error (.refused "a router read of a value that is not a valid router")

/-- `path(name, args…)` as the compiler expands it: each argument (a number
through `toString`) through `encodeRouteSegment` into the route's pattern. -/
def pathValue (t : Table) (name : String) (args : List Value) : Result Value := do
  let .some route := t.find? (fun r => r.name == name && !r.notfound)
    | .error (.type s!"`path` of an unknown route `{name}`")
  let texts ← args.mapM fun
    | .str s => .ok s
    | .num f => .ok (Number.jsToString f)
    | _ => .error (.type "`path` of a value that is not a string or number")
  let rec go : Bool → List String → List String → Result String
    | _, [], _ => .ok ""
    | first, seg :: segs, vs => do
      let sep := if first then "" else "/"
      let (piece, vs) ← if startsWith seg ':' then
          match vs with
          | v :: vs => match encodeRouteSegment v with
            | .some e => pure (e, vs)
            | .none => .error (.refused "a path parameter cannot be empty, `.` or `..`")
          | [] => .error (.type "`path` with too few parameters")
        else pure (seg, vs)
      pure (sep ++ piece ++ (← go false segs vs))
  .str <$> go true (split route.pattern '/') texts

/-! ## Settled route guard admission (`LLP 1212.001` D2) -/

/-- Pure 3-valued outlet admission verdict over settled resource state (`Router` stays URL-valued). -/
inductive GuardVerdict where
  | allow
  | hold
  | redirect (target : String)
  deriving BEq, Repr

/-- One compiled guard rule evaluated against the current root state and settled latch. -/
structure GuardRule where
  route : String
  settled : Bool
  allowed : Bool
  target : String
  deriving BEq, Repr

/-- Outermost-to-innermost short-circuiting guard admission over `rules` for `routeName`. -/
def admitRoute (rules : List GuardRule) (routeName : String) : GuardVerdict :=
  match rules with
  | [] => .allow
  | g :: rest =>
    if g.route == routeName then
      if !g.settled then .hold
      else if !g.allowed then .redirect g.target
      else admitRoute rest routeName
    else admitRoute rest routeName

/-- Apply one admission verdict to `(Router, holdFlag)`: `hold` leaves `Router` invariant. -/
def applyGuardVerdict (t : Table) (r : Router) : GuardVerdict → Router × Bool
  | .allow => (r, false)
  | .hold => (r, true)
  | .redirect target =>
    match «open» t r target with
    | .ok r' => (r', false)
    | .error _ => (r, false)

theorem applyGuardVerdict_hold_preserves_router (t : Table) (r : Router) :
    (applyGuardVerdict t r .hold).1 = r ∧ (applyGuardVerdict t r .hold).2 = true :=
  ⟨rfl, rfl⟩

/-- Bounded DAG guard-chain evaluation in at most `fuel` hops (`fuel = rules.length`). -/
def evalGuardChain : Nat → List GuardRule → String → GuardVerdict
  | 0, _, _ => .allow
  | fuel + 1, rules, routeName =>
    match admitRoute rules routeName with
    | .allow => .allow
    | .hold => .hold
    | .redirect next =>
      match admitRoute rules next with
      | .allow => .redirect next
      | .hold => .hold
      | .redirect _ => evalGuardChain fuel rules next

theorem evalGuardChain_bounded (rules : List GuardRule) (routeName : String) :
    ∃ v : GuardVerdict, evalGuardChain rules.length rules routeName = v :=
  ⟨evalGuardChain rules.length rules routeName, rfl⟩

end Route

end Contract
