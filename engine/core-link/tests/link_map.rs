//! A product links only the code its plan uses (LLP 1190 C7). Each product is one
//! plan's release executable built with that plan's emitted links. The test relinks
//! it with a link map, attributes every kept input section to the crate and module
//! path of its symbol (the object's crate for an unnamed section), and refuses a
//! family of symbols in a product whose plan does not use it.
//!
//! It builds release products, so the hourly row runs it: `cargo test -p
//! exact-core-link --test link_map -- --ignored`. It reads the system linker’s map.
use std::{path::PathBuf, process::Command};

#[path = "fixtures/products/call_steps.rs"]
mod call_steps;
#[path = "link_map/served.rs"]
mod served;

struct Product {
    name: &'static str,
    contract: &'static str,
    links: &'static str,
}

const PRODUCTS: [Product; 19] = [
    Product {
        name: "state",
        contract: include_str!("fixtures/state.contract"),
        links: include_str!("fixtures/body.expr"),
    },
    // Its bodies call nine standard functions and no other.
    Product {
        name: "calls",
        contract: include_str!("fixtures/products/calls.contract"),
        links: include_str!("fixtures/products/calls.expr"),
    },
    Product {
        name: "style",
        contract: include_str!("fixtures/products/style.contract"),
        links: include_str!("fixtures/products/style.expr"),
    },
    Product {
        name: "colour",
        contract: include_str!("fixtures/colour.contract"),
        links: include_str!("fixtures/products/colour.expr"),
    },
    Product {
        name: "scroll",
        contract: include_str!("fixtures/products/scroll.contract"),
        links: include_str!("fixtures/products/scroll.expr"),
    },
    Product {
        name: "link",
        contract: include_str!("fixtures/products/link.contract"),
        links: include_str!("fixtures/products/link.expr"),
    },
    Product {
        name: "flex",
        contract: include_str!("fixtures/products/flex.contract"),
        links: include_str!("fixtures/products/flex.expr"),
    },
    Product {
        name: "field",
        contract: include_str!("fixtures/products/field.contract"),
        links: include_str!("fixtures/products/field.expr"),
    },
    Product {
        name: "source",
        contract: include_str!("fixtures/products/source.contract"),
        links: include_str!("fixtures/products/source.expr"),
    },
    Product {
        name: "fetch",
        contract: include_str!("fixtures/products/fetch.contract"),
        links: include_str!("fixtures/products/fetch.expr"),
    },
    Product {
        name: "branch",
        contract: include_str!("fixtures/products/branch.contract"),
        links: include_str!("fixtures/products/branch.expr"),
    },
    Product {
        name: "keyed",
        contract: include_str!("fixtures/products/keyed.contract"),
        links: include_str!("fixtures/products/keyed.expr"),
    },
    Product {
        name: "grid",
        contract: include_str!("fixtures/products/grid.contract"),
        links: include_str!("fixtures/products/grid.expr"),
    },
    Product {
        name: "send",
        contract: include_str!("fixtures/products/send.contract"),
        links: include_str!("fixtures/products/send.expr"),
    },
    Product {
        name: "queued",
        contract: include_str!("fixtures/products/queued.contract"),
        links: include_str!("fixtures/products/queued.expr"),
    },
    // Its one node is a text marked as a grid: a measured leaf, which no grid solver lays out.
    Product {
        name: "textgrid",
        contract: include_str!("fixtures/products/textgrid.contract"),
        links: include_str!("fixtures/products/textgrid.expr"),
    },
    // A text that carries two properties as columns, one of them bound.
    Product {
        name: "carried",
        contract: include_str!("fixtures/products/carried.contract"),
        links: include_str!("fixtures/products/carried.expr"),
    },
    // A painted box and a conditional box that declare `content-visibility`, a row of the
    // admission table with no unit.
    Product {
        name: "unread",
        contract: include_str!("fixtures/products/unread.contract"),
        links: include_str!("fixtures/products/unread.expr"),
    },
    // A routed page whose panels are shown by the route's top entry: the guard of their
    // `display` calls `top`, which the admission table's `guards` block admits.
    Product {
        name: "panel",
        contract: include_str!("fixtures/products/panel.contract"),
        links: include_str!("fixtures/products/panel.expr"),
    },
];

/// A family is the sections whose symbol path starts with `path`; a one-segment
/// path also takes the unnamed sections of that crate's object. `users` are the
/// products whose plan uses it; every other product must hold none of it.
struct Family {
    path: &'static [&'static str],
    /// Where not empty, only the symbols that name an item called one of these: what a
    /// path cannot name, such as the methods of one instance of a generic type.
    named: &'static [&'static str],
    users: &'static [&'static str],
    /// The most bytes any user may hold, where the family is bounded. A product's own
    /// bound (`OWN`) replaces it for that product.
    bound: Option<u64>,
}

const ALL: &[&str] = &[
    "state", "calls", "style", "colour", "scroll", "link", "field", "flex", "source", "fetch",
    "branch", "keyed", "grid", "textgrid", "send", "queued", "carried", "unread", "panel",
];
/// Plans with a button box.
const BUTTONS: &[&str] = &[];
/// Plans with state, actions or a property other than text need a session.
const SESSIONS: &[&str] = &[
    "state", "calls", "colour", "link", "field", "source", "fetch", "branch", "keyed", "send",
    "queued", "carried", "unread", "panel",
];

