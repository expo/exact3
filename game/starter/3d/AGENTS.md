# This game

A lit 3D game on the Exact game engine, in a directory of its own. `src/lib.rs` is the game
(state, tick, sunlit 3D scene, lighting and post presets), `src/main.rs` its window, `page.mjs`
and `web/index.html` its page, and `tests/game.rs` its hostless test and the drive its proof runs.

## Commands

Run each from this directory. Each forwards to the engine's tool.

| Command | What it does |
|---|---|
| `./game test [filter]` | The hostless tests. A filter that names no test is refused with the names. |
| `./game prove` | The drive's hashes on this machine and as wasm32, each uninterrupted, from a save loaded back at every pin and from a fresh start: all must agree at every pin. |
| `./game inspect` | Builds once, renders deterministic offscreen PNGs into `target/inspect/` (`start.png`, `settled.png`, plus any `inspect/*.script` or `--shot NAME:TICKS[:INPUT]`), and prints luminance, clipping, contrast, and pixel-delta diagnostics. |
| `./game ship` | `test`, `prove`, then the delivery pages, held to their tier and to `page-records.json`; prints the directory to publish. |
| `./game dev` | The loop that reloads a running game. Until it is built, its refusal names the command that builds and serves the page once. |
| `./game guide` | Prints the engine's guide, as it is at this game's engine. Read it before writing. |
| `./game engine --at <path>` | Links a checkout of the recorded commit. The `engine` link stays uncommitted. |
| `./game engine <commit>` | Moves the game to another engine commit, and keeps the move only where `test` and `prove` pass. |

Bare `cargo run` can reuse stale code after an engine switch. On a verified checkout, use `pin=$(git -C engine rev-parse HEAD) && cargo run --locked --target-dir "target/manual-$pin"` to open the window. `./game inspect` renders deterministic offscreen screenshots and objective lighting/contrast diagnostics into `target/inspect/` so you can visually verify composition, exposure, and motion after every visual edit.

## The engine

`Cargo.toml` names the engine once, `[package.metadata.exact-game] engine = "<commit>"`, and
every dependency on it is a path through the `engine` link. Every command first checks that
the link's checkout is at that commit with nothing changed, and that this game's
`rust-toolchain.toml`, its profiles, its `[workspace.package]` and its lock are the engine's.
Do not edit those to make a build pass: a command that refuses says which one differs.

## Lighting and look

`src/lib.rs` uses `exact_game_3d::Lighting` (`golden_hour`, `day`, `overcast`, `twilight`,
`night`) and `ShadowQuality::High` (12-tap Vogel PCF + RPDB + cascade cross-fading) paired
with `exact_game_post::LookPreset` (horizon-based GTAO `AmbientOcclusion`, `ContactShadows`,
`Grade`, `Bloom`, `ToneMap::filmic()`, `Vignette`), plus procedural PBR `SurfacePattern`s
(`Stone`, `Cobble`, `Stucco`, `Shingles`, `Brick`, `Planks`, `Grass`, animated `Water`),
sunlit sky clouds, and architectural `Shape` builders (`beveled_cuboid`, `arch`, `gable_roof`,
`lathe`, `wedge`, `heightfield`, `grass_tuft`). Press `Space` in the window or page to cycle
lighting moods, and read `game/guide/SPATIAL.md` in the engine checkout for the full lit-3D
cookbook (shadows, contact shadows, surface patterns, atmosphere/clouds, IBL, lamps, glows,
and 3D particles).

## Rules

- **A refusal names its fix.** Every refusal ends `fix: …` with the command or the edit. Do that.
- **Deterministic.** A tick uses `exact_game_core::math`, never host math, clocks or threads;
  arithmetic that may wrap says so. `./game prove` is what shows it.
- **`present` only reads.** What is seen is declared from saved state; a tick never draws.
- **A pin moves only on purpose.** A changed rule moves the pins in `tests/game.rs` (the report
  prints the new values); `IDENTITY.logic` changes when an older save would mean something else.
- **Check first.** A new rule gets its line in the scenario, and a seeded failure the test
  refuses, before the rule is written.
