//! The measured plans' sources derived from the repository's own, shared by the build
//! script, which compiles each and emits its product links, and the library.

/// Notes with the constructs the core does not admit taken out, and nothing else changed:
/// each cut names the admission key it removes.
pub const NOTES_CUTS: [(&str, &str, &str); 3] = [
    (
        " position=\"absolute\" inset=0",
        "",
        "value.style.position_type",
    ),
    (" appearance=\"none\"", "", "layout.button-table-item"),
    (" gap=8", "", "layout.flex-shrink"),
];

/// Notes' source with every cut made; a cut whose text is absent refuses.
pub fn notes_cut(notes: &str) -> String {
    let mut src = notes.to_string();
    for (from, to, _) in NOTES_CUTS {
        assert!(src.contains(from), "{from} is not in Notes");
        src = src.replace(from, to);
    }
    src
}

/// The E18 Rows plan with its rows in a 96 px scroll container, for the offset change;
/// nothing else in the plan changes. The row loop must occur exactly once.
pub fn scroll(rows: &str) -> String {
    let loop_ = "      for item in list key=item.id\n        Counter(item=item)\n";
    assert_eq!(rows.matches(loop_).count(), 1, "the row loop is the anchor");
    let scrolled = "      scroll height=96 testId=\"window\"\n        for item in list key=item.id\n          Counter(item=item)\n";
    rows.replace(loop_, scrolled)
}
