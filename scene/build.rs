//! Generates Rust records and host readers from the scene and kernel tables.
use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf};

/// Write to a `String`, which cannot fail.
macro_rules! w {
    ($($t:tt)*) => {
        write!($($t)*).unwrap()
    };
}

/// A table's spelling as a Rust type or variant: each `-`-separated word capitalised
/// (`doc-abstract` is `DocAbstract`).
fn camel(name: &str) -> String {
    let word = |w: &str| {
        let mut c = w.chars();
        c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect::<String>())
    };
    name.split(['-', '_']).map(word).collect()
}

/// A table's spelling as a Swift case: lower case without `-`, quoted, since some (`switch`)
/// are Swift keywords.
fn swift_case(name: &str) -> String {
    format!("`{}`", name.replace('-', "").to_lowercase())
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().or(v["name"].as_str()).unwrap()
}

/// `f(item)` for each item, each followed by a newline.
fn lines<T>(items: impl IntoIterator<Item = T>, f: impl Fn(T) -> String) -> String {
    items.into_iter().map(|i| f(i) + "\n").collect()
}

/// The stored fields of a declared one: a `str` or a `list` is an offset and a count.
fn stored(field: &Value) -> Vec<(String, &str)> {
    match (s(&field[0]), s(&field[1])) {
        (name, "str" | "list") => {
            ["offset", "count"].map(|p| (format!("{name}_{p}"), "u32")).into()
        }
        (name, ty) => vec![(name.to_string(), ty)],
    }
}

/// A `#[repr(u32)]` enum in Rust and Swift, read from the table's spelling or a record.
fn enumeration(rust: &mut String, swift: &mut String, name: &str, values: &[Value]) {
    enumeration_with_default(rust, swift, name, values, None);
}

fn enumeration_with_default(
    rust: &mut String,
    swift: &mut String,
    name: &str,
    values: &[Value],
    default: Option<&str>,
) {
    let values: Vec<(usize, &str)> = values.iter().map(s).enumerate().collect();
    enumeration_numbered(rust, swift, name, &values, default);
}

fn enumeration_numbered(
    rust: &mut String,
    swift: &mut String,
    name: &str,
    values: &[(usize, &str)],
    default: Option<&str>,
) {
    let cases = lines(values, |&(i, v)| {
        let attribute = if default == Some(v) { "#[default]\n" } else { "" };
        format!("{attribute}{} = {i},", camel(v))
    });
    // One string of every spelling, read by position: smaller than a match over each.
    let mut spellings = vec![""; values.last().map_or(0, |(wire, _)| wire + 1)];
    for &(wire, spelling) in values {
        assert!(spellings[wire].is_empty(), "{name} repeats wire value {wire}");
        spellings[wire] = spelling;
    }
    let spellings = spellings.join(" ");
    let of = lines(values, |(i, v)| format!("{i} => Some(Self::{}),", camel(v)));
    let derive = "Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize";
    let derive_default = if default.is_some() { ", Default" } else { "" };
    w!(
        rust,
        "#[derive({derive}{derive_default})]\n#[repr(u32)]\npub enum {name} {{\n{cases}}}\nimpl {name} {{\n\
         /// Every spelling, in the order of the values.\npub const SPELLINGS: &'static str = {spellings:?};\n\
         /// The table's spelling, compared ASCII case-insensitively.\npub fn named(name: &str) -> Option<Self> {{ Self::of(crate::spelled(Self::SPELLINGS, name)?) }}\n\
         /// This value's spelling in the table.\npub fn name(self) -> &'static str {{ crate::spelling(Self::SPELLINGS, self as u32) }}\n\
         /// The value a record carries.\npub fn of(value: u32) -> Option<Self> {{ match value {{\n{of}_ => None }} }}\n}}\n"
    );
    let cases = lines(values, |(i, v)| format!("case {} = {i}", swift_case(v)));
    w!(swift, "enum Scene{name}: UInt32 {{\n{cases}}}\n");
}

/// A record in Rust and C (which Swift imports), with a constructor of its plain fields.
fn record(rust: &mut String, c: &mut String, name: &str, fields: &[Value], extra: &[Value]) {
    let all: Vec<(String, &str)> = fields.iter().chain(extra).flat_map(stored).collect();
    let declared = fields.iter().map(|f| (s(&f[0]), s(&f[1])));
    let plain: Vec<_> = declared.filter(|f| !matches!(f.1, "str" | "list")).collect();
    let params = plain.iter().map(|(f, t)| format!("{f}: {t}, ")).collect::<String>();
    let names = plain.iter().map(|(f, _)| format!("{f}, ")).collect::<String>();
    let rest = if plain.len() < all.len() { "..Self::default()" } else { "" };
    let derive = "Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize";
    let pub_fields = lines(&all, |(f, ty)| format!("pub {f}: {ty},"));
    w!(
        rust,
        "#[derive({derive})]\n\
         #[repr(C)]\n\
         pub struct {name} {{\n{pub_fields}}}\n\
         impl {name} {{\n\
         /// A record of these values, its arena ranges empty.\n#[allow(clippy::too_many_arguments)]\n\
         pub fn new({params}) -> Self {{ Self {{ {names}{rest} }} }}\n}}\n"
    );
    let c_type = |ty: &str| match ty {
        "u64" => "uint64_t".into(),
        "i64" => "int64_t".into(),
        "f32" => "float".into(),
        "u32" => "uint32_t".into(),
        name => format!("ExactScene{name}"),
    };
    let fields = lines(&all, |(f, ty)| format!("{} {f};", c_type(ty)));
    w!(c, "typedef struct ExactScene{name} {{\n{fields}}} ExactScene{name};\n");
}

/// A UIKit mapping can require a catalogue whose typed records carry its intent.
fn uikit_catalogue(table: &Value, row: &Value) -> bool {
    row["uikit_catalogue"]
        .as_str()
        .is_none_or(|feature| list(&table["tables"]).iter().any(|t| t["feature"] == feature))
}

