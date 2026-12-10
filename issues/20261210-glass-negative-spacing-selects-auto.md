# A bound negative glass spacing selects the automatic gap

**Open · P2 · scene materials**

Reviewed at `c8fd61b7eb`. LLP 1184 covers boundaries and explicit defaults.

**Verification** Booted Contract plans in the hostless Android session and read their shared Material rows.

Bind `glassGroup` on a row with `gap=14` to a numeric state. With state `-2`, the published row has `group=1, group_spacing=14`. The reserved `-1` produces the same result. State `0` gives `group=2, group_spacing=0`. LLP 1053.000.000.000 D1 reserves exactly `-1` for automatic spacing. A bound `-2` should give explicit spacing of zero. On Apple the emitted spacing controls how far apart shapes can be and still merge.

The compiler rewrites the string `"auto"` to `-1`. Both numeric branches of the scene publisher treat every negative value as that sentinel. Compare against exactly `-1`, then clamp the other finite values as explicit spacings. Cover `-2`, `-1`, and `0` on a row with a nonzero gap. [Contract encoding](../contract/lower/src/values.rs#L50) · [Numeric projection](../engine/core-engine/src/carried.rs#L188) · [Native spacing](../apple/glass/GlassHost.swift#L290)
