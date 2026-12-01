# exact-engine-interim

This crate implements `exact-engine-api::Engine` over the copied runner, the
engine product hosts drive. M2 brings posted input and due work under one
scheduler in that engine (LLP 1177 §5 and §8 item 14).

A presenter starts with `engine/api/src/lib.rs`, then `tests/host.rs` and the host steps
in `apps/notes/slice.toml`. Construct with
`Interim::from_plan(bytes, session, Box<dyn Platform>, Viewport, Links)`.
`Links` carries the runner's capabilities and the checked router selection. Choose
`CORE`, `ALL`, or individual links. The selected router supplies its runner factory,
URL check and live input binding installer to the host.
Construction refuses missing router, lists, canvas, format, geometry, `surface_answer` and
keyframes links by name, together. Selection and admission share the roster in
`runner/src/runner/links.rs`, used by both engines. The guard scans the decoded plan,
including action bytecode. Standard calls and selection use the same capability rule;
default-locale `formatTime` needs no format link when the plan carries no format data.
Text-axis animation admission still needs the runner's generated requirement declaration.

Open a URL, take a revision, present it, and acknowledge its header. Until acknowledgement,
changes coalesce and takes return nothing. A consumer that refuses the revision calls
`Engine::refuse(Acknowledgement)`: the next take is whole, even without another write.
Wrong sessions, document generations and revisions return `WrongSession`,
`StaleGeneration` and `OutOfOrder`. Refusing a settled revision is out of order.
A route-free engine opens `/`, reports `/`, and reopening it is an identity, without a turn
or publication. The location table currently refuses a `/` route pattern; the presenter
test records that disagreement without changing the location rules.

`Platform::measure` answers the kernel's synchronous text questions during host calls.
Its width is the widest allowed line: infinity is unwrapped and zero is the narrowest
wrapping, at every word boundary. Supply a positive finite viewport and font.
`resize` drains earlier posted input and lays out at the supplied viewport and font;
invalid components return `AppRefused`. Layout collects requests, cancellations and route
changes through the same path as a turn, including layout during `take_revision`.

`Event::Observed { record: Observation, value: Vec<u8> }` carries the generated record and
its value arena through the existing posted queue. It shares ordering, overload refusal,
turn records and session replay with `Text`, `Back` and `Press`; those events remain for
callers that need no platform interaction protocol. Identity errors and malformed value
ranges or UTF-8 are recorded without a write. Composition began/changed keeps that field's
published authored text while the platform owns marked text. Completion dispatches the
committed value; cancellation releases the latest authored value without dispatching the
marked text. Removed or replaced nodes retire their composition holds. A navigation
cancellation records the observation without posting Back or changing entries or URL;
completion runs Back. Focus and scroll observations record the platform's report without
creating authored writes.

`Shown` preserves its wrapper as the turn's cause and resolves through
`exact_scene::Snapshot::resolve` against both the last taken revision and a fresh projection
of the current kernel. Removed, rebound, covered, plain and disabled targets are dropped.
`post` returns `Queued` or `QueueFull`; `run` processes the oldest input or returns `Idle`.
Every synchronous question drains earlier input. A refused completion commits nothing.

On a native host each layout covers whole the header a route's bar shows and gives each
modal target the viewport's block. A route is a keyed node its outlet holds, so the bar's
title is the owning outlet's. What it covers and blocks is a function of the current tree:
the pass finds what the tree asks for in one walk of the page (none where the page has no
route, popover or `dialog`), sets it, and takes back what it gave before and the tree no
longer asks for, each row of its own record one probe of an index of that ask. A route that
says it has no bar (`navigationBar="none"`) asks for no cover: its header is the page's, as
written, and the scroll it names starts under it. A tree the
pass would refuse (a root made a `dialog`, whose block is its offer) is refused before the
kernel keeps it: a one-phase commit asks of the tree the batch proposes, before it writes, and
a staged one of its tree before it finishes, so nothing is answered again. The runner is built
with the check, so the boot's first commit is asked too: a session whose first tree the pass
would refuse is refused as an open, naming why. The check is asked of each modal target under
a root the batch can change (one whose tag, role, popover or position it writes, and each node
it places or makes a root, where it was none, with all that node holds), as the pass asks of
every one it visits; the pass itself asks every block before it writes one, so a refusal
leaves each block's measured size and the record as they were. A refused resize lays out
again only where a commit stood before the refusal, and journals a failure of that. Input
reaches no control its computed `visibility` hides, and the covered-header input cache reads
the same facts as the bar. A session that reached a state by edits lays out, covers, blocks,
titles and takes input as one opened in it, and a refused step is no step
(`src/cover_tests.rs`, `src/oracle_tests.rs`).

`Reply::Failed` carries `kind: FailureKind` beside its message. The closed kinds are
`Network`, `Timeout`, `Refused`, `Status` and `Decode`. The first three map to the copied
runner's corresponding transport failures. Status and decode faults map to its general
`error` classification. The loader preserves a transport's kind; its body ceiling and
teardown produce `Refused`.

`Interim::new` compiles source and uses the kernel's monospace measurer at `DEFAULT_VIEWPORT`.
Source construction and token editing live in `src/build.rs`; only `new` installs the
editor. A development consumer of delivered bytes calls
`Interim::development_sites(&mut self, bytes: &[u8])` with that plan's byte table,
produced by `SourceMap::development_table(plan_bytes, app_root)`. The reader validates
the plan digest and checksum before installing the table. Paths are compiler-recorded
public identities: app-relative paths, package paths, or one `exact:` prefix. The lookup
closure owns the table; a release consumer installs none and links none of its lookup
or destruction code. There is no `provenance/` crate in this tree; adopting its
shared record awaits that crate. Without a table, `Site` returns `AppRefused` and `Sources`
is empty. `SetToken` needs source-backed construction and returns the diff's changed lines.

Turns carry writes with assignment ranges when a source map exists, released work,
cancellations and the URL. Read scopes are owning instance keys joined by `/`, empty at
the root. The copied runner evaluates eagerly and keeps no account of reads; the slice
records that observation as awaited. No other slice step is awaited.

Acceptance: `cargo test -p exact-engine-interim -p exact-engine-slice`.
Retained seeds in `tests/notes_slice.rs`, `tests/regressions.rs`, `tests/presenter.rs` and
`tests/measurement.rs` mutate the same acceptance paths. The measurement comparison uses
the kernel's frames on both notes screens and a shrinking flex row with the same metrics.

The optimized binary check is explicit because it exceeds the blocking gate's bound:
`cargo test -p exact-engine-interim --test linking -- --ignored --nocapture`.
It builds hello consumers with the Apple tool's optimization settings, runs them, checks
symbols before stripping, then measures stripped copies. `all-host` is the retained
`ALL` construction seed. Core passes the absence check for formatting, geometry,
compiler and development-table code, the fallback measurer, Unicode line breaking and
list-engine symbols. Router, canvas and collection symbols remain in the explicit
awaited set; this check requires their presence until they move to the absence set.
The opaque styled examples pass the registry selection through a runtime value. They
exercise shown typing without a router and refuse a press on a covered entry with it.
The core example has a 300-byte allowance over the same example on main.
The opaque List example adds the List plan's captured clock, shown input, scroll and
receipt selections. It opens the plan, accepts a captured field edit and checks that
the linked binary leaves entry-binding maintenance to the routed product.