/// Each kind's role, flags, kernel node types and tier per host; its UIKit tier in Swift.
fn kinds(table: &Value, rust: &mut String, swift: &mut String) {
    let kinds = list(&table["kinds"]);
    let role = lines(kinds, |k| format!("Self::{} => Role::{},", s(k), camel(s(&k["role"]))));
    let flag = |f: &Value| format!("flag::{} | ", s(f).to_uppercase());
    let bits = |k: &Value| list(&k["flags"]).iter().map(flag).collect::<String>();
    let flags = lines(kinds, |k| format!("Self::{} => {}0,", s(k), bits(k)));
    let drawn = lines(kinds, |k| {
        format!("Self::{} => {},", s(k), k["drawn_by_role"].as_bool().unwrap_or(false))
    });
    let unnamed_images = lines(kinds, |k| format!("Self::{} => {},", s(k), k["role"] == "image"));
    let hosts = list(&table["hosts"]);
    let pairs = kinds.iter().flat_map(|k| hosts.iter().map(move |h| (s(k), s(h), &k["tier"])));
    let tier =
        lines(pairs, |(k, h, t)| format!("(Self::{k}, Host::{}) => Tier::{},", camel(h), s(&t[h])));
    let from_names = kinds.iter().flat_map(|k| list(&k["from"]).iter().map(move |f| (s(k), s(f))));
    let from_names = lines(from_names, |(k, f)| {
        let guard = |(t, c)| (t, format!("Some({c:?})"));
        let (node_type, guard) = f.split_once(':').map_or((f, "_".into()), guard);
        format!("({node_type:?}, {guard}) => Some(Kind::{k}),")
    });
    let from = kinds.iter().flat_map(|k| list(&k["from"]).iter().map(move |f| (s(k), s(f))));
    let from = lines(from, |(k, f)| {
        let guard = |(t, c)| (t, format!("Some(ControlKind::{c})"));
        let (node_type, guard) = f.split_once(':').map_or((f, "_".into()), guard);
        format!("(NodeType::{node_type}, {guard}) => Some(Kind::{k}),")
    });
    let presented = kinds.iter().flat_map(|k| hosts.iter().map(move |h| (k, s(h))));
    let presented = lines(presented, |(k, h)| {
        let on = list(&k["presented"]).iter().any(|p| s(p) == h)
            && (h != "uikit" || uikit_catalogue(table, k));
        format!("(Self::{}, Host::{}) => {on},", s(k), camel(h))
    });
    let floor = |h: &Value| format!("Host::{} => Tier::{},", camel(s(h)), s(&h["focusable"]));
    let floor = lines(hosts, floor);
    w!(
        rust,
        "impl Kind {{\n/// The role a node of this kind has unless its author names one.\n\
         pub fn role(self) -> Role {{ match self {{\n{role}}} }}\n#[allow(clippy::identity_op)]\npub fn flags(self) -> u32 {{ match self {{\n{flags}}} }}\n\
         pub fn decorative_when_unnamed(self) -> bool {{ match self {{\n{unnamed_images}}} }}\n\
         /// Whether a host supplies this control's appearance by its kind's role.\n\
         pub fn drawn_by_role(self) -> bool {{ match self {{\n{drawn}}} }}\n\
         /// The object a host makes for a node of this kind with these flags: the kind's column for\n\
         /// the host, raised to what the host's responder needs for a focusable node.\n\
         pub fn tier(self, host: Host, flags: u32) -> Tier {{\nlet t = match (self, host) {{\n{tier}}};\n\
         let floor = match host {{\n{floor}}};\n\
         if flags & flag::FOCUSABLE != 0 && (floor as u32) > (t as u32) {{ floor }} else {{ t }}\n}}\n\
         /// Whether `host` presents a node of this kind; one that does not refuses it by name.\n\
         pub fn presented(self, host: Host) -> bool {{ match (self, host) {{\n{presented}}} }}\n}}\n\
         /// The kind a node presents as, given its schema node type and control kind.\n\
         pub fn kind_of_schema(node_type: exact_schema::NodeType, control: Option<exact_schema::ControlKind>) -> Option<Kind> {{\n\
         use exact_schema::{{ControlKind, NodeType}};\nmatch (node_type, control) {{\n{from}_ => None,\n}}\n}}\n\
         /// The kind a kernel node presents as, given the control kind the kernel reads from its\n\
         /// props (`ControlKind::of`), or none when the table has no row for it.\n\
         #[cfg(all(feature = \"kernel\", not(exact_core_no_std)))]\n\
         pub fn kind_of(node_type: exact_kernel::NodeType, control: Option<exact_kernel::ControlKind>) -> Option<Kind> {{\n\
         kind_of_schema(node_type, control.map(Into::into))\n}}\n\
         /// The kind a node presents as by node type and control kind names.\n\
         #[cfg(exact_core_no_std)]\n\
         pub fn kind_of_name(node_type: &str, control: Option<&str>) -> Option<Kind> {{\n\
         match (node_type, control) {{\n{from_names}_ => None,\n}}\n}}\n"
    );
    let low = |v: &Value| s(v).to_lowercase();
    let uikit = lines(kinds, |k| {
        format!("case .{}: t = .{}", swift_case(s(k)), swift_case(s(&k["tier"]["uikit"])))
    });
    let floor = low(&table["hosts"][0]["focusable"]);
    w!(
        swift,
        "extension SceneKind {{\n    func tier(_ flags: UInt32) -> SceneTier {{\n        let t: SceneTier\n        \
         switch self {{\n{uikit}        }}\n        \
         return flags & SceneFlag.focusable != 0 && t.rawValue < SceneTier.{floor}.rawValue ? .{floor} : t\n    }}\n}}\n"
    );
}

/// A row in a table that declares `raises` lifts its node to at least that tier on each host;
/// a revision that upserts or removes such a row names the node, whose tier it can change.
fn raises(table: &Value, rust: &mut String, swift: &mut String) {
    let (mut held, mut named, mut uikit, mut scope) = <[String; 4]>::default().into();
    let hosts = list(&table["hosts"]);
    for t in list(&table["tables"]).iter().filter(|t| {
        t["raises"].as_object().is_some_and(|raises| raises.keys().any(|host| host != "android"))
    }) {
        let (name, rows, r) = (s(t), s(&t["rows"]), &t["raises"]);
        let (low, up) = (name.to_lowercase(), s(&r["uikit"]).to_lowercase());
        let tier = lines(hosts, |h| format!("Host::{} => Tier::{},", camel(s(h)), s(&r[s(h)])));
        if name == "PaintOrder" {
            // Only an isolating or non-level-0 PaintOrder row (|rank| > 1, e.g. explicit z-index,
            // or isolated == 1) raises a transparent box to a view boundary; level-0 rank == 1
            // positioned wrappers (such as routed columns) stay viewless so navigation containment
            // and view budgets remain unchanged.
            w!(held, "if self.{rows}.get(&u64::from(node)).is_some_and(|(row, _)| row.rank != 1 || row.isolated != 0) {{ let r = match host {{ {tier} }}; if r as u32 > t as u32 {{ t = r; }} }}\n");
        } else {
            w!(held, "if self.{rows}.contains_key(&u64::from(node)) {{ let r = match host {{ {tier} }}; if r as u32 > t as u32 {{ t = r; }} }}\n");
        }
        w!(named, "n.extend(self.{rows}.iter().map(|r| r.node));\nn.extend(self.removals.iter().filter(|x| x.table == Table::{name} as u32).map(|x| x.key as u32));\n");
        w!(uikit, "if has(.{low}) && t.rawValue < SceneTier.{up}.rawValue {{ t = .{up} }}\n");
        w!(scope, "{rows}.map {{ $0.node }} + removals.filter {{ $0.table == SceneTable.{low}.rawValue }}.map {{ UInt32(truncatingIfNeeded: $0.key) }} + ");
    }
    w!(rust, "impl Sides {{\n/// The node's tier on `host`: `own`, raised by the node's rows.\npub fn tier(&self, node: u32, host: Host, own: Tier) -> Tier {{\nlet mut t = own;\n{held}t\n}}\n}}\n\
        impl Revision {{\n/// The nodes whose rows this revision upserts or removes in a table that raises a tier.\npub fn raising(&self) -> Vec<u32> {{\nlet mut n = vec![];\n{named}n\n}}\n}}\n");
    w!(swift, "extension ExactSceneNode {{\n    /// The node's UIKit tier, given whether it holds a row in a table: its kind's, raised by its rows.\n    func tier(_ has: (SceneTable) -> Bool) -> SceneTier {{\n        var t = tier\n{uikit}        return t\n    }}\n}}\n\
        extension SceneRevision {{\n    /// The nodes whose tier this revision can change without their records.\n    var raising: [UInt32] {{ {scope}[] }}\n}}\n");
}

