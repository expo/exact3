//! The measured plans' sources derived from the repository's own, shared by the build
//! script, which compiles each and emits its product links, and the library.

/// The E18 Rows plan with its rows in a 96 px scroll container, for the offset change;
/// nothing else in the plan changes. The row loop must occur exactly once.
pub fn scroll(rows: &str) -> String {
    let loop_ = "      for item in list key=item.id:\n        Counter(item=item)\n";
    assert_eq!(rows.matches(loop_).count(), 1, "the row loop is the anchor");
    let scrolled = "      scroll height=96 testId=\"window\":\n        for item in list key=item.id:\n          Counter(item=item)\n";
    rows.replace(loop_, scrolled)
}

/// The E18 Rows plan with its rows in a keyed list of 96 px, every row 24 px: mounted
/// whole, or windowed over that port. Each anchor must occur exactly once.
pub fn list(rows: &str, windowed: bool) -> String {
    let window = if windowed {
        " virtualized=true estimated-item-height=24"
    } else {
        ""
    };
    let edits = [
        (
            "      for item in list key=item.id:\n        Counter(item=item)\n".to_string(),
            format!("      list listStyle=\"none\"{window} height=96 testId=\"window\":\n        for item in list key=item.id:\n          Counter(item=item)\n"),
        ),
        (
            "    button press=increment testId=`row-${item.id}`:\n".to_string(),
            "    button press=increment height=24 testId=`row-${item.id}`:\n".to_string(),
        ),
    ];
    let mut src = rows.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(&from).count(), 1, "{from:?} is the anchor");
        src = src.replace(&from, &to);
    }
    src
}

/// A list plan of [`list`] whose first two rows share a key: the rows' ids count from 1, and
/// the row of id 1 takes the key of the row of id 2, so the second is numbered as a repeat.
/// The key must occur exactly once.
#[allow(dead_code)] // The build script shares this file and compiles no such plan.
pub fn repeated(list: &str) -> String {
    let key = "for item in list key=item.id:\n";
    assert_eq!(list.matches(key).count(), 1, "the key is the anchor");
    list.replace(key, "for item in list key=max(item.id, 2):\n")
}

/// A list plan of [`list`] whose rows carry an optional number the replies leave out, and
/// whose subject ends with a row the plan makes, that number a NaN computed with its sign
/// set: every reply's list holds one NaN the core makes the one NaN, in a row the reply
/// did not send. Each anchor must occur exactly once.
#[allow(dead_code)] // The build script shares this file and compiles no such plan.
pub fn signed_nan(list: &str) -> String {
    let edits = [
        (
            "  title: string,\n}\nsource rows()",
            "  title: string,\n  n: option<number>,\n}\nsource rows()",
        ),
        (
            "for item in list key=item.id:\n",
            "for item in list.concat([Row(id=-1, title=\"last\", n=some(-max(z % z, 0)))]) key=item.id:\n",
        ),
        ("  action refresh:\n", "  state z = 0\n  action refresh:\n"),
    ];
    let mut src = list.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(from).count(), 1, "{from:?} is the anchor");
        src = src.replace(from, to);
    }
    src
}

/// Hello with its text the label of a button whose press counts presses, which the label
/// does not show: each press is a turn that writes state and publishes nothing. Hello's
/// view must be its one text.
#[allow(dead_code)] // The library shares this file and reads only the plan the build compiles.
pub fn press(hello: &str) -> String {
    let (component, text) = ("component Hello:\n", "    text \"Hello world\"\n");
    assert!(
        hello.contains(component) && hello.contains(text),
        "Hello's anchors"
    );
    let state = "  state presses = 0\n  action count:\n    presses = presses + 1\n";
    let button = "    button press=count testId=\"press\":\n      text \"Hello world\"\n";
    hello
        .replacen(component, &format!("{component}{state}"), 1)
        .replacen(text, button, 1)
}

/// The E18 Rows plan whose rows' parent carries a label bound to state, and a button that
/// changes it: a property edit on a parent with every row as its child. Each anchor must
/// occur exactly once.
pub fn parent(rows: &str) -> String {
    let edits = [
        ("  action refresh:\n", "  state title = \"rows\"\n  action relabel:\n    title = `${title}!`\n  action refresh:\n"),
        ("    column:\n", "    column aria-label=title:\n"),
        (
            "      button press=refresh testId=\"refresh\":\n",
            "      button press=relabel testId=\"relabel\":\n        text \"Relabel\"\n      button press=refresh testId=\"refresh\":\n",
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
            "type Row = {\n  id",
            "routes nav:\n  home \"/\"\ntype Row = {\n  id",
        ),
        (
            "    button press=increment testId=`row-${item.id}`:\n",
            "    button press=increment navigationKey=`${item.id}` testId=`row-${item.id}`:\n",
        ),
    ];
    let mut src = rows.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(from).count(), 1, "{from:?} is the anchor");
        src = src.replace(from, to);
    }
    src
}
