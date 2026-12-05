//! Class 1 (Forms & validation) and Class 2 (Async data & offline state) tasks (T01–T04).

use super::{BakeoffTask, RuntimeCheck, TaskClass};

const BASE_FORMA: &str = "\
forma app

theme
  accent = #2563eb  scheme=fixed
  ink = #111827  scheme=fixed
  surface = #ffffff  scheme=fixed
";

pub fn tasks() -> Vec<BakeoffTask> {
    vec![
        // T01: Class 1 — Forms & validation (task 1)
        BakeoffTask {
            id: "T01_signup_form",
            class: TaskClass::FormsAndValidation,
            title: "Controlled registration form with inline validation",
            brief: "Build a controlled registration form with displayName and handle inputs, inline validation messages when displayName is empty or handle is shorter than 3 characters, a Submit button disabled until valid, and an IME-safe confirmation state.",
            contract_src: "\
component SignupForm
  state displayName = \"\"
  state handle = \"\"
  state submitted = false
  derive nameMissing = displayName.trim().length == 0
  derive handleShort = handle.trim().length < 3
  derive canSubmit = not nameMissing and not handleShort
  action setName(v: string)
    displayName = v
    submitted = false
  action setHandle(v: string)
    handle = v
    submitted = false
  action submit
    if canSubmit
      submitted = true
  view
    column gap=12 padding=\"16px\"
      h1 \"Create account\" testId=\"heading\"
      input value=displayName input=setName aria-label=\"Display name\" testId=\"name-input\"
      if nameMissing
        text \"Display name is required\" color=\"#dc2626\" testId=\"name-error\"
      input value=handle input=setHandle aria-label=\"Handle\" testId=\"handle-input\"
      if handleShort
        text \"Handle needs at least 3 characters\" color=\"#dc2626\" testId=\"handle-error\"
      button \"Continue\" press=submit disabled=not canSubmit testId=\"submit\"
      if submitted
        text `Welcome, ${displayName}` testId=\"confirmed\"
",
            tsx_src: "\
component SignupForm() {
  state displayName = \"\";
  state handle = \"\";
  state submitted = false;
  derive nameMissing = displayName.trim().length === 0;
  derive handleShort = handle.trim().length < 3;
  derive canSubmit = !nameMissing && !handleShort;

  action setName(v: string) {
    displayName = v;
    submitted = false;
  }
  action setHandle(v: string) {
    handle = v;
    submitted = false;
  }
  action submit() {
    if (canSubmit) {
      submitted = true;
    }
  }

  return (
    <column gap={12} padding=\"16px\">
      <h1 testId=\"heading\">Create account</h1>
      <input value={displayName} onInput={setName} aria-label=\"Display name\" testId=\"name-input\" />
      {nameMissing && (
        <text color=\"#dc2626\" testId=\"name-error\">Display name is required</text>
      )}
      <input value={handle} onInput={setHandle} aria-label=\"Handle\" testId=\"handle-input\" />
      {handleShort && (
        <text color=\"#dc2626\" testId=\"handle-error\">Handle needs at least 3 characters</text>
      )}
      <button onPress={submit} disabled={!canSubmit} testId=\"submit\">Continue</button>
      {submitted && (
        <text testId=\"confirmed\">{`Welcome, ${displayName}`}</text>
      )}
    </column>
  );
}
",
            seeded_fault_contract: "\
component SignupForm
  state displayName = \"\"
  action setName(v: string)
    displayName = v
    displayName = displayName.trim()
  view
    input value=displayName input=setName
",
            seeded_fault_tsx: "\
component SignupForm() {
  state displayName = \"\";
  action setName(v: string) {
    displayName = v;
    displayName = displayName.trim();
  }
  return (<input value={displayName} onInput={setName} />);
}
",
            expected_contract_fault_id: "analyze-read-after-assign",
            expected_tsx_fault_id: "analyze-read-after-assign",
            forma_src: BASE_FORMA,
            forma_token: "accent",
            forma_new_value: "#1d4ed8",
            max_plan_bytes: 8_192,
            runtime_check: RuntimeCheck::BootRoot,
        },
        // T02: Class 1 — Forms & validation (task 2)
        BakeoffTask {
            id: "T02_checkout_retry",
            class: TaskClass::FormsAndValidation,
            title: "Async checkout form with failure banner and retry",
            brief: "Build a shipping checkout form with address and postal code inputs, a declared POST order mutation, pending guard to prevent double submission, and an inline failure banner with a Retry button.",
            contract_src: "\
shape Receipt
  orderId: string
  status: string

source placeOrder(address: string, postal: string) as shape Receipt
  url \"https://shop.example/orders\"
  method \"POST\"
  body json

component CheckoutForm
  state address = \"\"
  state postal = \"\"
  state attempts = 0
  mutation order as shape Receipt
  derive valid = address.trim().length > 0 and postal.trim().length >= 5
  derive busy = pending(order)
  action setAddress(v: string)
    address = v
  action setPostal(v: string)
    postal = v
  action submit
    if valid and not busy
      let nextAttempts = attempts + 1
      attempts = nextAttempts
      send order = placeOrder(address, postal)
  view
    column gap=10 padding=\"16px\"
      h1 \"Shipping\" testId=\"title\"
      input value=address input=setAddress aria-label=\"Street address\" testId=\"address\"
      input value=postal input=setPostal aria-label=\"Postal code\" testId=\"postal\"
      button \"Place order\" press=submit disabled=not valid or busy testId=\"submit\"
      if busy
        text \"Submitting order...\" testId=\"pending\"
      if failed(order)
        row gap=8 testId=\"error-banner\"
          text \"Order failed. Please retry.\" color=\"#dc2626\" testId=\"error-msg\"
          button \"Retry\" press=submit testId=\"retry\"
",
            tsx_src: "\
shape Receipt {
  orderId: string;
  status: string;
}

