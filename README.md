# exact3

**Exact** is a framework for building apps for the web, iOS, Android, and later desktop and embedded hosts from one source. App authoring follows the `Contract → .ts → Rust` ladder ([LLP 1208](llp/1208-ibex3-and-the-three-language-data-layer.rfc.md), [LLP 1229](llp/1229-rust-reload-policy.rfc.md)): UI, schemas, queries, and closed synced writes are declared in Contract with CSS layout and styling; ordinary app logic is written in TypeScript (compiled to `.ibc` on `ibex3` on mobile and plain ESM on the web); custom Rust is reserved for deterministic games in `game/`, codecs, and native bindings. Each host presents the shared scene through the platform's own views and controls (the DOM on the web, UIKit on iOS, HWUI and native views on Android).

**exact3** holds the properties of [LLP 1172](llp/1172-exact-at-full-speed.rfc.md) from the start:

- one retained scene in Rust (`scene/`) as every presenter's model, applied by native hosts (`apple/`, `android/`), rendered by painted hosts (`painted/`, `host/linux/`, `host/terminal/`), and compiled to zero-default-script documents on the web (`web/`);
- a main thread that never waits on the engine, with one typed door for every completion and one record per turn;
- an app built from what it uses (`P9`), so a feature an app does not use costs it no bytes, launch time, or runtime work;
- every navigable state a URL (`P10`);
- source provenance for every fact (`P19`), and tools designed for agents from the start.

Public beta is scoped to **the web, iOS, and Android** around two real apps (`apps/shop` and an authenticated, offline `apps/notes` with TypeScript logic on `ibex3`, a declared collection on Exact's byte store, and 13 locked Beta device packages) plus two in-tree games across the same three platforms ([LLP 1207](llp/1207-refocusing-exact3-around-shipped-apps.rfc.md), [`rules/DEFERRED.md`](rules/DEFERRED.md)). Desktop app hosts (macOS, Windows, Linux, watchOS, tvOS) follow the beta; an ahead-of-schedule Wayland/panel Linux host (`host/linux/`, [LLP 1231](llp/1231-linux-host-on-the-flipper-one-panel.rfc.md)) and terminal host (`host/terminal/`) live in the tree behind `P9` link boundaries.

## Building

The Rust toolchain is pinned in `rust-toolchain.toml`; JavaScript tests run on [Bun](https://bun.sh).

```sh
bun install --frozen-lockfile
(cd semantics && bun install --frozen-lockfile)
cargo test --no-fail-fast
```

To build Hello from this checkout, run the CLI through Cargo. For your own site, see the [website guide](web/AUTHORING.md).

```sh
cargo run -p exact-cli --bin exact -- --static-web build apps/hello --out target/site/hello
```

Run the fast verification gate before submitting a branch to the merge queue:

```sh
scripts/gate
```

`scripts/gate` runs the blocking units a change selects within 30 s (`loop/tables/units/`). Longer, cross-platform, and device suites run in `scripts/hourly`.

## Submitting an authoring diary

Open a terminal in the project directory where you recorded the diary. Set the collector's base URL for this shell. The CLI appends `/v2/diary` when it sends.

```sh
export EXACT3_FEEDBACK_ENDPOINT=https://expo-authoring-diaries-v2.ccheever-0f6.workers.dev
```

- For the **active diary**, run `exact feedback preview` to review the items, then `exact feedback send` to submit them.
- For a **staged diary**, run `exact feedback send --staged SESSION_ID`. An agent can prepare the diary with `exact feedback stage` and give you the session ID it prints. For an existing staged file, the ID is its filename without `.json` in `.exact3/feedback/staged/`.

Confirm the send if prompted. A successful submission prints `Sent feedback diary` followed by a diary ID. A staged or queued result means the diary is still local. To delete a submitted diary, run `exact feedback delete --id DIARY_ID` from the same project directory.

### Suggested prompt for your agent

> Help me submit my Exact 3 authoring diary. Show me what will be sent and ask me to confirm.
> Use `exact feedback send --endpoint https://expo-authoring-diaries-v2.ccheever-0f6.workers.dev`.
> If the diary is staged, add `--staged` followed by its session ID. Give me the diary ID when the collector accepts it.
> If the CLI stages it locally, give me the full command with the endpoint and session ID to run in my terminal.

## Repository layout

- **Engine, layout, text, and scene:** `engine/core*` (the single shipping UI engine), `layout/` (CSS block/flex/grid/columns solvers), `text/` (shaping and typesetting), `scene/`, `painted/`, `vector/`, `motion/`.
- **Authoring and JS runtime:** `contract/` (Contract compiler and CLI), `forma/` (design tokens), `js/` (`ibex3` integration behind `js/api` and static admission in `js/admit`), `sdui/` (opt-in server-driven UI and streamed widgets).
- **Hosts and packages:** `web/` (`exact-static-web`, zero-script static routes), `apple/` (iOS UIKit applier and tool), `android/` (`android/session`, `android/hybrid`, `android/tool`), `modules/` (13 locked Beta packages and registry), `auth/`, `secrets/`.
- **Data, delivery, and tooling:** `store/` (native Format 2 and web OPFS byte store + collections), `delivery/`, `toolchain/` (signed prebuilt packs and updates), `cli/`, `diag/`, `session/`, `studio/`, `agent/mcp/`, `loop/`.
- **GPU and games (separate Cargo workspaces):** `gpu/` (`Metal`, `Vulkan`, and WebGPU command ring over `#![forbid(unsafe_code)]` `gpu/device`) and `game/` (deterministic ECS, 2D/3D/post/physics/audio/playtest/bake; see [LLP 1233](llp/1233-text-2d-gpu-and-game-graphics-architecture.research.md)).
- **Retiring exact2 reference copies (`copied/`):** `runner/` ([LLP 1230](llp/1230-retiring-exact-runner.rfc.md)), `vendor/taffy/`, `engine/host/`, `svg-filter/`, `textflow/`, and `scene/focus/` have been retired and deleted; `kernel/` (backed by `exact-layout`) remains only for `contract/cli` bake/previews, `exact-core-engine` opt-in `ssr` snapshots, and test/parity oracles.

## Where things are

- [`llp/`](llp/): the design record. [`llp/0000-exact3.explainer.md`](llp/0000-exact3.explainer.md) is the map.
- [`rules/RULES.md`](rules/RULES.md) and [`rules/DEFERRED.md`](rules/DEFERRED.md): the rules and beta scope that bind every change.
- [`AGENTS.md`](AGENTS.md) and [`TESTING.md`](TESTING.md): instructions for agents, the gate/queue workflow, and test guidelines.
