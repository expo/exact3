//! `1186/unit-throughout`: where the layout crates hold or compute a float.
//!
//! A length is a `LayoutUnit`, `LayoutSum` or `LayoutPos`, and a float enters through a
//! named conversion with a stated rounding (LLP 1186 §1). The check lists every float
//! site of the solver crates by the item it is in and compares each item with
//! `layout/unit/floats.toml`, whose entries name the items a file may hold floats in.
//!
//! Two kinds of site are read from the sources: a float type inside a type definition
//! (`stored`) and one written anywhere else (`named`). The rest are read from the
//! compiler's typed tree of each body, in the release configuration a product builds,
//! so a float no token names is seen: a binding (`local`), an arithmetic operation, a
//! comparison, a cast to or from a float, a call that takes or returns one, a literal or
//! named constant, and a read or write of a float field. A type counts when it mentions
//! `f32` or `f64`. Code compiled only for tests is not read.
//!
//! The tests that run in the gate read this package alone; those that read the workspace
//! are ignored there and run hourly.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

/// The crates that lay out, as directory and compiled name. Every other crate under
/// `layout/` and `text/` is named in the table's `[outside]` with its reason.
const SOLVERS: [(&str, &str); 7] = [
    ("layout/unit", "exact-layout-unit"),
    ("layout/api", "exact-layout"),
    ("layout/block", "exact-layout-block"),
    ("layout/flex", "exact-layout-flex"),
    ("layout/grid", "exact-layout-grid"),
    ("layout/columns", "exact-layout-columns"),
    ("layout/shapes", "exact-layout-shapes"),
];
/// What a file's floats are: a named conversion between floats and units, a step of
/// distribution, the shaper's advances and font metrics, computed style, a host's
/// measurement, or the geometry of a curve.
const CLASSES: [&str; 6] = [
    "conversion",
    "distribution",
    "advance",
    "style",
    "host",
    "shape",
];
const TABLE: &str = include_str!("../floats.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Stored,
    Named,
    Local,
    Arithmetic,
    Comparison,
    Cast,
    Call,
    Constant,
    Field,
}
impl Kind {
    const ALL: [(Kind, &str); 9] = [
        (Kind::Stored, "stored"),
        (Kind::Named, "named"),
        (Kind::Local, "local"),
        (Kind::Arithmetic, "arithmetic"),
        (Kind::Comparison, "comparison"),
        (Kind::Cast, "cast"),
        (Kind::Call, "call"),
        (Kind::Constant, "constant"),
        (Kind::Field, "field"),
    ];
    fn name(self) -> &'static str {
        Kind::ALL.iter().find(|k| k.0 == self).unwrap().1
    }
    /// Read from the sources, not from the compiler.
    fn declared(self) -> bool {
        matches!(self, Kind::Stored | Kind::Named)
    }
}

/// A site: its file from the repository root, the item it is in, its kind and its line.
type Site = (String, String, Kind, usize);
/// The sites of one item by kind.
type Counts = BTreeMap<Kind, usize>;

fn spelled(counts: &Counts) -> String {
    let each: Vec<String> = counts
        .iter()
        .map(|(kind, n)| format!("{} {n}", kind.name()))
        .collect();
    each.join(", ")
}

/// The identifiers and number literals of `src`, each with its line, and one token a
/// punctuation byte. Comments, strings, characters and lifetimes yield nothing.
fn tokens(src: &str) -> Vec<(usize, &str)> {
    let b = src.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let (mut i, mut line, mut out) = (0, 1, vec![]);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() || !c.is_ascii() {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    line += usize::from(b[i] == b'\n');
                    i += 1;
                }
            }
        } else if let Some((open, hashes)) = string_start(&b[i..]) {
            i += open;
            while i < b.len() {
                line += usize::from(b[i] == b'\n');
                if hashes.is_none() && b[i] == b'\\' {
                    line += usize::from(b.get(i + 1) == Some(&b'\n'));
                    i += 2;
                } else if b[i] == b'"' && closes(&b[i + 1..], hashes.unwrap_or(0)) {
                    i += 1 + hashes.unwrap_or(0);
                    break;
                } else {
                    i += 1;
                }
            }
        } else if c == b'\'' {
            if b.get(i + 1) == Some(&b'\\') {
                // An escaped character: the escape's first byte, then to the quote.
                i += 3;
                while i < b.len() && b[i] != b'\'' {
                    i += 1;
                }
                i += 1;
            } else {
                let width = src[i + 1..].chars().next().map_or(1, char::len_utf8);
                if b.get(i + 1 + width) == Some(&b'\'') {
                    i += width + 2;
                } else {
                    // A lifetime or a label.
                    i += 1;
                    while i < b.len() && word(b[i]) {
                        i += 1;
                    }
                }
            }
        } else if c.is_ascii_digit() {
            let start = i;
            while i < b.len()
                && (word(b[i])
                    || (b[i] == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())))
            {
                i += 1;
            }
            out.push((line, &src[start..i]));
        } else if word(c) {
            let start = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            out.push((line, &src[start..i]));
        } else {
            out.push((line, &src[i..i + 1]));
            i += 1;
        }
    }
    out
}

