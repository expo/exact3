//! The dash unit's sources, read (LLP 1187 D5).
//!
//! What an author sizes is a pattern's entries, a path's verbs, its
//! subpaths, and a subpath's pieces and chords. `cursor.rs` alone may hold
//! them in a slice: everywhere else they are in a `Held`, which gives no
//! slice, and reached through a `Cursor`, which pays for each arrival. So a
//! slice of them cannot be indexed or iterated elsewhere if none can be
//! named or obtained there, and that is what this reads the sources for:
//! the types that would hold one, the stroke's path and its verbs by any
//! spelling, and the calls that copy, split or iterate a sequence, which
//! no source outside the cursor's module makes of anything.

/// The unit's sources outside the cursor's module and its tests.
fn sources() -> Vec<(String, String)> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".rs") && name != "cursor.rs" && !name.ends_with("_tests.rs") {
            out.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    out.sort();
    out
}

/// What an author sizes, by the type of one item. A pattern's entries are
/// double precision as the adapter hands them and single as the unit keeps
/// them.
const ITEMS: [&str; 6] = ["f64", "f32", "PathVerb", "Measured", "Piece", "Chord"];
/// What may take an item's type outside `cursor.rs`: its storage and its
/// reader. `Option` holds one, and `size_of` none.
const HOLDERS: [&str; 4] = ["Held", "Cursor", "Option", "size_of"];
/// The words the types do not close. The stroke's path and a path's verbs,
/// however the call is spelled; a `Held`'s items whole, which only a test
/// may take; and each call that copies a sequence, splits it or iterates
/// it, whatever it is called on.
const WAYS: [&str; 27] = [
    "path",
    "verbs",
    "all",
    "to_vec",
    "clone",
    "cloned",
    "chunks",
    "chunks_exact",
    "windows",
    "drain",
    "iter",
    "iter_mut",
    "into_iter",
    "collect",
    "sum",
    "fold",
    "count",
    "for_each",
    "filter",
    "enumerate",
    "rev",
    "skip",
    "zip",
    "chain",
    "flat_map",
    "any",
    "position",
];

/// The words of a line of code. An attribute names a file, not a value.
fn words(code: &str) -> impl Iterator<Item = &str> {
    let code = match code.trim_start().starts_with("#[") {
        true => "",
        false => code,
    };
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
}

/// The lines that name or obtain a slice of what an author sizes.
fn slices(sources: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (file, text) in sources {
        for (number, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let mut wrong = words(code).any(|word| WAYS.contains(&word));
            for item in ITEMS {
                // `[T]`, and not the fixed `[T; n]`.
                wrong |= code.contains(&format!("[{item}]"));
                // `Holder<T>` and `Holder<'_, T>` for a holder other than
                // the cursor's two.
                for (at, _) in code.match_indices(&format!("{item}>")) {
                    let before = code[..at].trim_end_matches(['\'', '_', 'a', ',', ' ']);
                    let Some(before) = before.strip_suffix('<') else {
                        continue;
                    };
                    let before = before.trim_end_matches(':');
                    let holder: String = before
                        .chars()
                        .rev()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    wrong |= !HOLDERS.contains(&&holder[..]);
                }
            }
            if wrong {
                found.push(format!("{file}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    found
}

/// No source of the unit outside `cursor.rs` names a slice or a vector of
/// what an author sizes, or obtains one: every read of them is a cursor's
/// paid arrival. Seeds: each way to such a slice, added as a source, is
/// found, the path's verbs by a qualified call among them, and a copy, a
/// clone, chunks and an iterator of each kind by the name the unit holds
/// it under.
#[test]
fn only_the_cursor_holds_a_slice_of_what_an_author_sizes() {
    let sources = sources();
    let names: Vec<&str> = sources.iter().map(|(name, _)| &name[..]).collect();
    assert_eq!(names, ["dash.rs", "lib.rs", "measure.rs"]);
    assert_eq!(slices(&sources), Vec::<String>::new());
    for seeded in [
        "fn locate(chords: &[Chord], d: f32) -> usize {",
        "    chords: Vec<Chord>,",
        "    pieces: Box<[Piece]>,",
        "    intervals: Vec<f32>,",
        "fn accept(lengths: &[f64]) -> Option<Dash> {",
        "    for verb in path.verbs() {",
        "    let i = self.chords.all().partition_point(|c| c.distance < d);",
        "    contours: std::collections::VecDeque<Measured>,",
        "    verbs: std::slice::Iter<'a, PathVerb>,",
        "    let chords = Vec::<Chord>::with_capacity(n);",
    ] {
        let seed = vec![("seeded.rs".to_owned(), seeded.to_owned())];
        assert_eq!(slices(&seed).len(), 1, "{seeded}");
    }
    for seeded in [
        "    let authored = Path::verbs(stroke.path).to_vec();",
        "    let authored = Path::verbs(given);",
        "    let authored = exact_gpu_painter::Path::verbs;",
        "    let given = stroke.path;",
        "    let Stroke { path, .. } = stroke;",
    ] {
        let seed = vec![("seeded.rs".to_owned(), seeded.to_owned())];
        assert_eq!(slices(&seed).len(), 1, "{seeded}");
    }
    // The pattern's entries, the path's verbs, the subpaths, and a
    // subpath's pieces and chords, as the unit's sources name them.
    for kind in [
        "self.intervals",
        "authored",
        "contours",
        "self.pieces",
        "self.chords",
    ] {
        for taken in [
            ".to_vec()",
            ".clone()",
            ".chunks(2)",
            ".iter().map(|item| *item)",
            ".into_iter().rev()",
        ] {
            let seeded = format!("    let taken = {kind}{taken};");
            let seed = vec![("seeded.rs".to_owned(), seeded.clone())];
            assert_eq!(slices(&seed).len(), 1, "{seeded}");
        }
    }
    for allowed in [
        "    pub(crate) chords: Held<Chord>,",
        "    chords: Cursor<'a, Chord>,",
        "    before: Option<Chord>,",
        "type P = [f32; 2];",
        "    shift: [f64; 2],",
        "const CHORD_POINTS: usize = size_of::<Chord>().div_ceil(size_of::<Point>());",
        "#[path = \"measure_tests.rs\"]",
        "        let mut curve = Path::new();",
        "        let contours = Measured::contours(Cursor::authored(stroke), stroke.matrix, meter)?;",
    ] {
        let seed = vec![("allowed.rs".to_owned(), allowed.to_owned())];
        assert_eq!(slices(&seed), Vec::<String>::new(), "{allowed}");
    }
}
