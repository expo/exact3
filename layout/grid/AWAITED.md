# Grid parity awaiting support

- Ratio-dependent grid items still need an intrinsic contribution independent of the transferred preferred size. Fixed stretch areas, intrinsic tracks, transferred maxima, and authored overflow need separate assertions.
- Block-axis min-content and max-content can intern to the same space before grid sizing when the subtree has no available-block dependency.
- The absolute ratio case with a 20 px width needs the block solver's 90 px content floor.
- Standalone grid-root margin cases need placement by the adapter's viewport.
- Two available-space cases still need fit-content offers to nested formatting contexts. One overflow extent case still needs the recorded grid extent.
- The track adapter reports `fit-content(50px)` as unsupported until it lowers the track to `GridTrackSize::FitContent`. Nested max() and clamp() lengths also await support.
- Control, replaced-leaf, scroll-extent, multicolumn, and paint-order cases wait for their corresponding layout interfaces. Block justify-items waits for block alignment.
