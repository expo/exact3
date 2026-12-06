//! Every property the core admits, on every node kind it admits, under every parent
//! kind, run through both engines.
//!
//! Node kinds come from the kernel's node enum and style properties from the kernel's
//! style table (`kernel/tables/schema.json`), each kept where the core admits its key;
//! the value forms come from the property's codec. Each case compares the applied scene,
//! every frame, the scroll range moved by `End` and `Offset`, and the recorded turns of a
//! computed edit and of a repeated equal store. A case is equal, unit, or refused by key. An
//! admitted case that differs, or that neither engine opens, fails.
use super::*;
use exact_kernel::NodeType;
use serde_json::Value;

/// A value as written in source: a bare number or a quoted string.
#[derive(Clone)]
enum Form {
    Num(&'static str),
    Str(String),
}

impl Form {
    fn source(&self) -> String {
        match self {
            Form::Num(n) => (*n).to_owned(),
            Form::Str(s) => format!("{s:?}"),
        }
    }
}

/// Where a declaration is written: an attribute of the node or of one of its parts.
#[derive(Clone)]
enum Site {
    /// No declaration: the node kind under each parent as it stands.
    Bare,
    Attribute(String),
    Part(&'static str, &'static str),
}

#[derive(Clone)]
struct Property {
    /// The plan key the census uses for it.
    key: String,
    site: Site,
    forms: Vec<Form>,
    /// Written beside the declaration in a second set of cases (a border's style).
    paired: Option<String>,
}

fn schema() -> Value {
    serde_json::from_str(include_str!("../../../../kernel/tables/schema.json")).unwrap()
}

/// The source attribute of a kernel style field.
fn attribute(field: &str) -> String {
    match field {
        "text_color" => "color".into(),
        "tint_color" => "-exact-tint-color".into(),
        "position_type" => "position".into(),
        f => {
            for part in ["width", "style", "color", "radius"] {
                if let Some(side) = f.strip_prefix(&format!("border_{part}_")) {
                    return format!("border-{}-{part}", side.replace('_', "-"));
                }
            }
            f.replace('_', "-")
        }
    }
}

/// The value forms of a codec: valid, signed, percentage and keyword forms.
fn forms(style: &Value, enums: &Value) -> Option<Vec<Form>> {
    use Form::{Num, Str};
    let s = |v: &str| Str(v.to_owned());
    let codec = style["codec"].as_str()?;
    Some(match codec {
        "dimension" => {
            let mut forms = vec![Num("12"), Num("-7"), s("25%")];
            if style["admitsAuto"] == true {
                forms.push(s("auto"));
            }
            forms
        }
        "f32" => vec![Num("0"), Num("2.5")],
        "u16" => vec![Num("700")],
        "u8" if style["keywords"].is_string() => enums[style["keywords"].as_str()?]["values"]
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str().map(s))
            .collect(),
        "line-height" => vec![Num("1.5"), Num("0"), s("24px"), s("normal")],
        "current-color" | "auto-color" | "color" => {
            vec![s("#336699"), s("light-dark(#111111, #eeeeee)")]
        }
        "box-shadow" => vec![s("none"), s("0 1px 2px #000000")],
        enumeration => {
            let name = enumeration.strip_prefix("enum:")?;
            let values = enums[name]["values"].as_array()?;
            values.iter().map(|v| s(v.as_str().unwrap())).collect()
        }
    })
}

/// The wire ids come from the schema even when the general matrix lacks a source form.
pub(crate) fn window_styles() -> Vec<(u16, String, Vec<exact_plan::Value>)> {
    use exact_plan::Value as V;
    let schema = schema();
    schema["styles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|style| {
            let id = style["bit"].as_u64().unwrap() as u16;
            let name = style["field"].as_str().unwrap();
            let mut values: Vec<_> = forms(style, &schema["enums"])
                .unwrap_or_default()
                .into_iter()
                .map(|f| match f {
                    Form::Num(n) => V::Number(n.parse().unwrap()),
                    Form::Str(s) => V::str(&s),
                })
                .collect();
            if style["codec"] == "dimension" {
                values.extend([V::Number(24.), V::str("7%")]);
            } else if style["codec"] == "line-height" {
                values.push(V::str("7%"));
            } else if style["codec"] == "u16" {
                values.push(V::Number(500.));
            }
            match name {
                "grid_template_columns" => {
                    values.extend([V::str("1fr"), V::str("minmax(0, 1fr) 1fr")]);
                }
                "line_clamp" => values.extend([V::Number(1.), V::Number(2.)]),
                "z_index" => values.extend([V::Number(-2.), V::Number(3.)]),
                _ => {}
            }
            (id, format!("style.{name}"), values)
        })
        .collect()
}

