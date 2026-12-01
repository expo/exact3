# This game

A game on the Exact game engine, in a directory of its own. `src/lib.rs` is the game (state, tick,
what is seen), `src/main.rs` its window, `page.mjs` and `web/index.html` its page, and
`tests/game.rs` its hostless test and the drive its proof runs.

## Commands

Run each from this directory. Each forwards to the engine's tool.

| Command | What it does |
|---|---|
| `./game test [filter]` | The hostless tests. A filter that names no test is refused with the names. |
| `./game prove` | The drive's hashes on this machine and as wasm32, each uninterrupted, from a save loaded back at every pin and from a fresh start: all must agree at every pin. |
| `./game ship` | `test`, `prove`, then the delivery pages, held to their tier and to `page-records.json`; prints the directory to publish. |
| `./game dev` | The loop that reloads a running game. Until it is built, its refusal names the command that builds and serves the page once. |
| `./game guide` | Prints the engine's guide, as it is at this game's engine. Read it before writing. |
| `./game engine --at <path>` | Points this game at an engine checkout (the `engine` link, which is never committed). |
| `./game engine <commit>` | Moves the game to another engine commit, and keeps the move only where `test` and `prove` pass. |

`cargo run` opens the window; `cargo run -- --held --ticks 60 --hash` runs it with no window.

## The engine

`Cargo.toml` names the engine once, `[package.metadata.exact-game] engine = "<commit>"`, and
every dependency on it is a path through the `engine` link. Every command first checks that
the link's checkout is at that commit with nothing changed, and that this game's
`rust-toolchain.toml`, its profiles, its `[workspace.package]` and its lock are the engine's.
Do not edit those to make a build pass: a command that refuses says which one differs.

## Rules

- **A refusal names its fix.** Every refusal ends `fix: …` with the command or the edit. Do that.
- **Deterministic.** A tick uses `exact_game_core::math`, never host math, clocks or threads;
  arithmetic that may wrap says so. `./game prove` is what shows it.
- **`present` only reads.** What is seen is declared from saved state; a tick never draws.
- **A pin moves only on purpose.** A changed rule moves the pins in `tests/game.rs` (the report
  prints the new values); `IDENTITY.logic` changes when an older save would mean something else.
- **Check first.** A new rule gets its line in the scenario, and a seeded failure the test
  refuses, before the rule is written.