/// A string literal's opening: its length, and the hashes of a raw one.
fn string_start(b: &[u8]) -> Option<(usize, Option<usize>)> {
    let prefix = b
        .iter()
        .take(2)
        .take_while(|c| matches!(c, b'b' | b'c' | b'r'))
        .count();
    let raw = b[..prefix].contains(&b'r');
    let hashes = if raw {
        b[prefix..].iter().take_while(|c| **c == b'#').count()
    } else {
        0
    };
    (b.get(prefix + hashes) == Some(&b'"')).then_some((prefix + hashes + 1, raw.then_some(hashes)))
}
fn closes(after_quote: &[u8], hashes: usize) -> bool {
    after_quote.len() >= hashes && after_quote[..hashes].iter().all(|c| *c == b'#')
}

/// Whether a token is a float wherever it stands: `f32`, `f64`, the `core::ffi` names
/// `c_float` and `c_double`, or a literal with either suffix.
fn is_float(token: &str) -> bool {
    let suffixed = token.ends_with("f32") || token.ends_with("f64");
    matches!(token, "f32" | "f64" | "c_float" | "c_double")
        || (suffixed && token.as_bytes()[0].is_ascii_digit() && !token.starts_with("0x"))
}

/// The names one crate's sources give a type that mentions a float, by a `type` alias
/// or by `as` in an import, to a fixed point. A generic type instantiated with a float
/// is such a type where an alias names it. A name is its crate's: another crate may
/// call another type the same.
fn float_names(sources: &[String]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    loop {
        let known = names.len();
        for src in sources {
            let t = tokens(src);
            for (i, (_, token)) in t.iter().enumerate() {
                if !matches!(*token, "type" | "use") {
                    continue;
                }
                let end = item_end(&t, i);
                let float = |j: usize| is_float(t[j].1) || names.contains(t[j].1);
                let from = (i..end).find(|j| t[*j].1 == "=");
                let aliased = *token == "type" && from.is_some_and(|f| (f..end).any(float));
                let renamed = (i + 2..end).filter(|j| t[*j - 1].1 == "as" && float(*j - 2));
                let mut found: Vec<String> = match *token {
                    "use" => renamed.map(|j| t[j].1.to_string()).collect(),
                    _ => vec![],
                };
                if aliased {
                    found.push(t[i + 1].1.to_string());
                }
                names.extend(found);
            }
        }
        if names.len() == known {
            return names;
        }
    }
}

/// The index after the item that begins at `start`: after its `;` outside every bracket,
/// or after the `}` that closes its first `{`.
fn item_end(t: &[(usize, &str)], start: usize) -> usize {
    let (mut braces, mut brackets) = (0usize, 0usize);
    for (i, (_, token)) in t.iter().enumerate().skip(start) {
        match *token {
            "(" | "[" => brackets += 1,
            ")" | "]" => brackets = brackets.saturating_sub(1),
            "{" => braces += 1,
            "}" if braces <= 1 => return i + braces,
            "}" => braces -= 1,
            ";" if braces == 0 && brackets == 0 => return i + 1,
            _ => {}
        }
    }
    t.len()
}

