# Held-out layout geometry

This test-only crate runs the layout solvers against geometry in the public
[web-platform-tests](https://github.com/web-platform-tests/wpt). It uses no
browser, network or executable test script during a run.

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
cargo test --release -p exact-layout-wpt -- --include-ignored --nocapture
```

Without the checkout, `cargo test -p exact-layout-wpt` runs the authored
fixtures. Set `EXACT_WPT_DETAILS=1` to print a row per selected file, including
the first mismatch or refusal. The check prints a proposed directory ledger
and fails if it differs from [`ledger.tsv`](ledger.tsv). Each matched digest
covers the full relative file names in bytewise order with zero-byte
terminators. Every directory is listed, including empty selections.

## Admission

- **Documents.** Standards-mode HTML with no parse errors. ASCII is admitted without an
  encoding declaration. Non-ASCII bytes require UTF-8 with a BOM or a UTF-8
  `meta charset` in the head within the first 1,024 bytes. Other declarations and
  response headers are refused. The DOM is depth-checked before conversion.
- **Elements.** The [HTML rendering rules](https://html.spec.whatwg.org/multipage/rendering.html#non-replaced-elements)
  supply block display for `html body div p section article main header footer aside nav hgroup search figure figcaption form`,
  inline display for `span a`, a forced break for `br` in the text context below,
  and no box for `head style script title meta link`.
  The body starts with 8 px margins, paragraphs with 1 em block margins, and figures
  with 1 em block and 40 px inline margins. The flow and section elements with HTML
  isolation defaults use `unicode-bidi:isolate`. These are user-agent defaults, so
  author CSS can override them.
- **Attributes.** `id class style title data-*`, `dir=ltr|rtl`, and empty or English
  `lang` are admitted globally. `dir` supplies direction and bidi isolation.
  `html` allows the HTML namespace declaration, `a` allows `href`, and `body` allows
  `onload`. `script` allows `src type`, `style` allows `media type`, `link` allows
  `rel href media type`, and `meta` allows UTF-8 and test metadata. Links may be a
  verified stylesheet or one of the named test reference relations. Other
  presentational hints, including body margin attributes, are refused. A `br`
  element admits no attributes or authored declarations.
- **Selectors.** ASCII type, universal, class, ID, attribute presence, child and
  descendant selectors, positive literal `:nth-child()`, and comma lists.
  CSS whitespace is space, tab, LF, CR, or form feed. Stylesheets and inline
  declarations are validated before the cascade. The cascade applies importance,
  inline precedence, specificity and source order.
- **Properties.** [The declaration and value allowlist](tests/values.rs) covers
  horizontal sizing, box edges, display, positioning, floats, flex and grid,
  overflow, text, and the named paint-only forms. Length conversion accepts px,
  percentages, em and rem in their listed contexts. Only the named logical box
  properties map to physical properties. The root must have zero margin and
  retain the normal placement in the initial containing block.
- **Scripts.** The pinned `testharness.js`, `testharnessreport.js`, and
  `check-layout-th.js` must load in that order before a check. A literal checker
  sequence can run at the end of the body, from the body's load event, or inside a
  `document.fonts.ready` callback at either site. The optional
  `setup({explicit_done:true})` must be inline after the harness and before checks.
  Exactly the last call completes the harness. Linked scripts, imports and handlers
  discovered outside these forms can enter the census and receive a refusal.
- **Fonts.** Only the pinned regular Ahem face supplies glyphs or line metrics.
  Text and line-box struts require the Ahem sheet and a checker called after
  `document.fonts.ready`. `ch` and `ex` are refused. The other allowed family
  names may appear where no face metrics are needed. Anonymous flex and grid items
  group contiguous text across comments and elements that generate no box. A box,
  including an out-of-flow box, separates runs. Runs made entirely of document
  whitespace are suppressed.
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
| Per selected node | Visit | `checkExpectedValues(t, node.parentNode, prefix)`, then `checkSubtreeExpectedValues(t, node, prefix)` | Parent, then the selected node and descendants in preorder |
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

The layout viewport is 800 by 600 CSS px. Layout is refused when the published
bounds indicate viewport overflow or the overflow styles leave scrollbar space
undetermined. Visible inline geometry requiring fragment unions and other
unavailable CSSOM values are refused. The ledger preserves the first difference
in checker order and counts expectation occurrences, including repeated visits.
Layout families are assigned in the order positioned, grid, flex, block.