/// The source forms of each node kind; an admitted kind without one is a failure. A
/// case is labelled by the kind its target compiles to.
fn tags(kind: NodeType) -> &'static [&'static str] {
    match kind.name() {
        "View" => &["view"],
        "Text" => &["text \"label\""],
        "ScrollView" => &["scroll"],
        "List" => &["list"],
        "Pressable" => &["link"],
        "Control" => &[
            "button \"Go\"",
            "input type=\"checkbox\" aria-label=\"Check\"",
        ],
        "TextInput" => &["input aria-label=\"Name\""],
        "Image" => &["image \"/first.svg\" alt=\"Picture\""],
        "Head" => &["head title=\"Document\""],
        _ => &[],
    }
}

/// What a container child holds, so that its box has content and a scroll a range.
fn content(kind: NodeType) -> &'static str {
    match kind.name() {
        "View" => "text \"inner\"",
        "Pressable" => "text \"Go\"",
        "ScrollView" | "List" => "view height=120",
        _ => "",
    }
}

const PARENTS: [(&str, &str); 5] = [
    ("block", "view"),
    ("row", "row"),
    ("column", "column"),
    ("scroll", "scroll testId=\"port\""),
    ("chain", "view"),
];
const BOXES: [&str; 3] = ["", " padding=3", " border-width=2"];
const SIZES: [&str; 3] = [" width=200 height=60", "", " width=\"50%\" height=\"50%\""];

/// The properties newly admitted on this path that are props rather than styles.
const PROPS: [(&str, &[&str]); 3] = [
    ("href", &["", "/a", "https://example.org/"]),
    ("placeholder", &["Name"]),
    ("value", &["typed"]),
];

fn missing(source: &str) -> Option<Vec<String>> {
    let plan = contract::compile(source).ok()?;
    Some(match exact_core_link::admit(&plan) {
        Ok(a) => a.missing.keys().cloned().collect(),
        Err(e) => vec![e],
    })
}

/// The node kinds whose key the core admits, by retyping a probe plan's node.
fn admitted_kinds() -> Vec<NodeType> {
    let base = contract::compile("component App\n  view\n    view\n      view\n").unwrap();
    let last = base.nodes.len() - 1;
    NodeType::ALL
        .into_iter()
        .filter(|&kind| {
            let mut plan = base.clone();
            plan.nodes.to_mut()[last].node_type = kind as u8;
            let key = format!("node.{}", kind.name());
            exact_core_link::admit(&plan).is_ok_and(|a| !a.missing.contains_key(&key))
        })
        .collect()
}

/// The style rows of the kernel's table whose key the core admits on some form, and the
/// listed props.
fn admitted_properties() -> (Vec<Property>, Vec<String>) {
    let schema = schema();
    let mut kept = vec![Property {
        key: "bare".into(),
        site: Site::Bare,
        forms: vec![Form::Num("0")],
        paired: None,
    }];
    let mut unwritten = Vec::new();
    for style in schema["styles"].as_array().unwrap() {
        let field = style["field"].as_str().unwrap();
        let Some(forms) = forms(style, &schema["enums"]) else {
            continue;
        };
        let key = format!("style.{field}");
        let site = if field == "placeholder_color" {
            Site::Part("::placeholder", "color")
        } else {
            Site::Attribute(attribute(field))
        };
        let owner = if field == "tint_color" {
            tags(NodeType::Image)[0]
        } else {
            "view"
        };
        let probe = |form: &Form| {
            let value = form.source();
            match &site {
                Site::Bare => unreachable!(),
                Site::Attribute(a) => format!("component App\n  view\n    {owner} {a}={value}\n"),
                Site::Part(part, a) => format!(
                    "component App\n  view\n    input aria-label=\"Name\"\n      {part}\n        {a}={value}\n"
                ),
            }
        };
        let found: Vec<_> = forms.iter().filter_map(|f| missing(&probe(f))).collect();
        if field == "tint_color" {
            assert_eq!(found.len(), forms.len(), "both raster tint probes compile");
        }
        if found.is_empty() {
            unwritten.push(key);
            continue;
        }
        if found.iter().all(|m| m.contains(&key)) {
            continue;
        }
        let paired = match field {
            "top" | "right" | "bottom" | "left" => Some(" position=\"relative\"".to_owned()),
            f if f.starts_with("border_color_") => {
                Some(" border-style=\"solid\" border-width=2".into())
            }
            f => f
                .strip_prefix("border_width_")
                .map(|edge| format!(" border-{edge}-style=\"solid\"")),
        };
        kept.push(Property {
            key,
            site,
            forms,
            paired,
        });
    }
    for (name, values) in PROPS {
        kept.push(Property {
            key: format!("prop.{name}"),
            site: Site::Attribute(name.into()),
            forms: values.iter().map(|v| Form::Str((*v).into())).collect(),
            paired: None,
        });
    }
    (kept, unwritten)
}

