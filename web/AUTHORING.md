# Build a website

Run `exact --static-web build . --out dist` beside `app.json` and `app.contract`. Use a new output directory. After the build succeeds, open `dist/index.html`. For links with literal paths, serve `dist` over HTTP and return `404.html` with status 404 for unknown paths.

From an [Exact checkout](README.md), run `exact --static-web build APP --out dist --json > dist.json` and then `bun web/serve/serve.mjs --publication dist`. The server reads the build record in `dist.json` and sends each document’s Content Security Policy. Only this device can connect by default. Pass `--lan` to listen on all IPv4 interfaces.

## Start with one page

Write `app.json`. The top-level `name` supplies the document title, and `lang` sets its language. The language defaults to `en`. The compiler reads `app.id` and `app.name` for the app's identity.

```json
{"name":"Field Notes","lang":"en","app":{"id":"com.example.fieldnotes","name":"Field Notes"}}
```

Write `app.contract`. Exact builds an HTML document for each route with a literal path and `render=build`. It writes the document for `/` to `index.html`.

```contract
routes nav:
  home "/" render=build

component App:
  view:
    text "Welcome"
```

Replace `app.contract` with this example to publish `/about` at `about/index.html`. The `notfound render=build` route supplies the content for `404.html`. If you omit that route, Exact writes a default 404 page.

```contract
routes nav:
  home "/" render=build
  about "/about" render=build
  notfound render=build

component App:
  view:
    column:
      if top(nav).name == "about":
        h1 "About"
        text "## The field guide" markup="markdown"
      elif top(nav).name == "notfound":
        h1 "Page missing"
      else:
        h1 "Field Notes" line-height=1.5
        link href=path("about"):
          text "About this site"
        column role="list":
          text "One entry" role="listitem"
        text#email-label "Email"
        input type="email" aria-labelledby="email-label"
        input type="text" aria-label="Short message"
        text "Open daily at 12:30" color="light-dark(#18202a, #eaeef2)"
```

## Mount a built game

Put the game’s built directory inside the app and declare the name used by the Contract canvas in `app.json`.

```json
{"web_worlds":{"world":{"dir":"worlds/preview"}}}
```

The directory must contain the game builder’s `bridge.json`, `embed.mjs` and the files listed in the manifest. The publisher copies those files together under a content address. Changing any listed file changes the import URL. A standalone live page runs the app-local bundle as supplied.

```contract
type Count = {
  count: number,
}
type Hud = {
  count: Count,
}
component App:
  resource hud = exactSurface("world") as shape Hud
  state problem = ""
  action startupError(reason: string):
    problem = reason
  action add:
    postMessage("add 7", "world")
  view:
    column:
      canvas surface=world(every=1) width=320 height=180 aria-label="Preview" error=startupError:
        button "Add" press=add
      text hud.count.count.toString()
      text problem
```

This example uses the bridge fixture’s `count` publication and text command. A canvas `message=` action takes one string containing a JSON object with the game’s `topic` and `payload`. The HUD inside the canvas takes input after the first record arrives. Removing the canvas closes its game. Put controls that must work during startup outside the canvas.

Use `sendGameMessage("world", "topic", value)` for a named input. The publisher checks the topic and the Contract payload type against the bundle’s `bridge.json`. Record fields match by name, including nested records and lists. For the counter game, these two messages add 12 and emit two `added` edits in order.

```contract
type Delta = {
  amount: number,
}
component App:
  action addBoth:
    sendGameMessage("world", "commands", "add 7")
    sendGameMessage("world", "add", Delta(amount=5))
  view:
    canvas surface=world() width=320 height=180:
      button "Add both" press=addBoth
```

An accepted action sends its captured values in statement order. Game-side value refusals, including a number outside the game’s integer range, reach the canvas’s `error=` handler. Use `message=` on the same canvas to receive game edits as JSON with `topic` and `payload`. An edit with a nonfinite float or a 64-bit integer outside the safe integer range raises a canvas error. Subsequent edits still arrive. An older bundle can still receive text through `postMessage`. Rebuild it with input declarations to use named sends.

