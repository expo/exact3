# unbridled (`ub`)

A minimal coding & design agent TUI harness built on `exact-terminal`, `.contract`, `ibex3`, and OpenRouter.

## Design

- **Two complementary tools:**
  - `ibex` — fast, sandboxed in-process TypeScript/JavaScript executed on `exact3`'s `ibex3` VM (disposable realm per call, 64 MiB heap limit, hard timeout, intrinsic lockdown). Includes:
    - `state` — durable, host-owned, versioned session KV store persisted atomically to `$SESSION_DIR/state.json` alongside `transcript.json`.
    - `lib` — reusable session TypeScript modules (`lib.save(name, src)` → `import { ... } from "./lib/<name>"` in later turns, plus `import { ... } from "@ub/ui"`).
    - `ui` (`@ub/ui`, wire schema `ub: 1`) — pure data-returning widgets (`column`, `row`, `text`, `metric`, `progress`, `barChart`, `sparkline`, `table`, `statusList`, `badge`, `code`, `divider`) plus:
      - `ui.panel(...)` / `ui.entry(...)` / `ui.clear()` — live pinned SDUI dashboard or inline transcript card.
      - `ui.ask(ui.form|confirm|pick(...))` — pauses the logical tool call (never a live VM stack), renders an interactive form in the terminal (`text`, `select`, `checkbox`/`confirm`), validates required fields, and returns typed JSON answers.
      - `ui.preview({ title, contract, reducer?, initial_state?, width?, height? })` — compiles and boots a sandboxed `.contract` (+ optional `ibex3` reducer) prototype in an isolated child `exact-terminal` host without ever replacing `ub`'s outer shell.
  - `bash` — runs `bash -lc` in your working directory (process-group timeout & cancellation, detached jobs via `nohup`) for `cargo`, `git`, `scripts/gate`, and file tooling.
- **Model-owned context:** `transcript.json` and `state.json` are written after every turn and reloaded if edited on disk.
- **OpenRouter-only:** one API key (`OPENROUTER_API_KEY` or saved `0600` under `$HOME/.config/unbridled/keys`), live model catalog (`/api/v1/models`), unified `reasoning.effort`, and real cost/token telemetry.

## Slash Commands

| Command | Description |
|---|---|
| `/model [slug]` | Choose an OpenRouter model (searchable picker, or pass any `provider/model` slug directly; `Ctrl+P`) |
| `/effort [level]` | Set OpenRouter `reasoning.effort` (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`) |
| `/btw <question>` | Ask a forked, read-only side question concurrently without interrupting the active agent or polluting `transcript.json` |
| `/usage` | Show session context, token/cache totals, cost, `transcript.json` path, and OpenRouter key balance |
| `/state` | Show durable `ibex` session state (`state.json` revision and keys) |
| `/lib` | List saved reusable TypeScript modules (`./lib/*.ts`) |
| `/sdui clear` | Dismiss the active pinned SDUI panel |
| `/preview close` | Close the active sandboxed `.contract` preview pane |
| `/settings` | Configure `OPENROUTER_API_KEY` (mode `0600`), bash timeout, and compact vs full tool output (`Ctrl+O`) |
| `/goal [text\|clear]` | Pin a persistent session objective shown above the prompt and injected into every turn (survives `transcript.json` edits) |
| `/new` | Start a fresh session (`transcript.json` + `state.json`) |
| `/help` | Show commands and shortcuts |
| `/quit` | Exit |

## Build & Run

From the repository root:

```bash
cargo run --release -p unbridled --bin ub
```

CLI options:
- `ub --fullscreen` (`-f`) — alternate-screen fullscreen mode (default is inline scrollback)
- `ub --model <provider/model>` (`-m`) — override model
- `ub --effort <level>` (`-e`) — override reasoning effort
- `ub --goal "<objective>"` (`-g`) — set initial persistent goal
- `ub -p "<prompt>"` — headless one-shot mode

## Tests

```bash
cargo test -p unbridled
```
