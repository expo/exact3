# Writing an app: the TSX-like spelling

An app is one file. Its first component is the screen; each other component is a piece of view you use by name. Every value has a type, every change happens in a handler, and the view is a pure function of the state: it reads values and never changes them. The compiler checks the whole file before anything runs, and a refusal names the line and the fix.

## Types

A record type names its fields. A field that may be absent is optional. A finite set of strings is a union of literals. A union of records is tagged by its variant's name.

```tsx
type Book = { id: string; title: string; note: string | undefined; shelf: "read" | "unread" };

type Load = { kind: "Idle" } | { kind: "Ready"; count: number };
```

## State and derived values

State is the data the app owns; it starts from a literal value. A derived value is an expression over state, recomputed when what it reads changes; nothing assigns it.

```tsx
function App() {
  const count = state(0);
  const books = state<Book[]>([]);
  const doubled = count * 2;
  const titles = books.map((b) => b.title);
```

## Handlers see the state from before they ran

A handler is the only place state changes. Every read inside a handler sees the state as it was when the handler started, and all its writes publish together when it ends. So a read after a write in the same handler still sees the old value, and the compiler refuses that read: bind the new value to a local first and use the local in both places.

```tsx
  function add(title: string) {
    const next = books.concat([{ id: title, title, note: undefined, shelf: "unread" } as Book]);
    books = next;
    count = next.length;
  }
```

A handler has no loops, no closures that change state, and no waiting. To change a list, compute the new list and assign it.

An optional value is either absent or holds one value. A handler gives it a value by assigning `some(v)`, and the view reads it with `match`, one view for each case.

```tsx
  const picked = state<Book | undefined>(undefined);
  function pick(b: Book) {
    picked = some(b);
  }
```

## Views

A view is elements with props. Text is an element's content. A condition chooses between views; a list repeats a view for each item and needs a key that names the item among the others; an optional value shows one view when it is present and another when it is absent. Give every element a test person reads a `testId`, and give a control without visible text an accessible label.

```tsx
  return (
    <column gap={8}>
      <text testId="count">{count} books</text>
      {count === 0 && <text testId="empty">Nothing yet</text>}
      {books.map((b) => <text key={b.id} testId={`book-${b.id}`}>{b.title}</text>)}
      {match(first(books), {
        some: (b) => <text testId="first">{b.title}</text>,
        none: () => <text testId="first">None</text>,
      })}
```

An event prop names the handler it runs, or calls one with arguments. A text field passes its new text to its handler.

```tsx
      <button onPress={() => add("Dune")} testId="add">Add</button>
      <input value={draft} onInput={setDraft} aria-label="Title" testId="draft" />
```

## Requests

A resource reads from a source when the app starts and again whenever its arguments change; `when` holds it back until a condition holds. Its value is the source's answer. `failed(r)` is true when the last read failed, and `refresh` asks again.

```tsx
  const notes = resource<Note[]>(loadNotes());
  const item = resource<Item>(loadItem(id), { when: id !== "" });
  function retry() { refresh(notes); }
```

A mutation is a slot that a handler fills by sending a request. Its value is absent until the answer lands. `failed(m)` is true when the last send failed, and the handler named by `then` runs after each answer lands. `refreshes` names the resources to read again when a send is made and when it lands. Show the failure, keep what the person typed, and let them try again.

```tsx
  const saved = mutation<Note>({ refreshes: [notes], then: landed });
  function save() { send(saved, addNote(draft.trim())); }
  function landed() { draft = ""; }
```

## Routes

Each screen has an address. The routes declare a name and a path for each screen; a path names its parameters with a colon. The router is a value: `top(nav)` is the current screen, with its `name` and its `params`. A handler moves by assigning a new value: `push` adds a screen, `replace` swaps the current one, `back` returns. Opening an address shows its screen, so the view reads the screen from the router, never from a separate state. A parameter may name its type after a second colon, as `:id: uint` for a whole number, and a query follows the path with each parameter's type and default; a handler that passes a value of another type is refused.

```tsx
const nav = defineRoutes({ home: "/", book: "/book/:id: uint", search: "/search?page: uint = 1" });

  function open(id: number) {
    nav = push(nav, path("book", id));
  }
```

## Components

A component declares its props with their types. A prop may be a handler, which the component calls with arguments. A component may own state of its own; each use has its own copy. A component that wraps other views places them where it writes `children`.

```tsx
function Stepper({ value, change }: { value: number; change: (n: number) => void }) {
  const open = state(false);
  return <button onPress={() => change(value + 1)}>+</button>;
}

function Card({ title, children }: { title: string; children: JSX }) {
  return (<column><text>{title}</text>{children}</column>);
}
```

## Time and the platform

A task runs a handler after a delay, or on an interval, while its condition holds. A `key` starts its delay again each time the key's value changes. Platform commands are called from a handler, like any other statement: `copyText`, `openURL`, `haptic`, `showModal`.

```tsx
  const reset = task(after(2000, hide), { when: copied, key: presses });
  function copy() {
    copyText(link);
    copied = true;
    presses = presses + 1;
  }
```
