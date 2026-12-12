# Held-out layout geometry

This test-only crate runs the layout solvers against geometry in the public
[web-platform-tests](https://github.com/web-platform-tests/wpt). The Rust converter
uses neither the browser nor executable test scripts to compute geometry. A
separate browser replay checks the admitted files against the original harness.

Set `EXACT_WPT_DIR` to a checkout at the first line of
[`manifest.txt`](manifest.txt). To populate a fresh directory, run these
commands from the workspace root.

```sh
git init "$EXACT_WPT_DIR"
git -C "$EXACT_WPT_DIR" remote add wpt https://github.com/web-platform-tests/wpt.git
git -C "$EXACT_WPT_DIR" fetch --depth=1 --filter=blob:none wpt "$(head -n 1 layout/wpt/manifest.txt)"
git -C "$EXACT_WPT_DIR" sparse-checkout set resources fonts css/support css/CSS2 \
    css/css-flexbox css/css-grid css/css-sizing css/css-position css/css-align \
    css/css-box css/css-display css/css-values
git -C "$EXACT_WPT_DIR" checkout --detach FETCH_HEAD
```

The manifest pins the Git commit and SHA-256 of every selected file. For
each file in bytewise path order, the digest reads the UTF-8 relative path,
a zero byte, the content length as an unsigned 64-bit big-endian integer,
and the file contents. The same verified bytes supply the document and
its local dependencies. The selected directories include the CSS2 layout
chapters and the shared styles and scripts they can reference.

```sh
EXACT_WPT_BROWSER=/path/to/chrome-headless-shell \
  cargo test --release -p exact-layout-wpt --test wpt -- --include-ignored --nocapture
```

Set `EXACT_WPT_BROWSER` to the headless browser executable (a relative path is
read from the workspace root) and have Bun on `PATH` to replay the harness. The
replay serves the browser only the verified bytes, on loopback, and answers 404
for any other path. It loads each admitted document at 800 by 600 CSS px and
checks both viewport axes at every checker call. It then loads the converter's
reading of the same document: the same elements, attributes, text and scripts,
with each element's computed style as the converter handed it to the engine in
its `style` attribute and no author sheet. For every node each checker call
visits, the browser must compute the same boxes, client and scroll sizes,
display, padding and margins in both documents, and must use every declaration
of the reading. A file that differs is refused as `browser reading differs`.
The browser runs sandboxed unless `CHROME_NO_SANDBOX=1` says the host cannot
start one. [`browser.tsv`](browser.tsv) records, for each file the converter
classifies, `pass` or `reading-differs`, the harness subtest count and the
checker call count, from Headless Chrome 156.0.8078.4. The Rust suite checks
the record against its admission and counts, and the hourly unit requires the
live replay to reproduce it.

Without the checkout, `cargo test -p exact-layout-wpt` runs the authored
fixtures. Set `EXACT_WPT_DETAILS=1` to print a row per selected file, including
the first mismatch or refusal. The check prints a proposed directory ledger
and fails if it differs from [`ledger.tsv`](ledger.tsv). Each matched digest
covers the full relative file names in bytewise order with zero-byte
terminators. Every directory is listed, including empty selections. The
ledger also lists each matching file by name. To record new matches after
replaying the pinned browser, set `EXACT_WPT_REFRESH=1` and run the
`suite::held_out_geometry_ledger` test with `--ignored --exact`. Both commands
refuse lost matches by name, and the ordinary replay names new matches.

## Admission

- **Documents.** Standards-mode HTML with no parse errors. ASCII is admitted without an
  encoding declaration. Non-ASCII bytes require UTF-8 with a BOM or a UTF-8
  `meta charset` in the head within the first 1,024 bytes. Other declarations and
  response headers are refused. The DOM is depth-checked before conversion.
- **Elements.** The [HTML rendering rules](https://html.spec.whatwg.org/multipage/rendering.html#non-replaced-elements)
  supply block display for `html body div p section article main header footer aside nav hgroup search figure figcaption form`,
  headings `h1` through `h6` and `pre`,
  inline display for `span a code`, a forced break for `br` in the text context below,
  and no box for `head style script title meta link`.
  The body starts with 8 px margins, paragraphs with 1 em block margins, and figures
  with 1 em block and 40 px inline margins. The flow and section elements with HTML
  isolation defaults use `unicode-bidi:isolate`. These are user-agent defaults, so
  author CSS can override them. Headings have bold weight and level-specific
  relative sizes and margins. Preformatted blocks preserve whitespace and have
  1 em block margins. The default family on `pre` and `code` is monospace.
  The browser profile uses 16 px proportional and 13 px fixed defaults.
  Monospace text and line-box metrics are refused. Lists with markers and
  replaced elements are outside admission.
  [HTML §15.3.3–15.3.7](https://html.spec.whatwg.org/multipage/rendering.html#flow-content)
- **Attributes.** `id class style title data-*`, `dir=ltr|rtl`, and empty or English
  `lang` are admitted globally. `dir` supplies direction and bidi isolation.
  `html` allows the HTML namespace declaration, `a` allows `href`, and `body` allows
  `onload`. `script` allows `src type`, `style` allows `media type`, `link` allows
  `rel href media type`, and `meta` allows UTF-8 and test metadata. Links may be a
  verified stylesheet or one of the named test reference relations. A titled
  stylesheet, linked or inline, joins a named set and is refused. Other
  presentational hints, including body margin attributes, are refused. A `br`
  element admits no attributes or authored declarations.
- **Selectors.** ASCII type, universal, class, ID, attribute presence, child and
  descendant selectors, adjacent and general siblings, simple attribute
  comparisons, `:root`, first, last and only child or type selectors,
  literal and An+B nth positions, and comma lists.
  [Selectors 4 §§6, 13, 15](https://www.w3.org/TR/selectors-4/#structural-pseudos)
  CSS whitespace is space, tab, LF, CR, or form feed. A rule supplies declarations
  only when its selector matches an element. Unmodelled selectors, applicable
  declarations and inline declarations are refused by name. Before ranking
  declarations, the converter discards a literal `left` or `right` on
  `align-self` or its `-webkit-` alias. These keywords are valid on
  `justify-self`. The cascade applies importance, inline precedence, specificity
  and source order.
  [CSS Align 3 §6](https://www.w3.org/TR/css-align-3/#self-alignment) ·
  [CSS Cascade 5 §5](https://www.w3.org/TR/css-cascade-5/#filtering)
- **Properties.** [The declaration and value allowlist](tests/values.rs) covers
  horizontal sizing, box edges, display, positioning, floats, flex and grid,
  overflow, text, and the named paint-only forms. Length conversion accepts px,
  percentages, em, rem and the font-relative units below in their listed
  contexts. Additive `calc()` uses those units in length-valued box and
  grid properties, with whitespace around the operators. Terms cancel in
  double precision before the result narrows. Calculations
  requiring a nonnegative range clamp or a zero percentage basis are refused.
  Only the named logical box properties map to physical properties. The root
  must have zero margin and retain normal placement in the initial containing
  block. [CSS Values 4 §10](https://www.w3.org/TR/css-values-4/#calc-notation)
- **Scripts.** The pinned `testharness.js`, `testharnessreport.js`, and
  `check-layout-th.js` must load in that order before a check. A literal checker
  sequence can run at the end of the body, from the body's load event, or inside a
  `document.fonts.ready` callback at either site. Inline `window.onload`
  assignments and `window.addEventListener("load", …)` accept a parameterless
  function or arrow block containing the same checks. The optional
  `setup({explicit_done:true})` must be inline after `testharness.js` and before checks.
  No line terminator may stand between an arrow function's parameters and its
  arrow. Exactly the last call completes the harness. Linked scripts, imports and handlers
  discovered outside these forms can enter the census and receive a refusal.
  [HTML §13.2.7](https://html.spec.whatwg.org/multipage/parsing.html#the-end)

  To recheck intrinsic flex sizes, a script may iterate one literal class
  with `for (const item of document.querySelectorAll(".class"))` and finish
  with `checkLayout` on that class. The loop may read `offsetWidth` or
  `offsetHeight` and set the width or height of each match or its first
  element child to `max-content` or a nonnegative integer pixel length.
  Replay visits the matches in document order and flushes pending edits
  at each layout read. The optional leading body read, expanded loop and
  final check share a 256-action limit. Selectors that read the style
  attribute and inline priorities on edited elements exclude this form.
  [CSS Flexbox §9.9](https://www.w3.org/TR/css-flexbox-1/#intrinsic-sizes) ·
  [DOM §4.2.6](https://dom.spec.whatwg.org/#dom-parentnode-queryselectorall)
- **Fonts.** Only the pinned regular Ahem face supplies glyphs or line metrics.
  Text and line-box struts require the Ahem sheet and a checker called after
  `document.fonts.ready`. Once ready, `ch` uses the pinned face’s zero advance
  (1 em) and `ex` its x-height (0.8 em). A font-size declaration reads its
  parent’s metrics. The other allowed family names may appear where no face
  metrics are needed; an in-flow inline box, even an empty one, needs them.
  [CSS Values 4 §6.1.1](https://www.w3.org/TR/css-values-4/#font-relative-lengths) ·
  [CSS Font Loading 3 §3.4](https://www.w3.org/TR/css-font-loading-3/#font-face-set-ready)

  A literal `.style.fontSize` assignment can resize verified Ahem text between
  checks. The browser reading preserves inherited sizes and unitless line
  heights so the same script resizes descendants. The layout transaction
  updates each affected element's text style. It refuses changes that require
  restyling anonymous boxes, generated content or measured leaves, or
  recomputing other declarations fixed in the reading.

  Anonymous flex and grid items group contiguous text across comments and elements that generate no box. A box,
  including an out-of-flow box, separates runs. Runs made entirely of document
  whitespace are suppressed.
- **Spacing between atomic inlines.** A space can wrap an atomic inline onto a
  new line without changing its available width. When the body mixes inline
  containers, replaced inlines or empty blocks, the solver can leave such
  spaces unmeasured if the checker observes only border-box sizes below the
  body and child offsets relative to a positioned atom. The root, body and
  empty blocks must be unstyled and use the default writing mode. Floats,
  out-of-flow boxes, generated boxes and scripted mutations exclude this case.
  Both browser documents retain the spaces and must fit the viewport.
  [CSS 2 §9.4.2](https://www.w3.org/TR/CSS22/visuren.html#inline-formatting) ·
  [CSS 2 §10.3.9–10](https://www.w3.org/TR/CSS22/visudet.html#inlineblock-width)
- **Forced breaks.** Unstyled `br` between nonempty Ahem text runs emits the
  text engine's forced-break item. The parent is a left-to-right block or
  inline-block with normal white space and only alternating text and breaks
  in its flow. Runs contain ASCII letters with optional internal spaces.
  Outer collapsible whitespace is allowed. Leading, trailing and consecutive
  breaks and other box contexts are refused.

## Comparison

The following expressions are from the pinned `resources/check-layout-th.js`.
The assertion is `assert_equals` in `resources/testharness.js`, which checks
type and then SameValue. Empty attributes are skipped. For a nonempty numeric
attribute the checker succeeds when the difference is strictly under 1.
At exactly 1 it takes the equality path and fails. It coerces the attribute
with JavaScript `Number` rules, so whitespace-only input means zero and
a nonnumeric attribute fails against a finite CSSOM observation.

| Order | Attribute or step | Pinned expression | Observation |
| --- | --- | --- | --- |
| Before checks | Selector | `document.querySelectorAll(selectorList)` | Snapshot at the call, in document order |
| Per selected node | Visit | `checkExpectedValues(t, node.parentNode, prefix)`, then `checkSubtreeExpectedValues(t, node, prefix)` | Parent, then the selected node and descendants in preorder. A selected node whose visit holds no expectation is refused, and the visits of all calls together are bounded at 65,536 |
| Per visited node | Keys and presence | `assert_true(validData.has(name), name + " is a valid data attribute")`, then `output.checked \|= !!result` | Recognized keys, with the checker's `data-test*` exception |
| 1 | `data-expected-width` | `assert_tolerance(node.offsetWidth, expectedWidth, ...)` | Snapped border-box width |
| 2 | `data-expected-height` | `assert_tolerance(node.offsetHeight, expectedHeight, ...)` | Snapped border-box height |
| 3 | `data-offset-x` | `assert_tolerance(node.offsetLeft, expectedOffset, ...)` | Horizontal offset |
| 4 | `data-offset-y` | `assert_tolerance(node.offsetTop, expectedOffset, ...)` | Vertical offset |
| 5 | `data-expected-client-width` | `assert_tolerance(node.clientWidth, expectedWidth, ...)` | Viewport width for the root, padding-box width for other boxes |
| 6 | `data-expected-client-height` | `assert_tolerance(node.clientHeight, expectedHeight, ...)` | Viewport height for the root, padding-box height for other boxes |
| 7 | `data-expected-scroll-width` | `assert_tolerance(node.scrollWidth, expectedWidth, ...)` | Zero when there is no box. Visible scrolling areas are refused |
| 8 | `data-expected-scroll-height` | `assert_tolerance(node.scrollHeight, expectedHeight, ...)` | Zero when there is no box. Visible scrolling areas are refused |
| 9 | `data-expected-bounding-client-rect-width` | `assert_tolerance(node.getBoundingClientRect().width, expectedWidth, ...)` | Fractional border-box width |
| 10 | `data-expected-bounding-client-rect-height` | `assert_tolerance(node.getBoundingClientRect().height, expectedHeight, ...)` | Fractional border-box height |
| 11 | `data-total-x` | `var totalLeft = node.clientLeft + node.offsetLeft;` | Horizontal offset plus client-left border |
| 12 | `data-total-y` | `var totalTop = node.clientTop + node.offsetTop;` | Vertical offset plus client-top border |
| 13 | `data-expected-display` | `var actualDisplay = getComputedStyle(node).display;` | Exact computed display string |
| 14 | `data-expected-padding-top` | `actualPaddingTop = actualPaddingTop.slice(0, -2);` | Exact string after removing `px` |
| 15 | `data-expected-padding-bottom` | `actualPaddingBottom = actualPaddingBottom.slice(0, -2);` | Exact string after removing `px` |
| 16 | `data-expected-padding-left` | `actualPaddingLeft = actualPaddingLeft.slice(0, -2);` | Exact string after removing `px` |
| 17 | `data-expected-padding-right` | `actualPaddingRight = actualPaddingRight.slice(0, -2);` | Exact string after removing `px` |
| 18 | `data-expected-margin-top` | `actualMarginTop = actualMarginTop.slice(0, -2);` | Exact string after removing `px` |
| 19 | `data-expected-margin-bottom` | `actualMarginBottom = actualMarginBottom.slice(0, -2);` | Exact string after removing `px` |
| 20 | `data-expected-margin-left` | `actualMarginLeft = actualMarginLeft.slice(0, -2);` | Exact string after removing `px` |
| 21 | `data-expected-margin-right` | `actualMarginRight = actualMarginRight.slice(0, -2);` | Exact string after removing `px` |
| Numeric | Tolerance | `if (isNaN(expected) \|\| isNaN(actual) \|\| Math.abs(actual - expected) >= 1)` then `assert_equals(actual, Number(expected), message);` | JavaScript number coercion followed by the strict tolerance and equality fallback |

[CSSOM View](https://drafts.csswg.org/cssom-view/#extensions-to-the-htmlelement-interface)
defines the offset-parent walk and the padding-edge origin. The walk stops
at the body or a nearer positioned ancestor. Fixed boxes use the initial
containing block and the body's own offset is zero. For the body as offset
parent, the reader uses the browser's canvas origin when it is static and its
border-box origin when it is positioned.
[Chromium's body offset handling](https://chromium.googlesource.com/chromium/src/+/9e85c2dcfd5346dc545992315b13e8cac5ce3155/third_party/blink/renderer/core/layout/layout_box_model_object.cc#1054)

Padding and margin string checks admit only fixed integer px values.

The layout viewport is 800 by 600 CSS px. Root overflow, or body overflow
when the root is visible on both axes, propagates to the viewport. The
source box then has used overflow visible. The published bounds, with each
box's end margin, must fit the viewport on both axes; a percentage or `calc()`
margin is bounded by the widest box or the viewport. When the root or the body
is right-to-left, no box may reach left of the viewport either. Forced scrollbar values and inner scroll boxes
with undetermined scrollbar space are refused.
[CSS Overflow 3 §3.3](https://www.w3.org/TR/css-overflow-3/#overflow-propagation) Visible inline geometry requiring fragment unions and other
unavailable CSSOM values are refused. The ledger preserves the first difference
in checker order and counts expectation occurrences, including repeated visits.
Layout families are assigned in the order positioned, grid, flex, block.
