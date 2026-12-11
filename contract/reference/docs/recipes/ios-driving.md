# Recipe: driving iOS

**Live reload on Simulator:** run `exact dev ios` (or `exact dev ios --pick` to choose a
simulator, or `exact dev ios --sim <udid|name>`). Single-key controls in the terminal
launch or relaunch iOS (`i`), pick a simulator (`Shift+I`), toggle iOS logs (`l`), and
trigger rebuilds (`r`). For a non-interactive check, pass `--once`.

**Deterministic iOS sessions:** `exact` drives an app session directly on `ios` (as well
as hostlessly or on `web`) through the resident session verbs (`exact help`):

```sh
exact open ios /
exact requests ios
exact show ios
exact press ios add-item
exact type ios search --text "Milk"
exact back ios
exact close ios
```

**Verify and test:** run `exact test` for authored tests in `app.test.contract` and
`exact verify` for hostless state-space exploration and receipts ([tests](tests.md#before-you-call-it-done)).
Run `exact check ios` to validate iOS target admission before building.

**Simulator setup:** override the simulator status bar with:

```sh
xcrun simctl status_bar <udid> override --time 9:41
```

| Verb | What it does |
| --- | --- |
| `exact open ios <url>` | Starts or navigates the iOS session at `<url>`. |
| `exact press ios <test-id>` | Presses the first mounted node with that `testId` as one turn. |
| `exact type ios <test-id> --text <value>` | Sets a field's text as one turn. |
| `exact back ios` | Runs the platform's Back from the selected visit. |
| `exact scroll ios <test-id> ...` | Scrolls a container to an edge or by pixels. |
| `exact clock ios ...` | Advances the session clock deterministically. |
| `exact requests ios` / `exact answer ios` | Lists released requests and answers them without hitting the network. |
| `exact show ios [<test-id>]` | Reads screen or subtree texts and field values. |
| `exact inspect ios <test-id>` / `exact style ios <test-id> ...` | Reads source provenance, tokens, and computed style values. |
| `exact reopen ios <checkpoint>` | Reopens a fresh session replayed to a recorded checkpoint. |

- Drive controls by `testId` (their `accessibilityIdentifier`).
- Edits to `.contract` and `app.ts` reload under `exact dev ios`; manifest, asset, font,
  grant, and native package changes rebuild with `exact build ios --sdk simulator`
  ([mobile builds](mobile-build.md)).
