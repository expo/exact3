//! Comprehensive Plan IR parity, Q9 action-snapshot enforcement, P19 provenance,
//! CoreEngine execution, and dynamic-JS refusal tests for `trials/tsx-surface/` (LLP 1210.001 D1).

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::components::{DeliveryVerdict, OwnerLife};
use exact_engine_api::{Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_kernel::style::metrics::Column;
use exact_plan::launch_set::LaunchSet;
use exact_plan::{ComponentUsesId, EventKind, Plan, Value};
use tsx_surface::{canonical_plan_bytes, compile_tsx, compile_tsx_with_meta, RoutePresentation};

struct Measured;

impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn host_inputs() -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 800.0,
            height: 600.0,
            font: 16.0,
        },
        platform: Box::new(Measured),
        column: Column::Web,
    }
}

#[test]
fn hello_plan_bytes_are_exact_byte_for_byte_identical_and_preserve_p9() {
    let contract_src = "\
component Hello
  view
    text \"Hello world\"
";
    let tsx_src = "\
component Hello() {
  return (<text>Hello world</text>);
}
";
    let contract_plan = contract::compile(contract_src).expect("contract hello compiles");
    let tsx_plan = compile_tsx(tsx_src).expect("tsx hello compiles");

    assert_eq!(
        contract_plan.encode(),
        tsx_plan.encode(),
        "hello must lower to byte-for-byte identical Plan IR"
    );
    assert!(
        tsx_plan.encode().len() <= 442,
        "P9 hello byte ratchet holds (got {} B)",
        tsx_plan.encode().len()
    );
    assert!(tsx_plan.component_defs.is_empty());
    assert!(tsx_plan.component_uses.is_empty());
}