/// The float types one source file writes out, each with its line and the item it is
/// in, and the modules the file declares only for tests. A type definition is its own
/// item; any other float type belongs to the function, constant, alias, trait or `impl`
/// last introduced before it. A float is one `is_float` knows or one of the crate's
/// `names` where a type stands: not the variant of an enum that bears the name, in its
/// declaration or behind its type's path, and not an item declared under the name. An
/// import is not a site. A file that is itself only for tests declares nothing.
fn declared(src: &str, names: &BTreeSet<String>) -> (Vec<(usize, String, Kind)>, Vec<String>) {
    let t = tokens(src);
    let is = |i: usize, text: &str| t.get(i).is_some_and(|(_, token)| *token == text);
    let named = |i: usize| {
        t.get(i)
            .filter(|(_, token)| token.starts_with(|c: char| c.is_alphabetic() || c == '_'))
            .map(|(_, token)| token.to_string())
    };
    let (mut sites, mut test_modules) = (vec![], vec![]);
    let (mut i, mut type_end, mut depth) = (0, 0, 0usize);
    let (mut item, mut defined) = (String::new(), String::new());
    while i < t.len() {
        let (line, token) = t[i];
        let inner = is(i + 1, "!");
        let open = i + 1 + usize::from(inner);
        if token == "#" && is(open, "[") && is(open + 1, "cfg") {
            let close = (open..t.len())
                .find(|j| is(*j, "]"))
                .expect("an attribute closes");
            let has = |text: &str| (open..close).any(|j| is(j, text));
            if has("test") && !has("not") && !has("any") {
                if inner {
                    return (vec![], vec![]);
                }
                let end = item_end(&t, close + 1);
                if is(end - 1, ";") && is(end - 3, "mod") {
                    test_modules.push(t[end - 2].1.to_string());
                }
                i = end;
                continue;
            }
        }
        let defines = matches!(token, "struct" | "enum")
            || (token == "union" && (is(i + 2, "{") || is(i + 2, "<")));
        match token {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if defines {
            depth = 0;
            type_end = type_end.max(item_end(&t, i));
            defined = named(i + 1).unwrap_or_default();
            item = defined.clone();
        } else if token == "impl" {
            item = "impl".into();
        } else if matches!(token, "fn" | "type" | "trait" | "static")
            || (token == "const" && !(i > 0 && is(i - 1, "*")))
        {
            let name = named(i + 1 + usize::from(is(i + 1, "mut")));
            if let Some(name) = name.filter(|n| !matches!(n.as_str(), "fn" | "unsafe")) {
                item = name;
            }
        }
        if token == "use" {
            i = item_end(&t, i);
            continue;
        }
        let before = |back: usize| i.checked_sub(back).map_or("", |j| t[j].1);
        let variant = before(1) == ":"
            && before(2) == ":"
            && before(3).starts_with(|c: char| c.is_uppercase());
        let declares = matches!(
            before(1),
            "type" | "struct" | "enum" | "union" | "trait" | "fn" | "mod" | "const" | "static"
        );
        // Inside a type definition a type stands in parentheses or after `:`, `<`, `&`
        // or `->`; a variant's own name stands after `{` or `,`.
        let stands = i >= type_end || depth > 0 || matches!(before(1), ":" | "<" | "&" | ">");
        let named = names.contains(token) && !variant && !declares && stands;
        if is_float(token) || named {
            if i < type_end {
                sites.push((line, defined.clone(), Kind::Stored));
            } else {
                sites.push((line, item.clone(), Kind::Named));
            }
        }
        i += 1;
    }
    (sites, test_modules)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The declared float sites of every file under `dirs` that is not a module declared
/// only for tests.
fn declared_sites(root: &Path, dirs: &[String]) -> Vec<Site> {
    let mut files = vec![];
    for dir in dirs {
        rust_files(&root.join(dir), &mut files);
    }
    let (mut sites, mut test_only) = (vec![], BTreeSet::new());
    let sources: Vec<String> = files
        .iter()
        .map(|f| fs::read_to_string(f).unwrap())
        .collect();
    // A name is its crate's: the files of each directory are read with its own names.
    let crate_of = |file: &PathBuf| dirs.iter().position(|dir| file.starts_with(root.join(dir)));
    let names: Vec<BTreeSet<String>> = (0..dirs.len())
        .map(|dir| {
            let own = files.iter().zip(&sources);
            let own = own.filter(|(file, _)| crate_of(file) == Some(dir));
            float_names(&own.map(|(_, source)| source.clone()).collect::<Vec<_>>())
        })
        .collect();
    for (file, source) in files.iter().zip(&sources) {
        let (found, modules) = declared(source, &names[crate_of(file).unwrap()]);
        // A module of `a/b.rs` is `a/b/m.rs` or `a/b/m/`; of a crate or directory root,
        // beside it.
        let stem = file.file_stem().unwrap().to_str().unwrap();
        let mut home = file.parent().unwrap().to_path_buf();
        if !matches!(stem, "lib" | "main" | "mod") {
            home.push(stem);
        }
        for module in modules {
            test_only.insert(home.join(format!("{module}.rs")));
            test_only.insert(home.join(module));
        }
        sites.push((file.clone(), found));
    }
    let name = |file: &Path| {
        file.strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    };
    sites
        .into_iter()
        .filter(|(file, _)| !test_only.iter().any(|t| file.starts_with(t)))
        .flat_map(|(file, found)| {
            let file = name(&file);
            found
                .into_iter()
                .map(move |(line, item, kind)| (file.clone(), item, kind, line))
        })
        .collect()
}

fn mentions_float(ty: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    ["f32", "f64"].iter().any(|float| {
        ty.match_indices(float)
            .any(|(at, _)| !ty[..at].ends_with(word) && !ty[at + 3..].starts_with(word))
    })
}

/// One expression of a body in the compiler's typed tree.
#[derive(Default)]
struct Expr {
    kind: String,
    op: String,
    float: bool,
    /// The left operand, the cast's source, and a call's arguments.
    operands: Vec<usize>,
    at: Option<(String, usize)>,
}

/// The float sites of the bodies in the compiler's flat typed tree
/// (`-Zunpretty=thir-flat`). A body opens at `DefId(.. ~ crate::path):` and is named by
/// the last named segment of its path, so a closure's sites are its function's. An
/// expression is an element of `exprs`, with its `kind`, `ty` and `span` one level in;
/// a binding is a pattern of kind `Binding` anywhere in the body.
fn typed_sites(dump: impl Iterator<Item = String>) -> Vec<Site> {
    let mut sites = vec![];
    let (mut item, mut exprs, mut locals) = (String::new(), Vec::<Expr>::new(), vec![]);
    let (mut in_exprs, mut in_args) = (false, false);
    // The span last printed at each depth, and the depth of a binding's type.
    let mut spans: BTreeMap<usize, (String, usize)> = BTreeMap::new();
    let mut binding = None;
    let place = |span: &str| {
        let mut parts = span.split(':');
        let file = parts.next()?.to_string();
        Some((file, parts.next()?.parse().ok()?))
    };
    let index = |text: &str| {
        text.trim_matches(|c| c == 'e' || c == ',')
            .parse::<usize>()
            .ok()
    };
    let mut close = |item: &str, exprs: &mut Vec<Expr>, locals: &mut Vec<(String, usize)>| {
        let float = |e: Option<&usize>| e.is_some_and(|e| exprs.get(*e).is_some_and(|e| e.float));
        let mut found = vec![];
        for e in exprs.iter() {
            let kind = match (e.kind.as_str(), e.op.as_str()) {
                ("Binary", "Add" | "Sub" | "Mul" | "Div" | "Rem") if e.float => Kind::Arithmetic,
                ("Binary", "Lt" | "Le" | "Gt" | "Ge" | "Eq" | "Ne")
                    if float(e.operands.first()) =>
                {
                    Kind::Comparison
                }
                ("AssignOp", _) if float(e.operands.first()) => Kind::Arithmetic,
                ("Unary", "Neg") if e.float => Kind::Arithmetic,
                ("Cast", _) if e.float || float(e.operands.first()) => Kind::Cast,
                ("Call", _) if e.float || e.operands.iter().any(|a| float(Some(a))) => Kind::Call,
                ("Literal" | "NamedConst", _) if e.float => Kind::Constant,
                ("Field", _) if e.float => Kind::Field,
                _ => continue,
            };
            found.push((kind, e.at.clone()));
        }
        found.extend(locals.drain(..).map(|at| (Kind::Local, Some(at))));
        for (kind, at) in found {
            let (file, line) = at.expect("an expression has a span");
            sites.push((file, item.to_string(), kind, line));
        }
        exprs.clear();
    };
    for line in dump {
        let text = line.trim_start();
        let depth = line.len() - text.len();
        if depth == 0 && line.starts_with("DefId(") && line.ends_with("):") {
            close(&item, &mut exprs, &mut locals);
            let path = line.split(" ~ ").nth(1).unwrap_or_default();
            let named = path.trim_end_matches("):").split("::").skip(1);
            item = named
                .filter(|segment| !segment.starts_with('{'))
                .last()
                .unwrap_or_default()
                .to_string();
            continue;
        }
        if depth == 4 {
            in_exprs = text.starts_with("exprs: [");
        }
        if let Some(span) = text.strip_prefix("span: ") {
            if let Some(at) = place(span) {
                spans.insert(depth, at);
            }
        }
        if text == "kind: Binding {" {
            binding = Some(depth + 4);
        } else if binding == Some(depth) {
            if let Some(ty) = text.strip_prefix("ty: ") {
                if mentions_float(ty) {
                    locals.extend(spans.get(&(depth - 4)).cloned());
                }
                binding = None;
            }
        }
        if !in_exprs {
            continue;
        }
        if depth == 8 && text == "Expr {" {
            exprs.push(Expr::default());
            continue;
        }
        let Some(e) = exprs.last_mut() else { continue };
        match depth {
            12 => {
                if let Some(kind) = text.strip_prefix("kind: ") {
                    let end = kind.find(|c: char| !c.is_alphanumeric());
                    e.kind = kind[..end.unwrap_or(kind.len())].to_string();
                } else if let Some(ty) = text.strip_prefix("ty: ") {
                    e.float = mentions_float(ty);
                } else if text.starts_with("span: ") {
                    e.at = spans.get(&12).cloned();
                }
            }
            16 => {
                in_args = text == "args: [";
                if let Some(op) = text.strip_prefix("op: ") {
                    e.op = op.trim_end_matches(',').to_string();
                }
                let operand = ["lhs: ", "source: ", "arg: "]
                    .iter()
                    .find_map(|name| text.strip_prefix(name));
                if e.kind != "Call" {
                    e.operands.extend(operand.and_then(index));
                }
            }
            20 if in_args && e.kind == "Call" => e.operands.extend(index(text)),
            _ => {}
        }
    }
    close(&item, &mut exprs, &mut locals);
    sites
}

/// The compiler's float sites in one target of `package`, in the release configuration.
/// The typed tree is an unstable dump, which the pinned compiler prints for the one
/// crate named in `RUSTC_BOOTSTRAP`; nothing is built from it.
fn compiled_sites(root: &Path, package: &str, target: &[&str]) -> Vec<Site> {
    let name = match target {
        [_, example] => example.to_string(),
        _ => package.replace('-', "_"),
    };
    let mut command = Command::new(env!("CARGO"));
    command
        .current_dir(root)
        .args(["rustc", "--release", "-p", package]);
    command.args(target);
    // The dump goes to a pipe read to its end before the errors are, so they stay short.
    command.args(["--", "-Awarnings", "-Zunpretty=thir-flat"]);
    command
        .env("RUSTC_BOOTSTRAP", name)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("cargo runs");
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let sites = typed_sites(lines.map(|line| line.expect("the dump is text")));
    let output = child.wait_with_output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}\n{errors}");
    sites
}

fn by_item(sites: &[Site], under: &[String]) -> BTreeMap<(String, String), Counts> {
    let mut items: BTreeMap<(String, String), Counts> = BTreeMap::new();
    for (file, item, kind, _) in sites {
        if under.iter().any(|dir| file.starts_with(&format!("{dir}/"))) {
            let counts = items.entry((file.clone(), item.clone())).or_default();
            *counts.entry(*kind).or_default() += 1;
        }
    }
    items
}

#[derive(Default)]
struct Entry {
    class: String,
    reason: String,
    /// The items the file may hold floats in, each with its sites by kind.
    items: BTreeMap<String, Counts>,
}
#[derive(Default)]
struct Table {
    /// A crate under `layout/` or `text/` that is not scanned, and why.
    outside: BTreeMap<String, String>,
    files: BTreeMap<String, Entry>,
}

fn quoted(value: &str) -> Result<String, String> {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or(format!("`{value}` is not a quoted string"))?;
    if inner.is_empty() || inner.contains(['"', '\\']) {
        return Err(format!(
            "`{value}` must be a nonempty string without escapes"
        ));
    }
    Ok(inner.to_string())
}

/// The table: `[outside]` with a reason a crate, then one `["file"]` an entry with its
/// class, its reason, and one line an item: `"item" = "kind count, kind count"`.
fn table(text: &str) -> Result<Table, String> {
    let mut table = Table::default();
    let mut file: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[outside]" {
            file = None;
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = quoted(name)?;
            if table.files.insert(name.clone(), Entry::default()).is_some() {
                return Err(format!("{name}: listed twice"));
            }
            file = Some(name);
            continue;
        }
        let (key, value) = line
            .split_once(" = ")
            .ok_or(format!("`{line}` is not `key = value`"))?;
        let Some(name) = &file else {
            table.outside.insert(quoted(key)?, quoted(value)?);
            continue;
        };
        let entry = table.files.get_mut(name).unwrap();
        match key {
            "class" => entry.class = quoted(value)?,
            "reason" => entry.reason = quoted(value)?,
            _ => {
                let mut counts = Counts::new();
                for site in quoted(value)?.split(", ") {
                    let (kind, count) = site.split_once(' ').unwrap_or((site, ""));
                    let kind = Kind::ALL.iter().find(|k| k.1 == kind);
                    let count = count.parse::<usize>().ok().filter(|n| *n > 0);
                    let (Some(kind), Some(count)) = (kind, count) else {
                        return Err(format!(
                            "{name}: {key} lists `{site}`, not a kind and a count"
                        ));
                    };
                    if counts.insert(kind.0, count).is_some() {
                        return Err(format!("{name}: {key} lists {} twice", kind.1));
                    }
                }
                if entry.items.insert(quoted(key)?, counts).is_some() {
                    return Err(format!("{name}: {key} listed twice"));
                }
            }
        }
    }
    for (name, entry) in &table.files {
        if !CLASSES.contains(&entry.class.as_str()) || entry.reason.is_empty() {
            return Err(format!(
                "{name}: an entry names one of {CLASSES:?} and its reason"
            ));
        }
    }
    Ok(table)
}

