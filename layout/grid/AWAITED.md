# Grid parity awaiting support

- Block-axis min-content and max-content can intern to the same space before grid sizing when the subtree has no available-block dependency.
- The absolute ratio case with a 20 px width needs the block solver's 90 px content floor.
- Two available-space cases still need fit-content offers to nested formatting contexts. One overflow extent case still needs the recorded grid extent.
- The track adapter reports `fit-content(50px)` as unsupported until it lowers the track to `GridTrackSize::FitContent`. Nested max() and clamp() lengths also await support.
- Control, replaced-leaf, scroll-extent, multicolumn, and paint-order cases wait for their corresponding layout interfaces. Block justify-items waits for block alignment.

## Recorded cases that differ beside the four closed classes

No recorded case of an absolutely positioned child's static position, a positioned child of a padded grid, a ratio item's size from its row, or a track narrower than its item's minimum differs: each is matched, partial or derived. Three recorded cases that name a grid differ.

| Cause | Cases | Representative |
| --- | --- | --- |
| The solver's projection has no line record for a grid item's text inside columns; the browser capture has one | 2 | `browser_columns.tsv/Chrome 156 end-aligned grid text` |
| The recording's content width excludes the scrollport that the browser's scroll width includes; neither projection decides it | 1 | `browser_flex.rs/173/display:grid;grid-template-rows:200px;align-items:end;width:100px;height:100px` |