source placeOrder(address: string, postal: string): Receipt {
  url \"https://shop.example/orders\";
  method \"POST\";
  body json;
}

component CheckoutForm() {
  state address = \"\";
  state postal = \"\";
  state attempts = 0;
  mutation order as Receipt;
  derive valid = address.trim().length > 0 && postal.trim().length >= 5;
  derive busy = pending(order);

  action setAddress(v: string) {
    address = v;
  }
  action setPostal(v: string) {
    postal = v;
  }
  action submit() {
    if (valid && !busy) {
      let nextAttempts = attempts + 1;
      attempts = nextAttempts;
      send order = placeOrder(address, postal);
    }
  }

  return (
    <column gap={10} padding=\"16px\">
      <h1 testId=\"title\">Shipping</h1>
      <input value={address} onInput={setAddress} aria-label=\"Street address\" testId=\"address\" />
      <input value={postal} onInput={setPostal} aria-label=\"Postal code\" testId=\"postal\" />
      <button onPress={submit} disabled={!valid || busy} testId=\"submit\">Place order</button>
      {busy && (<text testId=\"pending\">Submitting order...</text>)}
      {failed(order) && (
        <row gap={8} testId=\"error-banner\">
          <text color=\"#dc2626\" testId=\"error-msg\">Order failed. Please retry.</text>
          <button onPress={submit} testId=\"retry\">Retry</button>
        </row>
      )}
    </column>
  );
}
",
            seeded_fault_contract: "\
component CheckoutForm
  state attempts = 0
  action submit
    attempts = attempts + 1
    attempts = attempts + 1
  view
    button \"Place order\" press=submit
",
            seeded_fault_tsx: "\
component CheckoutForm() {
  state attempts = 0;
  action submit() {
    attempts = attempts + 1;
    attempts = attempts + 1;
  }
  return (<button onPress={submit}>Place order</button>);
}
",
            expected_contract_fault_id: "analyze-read-after-assign",
            expected_tsx_fault_id: "analyze-read-after-assign",
            forma_src: BASE_FORMA,
            forma_token: "ink",
            forma_new_value: "#0f172a",
            max_plan_bytes: 12_288,
            runtime_check: RuntimeCheck::BootRoot,
        },
        // T03: Class 2 — Async data & offline state (task 1)
        BakeoffTask {
            id: "T03_notes_offline",
            class: TaskClass::AsyncDataAndOffline,
            title: "Offline-friendly notes list with optimistic draft and refresh mutation",
            brief: "Build a notes list and inline editor backed by declared sources with keep/empty placeholders, loading/empty/error states, tagged Draft enum for optimistic edits, and a rename PATCH mutation that refreshes the list.",
            contract_src: "\
routes nav
  notes \"/\"
    note \"/notes/:id\"
  notfound

shape Note
  id: string
  title: string

enum Draft
  Clean
  Editing(noteId: string, text: string)

source allNotes() as shape Note[]
  url \"https://notes.example/notes\"

source oneNote(id: string) as shape Note
  url \"https://notes.example/notes/{id}\"

source renameNote(id: string, title: string) as shape Note
  url \"https://notes.example/notes/{id}\"
  method \"PATCH\"
  body json

component NotesOffline
  state draft = Draft.Clean
  derive isOpen = top(nav).name == \"note\" and top(nav).params.id != \"\"
  derive openId = top(nav).params.id
  derive title = match draft { case Clean => detail.title, case Editing(noteId, text) => noteId == openId ? text : detail.title }
  resource list = allNotes() as shape Note[] else empty() keep
  resource detail = oneNote(openId) when isOpen as shape Note else empty() keep
  mutation saved as shape Note refreshes list
  action open(id: string)
    nav = push(nav, path(\"note\", id))
  action edit(v: string)
    draft = Draft.Editing(openId, v)
  action save
    let hasDraft = match draft { case Clean => false, case Editing(noteId, _) => noteId == openId }
    let loaded = not pending(detail) and not failed(detail) and detail.id == openId
    if isOpen and (hasDraft or loaded)
      send saved = renameNote(openId, title)
  action reloadList
    refresh list
  view
    main navigationKey=`${top(nav).id}` width=\"100%\" height=\"100%\"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position=\"absolute\" inset=0 gap=8
          if e.name == \"notes\"
            column testId=\"list-screen\" gap=8
              if pending(list)
                text \"Loading notes...\" testId=\"loading\"
              if failed(list)
                button \"Retry load\" press=reloadList testId=\"retry-list\"
              if list.length == 0 and not pending(list)
                text \"No notes yet\" testId=\"empty\"
              for n in list key=n.id
                button press=open(n.id) appearance=\"none\" testId=`row-${n.id}`
                  text n.title testId=`title-${n.id}`
          if e.name == \"note\"
            column testId=\"detail-screen\" gap=8
              input value=title input=edit aria-label=\"Note title\" testId=\"title\"
              button \"Save\" press=save testId=\"save\"
              if failed(saved)
                text \"Save failed\" testId=\"save-error\"
",
            tsx_src: "\
routes nav {
  notes \"/\" {
    note \"/notes/:id\";
  }
  notfound;
}

shape Note {
  id: string;
  title: string;
}

enum Draft {
  Clean,
  Editing(noteId: string, text: string),
}

source allNotes(): Note[] {
  url \"https://notes.example/notes\";
}

source oneNote(id: string): Note {
  url \"https://notes.example/notes/{id}\";
}

source renameNote(id: string, title: string): Note {
  url \"https://notes.example/notes/{id}\";
  method \"PATCH\";
  body json;
}

component NotesOffline() {
  state draft = Draft.Clean;
  derive isOpen = top(nav).name === \"note\" && top(nav).params.id !== \"\";
  derive openId = top(nav).params.id;
  derive title = match (draft) {
    case Clean => detail.title,
    case Editing(noteId, text) => noteId === openId ? text : detail.title,
  };
  resource list = allNotes() as Note[] else empty() keep;
  resource detail = oneNote(openId) when isOpen as Note else empty() keep;
  mutation saved as Note refreshes list;

  action open(id: string) {
    nav = push(nav, path(\"note\", id));
  }
  action edit(v: string) {
    draft = Draft.Editing(openId, v);
  }
  action save() {
    let hasDraft = match (draft) {
      case Clean => false,
      case Editing(noteId, _) => noteId === openId,
    };
    let loaded = !pending(detail) && !failed(detail) && detail.id === openId;
    if (isOpen && (hasDraft || loaded)) {
      send saved = renameNote(openId, title);
    }
  }
  action reloadList() {
    refresh list;
  }

  return (
    <main navigationKey={`${top(nav).id}`} width=\"100%\" height=\"100%\">
      {stack(nav).map((e) => (
        <column key={e.id} navigationKey={`${e.id}`} position=\"absolute\" inset={0} gap={8}>
          {e.name === \"notes\" && (
            <column testId=\"list-screen\" gap={8}>
              {pending(list) && (<text testId=\"loading\">Loading notes...</text>)}
              {failed(list) && (<button onPress={reloadList} testId=\"retry-list\">Retry load</button>)}
              {list.length === 0 && !pending(list) && (<text testId=\"empty\">No notes yet</text>)}
              {list.map((n) => (
                <button key={n.id} onPress={open(n.id)} appearance=\"none\" testId={`row-${n.id}`}>
                  <text testId={`title-${n.id}`}>{n.title}</text>
                </button>
              ))}
            </column>
          )}
          {e.name === \"note\" && (
            <column testId=\"detail-screen\" gap={8}>
              <input value={title} onInput={edit} aria-label=\"Note title\" testId=\"title\" />
              <button onPress={save} testId=\"save\">Save</button>
              {failed(saved) && (<text testId=\"save-error\">Save failed</text>)}
            </column>
          )}
        </column>
      ))}
    </main>
  );
}
",
            seeded_fault_contract: "\
component BadOffline
  state x = 1
  action go
    x = 2
    x = x + 1
  view
    button \"Go\" press=go
",
            seeded_fault_tsx: "\
component BadOffline() {
  state x = await loadOffline();
  return (<text>{x}</text>);
}
",
            expected_contract_fault_id: "analyze-read-after-assign",
            expected_tsx_fault_id: "tsx-no-async-js",
            forma_src: BASE_FORMA,
            forma_token: "surface",
            forma_new_value: "#f8fafc",
            max_plan_bytes: 20_480,
            runtime_check: RuntimeCheck::BootRoot,
        },
        // T04: Class 2 — Async data & offline state (task 2)
        BakeoffTask {
            id: "T04_catalog_stale_reply",
            class: TaskClass::AsyncDataAndOffline,
            title: "Route-screen owned resource with atomic entity replace and stale-reply rejection",
            brief: "Build a product catalog detail screen component ItemDetail that owns both local draft note state and its getItem(id) resource under route /items/:id so replacing /items/1 with /items/2 atomically resets draft state and cancels in-flight /items/1 fetches.",
            contract_src: "\
shape Item
  id: string
  name: string

source getItem(id: string) as shape Item
  url \"https://catalog.example/items/{id}\"

routes nav
  home \"/\"
  item \"/items/:id\"

component CatalogApp
  derive activePanel = searchParam(top(nav), \"panel\")
  view
    column
      if top(nav).name == \"item\"
        ItemDetail(id=top(nav).params.id)

component ItemDetail
  props
    id: string
  state note = \"\"
  resource item = getItem(id) as shape Item
  action setNote(next: string)
    note = next
  view
    column
      text `${item.name}|${note}` testId=\"summary\"
      input value=note input=setNote testId=\"note\"
",
            tsx_src: "\
shape Item {
  id: string;
  name: string;
}

source getItem(id: string): Item {
  url \"https://catalog.example/items/{id}\";
}

routes nav {
  home \"/\";
  item \"/items/:id\";
}

component CatalogApp() {
  derive activePanel = searchParam(top(nav), \"panel\");
  return (
    <column>
      {top(nav).name === \"item\" && (
        <ItemDetail id={top(nav).params.id} />
      )}
    </column>
  );
}

component ItemDetail(id: string) {
  state note = \"\";
  resource item = getItem(id) as Item;
  action setNote(next: string) {
    note = next;
  }
  return (
    <column>
      <text testId=\"summary\">{`${item.name}|${note}`}</text>
      <input value={note} onInput={setNote} testId=\"note\" />
    </column>
  );
}
",
            seeded_fault_contract: "\
shape Item
  id: string
source getItem(id: string) as shape Item
  url \"https://catalog.example/items/{id}\"
component CatalogApp
  view
    ItemDetail(id=\"1\")
component ItemDetail
  props
    id: string
  resource item = getItem(id) as shape Item
  view
    text item.id
",
            seeded_fault_tsx: "\
shape Item { id: string; }
source getItem(id: string): Item { url \"https://catalog.example/items/{id}\"; }
component CatalogApp() { return (<ItemDetail id=\"1\" />); }
component ItemDetail(id: string) {
  resource item = getItem(id) as Item;
  return (<text>{item.id}</text>);
}
",
            expected_contract_fault_id: "type-child-resource",
            expected_tsx_fault_id: "type-child-resource",
            forma_src: BASE_FORMA,
            forma_token: "accent",
            forma_new_value: "#0ea5e9",
            max_plan_bytes: 16_384,
            runtime_check: RuntimeCheck::EntityReplace {
                initial_url: "/items/1",
                replace_url: "/items/2",
                first_id: "1",
                second_id: "2",
                input_test_id: "note",
            },
        },
    ]
}
