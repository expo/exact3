//! The row-slot family's programs: a list of rows whose component declares a slot of
//! each kind, initialized from the row's own item. One row's initializer holds the
//! drawn number; every other row's holds one.

/// A slot kind: its name, an initializer over the number `V`, the text a row shows of
/// the slot, and whether a value of the kind holds a number.
pub const KINDS: [(&str, &str, &str, bool); 7] = [
    ("a number", "V", "${held}", true),
    ("an option", "some(V)", "${held == none}", true),
    ("a list", "[1, V]", "${held.length}", true),
    ("a record", "Pair(n=V)", "${held.n}", true),
    ("a list of records", "[Pair(n=V)]", "${held.length}", true),
    ("a string", "`${V}`", "${held.length}", false),
    ("a boolean", "V == V", "${held}", false),
];

/// A number a row's initializer makes of its own item, by name. No cell may hold the
/// last three, so an expression makes them.
pub const VALUES: [(&str, &str); 4] = [
    ("a finite number", "2.5"),
    ("infinity", "1 / (n - n)"),
    ("negative infinity", "-1 / (n - n)"),
    ("a NaN", "(n - n) / (n - n)"),
];

/// Where the drawn row stands: the rows the boot makes, the rows each press adds, and
/// the row whose initializer holds the value. The boot or the last press leaves two rows.
pub const PLACES: [(&str, usize, usize, usize); 4] = [
    ("the first row of its turn", 0, 2, 0),
    ("a later row of its turn", 0, 2, 1),
    ("a row a growing turn prepares", 0, 1, 1),
    ("a row the boot makes", 2, 0, 1),
];

/// Whether the rows are their parent's only content, which the core keeps one occurrence
/// at a time, or stand beside a second region, which it renders whole.
pub const SHAPES: [(&str, bool); 2] = [("rows alone", true), ("rows beside nodes", false)];

/// One program: every press of `more` writes `seen` and adds the place's rows.
pub fn source(
    kind: &(&str, &str, &str, bool),
    value: &str,
    place: &(&str, usize, usize, usize),
    sole: bool,
) -> String {
    let (_, init, shown, _) = kind;
    let (_, start, step, at) = place;
    let init = format!(
        "(n == {at} ? {} : {})",
        init.replace('V', &format!("({value})")),
        init.replace('V', "1")
    );
    let view = if sole {
        "    button press=more testId=\"more\"\n      for n in range(count) key=n\n        Row(n=n)\n"
    } else {
        "    view\n      text seen testId=\"seen\"\n      button \"more\" press=more testId=\"more\"\n      view\n        for n in range(count) key=n\n          Row(n=n)\n        if seen == \"never\"\n          text \"beside\"\n"
    };
    format!(
        "type Pair = {{\n  n: number,\n}}\n\ncomponent App:\n  state count = {start}\n  state seen = \"kept\"\n  action more:\n    seen = `moved ${{count}}`\n    count = count + {step}\n  view:\n{view}\ncomponent Row:\n  props:\n    n: number\n  state before = n + 1\n  state held = {init}\n  view:\n    text `row {shown} ${{before}}` testId=`row-${{n}}`\n"
    )
}

/// The presses of a place: none after a boot that makes its rows.
pub fn presses(place: &(&str, usize, usize, usize)) -> usize {
    (2 - place.1).checked_div(place.2).unwrap_or(0)
}

/// Every program a source can state, by its stable name, with its source and presses.
pub fn cases() -> Vec<(String, String, usize)> {
    let mut out = Vec::new();
    for kind in &KINDS {
        for (value, expression) in &VALUES {
            for place in &PLACES {
                for (shape, sole) in SHAPES {
                    out.push((
                        format!("{} holding {value}, {}, {shape}", kind.0, place.0),
                        source(kind, expression, place, sole),
                        presses(place),
                    ));
                }
            }
        }
    }
    out
}
