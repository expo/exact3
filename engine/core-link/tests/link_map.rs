//! A product links only the code its plan uses (LLP 1190 C7). Each product is one
//! plan's release executable built with that plan's emitted links. The test relinks
//! it with a link map, attributes every kept input section to the crate and module
//! path of its symbol (the object's crate for an unnamed section), and refuses a
//! family of symbols in a product whose plan does not use it.
//!
//! It builds release products, so the hourly row runs it: `cargo test -p
//! exact-core-link --test link_map -- --ignored`. It reads the system linker’s map.
use std::{collections::BTreeMap, path::PathBuf, process::Command};

#[path = "fixtures/products/call_steps.rs"]
mod call_steps;

struct Product {
    name: &'static str,
    contract: &'static str,
    links: &'static str,
}

const PRODUCTS: [Product; 17] = [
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
    "branch", "keyed", "grid", "textgrid", "send", "queued", "carried",
];
/// Plans with a button box.
const BUTTONS: &[&str] = &[];
/// Plans with state, actions or a property other than text need a session.
const SESSIONS: &[&str] = &[
    "state", "calls", "colour", "link", "field", "source", "fetch", "branch", "keyed", "send",
    "queued", "carried",
];

const FAMILIES: &[Family] = &[
    Family {
        path: &["exact_core_plan", "translate", "first_word"],
        named: &[],
        users: &["link"],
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
        users: &["colour"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "baked", "mount_operands"],
        named: &[],
        users: &["style", "colour"],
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
        users: &["style"],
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
    // the flex product's. The driver makes a native button's captions boxes when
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
        bound: Some(222_188),
    },
    Family {
        path: &["exact_layout_block"],
        named: &[],
        users: ALL,
        bound: Some(48_796),
    },
    // Of the flex solver, 9,683 B over 57,500 are its resumed column (LLP 1186): the
    // proof that each row's offer is independent of the others, the saved run it starts
    // again from at the first changed row, and the rows after it shifted until their
    // offsets agree.
    Family {
        path: &["exact_layout_flex"],
        named: &[],
        users: &["flex"],
        bound: Some(67_183),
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
        users: &["keyed"],
        bound: None,
    },
    Family {
        path: &["exact_core_plan", "regions"],
        named: &[],
        users: &["branch", "keyed"],
        bound: None,
    },
    Family {
        path: &["exact_core_regions", "template", "interval"],
        named: &[],
        users: &["branch", "keyed"],
        bound: None,
    },
    Family {
        path: &["exact_core_route"],
        named: &[],
        users: &[],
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
/// one more function of the family in that product is refused. Fifteen products hold
/// the same solvers' interface; the flex product holds beside it what its resumed
/// column saves and rebuilds, and the grid product its solver's instances. Of the
/// 204,118 B, 9,502 are what two rules cost a product since it read 194,616 B:
///
/// - 719 B, the interner keyed by the hash a value is offered under (LLP 1186). A
///   block's lines are hashed as they are written and interned under that hash, so
///   publishing them hashes nothing again; the one table also interns the constraint
///   spaces every product asks its questions in, which a product without a paragraph
///   holds. The line record, its glyphless intervals, its soft hyphen and its hash
///   are named only by the inline phase, and no product holds a byte of them.
/// - 8,783 B, the job's part of a column that resumes at its first changed child
///   (LLP 1186): the chain of accepted runs a boundary is checked against up to a
///   live root, the answers a turn's isolated revalidations gave, and children that
///   know their place in their parent. A product whose plan edits a box reaches
///   them. The bookmarks a resuming solver keeps are a table made where one is kept:
///   with the saved placements and the lists rebuilt from them they are 16,286 B of
///   the flex product's 18,070 B over the others, and no other product holds them.
const OWN: &[(&[&str], &str, u64)] = &[
    (&["exact_layout"], "state", 204_118),
    (&["exact_layout"], "calls", 204_118),
    (&["exact_layout"], "style", 204_118),
    (&["exact_layout"], "colour", 204_118),
    (&["exact_layout"], "scroll", 204_118),
    (&["exact_layout"], "link", 204_118),
    (&["exact_layout"], "flex", 222_188),
    (&["exact_layout"], "field", 204_118),
    (&["exact_layout"], "source", 204_118),
    (&["exact_layout"], "fetch", 204_118),
    (&["exact_layout"], "branch", 204_118),
    (&["exact_layout"], "keyed", 204_118),
    (&["exact_layout"], "grid", 207_555),
    (&["exact_layout"], "send", 204_118),
    (&["exact_layout"], "queued", 204_118),
    (&["exact_layout"], "textgrid", 204_118),
    (&["exact_layout"], "carried", 204_118),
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

/// Bytes of one product, by crate (first path segment) and by kept section.
#[derive(Default)]
struct Map {
    total: u64,
    sections: Vec<Section>,
}

struct Section {
    /// The symbol's leading path, or the object's crate for an unnamed section.
    path: Vec<String>,
    /// The crate whose object holds the section.
    object: String,
    name: String,
    size: u64,
}

impl Section {
    /// A one-segment family also takes what its crate's object holds: the generic
    /// instances it emitted, under other crates' paths, for an item of its own. An instance
    /// over no item of the crate (a vector of integers) is shared: the compiler gives a
    /// product whichever upstream crate's copy it chooses.
    fn of(&self, family: &[&str]) -> bool {
        let named =
            self.path.len() >= family.len() && self.path.iter().zip(family).all(|(a, b)| a == b);
        named || family.len() == 1 && self.object == family[0] && self.names(family[0])
    }

    /// Whether the symbol names an item of the crate: the crate's name occurs in it other
    /// than as the instantiating crate that ends a shared instance's name.
    fn names(&self, krate: &str) -> bool {
        let id = format!("{}{krate}", krate.len());
        let name = self.name.split(".llvm.").next().unwrap_or(&self.name);
        name.strip_suffix(&id).unwrap_or(name).contains(&id)
    }
}

impl Section {
    /// Whether the symbol names an item called `id`: a v0 name spells an identifier as
    /// its length and its bytes, after a tag letter or an underscore, never a digit.
    fn names_item(&self, id: &str) -> bool {
        let spelled = format!("{}{id}", id.len());
        let after_digit = |at: usize| at > 0 && self.name.as_bytes()[at - 1].is_ascii_digit();
        self.name
            .match_indices(&spelled)
            .any(|(at, _)| !after_digit(at))
    }
}

impl Map {
    fn family(&self, path: &[&str]) -> u64 {
        self.held(path).map(|s| s.size).sum()
    }
    fn held<'a>(&'a self, path: &'a [&str]) -> impl Iterator<Item = &'a Section> {
        self.sections.iter().filter(move |s| s.of(path))
    }
    fn by_crate(&self) -> BTreeMap<&str, u64> {
        let mut out = BTreeMap::new();
        for s in &self.sections {
            *out.entry(s.object.as_str()).or_default() += s.size;
        }
        out
    }
}

/// Read an lld map: `VMA LMA Size Align Out In Symbol`, where an output section's
/// name starts at column 49, an input section's 8 columns further and a symbol's 16.
fn read_map(text: &str) -> Map {
    if text.starts_with("# Path:") {
        return read_object_map(text);
    }
    let mut lines = text.lines();
    assert!(
        lines
            .next()
            .is_some_and(|h| h.trim_start().starts_with("VMA")),
        "not an lld link map"
    );
    let mut map = Map::default();
    let mut allocated = false;
    for line in lines {
        let Some(rest) = line.get(49..) else { continue };
        let mut fields = line[..49].split_whitespace();
        let vma = u64::from_str_radix(fields.next().unwrap_or(""), 16);
        let size = fields.next().and_then(|_| fields.next());
        let (Ok(vma), Some(size)) = (vma, size.and_then(|s| u64::from_str_radix(s, 16).ok()))
        else {
            continue;
        };
        if !rest.starts_with(' ') {
            allocated = vma != 0;
            continue;
        }
        let Some(input) = rest
            .strip_prefix("        ")
            .filter(|s| !s.starts_with(' '))
        else {
            continue;
        };
        if !allocated || size == 0 {
            continue;
        }
        let (file, section) = input
            .rsplit_once(":(")
            .map_or((input, ""), |(f, s)| (f, s.trim_end_matches(')')));
        let object = object_crate(file);
        let path = section
            .find("._R")
            .and_then(|at| symbol_path(&section[at + 3..]))
            .unwrap_or_else(|| vec![object.clone()]);
        map.total += size;
        map.sections.push(Section {
            path,
            object,
            name: section.to_owned(),
            size,
        });
    }
    map
}

/// Kept symbols carry the index of their object. Dead-stripped symbols are in
/// a separate table and contribute no bytes.
fn read_object_map(text: &str) -> Map {
    let mut objects = BTreeMap::new();
    let mut table = "";
    let mut map = Map::default();
    for line in text.lines() {
        if let Some(header) = line.strip_prefix("# ").filter(|s| s.ends_with(':')) {
            table = header;
            continue;
        }
        let Some((columns, entry)) = line.split_once('[') else {
            continue;
        };
        let Some((index, name)) = entry.split_once(']') else {
            continue;
        };
        let index = index.trim();
        let name = name.trim();
        if table == "Object files:" {
            objects.insert(index, object_crate(name));
        } else if table == "Symbols:" {
            let size = columns
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.strip_prefix("0x"))
                .and_then(|s| u64::from_str_radix(s, 16).ok())
                .expect("symbol size");
            let object = objects[index].clone();
            let path = name
                .strip_prefix("__R")
                .and_then(symbol_path)
                .unwrap_or_else(|| vec![object.clone()]);
            map.total += size;
            map.sections.push(Section {
                path,
                object,
                name: name.to_owned(),
                size,
            });
        }
    }
    assert!(map.total > 0, "no kept symbols");
    map
}

/// The crate of a thin-LTO object `<bin>-<h>.<crate>-<h>.<crate>.<h>-cgu.0.rcgu.o`
/// or of an archive member `lib<crate>-<h>.rlib(...)`.
fn object_crate(file: &str) -> String {
    let name = file.rsplit('/').next().unwrap_or(file);
    if let Some((stem, _)) = name.split_once("-cgu.") {
        if let Some(krate) = stem.split('.').nth(2) {
            return krate.to_owned();
        }
    }
    if let Some(lib) = name.strip_prefix("lib") {
        return lib.split(['-', '.']).next().unwrap_or(lib).to_owned();
    }
    name.to_owned()
}

/// The leading path of a v0 symbol (after `_R`): its crate and the modules and
/// items nested in it, up to the first impl, instantiation or back-reference.
fn symbol_path(s: &str) -> Option<Vec<String>> {
    let mut at = 0;
    let mut out = Vec::new();
    path(s.as_bytes(), &mut at, &mut out).then_some(out)
}

fn path(s: &[u8], at: &mut usize, out: &mut Vec<String>) -> bool {
    let tag = s.get(*at).copied();
    *at += 1;
    match tag {
        Some(b'C') => {
            disambiguator(s, at);
            identifier(s, at).map(|id| out.push(id)).is_some()
        }
        Some(b'N') => {
            *at += 1;
            let complete = matches!(s.get(*at), Some(b'C' | b'N'));
            if !path(s, at, out) || out.is_empty() {
                return false;
            }
            if complete {
                if let Some(id) = identifier(s, at) {
                    if !id.is_empty() {
                        out.push(id);
                    }
                }
            }
            true
        }
        Some(b'M' | b'X') => {
            disambiguator(s, at);
            path(s, at, out)
        }
        Some(b'I') => path(s, at, out),
        _ => false,
    }
}

fn disambiguator(s: &[u8], at: &mut usize) {
    if s.get(*at) == Some(&b's') {
        while s.get(*at).is_some_and(|&c| c != b'_') {
            *at += 1;
        }
        *at += 1;
    }
}

fn identifier(s: &[u8], at: &mut usize) -> Option<String> {
    disambiguator(s, at);
    if s.get(*at) == Some(&b'u') {
        *at += 1;
    }
    let start = *at;
    while s.get(*at).is_some_and(u8::is_ascii_digit) {
        *at += 1;
    }
    let len: usize = std::str::from_utf8(&s[start..*at]).ok()?.parse().ok()?;
    if s.get(*at) == Some(&b'_') {
        *at += 1;
    }
    let id = s.get(*at..*at + len)?;
    *at += len;
    String::from_utf8(id.to_vec()).ok()
}

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Relink one example with a link map, run it on its plan and read the map.
fn product(example: &str, plan: &[u8]) -> Map {
    product_in("exact-core-link", example, plan)
}

fn product_in(package: &str, example: &str, plan: &[u8]) -> Map {
    let target = std::env::current_exe().unwrap();
    let target = target.ancestors().nth(3).unwrap().to_path_buf();
    let dir = target.join("link-map");
    std::fs::create_dir_all(&dir).unwrap();
    let map = dir.join(format!("{example}.map"));
    let status = Command::new(env!("CARGO"))
        .current_dir(workspace())
        .args(["rustc", "--release", "--quiet", "-p", package])
        .args(["--example", example, "--", "-C"])
        .arg(if cfg!(target_os = "macos") {
            format!("link-arg=-Wl,-map,{}", map.display())
        } else {
            format!("link-arg=-Wl,-Map={}", map.display())
        })
        .status()
        .unwrap();
    assert!(status.success(), "building {example} failed");
    let plan_path = dir.join(format!("{example}.plan"));
    std::fs::write(&plan_path, plan).unwrap();
    let exe = target.join("release/examples").join(example);
    println!(
        "{example}: {} executable bytes",
        exe.metadata().unwrap().len()
    );
    let run = Command::new(&exe).arg(&plan_path).output().unwrap();
    assert!(
        run.status.success(),
        "{example} failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    read_map(&String::from_utf8_lossy(&std::fs::read(&map).unwrap()))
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

/// Every family a product holds that its plan does not use, and every used one it lacks.
fn refusals(name: &str, map: &Map) -> Vec<String> {
    let mut out = Vec::new();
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

/// The calls product with the step of a function no plan calls: the check refuses it by
/// that function and by nothing else.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_calls_product_with_an_uncalled_function_is_refused() {
    let calls = PRODUCTS.iter().find(|p| p.name == "calls").unwrap();
    let compiled = plan(calls.contract);
    let map = product("seed_calls_ceil", &compiled.encode());
    let refused = call_steps::refusals("calls", &compiled, |s| step_held(&map, s));
    assert_eq!(
        refused,
        ["calls holds the step of `ceil`, which its plan does not call"]
    );
}

/// The calls product with the `filter` step, which no body of its plan uses: the check
/// refuses it by that step and by nothing else.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_calls_product_with_an_unused_callback_step_is_refused() {
    let calls = PRODUCTS.iter().find(|p| p.name == "calls").unwrap();
    let compiled = plan(calls.contract);
    let map = product("seed_calls_filter", &compiled.encode());
    let refused = call_steps::refusals("calls", &compiled, |s| step_held(&map, s));
    assert_eq!(
        refused,
        ["calls holds the step of opcode `Filter`, which its plan does not use"]
    );
}

/// The calls product with the dynamic resolver, which holds every step the evaluator
/// exports: the check refuses it once by each step no body of its plan uses, so the map
/// shows the check the symbol of every step.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_calls_product_with_every_step_is_refused_by_each_unused_one() {
    let calls = PRODUCTS.iter().find(|p| p.name == "calls").unwrap();
    let compiled = plan(calls.contract);
    let map = product("seed_calls_resolver", &compiled.encode());
    let refused = call_steps::refusals("calls", &compiled, |s| step_held(&map, s));
    let used = call_steps::used(&compiled);
    let steps = call_steps::steps();
    let unused = steps.iter().filter(|(_, step)| !used.contains(step));
    let expected: Vec<_> = unused.map(|(runs, step)| unheld(runs, step)).collect();
    assert_eq!(refused, expected);
    println!(
        "STEP seeds linked: {} of {} steps held unused, each refused",
        expected.len(),
        steps.len()
    );
}

/// The refusal of a product that holds a step no body of its plan uses.
fn unheld(runs: &str, step: &call_steps::Step) -> String {
    let verb = if step.table == "calls" { "call" } else { "use" };
    format!("calls holds the step of {runs}, which its plan does not {verb}")
}

/// The comparison of steps reads every body of the plan and the evaluator's two whole
/// tables. Generated over every step the evaluator exports: a product that holds exactly
/// the steps its plan uses is not refused; holding one more, whichever it is, it is
/// refused by that step and by nothing else; and lacking one it uses, by that one.
#[test]
fn a_step_is_held_exactly_when_a_body_of_the_plan_uses_it() {
    let calls = PRODUCTS.iter().find(|p| p.name == "calls").unwrap();
    let compiled = plan(calls.contract);
    let used = call_steps::used(&compiled);
    let functions = used.iter().filter(|step| step.table == "calls");
    assert_eq!(
        functions.map(|step| step.name).collect::<Vec<_>>(),
        [
            "calendar_diff",
            "format_date",
            "format_decimal",
            "round",
            "sin",
            "to_fixed",
            "to_string",
            "to_upper_case",
            "trim"
        ]
    );
    let refusals =
        |held: &dyn Fn(&call_steps::Step) -> bool| call_steps::refusals("calls", &compiled, held);
    assert_eq!(refusals(&|s| used.contains(s)), [""; 0]);
    let steps = call_steps::steps();
    let (mut unused, mut lacking) = (0, 0);
    for (runs, step) in &steps {
        if used.contains(step) {
            let refused = refusals(&|s| used.contains(s) && s != step);
            assert_eq!(refused.len(), 1, "{refused:?}");
            assert!(
                refused[0].starts_with(&format!("calls lacks the step of {runs}, ")),
                "{refused:?}"
            );
            lacking += 1;
        } else {
            let refused = refusals(&|s| used.contains(s) || s == step);
            assert_eq!(refused, [unheld(runs, step)]);
            unused += 1;
        }
    }
    println!(
        "STEP seeds: {} steps exported, {unused} refused held unused, {lacking} refused lacking",
        steps.len()
    );
    assert_eq!(unused + lacking, steps.len());
    assert!(unused > 0 && lacking > 0);
}

/// The conditional product with the keyed region link: the check refuses its kept rows by
/// the family's name.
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
}

/// The state product with one function of the solvers' interface its plan does not
/// use, the hash of a block's lines. No family names it: the product's own bound on
/// the interface refuses it, and nothing else does.
#[test]
#[ignore = "builds a release product; the hourly row runs it"]
fn the_state_product_with_an_unused_layout_function_is_refused() {
    let map = product("seed_state_lines", &plan(PRODUCTS[0].contract).encode());
    report("seeded state", &map);
    let refused = refusals("state", &map);
    assert_eq!(refused.len(), 1, "{refused:#?}");
    let bytes = map.family(&["exact_layout"]);
    assert_eq!(
        refused[0],
        format!("state holds {bytes} B of exact_layout, over its bound 204118 B")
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
fn the_map_reader_names_crates_and_modules() {
    let sym = "NvNtNtCs1a2b_12exact_kernel5style11color_parse5parse";
    assert_eq!(
        symbol_path(sym).unwrap(),
        ["exact_kernel", "style", "color_parse", "parse"]
    );
    let inherent = "NvMs0_NtCs1_12exact_kernel5styleNtB4_8Overflow9from_name";
    assert_eq!(symbol_path(inherent).unwrap(), ["exact_kernel", "style"]);
    // A generic instantiated for a module's type is the generic's own: the drop of the
    // erased column set, which the column-type check counts separately, is attributed
    // to `alloc::rc` and not to the columns' family.
    let erased = "NvMs6_NtCs6SjEax68zxx_5alloc2rcINtB5_2RcDNtNtNtCslXmIYPpdu2g_10exact_core11scene_delta7columns3SetEL_E9drop_slowBK_";
    assert_eq!(symbol_path(erased).unwrap(), ["alloc", "rc"]);
    // A shared instance a crate emitted over no item of its own is not its family's, and
    // one over its own item is.
    let section = |name: &str| Section {
        path: symbol_path(name).unwrap(),
        object: "exact_route".into(),
        name: format!("__R{name}"),
        size: 1,
    };
    let shared =
        "NvMs3_NtCs6SjEax68zxx_5alloc7raw_vecINtB5_6RawVecjE8grow_oneCs4oJygdwv3t_11exact_route";
    assert!(!section(shared).of(&["exact_route"]));
    let own = "NvMs3_NtCs6SjEax68zxx_5alloc7raw_vecINtB5_6RawVecNtNtCs4oJygdwv3t_11exact_route5visit5VisitE8grow_oneBQ_";
    assert!(section(own).of(&["exact_route"]));
    assert_eq!(
        object_crate("/t/x-1.exact_runner-2.exact_runner.3-cgu.0.rcgu.o.rcgu.o"),
        "exact_runner"
    );
    let line = |indent: &str, text: &str| {
        format!(
            "{:>16} {:>16} {:>8} {:>5} {indent}{text}",
            "1000", "1000", "20", "16"
        )
    };
    let text = [
        "             VMA              LMA     Size Align Out     In      Symbol".to_owned(),
        line("", ".text"),
        line(
            "        ",
            "/t/x-1.exact_core-2.exact_core.3-cgu.0.rcgu.o:(.text._RNvCs1_10exact_core4boot)",
        ),
        line("                ", "_RNvCs1_10exact_core4boot"),
        line(
            "        ",
            "/t/x-1.exact_color-2.exact_color.3-cgu.0.rcgu.o:(.rodata..Lanon.1)",
        ),
    ]
    .join("\n");
    let map = read_map(&text);
    assert_eq!(map.total, 64);
    assert_eq!(map.family(&["exact_core"]), 32);
    assert_eq!(map.family(&["exact_color"]), 32);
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
        ("style", "exact_layout", 204_118),
        ("flex", "exact_layout", 222_188),
        ("grid", "exact_layout", 207_555),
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
    let hello = product_in("exact-core-engine", "adapter_hello", &[]);
    report("engine hello", &hello);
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
    let generation_bytes = |map: &Map| -> u64 {
        map.sections
            .iter()
            .filter(|s| s.name.contains("12order_mounts"))
            .map(|s| s.size)
            .sum()
    };
    assert_eq!(generation_bytes(&hello), 0);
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
        ("subtree generations", generation_bytes(&forced)),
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
    let seeded = product_in("exact-core-engine", "seed_adapter_hello_data", &[]);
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

/// Count both projections through the engine entry. Adding the style links to Hello
/// must make the very same checks refuse every added family.
#[test]
#[ignore = "links release engine products"]
fn an_engine_links_only_the_fields_its_plan_selects() {
    let style_fields: &[&[&str]] = &[
        &["exact_core_engine", "border", "paint"],
        &["exact_core", "layout_seam", "read_border"],
        &["exact_core_plan", "computed", "control_ancestors"],
        &["exact_core_plan", "baked", "mount_operands"],
    ];
    let words = &["exact_core_plan", "translate", "first_word"][..];
    let mismatches = |map: &Map, styled: bool| {
        style_fields
            .iter()
            .map(|&path| (path, styled))
            .chain([(words, false)])
            .filter_map(|(path, needed)| {
                let bytes = map.family(path);
                ((bytes != 0) != needed).then_some((path, bytes))
            })
            .collect::<Vec<_>>()
    };
    for (name, styled, routed) in [
        ("adapter_hello", false, false),
        ("adapter_colour", true, false),
        ("adapter_route", false, true),
    ] {
        let map = product_in("exact-core-engine", name, &[]);
        let failed = mismatches(&map, styled);
        assert!(failed.is_empty(), "{name}: {failed:?}");
        assert_eq!(
            map.family(&["exact_location", "declared"]) != 0,
            routed,
            "{name}"
        );
        assert_eq!(column_types(&map), 0, "{name}");
    }
    let seed = product_in("exact-core-engine", "seed_adapter_hello_styles", &[]);
    let failed = mismatches(&seed, false);
    assert_eq!(failed.len(), style_fields.len() + 1, "Hello: {failed:?}");
}