/// One line a refusal: an item whose float sites the table does not list or lists
/// otherwise, and a listed item that has none. With `compiled` false only the sources
/// were read, and only the two kinds they supply are compared.
fn verdict(
    observed: &BTreeMap<(String, String), Counts>,
    table: &Table,
    compiled: bool,
) -> Vec<String> {
    let read = |counts: &Counts| -> Counts {
        let kept = counts
            .iter()
            .filter(|(kind, _)| compiled || kind.declared());
        kept.map(|(kind, n)| (*kind, *n)).collect()
    };
    let mut refusals = vec![];
    for ((file, item), counts) in observed {
        let counts = read(counts);
        let Some(entry) = table.files.get(file) else {
            refusals.push(format!(
                "{file}: \"{item}\" = \"{}\" is read and the file is not listed; hold the \
                 length as a LayoutUnit and convert by a named conversion, or add the file \
                 with its class and reason",
                spelled(&counts)
            ));
            continue;
        };
        let listed = entry.items.get(item).map(read).unwrap_or_default();
        if listed != counts {
            refusals.push(format!(
                "{file}: \"{item}\" = \"{}\" is read and \"{}\" is listed; remove the float \
                 or restate the item",
                spelled(&counts),
                spelled(&listed)
            ));
        }
    }
    for (file, entry) in &table.files {
        for (item, counts) in &entry.items {
            let seen = observed.contains_key(&(file.clone(), item.clone()));
            if !seen && !read(counts).is_empty() {
                refusals.push(format!(
                    "{file}: \"{item}\" is listed and no float is read there; delete it"
                ));
            }
        }
    }
    refusals
}

