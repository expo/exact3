use super::{boot, project, project_plan};
use crate::{active, census::Census, output, plan::Plan};
use std::{collections::BTreeMap, fs};

#[path = "../tests/dimensions/writers.rs"]
mod writers;

#[test]
fn asynchronous_writers_keep_length_choices_live() {
    let mut documents = BTreeMap::new();
    for (kind, source) in
        writers::fixtures().filter(|(kind, _)| matches!(*kind, "timer" | "continuation" | "result"))
    {
        let app = tempfile::tempdir().unwrap();
        let entry = app.path().join("app.contract");
        fs::write(&entry, source).unwrap();
        for (mode, development) in [("release", false), ("development", true)] {
            let (compiled, map) =
                contract::compile_path_mapped_with_omissions(&entry, development).unwrap();
            let runner = boot(compiled, "/").unwrap();
            let mut census = Census::default();
            census.development = development;
            let original = project(&runner, &map, app.path(), &[], &mut census, true, false)
                .expect("project the asynchronous writer");
            assert!(census.refusals.is_empty(), "{:?}", census.refusals);
            assert!(
                original.activation.contains("width:60px;"),
                "{mode} {kind}: the writer must keep the 60px choice live"
            );

            let plan = Plan::new(runner.plan());
            plan.facts
                .shared
                .length_writes
                .set(active::writable(&plan).clone())
                .expect("seed the handler-only writer inventory");
            let mut census = Census::default();
            census.development = development;
            let seeded = project_plan(
                plan,
                &runner,
                &map,
                app.path(),
                &[],
                &mut census,
                (true, false),
            )
            .expect("project the same source with the seeded writer inventory");
            assert!(census.refusals.is_empty(), "{:?}", census.refusals);
            assert!(
                seeded.html.contains("width:30px;") && !seeded.activation.contains("width:60px;"),
                "{mode} {kind}: the handler-only inventory freezes the authored choice"
            );
            let document = output::open_document(
                "Dimension comparison",
                "en",
                &seeded,
                ("", &census.layout_defaults.css()),
                "",
                false,
            ) + output::DOCUMENT_END;
            documents.insert(format!("{mode}-writer-{kind}"), document);
        }
    }
    assert_eq!(documents.len(), 6);
    if let Some(path) = std::env::var_os("EXACT_DIMENSION_WRITER_SEEDS") {
        fs::write(path, serde_json::to_vec(&documents).unwrap()).unwrap();
    }
}