## Routes with parameters
A route with a parameter without static `pages=` publishes one HTML shell for the entire pattern. For a matching address such as `/entries/one`, use `routes.json` to find the shell and serve it with HTTP status 200. The browser uses the requested address to render the route.

To prerender a finite set of pages with 0 B script (compatible with `"web_host": "exact-path"`), load typed static `.json`/`.md`/`.txt` files via top-level `data items: Item[] from "./items.json"` and declare `render=build pages=<expr>` (`string[]`) on a single-parameter route. Unenumerated slugs fall through to `404.html`, and `--previous` builds require a `redirect` before removing a published slug. External `pages=source(...)` calls and open parameterized routes under `"web_host": "exact-path"` are refused.

```contract
routes nav:
  home "/" render=build
  entry "/entries/:id" render=request

component App:
  view:
    column:
      text top(nav).url
      link href=path("entry", "one"):
        text "First entry"
```

For build-time data, declare a finite list of URLs in `web.url_states` and map request URLs to response files in `web.snapshots`. See the [snapshot example](../apps/web-fixture/products) and the [URL snapshots guide](README.md#url-snapshots).

## Data layers and `app.ts`

Author app logic on the `Contract -> .ts -> Rust` ladder:

- **Declared HTTP reads and mutations:** write `source` blocks (`url`, `method`, `body json`, `header "Authorization" "Bearer {secret:name}"`) in Contract and call them from `resource` and `mutation` (`send`).
- **Durable local rows:** declare Contract `collection`s and write through closed `write` operations.
- **TypeScript (`app.ts`)** exports one named pure function per declared Contract source. Share helpers with named relative imports such as `import { label } from "./effects/label"`. Static web checks every imported `.ts` file inside the app, up to 256 KiB per file, and publishes the group as browser ES modules. Use declared Contract sources for HTTP mutations and authenticated requests. A keyed resource can call the same export for each item. For example, `resource answers = read(id) for id in ids as shape string` calls `read(id)` and returns answers in the order of `ids`.

### Porting an Exact 2 data module

Give each Contract source a named export in `app.ts`. For example, a call to `hello(n)` selects `export function hello(n: number)`. Move shared computation into local TypeScript modules. On the web those modules become ESM. The mobile TypeScript toolchain compiles app logic to `.ibc` for ibex3.

Move each authenticated write from the old `answer` dispatcher to a declared HTTP source. The source owns the method, URL, headers and body. The action sends the mutation and its `refreshes` clause names the reads to reload. Express an optimistic local change as a Contract state or collection write and handle the mutation's pending and failure states in the UI.

A keyed read can use a declared HTTP source or a pure TypeScript export. Members retain their identity across reordering. Removing a key releases that member, and a late answer cannot replace a value after the key returns. Keep durable rows in a declared collection. For an offline outbox, store the pending edit and its retry ID together and reuse that ID when retrying the write. File access and native operations need their own host capabilities.

## When a page ships script

A static page can ship without script in a release build. A tab list can add script for keyboard focus. Links and browser controls can work without app script. Measure delivered bytes with a release build. A build with `--dev` can add script for inspection.

A region can display a value in text or a field and update it in response to a press. Exact puts the starting value in the HTML and updates the existing DOM after activation. The [counter example](../apps/web-fixture/counter) does this on `/counter` and leaves `/` static. The release counter page is 1,009 bytes before Brotli compression and 375 bytes after it. The script alone is 260 bytes before compression and 150 bytes after it.

Routes with parameters, live URL bindings and actions that handle navigation use a browser session that tracks the route. Supported visit state, live resources and controls can also use that session. The app's bindings and actions determine which code Exact ships. Build errors point to the source when available.

A person can type, tick or press before a page's script has run. On an admitted page Exact records those acts as early input and delivers them in order once the script runs: each action receives the values its controls showed when it was pressed, and each change reaches its reader once.

A page is admitted only when every control and every button on it is plain. A control is plain when: (1) its `value` or `checked` reads one state directly, that state is the page's own (a state of the root component, or of a component placed once and not inside a `for`), and no other control reads it; (2) its `input` or `change` action only stores its argument in that state, with no branch, call or second assignment, nothing else assigns that state, and a text field has an `input` action, not `change` alone; (3) nothing else about it reads a state that a control or a press changes: not `disabled` or any other attribute or style, not an option or child, not an `if`, `match` or `for` around it, not an element around it, and not the route when a press navigates; (4) it is not inside a `for`. A `button`, and a checkbox, range or `select` with a `press`, is plain by (3), and its action reads controls' states directly, not through a `derive`. A `press` on a text field or another element is not plain, nor is a checkbox, range or `select` with a reader on a page with no `press` or `submit`.

A page outside these conditions still builds and works, without the recorder: a press made before the script runs is not replayed and no control is repaired early. The build says so in a `note:` line after `pass: Built N files`, naming the row `early-control-interference`, the pages and the condition that failed; the `--json` result carries the same in `control_needs`. This note is informational and expected for forms that clear inputs after submit, presets sharing a slider slot, tab strips styled by selection, or master-detail editors. To earn the early-input recorder on a simple form page, bind each control's `value` or `checked` to its own state, make its reader only store its argument there, read a text field with `input`, let nothing else about a control or a button read state a control or a press changes, and read state directly in a button's action.

## Elements and styles

- For a static list, use `column role="list"` and give each row `role="listitem"`.
- To fill a compact cell with a native color well, set the color input’s `appearance="none" padding=0 border-width=0`, give it the cell’s width and height, and set `border-width=0` inside its `::color-swatch` block.
- A native range input accepts `height` and `background-color` in `::slider-track`, `background-color` in `::slider-fill`, and `width` and `background-color` in `::slider-thumb`. The thumb is round. Its width sets the diameter. The fill follows the current value and bounds, including updates from another control.
- For a field label, use adjacent `text` with an `id` and set `aria-labelledby` on the field.
- Use `input type="text"` for a single line and `textarea` for multiple lines.
- For a heading with a related link, place the `link` beside the heading.
- For light and dark colours, write a `light-dark(light, dark)` pair and leave `color-scheme` unset to inherit the scheme. Use a single `light` or `dark` to fix a subtree's scheme, or call `setScheme("system" | "light" | "dark")` inside an action to build a theme toggle. Form controls inherit browser defaults unless you set `background-color`/`color`, and `disabled` buttons with an explicit `background-color` need authored `opacity`.
- Show times as formatted `text`. Use `markup="markdown"` on constant text (or baked static `data` fields). Write numeric `line-height` without quotes. Local `assets/*` `image` tags emit intrinsic `width`/`height` (PNG/JPEG/WebP/GIF) with responsive `auto` CSS when one axis is set; pass `loading="eager"` for above-the-fold hero images. Omit unsupported CSS such as `text-underline-offset`. Reserved type name: `routes` declares `Entry`; common helpers include `parseNumber`, `toFixed`, `sum`, `first`, `round`, `min`, `max`, `slice`, `split`, `filter`, `map`, `concat`, `includes`, `trim`, `toLowerCase`.
- `content-visibility` (`visible` or `auto`) and `contain-intrinsic-height` (`none` or `auto <n>px`) are written to the web as authored and read by no other host: a native list is the platform's and lays out only what it shows. While a browser skips a row, the row is clipped to its box and sized by the declared length, so a row that paints outside itself, or whose real height differs from the declaration, differs between the web and a native host; the author who writes them answers for that.

The tables show how Contract elements and styles map to the web. Some properties, values and interactions have further limits. For build errors, see the [refusal codes](README.md#refusals).

<!-- Generated admission table -->

| Contract element | Web projection |
|---|---|
| `card`, `container` | Contract spelling — a box is `view` (or `column`, `row`), styled by a `style` declared in this file. |
| `divider` | Contract spelling — a divider is `hr`. |
| `div` | Contract spelling — a flex container is `column` or `row`, and a plain box `view`. |
| `grid` | Contract spelling — a grid is `view display="grid"` with `grid-template-columns`, or a `column` of `row`s. |
| `heading` | Contract spelling — a heading is `h1` (to `h6` for the level). |
| `flex`, `hstack`, `stack`, `vstack` | Contract spelling — a horizontal stack is `row`, a vertical one `column`. |
| `label` | Contract spelling — a label is `text` beside its field, and the field is named by `aria-label` (or `aria-labelledby` with the text's `id`). |
| `br` | Contract spelling — a line break is a new `text`, or `\n` in a string with `white-space="pre-line"`. |
| `a` | Contract spelling — a link is `link`. |
| `meta`, `title` | Contract spelling — a page's title and description are `head title=… description=…`. |
| `spacer` | Contract spelling — a spacer is `view flex=1` in a `row` or `column`. |
| `icon` | Contract spelling — an icon is `image "symbol:<role>"`, or an `svg`. |
| `img`, `picture` | Contract spelling — an image is `image`. |
| `code`, `paragraph`, `pre`, `small`, `subtitle` | Contract spelling — text is `text`, styled by its attributes (`font-size`, `font-family`, `white-space`). |
| `b`, `i`, `span` | Contract spelling — text is `text`. |
| `details`, `summary` | Contract spelling — there is no `details`: keep `open` in state, show the body `if open`, and toggle it from a `button`. |
| `form` | Contract spelling — there is no `form`: a field's Enter is its `submit` (`input … submit=save`), and a `button`'s `press` acts. |
| `head` | Document metadata |
| `canvas` | Drawing only. Otherwise refused because a drawing surface needs its renderer and lifecycle. |
| `article`, `aside`, `audio`, `button`, `caption`, `dialog`, `em`, `footer`, `h1`, `h2`, `h3`, `h4` | HTML element of the same name |
| `h5`, `h6`, `header`, `hr`, `input`, `li`, `main`, `nav`, `ol`, `option`, `progress`, `section` | HTML element of the same name |
| `select`, `strong`, `table`, `tbody`, `td`, `textarea`, `tfoot`, `th`, `thead`, `tr`, `ul`, `video` | HTML element of the same name |
| `feBlend`, `feColorMatrix`, `feComponentTransfer`, `feComposite`, `feConvolveMatrix`, `feDiffuseLighting`, `feDisplacementMap`, `feDistantLight`, `feDropShadow`, `feFlood`, `feFuncA`, `feFuncB` | Refused. SvgFe projection: filter primitives need their fe tag and lighting child cases. |
| `feFuncG`, `feFuncR`, `feGaussianBlur`, `feMergeNode`, `feMerge`, `feMorphology`, `feOffset`, `fePointLight`, `feSpecularLighting`, `feSpotLight`, `feTile`, `feTurbulence` | Refused. SvgFe projection: filter primitives need their fe tag and lighting child cases. |
| `iframe` | Refused. WebView projection: an embedded document needs its navigation and message policy. |
| `input type="date"` | Refused. control Date projection: calendar inputs need their value and accessibility projection; use a text input. |
| `input type="datetime-local"` | Refused. control DateTimeLocal projection: calendar inputs need their value and accessibility projection; use a text input. |
| `input type="file"` | Refused. control File projection: file needs picker and file-record delivery; use a file-capable host. |
| `input type="radio"` | Refused. control Radio projection: radio needs controlled group selection; use a select. |
| `input type="time"` | Refused. control Time projection: calendar inputs need their value and accessibility projection; use a text input. |
| `time` | Refused. live time formatting needs locale, zone and scheduled updates; use text with formatted content. |
| `dd` | Refused. semantic element dd needs its web cases. |
| `dl` | Refused. semantic element dl needs its web cases. |
| `dt` | Refused. semantic element dt needs its web cases. |
| `circle`, `clipPath`, `defs`, `ellipse`, `filter`, `foreignObject`, `g`, `line`, `linearGradient`, `marker`, `mask`, `path` | SVG element of the same name |
| `pattern`, `polygon`, `polyline`, `radialGradient`, `rect`, `stop`, `svg`, `symbol`, `tspan`, `use` | SVG element of the same name |
| `link` | `<a>` |
| `blockquote`, `box`, `column`, `list`, `p`, `row`, `scroll`, `text`, `view`, `widget-surface` | `<div>` |
| `remote-surface` | `<exact-slot>` |
| `image` | `<img>` |
| `input type="checkbox"`, `input type="range"` | `<input>` |

| Contract style | Web projection |
|---|---|
| `--exact-safe-area-inset-bottom`, `--exact-safe-area-inset-left`, `--exact-safe-area-inset-right`, `--exact-safe-area-inset-top`, `-webkit-text-stroke-color`, `-webkit-text-stroke-width`, `accent-color`, `align-content`, `align-items`, `align-self`, `appearance`, `aspect-ratio` | CSS property of the same name |
| `backdrop-filter`, `backface-visibility`, `background-attachment`, `background-clip`, `background-color`, `background-image`, `border-bottom-color`, `border-bottom-left-radius`, `border-bottom-right-radius`, `border-bottom-style`, `border-bottom-width`, `border-left-color` | CSS property of the same name |
| `border-left-style`, `border-left-width`, `border-right-color`, `border-right-style`, `border-right-width`, `border-spacing`, `border-top-color`, `border-top-left-radius`, `border-top-right-radius`, `border-top-style`, `border-top-width`, `bottom` | CSS property of the same name |
| `box-shadow`, `box-sizing`, `break-after`, `break-before`, `break-inside`, `caret-color`, `clip-rule`, `color-interpolation-filters`, `color-scheme`, `color`, `column-count`, `column-fill` | CSS property of the same name |
| `column-gap`, `column-rule-color`, `column-rule-style`, `column-rule-width`, `column-width`, `contain-intrinsic-height`, `content-visibility`, `corner-shape`, `cursor`, `cx`, `cy`, `direction` | CSS property of the same name |
| `display`, `dominant-baseline`, `dynamic-range-limit`, `field-sizing`, `fill-opacity`, `fill-rule`, `fill`, `flex-basis`, `flex-direction`, `flex-grow`, `flex-shrink`, `flex-wrap` | CSS property of the same name |
| `flood-color`, `flood-opacity`, `font-family`, `font-optical-sizing`, `font-size`, `font-stretch`, `font-style`, `font-variant-ligatures`, `font-variant-numeric`, `font-weight`, `grid-auto-flow`, `grid-column` | CSS property of the same name |
| `grid-row`, `grid-template-columns`, `grid-template-rows`, `height`, `hyphens`, `image-rendering`, `inset-block-end`, `inset-block-start`, `inset-inline-end`, `inset-inline-start`, `interpolate-size`, `isolation` | CSS property of the same name |
| `justify-content`, `justify-items`, `left`, `letter-spacing`, `lighting-color`, `line-height`, `margin-bottom`, `margin-left`, `margin-right`, `margin-top`, `marker-end`, `marker-mid` | CSS property of the same name |
| `marker-start`, `mask-type`, `mask`, `max-height`, `max-width`, `min-height`, `min-width`, `mix-blend-mode`, `object-fit`, `opacity`, `order`, `orphans` | CSS property of the same name |
| `outline-style`, `overflow-wrap`, `overflow-x`, `overflow-y`, `overscroll-behavior-x`, `overscroll-behavior-y`, `padding-bottom`, `padding-left`, `padding-right`, `padding-top`, `paint-order`, `perspective-origin` | CSS property of the same name |
| `perspective`, `pointer-events`, `position`, `r`, `resize`, `right`, `row-gap`, `rx`, `ry`, `scale`, `scroll-behavior`, `scroll-margin-bottom` | CSS property of the same name |
| `scroll-margin-left`, `scroll-margin-right`, `scroll-margin-top`, `scroll-padding-bottom`, `scroll-padding-left`, `scroll-padding-right`, `scroll-padding-top`, `scroll-snap-align`, `scroll-snap-stop`, `scroll-snap-type`, `scroll-timeline-axis`, `scrollbar-width` | CSS property of the same name |
| `shape-margin`, `stop-color`, `stop-opacity`, `stroke-dasharray`, `stroke-dashoffset`, `stroke-linecap`, `stroke-linejoin`, `stroke-miterlimit`, `stroke-opacity`, `stroke-width`, `stroke`, `text-align` | CSS property of the same name |
| `text-anchor`, `text-box-edge`, `text-box-trim`, `text-decoration-line`, `text-indent`, `text-overflow`, `text-transform`, `text-wrap-style`, `top`, `touch-action`, `transform-box`, `transform-origin` | CSS property of the same name |
| `transform`, `transition`, `user-select`, `vector-effect`, `view-timeline-axis`, `visibility`, `white-space`, `widows`, `width`, `x`, `y`, `z-index` | CSS property of the same name |
| `-webkit-text-stroke`, `border-bottom`, `border-color`, `border-left`, `border-radius`, `border-right`, `border-style`, `border-top`, `border-width`, `border`, `column-rule`, `columns` | Expands to CSS longhands |
| `flex`, `font`, `gap`, `inset`, `margin-block`, `margin-inline`, `margin`, `marker`, `overflow`, `overscroll-behavior`, `padding-block`, `padding-inline` | Expands to CSS longhands |
| `padding`, `scroll-margin`, `scroll-padding`, `text-box` | Expands to CSS longhands |
| `-exact-mode` | Forma mode selection |
| `::placeholder color` | Literal color on the control’s CSS state or part |
| `outline_color`, `outline_offset`, `outline_width`, `press_background_color`, `press_color`, `press_scale` | No direct style attribute |
| `-webkit-font-smoothing` | Refused by the CSS projector (-webkit-font-smoothing affects macOS rasterization; this browser comparison cannot qualify it on Linux) |
| `-exact-content-transition`, `-exact-control-size`, `-exact-corner-style`, `-exact-glass-tint`, `-exact-hit-slop-bottom`, `-exact-hit-slop-left`, `-exact-hit-slop-right`, `-exact-hit-slop-top`, `-exact-hit-slop`, `-exact-hover-effect`, `-exact-safe-area`, `-exact-scroll-edge-effect` | Refused by the CSS projector (a native host's behaviour, with no CSS property) |
| `-exact-smart-invert`, `-exact-symbol-effect`, `-exact-symbol-palette`, `-exact-symbol-rendering`, `-exact-symbol-value`, `-exact-tint-adjustment` | Refused by the CSS projector (a native host's behaviour, with no CSS property) |
| `-exact-press-haptic`, `-exact-press-opacity-to`, `-exact-press-opacity` | Refused by the CSS projector (a pressed look the host applies while a press is held) |
| `clip-path`, `filter`, `font-feature-settings`, `font-variation-settings`, `mask-image`, `position-try-fallbacks`, `shape-outside`, `text-shadow` | Refused by the CSS projector (a structured value needing a dedicated CSS printer and browser cases) |
| `wrap-flow` | Refused by the CSS projector (absolute exclusions need layout integration; Chrome does not implement wrap-flow) |
| `vertical-align` | Refused by the CSS projector (inline image and atom paint rows need the paragraph atom projection) |
| `-exact-drag-timeline`, `-exact-exit-animation`, `-exact-layout-transition`, `-exact-translate-velocity`, `animation-delay`, `animation-direction`, `animation-duration`, `animation-fill-mode`, `animation-iteration-count`, `animation-name`, `animation-play-state`, `animation-timing-function` | Refused by the CSS projector (motion the engine runs; a static page carries none) |
| `animation` | Refused by the CSS projector (motion the engine runs; a static page carries none) |
| `position-area` | Refused by the CSS projector (popover placement needs invoker and anchor-positioning browser cases) |
| `rotate` | Refused by the CSS projector (rotation needs the axis and angle rows combined with a deg unit) |
| `-exact-fit` | Refused by the CSS projector (text shrinking needs measured font scaling; CSS has no equivalent property) |
| `-exact-animation-trigger`, `animation-range`, `animation-timeline`, `scroll-timeline-name`, `timeline-scope`, `view-timeline-inset`, `view-timeline-name` | Refused by the CSS projector (timeline values need an animated target and scroll-driven browser cases) |
| `scroll-timeline` | Refused by the CSS projector (timeline values need an animated target and scroll-driven browser cases), `scroll-timeline-axis` |
| `view-timeline` | Refused by the CSS projector (timeline values need an animated target and scroll-driven browser cases), `view-timeline-axis` |
| `translate` | Refused by the CSS projector (translation needs its pixel and percentage rows combined) |
| `zoom` | Refused by the CSS projector (zoom is admitted only on WebView, whose navigation and message policy is not projected) |
| `line-clamp` | `-webkit-line-clamp` |
| `-exact-tint-color` | `color` |
| `outline` | `outline-style` |
| `text-decoration` | `text-decoration-line` |
| `text-wrap` | `text-wrap-style` |
