# Recipe: ports, Bun and Chrome

**Ports.** Pass `--port <n>` to `exact dev` (0 selects an ephemeral port; omitting
`--port` scans `8765..=8864` on loopback). When serving a static publication with
`bun web/serve/serve.mjs --publication dist`, pass `--port <n>` to bind a specific
port. A storage store keeps its data per origin and port.

- **Bun and Chrome.** Set `CHROME=/absolute/path/to/chrome` to select the Chrome or
  Chromium executable used by `exact open web` and browser checks. Set `$BUN` if you
  need to select a specific Bun binary for helper scripts.
- **Isolated sessions.** `exact test` and `exact verify` run each test in a fresh
  hostless session with isolated state.
- **Resident sessions.** `exact open <url>` (or `exact open web <url>`, `exact open ios <url>`)
  holds one session under `.exact/` until `exact close`; `exact checkpoint` reads the
  current checkpoint and `exact reopen <checkpoint>` replays a fresh engine to it.
  `exact leases` lists active machine leases across sessions and worktrees.
