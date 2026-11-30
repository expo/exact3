//! The measured plans' sources derived from the repository's own, shared by the build
//! script, which compiles each and emits its product links, and the library.

/// The E18 Rows plan with its rows in a 96 px scroll container, for the offset change;
/// nothing else in the plan changes. The row loop must occur exactly once.
pub fn scroll(rows: &str) -> String {
    let loop_ = "      for item in list key=item.id\n        Counter(item=item)\n";
    assert_eq!(rows.matches(loop_).count(), 1, "the row loop is the anchor");
    let scrolled = "      scroll height=96 testId=\"window\"\n        for item in list key=item.id\n          Counter(item=item)\n";
    rows.replace(loop_, scrolled)
}

/// Hello with its text the label of a button whose press counts presses, which the label
/// does not show: each press is a turn that writes state and publishes nothing. Hello's
/// view must be its one text.
#[allow(dead_code)] // The library shares this file and reads only the plan the build compiles.
pub fn press(hello: &str) -> String {
    let (component, text) = ("component Hello\n", "    text \"Hello world\"\n");
    assert!(
        hello.contains(component) && hello.contains(text),
        "Hello's anchors"
    );
    let state = "  state presses = 0\n  action count\n    presses = presses + 1\n";
    let button = "    button press=count testId=\"press\"\n      text \"Hello world\"\n";
    hello
        .replacen(component, &format!("{component}{state}"), 1)
        .replacen(text, button, 1)
}

/// The E18 Rows plan whose rows' parent carries a label bound to state, and a button that
/// changes it: a property edit on a parent with every row as its child. Each anchor must
/// occur exactly once.
#[allow(dead_code)] // The build script shares this file and compiles no such plan.
pub fn parent(rows: &str) -> String {
    let edits = [
        ("  action refresh\n", "  state title = \"rows\"\n  action relabel\n    title = `${title}!`\n  action refresh\n"),
        ("    column\n", "    column aria-label=title\n"),
        (
            "      button press=refresh testId=\"refresh\"\n",
            "      button press=relabel testId=\"relabel\"\n        text \"Relabel\"\n      button press=refresh testId=\"refresh\"\n",
        ),
    ];
    let mut src = rows.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(from).count(), 1, "{from:?} is the anchor");
        src = src.replace(from, to);
    }
    src
}

/// The E18 Rows plan routed, with every row carrying a navigation key: an insert, removal
/// or move then creates, removes or moves a node with one while route entries are held.
/// Each anchor must occur exactly once.
#[allow(dead_code)] // The build script shares this file and compiles no such plan.
pub fn keyed(rows: &str) -> String {
    let edits = [
        (
            "shape Row\n  id",
            "routes nav\n  home \"/\"\nshape Row\n  id",
        ),
        (
            "    button press=increment testId=`row-${item.id}`\n",
            "    button press=increment navigationKey=`${item.id}` testId=`row-${item.id}`\n",
        ),
    ];
    let mut src = rows.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(from).count(), 1, "{from:?} is the anchor");
        src = src.replace(from, to);
    }
    src
}
