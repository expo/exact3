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
type Tag = {
  name: string,
}

type Reply = {
  ok: bool,
  error: string,
}

source loadTags() -> Tag[]:
  url "https://tags.example/tags"

source addTag(name: string) -> Reply:
  url "https://tags.example/tags"
  method "POST"
  body json

component App:
  state draft = ""
  resource tags = loadTags() as shape Tag[] else empty()
  mutation added as shape Reply refreshes tags then afterAdd
  derive addError = match added { case some(r) => r.error, case none => "" }
  derive shownError = pending(added) ? "" : failed(added) ? "Couldn't save the tag. Try again." : addError
  action edit(v: string):
    draft = v
  action add:
    if draft.trim() != "" && !pending(added):
      send added = addTag(draft.trim())
  action afterAdd:
    if match added { case some(r) => r.ok, case none => false }:
      draft = ""
  view:
    column:
      input value=draft input=edit submit=add disabled=pending(added) placeholder="New tag" aria-label="New tag" testId="draft"
      button press=add disabled=(draft.trim() == "" || pending(added)) testId="add":
        text "Add"
      if shownError != "":
        text shownError testId="add-error"
      for t in tags key=t.name:
        text t.name
```

Point both sources at your tag service. The GET returns an array such as
`[{"name":"Work"}]`. The POST sends `{"name":"Home"}`. On success the service
returns `{"ok":true,"error":""}`. For a duplicate, return HTTP 200 with
`{"ok":false,"error":"Work is taken. Try another name."}` so the form can
display the reason.

A shaped reply refreshes the list and runs `afterAdd`. Only an accepted tag
clears the draft. A transport failure sets `failed(added)` and leaves the draft
available to retry. The pending guard covers both Enter and the Add button. If
a successful write closes a form, check that its route is still open first.
See [a navigation stack](navigation-stack.md).