const FAMILIES: &[Family] = &[
    // The admission table's `guards` block: the function that knows its rows, and the
    // binder and the baked values that admit its calls, are held only by a product whose
    // plan has a guard that calls.
    Family {
        path: &["exact_core_plan", "code", "guard_call"],
        named: &[],
        users: &["panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "computed", "bind_guarded_style"],
        named: &[],
        users: &["panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "baked", "prepare_guarded"],
        named: &[],
        users: &["panel"],
        bound: None,
    },
    // A row of the admission table with no unit is a function of its own, which knows the
    // row's key: held only by a product whose plan declares the row.
    Family {
        path: &["exact_core_plan", "support", "unread", "content_visibility"],
        named: &[],
        users: &["unread"],
        bound: None,
    },
    Family {
        path: &[
            "exact_core_plan",
            "support",
            "unread",
            "contain_intrinsic_height",
        ],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "support", "unread", "user_select"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "support", "unread", "outline_style"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_operation"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "translate", "first_word"],
        named: &[],
        users: &["link", "panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "state", "mount"],
        named: &[],
        users: SESSIONS,
        bound: None,
    },
    Family {
        path: &["exact_core", "layout_seam", "read_border"],
        named: &[],
        users: &["colour"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "computed", "control_ancestors"],
        named: &[],
        users: &["colour", "panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "baked", "mount_operands"],
        named: &[],
        users: &["style", "colour", "unread", "panel"],
        bound: None,
    },
    // The carried columns' store and value rules, and the number formatter a string
    // column names: held only by a product whose plan sets a carried property.
    Family {
        path: &["exact_core", "scene_delta", "columns"],
        named: &[],
        users: &["carried"],
        bound: Some(6_144),
    },
    Family {
        path: &["exact_core_plan", "paint", "tint_pair"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "computed", "bind_border"],
        named: &[],
        users: &["colour"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "corner_em"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "colour_role"],
        named: &[],
        users: &["style", "unread"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "shadows", "shadow_layers"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "object_fit"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "background"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "corner_percent"],
        named: &[],
        users: &["style"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "border"],
        named: &[],
        users: &["colour"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "paint", "corner_points"],
        named: &[],
        users: &["colour"],
        bound: None,
    },
    Family {
        path: &["exact_core_data"],
        named: &[],
        users: &["source", "fetch", "send", "queued"],
        bound: Some(112_000),
    },
    Family {
        path: &["exact_core_data", "lower"],
        named: &[],
        users: &["source", "fetch", "send", "queued"],
        bound: Some(32_768),
    },
    Family {
        path: &["exact_core_plan", "state", "data"],
        named: &[],
        users: &["source", "fetch", "send", "queued"],
        bound: Some(24_576),
    },
    Family {
        path: &["exact_core_data", "mutations", "host_call"],
        named: &[],
        users: &["send"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "state", "scheduled"],
        named: &[],
        users: &["queued"],
        bound: None,
    },
    // 61,304 B read on Linux with replies decoded against the held value, and 62,688 B
    // with each string compared with the held text as it is read and a list built from its
    // first differing element.
    Family {
        path: &["exact_core_fetch"],
        named: &[],
        users: &["fetch", "queued"],
        bound: Some(61_304 + 1_384),
    },
    // The bound entry and what only it instantiates: the reader that hands each selected
    // number over as its lexeme, the reader of a GraphQL reply's errors pass after it,
    // which converts no number, and the conformance of a value so read. No product's plan
    // binds a source to a collection yet, so every product, `fetch` and `queued` among
    // them, holds none of it; a product binding a source to a collection becomes its
    // first user.
    Family {
        path: &["exact_core_fetch"],
        named: &["decode_bound", "Spelled", "Checked", "conforms_spelled"],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_http"],
        named: &[],
        users: &["fetch", "queued"],
        bound: Some(16_000),
    },
    // One layout path (LLP 1190 C4): every product whose plan has a node holds the driver,
    // the solvers' job and block flow without its inline phase. The driver's and block
    // flow's bounds are the measured maxima on Linux, the grid product's (82,279 B of
    // driver in a product without a second solver); the job is bounded product by
    // product (`OWN`), and a product with no bound of its own is held to the largest,
    // the grid product's. The driver makes a native button's captions boxes when
    // it goes, keeps their order, and restores a rolled-back turn's shared styles and
    // captions; the job gives back a revalidation's answers when it is refused part-way.
    // Of the job, 2,035 B in a product without a second solver are right-to-left block
    // flow, a static position its containing block resolves, and the intrinsic keywords
    // of flex items: the wider style, and their count kept through every edit and its
    // undo, by which a keyword no flex container reads is refused (LLP 1186 §2.1). The
    // driver's 140 B over 88,726 count the boxes a named style makes dependents of the body
    // as they mount, restyle and unmount.
    Family {
        path: &["exact_core_layout"],
        named: &[],
        users: ALL,
        bound: Some(88_866),
    },
    Family {
        path: &["exact_layout"],
        named: &[],
        users: ALL,
        bound: Some(209_323),
    },
    Family {
        path: &["exact_layout_block"],
        named: &[],
        users: ALL,
        bound: Some(48_796),
    },
    // The flex product is a row, so of the flex solver it holds no resumed column
    // (LLP 1186): the bound is of the solver with one, which a plan with a column links.
    Family {
        path: &["exact_layout_flex"],
        named: &[],
        users: &["flex", "panel"],
        bound: Some(67_183),
    },
    // The reader of the layout a column kept: what an earlier turn saved, read when its
    // frame is asked again. Only a plan a flex container of which may be a column links it:
    // the panel product's panels are, and the flex product's is a row, which
    // `seed_flex_columns` links it to.
    Family {
        path: &["exact_layout", "incremental", "children"],
        named: &["SavedChildren"],
        users: &["panel"],
        bound: None,
    },
    // No product links the solvers' inline phase or the text engine: every core text
    // reaches the solvers as a measured leaf, which asks the host. Of the unit crate a
    // grid holds the one function its tracks divide by.
    Family {
        path: &["exact_layout_unit"],
        named: &[],
        users: &["grid"],
        bound: Some(580),
    },
    Family {
        path: &["exact_text"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_text_tables"],
        named: &[],
        users: &[],
        bound: None,
    },
    // A plan whose only solver is grid links grid, and neither flex nor the button
    // frame: each is linked where a display form or a button box names it.
    Family {
        path: &["exact_layout_grid"],
        named: &[],
        users: &["grid"],
        bound: Some(136_485),
    },
    Family {
        path: &["exact_layout_block", "button"],
        named: &[],
        users: BUTTONS,
        bound: None,
    },
    Family {
        path: &["exact_runner"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_kernel", "style"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_kernel_style"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["taffy"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_kernel", "generated"],
        named: &[],
        users: &["scroll"],
        bound: None,
    },
    Family {
        path: &["exact_color"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "sites", "clip_axes"],
        named: &[],
        users: &["scroll"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "computed", "parse"],
        named: &[],
        users: &[],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "computed", "bind_style"],
        named: &[],
        users: &["colour"],
        bound: None,
    },
    // Kept rows serve a keyed region; a plan whose only region is conditional links none.
    Family {
        path: &["exact_core_plan", "state", "rows"],
        named: &[],
        users: &["keyed", "panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "regions"],
        named: &[],
        users: &["branch", "keyed", "unread", "panel"],
        bound: None,
    },
    // Each walk over a node's style bindings, where work for a row with no unit is
    // inlined and no symbol of its own names it: the paint walk and the region's shape,
    // each bound at its reading in a product whose plan declares no such row (`OWN`).
    Family {
        path: &["exact_core_plan", "paint", "prepare"],
        named: &[],
        users: &["style", "colour", "unread"],
        bound: None,
    },
    Family {
        path: &["exact_core_regions", "template"],
        named: &["declared"],
        users: &["branch", "keyed", "unread", "panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_regions", "template", "interval"],
        named: &[],
        users: &["branch", "keyed", "unread", "panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_route"],
        named: &[],
        users: &["panel"],
        bound: None,
    },
    Family {
        path: &["exact_core_eval", "run"],
        named: &[],
        users: SESSIONS,
        bound: None,
    },
    Family {
        path: &["exact_core_eval"],
        named: &[],
        users: ALL,
        bound: None,
    },
    Family {
        path: &["exact_core"],
        named: &[],
        users: ALL,
        bound: None,
    },
    Family {
        path: &["exact_core_plan"],
        named: &[],
        users: ALL,
        bound: None,
    },
];

/// A product's own bound on a family: its reading on Linux, with no margin, so that
/// one more function of the family in that product is refused. Sixteen products hold
/// the same solvers' interface, 205,351 B, the grid product 3,972 B beside it, its
/// solver's instances, and the flex product 2,145 B: it is a row, so it holds nothing
/// of a column laid out again from the layout it kept. The panel product's panels are
/// columns, and it holds 13,423 B more for that. Its row template reads 48 B over the
/// keyed product's. In every product's figure is what two rules cost:
///
/// - the interner keyed by the hash a value is offered under (LLP 1186). A
///   block's lines are hashed as they are written and interned under that hash, so
///   publishing them hashes nothing again; the one table also interns the constraint
///   spaces every product asks its questions in, which a product without a paragraph
///   holds. The line record, its glyphless intervals, its soft hyphen and its hash
///   are named only by the inline phase, and no product holds a byte of them.
/// - the job's part of a column that resumes at its first changed child
///   (LLP 1186): the chain of accepted runs a boundary is checked against up to a
///   live root, the answers a turn's isolated revalidations gave, and children that
///   know their place in their parent. A product whose plan edits a box reaches
///   them. The bookmarks a resuming solver keeps are a table made where one is kept,
///   the page table every job holds for its boxes: with the saved placements and the
///   lists rebuilt from them they are what a product with a column, the panel one, holds
///   over the others.
const OWN: &[(&[&str], &str, u64)] = &[
    (&["exact_layout"], "state", 205_351),
    (&["exact_layout"], "calls", 205_351),
    (&["exact_layout"], "style", 205_351),
    (&["exact_layout"], "colour", 205_351),
    (&["exact_layout"], "scroll", 205_351),
    (&["exact_layout"], "link", 205_351),
    (&["exact_layout"], "flex", 207_496),
    (&["exact_layout"], "field", 205_351),
    (&["exact_layout"], "source", 205_351),
    (&["exact_layout"], "fetch", 205_351),
    (&["exact_layout"], "branch", 205_351),
    (&["exact_layout"], "keyed", 205_351),
    (&["exact_layout"], "grid", 209_323),
    (&["exact_layout"], "send", 205_351),
    (&["exact_layout"], "queued", 205_351),
    (&["exact_layout"], "textgrid", 205_351),
    (&["exact_layout"], "carried", 205_351),
    (&["exact_layout"], "unread", 205_351),
    (&["exact_layout"], "panel", 220_919),
    (&["exact_core_plan", "paint", "prepare"], "style", 9_358),
    (&["exact_core_plan", "paint", "prepare"], "colour", 9_358),
    (&["exact_core_plan", "regions"], "branch", 788),
    (&["exact_core_plan", "regions"], "keyed", 788),
    (&["exact_core_plan", "regions"], "panel", 788),
    (&["exact_core_regions", "template"], "branch", 11_864),
    (&["exact_core_regions", "template"], "keyed", 11_864),
    (&["exact_core_regions", "template"], "panel", 11_912),
];

impl Family {
    /// Whether a kept section is the family's.
    fn holds(&self, s: &Section) -> bool {
        s.of(self.path) && (self.named.is_empty() || self.named.iter().any(|n| s.names_item(n)))
    }

    /// The family as a refusal names it.
    fn label(&self) -> String {
        let path = self.path.join("::");
        if self.named.is_empty() {
            path
        } else {
            format!("{path} naming {}", self.named.join(", "))
        }
    }

    fn bytes(&self, map: &Map) -> u64 {
        map.sections
            .iter()
            .filter(|s| self.holds(s))
            .map(|s| s.size)
            .sum()
    }
}

/// The bound a product is held to on a family: its own, or else the family's.
fn bound(name: &str, family: &Family) -> Option<u64> {
    let own = OWN
        .iter()
        .find(|(path, product, _)| *path == family.path && *product == name);
    own.map(|&(_, _, bytes)| bytes).or(family.bound)
}

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[path = "../../../tools/browser/cargo.rs"]
mod cargo_artifacts;

/// Relink one example with a link map, run it on its plan and read the map.
fn product(example: &str, plan: &[u8]) -> Map {
    product_in("exact-core-link", example, plan)
}

fn product_in(package: &str, example: &str, plan: &[u8]) -> Map {
    measured_product_in(package, example, plan).0
}

fn measured_product_in(package: &str, example: &str, plan: &[u8]) -> (Map, u64) {
    let target = std::env::current_exe().unwrap();
    let dir = target.parent().unwrap();
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4).unwrap()
        } else {
            dir.parent().unwrap()
        };
    let target = profile.parent().unwrap().to_path_buf();
    let dir = target.join("link-map");
    std::fs::create_dir_all(&dir).unwrap();
    let map = dir.join(format!("{example}.map"));
    let exe = cargo_artifacts::artifacts(
        Command::new(env!("CARGO"))
            .current_dir(workspace())
            .args(["rustc", "--release", "--quiet", "-p", package])
            .args(["--message-format=json", "--example", example, "--", "-C"])
            .arg(if cfg!(target_os = "macos") {
                format!("link-arg=-Wl,-map,{}", map.display())
            } else {
                format!("link-arg=-Wl,-Map={}", map.display())
            }),
    )
    .remove(example)
    .unwrap_or_else(|| panic!("Cargo did not report the {example} executable"));
    let plan_path = dir.join(format!("{example}.plan"));
    std::fs::write(&plan_path, plan).unwrap();
    let bytes = exe.metadata().unwrap().len();
    println!("{example}: {bytes} executable bytes");
    let run = Command::new(&exe).arg(&plan_path).output().unwrap();
    assert!(
        run.status.success(),
        "{example} failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    (
        read_map(&String::from_utf8_lossy(&std::fs::read(&map).unwrap())),
        bytes,
    )
}

fn plan(source: &str) -> exact_plan::Plan {
    let p = contract::compile(source).unwrap();
    exact_plan::Plan::decode(&p.encode()).unwrap()
}

/// A generic instantiated for a column is part of its cost even when the symbol
/// belongs to the allocator or the record that owns it.
fn column_types(map: &Map) -> u64 {
    map.sections
        .iter()
        .filter(|s| {
            s.name.contains("11scene_delta7columns") || s.name.contains("10properties7Carried")
        })
        .map(|s| s.size)
        .sum()
}

/// The bytes a product holds of the named text styles: every section whose symbol is of
/// their module or names an item of it. That is the name lookup, the rows and their
/// reader, the set of named boxes with its growth, its toggles and its walk at a change of
/// body, and each generic made for one of them (the set's destruction, its vectors). A
/// plan that names no style links none of it.
fn named_styles(map: &Map) -> u64 {
    map.sections
        .iter()
        .filter(|s| names_a_named_style(s))
        .map(|s| s.size)
        .sum()
}

/// By the paths the symbol resolves to, a back-reference read as what it stands for: the
/// bytes of a name need not spell a module it names.
fn names_a_named_style(s: &Section) -> bool {
    let module = ["exact_core", "style_ir", "named"];
    s.of(&module) || resolved::names(&s.name, &module)
}

/// Destruction of the concrete evaluator state, including generic owners of it.
fn state_drop(map: &Map) -> u64 {
    map.sections
        .iter()
        .filter(|s| {
            (s.name.contains("9drop_glue") || s.name.contains("13drop_in_place"))
                && s.name.contains("5state5State")
        })
        .map(|s| s.size)
        .sum()
}

fn holds_whole_line_hash(map: &Map) -> bool {
    map.sections.iter().any(|section| {
        section.of(&["exact_layout", "lines"])
            && section.names_item("LinesHash")
            && section.names_item("of")
    })
}

fn text_scan_bytes(map: &Map) -> u64 {
    map.sections
        .iter()
        .filter(|section| {
            section.of(&["exact_layout", "style"])
                && section.names_item("TextScan")
                && section.names_item("step")
        })
        .map(|section| section.size)
        .sum()
}

/// Every family a product holds that its plan does not use, and every used one it lacks.
fn refusals(name: &str, map: &Map) -> Vec<String> {
    let mut out = Vec::new();
    if name == "state" && holds_whole_line_hash(map) {
        out.push("state holds exact_layout::lines::LinesHash::of".into());
    }
    if matches!(name, "state" | "flex" | "grid") {
        let scan = text_scan_bytes(map);
        if scan != 0 {
            out.push(format!(
                "{name} holds exact_layout::style::TextScan::step ({scan} B)"
            ));
        }
    }
    if !SESSIONS.contains(&name) && state_drop(map) != 0 {
        out.push(format!(
            "{name} holds evaluator state destruction ({} B)",
            state_drop(map)
        ));
    }
    if name != "carried" && column_types(map) != 0 {
        out.push(format!(
            "{name} holds column types ({} B)",
            column_types(map)
        ));
    }
    if named_styles(map) != 0 {
        let held = map.sections.iter().filter(|s| names_a_named_style(s));
        let held: Vec<_> = held.map(|s| format!("{} {}", s.size, s.name)).collect();
        out.push(format!(
            "{name} holds the named text styles ({} B): {held:#?}",
            named_styles(map)
        ));
    }
    for f in FAMILIES {
        let bytes = f.bytes(map);
        let used = f.users.contains(&name);
        if bytes > 0 && !used {
            let mut held: Vec<_> = map.sections.iter().filter(|s| f.holds(s)).collect();
            held.sort_by_key(|s| std::cmp::Reverse(s.size));
            let largest: Vec<_> = held
                .iter()
                .take(4)
                .map(|s| format!("{} {}", s.size, s.name))
                .collect();
            out.push(format!(
                "{name} holds {} ({bytes} B): {largest:#?}",
                f.label()
            ));
        } else if bytes == 0 && used {
            out.push(format!("{name} lacks {}", f.label()));
        } else if let Some(bound) = bound(name, f).filter(|&b| bytes > b) {
            out.push(format!(
                "{name} holds {bytes} B of {}, over its bound {bound} B",
                f.label()
            ));
        }
    }
    out
}

fn report(name: &str, map: &Map) {
    let crates = map.by_crate();
    let mut line = format!("{name}: {} B", map.total);
    for (k, n) in crates.iter().filter(|(k, _)| k.starts_with("exact")) {
        line += &format!(", {k} {n}");
    }
    println!("{line}");
    for f in FAMILIES {
        println!("  {} {}", f.label(), f.bytes(map));
    }
}

#[test]
#[ignore = "builds release products; the hourly row runs it"]
fn each_product_links_only_what_its_plan_uses() {
    let mut failures = Vec::new();
    for p in &PRODUCTS {
        let compiled = plan(p.contract);
        let links = match exact_core_link::emit(&compiled) {
            Ok(links) => links,
            Err(e) => {
                failures.push(format!("{}: {e}", p.name));
                continue;
            }
        };
        if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
            std::fs::write(PathBuf::from(dir).join(format!("{}.expr", p.name)), &links).unwrap();
        }
        if links != p.links {
            failures.push(format!(
                "{}: the emitted links differ from the product's",
                p.name
            ));
            continue;
        }
        let map = product(&format!("product_{}", p.name), &compiled.encode());
        report(p.name, &map);
        failures.extend(refusals(p.name, &map));
        failures.extend(call_steps::refusals(p.name, &compiled, |s| {
            step_held(&map, s)
        }));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Whether a product holds a step: a section of its name in a module that defines steps.
fn step_held(map: &Map, step: &call_steps::Step) -> bool {
    let held = |module: &&str| map.family(&["exact_core_eval", module, step.name]) > 0;
    step.modules().iter().any(held)
}

/// The conditional product with the keyed region link: the check refuses its kept rows by
/// the family's name. The link by its public name shapes an arm with every row with no
/// unit, which no symbol names: the shape's own bound refuses that.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_conditional_product_with_kept_rows_is_refused() {
    let branch = PRODUCTS.iter().find(|p| p.name == "branch").unwrap();
    let map = product("seed_branch_keyed", &plan(branch.contract).encode());
    report("seeded branch", &map);
    let refused = refusals("branch", &map);
    println!("seed refused: {refused:#?}");
    assert!(
        refused
            .iter()
            .any(|r| r.contains("holds exact_core_plan::state::rows")),
        "{refused:#?}"
    );
    let shape = "B of exact_core_regions::template naming declared, over its bound";
    assert!(refused.iter().any(|r| r.contains(shape)), "{refused:#?}");
}

/// Measured-leaf products link no raw scanner, and state links no whole-line hashing.
#[test]
#[ignore = "builds release products; the hourly row runs it"]
fn the_state_product_with_an_unused_layout_function_is_refused() {
    let state_plan = plan(PRODUCTS[0].contract).encode();
    let ordinary = product("product_state", &state_plan);
    assert!(
        !holds_whole_line_hash(&ordinary),
        "the state product retains LinesHash::of"
    );
    let mut ordinary_refusals = refusals("state", &ordinary);
    let layout = ordinary.family(&["exact_layout"]);
    let scan = text_scan_bytes(&ordinary);
    println!("state: exact_layout {layout} B, TextScan::step {scan} B");
    for spec in PRODUCTS
        .iter()
        .filter(|p| matches!(p.name, "flex" | "grid"))
    {
        let map = product(
            &format!("product_{}", spec.name),
            &plan(spec.contract).encode(),
        );
        let layout = map.family(&["exact_layout"]);
        let scan = text_scan_bytes(&map);
        println!(
            "{}: exact_layout {layout} B, TextScan::step {scan} B",
            spec.name
        );
        ordinary_refusals.extend(refusals(spec.name, &map));
    }

    let seeded = product("seed_state_lines", &state_plan);
    report("seeded state", &seeded);
    assert!(
        holds_whole_line_hash(&seeded),
        "the seed lacks LinesHash::of"
    );
    let refused = refusals("state", &seeded);
    println!("seed refused: {refused:#?}");
    assert!(
        refused
            .iter()
            .any(|r| r == "state holds exact_layout::lines::LinesHash::of"),
        "{refused:#?}"
    );
    let interface = FAMILIES.iter().find(|f| f.path == ["exact_layout"]);
    let shared = interface.and_then(|f| f.bound).unwrap();
    let bytes = seeded.family(&["exact_layout"]);
    assert!(
        refused.contains(&format!(
            "state holds {bytes} B of exact_layout, over its bound 205351 B"
        )),
        "{refused:#?}"
    );
    assert!(bytes <= shared, "{bytes} B over the shared {shared} B");
    assert!(ordinary_refusals.is_empty(), "{ordinary_refusals:#?}");
}

#[test]
fn a_raw_text_scan_in_a_measured_product_is_refused() {
    let map = Map {
        total: 1,
        sections: vec![Section {
            path: vec!["exact_layout".into(), "style".into()],
            object: "exact_layout".into(),
            name: "INt8TextScanNt4step".into(),
            size: 1,
        }],
    };
    for product in ["state", "flex", "grid"] {
        assert!(refusals(product, &map).contains(&format!(
            "{product} holds exact_layout::style::TextScan::step (1 B)"
        )));
    }
}

/// The row-only product with the flex driver that lays a column out again from the layout it
/// kept: the check refuses the reader of that layout by the family's name, and the product
/// links none of it. Nor does the product of a row over a text declared a flex column: a
/// measured leaf, whose plan emits the links of the row alone.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_row_only_product_with_the_column_solver_is_refused() {
    let flex = PRODUCTS.iter().find(|p| p.name == "flex").unwrap();
    let bytes = plan(flex.contract).encode();
    let whole = product("product_flex", &bytes);
    let columns = product("seed_flex_columns", &bytes);
    let reader = ["exact_layout", "incremental", "children"];
    let reads = |map: &Map| {
        let named = map.sections.iter().filter(|s| s.of(&reader));
        named
            .filter(|s| s.names_item("SavedChildren"))
            .map(|s| s.size)
            .sum::<u64>()
    };
    println!(
        "the kept-column reader: {} B in the row-only product, {} B in the seed",
        reads(&whole),
        reads(&columns)
    );
    assert!(refusals("flex", &whole)
        .iter()
        .all(|r| !r.contains("SavedChildren")));
    assert_eq!(reads(&whole), 0);
    let leaves = plan(include_str!("fixtures/products/leaves.contract"));
    assert_eq!(exact_core_link::emit(&leaves).unwrap(), flex.links);
    let leaves = product("product_flex", &leaves.encode());
    println!("the kept-column reader: {} B over a leaf", reads(&leaves));
    assert_eq!(reads(&leaves), 0);
    let refused = refusals("flex", &columns);
    assert!(
        refused
            .iter()
            .any(|r| r.contains("holds exact_layout::incremental::children naming SavedChildren")),
        "{refused:#?}"
    );
}

/// The state product with the scroll view's clip lowering linked in: the same
/// check must refuse it by the family's name.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_state_product_with_the_clip_lowering_is_refused() {
    let map = product("seed_state_clips", &plan(PRODUCTS[0].contract).encode());
    report("seeded state", &map);
    let refused = refusals("state", &map);
    assert!(
        refused
            .iter()
            .any(|r| r.contains("exact_core_plan::sites::clip_axes")),
        "{refused:#?}"
    );
}

#[test]
#[ignore = "links products with unused data roots"]
fn unused_source_lowering_and_http_are_refused() {
    let source = PRODUCTS.iter().find(|p| p.name == "source").unwrap();
    for (example, fixture, product_name, family) in [
        (
            "seed_state_source",
            PRODUCTS[0].contract,
            "state",
            "exact_core_data::lower",
        ),
        (
            "seed_source_fetch",
            source.contract,
            "source",
            "exact_core_http",
        ),
    ] {
        let map = product(example, &plan(fixture).encode());
        report(product_name, &map);
        let refused = refusals(product_name, &map);
        assert!(
            refused
                .iter()
                .any(|reason| reason.contains(&format!("holds {family} "))),
            "{refused:#?}"
        );
    }
}

/// Seed: one byte over a selected family's bound.
#[test]
fn a_family_over_its_bound_is_refused() {
    let section = |path: &str, size| Section {
        path: path.split("::").map(str::to_owned).collect(),
        object: path.to_owned(),
        name: String::new(),
        size,
    };
    for (product, path, bytes) in [
        ("style", "exact_core_layout", 88_866),
        ("style", "exact_layout", 205_351),
        ("flex", "exact_layout", 207_496),
        ("grid", "exact_layout", 209_323),
        ("flex", "exact_layout_flex", 67_183),
        ("style", "exact_layout_block", 48_796),
        ("source", "exact_core_data", 112_000),
        ("source", "exact_core_data::lower", 32_768),
        ("source", "exact_core_plan::state::data", 24_576),
        ("fetch", "exact_core_fetch", 61_304 + 1_384),
        ("fetch", "exact_core_http", 16_000),
    ] {
        let map = Map {
            total: bytes + 1,
            sections: vec![section(path, bytes), section(path, 1)],
        };
        let refused = refusals(product, &map);
        assert!(
            refused
                .iter()
                .any(|r| r.contains(&format!("B of {path}, over its bound"))),
            "{refused:#?}"
        );
    }
}

/// Seed: the bound path's family over symbols the fetch crate emits. A list holding one
/// method of the reader that hands numbers over as lexemes, one of its errors pass's
/// reader and the bound entry is refused in every product by all three; a list holding
/// only the converting reader's methods, which `decode` links, is refused by it in none.
#[test]
fn the_bound_path_is_found_by_name_and_not_in_the_converting_reader() {
    let family = FAMILIES.iter().find(|f| !f.named.is_empty()).unwrap();
    let reader = "NvMNtCs7gHiJIBzqyS_16exact_core_fetch6selectINtB2_6ReaderNtNtB2_5bound";
    let section = |name: String| Section {
        path: symbol_path(&name).unwrap(),
        object: "exact_core_fetch".into(),
        name: format!(".text._R{name}"),
        size: 1,
    };
    let spelled = [
        format!("{reader}7SpelledE4skipB4_"),
        format!("{reader}7CheckedE11errors_onlyB4_"),
        "NvCs7gHiJIBzqyS_16exact_core_fetch12decode_bound".to_owned(),
    ];
    let converted = ["4skip", "4push", "6number"].map(|m| format!("{reader}9ConvertedE{m}B4_"));
    let by_family = |name: &str, symbols: &[String]| {
        let map = Map {
            total: symbols.len() as u64,
            sections: symbols.iter().cloned().map(section).collect(),
        };
        let held = format!("{name} holds {} ", family.label());
        let refused = refusals(name, &map);
        refused
            .into_iter()
            .filter(|r| r.starts_with(&held))
            .collect::<Vec<_>>()
    };
    for name in ALL {
        let refused = by_family(name, &spelled);
        assert_eq!(refused.len(), 1, "{name}: {refused:#?}");
        assert!(refused[0].contains("(3 B)"), "{name}: {refused:#?}");
        let refused = by_family(name, &converted);
        assert!(refused.is_empty(), "{name}: {refused:#?}");
    }
}

#[cfg(exact_native)]
#[test]
#[ignore = "builds release engine products"]
fn native_opacity_links_its_effect_but_no_carried_column_readers() {
    let effect = ["exact_core_plan", "native_tables", "rows", "effect"];
    let check = |map: &Map| {
        assert_eq!(column_types(map), 0);
        assert_eq!(map.family(&["exact_core_plan", "columns"]), 0);
        assert_eq!(
            map.family(&["exact_core_layout", "leaf", "with_typography"]),
            0
        );
        assert!(!map
            .sections
            .iter()
            .any(|section| section.names_item("TypographicLeaf")));
    };
    let hello = product_in("exact-core-products", "adapter_hello", &[]);
    check(&hello);
    assert_eq!(hello.family(&effect), 0);
    let opacity = product_in("exact-core-products", "adapter_opacity", &[]);
    check(&opacity);
    assert!(opacity.family(&effect) > 0);
}

/// The engine's hello product, opened through `Engine::open` with its generated links,
/// holds no source, fetch, reply or data-adapter code, and, its plan having no router, no
/// route code: neither the engine's routing, the route crates nor the location table's
/// rule; and exactly the evaluator steps its plan uses. The same product built with the
/// data-enabled adapter is refused by the data families, and holds no route family: its
/// route selection is the product's.
#[test]
#[ignore = "builds release engine products; the hourly row runs it"]
fn the_source_and_router_free_engine_product_links_neither_family() {
    let families: [&[&str]; 10] = [
        &["exact_core_data"],
        &["exact_core_fetch"],
        &["exact_core_http"],
        &["exact_core_plan", "state", "data"],
        &["exact_core_engine", "data"],
        &["exact_core_engine", "routing"],
        &["exact_core_route"],
        &["exact_route"],
        &["exact_location", "declared"],
        &["exact_location", "codec"],
    ];
    let held = |map: &Map| {
        families
            .iter()
            .filter(|f| map.family(f) > 0)
            .map(|f| format!("{} {} B", f.join("::"), map.family(f)))
            .collect::<Vec<_>>()
    };
    let hello = product_in("exact-core-products", "adapter_hello", &[]);
    report("engine hello", &hello);
    // A product names no opcode: the evaluator's table of names is not in it.
    assert_eq!(
        hello.family(&["exact_core_eval", "supports"]),
        0,
        "engine hello holds the evaluator's opcode names"
    );
    assert_eq!(column_types(&hello), 0, "engine hello holds column types");
    assert_eq!(
        state_drop(&hello),
        0,
        "static Hello holds evaluator state destruction"
    );
    assert!(held(&hello).is_empty(), "{:#?}", held(&hello));
    for step in [
        "resource",
        "load_resource",
        "pending_resource",
        "failed_resource",
        "failure_resource",
        "refresh",
        "mutation",
        "send",
        "pending_mutation",
        "failed_mutation",
        "failure_mutation",
    ] {
        assert_eq!(
            hello.family(&["exact_core_eval", "op", step]),
            0,
            "hello holds {step}"
        );
    }
    let source = std::fs::read_to_string(workspace().join("apps/hello/app.contract")).unwrap();
    let steps = call_steps::refusals("engine hello", &plan(&source), |s| step_held(&hello, s));
    assert!(steps.is_empty(), "{steps:#?}");
    let fetch = PRODUCTS.iter().find(|p| p.name == "fetch").unwrap();
    let requesting = product("product_fetch", &plan(fetch.contract).encode());
    assert!(requesting.family(&["exact_core_eval", "op", "load_resource"]) > 0);
    let member_bytes = |map: &Map| -> u64 {
        map.sections
            .iter()
            .filter(|section| {
                section.of(&["exact_core_data", "members"])
                    || section.name.contains("15exact_core_data7members")
            })
            .map(|section| section.size)
            .sum()
    };
    let members = member_bytes(&requesting);
    println!("requesting product member code and destruction {members} B");
    assert_eq!(
        members, 0,
        "a scalar product links member reconciliation or its destruction"
    );
    for family in [
        &["exact_core_fetch", "failure"][..],
        &["exact_core_data", "viewport"][..],
    ] {
        assert_eq!(
            requesting.family(family),
            0,
            "scalar fetch selected {family:?}"
        );
    }
    for family in &families[..4] {
        let bytes = requesting.family(family);
        println!("requesting product {} {bytes} B", family.join("::"));
        assert!(bytes > 0, "fetch lacks {}", family.join("::"));
    }
    let source = PRODUCTS.iter().find(|p| p.name == "source").unwrap();
    let forced = product("seed_source_fetch", &plan(source.contract).encode());
    for (name, bytes) in [
        ("member requests", member_bytes(&forced)),
        (
            "viewport projection",
            forced.family(&["exact_core_data", "viewport"]),
        ),
        (
            "failure diagnostics",
            forced.family(&["exact_core_fetch", "failure"]),
        ),
    ] {
        println!("seeded {name} {bytes} B");
        assert!(bytes > 0, "the seed lacks {name}");
    }
    let seeded = product_in("exact-core-products", "seed_adapter_hello_data", &[]);
    report("seeded engine hello", &seeded);
    let refused = held(&seeded);
    println!("seed refused: {refused:?}");
    assert!(
        refused
            .iter()
            .any(|r| r.starts_with("exact_core_plan::state::data")),
        "{refused:#?}"
    );
    let routed = refused.iter().filter(|r| {
        let route = families[5..].iter().map(|f| f.join("::"));
        route.into_iter().any(|f| r.starts_with(&f))
    });
    assert_eq!(
        routed.count(),
        0,
        "the seed's route selection is the product's"
    );
}

#[test]
#[ignore = "links a product with an unused column entry"]
fn an_unused_column_entry_is_refused() {
    let map = product("seed_state_columns", &plan(PRODUCTS[0].contract).encode());
    let refused = refusals("state", &map);
    assert!(
        refused.iter().any(|r| r.contains("holds column types")),
        "{refused:?}"
    );
    assert!(
        refused
            .iter()
            .any(|r| r.contains("holds exact_core::scene_delta::columns")),
        "{refused:?}"
    );
}

#[test]
#[ignore = "links the stateful mount in a static style product"]
fn an_unused_stateful_mount_is_refused() {
    let style = PRODUCTS.iter().find(|p| p.name == "style").unwrap();
    let map = product("seed_style_session", &plan(style.contract).encode());
    let refused = refusals("style", &map);
    assert!(
        refused
            .iter()
            .any(|r| r.contains("holds exact_core_plan::state::mount")),
        "{refused:?}"
    );
    assert!(
        refused
            .iter()
            .any(|r| r.contains("evaluator state destruction")),
        "{refused:?}"
    );
}

#[path = "link_map/engine.rs"]
mod engine;
#[path = "link_map/guards.rs"]
mod guards;
#[path = "link_map/reader.rs"]
mod reader;
#[path = "link_map/resolved.rs"]
mod resolved;
#[path = "link_map/steps.rs"]
mod steps;
#[path = "link_map/unread.rs"]
mod unread;
use reader::{read_map, symbol_path, Map, Section};
