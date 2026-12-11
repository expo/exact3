# LLP 1261: Styling Ergonomics and Discoverability Audit

**Type:** Research  
**Status:** Complete, 2026-12-11  
**Systems:** `contract/lower`, `contract/syntax`, `forma`  
**Related:** LLP 1081, LLP 1104, LLP 1116.002, LLP 1172 (P9, P13, P17), LLP 1248, LLP 1254  
**Scope:** Empirical audit of inline styling verbosity, `light-dark(#fff, #fff)` workarounds, `appearance="none"` boilerplate, logical CSS shorthands, `border=0`, and `app.forma` discoverability across 164 dogfood apps and `apps/`.

## 1. Findings

### 1.1 `lower-colour-one-scheme` and the `light-dark(#ffffff, #ffffff)` loophole
- Across 164 dogfood apps, `light-dark(...)` appeared **2,070 times**, including **167 same-color `light-dark(X, X)` hacks across 80 apps** (and 10+ times in `apps/fieldbook/app.contract`), almost all `color="light-dark(#ffffff, #ffffff)"` on colored buttons/badges.
- Root cause in `contract/lower/src/warnings.rs:979-994`: `on_accent_fill` exempts white text (`#fff` / `white`) **only** when the nearest `background-color` literally contains `"AccentColor"`. It ignores:
  - Paired brand fills (`background-color="light-dark(#2563eb, #3b82f6)"`, `background-color="light-dark(#D97706, #D97706)"`),
  - System colour fills (`-exact-system-blue`, `-exact-system-red`, etc.),
  - Dark-enough brand tokens (`accent.brand`).
- Meanwhile, `literal_colour` (`warnings.rs:796-812`) skips any `light-dark(...)` without checking whether both sides are identical — creating a silent loophole that trains authors to write `light-dark(#ffffff, #ffffff)` instead of fixing real dark-mode bugs.

### 1.2 `appearance="none"` boilerplate (517 times / 139 apps)
- `contract/lower/src/buttons.rs:54-145` and `nodes.rs:834-844` **already automatically imply `appearance="none"`** whenever a `button`, `input`, or `textarea` writes any CSS UI 4 §7.2.1 disabling property (`background-color`, `background-image`, `border-*`, `border-radius`).
- Authors/agents still stamped `appearance="none"` 517 times because:
  1. Transparent/unstyled pressable buttons (icon buttons, tab buttons, card wrappers with only `padding`/`flex`/`color`) stay native `appearance="auto"` unless `appearance="none"` is written.
  2. `contract/lower/src/warnings/container.rs:37-43` (`lower-flex-on-block`) only recognizes `button` as a bare block when `appearance="none"` is explicitly written, not when `fields::disables` implies it!
  3. Docs/examples defensively include `appearance="none"` on styled buttons that don't need it.

### 1.3 Missing standard CSS shorthands (`padding-inline`/`block`, `margin-inline`/`block`, `border=0`)
- Standard CSS Logical Properties 1 (`padding-inline`, `padding-block`, `margin-inline`, `margin-block`) are currently refused on ordinary elements (`contract/lower/src/lint.rs:95-116`) — forcing `padding-left=12 padding-right=12` (169 lines / 87 apps) and `margin-left="auto" margin-right="auto"` (120 apps) — even though `inset-inline-*`/`inset-block-*` are admitted (`style_names.rs:258-261`) and `padding-inline` is admitted on `atom`s (`atoms/style.rs:271`).
- `border=0` (and `border-{top,right,bottom,left}=0`) is refused by `contract/lower/src/shorthands.rs:103-111` because it rejects `Expr::Number`, even though `border="0"` is valid and `padding=0` / `margin=0` / `border-width=0` / `border-radius=0` accept bare numeric `0`.

### 1.4 `app.forma` and Slate discoverability
- `forma/src/check/fold_tokens.rs:374-384` **already** accepts a single dark hex (`when dark-style=dim: #15202b`) under `under scheme=dark` and preserves the light half automatically, yet `.forma` doc comments (`forma/src/syntax.rs:105`) and corpus files show the verbose `light-dark(...)` repetition.
- `format_slate` preserves both unparenthesized (`button press=inc`) and parenthesized (`button(press=inc)`) props, and both `class=Card` and `style=[Card]`, leaving mixed idioms across `apps/`.

## 2. Candidate Directions for Panel Brainstorm

1. **Smart `on_accent_fill` contrast check in `lower-colour-one-scheme`** (exempt `#fff`/`white` text when the nearest `background-color` is a dark-enough fill in both light and dark schemes, e.g. WCAG relative luminance ≤ 0.20 on both sides of `light-dark(L, D)` or system/accent fills) + optionally warn on redundant `light-dark(X, X)` on non-exempt surfaces.
2. **Admit CSS Logical Properties 1 shorthands (`padding-inline`, `padding-block`, `margin-inline`, `margin-block`)** lowering to physical `padding-left`/`right`, `padding-top`/`bottom`, `margin-left`/`right`, `margin-top`/`bottom` (with conflict checks like `lint::inset_conflict`), and **admit numeric `border=0`** (`border-{top,right,bottom,left}=0`).
3. **Fix `lower-flex-on-block` (`warnings/container.rs`)** to recognize implied `appearance="none"` from `fields::disables`, and evaluate whether `pressable` or a cleaner bare-button story is warranted vs keeping single-spelling `button`.
4. **Docs/examples cleanup** for `forma` `under scheme=dark` single-colour branches and canonical `style=[...]` usage.
