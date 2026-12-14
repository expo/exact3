# Enable `--compress-pngs` when compiling iOS asset catalogs

**Open · 2026-12-13 · `apple/tool` · LLP 1242 D3–D4**

When the shared iOS build adds asset catalog compilation, pass
`--compress-pngs` to `actool` by default in every optimization mode.
Xcode 27.1 enables it for iOS. As `man actool` explains, the flag applies
only to PNGs copied into the bundle. Choose `--optimization` for
`Assets.car` independently. Keep the portable development stamper in
`apple/stamp` free of Xcode dependencies.

In an iOS 27.1 simulator benchmark, two standalone app icons shrank from
28,662 to 18,908 bytes combined with identical decoded pixels. Median
decode and draw time fell from 161 to 114 µs for the 120 × 120 icon and
from 219 to 129 µs for the 152 × 152 icon. Each median covers 108 batches
of 60 decodes from memory across three runs.

Check the generated `actool` arguments and compare decoded pixels for
standalone iPhone and iPad icons with the flag on and off. Hold the catalog
optimization mode fixed for the comparison.