/// The side tables' generic access.
fn side(t: &Value) -> String {
    let (name, plural, key) = (s(t), s(&t["rows"]), s(&list(&t["key"])[0]));
    let mut strs = list(&t["fields"]).iter().filter(|f| f[1] == "str").map(|f| s(&f[0]));
    let text = strs.next();
    assert!(strs.next().is_none(), "{name}: a side table holds at most one string");
    let range = text.map(|f| format!("(self.{f}_offset, self.{f}_count)"));
    let (get, set) = range
        .map_or(("(0, 0)".into(), "let _ = at;".into()), |r| (r.clone(), format!("{r} = at;")));
    let validation = list(&t["fields"]).iter().filter(|f| f[2].is_array()).map(|f| {
        let (field, low, high) = (s(&f[0]), &f[2][0], &f[2][1]);
        format!("if !({low}..={high}).contains(&self.{field}) {{ return Err(\"{name}.{field} outside {low}..={high}; publish a valid value\".into()); }}\n")
    }).collect::<String>();
    format!(
        "impl Side for {name} {{\nconst TABLE: Table = Table::{name};\nconst BY_NODE: bool = {};\n\
         #[allow(clippy::unnecessary_cast)]\nfn key(&self) -> u64 {{ self.{key} as u64 }}\nfn text(&self) -> (u32, u32) {{ {get} }}\n\
         fn set_text(&mut self, at: (u32, u32)) {{ {set} }}\n\
         fn rows(r: &Revision) -> &Vec<Self> {{ &r.{plural} }}\nfn rows_mut(r: &mut Revision) -> &mut Vec<Self> {{ &mut r.{plural} }}\n\
         fn of(s: &Sides) -> &Rows<Self> {{ &s.{plural} }}\nfn of_mut(s: &mut Sides) -> &mut Rows<Self> {{ &mut s.{plural} }}\n\
         fn validate(&self) -> Result<(), String> {{ {validation}Ok(()) }}\n}}",
        key == "node"
    )
}

/// The revision: one array per table, then each arena, each read by one rule and named by
/// its field; and the side tables' rows.
struct RevisionArray<'a> {
    id: usize,
    field: &'a str,
    rust: &'a str,
    swift: String,
    doc: String,
    sparse: bool,
}

fn revision_arrays(table: &Value) -> Vec<RevisionArray<'_>> {
    let tables = list(&table["tables"]);
    let c = |t: &Value| format!("ExactScene{}", s(t));
    let by_table = tables.iter().map(|t| {
        (s(&t["rows"]), s(t), c(t), format!("{} rows.", s(t)), t["sparse_extension"] == true)
    });
    let arenas = list(&table["arenas"]).iter().map(|a| {
        (s(a), s(&a["rust"]), s(&a["swift"]).into(), s(&a["doc"]).into(), a["sparse"] == true)
    });
    // Each array keeps its number in every catalogue and in each reader generated from one:
    // the tables, the arenas, then a sparse table only some catalogues carry (its number held
    // in the others), then a sparse arena, added last.
    let (extensions, by_table): (Vec<_>, Vec<_>) = by_table.partition(|a| a.4);
    let (sparse, arenas): (Vec<_>, Vec<_>) = arenas.partition(|a| a.4);
    let held = table["reserved_arrays"].as_u64().unwrap_or(0) as usize;
    let before = by_table.len() + arenas.len() + extensions.len();
    by_table
        .into_iter()
        .chain(arenas)
        .chain(extensions)
        .chain(sparse)
        .enumerate()
        .map(|(i, (field, rust, swift, doc, sparse))| RevisionArray {
            id: if i < before { i } else { i + held },
            field,
            rust,
            swift,
            doc,
            sparse,
        })
        .collect()
}

fn revision(table: &Value, rust: &mut String, swift: &mut String) {
    let sides = list(&table["tables"]).iter().filter(|t| s(t) != "Node").collect::<Vec<_>>();
    let extended = sides.iter().any(|t| t["sparse_extension"] == true);
    let arrays = revision_arrays(table);
    let names = arrays.iter().map(|a| (a.id, camel(a.field))).collect::<Vec<_>>();
    let numbered = names.iter().map(|(id, name)| (*id, name.as_str())).collect::<Vec<_>>();
    enumeration_numbered(rust, swift, "Array", &numbered, None);
    let fields = lines(&arrays, |RevisionArray { field: f, rust: ty, doc, sparse, .. }| {
        let serde = if *sparse {
            "#[serde(default, skip_serializing_if = \"Vec::is_empty\")]\n"
        } else {
            ""
        };
        format!("/// {doc}\n{serde}pub {f}: Vec<{ty}>,")
    });
    let at = lines(&arrays, |a| {
        format!(
            "Array::{} => (self.{f}.as_ptr().cast(), self.{f}.len()),",
            camel(a.field),
            f = a.field
        )
    });
    let size = lines(&arrays, |a| format!("+ self.{}.len() * size_of::<{}>()", a.field, a.rust));
    let rows = lines(&sides, |t| format!("pub {}: Rows<{}>,", s(&t["rows"]), s(t)));
    let clone_rows = lines(&sides, |t| {
        let field = s(&t["rows"]);
        format!("{field}: self.{field}.clone(),")
    });
    let each = lines(&sides, |t| format!("v.side::<{}>();", s(t)));
    let derive =
        "#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]";
    let strict = if extended { "" } else { "#[serde(deny_unknown_fields)]" };
    w!(
        rust,
        "/// One revision: a whole snapshot, or a change against the revision `header.base` names.\n\
         /// Rust retains these arrays until the consumer releases the entire revision.\n\
         {derive}{strict}\npub struct Revision {{\npub header: Header,\n{fields}}}\n\
         impl Revision {{\n/// An array's elements for a C reader: their address and count.\n\
         pub fn array(&self, array: Array) -> (*const u8, usize) {{ match array {{\n{at}}} }}\n\
         /// The bytes a consumer reads: the header and every array.\n\
         pub fn size(&self) -> usize {{ use core::mem::size_of;\nsize_of::<Header>()\n{size}}}\n}}\n\
         /// Each side table's rows by key, with the string each carries.\n\
         #[cfg_attr(not(test), derive(Clone))]\n\
         #[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]\n\
         pub struct Sides {{\n{rows}}}\n\
         #[cfg(test)] impl Clone for Sides {{\nfn clone(&self) -> Self {{\n\
         crate::apply_work::count_clone(self);\nself.clone_rows()\n}}\n}}\n\
         #[cfg(test)] impl Sides {{\npub(crate) fn clone_rows(&self) -> Self {{\nSelf {{\n{clone_rows}}}\n}}\n}}\n\
         /// Visit every side table.\npub fn each_side<V: Visit>(v: &mut V) {{\n{each}}}\n{}",
        lines(&sides, |t| side(t))
    );
    let presented = sides
        .iter()
        .filter(|t| t["presented"] == true)
        .map(|t| format!("{}.map {{ $0.node }} + ", s(&t["rows"])))
        .collect::<String>();
    w!(swift, "extension SceneRevision {{ var presented: [UInt32] {{ {presented}[] }} }}\n");
    let typed = lines(&arrays, |a| {
        format!(
            "var {}: UnsafeBufferPointer<{}> {{ rows(.{}) }}",
            a.field,
            a.swift,
            a.field.replace('_', "")
        )
    });
    w!(
        swift,
        "protocol SceneRevision {{\n    func rows(_ array: SceneArray, _ count: inout Int) -> UnsafeRawPointer?\n}}\n\
         extension SceneRevision {{\n    private func rows<T>(_ array: SceneArray) -> UnsafeBufferPointer<T> {{\n        var n = 0\n        \
         return UnsafeBufferPointer(start: rows(array, &n)?.assumingMemoryBound(to: T.self), count: n)\n    }}\n{typed}}}\n"
    );
}

