# Exact 3 Live-Reloading TUI Harness Example (`LLP 1211.003`)

A minimal self-modifying coding-agent TUI harness built with Exact 3 Contract + `ibex3` TypeScript, running in `Mode::Inline` with native terminal scrollback.

## Build Stubs Once

```bash
./host/tui-stub/build-stubs.sh
```

## Run in Live-Reload Dev Mode

```bash
./host/tui-stub/target/release/exact-tui-build dev \
  --mode inline \
  --emit-dts host/tui-stub/examples/tui-live-harness/app.contract.d.ts \
  host/tui-stub/examples/tui-live-harness/terminal.contract \
  host/tui-stub/examples/tui-live-harness/app.ts
```

## Things to Try Live (Without Restarting)

- **Edit `terminal.contract`** in your editor (change the banner text, border color, or layout) — updates in place while preserving native scrollback and your prompt draft/caret.
- **Edit `app.ts`** — reloads inside the running `ibex3` VM while preserving the transcript and turn counter via `tui.hot.state("harness", ...)` and cleaning up old intervals via `tui.hot.dispose(...)`.
- **Self-modify from inside the harness:**
  - `/theme amber` (or `cyan`, `emerald`, `rose`, `next`) — patches `terminal.contract` on disk and reloads itself in place.
  - `/title MY CUSTOM HARNESS` — patches the Contract header title live.
  - `/bump-ts` — self-edits `AGENT_VERSION` in `app.ts` and live-reloads TS while keeping your full scrollback transcript.
  - `/stream long task` — runs an async streaming turn so you can trigger a reload mid-stream and watch it finish seamlessly.
  - `/pause` -> make edits -> `/apply` (or `Ctrl+Alt+R`) — manual/staged reload gating for multi-file edits.
  - `/overlay <auto|errors-only|off>` (or `--overlay` CLI flag) — let your own UI draw all normal reload indicators (`errors-only`) or suppress all automatic host strips (`off`; `Ctrl+Alt+D` still toggles diagnostics on demand).
  - `/rollback` (or `Ctrl+Alt+Z` or `kill -USR2 <pid>`) — instant rollback to the previous known-good generation in the 8-entry Generation Ring.
  - `/break-ts` — injects a broken wire return into `app.ts` to demonstrate automatic 500 ms probation rollback + host diagnostic overlay (`Ctrl+Alt+D` toggles full diagnostics).
