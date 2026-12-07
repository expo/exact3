//! What a component-owned request reads (LLP 1191 S4b): its instance's own
//! names, never a root name that happens to match, and the values they have
//! when the instance first renders.
//!
//! Each check runs an app and reads what the host was asked. Each seed is
//! the app written the way a defective lowering would leave it, or the
//! compiled plan with the lowering's work undone, run through the same
//! check.
use super::component_requests::{asked, boot, reply, shown, Receiver};
use exact_kernel::PropId;
use exact_plan::Plan;
use exact_runner::{DataSource, Event, Runner};

fn compiled(source: &str) -> Plan {
    contract::compile(source).unwrap_or_else(|e| panic!("{e}"))
}

/// What each boot of `plan` asks first, by URL tail.
fn mount_asks(plan: Plan) -> Vec<String> {
    let mut r = boot(plan, Receiver::default());
    asked(&mut r).into_iter().map(|t| t.0).collect()
}

/// A derive that only a resource reads, beside a root state of its name.
const DERIVED: &str = r##"shape Got
  phase: string
component App
  state lookup = "root"
  view
    column
      text lookup
      Card(id="a")
      Card(id="b")
component Card
  props
    id: string
  derive lookup = id
  resource got = receive(lookup) as shape Got
  view
    text `${id}:${got.phase}` testId=id
"##;

/// Seed: the resource reads the root's `lookup`, as a lift that left the
/// derive out resolves it.
const DERIVED_LOST: &str = r##"shape Got
  phase: string
component App
  state lookup = "root"
  view
    column
      text lookup
      Card(id="a", lookup=lookup)
      Card(id="b", lookup=lookup)
component Card
  props
    id: string
    lookup: string
  resource got = receive(lookup) as shape Got
  view
    text `${id}:${got.phase}` testId=id
"##;

#[test]
fn a_derive_only_a_resource_reads_is_the_instances_own() {
    assert_eq!(mount_asks(compiled(DERIVED)), ["a", "b"]);
    let seeded = mount_asks(compiled(DERIVED_LOST));
    assert_ne!(seeded, ["a", "b"], "the seed must fail the check");
    assert_eq!(seeded, ["root", "root"]);
}

/// Three instances outside every region whose requests read their own
/// state at mount, and one under an `if` its parent's state opens.
const BOOT_READS: &str = r##"shape Got
  phase: string
component App
  view
    column
      Gated(id="x")
      Searched()
      Parent()
component Gated
  props
    id: string
  state ready = true
  resource got = receive(id) when ready as shape Got
  view
    text `${id}:${got.phase}` testId="gated"
component Searched
  state q = "y"
  resource got = receive(q) as shape Got
  view
    text `${q}:${got.phase}` testId="searched"
component Parent
  state open = true
  view
    column
      if open
        Details(id="z")
component Details
  props
    id: string
  resource got = receive(id) as shape Got
  view
    text `${id}:${got.phase}` testId="details"
"##;

/// Seed: the plan with every child state started after boot settlement, as
/// before the fix: the requests are settled against states not yet started.
fn started_late(mut plan: Plan) -> Plan {
    let mut moved = 0;
    for i in 0..plan.slots.len() {
        let name = plan.str(plan.slots[i].name).to_string();
        let row = &mut plan.slots[i];
        if name.contains('#') && row.owner.is_none() && !row.late {
            row.late = true;
            moved += 1;
        }
    }
    assert_eq!(
        moved, 3,
        "the seed's anchor: the three states the requests read"
    );
    plan
}

#[test]
fn a_request_reading_its_instances_state_is_asked_at_the_first_mount() {
    let mut r = boot(compiled(BOOT_READS), Receiver::default());
    let mut first: Vec<String> = asked(&mut r).into_iter().map(|t| t.0).collect();
    first.sort();
    assert_eq!(first, ["x", "y", "z"]);
    assert_eq!(shown(&r, "searched").as_deref(), Some("y:"));
    let seeded = mount_asks(started_late(compiled(BOOT_READS)));
    assert!(
        !seeded.iter().any(|u| u == "x") && !seeded.iter().any(|u| u == "z"),
        "a gate read before its state starts asks nothing: {seeded:?}"
    );
    assert!(
        !seeded.iter().any(|u| u == "y"),
        "nor does an argument: {seeded:?}"
    );
}

/// A state the request reads that starts from a resource cannot start
/// before boot settlement: refused, with the repair.
#[test]
fn a_state_a_request_reads_may_not_start_from_a_resource() {
    let src = BOOT_READS
        .replace("      Searched()\n", "      Searched(seed=feed.phase)\n")
        .replace(
            "component App\n",
            "component App\n  resource feed = receive(\"feed\") as shape Got\n",
        )
        .replace(
            "component Searched\n  state q = \"y\"",
            "component Searched\n  props\n    seed: string\n  state q = seed",
        );
    assert_eq!(src.matches("state q = seed").count(), 1, "the anchors");
    let e = contract::compile(&src).unwrap_err();
    assert_eq!(e.id, "syntax-child-request-state", "{e}");
    assert!(e.message.contains("starts from `feed`"), "{}", e.message);
}

