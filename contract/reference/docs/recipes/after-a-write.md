# Recipe: after a write

Clear fields and close forms only on `ok: true`. On refusal, keep the draft and
show its reason.

| Origin collection write (LLP 1172.026.006) | Statement in an action |
| --- | --- |
| Insert with a generated key | `write collectionName.add(Shape(…))` with the key omitted. |
| Store a complete row | `write collectionName.put(Shape(…))` with every field supplied. |
| Change fields of a row | `write collectionName.set(key, field=value)` with the row's string key and each field that changes. An absent row is refused. |
| Remove a row | `write collectionName.remove(key)` with the row's string key. |
| Observe a write | Bind a distinct result name with `write result = …`. Read `pending(result)`, `failed(result)` or `failure(result)` in the component. |

A collection write reads state from the start of its turn and captures the
value when the action reaches it. Several writes in one action form one edit and settle together. Split an
action into separate turns if a path would write more than eight points.
Show a named write's failure and keep the draft available for the next
attempt. `pending(result)` stays true until the edit settles.

```contract
shape Tag
  name: string

shape Reply
  ok: bool
  error: string

component TagList
  state draft = ""
  resource tags = loadTags() as shape Tag[] else empty()
  mutation added as shape Reply refreshes tags then afterAdd
  derive addError = match added { case some(r) => r.error, case none => "" }
  derive shownError = pending(added) ? "" : failed(added) ? "Couldn't save the tag. Try again." : addError
  action edit(v: string)
    draft = v
  action add
    if draft.trim() != "" and not pending(added)
      send added = addTag(draft.trim())
  action afterAdd
    if match added { case some(r) => r.ok, case none => false }
      draft = ""
  view
    list appearance="auto" listStyle="inset-grouped" height="100%"
      section
        row gap=8 align-items="center"
          column flex=1 min-width=0 gap=4
            input value=draft input=edit submit=add placeholder="New tag"
              aria-label="New tag" testId="draft"
            if shownError != ""
              text shownError font="-exact-footnote" color="-exact-system-red" testId="add-error"
          button press=add disabled=(draft.trim() == "" or pending(added)) buttonStyle="filled" testId="add"
            text "Add"
      section
        for t in tags key=t.name
          row
            text t.name
```

```ts
import type { Answer, Result, Sources } from './app.contract.d.ts';

export const grants = '';

const tags: Result<'loadTags'> = [];
const sources: Sources = {
  loadTags: () => tags,
  addTag: ([name]) => {
    const same = tags.find((t) => t.name.toLowerCase() === name.toLowerCase());
    if (same) return { ok: false, error: `${same.name} is taken. Try another name.` };
    tags.push({ name });
    return { ok: true, error: '' };
  },
};
export const answer: Answer = (source, args, store, storage, native) => sources[source](args, store, storage, native);
```

```contract-test
test "a refused add keeps its text and says why; the next one clears it"
  type "draft" "Work"
  tap "add"
  clock data
  expect text "draft" == ""
  type "draft" "work"
  tap "add"
  clock data
  expect text "add-error" == "Work is taken. Try another name."
  expect text "draft" == "work"
  type "draft" "Home"
  tap "add"
  clock data
  expect tree missing "add-error"
```

`afterAdd` clears the draft only when its reply has `ok: true`; a request failure runs no
`then`. The pending guard stops a second Enter replacing the first reply (without a
`then`, `parallel` lands both). A `then` that closes a form checks the route first
([a navigation stack](navigation-stack.md)).

The module has no clock or randomness: a write that dates or rolls is sent
`time.epochAtZero + performanceNow()` and `time.seed` (`exactTime()`), the seed mixed
with what the write changes. A row seeded at install sorts by its given stamp until a write
restamps it. The agent's clock stands still at 2026-01-01 until `clock +N`: step it
between a test's writes, or they tie.