/// The repository root. Only a test the gate ignores reads it.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn sources(crates: &[(&str, &str)]) -> Vec<String> {
    crates.iter().map(|(dir, _)| format!("{dir}/src")).collect()
}

/// Every crate under `layout/` and `text/` is scanned or named outside with its reason.
fn uncovered(root: &Path, table: &Table) -> Vec<String> {
    let mut crates = BTreeSet::new();
    for group in ["layout", "text"] {
        for entry in fs::read_dir(root.join(group)).unwrap() {
            let dir = entry.unwrap().path();
            if dir.join("Cargo.toml").is_file() {
                let name = dir.file_name().unwrap().to_str().unwrap();
                crates.insert(format!("{group}/{name}"));
            }
        }
    }
    let named: BTreeSet<String> = SOLVERS
        .iter()
        .map(|s| s.0.to_string())
        .chain(table.outside.keys().cloned())
        .collect();
    crates
        .symmetric_difference(&named)
        .map(|c| format!("{c}: a crate is scanned or named in [outside], and each name is a crate"))
        .collect()
}

/// This package's sources against the table, for the two kinds the sources supply. The
/// other six crates and the compiler's kinds are read hourly.
#[test]
fn this_package_declares_what_the_table_says() {
    let mut table = table(TABLE).unwrap();
    let own = sources(&SOLVERS[..1]);
    table.files.retain(|file, _| file.starts_with(&own[0]));
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sites = declared_sites(package, &["src".to_string()]);
    for site in &mut sites {
        site.0 = format!("{}/{}", SOLVERS[0].0, site.0);
    }
    let refusals = verdict(&by_item(&sites, &own), &table, false);
    assert!(refusals.is_empty(), "\n{}", refusals.join("\n"));
}