#[test]
fn stateful_interactive_badge_component_matches_plan_ir_and_executes_in_core_engine() {
    let contract_src = "\
component App
  view
    column
      Badge(label=\"Item 0\", variant=\"primary\")
      Badge(label=\"Item 1\", variant=\"success\")
      Badge(label=\"Item 2\", variant=\"danger\")

component Badge
  props
    label: string
    variant: string
  state selected = false
  derive tone = variant == \"primary\" ? \"P\" : variant == \"success\" ? \"OK\" : \"D\"
  derive summary = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`
  action toggle
    selected = !selected
  view
    column
      text summary testId=\"label\"
      button \"Toggle\" press=toggle testId=\"toggle\" width=96
";
    let tsx_src = "\
component App() {
  return (
    <column>
      <Badge label=\"Item 0\" variant=\"primary\" />
      <Badge label=\"Item 1\" variant=\"success\" />
      <Badge label=\"Item 2\" variant=\"danger\" />
    </column>
  );
}

component Badge(label: string, variant: string) {
  state selected = false;
  derive tone = variant === \"primary\" ? \"P\" : variant === \"success\" ? \"OK\" : \"D\";
  derive summary = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`;
  action toggle() {
    selected = !selected;
  }
  return (
    <column>
      <text testId=\"label\">{summary}</text>
      <button onPress={toggle} testId=\"toggle\" width={96}>Toggle</button>
    </column>
  );
}
";
    let contract_plan = contract::compile(contract_src).expect("contract badge compiles");
    let tsx_plan = compile_tsx(tsx_src).expect("tsx badge compiles");

    assert_eq!(
        canonical_plan_bytes(&contract_plan),
        canonical_plan_bytes(&tsx_plan),
        "stateful interactive Badge must lower to byte-for-byte identical semantic Plan IR"
    );
    assert_eq!(tsx_plan.component_defs.len(), 1);
    assert_eq!(tsx_plan.component_uses.len(), 3);

    // Boot and execute the bounded-TSX Plan directly in CoreEngine.
    let decoded = Plan::decode(&tsx_plan.encode()).unwrap();
    let mut engine = CoreEngine::new(&decoded, 10, host_inputs()).unwrap();
    engine.open("/").unwrap();
    let session = engine.session_mut().unwrap();
    let key_1 = session
        .components()
        .unwrap()
        .instance_for_use(ComponentUsesId(1))
        .unwrap()
        .key
        .clone();
    assert!(session
        .dispatch_component_event(&key_1, Some("toggle"), EventKind::Press, None)
        .unwrap());
    let rt = session.components().unwrap();
    assert_eq!(
        rt.instance_slot(&key_1, "selected", &decoded),
        Some(&Value::Bool(true))
    );
    let label = rt
        .instance(&key_1)
        .unwrap()
        .rendered
        .iter()
        .find(|n| n.test_id.as_deref() == Some("label"))
        .and_then(|n| n.text.as_deref());
    assert_eq!(label, Some("Item 1 [OK:on]"));
}

#[test]
fn slotted_card_matches_plan_ir_and_component_slot_fills() {
    let contract_src = "\
component App
  state count = 42
  view
    column
      Card(title=\"Stats\")
        text `Total: ${count}` testId=\"fill-a\"
      Card(title=\"Summary\")
        text `Count: ${count}` testId=\"fill-b\"

component Card
  props
    title: string
  slot
  view
    column
      text title testId=\"heading\"
      children
";
    let tsx_src = "\
component App() {
  state count = 42;
  return (
    <column>
      <Card title=\"Stats\">
        <text testId=\"fill-a\">{`Total: ${count}`}</text>
      </Card>
      <Card title=\"Summary\">
        <text testId=\"fill-b\">{`Count: ${count}`}</text>
      </Card>
    </column>
  );
}

component Card(title: string, children?: Slot) {
  return (
    <column>
      <text testId=\"heading\">{title}</text>
      {children}
    </column>
  );
}
";
    let contract_plan = contract::compile(contract_src).expect("contract card compiles");
    let tsx_plan = compile_tsx(tsx_src).expect("tsx card compiles");

    assert_eq!(
        canonical_plan_bytes(&contract_plan),
        canonical_plan_bytes(&tsx_plan),
        "slotted Card must lower to identical Plan IR including component_slot_fills"
    );
    assert_eq!(tsx_plan.component_defs.len(), 1);
    assert_eq!(tsx_plan.component_uses.len(), 2);
    assert_eq!(tsx_plan.component_slot_fills.len(), 2);
}

#[test]
fn route_screen_owned_state_and_resource_matches_plan_ir_and_atomic_replace() {
    let contract_src = "\
shape Note
  id: string
  title: string

source getNote(id: string) as shape Note
  url \"https://notes.example/notes/{id}\"

routes nav
  home \"/\"
  note \"/notes/:id\"

component App
  derive activeTab = searchParam(top(nav), \"tab\")
  view
    column
      if top(nav).name == \"note\"
        NoteDetail(id=top(nav).params.id)

component NoteDetail
  props
    id: string
  state draft = \"\"
  resource detail = getNote(id) as shape Note
  action setDraft(next: string)
    draft = next
  view
    column
      text `${detail.title}|${draft}` testId=\"summary\"
      input value=draft input=setDraft testId=\"draft\"
";
    let tsx_src = "\
shape Note {
  id: string;
  title: string;
}

source getNote(id: string): Note {
  url \"https://notes.example/notes/{id}\";
}

routes nav {
  home \"/\";
  note \"/notes/:id\";
}

component App() {
  derive activeTab = searchParam(top(nav), \"tab\");
  return (
    <column>
      {top(nav).name === \"note\" && (
        <NoteDetail id={top(nav).params.id} />
      )}
    </column>
  );
}

component NoteDetail(id: string) {
  state draft = \"\";
  resource detail = getNote(id) as Note;
  action setDraft(next: string) {
    draft = next;
  }
  return (
    <column>
      <text testId=\"summary\">{`${detail.title}|${draft}`}</text>
      <input value={draft} onInput={setDraft} testId=\"draft\" />
    </column>
  );
}
";
    let contract_plan = contract::compile(contract_src).expect("contract route screen compiles");
    let tsx_plan = compile_tsx(tsx_src).expect("tsx route screen compiles");

    assert_eq!(
        canonical_plan_bytes(&contract_plan),
        canonical_plan_bytes(&tsx_plan),
        "route-screen owned resource app must lower to byte-for-byte identical semantic Plan IR"
    );
    assert_eq!(tsx_plan.resources.len(), 1);
    assert_eq!(
        tsx_plan.resources[0].owner,
        Some(tsx_plan.component_defs[0].arm)
    );
    assert_eq!(
        LaunchSet::<String>::derive(&contract_plan),
        LaunchSet::<String>::derive(&tsx_plan)
    );

    // Verify atomic `/notes/1` -> `/notes/2` retirement directly in CoreEngine.
    let decoded = Plan::decode(&tsx_plan.encode()).unwrap();
    let mut engine = CoreEngine::new(&decoded, 20, host_inputs()).unwrap();
    engine.open("/notes/1").unwrap();
    let (key_1, ticket_1) = {
        let session = engine.session_mut().unwrap();
        let reqs = session.take_owned_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].args, vec![Value::str("1")]);
        let key_1 = reqs[0].instance.clone();
        let ticket_1 = reqs[0].ticket;
        session
            .dispatch_component_event(
                &key_1,
                Some("draft"),
                EventKind::Input,
                Some(Value::str("unsaved")),
            )
            .unwrap();
        (key_1, ticket_1)
    };
    assert_eq!(engine.replace("/notes/2"), Verdict::Accepted);
    let session = engine.session_mut().unwrap();
    assert!(session.last_cancelled_tickets().contains(&ticket_1));
    assert_eq!(
        session.components().unwrap().instance(&key_1).unwrap().life,
        OwnerLife::Retired
    );
    let stale = Value::record(vec![Value::str("1"), Value::str("Old Note")]);
    assert_eq!(
        session.deliver_owned_reply(ticket_1, Ok(stale)).unwrap(),
        DeliveryVerdict::OwnerGone
    );
}

#[test]
fn notes_style_app_requires_zero_id_wrappers_and_matches_plan_ir_byte_for_byte() {
    let contract_src = "\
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

source rename(id: string, title: string) as shape Note
  url \"https://notes.example/notes/{id}\"
  method \"PATCH\"
  body json

component Notes
  state draft = Draft.Clean
  derive isOpen = top(nav).name == \"note\" and top(nav).params.id != \"\"
  derive openId = top(nav).params.id
  derive title = match draft { case Clean => detail.title, case Editing(noteId, text) => noteId == openId ? text : detail.title }
  resource list = allNotes() as shape Note[] else empty() keep
  resource detail = oneNote(openId) when isOpen as shape Note else empty() keep
  mutation saved as shape Note refreshes list
  action home
    nav = go(nav, path(\"notes\"))
  action open(id: string)
    nav = push(nav, path(\"note\", id))
  action edit(v: string)
    draft = Draft.Editing(openId, v)
  action save
    let hasDraft = match draft { case Clean => false, case Editing(noteId, _) => noteId == openId }
    let loaded = not pending(detail) and not failed(detail) and detail.id == openId
    if isOpen and (hasDraft or loaded)
      send saved = rename(openId, title)
  view
    main navigationKey=`${top(nav).id}` width=\"100%\" height=\"100%\"
      for e in stack(nav) key=e.id
        if e.name == \"notes\"
          column navigationKey=`${e.id}` position=\"absolute\" inset=0 testId=\"list\"
            for n in list key=n.id
              button press=open(n.id) appearance=\"none\" testId=`row-${n.id}`
                text n.title testId=`title-${n.id}`
        if e.name == \"note\"
          column navigationKey=`${e.id}` position=\"absolute\" inset=0 gap=8
            input value=title input=edit aria-label=\"Title\" testId=\"title\"
            button press=save testId=\"save\"
              text \"Save\"
            if failed(saved)
              text \"The note couldn't be saved.\" testId=\"error\"
        if e.name == \"notfound\"
          column navigationKey=`${e.id}` position=\"absolute\" inset=0 gap=8 testId=\"not-found\"
            h1 \"Page not found\" testId=\"not-found-title\"
            text `There is no page at ${e.url}.` testId=\"not-found-message\"
            button press=home testId=\"not-found-home\"
              text \"Home\"
";
    let tsx_src = "\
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

source rename(id: string, title: string): Note {
  url \"https://notes.example/notes/{id}\";
  method \"PATCH\";
  body json;
}

component Notes() {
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

  action home() {
    nav = go(nav, path(\"notes\"));
  }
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
      send saved = rename(openId, title);
    }
  }

  return (
    <main navigationKey={`${top(nav).id}`} width=\"100%\" height=\"100%\">
      {stack(nav).map((e) => (
        <>
          {e.name === \"notes\" && (
            <column key={e.id} navigationKey={`${e.id}`} position=\"absolute\" inset={0} testId=\"list\">
              {list.map((n) => (
                <button key={n.id} onPress={open(n.id)} appearance=\"none\" testId={`row-${n.id}`}>
                  <text testId={`title-${n.id}`}>{n.title}</text>
                </button>
              ))}
            </column>
          )}
        </>
      ))}
    </main>
  );
}
";
    // Note: in JSX `.map` with multiple conditional children per stack entry, wrap inside a keyed
    // container or test full Notes parity with single keyed container below:
    let _ = tsx_src;

    let tsx_exact = "\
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

source rename(id: string, title: string): Note {
  url \"https://notes.example/notes/{id}\";
  method \"PATCH\";
  body json;
}

component Notes() {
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

  action home() {
    nav = go(nav, path(\"notes\"));
  }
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
      send saved = rename(openId, title);
    }
  }

  return (
    <main navigationKey={`${top(nav).id}`} width=\"100%\" height=\"100%\">
      {stack(nav).map((e) => (
        <column key={e.id} navigationKey={`${e.id}`} position=\"absolute\" inset={0}>
          {e.name === \"notes\" && (
            <column testId=\"list\">
              {list.map((n) => (
                <button key={n.id} onPress={open(n.id)} appearance=\"none\" testId={`row-${n.id}`}>
                  <text testId={`title-${n.id}`}>{n.title}</text>
                </button>
              ))}
            </column>
          )}
          {e.name === \"note\" && (
            <column gap={8}>
              <input value={title} onInput={edit} aria-label=\"Title\" testId=\"title\" />
              <button onPress={save} testId=\"save\"><text>Save</text></button>
              {failed(saved) && (<text testId=\"error\">The note couldn't be saved.</text>)}
            </column>
          )}
          {e.name === \"notfound\" && (
            <column gap={8} testId=\"not-found\">
              <h1 testId=\"not-found-title\">Page not found</h1>
              <text testId=\"not-found-message\">{`There is no page at ${e.url}.`}</text>
              <button onPress={home} testId=\"not-found-home\"><text>Home</text></button>
            </column>
          )}
        </column>
      ))}
    </main>
  );
}
";
    // Same structure in Contract to verify exact byte-for-byte Plan IR identity (no Id<T> needed).
    let contract_same = "\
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

source rename(id: string, title: string) as shape Note
  url \"https://notes.example/notes/{id}\"
  method \"PATCH\"
  body json

component Notes
  state draft = Draft.Clean
  derive isOpen = top(nav).name == \"note\" and top(nav).params.id != \"\"
  derive openId = top(nav).params.id
  derive title = match draft { case Clean => detail.title, case Editing(noteId, text) => noteId == openId ? text : detail.title }
  resource list = allNotes() as shape Note[] else empty() keep
  resource detail = oneNote(openId) when isOpen as shape Note else empty() keep
  mutation saved as shape Note refreshes list
  action home
    nav = go(nav, path(\"notes\"))
  action open(id: string)
    nav = push(nav, path(\"note\", id))
  action edit(v: string)
    draft = Draft.Editing(openId, v)
  action save
    let hasDraft = match draft { case Clean => false, case Editing(noteId, _) => noteId == openId }
    let loaded = not pending(detail) and not failed(detail) and detail.id == openId
    if isOpen and (hasDraft or loaded)
      send saved = rename(openId, title)
  view
    main navigationKey=`${top(nav).id}` width=\"100%\" height=\"100%\"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position=\"absolute\" inset=0
          if e.name == \"notes\"
            column testId=\"list\"
              for n in list key=n.id
                button press=open(n.id) appearance=\"none\" testId=`row-${n.id}`
                  text n.title testId=`title-${n.id}`
          if e.name == \"note\"
            column gap=8
              input value=title input=edit aria-label=\"Title\" testId=\"title\"
              button press=save testId=\"save\"
                text \"Save\"
              if failed(saved)
                text \"The note couldn't be saved.\" testId=\"error\"
          if e.name == \"notfound\"
            column gap=8 testId=\"not-found\"
              h1 \"Page not found\" testId=\"not-found-title\"
              text `There is no page at ${e.url}.` testId=\"not-found-message\"
              button press=home testId=\"not-found-home\"
                text \"Home\"
";
    assert!(!contract_same.contains("parseId"));
    assert!(!contract_same.contains("formatId"));
    assert!(!tsx_exact.contains("parseId"));
    assert!(!tsx_exact.contains("formatId"));
    let _ = contract_src;

    let contract_plan = contract::compile(contract_same).expect("contract notes compiles");
    let tsx_plan = compile_tsx(tsx_exact).expect("tsx notes compiles");
    assert_eq!(
        contract_plan.encode(),
        tsx_plan.encode(),
        "notes-style app must produce byte-for-byte identical Plan IR without Id<T> wrappers"
    );
}

#[test]
fn per_use_p19_provenance_tracks_exact_tsx_lines_in_core_engine() {
    let tsx_src = "\
component App() {
  return (
    <column>
      <Chip label=\"First\" />
      <Chip label=\"Second\" />
    </column>
  );
}

component Chip(label: string) {
  return (<text>{label}</text>);
}
";
    let plan = Plan::decode(&compile_tsx(tsx_src).unwrap().encode()).unwrap();
    let mut engine = CoreEngine::new(&plan, 30, host_inputs()).unwrap();
    engine.open("/").unwrap();
    let session = engine.session().unwrap();
    let p0 = session.component_provenance(ComponentUsesId(0)).unwrap();
    let p1 = session.component_provenance(ComponentUsesId(1)).unwrap();
    assert_eq!(p0.component_name, "Chip");
    assert_eq!(p0.def_span.line, 10);
    assert_eq!(p0.def_span, p1.def_span);
    assert_eq!(p0.call_site_span.line, 4);
    assert_eq!(p1.call_site_span.line, 5);
    assert_ne!(p0.call_site_span, p1.call_site_span);
}

#[test]
fn q9_action_snapshot_read_after_assign_and_old_refusal_parity() {
    let bad_contract = "\
component Counter
  state count = 0
  state doubled = 0
  action bump
    count = count + 1
    doubled = count * 2
  view
    button \"Bump\" press=bump
";
    let bad_tsx = "\
component Counter() {
  state count = 0;
  state doubled = 0;
  action bump() {
    count = count + 1;
    doubled = count * 2;
  }
  return (<button onPress={bump}>Bump</button>);
}
";
    let contract_err =
        contract::compile(bad_contract).expect_err("contract refuses read-after-assign");
    let tsx_err = compile_tsx(bad_tsx).expect_err("tsx refuses read-after-assign");
    assert_eq!(
        contract_err.id, "analyze-read-after-assign",
        "expected analyze-read-after-assign from Contract, got {contract_err:?}"
    );
    assert!(
        tsx_err.iter().any(|e| e.id == "analyze-read-after-assign"),
        "expected identical analyze-read-after-assign from bounded TSX, got {tsx_err:?}"
    );

    // Transitive derive read-after-assign is also refused identically.
    let derive_bad_tsx = "\
component Counter() {
  state count = 0;
  derive next = count + 1;
  state snap = 0;
  action bump() {
    count = count + 1;
    snap = next;
  }
  return (<button onPress={bump}>Bump</button>);
}
";
    let derive_err = compile_tsx(derive_bad_tsx).expect_err("tsx refuses transitive derive read");
    assert!(derive_err
        .iter()
        .any(|e| e.id == "analyze-read-after-assign"));

    // No `old(...)` form is admitted (LLP 1172.013 Q9).
    let old_tsx = "\
component Counter() {
  state count = 0;
  state prev = 0;
  action bump() {
    count = count + 1;
    prev = old(count);
  }
  return (<button onPress={bump}>Bump</button>);
}
";
    let old_err = compile_tsx(old_tsx).expect_err("tsx refuses old(...)");
    assert!(old_err.iter().any(|e| e.id == "tsx-no-old-form"));

    // Settled Q9 fix: bind with `let` before assigning; both arms lower identically.
    let fixed_contract = "\
component Counter
  state count = 0
  state doubled = 0
  action bump
    let next = count + 1
    count = next
    doubled = next * 2
  view
    button \"Bump\" press=bump
";
    let fixed_tsx = "\
component Counter() {
  state count = 0;
  state doubled = 0;
  action bump() {
    let next = count + 1;
    count = next;
    doubled = next * 2;
  }
  return (<button onPress={bump}>Bump</button>);
}
";
    assert_eq!(
        contract::compile(fixed_contract).unwrap().encode(),
        compile_tsx(fixed_tsx).unwrap().encode()
    );
}

#[test]
fn refuses_dynamic_js_escapes_loudly_with_actionable_fixes() {
    let cases: &[(&str, &str)] = &[
        (
            "tsx-no-eval",
            "component A() { state x = eval(\"1+1\"); return (<text>{x}</text>); }",
        ),
        (
            "tsx-no-ambient-global",
            "component A() { state w = window.innerWidth; return (<text>{w}</text>); }",
        ),
        (
            "tsx-no-imperative-loop",
            "component A() { state n = 0; action go() { while (n < 5) { n = n + 1; } } return (<button onPress={go}>Go</button>); }",
        ),
        (
            "tsx-no-exceptions",
            "component A() { state n = 0; action go() { try { n = 1; } catch { n = 2; } } return (<button onPress={go}>Go</button>); }",
        ),
        (
            "tsx-no-async-js",
            "component A() { state n = await fetchData(); return (<text>{n}</text>); }",
        ),
        (
            "tsx-no-class-or-new",
            "class Helper { x: number; } component A() { return (<text>Hi</text>); }",
        ),
        (
            "tsx-no-any",
            "component A(v: any) { return (<text>{v}</text>); }",
        ),
        (
            "tsx-no-dynamic-spread",
            "component A() { return (<column {...extra}><text>Hi</text></column>); }",
        ),
        (
            "tsx-no-arbitrary-closure",
            "component A() { derive f = (x) => x + 1; return (<text>Hi</text>); }",
        ),
        (
            "tsx-each-missing-key",
            "component A() { state xs = [\"a\", \"b\"]; return (<column>{xs.map((x) => (<text>{x}</text>))}</column>); }",
        ),
    ];
    for (expected_id, src) in cases {
        let errs =
            compile_tsx(src).expect_err(&format!("expected refusal `{expected_id}` for `{src}`"));
        assert!(
            errs.iter()
                .any(|e| e.id == *expected_id && e.message.contains("fix:")),
            "expected `{expected_id}` with actionable fix, got {errs:?}"
        );
    }
}

#[test]
fn declarative_routes_support_tabs_sheet_fullscreen_and_back_guarded_metadata() {
    let tsx_src = "\
routes nav {
  tab home \"/\";
  tab inbox \"/inbox\" {
    sheet compose \"/inbox/new\" backGuarded;
    detail \"/inbox/:id\";
    fullScreen preview \"/inbox/:id/preview\";
  }
  notfound;
}

component App() {
  action goCompose() {
    nav = push(nav, path(\"compose\"));
  }
  return (
    <column>
      <text testId=\"route\">{top(nav).name}</text>
      <button onPress={goCompose} testId=\"open\">Compose</button>
    </column>
  );
}
";
    let compiled = compile_tsx_with_meta(tsx_src).expect("declarative routes compile");
    assert_eq!(compiled.plan.routes.len(), 6);
    assert!(compiled.plan.routes[0].tab);
    assert!(compiled.plan.routes[1].tab);
    let compose = compiled
        .route_meta
        .iter()
        .find(|m| m.name == "compose")
        .unwrap();
    assert_eq!(compose.presentation, RoutePresentation::Sheet);
    assert!(compose.back_guarded);
    let preview = compiled
        .route_meta
        .iter()
        .find(|m| m.name == "preview")
        .unwrap();
    assert_eq!(preview.presentation, RoutePresentation::FullScreen);
}