#[test]
fn raster_tint_has_a_source_form_in_the_matrix() {
    let (properties, _) = admitted_properties();
    let tint = properties
        .iter()
        .find(|property| property.key == "style.tint_color")
        .expect("the matrix includes image tint");
    let cases = cases(&[NodeType::Image], std::slice::from_ref(tint));
    assert_eq!(cases.len(), tint.forms.len() * PARENTS.len() * 10);
    for case in cases {
        let plan = contract::compile(&case.source).unwrap();
        assert!(
            plan.nodes.iter().any(|node| {
                node.node_type == NodeType::Image as u8
                    && node.bindings.iter().map(|id| plan.binding(id)).any(|row| {
                        row.kind == exact_plan::BindingKind::Style
                            && row.id == exact_kernel::StyleId::TintColor as u16
                    })
            }),
            "{}",
            case.source
        );
    }
}

/// Source spellings and distinct alternatives for overlapping declarations.
pub(crate) fn style_pairs() -> Vec<(String, String, String)> {
    admitted_properties()
        .0
        .into_iter()
        .filter_map(|p| {
            let Site::Attribute(name) = p.site else {
                return None;
            };
            if !p.key.starts_with("style.") {
                return None;
            }
            Some(match name.as_str() {
                "font-weight" => (name, "500".into(), "700".into()),
                _ if matches!(p.forms.first(), Some(Form::Num("12"))) => {
                    (name, "12".into(), "8".into())
                }
                "font-family" => (name, "\"system-ui\"".into(), "\"monospace\"".into()),
                _ => (name, p.forms.first()?.source(), p.forms.get(1)?.source()),
            })
        })
        .collect()
}

/// The kind the node with test id `target` compiled to.
fn compiled_kind(p: &Plan) -> String {
    for n in p.nodes.iter() {
        for b in n.bindings.iter().map(|id| p.binding(id)) {
            let target = b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel::PropId::TestId as u16
                && exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str)
                    .is_some_and(|s| p.str(exact_plan::StrId(s)) == "target");
            if target {
                return NodeType::from_wire(n.node_type)
                    .map_or("unknown".into(), |k| k.name().into());
            }
        }
    }
    "missing".into()
}

struct Case {
    name: String,
    property: String,
    parent: &'static str,
    witness: String,
    shape: u64,
    source: String,
    edits: usize,
    ports: Vec<&'static str>,
}

fn source(
    (kind, tag): (NodeType, &str),
    property: &Property,
    value: &str,
    paired: &str,
    edit: Option<&Form>,
    (parent, boxing, size): (usize, &str, &str),
) -> String {
    let mut s = String::from("component App\n");
    let written = match edit {
        Some(edit) => {
            s += &format!(
                "  state v = {value}\n  action go(value: string)\n    v = {}\n",
                edit.source()
            );
            "v".to_owned()
        }
        None => value.to_owned(),
    };
    // A scroll container needs a bounded height to compile.
    let size = match (PARENTS[parent].0, size) {
        ("scroll", "") => " height=60".to_owned(),
        ("scroll", s) => s.replace("height=\"50%\"", "height=60"),
        (_, s) => s.to_owned(),
    };
    // A computed case holds its edit label beside the parent, under one root column.
    let mut root = s + "  view\n";
    if edit.is_some() {
        root += "    column\n";
    }
    let mut s = format!("    {}{size}{boxing}\n", PARENTS[parent].1);
    let chain = PARENTS[parent].0 == "chain";
    let pad = if chain {
        s += "      view\n        view\n";
        " ".repeat(10)
    } else {
        " ".repeat(6)
    };
    let declaration = match &property.site {
        Site::Attribute(a) => format!(" {a}={written}"),
        Site::Part(..) | Site::Bare => String::new(),
    };
    // A scroll child is bounded unless its own height is the declaration.
    let bound = match &property.site {
        Site::Attribute(a) if a == "height" => "",
        _ if matches!(kind, NodeType::ScrollView | NodeType::List) => " height=40",
        _ => "",
    };
    s += &format!("{pad}{tag}{bound}{declaration}{paired} testId=\"target\"\n");
    if let Site::Part(part, a) = &property.site {
        s += &format!("{pad}  {part}\n{pad}    {a}={written}\n");
    }
    if !content(kind).is_empty() {
        s += &format!("{pad}  {}\n", content(kind));
    }
    if !chain {
        s += "      text \"after\"\n";
    }
    if edit.is_some() {
        s += "    text \"edit\" input=go testId=\"label\"\n";
    }
    let indent = if edit.is_some() { "  " } else { "" };
    for line in s.lines() {
        root += &format!("{indent}{line}\n");
    }
    root
}