/// The tests of `source` that read the workspace and are not ignored in the gate.
fn gate_tests_reading_the_workspace(source: &str) -> Vec<&str> {
    let tests = source.split("#[test]\n").skip(1);
    tests
        .filter_map(|test| {
            let test = test.split("\n}\n").next().unwrap();
            let name = test.split("fn ").nth(1)?.split('(').next()?;
            let reads = test.contains("workspace()") || test.contains("compiled_sites(");
            (reads && !test.starts_with("#[ignore")).then_some(name)
        })
        .collect()
}

/// The seeded defect is a test that walks the workspace and runs in the gate.
#[test]
fn the_gate_tests_read_this_package_alone() {
    let own = gate_tests_reading_the_workspace(include_str!("unit_throughout.rs"));
    assert!(own.is_empty(), "{own:?}");
    let call = ["uncovered(&work", "space(), &table);"].concat();
    let seeded = format!("#[test]\nfn walks_every_crate() {{\n    {call}\n}}\n");
    assert_eq!(
        gate_tests_reading_the_workspace(&seeded),
        ["walks_every_crate"]
    );
    let ignored = seeded.replace("fn ", "#[ignore = \"hourly\"]\nfn ");
    assert!(gate_tests_reading_the_workspace(&ignored).is_empty());
}

#[test]
#[ignore = "reads the workspace and the compiler's typed tree of the solver crates"]
fn floats_enter_only_where_the_table_says() {
    let (root, table) = (workspace(), table(TABLE).unwrap());
    let dirs = sources(&SOLVERS);
    let mut sites = declared_sites(&root, &dirs);
    for (_, package) in SOLVERS {
        sites.extend(compiled_sites(&root, package, &["--lib"]));
    }
    sites.sort();
    let observed = by_item(&sites, &dirs);
    let class = |file: &String| {
        let entry = table.files.get(file);
        entry.map_or("unlisted", |e| e.class.as_str())
    };
    let mut classes: BTreeMap<&str, (BTreeSet<&String>, Counts)> = BTreeMap::new();
    for (file, item, kind, line) in sites
        .iter()
        .filter(|s| dirs.iter().any(|d| s.0.starts_with(d)))
    {
        println!(
            "SITE {file}:{line} {} in {item}, {}",
            kind.name(),
            class(file)
        );
        let (files, sum) = classes.entry(class(file)).or_default();
        files.insert(file);
        *sum.entry(*kind).or_default() += 1;
    }
    for (class, (files, sum)) in classes {
        println!("CLASS {class}: {} files, {}", files.len(), spelled(&sum));
    }
    let mut refusals = verdict(&observed, &table, true);
    refusals.extend(uncovered(&root, &table));
    assert!(refusals.is_empty(), "\n{}", refusals.join("\n"));
}