fn colour_roles(table: &Value, kernel: &Value, rust: &mut String) {
    let row = list(&table["tables"]).iter().find(|t| t["name"] == "ColourRoles").unwrap();
    let fields = || list(&row["fields"]).iter().filter(|f| f[1] == "ColourRole");
    let roles = ["none".into()]
        .into_iter()
        .chain(list(&kernel["colors"]).iter().map(|role| role[0].clone()))
        .collect::<Vec<Value>>();
    enumeration_with_default(rust, &mut String::new(), "ColourRole", &roles, Some("none"));
    let roles = lines(fields(), |f| format!("({:?}, self.{}),", s(&f[2]), s(&f[0])));
    w!(rust, "impl ColourRoles {{\n\
        /// The authored property and its role, in field order.\n\
        pub fn roles(&self) -> impl Iterator<Item = (&'static str, ColourRole)> {{\n\
        [{roles}].into_iter().filter(|&(_, role)| role != ColourRole::None)\n}}\n\
        #[cold]\npub fn refusal(&self, reader: &str) -> Option<String> {{\n\
        let (property, role) = self.roles().next()?;\n\
        let name = role.name();\n\
        let prefix = if name.starts_with(|c: char| c.is_ascii_lowercase()) {{ \"-exact-\" }} else {{ \"\" }};\n\
        Some(format!(\"{{reader}} does not present platform colour role `{{prefix}}{{name}}` for {{property}} (node {{}}); select a reader for that role\", self.node))\n}}\n}}\n");
}

/// The accessibility state an `Authored` row carries, read from the kernel's
/// props by the publisher an app's registry selects; and the UIKit presentation of the roles
/// and states the accessibility source presents, compiled only into an app that uses one.
fn access(table: &Value, rust: &mut String) -> String {
    let states = list(&table["states"]);
    let bits = lines(states.iter().enumerate(), |(i, st)| {
        format!("pub const {}: u32 = 1 << {i};", s(st).to_uppercase())
    });
    let prop = |name: &str| format!("exact_kernel::PropId::{}", camel_lower(name));
    let read = lines(states.iter().filter(|st| st["prop"].is_string()), |st| {
        let id = prop(s(&st["prop"]));
        let set = format!("s |= state::{};", s(st).to_uppercase());
        match st["word"].as_str() {
            Some(word) => format!("if props.str({id}) == Some({word:?}) {{ {set} }}"),
            None => format!("if props.bool({id}) == Some(true) {{ {set} }}"),
        }
    });
    w!(
        rust,
        "/// Accessibility state an `Authored` row carries, one bit each.\npub mod state {{\n{bits}}}\n\
         /// The state bits a node's props author.\n#[cfg(all(feature = \"kernel\", not(exact_core_no_std)))]\npub fn authored_state(props: &exact_kernel::PropList) -> u32 {{\nlet mut s = 0;\n{read}s\n}}\n"
    );
    let mut swift = String::from("// Generated from scene/tables/scene.json.\nimport UIKit\n");
    let bits = lines(states.iter().enumerate(), |(i, st)| {
        format!("    static let {}: UInt32 = 1 << {i}", s(st))
    });
    w!(swift, "enum SceneState {{\n{bits}}}\n");
    let traits = |v: &Value| {
        let t = v.as_array().map_or(vec![], |t| t.iter().map(|t| format!(".{}", s(t))).collect());
        format!("[{}]", t.join(", "))
    };
    let roles = list(&table["roles"]);
    let mapped = roles.iter().filter(|r| r["uikit"]["feature"] == "accessibility");
    let access = lines(mapped, |r| {
        let u = &r["uikit"];
        let flag = |k: &str| u[k].as_bool().unwrap_or(false);
        let mapping = format!(
            "        case .{}: return SceneAccess(element: {}, traits: {}, container: .{}, named: {}, modal: {}, percent: {})",
            swift_case(s(r)),
            flag("element"),
            traits(&u["traits"]),
            u["container"].as_str().unwrap_or("none"),
            flag("named"),
            flag("modal"),
            u["value"] == "percent"
        );
        if let Some(flag) = u["swift_flag"].as_str() {
            format!("#if {flag}\n{mapping}\n#endif")
        } else {
            mapping
        }
    });
    let control =
        roles.iter().filter(|r| r["control"] == true).map(|r| format!(".{}", swift_case(s(r))));
    let control = control.collect::<Vec<_>>().join(", ");
    let selected = states
        .iter()
        .filter(|st| st["uikit"] == "selected")
        .map(|st| format!("SceneState.{}", s(st)));
    let selected = selected.collect::<Vec<_>>().join(" | ");
    w!(
        swift,
        "/// A role's UIKit presentation: an element with traits, or a container that is no element.\n\
         struct SceneAccess {{ let element: Bool; let traits: UIAccessibilityTraits; let container: UIAccessibilityContainerType; let named: Bool; let modal: Bool; let percent: Bool }}\n\
         extension SceneRole {{\n    /// The accessibility source's presentation, or nil for a role the core applier presents.\n    var access: SceneAccess? {{\n        switch self {{\n{access}        default: return nil\n        }}\n    }}\n    \
         /// A role a person operates: its content names it and is not read apart.\n    var control: Bool {{ [{control}].contains(self) }}\n}}\n\
         /// The traits a node's state adds to its role's.\nfunc stateTraits(_ state: UInt32) -> UIAccessibilityTraits {{ state & ({selected}) != 0 ? .selected : [] }}\n"
    );
    swift
}