/// A child state a request reads, whose callback's parameter has the name
/// of a root resource, beside that resource.
const SHADOWED_PARAMETER: &str = r##"shape Got
  phase: string
component App
  resource feed = receive("feed") as shape Got
  view
    column
      text feed.phase
      Labelled()
component Labelled
  state ids = ["y", "z"]
  state label = ids.map(feed => feed).join(",")
  resource got = receive(label) as shape Got
  view
    text `${label}:${got.phase}` testId="labelled"
"##;

/// The parameter reads its own value, not the root's `feed`: the state
/// starts before boot settlement and the request asks with it. Where the
/// state does read the root's `feed`, through a prop, it is refused.
#[test]
fn a_callback_parameter_named_as_a_root_resource_reads_its_own_value() {
    let mut r = boot(compiled(SHADOWED_PARAMETER), Receiver::default());
    let mut first: Vec<String> = asked(&mut r).into_iter().map(|t| t.0).collect();
    first.sort();
    assert_eq!(first, ["feed", "y,z"]);
    assert_eq!(shown(&r, "labelled").as_deref(), Some("y,z:"));
    let anchor = "ids.map(feed => feed)";
    assert_eq!(SHADOWED_PARAMETER.matches(anchor).count(), 1, "the anchor");
    // Free, the root's `feed` reaches the state through a prop.
    let free = SHADOWED_PARAMETER
        .replace(anchor, "ids.map(id => tag)")
        .replace("      Labelled()\n", "      Labelled(tag=feed.phase)\n")
        .replace(
            "component Labelled\n",
            "component Labelled\n  props\n    tag: string\n",
        );
    assert_eq!(free.matches("tag").count(), 3, "the anchors");
    let e = contract::compile(&free).unwrap_err();
    assert_eq!(e.id, "syntax-child-request-state", "{e}");
    assert!(e.message.contains("starts from `feed`"), "{}", e.message);
}

fn press<D: DataSource>(r: &mut Runner<D>, id: &str) {
    let key = r.kernel().find_first_by_test_id(id).unwrap();
    let view = r.kernel().node_by_key(key).unwrap().id;
    r.dispatch(view, Event::Press).unwrap();
}

/// A child's `refresh feed` under a parameter named `feed`, beside a root
/// resource of that name.
const SHADOWED: &str = r##"shape Got
  phase: string
component App
  resource feed = receive("root") as shape Got
  view
    column
      text feed.phase testId="root"
      Card(id="c")
component Card
  props
    id: string
  resource feed = receive(id) as shape Got
  action retry(feed: string)
    refresh feed
  view
    button press=retry("x") testId="retry"
      text feed.phase
"##;

/// Seed: the child's action refreshes the root's `feed`, as a lift that
/// let the parameter hide the child's resource leaves it.
const SHADOWED_ROOT: &str = r##"shape Got
  phase: string
component App
  resource feed = receive("root") as shape Got
  action again(feed: string)
    refresh feed
  view
    column
      text feed.phase testId="root"
      Card(id="c", retry=again)
component Card
  props
    id: string
    retry: action(string)
  resource feed = receive(id) as shape Got
  view
    button press=retry("x") testId="retry"
      text feed.phase
"##;

/// What pressing retry asks, once both requests have answered.
fn retry_asks(plan: Plan) -> Vec<String> {
    let mut r = boot(plan, Receiver::default());
    for (_, ticket) in asked(&mut r) {
        r.fulfill(ticket, reply("1")).unwrap();
    }
    press(&mut r, "retry");
    asked(&mut r).into_iter().map(|t| t.0).collect()
}

#[test]
fn a_childs_refresh_under_a_same_named_parameter_refreshes_its_own_resource() {
    assert_eq!(retry_asks(compiled(SHADOWED)), ["c"]);
    assert_eq!(retry_asks(compiled(SHADOWED_ROOT)), ["root"], "the seed");
}

/// A child's mutation named as a roster function: a call of the function
/// is still the function's.
const NAMED_MAX: &str = r##"shape Got
  phase: string
component App
  view
    column
      Card()
component Card
  mutation max as shape Got
  action save
    send max = receive("s")
  view
    column
      button press=save testId="save"
        text "save"
      text `${max(1, 3)}` testId="n"
"##;

#[test]
fn a_mutation_named_as_a_function_leaves_the_functions_calls() {
    let mut r = boot(compiled(NAMED_MAX), Receiver::default());
    assert_eq!(shown(&r, "n").as_deref(), Some("3"));
    press(&mut r, "save");
    assert_eq!(asked(&mut r).len(), 1, "the mutation is still the child's");
    let key = r.kernel().find_first_by_test_id("n").unwrap();
    let text = r.kernel().node_by_key(key).unwrap().props.str(PropId::Text);
    assert_eq!(text, Some("3"));
}
