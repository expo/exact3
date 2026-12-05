//! One table of bar shapes, read three ways: the marks and the title the Rust renderer writes,
//! the marks and title `Kernel::route_bar` gives, and (host/web/tests/bar-table.test.mjs) what
//! `navigation/routes.js` marks and titles in a browser. Each row prints the document and the
//! kernel's reading for the browser test; a difference between web and native that is meant
//! is one row's `differs`, with its reason.

use exact_scene_schema::PropId;

/// A route's shapes: `ROUTE` is the keyed child's attributes, `BODY` its children.
const PAGE: &str = r#"routes nav
  home "/"
component App
  state inner = "inner"
  view
    view navigationKey=`${top(nav).id}` navigationBack="back"
      for visit in stack(nav) key=visit.id
        column navigationKey=`${visit.id}` testId="route"ROUTE
BODY
"#;

struct Row {
    name: &'static str,
    /// The route's own attributes.
    route: &'static str,
    /// Its children, indented under it.
    body: &'static str,
    /// The whole source, where the shape is not a route of `PAGE`.
    whole: Option<&'static str>,
    /// Why web and native differ here, where they are meant to.
    differs: Option<&'static str>,
}

const HEADING: &str = r#"            text "Title" role="heading" aria-level=1"#;

fn rows() -> Vec<Row> {
    let row = |name, route, body| Row {
        name,
        route,
        body,
        whole: None,
        differs: None,
    };
    vec![
        row("a header with one heading", "", "          header testId=\"h\"\nHEADING"),
        row(
            "a header hidden by visibility",
            "",
            "          header visibility=\"hidden\" testId=\"h\"\nHEADING",
        ),
        row(
            "a header whose heading is hidden",
            "",
            "          header testId=\"h\"\n            text \"Title\" role=\"heading\" aria-level=1 visibility=\"hidden\"\n            text \"Note\"",
        ),
        row(
            "a header in a hidden route",
            " visibility=\"hidden\"",
            "          header testId=\"h\"\nHEADING",
        ),
        row(
            "a header shown in a hidden route",
            " visibility=\"hidden\"",
            "          header visibility=\"visible\" testId=\"h\"\nHEADING",
        ),
        row(
            "a header that is a popover",
            "",
            "          header popover=\"manual\" id=\"pop\" testId=\"h\"\nHEADING",
        ),
        row(
            "a dialog first",
            "",
            "          dialog id=\"d\" testId=\"h\"\nHEADING\n          text \"Body\"",
        ),
        row(
            "a keyed child that names its own back navigation",
            " aria-description=inner",
            "          header testId=\"h\"\nHEADING",
        ),
        Row {
            name: "a keyed root with no route",
            route: "",
            body: "",
            whole: Some(
                "component App\n  view\n    view navigationKey=\"home\"\n      header testId=\"h\"\n        text \"Title\" role=\"heading\" aria-level=1\n      text \"Body\"\n",
            ),
            differs: None,
        },
    ]
}

/// The plan of `source`, a route's `aria-description` bound as its `navigationBack`: a keyed
/// child that names its own back navigation, as a plan the compiler did not write may say.
fn plan(source: &str) -> Vec<u8> {
    let mut plan = contract::compile(source).unwrap();
    for b in plan.bindings.to_mut() {
        if b.kind == exact_plan::BindingKind::Prop && b.id == PropId::AccessibilityHint as u16 {
            b.id = PropId::NavigationBack as u16;
        }
    }
    plan.encode()
}

/// What one reader made of a row: the test ids of the headers marked as a bar, and the title.
#[derive(Debug, PartialEq)]
struct Read {
    marks: Vec<String>,
    title: String,
}

fn test_id(k: &exact_engine_api::host_seams::web_runtime::WebDom, id: u32) -> String {
    k.node(id)
        .and_then(|n| n.props.str(PropId::TestId).map(str::to_owned))
        .unwrap_or_else(|| format!("#{id}"))
}

/// The kernel's reading: each route's bar header, and the selected route's bar title.
fn kernel(runner: &exact_engine_api::host_seams::web_runtime::WebRunner<()>) -> Read {
    let k = runner.kernel();
    let handlers = runner.handlers();
    let pressed = |id| {
        handlers
            .get(&id)
            .is_some_and(|kinds| kinds.contains(&exact_plan::EventKind::Press))
    };
    let (mut marks, mut title) = (vec![], String::new());
    let mut stack = k.roots();
    while let Some(id) = stack.pop() {
        let n = k.node(id).unwrap();
        stack.extend(n.children());
        if let Some(shape) = k.route_bar(id, &pressed) {
            marks.push(test_id(k, shape.header));
            title = (shape.heading.and_then(|h| k.bar_text(h))).unwrap_or_default();
        }
    }
    marks.sort();
    Read { marks, title }
}

/// The renderer's reading: the marked elements' test ids, and the document's route title.
fn rendered(root: &str, title: Option<String>) -> Read {
    let mut marks: Vec<String> = (root.split('<').skip(1))
        .map(|tag| tag.split('>').next().unwrap_or_default())
        .filter(|tag| tag.split(' ').any(|a| a == "data-exact-bar"))
        .filter_map(|tag| {
            let at = tag.find("data-testid=\"")? + "data-testid=\"".len();
            Some(tag[at..].split('"').next()?.to_string())
        })
        .collect();
    marks.sort();
    Read {
        marks,
        title: title.unwrap_or_default(),
    }
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// Every row's renderer reading is the kernel's, or differs as the row says and why. Each row
/// is printed, `bar-table {json}`, for the browser test to read the script's.
#[test]
fn the_renderer_marks_and_titles_each_bar_as_the_kernel_projects_it() {
    crate::link::link(crate::Linked {
        router: Some(exact_engine_api::host_seams::routing),
        ..crate::Linked::CORE
    });
    let mut wrong = vec![];
    for row in rows() {
        let source = match row.whole {
            Some(whole) => whole.to_string(),
            None => PAGE
                .replace("ROUTE", row.route)
                .replace("BODY", &row.body.replace("HEADING", HEADING)),
        };
        let decoded = exact_plan::Plan::decode(&plan(&source)).unwrap();
        let runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
            decoded,
            (),
            exact_engine_api::host_seams::web_runtime::WebDom::new(),
            Default::default(),
            "/",
        )
        .unwrap();
        let document = crate::document::project(&runner).unwrap();
        let web = rendered(&document.root, document.route_title.clone());
        let native = kernel(&runner);
        let marks: Vec<String> = native.marks.iter().map(|m| format!("\"{m}\"")).collect();
        println!(
            "bar-table {{\"name\":\"{}\",\"html\":\"{}\",\"marks\":[{}],\"title\":\"{}\",\"differs\":{}}}",
            escape(row.name),
            escape(&document.root),
            marks.join(","),
            escape(&native.title),
            row.differs.map_or("null".into(), |d| format!("\"{}\"", escape(d))),
        );
        if (web != native) != row.differs.is_some() {
            wrong.push(format!(
                "{}: renderer {web:?}, kernel {native:?}, meant to differ: {:?}",
                row.name, row.differs
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