/// The seeded defect is an example that holds lengths as floats where no token says so:
/// an inferred local passed to a function, a comparison with zero, a square root and a
/// hypotenuse, beside a stored float, a sum and a cast. Every kind is read from it, and
/// the table does not list the file, so the check refuses each item.
#[test]
#[ignore = "reads the compiler's typed tree of the seeded example"]
fn seeded_float_sum_is_refused() {
    let (root, table) = (workspace(), table(TABLE).unwrap());
    let examples = ["layout/unit/examples".to_string()];
    let mut sites = declared_sites(&root, &examples);
    let target = ["--example", "seeded_float_sum"];
    sites.extend(compiled_sites(&root, "exact-layout-unit", &target));
    let observed = by_item(&sites, &examples);
    let seed = "layout/unit/examples/seeded_float_sum.rs".to_string();
    let read = |item: &str| observed.get(&(seed.clone(), item.to_string())).map(spelled);
    let expected = [
        ("Stored", "stored 1"),
        ("gaps", "named 2, local 1, arithmetic 1, cast 2, call 1"),
        (
            "inferred",
            "local 2, comparison 1, call 4, constant 1, field 1",
        ),
        ("main", "local 1, arithmetic 1, cast 1, constant 2, field 2"),
    ];
    for (item, sites) in expected {
        assert_eq!(read(item).as_deref(), Some(sites), "{item}: {observed:?}");
    }
    let refusals = verdict(&observed, &table, true);
    for (item, _) in expected {
        let refused = format!("{seed}: \"{item}\" = ");
        assert!(
            refusals
                .iter()
                .any(|r| r.starts_with(&refused) && r.contains("not listed")),
            "{refusals:?}"
        );
    }
}

