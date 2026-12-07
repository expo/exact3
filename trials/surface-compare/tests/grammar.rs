//! Every form of the trial surface, beside its Contract twin: the two lower
//! to byte-identical plans. The tasks use most forms; this file holds the
//! rest (unions, sources, styles, tab routes, tasks, option views).

use surface_compare::{compile::compile_contract, compile_tsx};

const CONTRACT: &str = r##"routes nav
  tab inbox "/"
    message "/m/:id"
  tab settings "/settings"

shape Mail
  id: string
  subject: string
  read: bool

enum Load
  Idle
  Ready(count: number)
  Failed(reason: string)

source mail(box: string) as shape Mail[]
  url "https://example.com/api/{box}"

style Card
  padding=8
  background-color="#ffffff"

fn describe(l: Load): string = match l { case Idle => "idle", case Ready(n) => `${n} ready`, case Failed(r) => r }

component App
  state mode: enum<"list", "grid"> = "list"
  state load = Load.Idle
  state ticks = 0
  state chosen: option<Mail> = none
  resource box = mail("inbox") when mode == "list" as shape Mail[]
  mutation marked as shape Mail queue refreshes box then landed
  derive unread = box.filter((m) => not m.read).length
  derive heading = match chosen { case some(m) => m.subject, case none => "Inbox" }
  action pick(m: Mail)
    chosen = some(m)
    load = Load.Ready(unread)
  action mark(id: string)
    send marked = markRead(id)
  action landed
    load = Load.Failed("done")
  action tick
    ticks = ticks + 1
  action toggle
    mode = mode == "list" ? "grid" : "list"
  task clock when mode == "grid"
    every(1000, tick)
  view
    column class=Card gap=4
      text heading testId="heading"
      text describe(load) testId="load"
      button "Toggle" press=toggle testId="toggle"
      for m, i in box key=m.id
        Row(mail=m, index=i, open=pick)
          text m.subject
      match chosen
        case some(m)
          button "Mark read" press=mark(m.id) testId="mark"
        case none
          text "Nothing chosen" testId="none"

component Row
  props
    mail: Mail
    index: number
    open: action
  slot
  view
    button press=open(mail) testId=`row-${index}` font-weight=(mail.read ? 400 : 700)
      children
"##;

const TSX: &str = r##"const nav = defineRoutes({
  inbox: tab("/", { message: "/m/:id" }),
  settings: tab("/settings"),
});

interface Mail {
  id: string;
  subject: string;
  read: boolean;
}

type Load = { kind: "Idle" } | { kind: "Ready"; count: number } | { kind: "Failed"; reason: string };

type Mode = "list" | "grid";

const mail = defineSource((box: string): Mail[] => ({ url: "https://example.com/api/{box}" }));

const Card = defineStyle({ padding: 8, backgroundColor: "#ffffff" });

function describe(l: Load): string {
  return match(l, { Idle: () => "idle", Ready: (n) => `${n} ready`, Failed: (r) => r });
}

function App() {
  const mode = state<Mode>("list");
  const load = state(Load.Idle);
  const ticks = state(0);
  const chosen = state<Mail | undefined>(undefined);
  const box = resource<Mail[]>(mail("inbox"), { when: mode === "list" });
  const marked = mutation<Mail>({ mode: "queue", refreshes: [box], then: landed });
  const unread = box.filter((m) => !m.read).length;
  const heading = chosen?.subject ?? "Inbox";
  const clock = task(every(1000, tick), { when: mode === "grid" });

  function pick(m: Mail) {
    chosen = some(m);
    load = Load.Ready(unread);
  }
  function mark(id: string) {
    send(marked, markRead(id));
  }
  function landed() {
    load = Load.Failed("done");
  }
  function tick() {
    ticks = ticks + 1;
  }
  function toggle() {
    mode = mode === "list" ? "grid" : "list";
  }

  return (
    <column className={Card} gap={4}>
      <text testId="heading">{heading}</text>
      <text testId="load">{describe(load)}</text>
      <button onPress={toggle} testId="toggle">Toggle</button>
      {box.map((m, i) => (
        <Row key={m.id} mail={m} index={i} open={pick}>
          <text>{m.subject}</text>
        </Row>
      ))}
      {match(chosen, {
        some: (m) => <button onPress={() => mark(m.id)} testId="mark">Mark read</button>,
        none: () => <text testId="none">Nothing chosen</text>,
      })}
    </column>
  );
}

function Row({ mail, index, open, children }: { mail: Mail; index: number; open: (m: Mail) => void; children: JSX }) {
  return (
    <button onPress={() => open(mail)} testId={`row-${index}`} fontWeight={mail.read ? 400 : 700}>
      {children}
    </button>
  );
}
"##;

