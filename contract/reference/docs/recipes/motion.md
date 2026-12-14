# Recipe: motion

`transition` handles changes; `keyframes` and `animation` handle entrances or loops;
`-exact-exit-animation` for removal, `-exact-layout-transition` for layout.

```contract
keyframes rise
  from opacity=0 translate="0px 8px"
keyframes leave
  to opacity=0 scale=0.96 animation-timing-function="ease-in"
keyframes breathe
  50% opacity=0.4

type Media = {
  prefersReducedMotion: bool,
}

component App
  resource media = exactViewport() as shape Media
  derive still = media.prefersReducedMotion
  state items = ["Kick", "Snare", "Hat"]
  state open = false
  action toggle
    open = !open
  action remove(name: string)
    items = items.filter(i => i != name)
  view
    column padding=16 gap=8
      button press=toggle testId="toggle"
        text "Details"
      text "Saving…" animation=(still ? "none" : "breathe 1.6s ease-in-out infinite")
      column height=(open ? "auto" : "0px") overflow="hidden" inert=(!open)
        -exact-layout-transition=(still ? "none" : "320ms ease")
        text "Shown" opacity=(open ? 1 : 0) transition=(still ? "none" : "opacity 200ms ease")
      for name, i in items key=name
        row gap=8 animation=(still ? "none" : `rise 300ms ${i * 60}ms both`)
          -exact-layout-transition=(still ? "none" : "320ms ease")
          -exact-exit-animation=(still ? "none" : "leave 200ms ease-in both")
          text name flex=1
          button press=remove(name) testId=`remove-${name}`
            text "Remove"
```

- **Animates:** translate, scale, rotate, opacity, colours, `box-shadow`, SVG geometry,
  numeric `height`, `font-weight`, `font-stretch`, `font-variation-settings`. Other layout
  properties are refused; use `-exact-layout-transition`. A native `button` animates
  only opacity and transforms.
- **Spring:** `-exact-spring(stiffness, damping, mass)` is transition timing without
  duration; `animation` refuses it.
- **Hover/focus scale:** `:hover` and `:focus-visible` accept `scale=1.08`. Set
  `transition="scale 150ms ease"` on the node. Paint and hits grow; layout stays fixed.
  Leaving restores it.
- **Keyframes:** literals or app `fn` on constants.
- **Exit:** an `if` arm or `for` row leaves layout at once, inert; siblings use their layout
  transitions. The exit must end. Unsupported in a screen being popped, and on Linux.
- **Layout:** moves/resizes the surface; children jump, unscaled.
  `sharedElement=` flies on iOS, macOS, Android and web, not Linux.
  Android: in-page only; no native dialogs or presentation zooms.
- **Expand/collapse:** keep content mounted in a clipped wrapper; toggle `height` between `"0px"` and `"auto"`. An `if` row appears at full size; siblings slide over it.
- **JS target:** bound exit/layout values must be binding literals.
- **Stagger:** use delays. After motion, use gated `after(ms, action)`.
- **Reduced motion:** gate on `exactViewport()`; drive `prefer prefers-reduced-motion reduce`.
  Apple and Android shared-element flights land at once.
- **Check:** `clock settle` ends it; `screenshot .exact/m.png over 600 every 50` films it.

## Synchronized animations

Equal durations alone let pulses start out of step. On hosts that support clock
timelines, add `use Activity from "exact:motion"` at the top of the file and
`animation-timeline=Activity` to each copy of the “Saving…” label. A label that
appears 400 ms into the 1.6 s loop joins a quarter of the way through. For a
separate group, declare `timeline Pending` and use `animation-timeline=Pending`.

The iOS target rejects `animation-timeline`. In a native view, capture
`let start = CACurrentMediaTime()` once for the group. Give each pulse the same
timing and set `animation.beginTime = layer.convertTime(start, from: nil)` in
[each layer’s local time](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/AdvancedAnimationTricks/AdvancedAnimationTricks.html).
