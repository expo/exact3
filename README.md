# exact3

**Exact** is a framework for building apps for the web, iOS, macOS, Android, Linux, Windows and watchOS from one source. An app's logic and views are written in Contract, Exact's language, with layout and styling in the vocabulary of CSS. A Rust engine shared by every host runs the app, and each host presents it through the platform's own views and controls: the DOM on the web, UIKit on iOS, AppKit on the Mac. What the author writes is the web's; what the author leaves unsaid (controls, colour, type, motion, gestures, accessibility) comes out as a hand-built app on that platform would have it.

**exact3** rebuilds Exact's core in a new repository. It keeps the same product: the same hosts, the same Contract, the same scope. What changes is the core, so that the properties of [LLP 1172](llp/1172-exact-at-full-speed.rfc.md) hold from the first commit:

- one retained scene in Rust as every presenter's model, applied by the native hosts, rendered by the painted hosts and compiled away on the web;
- a main thread that never waits on the engine, and a runner with one typed door for every completion and one record per turn;
- an app built from what it uses, so a feature an app does not use costs it no bytes, launch time or runtime work;
- every navigable state a URL;
- source provenance for every fact, and tools designed for agents from the start.

The current Exact, exact2, is the oracle of behaviour: its Lean semantics, its differential tests, Chrome layout parity and its apps' captured plans judge what exact3 copies or replaces. The plan is [LLP 1177](llp/1177-exact3.rfc.md).

Platforms arrive in this order: the web, iOS, macOS, Android, Windows, Linux, then watchOS and the others.

## Building

The Rust toolchain is pinned in `rust-toolchain.toml`; the JavaScript tests run on [Bun](https://bun.sh).

```sh
bun install --frozen-lockfile
(cd semantics && bun install --frozen-lockfile)
cargo test --no-fail-fast
```

To build Hello from this checkout, run the CLI through Cargo. For your own site, see the [website guide](web/AUTHORING.md).

```sh
cargo run -p exact-cli --bin exact -- --static-web build apps/hello --out target/site/hello
```

The gate is one command, `scripts/gate`. M1 brings a toolchain published for each green commit, so that a new machine does not compile Exact to build an app.

## Status

M0 is under way. On `main`:

- the design record (`llp/`) and the rules (`rules/RULES.md`);
- exact2's kernel, runner, compiler, semantics and web target, copied as the reference, each naming its oracle in `copied/`;
- the operation table and the diagnostic record (`cli/`, `diag/`), with `exact fix`;
- the engine's contracts as an executable model, and the explorer that holds it to its laws (`model/`, `explore/`, `explore-engine/`);
- the location value (`location/`);
- `exact governs <path>`: the documents, properties and checks that govern a path;
- the web fixture's bar and the Forma workload, as definitions (`apps/web-fixture`, `apps/forma-workload`);
- the walking skeleton: hello on the web as a document with no script (`web/`), and on the iOS simulator through a scene record and a 144-line applier (`scene/`, `apple/`);
- the single-source trial: rules written once and printed to Rust, JavaScript and Lean (`trials/single-source/`).

Still to come in M0: hello's launch read on a phone.

| Milestone | What it holds | State |
|---|---|---|
| M0 | The loop, the contracts and a walking skeleton: the 30 s gate and the merge queue with its privacy check; the operation table and the diagnostic record; the shell's contracts as executable code, and the hostless explorer against the door; readings of exact2 and the agent benchmark's baseline; trials of the link model, the layout unit and the location value; the copied crates building; the web fixture and the Forma workload defined; M3's budget. It ends with hello running from Contract source to pixels on the web and the iOS simulator, with ratchets on its size, launch and web bytes | In progress. In: the design record and five research texts (LLP 1177.001 to 1177.005); of the copied reference crates, the kernel and its leaf crates (number text, colour, SVG filters, motion, text flow, the patched Taffy), with their tests. To follow: the runner, compiler, semantics and web reference copies, the loop, the command, and the contracts model |
| M1 | The core, in order: the scene's comparison and a hostless painted reader, the shell, the web runtime, the Apple applier, the resident session. One complete slice comes first, on the web and then iOS; then hello, Caltrain, the web fixture and the Forma workload. A toolchain per green commit | In progress |
| M2 | The decision point: the shop benchmark's app on the web and iOS, on a phone and in the field, measured against exact2's head on the same day | Not started |
| M3 | The other platforms, in the order above, with packages, delivery and signing | Not started |
| M4 | exact2's apps move to exact3, and exact2 goes into maintenance | Not started |

## Where things are

- [`llp/`](llp/): the design record. [`llp/0000-exact3.explainer.md`](llp/0000-exact3.explainer.md) is the map.
- [`rules/RULES.md`](rules/RULES.md): the rules that bind every change.
- [`AGENTS.md`](AGENTS.md): instructions for agents working here.