fn cases(kinds: &[NodeType], properties: &[Property]) -> Vec<Case> {
    let mut cases = Vec::new();
    for (kind, tag) in kinds
        .iter()
        .flat_map(|&k| tags(k).iter().map(move |t| (k, *t)))
    {
        for property in properties {
            let pairs = std::iter::once("").chain(property.paired.as_deref());
            for paired in pairs {
                for (i, form) in property.forms.iter().enumerate() {
                    let value = form.source();
                    let edit = &property.forms[(i + 1) % property.forms.len()];
                    for parent in 0..PARENTS.len() {
                        let bare = matches!(property.site, Site::Bare);
                        let mut ports = vec!["port"];
                        if matches!(kind, NodeType::ScrollView | NodeType::List) {
                            ports.push("target");
                        }
                        // The static form under every box and size; the computed form
                        // with each parent's plain automatic box.
                        let mut shapes: Vec<_> = BOXES
                            .iter()
                            .flat_map(|b| SIZES.iter().map(move |s| (*b, *s, None)))
                            .collect();
                        if !bare {
                            shapes.push(("", "", Some(edit)));
                        }
                        for (boxing, size, edit) in shapes {
                            let mode = if edit.is_some() { "computed" } else { "static" };
                            cases.push(Case {
                                witness: format!(
                                    "{tag}\t{}{paired}\t{value}\t{mode}",
                                    property.key
                                ),
                                shape: 1
                                    << (parent * 9
                                        + BOXES.iter().position(|&b| b == boxing).unwrap() * 3
                                        + SIZES.iter().position(|&s| s == size).unwrap()),
                                name: format!(
                                    "{}{paired}\t{value}\t{mode}\t{}{size}{boxing}",
                                    property.key, PARENTS[parent].0
                                ),
                                property: property.key.clone(),
                                parent: PARENTS[parent].0,
                                source: source(
                                    (kind, tag),
                                    property,
                                    &value,
                                    paired,
                                    edit,
                                    (parent, boxing, size),
                                ),
                                edits: if edit.is_some() { 2 } else { 0 },
                                ports: ports.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    cases
}

fn class(outcome: &generated::Outcome) -> usize {
    match outcome {
        generated::Outcome::Uncompiled => 4,
        generated::Outcome::Refused(_) => 3,
        generated::Outcome::Ran(run) if run.refused => 2,
        generated::Outcome::Ran(run) => run.class(),
    }
}

/// The matrix's cases on the default catalogue: equal, within the unit, and differing
/// (each differing case a row of the work list).
const MATRIX: (usize, usize, usize) = (10_251, 72_397, 4_058);

#[test]
fn every_admitted_property_on_every_node_kind_and_parent_matches_the_current_engine() {
    let kinds = admitted_kinds();
    let mut failures: Vec<String> = kinds
        .iter()
        .filter(|k| tags(**k).is_empty())
        .map(|k| format!("admitted node kind {} has no source form", k.name()))
        .collect();
    let kinds: Vec<_> = kinds.into_iter().filter(|k| !tags(*k).is_empty()).collect();
    let (properties, unwritten) = admitted_properties();
    let all = cases(&kinds, &properties);
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(12);
    let results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let all = &all;
                std::thread::Builder::new()
                    .stack_size(16 << 20)
                    .spawn_scoped(scope, move || {
                        (t..all.len())
                            .step_by(threads)
                            .map(|i| {
                                let c = &all[i];
                                let Ok(p) = contract::compile(&c.source) else {
                                    return (
                                        i,
                                        "uncompiled".into(),
                                        generated::Outcome::Uncompiled,
                                        None,
                                    );
                                };
                                let kind = compiled_kind(&p);
                                let mut signature = None;
                                let outcome =
                                    generated::compare_plan(p, c.edits, &c.ports, |host| {
                                        use std::hash::{DefaultHasher, Hash, Hasher};
                                        let scene = scene::Scene::read(
                                            &host.scene,
                                            &mut Default::default(),
                                        );
                                        let mut hash = DefaultHasher::new();
                                        (scene.geometry, scene.properties).hash(&mut hash);
                                        signature = Some(hash.finish());
                                    });
                                (i, kind, outcome, signature)
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap()
            })
            .collect();
        let mut out: Vec<_> = workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect();
        out.sort_by_key(|r| r.0);
        out
    });
    // The cases equal on main, by witness, with a mask of parent shapes per catalogue.
    let column = generated::catalogue_column();
    let mut expected: BTreeMap<_, _> = include_str!("../equal-matrix.tsv")
        .lines()
        .map(|line| {
            let (name, mask) = line.rsplit_once('\t').unwrap();
            (
                name,
                u64::from_str_radix(mask.split_whitespace().nth(column).unwrap(), 16).unwrap(),
            )
        })
        .collect();
    let mut tally = Tally::default();
    // Across these cases only the field's value changes. Compare actual reference
    // frames at boot, including all side rows, to establish a host witness.
    let group = |case: &Case| {
        let parts: Vec<_> = case.witness.split('\t').collect();
        (
            format!("{}\t{}\t{}", parts[0], parts[1], parts[3]),
            case.shape,
        )
    };
    let mut signatures = BTreeMap::<_, std::collections::BTreeSet<u64>>::new();
    for (i, _, _, signature) in &results {
        if let Some(s) = signature {
            signatures.entry(group(&all[*i])).or_default().insert(*s);
        }
    }
    let mut grid = BTreeMap::<(String, &str), [usize; 6]>::new();
    let mut compiled: BTreeMap<String, usize> = BTreeMap::new();
    let mut lists = [0usize; 5];
    for (i, kind, outcome, _) in results {
        let case = &all[i];
        let c = class(&outcome);
        if kind == "List" {
            lists[c] += 1;
        }
        // A shape equal on main still runs: its frames agree, or the work list names it.
        if c <= 2 {
            if let Some(mask) = expected.get_mut(case.witness.as_str()) {
                *mask &= !case.shape;
            }
        }
        let field_class = if c < 3
            && case.property.starts_with("style.")
            && !signatures.get(&group(case)).is_some_and(|s| s.len() > 1)
        {
            5
        } else {
            c
        };
        grid.entry((case.property.clone(), case.parent))
            .or_default()[field_class] += 1;
        *compiled.entry(case.property.clone()).or_default() += usize::from(c != 4);
        tally.note(&format!("{kind}\t{}", case.name), outcome);
    }
    println!(
        "node kinds: {:?}",
        kinds.iter().map(|k| k.name()).collect::<Vec<_>>()
    );
    println!("style rows with no source form: {unwritten:?}");
    println!("property\tparent\tequal\tunit\tdiffers\trefused\tuncompiled\tunobserved");
    for ((property, parent), [e, unit, d, r, u, no]) in &grid {
        println!("{property}\t{parent}\t{e}\t{unit}\t{d}\t{r}\t{u}\t{no}");
    }
    let [exact, unit, differs, refused, uncompiled] = lists;
    println!("compiled list cases: {exact} exact, {unit} within a unit, {refused} refused, {differs} differing");
    let compiled_lists = exact + unit + refused + differs;
    if compiled_lists != 13_810 || differs != 0 || uncompiled != 0 {
        failures.push(format!(
            "list: {compiled_lists} compiled cases (expected 13810), {differs} differing, {uncompiled} uncompiled"
        ));
    }
    let expected_lists = if cfg!(exact_typography) {
        Some([2_250, 7_522, 4_038])
    } else if exact_core_plan::CATALOGUE.is_empty() {
        Some([2_268, 7_504, 4_038])
    } else {
        None
    };
    if expected_lists.is_some_and(|expected| [exact, unit, refused] != expected) {
        failures.push(format!(
            "list: {exact} exact, {unit} within a unit and {refused} refused, expected {expected_lists:?}"
        ));
    }
    for ((field, _), counts) in &grid {
        if field == "style.box_shadow" {
            assert_eq!(&counts[..3], &[0; 3]);
        }
    }
    for (property, n) in compiled {
        if n == 0 {
            failures.push(format!("{property}: no case compiled"));
        }
    }
    for (name, mask) in expected.into_iter().filter(|(_, mask)| *mask != 0) {
        failures.push(format!(
            "{name}: parent shapes {mask:x} were equal on main and are refused now"
        ));
    }
    // These are the default counts in LLP 1190's container-geometry decision.
    let counts = (tally.equal, tally.unit, tally.differ.len());
    if exact_core_plan::CATALOGUE.is_empty() && counts != MATRIX {
        failures.push(format!(
            "matrix: {counts:?} equal, unit and differing, against {MATRIX:?}"
        ));
    }
    failures.extend(tally.check(
        "matrix",
        if exact_core_plan::CATALOGUE.is_empty() {
            7516
        } else {
            5000
        },
    ));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