#[test]
fn every_form_lowers_to_its_contract_twins_plan() {
    let c = compile_contract(CONTRACT).unwrap_or_else(|e| panic!("the Contract twin: {e:#?}"));
    let t = compile_tsx(TSX).unwrap_or_else(|e| panic!("the TSX-like form: {e:#?}"));
    assert!(c.encode() == t.encode(), "the two lower to different plans");
}

/// The seed: one form spelled differently (the queue left off) is a
/// different plan, so the comparison above can fail.
#[test]
fn a_changed_form_is_a_different_plan() {
    let c = compile_contract(CONTRACT).unwrap();
    let t = compile_tsx(&TSX.replace("mode: \"queue\", ", "")).unwrap();
    assert!(c.encode() != t.encode());
}

/// Typed route parameters, `:id: uint` on a path and `page: uint = 1` in a
/// query, in each spelling.
const ROUTES_CONTRACT: &str = r#"routes nav
  home "/"
  book "/book/:id: uint"
  search "/search" ?page: uint = 1 & sort: string = newest

component App
  derive screen = top(nav)
  action open
    nav = push(nav, path("book", 7))
  view
    column gap=8
      if screen.name == "home"
        text "Library" testId="heading"
        button "Open" press=open testId="open"
      else
        text `${screen.name} ${screen.params.id}` testId="title"
"#;

const ROUTES_TSX: &str = r#"const nav = defineRoutes({
  home: "/",
  book: "/book/:id: uint",
  search: "/search?page: uint = 1 & sort: string = newest",
});

function App() {
  const screen = top(nav);

  function open() {
    nav = push(nav, path("book", 7));
  }

  return (
    <column gap={8}>
      {screen.name === "home" ? (
        <>
          <text testId="heading">Library</text>
          <button onPress={open} testId="open">Open</button>
        </>
      ) : (
        <text testId="title">{`${screen.name} ${screen.params.id}`}</text>
      )}
    </column>
  );
}
"#;

/// The two spellings of typed parameters lower to one plan, which keeps
/// the types (an untyped twin is another plan); a numeric address opens
/// alike in both, and a parameter of the wrong type is refused alike.
#[test]
fn typed_route_parameters_lower_and_run_alike() {
    use surface_compare::grade::{self, Task};
    let c = compile_contract(ROUTES_CONTRACT).unwrap_or_else(|e| panic!("{e:#?}"));
    let t = compile_tsx(ROUTES_TSX).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(c.encode() == t.encode(), "the two lower to different plans");
    let untyped = compile_tsx(&ROUTES_TSX.replace(": uint\",", "\",")).unwrap();
    assert!(untyped.encode() != t.encode(), "the type is not in the plan");
    let task = Task {
        id: "routes".into(),
        accept: "test \"an address\"\n  at \"/book/2\"\n  expect text \"title\" == \"book 2\"\n\ntest \"a press\"\n  tap \"open\"\n  expect text \"title\" == \"book 7\"\n".into(),
        answers: serde_json::json!([]),
        effects: serde_json::json!({
            "an address": {"url": "/book/2", "cold": ["title"]},
            "a press": {"url": "/book/7", "cold": ["title"]}
        }),
    };
    let (a, b) = (grade::run(&c, &task).unwrap(), grade::run(&t, &task).unwrap());
    assert_eq!(a.failures, []);
    grade::compare(&a, &b).unwrap();
    let wrong = |text: &str| text.replace("path(\"book\", 7)", "path(\"book\", \"x\")");
    let ce = compile_contract(&wrong(ROUTES_CONTRACT)).expect_err("a text id");
    let te = compile_tsx(&wrong(ROUTES_TSX)).expect_err("a text id");
    let ids = |e: &[contract::CompileError]| e.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&ce), ids(&te));
    assert!(!ids(&ce).is_empty());
    let bad = compile_tsx(&ROUTES_TSX.replace(":id: uint", ":id: "));
    assert_eq!(bad.expect_err("a parameter without its type")[0].id, "tsx-routes");
    let bad = compile_tsx(&ROUTES_TSX.replace("page: uint = 1", "page: uint ="));
    assert_eq!(bad.expect_err("a query parameter without its default")[0].id, "tsx-routes");
    let bad =
        compile_tsx(&ROUTES_TSX.replace("sort: string = newest", "sort: string = newest modal"));
    assert_eq!(bad.expect_err("a presentation in the query")[0].id, "tsx-routes");
    let field = "/search?page: uint = 1 render=request";
    let bad =
        compile_tsx(&ROUTES_TSX.replace("/search?page: uint = 1 & sort: string = newest", field));
    assert_eq!(bad.expect_err("a route field in the query")[0].id, "tsx-routes");
    let bad = compile_tsx(&ROUTES_TSX.replace("book: \"/book", "notfound: \"/book"));
    assert_eq!(bad.expect_err("a route that is not found")[0].id, "tsx-routes");
}
