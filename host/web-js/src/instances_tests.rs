//! A component's own requests on the JS target: each use outside every `for`
//! row and tab panel is inlined with requests of its own, so its page answer
//! and the inputs its rows read are its own and never a sibling's.

/// Two sibling uses of one component asking the same thing at equal
/// arguments: each has its own resource, by its own name, which the page's
/// checkpoint keys its answer by (checkpoint.js `answers`, mount.js
/// `checkpoint`), so the closed one never takes the open one's answer.
#[test]
fn sibling_instances_ask_by_names_of_their_own() {
    let source = "shape Subject\n  ok: bool\n  works: string[]\n\ncomponent App\n  view\n    column\n      Feed(name=\"a\", shown=true)\n      Feed(name=\"b\", shown=false)\n\ncomponent Feed\n  props\n    name: string\n    shown: bool\n  resource works = subjectWorks(\"sf\") when shown as shape Subject else empty(ok=true)\n  view\n    text `${name}: ${works.works.join(\",\")}`\n";
    let plan = contract::compile(source).unwrap();
    let names: Vec<_> = plan.resources.iter().map(|r| plan.str(r.name)).collect();
    assert_eq!(names, ["works#1", "works#2"]);
    let js = crate::emit::emit(&plan, false, false).unwrap().js;
    assert!(js.contains(r#"res("works#1","subjectWorks""#), "{js}");
    assert!(js.contains(r#"res("works#2","subjectWorks""#), "{js}");
    // The same use in a `for` row is refused, not given a shared name.
    let rows = source.replace(
        "      Feed(name=\"a\", shown=true)\n      Feed(name=\"b\", shown=false)\n",
        "      for t in [\"a\", \"b\"] key=t\n        Feed(name=t, shown=(t == \"a\"))\n",
    );
    let refusal = contract::compile(&rows).unwrap_err().message;
    assert!(refusal.contains("`Feed` owns a request"), "{refusal}");
}

/// A virtualized list inside a component reads that use's own resource and
/// mutation in the row inputs it measures by (list_options.rs `row_inputs`).
#[test]
fn a_virtualized_list_in_a_component_reads_its_own_requests() {
    let source = "shape Feed\n  prefix: string\n\ncomponent App\n  view\n    column\n      Screen()\n      Screen()\n\ncomponent Screen\n  resource feed = getFeed() as shape Feed else empty(prefix=\"\")\n  mutation save as shape Feed\n  state ids = [1, 2]\n  action run\n    send save = saveFeed()\n  view\n    list virtualized=true height=200\n      for x in ids key=x\n        text `${feed.prefix}:${pending(feed)}:${failed(feed)}:${pending(save)}:${x}`\n";
    let plan = contract::compile(source).unwrap();
    assert_eq!(plan.resources.len(), 2);
    assert_eq!(plan.mutations.len(), 2);
    let js = crate::emit::emit(&plan, false, false).unwrap().js;
    let lists: Vec<_> = js.match_indices("inputs:()=>[").map(|(at, _)| at).collect();
    assert_eq!(lists.len(), 2, "{js}");
    for (k, at) in lists.into_iter().enumerate() {
        let inputs = &js[at..at + js[at..].find("],opaque:").unwrap()];
        for read in [
            format!("r_{k}()"),
            format!("r_{k}.p()"),
            format!("r_{k}.e()"),
            format!("m_{k}.p()"),
        ] {
            assert!(inputs.contains(&read), "list {k} reads {read}: {inputs}");
        }
        let other = 1 - k;
        assert!(
            !inputs.contains(&format!("r_{other}")),
            "list {k} reads its sibling's: {inputs}"
        );
    }
}