#[test]
fn the_scan_reads_float_types_and_skips_tests() {
    let src = r##"
        // f32 in a comment, "f64" in /* a nested /* f32 */ comment */
        struct Stored<'a> { width: f32, name: &'a str, pair: (f64, i32) }
        enum Value { Px(f32), Auto }
        const HEX: u32 = 0x1f32;
        fn convert(v: f64) -> i32 { let _ = ("f32", 'f', '\'', r#"f64"#, 2f32); v as i32 }
        type Compare = fn(i32) -> f64;
        impl From<f32> for Value { fn from(v: f32) -> Self { Value::Px(v) } }
        #[cfg(test)]
        mod tests;
        #[cfg(all(test, debug_assertions))]
        mod seed { fn px(v: f32) -> f32 { v } }
        #[cfg(not(test))]
        fn kept(v: f32) {}
    "##;
    let (sites, modules) = declared(src, &float_names(&[]));
    let read: Vec<(&str, Kind)> = sites.iter().map(|s| (s.1.as_str(), s.2)).collect();
    let expected = [
        ("Stored", Kind::Stored),
        ("Stored", Kind::Stored),
        ("Value", Kind::Stored),
        ("convert", Kind::Named),
        ("convert", Kind::Named),
        ("Compare", Kind::Named),
        ("impl", Kind::Named),
        ("from", Kind::Named),
        ("kept", Kind::Named),
    ];
    assert_eq!(read, expected);
    assert_eq!(sites[0].0, 3);
    assert_eq!(modules, ["tests"]);
    assert_eq!(
        declared("#![cfg(test)]\nfn f(v: f32) {}", &float_names(&[])).0,
        []
    );
}

/// The typed tree of `gaps` and of its closure in the seeded example, as the pinned
/// compiler prints it, cut to the lines the reader takes.
const DUMP: &str = include_str!("typed_tree.txt");

#[test]
fn the_typed_tree_is_read_by_type() {
    let sites = typed_sites(DUMP.lines().map(str::to_string));
    let observed = by_item(&sites, &["layout/unit/examples".to_string()]);
    let seed = "layout/unit/examples/seeded_float_sum.rs".to_string();
    let gaps = &observed[&(seed, "gaps".to_string())];
    assert_eq!(
        spelled(gaps),
        "local 1, arithmetic 1, cast 2, call 1",
        "{sites:?}"
    );
    assert_eq!(observed.len(), 1, "a closure's sites are its function's");
    assert!(mentions_float("(i128, f64)") && mentions_float("&[f32; 2]"));
    assert!(!mentions_float("Af64") && !mentions_float("u32"));
}

/// The seeded tables: a float moved from one item to another of the same file with the
/// file's totals unchanged, a site added to a listed item, a float in an unlisted file,
/// and an item listed with no float.
#[test]
fn seeded_tables_are_refused() {
    let entry = "[\"a.rs\"]\nclass = \"style\"\nreason = \"r\"\n\"at\" = \"named 2, arithmetic 3\"\n\"Px\" = \"stored 1\"\n";
    let listed = table(entry).unwrap();
    let counts = |sites: &[(Kind, usize)]| sites.iter().copied().collect::<Counts>();
    let at =
        |file: &str, items: &[(&str, &[(Kind, usize)])]| -> BTreeMap<(String, String), Counts> {
            let item = |(item, sites): &(&str, &[(Kind, usize)])| {
                ((file.to_string(), item.to_string()), counts(sites))
            };
            items.iter().map(item).collect()
        };
    let (named, summed, stored) = (Kind::Named, Kind::Arithmetic, Kind::Stored);
    let same = at(
        "a.rs",
        &[("at", &[(named, 2), (summed, 3)]), ("Px", &[(stored, 1)])],
    );
    assert!(verdict(&same, &listed, true).is_empty());
    // One sum moves from `at` to `other`: the file still has three.
    let moved = at(
        "a.rs",
        &[
            ("at", &[(named, 2), (summed, 2)]),
            ("other", &[(summed, 1)]),
            ("Px", &[(stored, 1)]),
        ],
    );
    let refusals = verdict(&moved, &listed, true);
    assert_eq!(refusals.len(), 2, "{refusals:?}");
    assert!(refusals[0].contains("\"at\" = \"named 2, arithmetic 2\" is read"));
    assert!(refusals[1].contains("\"other\" = \"arithmetic 1\" is read and \"\" is listed"));
    // The compiler's kinds are not compared when only the sources were read.
    assert!(verdict(&moved, &listed, false).is_empty());
    let added = at(
        "a.rs",
        &[("at", &[(named, 3), (summed, 3)]), ("Px", &[(stored, 1)])],
    );
    assert!(verdict(&added, &listed, false)[0].contains("restate the item"));
    let unlisted = at("b.rs", &[("Px", &[(stored, 1)])]);
    let refusals = verdict(&unlisted, &listed, false);
    assert!(
        refusals[0].contains("the file is not listed"),
        "{refusals:?}"
    );
    assert!(refusals[1].contains("\"Px\" is listed and no float is read there"));
    for bad in [
        entry.replace("\"style\"", "\"other\""),
        entry.replace("\"r\"", "\"\""),
        entry.replace("stored 1", "stored one"),
        entry.replace("stored 1", "kept 1"),
        entry.replace("named 2, arithmetic 3", "named 2, named 3"),
        format!("{entry}{entry}"),
        format!("{entry}\"Px\" = \"stored 1\"\n"),
    ] {
        assert!(table(&bad).is_err(), "{bad}");
    }
    let outside = table("[outside]\n\"text/engine\" = \"The advance domain.\"\n").unwrap();
    assert_eq!(outside.outside["text/engine"], "The advance domain.");
}

/// A crate neither scanned nor named outside is refused.
#[test]
#[ignore = "reads the workspace's crates"]
fn an_unnamed_crate_is_refused() {
    let unnamed = uncovered(&workspace(), &Table::default());
    assert!(
        unnamed.iter().any(|u| u.starts_with("text/engine:")),
        "{unnamed:?}"
    );
}

/// The seeded defects are floats by another name: a `core::ffi` name in a field, an
/// alias declared in the crates, an alias of that alias in a field and in a signature,
/// a generic type instantiated with a float behind an alias, and a renamed import. Each
/// is read as a float, and the table refuses each item. An enum's variants that bear
/// the same names are not floats.
#[test]
fn a_float_by_another_name_is_a_float() {
    let src = r#"
        use core::ffi::c_float as Real;
        pub struct CachedWidth(pub std::ffi::c_double);
        type Width = f64;
        type Stride = Width;
        struct Held { width: Stride }
        fn widen(width: Width) -> Stride { width }
        struct Kept(Real);
        type Pair = (Option<Real>, u8);
        struct Both { pair: Pair }
        enum Value { Width(u8), Stride, Held { pair: u8 } }
        fn pick(v: Value) -> u8 { match v { Value::Width(n) => n, Value::Stride => 0, _ => 1 } }
    "#;
    let (sites, _) = declared(src, &float_names(&[src.to_string()]));
    let of = |item: &str, kind: Kind| {
        let found = sites.iter().filter(|s| s.1 == item && s.2 == kind);
        found.count()
    };
    assert_eq!(of("CachedWidth", Kind::Stored), 1, "{sites:?}");
    assert_eq!(of("Width", Kind::Named), 1, "{sites:?}");
    assert_eq!(of("Stride", Kind::Named), 1, "{sites:?}");
    assert_eq!(of("Held", Kind::Stored), 1, "{sites:?}");
    assert_eq!(of("widen", Kind::Named), 2, "{sites:?}");
    assert_eq!(of("Kept", Kind::Stored), 1, "{sites:?}");
    assert_eq!(of("Both", Kind::Stored), 1, "{sites:?}");
    assert_eq!(sites.len(), 9, "an import is not a site: {sites:?}");
    // In the unit crate's own file, the table refuses each of them.
    let file = format!("{}/lib.rs", sources(&SOLVERS[..1])[0]);
    let placed = sites
        .into_iter()
        .map(|(line, item, kind)| (file.clone(), item, kind, line));
    let observed = by_item(&placed.collect::<Vec<_>>(), &sources(&SOLVERS[..1]));
    let refusals = verdict(&observed, &table(TABLE).unwrap(), false);
    for item in ["CachedWidth", "Width", "Held", "widen", "Kept", "Both"] {
        let refused = format!("{file}: \"{item}\" = ");
        assert!(
            refusals.iter().any(|r| r.starts_with(&refused)),
            "{item}: {refusals:?}"
        );
    }
}
