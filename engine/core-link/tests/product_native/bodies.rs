#[test]
fn large_bodies_compare_the_full_wire_without_a_deep_slice_pattern() {
    let mut source = String::from("component App:\n  state n = 0\n  action run:\n");
    source.push_str(&"    focus(\"inbox\")\n".repeat(2000));
    source.push_str("  view:\n    button press=run:\n      text n.toString()\n");
    let plan = contract::compile(&source).unwrap();
    let mut longest: &[u8] = &[];
    plan.each_code(&mut |row| {
        if row.len as usize > longest.len() {
            longest = plan.code(row);
        }
    });
    assert!(longest.len() > 18_000);
    let links = exact_core_link::emit_appkit(&plan, false, false, true, false).unwrap();
    let guard = |bytes: &[u8]| format!("_ if wire == b\"{}\" => ", bytes.escape_ascii());
    assert!(links.contains(&guard(longest)));
    let mut changed = longest.to_vec();
    *changed.last_mut().unwrap() ^= 1;
    assert!(!links.contains(&guard(&changed)));
    assert!(!links.contains(&format!("{longest:?} =>")));
}