/// A kernel prop's name as its `PropId` variant (`accessibilitySelected` is `AccessibilitySelected`).
fn camel_lower(name: &str) -> String {
    let mut c = name.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

mod codegen_exgl;
mod codegen_kotlin;
mod codegen_layout;
mod image_body;
mod native_build;
mod vector_build;
fn main() {
    if env::var("CARGO_PKG_NAME").as_deref() == Ok("exact-scene-focus") {
        return focus_extension();
    }
    println!("cargo:rustc-check-cfg=cfg(exact_apple_canvas)");
    println!("cargo:rustc-check-cfg=cfg(exact_canvas_images)");
    println!("cargo:rustc-check-cfg=cfg(exact_canvas_measure)");
    for cfg in [
        "typography",
        "native",
        "scene_admission",
        "scene_colours",
        "vectors",
        "vector_images",
        "sdui",
        "tier2_text",
    ] {
        println!("cargo:rustc-check-cfg=cfg(exact_{cfg})");
    }
    let images = env!("CARGO_PKG_NAME") == "exact-scene-images";
    println!("cargo:rustc-check-cfg=cfg(exact_scene_images)");
    if scene_colours() {
        println!("cargo:rustc-cfg=exact_scene_colours");
        if images || env::var_os("CARGO_CFG_EXACT_CANVAS_IMAGES").is_some() {
            println!("cargo:rustc-cfg=exact_scene_images");
        }
    }
    let prefix = if images { "../" } else { "" };
    for path in [
        "codegen_exgl.rs",
        "codegen_kotlin.rs",
        "codegen_layout.rs",
        "image_body.rs",
        "native_build.rs",
        "vector_build.rs",
        "src/revision.rs",
        "src/paint.rs",
        "tables/exgl.json",
        "tables/scene.json",
        "../kernel/tables/schema.json",
    ] {
        println!("cargo:rerun-if-changed={prefix}{path}");
    }
    if images {
        env::set_current_dir("..").unwrap();
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let exgl_table = read_table("tables/exgl.json");
    let (exgl_rust, exgl_swift, exgl_kotlin) = codegen_exgl::generate(&exgl_table);
    fs::write(out.join("exgl.rs"), exgl_rust).unwrap();
    fs::write(out.join("ExglWire.swift"), exgl_swift).unwrap();
    fs::write(out.join("ExglWire.kt"), exgl_kotlin).unwrap();
    fs::copy("src/revision.rs", out.join("body-images.rs")).unwrap();
    let paint = image_body::paint(&fs::read_to_string("src/paint.rs").unwrap())
        .expect("image colour projection");
    fs::write(out.join("paint-images.rs"), paint).unwrap();
    let mut table = read_table("tables/scene.json");
    table["uikit_styles"]["native"] = Value::Array(
        table["native_style_groups"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .map(Value::String)
            .collect(),
    );
    let mut vectors_base = table.clone();
    omit(&mut vectors_base, &["tables"], "tier2_text");
    for (flavor, suffix) in [
        (0, "-images-vectors"),
        (1, "-images-vectors-typography"),
        (2, "-images-vectors-native"),
        (3, "-images-vectors-admission"),
    ] {
        generate(&vector_build::headers(&vectors_base, flavor), suffix);
    }
    if env::var_os("CARGO_FEATURE_NATIVE_HEADERS").is_some() {
        generate_tier2_headers(&table);
    }
    let runtime = Runtime::from_cargo();
    table = runtime.vectors(&table);
    if !runtime.tier2_text {
        omit(&mut table, &["tables"], "tier2_text");
    }
    for catalogue in ["native", "admission"] {
        let mut native = with_typography(&table, catalogue);
        if catalogue == "native" {
            omit(&mut native, &["tables"], "admission");
        }
        generate_pair(native, &format!("-{catalogue}"));
    }
    runtime.filter(&mut table);
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        && env::var_os("CARGO_CFG_EXACT_SDUI").is_none()
    {
        omit(&mut table, &["tables"], "sdui");
    }
    if !runtime.native && env::var_os("CARGO_FEATURE_NATIVE_HEADERS").is_none() {
        table["uikit_styles"]["native"] = Value::Array(vec![]);
    }
    if !images && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        let selected = runtime.reader_table(table.clone());
        let kernel = read_table("../kernel/tables/schema.json");
        let (kotlin, rust) = codegen_kotlin::generate(&selected, &kernel);
        fs::write(out.join("SceneGenerated.kt"), kotlin).unwrap();
        fs::write(out.join("scene-android.rs"), rust).unwrap();
    }
    generate_pair(with_typography(&table, "typography"), "-typography");
    generate(&table, "-images");
    omit_images(&mut table);
    table["version"] = table["core_version"].clone();
    generate(&table, "");
}

pub(crate) fn read_table(path: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

pub(crate) struct Runtime {
    pub admission: bool,
    pub native: bool,
    pub typography: bool,
    pub images: bool,
    pub vectors: bool,
    pub tier2_text: bool,
}

impl Runtime {
    fn from_cargo() -> Self {
        let selected = |name: &str| env::var_os(format!("CARGO_CFG_EXACT_{name}")).is_some();
        Self {
            admission: selected("SCENE_ADMISSION"),
            native: selected("NATIVE"),
            typography: selected("TYPOGRAPHY"),
            images: selected("CANVAS_IMAGES"),
            vectors: selected("VECTORS"),
            tier2_text: selected("TIER2_TEXT"),
        }
    }

    fn vectors(&self, table: &Value) -> Value {
        let flavor = if self.admission {
            3
        } else if self.native {
            2
        } else {
            u64::from(self.typography)
        };
        vector_build::select(table, self.vectors, flavor)
    }

    fn filter(&self, table: &mut Value) {
        if !self.tier2_text {
            omit(table, &["tables"], "tier2_text");
        }
        if !self.admission {
            omit(table, &["tables"], "admission");
        }
        if self.native {
            let version = if self.admission { "admission_version" } else { "native_version" };
            table["typography_version"] = table[version].clone();
        } else {
            omit(table, &["tables", "records"], "native");
        }
    }

    fn reader_table(&self, mut table: Value) -> Value {
        if self.typography || self.images {
            table = with_typography(&table, "typography");
        } else {
            table["version"] = table["core_version"].clone();
        }
        if !self.images {
            omit_images(&mut table);
        }
        table
    }
}

#[cfg(test)]
pub(crate) fn selected_android(source: Value, runtime: &Runtime) -> Value {
    let mut selected = runtime.vectors(&source);
    runtime.filter(&mut selected);
    runtime.reader_table(selected)
}

#[cfg(test)]
pub(crate) fn android_reader_from_source(source: Value, runtime: &Runtime) -> (String, String) {
    codegen_kotlin::generate(
        &selected_android(source, runtime),
        &read_table("../kernel/tables/schema.json"),
    )
}

fn focus_wire(layout: &codegen_layout::Layout<'_>) -> (String, String, usize) {
    let name = layout.name;
    let (mut decode, mut encode, mut bytes) = (String::new(), String::new(), 0);
    for field in &layout.fields {
        let (field, ty, offset) = (&field.name, field.ty, field.offset);
        let width = match ty {
            "u32" => 4,
            "u64" | "i64" => 8,
            _ => panic!("{name}.{field} has no focus wire width"),
        };
        assert_eq!(
            bytes, offset,
            "{name}.{field}: focus wire offset differs from the record layout"
        );
        let end = bytes + width;
        w!(decode, "{field}: {ty}::from_le_bytes(head[{bytes}..{end}].try_into().ok()?),");
        w!(encode, "out.extend_from_slice(&self.{field}.to_le_bytes());");
        bytes = end;
    }
    assert_eq!(bytes, layout.size, "{name}: focus wire length differs from the record stride");
    (decode, encode, bytes)
}

#[cfg(test)]
pub(crate) fn assert_focus_layout(focus: &Value) {
    for layout in codegen_layout::records(list(&focus["records"]), false) {
        focus_wire(&layout);
    }
}

fn focus_extension() {
    println!("cargo:rustc-check-cfg=cfg(exact_native)");
    let path = "../tables/scene.json";
    println!("cargo:rerun-if-changed={path}");
    let table: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    println!("cargo:rerun-if-changed=../codegen_layout.rs");
    let focus = &table["focus_extension"];
    let tag = &focus["tag"];
    let mut rust = format!("pub const TAG: u32 = {tag};\n");
    let mut c = format!("#pragma once\n#include <stdint.h>\n#define EXACT_SCENE_FOCUS_TAG {tag}\n");
    for (name, value) in focus["kinds"].as_object().unwrap() {
        let name = name.to_uppercase();
        w!(rust, "pub const {name}: u32 = {value};\n");
        w!(c, "#define EXACT_SCENE_FOCUS_{name} {value}\n");
    }
    let policy =
        list(&focus["policy"]).iter().map(s).enumerate().map(|(index, name)| (name, index + 8));
    let node_flags = focus["node_flags"].as_object().unwrap().iter().map(|(name, bit)| {
        let bit = bit.as_u64().unwrap() as usize;
        assert!(bit >= list(&table["flags"]).len(), "focus flag {name} overlaps core flags");
        (name.as_str(), bit)
    });
    let mut bits = |group, flags: Vec<(&str, usize)>| {
        let distinct: std::collections::BTreeSet<_> = flags.iter().map(|&(_, bit)| bit).collect();
        assert!(flags.len() == distinct.len(), "{group} repeats a bit");
        w!(rust, "pub mod {group} {{\n");
        for (name, bit) in flags {
            assert!(bit < 32, "{group}.{name} exceeds its u32 field");
            let (name, value) = (name.to_uppercase(), 1u32 << bit);
            w!(rust, "pub const {name}: u32 = {value};\n");
            w!(c, "#define EXACT_SCENE_FOCUS_{name} {value}u\n");
        }
        w!(rust, "}}\n");
    };
    bits("policy", policy.collect());
    bits("node_flags", node_flags.collect());
    let layouts = codegen_layout::records(list(&focus["records"]), false);
    for (row, layout) in list(&focus["records"]).iter().zip(layouts) {
        let (name, fields) = (s(row), list(&row["fields"]));
        record(&mut rust, &mut c, name, fields, &[]);
        layout.rust(&mut rust);
        let (decode, encode, bytes) = focus_wire(&layout);
        w!(
            rust,
            "impl {name} {{\npub const BYTES: usize = {bytes};\n\
            pub fn read(input: &mut &[u8]) -> Option<Self> {{\n\
            let (head, tail) = input.split_at_checked(Self::BYTES)?;\n\
            *input = tail;\nSome(Self {{ {decode} }})\n}}\n\
            pub fn write(self, out: &mut Vec<u8>) {{ {encode} }}\n}}\n"
        );
    }
    codegen_layout::rust_catalogue(
        &mut rust,
        "FOCUS_RECORD_LAYOUTS",
        "exact_scene",
        list(&focus["records"]),
        false,
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("scene-focus.rs"), rust).unwrap();
    fs::write(out.join("SceneFocus.h"), c).unwrap();
}

fn generate_tier2_headers(source: &Value) {
    let base = vector_build::select(source, false, 0);
    for catalogue in ["native", "admission"] {
        let mut t = with_typography(&base, catalogue);
        if catalogue == "native" {
            omit(&mut t, &["tables"], "admission");
        }
        generate_pair(t, &format!("-{catalogue}-tier2"));
    }
    let mut non_native = base;
    omit(&mut non_native, &["tables"], "admission");
    omit(&mut non_native, &["tables", "records"], "native");
    generate_pair(with_typography(&non_native, "typography"), "-typography-tier2");
    non_native["version"] = non_native["core_version"].clone();
    generate_pair(non_native, "-tier2");
    for (flavor, suffix) in [
        (0, "-images-vectors-tier2"),
        (1, "-images-vectors-typography-tier2"),
        (2, "-images-vectors-native-tier2"),
        (3, "-images-vectors-admission-tier2"),
    ] {
        generate(&vector_build::headers(source, flavor), suffix);
    }
}

fn generate_pair(mut table: Value, suffix: &str) {
    generate(&table, &format!("-images{suffix}"));
    omit_images(&mut table);
    generate(&table, suffix);
}

fn omit_images(table: &mut Value) {
    omit(table, &["roles", "kinds", "tables", "records", "observations"], "images");
}

fn omit(table: &mut Value, keys: &[&str], feature: &str) {
    for key in keys {
        table[key].as_array_mut().unwrap().retain(|r| r["feature"] != feature);
    }
}

fn with_typography(table: &Value, version: &str) -> Value {
    let mut out = table.clone();
    out["version"] = table[format!("{version}_version")].clone();
    add_typography(&mut out);
    out
}
fn add_typography(table: &mut Value) {
    for row in table["tables"].as_array_mut().unwrap() {
        if let Some(fields) = row["typography_fields"].as_array().cloned() {
            row["fields"].as_array_mut().unwrap().extend(fields);
        }
    }
}
fn scene_colours() -> bool {
    env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS") != "ios"
}
fn generate(table: &Value, suffix: &str) {
    let mut literal = table.clone();
    let tables = literal["tables"].as_array_mut().unwrap();
    let all = tables.len();
    tables.retain(|r| r["sparse_extension"] != true);
    literal["reserved_arrays"] = (all - tables.len()).into();
    generate_catalogue(&literal, suffix, false);
    if scene_colours() {
        generate_catalogue(table, suffix, true);
    }
}
fn generate_catalogue(table: &Value, suffix: &str, colours: bool) {
    let version = &table["version"];
    let mut rust = format!("pub const SCHEMA: u32 = {version};\n");
    let mut c = String::from("#pragma once\n#include <stdint.h>\n");
    let mut swift = format!(
        "// Generated from scene/tables/scene.json.\nimport CoreGraphics\nimport Foundation\nlet sceneSchema: UInt32 = {version}\n"
    );
    let records = [("Tier", "tiers"), ("Role", "roles"), ("Presentation", "presentations")];
    let tables = [("Host", "hosts"), ("Kind", "kinds"), ("Table", "tables"), ("Phase", "phases")];
    for (name, key) in records.into_iter().chain(tables).chain([("Observed", "observations")]) {
        enumeration(&mut rust, &mut swift, name, list(&table[key]));
    }
    let kernel: Value =
        serde_json::from_str(&fs::read_to_string("../kernel/tables/schema.json").unwrap()).unwrap();
    if colours {
        colour_roles(table, &kernel, &mut rust);
    }
    let paragraphs = list(&table["tables"]).iter().any(|row| {
        row["name"] == "TextStyle" && list(&row["fields"]).iter().any(|field| field[0] == "clamp")
    });
    let paragraph_enums: &[&str] =
        if paragraphs { &["WhiteSpace", "TextOverflow", "FontVariantNumeric"] } else { &[] };
    for name in
        ["TextAlign", "FontStyle", "Direction"].into_iter().chain(paragraph_enums.iter().copied())
    {
        enumeration(
            &mut rust,
            &mut swift,
            &format!("Kernel{name}"),
            list(&kernel["enums"][name]["values"]),
        );
    }
    if paragraphs {
        let values = list(&kernel["enums"]["TextDecorationLine"]["values"]);
        let bit =
            |name: &str| values.iter().position(|v| v == name).expect("decoration enum") as u32;
        assert_eq!(bit("underline line-through"), bit("underline") | bit("line-through"));
        let mut cases = String::new();
        for (index, value) in values.iter().enumerate() {
            let attributes = ["underlineStyle", "strikethroughStyle"]
                .map(|key| {
                    let on = list(&table["uikit_decoration"][s(value)]).iter().any(|v| v == key);
                    format!(".{key}: {}", if on { "NSUnderlineStyle.single.rawValue" } else { "0" })
                })
                .join(", ");
            w!(cases, "case {index}: return [{attributes}]\n");
        }
        w!(swift, "#if canImport(UIKit)\nfunc textDecoration(_ raw: UInt32) -> [NSAttributedString.Key: Any] {{ switch raw {{ {cases}default: preconditionFailure(\"unknown text decoration; extend the scene table\") }} }}\n#endif\n");
    }
    let styles = list(&kernel["styles"])
        .iter()
        .map(|s| format!("static let {}: UInt32 = {}\n", s["field"].as_str().unwrap(), s["bit"]))
        .collect::<String>();
    w!(swift, "enum SceneStyle {{\n{styles}}}\n");
    let align = table["uikit_alignment"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| format!("case .{k}: return .{}\n", s(v)))
        .collect::<String>();
    w!(swift, "#if canImport(UIKit)\nfunc textAlignment(_ raw: UInt32) -> NSTextAlignment {{ switch SceneKernelTextAlign(rawValue:raw)! {{ {align}case .end: preconditionFailure(\"unresolved text-align end; resolve its direction in the scene\") }} }}\n#endif\n");
    w!(
        rust,
        "pub const UIKIT_HEADING_PROPERTY: u32 = {};\n",
        list(&kernel["props"]).iter().find(|p| p["name"] == "accessibilityHeadingLevel").unwrap()
            ["id"]
    );
    if list(&table["tables"]).iter().any(|r| r["feature"] == "native") {
        native_build::generate(table, &mut rust, &mut swift);
    }
    let mut disposition = String::new();
    for style in list(&kernel["styles"]) {
        let (id, name) = (&style["bit"], s(&style["field"]));
        let rules = &table["uikit_styles"];
        let has = |key| list(&rules[key]).iter().any(|v| s(v) == name);
        let carried = has("carried")
            || has("native")
            || (suffix.starts_with("-images") && has("images"))
            || name.starts_with("border_")
            || (style["layout"] == true && style["text"] != true);
        w!(
            disposition,
            "{id} => ({name:?}, {}, {}, {}),\n",
            carried,
            has("heading"),
            has("styled")
        );
    }
    w!(rust, "/// UIKit's declared disposition: name, carried, heading-only, styled link.\npub fn uikit_style(id:u32) -> Option<(&'static str,bool,bool,bool)> {{ Some(match id {{\n{disposition}_ => return None }}) }}\n");
    let flags: Vec<(usize, &str)> = list(&table["flags"]).iter().map(s).enumerate().collect();
    let bits = lines(&flags, |(i, f)| format!("pub const {}: u32 = 1 << {i};", f.to_uppercase()));
    w!(rust, "/// Node flags, one bit each.\npub mod flag {{\n{bits}}}\n");
    let bits = lines(&flags, |(i, f)| format!("static let {f}: UInt32 = 1 << {i}"));
    w!(swift, "enum SceneFlag {{\n{bits}}}\n");
    kinds(table, &mut rust, &mut swift);
    let roles = list(&table["roles"]);
    let role = |r: &Value| camel(s(r));
    let name_from = |r: &Value| s(&r["name_from"]).to_string();
    let content = lines(roles, |r| format!("Self::{} => {},", role(r), name_from(r) == "content"));
    let takes = lines(roles, |r| format!("Self::{} => {},", role(r), name_from(r) != "prohibited"));
    let control = lines(roles, |r| format!("Self::{} => {},", role(r), r["control"] == true));
    let contains = lines(roles, |r| {
        let owned = r["contains"].as_array().map_or(&[][..], |c| c.as_slice()).iter();
        let owned = owned.map(|c| format!("Role::{}", camel(s(c)))).collect::<Vec<_>>().join(", ");
        format!("Self::{} => &[{owned}],", role(r))
    });
    let aliases = roles.iter().flat_map(|r| {
        let of = r["aliases"].as_array().map_or(&[][..], |a| a.as_slice()).iter();
        of.map(move |a| format!("({:?}, Role::{}), ", s(a), role(r)))
    });
    let aliases = aliases.collect::<String>();
    let hosts = list(&table["hosts"]);
    let presented = roles.iter().flat_map(|r| hosts.iter().map(move |h| (r, h)));
    let presented = lines(presented, |(r, h)| {
        let on = match s(&h["roles"]) {
            "every" => true,
            column => !r[column].is_null() && uikit_catalogue(table, r),
        };
        format!("(Self::{}, Host::{}) => {on},", role(r), camel(s(h)))
    });
    let from = |p: &Value| {
        list(&p["from"]).iter().map(|f| format!("{:?}", s(f))).collect::<Vec<_>>().join(" | ")
    };
    let kernel = lines(list(&table["presentations"]), |p| {
        format!("{} => Some(Self::{}),", from(p), camel(s(p)))
    });
    w!(
        rust,
        "impl Role {{\n/// Whether a node of this role is named by its text content when its author gave no label.\n\
         pub fn from_content(self) -> bool {{ match self {{\n{content}}} }}\n\
         /// Whether a node of this role takes an accessible name (WAI-ARIA 1.2 §5.2.8.6 lists those\n\
         /// that cannot be named).\n\
         pub fn takes_name(self) -> bool {{ match self {{\n{takes}}} }}\n\
         /// Whether a person operates a node of this role: a widget role (WAI-ARIA 1.2 §5.3.2).\n\
         pub fn control(self) -> bool {{ match self {{\n{control}}} }}\n\
         /// The roles a node of this role owns (WAI-ARIA 1.2's required owned elements).\n\
         pub fn contains(self) -> &'static [Role] {{ match self {{\n{contains}}} }}\n\
         /// Whether `host` presents a node of this role; one that does not refuses it by name.\n\
         pub fn presented(self, host: Host) -> bool {{ match (self, host) {{\n{presented}}} }}\n}}\n\
         /// Another spelling ARIA gives a role, and the role it names.\n\
         pub const ROLE_ALIASES: &[(&str, Role)] = &[{aliases}];\n\
         impl Presentation {{\n/// The presentation the kernel's spelling names.\n\
         pub fn from_kernel(name: &str) -> Option<Self> {{ match name {{\n{kernel}_ => None }} }}\n}}\n"
    );
    // A role UIKit does not present has no trait: the host refuses it before it is read.
    let trait_of = |r: &Value| {
        r["uikit"].as_str().filter(|t| !t.is_empty()).map_or("[]".into(), |t| format!(".{t}"))
    };
    let traits =
        lines(roles, |r| format!("        case .{}: return {}", swift_case(s(r)), trait_of(r)));
    w!(
        swift,
        "#if canImport(UIKit)\nimport UIKit\nextension SceneRole {{\n    var traits: UIAccessibilityTraits {{\n        \
         switch self {{\n{traits}        }}\n    }}\n}}\n#endif\n"
    );
    let native = list(&table["tables"]).iter().any(|r| r["feature"] == "native");
    let rows = || list(&table["records"]).iter().chain(list(&table["tables"]));
    let layouts = codegen_layout::records(rows(), native);
    let mut layout_code = String::new();
    for (r, layout) in rows().zip(layouts) {
        let extra = r["native_fields"].as_array().filter(|_| native);
        record(&mut rust, &mut c, s(r), list(&r["fields"]), extra.map_or(&[], Vec::as_slice));
        layout.rust(&mut layout_code);
        if let Some(flags) = r["order_flags"].as_object() {
            let name = s(r);
            let bit = flags["backGuarded"].as_u64().expect("Entry order flag");
            w!(
                rust,
                "impl {name} {{
    const BACK_GUARDED: u32 = 1 << {bit};
    pub fn back_guarded(&self) -> bool {{ self.order & Self::BACK_GUARDED != 0 }}
    pub fn stack_order(&self) -> u32 {{ self.order & !Self::BACK_GUARDED }}
    pub fn with_back_guarded(mut self, guarded: bool) -> Self {{
        self.order = self.stack_order() | (u32::from(guarded) << {bit});
        self
    }}
}}
"
            );
            w!(
                swift,
                "extension ExactScene{name} {{
    var backGuarded: Bool {{ order & (1 << {bit}) != 0 }}
    var stackOrder: UInt32 {{ order & ~(1 << {bit}) }}
}}
"
            );
            w!(
                c,
                "#define EXACT_SCENE_ENTRY_BACK_GUARDED ((uint32_t)1 << {bit})
"
            );
        }
    }
    let access = access(table, &mut rust);
    revision(table, &mut rust, &mut swift);
    raises(table, &mut rust, &mut swift);
    let styles = list(&table["paint_styles"])
        .iter()
        .map(|style| format!("($mask).has(exact_kernel::generated::StyleId::{})", s(style)));
    let styles = styles.collect::<Vec<_>>().join(" | ");
    w!(rust, "#[cfg(all(feature = \"kernel\", not(exact_core_no_std)))]\nmacro_rules! needs_paint_tables {{ ($mask:expr) => {{ {styles} }}; }}\n#[cfg(all(feature = \"kernel\", not(exact_core_no_std)))]\npub(crate) use needs_paint_tables;\n");
    swift.push_str(
        r#"func sceneString(_ arena: UnsafeBufferPointer<UInt8>, _ offset: UInt32, _ count: UInt32) -> String {
    String(decoding: UnsafeBufferPointer(rebasing: arena[Int(offset)..<Int(offset + count)]), as: UTF8.self)
}
extension ExactSceneNode {
    var tier: SceneTier { SceneKind(rawValue: kind)!.tier(flags) }
    var frame: CGRect { CGRect(x: Double(x), y: Double(y), width: Double(width), height: Double(height)) }
}
"#,
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let drawers = list(&table["kinds"])
        .iter()
        .filter(|row| row["uikit_drawer"] == true)
        .map(|row| format!("Kind::{}", s(row)))
        .collect::<Vec<_>>();
    let drawn = if drawers.is_empty() {
        "false".into()
    } else {
        format!("host == Host::Uikit && matches!(k, {})", drawers.join(" | "))
    };
    w!(
        rust,
        r#"
#[cfg(any(exact_apple_canvas, exact_apple_world, test))]
impl Revision {{
    /// Check a revision for a UIKit catalogue whose plan's canvases all have 2D drawers.
    pub fn presentable_with_canvas(&self, host: Host) -> Refusal {{
        let kinds = self.nodes.iter().map(|n| {{
            (Kind::of(n.kind).map(|k| {{
                let drawn = {drawn};
                (k.presented(host) || drawn, k.name())
            }}), n.node)
        }});
        let roles = self.roles.iter().map(|r| (Role::of(r.role).map(|v| (v.presented(host), v.name())), r.node));
        match kinds.chain(roles).find(|(r, _)| !matches!(r, Some((true, _)))) {{
            None => Ok(()),
            Some((r, node)) => Err(format!(
                "{{}} does not present {{}} (node {{node}}); see scene/tables/scene.json",
                host.name(), r.map_or("a value outside the scene's table", |r| r.1)
            )),
        }}
    }}
}}
"#
    );
    rust.push_str(&layout_code);
    codegen_layout::rust_catalogue(&mut rust, "RECORD_LAYOUTS", "crate", rows(), native);
    fs::write(out.join(format!("scene{suffix}.rs")), rust).unwrap();
    if !colours {
        fs::write(out.join(format!("Scene{suffix}.h")), c).unwrap();
        fs::write(out.join(format!("Scene{suffix}.swift")), swift).unwrap();
        fs::write(out.join(format!("SceneAccessibility{suffix}.swift")), access).unwrap();
    }
}
