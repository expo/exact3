use exact_static_web::{build, Build};
use std::fs;

const HEAD: &str = "shape Block\n  id: number\n  body: string\n  visible: bool\nshape Document\n  blocks: Block[]\ncomponent Reader\n";
const DOC: &str = "  resource doc = document() as shape Document\n";
const MARKDOWN: &str = "          text block.body markup=\"markdown\"\n";
const FIX: &str = "; read an ungated baked resource's list field directly or use constant Markdown";

fn refuses(program: &str, cause: &str) {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    fs::write(app.path().join("app.contract"), program).unwrap();
    for development in [false, true] {
        let out = app.path().join(if development {
            "development"
        } else {
            "release"
        });
        let result = build(&Build {
            app: app.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        let message = format!("Row Markdown {cause}{FIX}");
        assert_eq!(result.exit_code, 1, "{:?}", result.findings);
        assert_eq!(result.findings.len(), 1, "{:?}", result.findings);
        let finding = &result.findings[0];
        assert_eq!(finding.id, "web.static-required", "{cause}: {finding:?}");
        assert_eq!(finding.message, message);
        let range = finding.range.as_ref().unwrap();
        let line = program
            .lines()
            .position(|line| line.contains("markup="))
            .unwrap();
        let row = program.lines().nth(line).unwrap();
        let start = program
            .lines()
            .take(line)
            .map(|line| line.len() + 1)
            .sum::<usize>();
        let file = app.path().file_name().unwrap().to_string_lossy();
        assert_eq!(
            *range,
            exact_diag::Range::in_text(
                format!("{file}/app.contract"),
                program,
                start + row.len() - row.trim_start().len(),
                start + row.len(),
            )
        );
        assert!(!out.exists());
    }
}

#[test]
fn row_markdown_refuses_other_row_content() {
    for (row, cause) in [
        (
            format!("{MARKDOWN}          text \"Another node\"\n"),
            "row has a second node; put it outside the Markdown loop",
        ),
        (
            format!("          if block.visible\n  {MARKDOWN}"),
            "row has a guard; put the guard outside the Markdown loop",
        ),
        (
            MARKDOWN.replace(
                "markup=\"markdown\"",
                "markup=\"markdown\" testId=block.body",
            ),
            "row has a bound property; give the Markdown text constant properties",
        ),
        (
            MARKDOWN.replace(
                "markup=\"markdown\"",
                "markup=\"markdown\" role=\"button\" press=tap",
            ),
            "row has a handler; attach the handler outside the Markdown loop",
        ),
    ] {
        refuses(
            &format!("{HEAD}{DOC}  state tapped = false\n  action tap\n    tapped = true\n  view\n    main\n      column\n        for block in doc.blocks key=block.id\n{row}"),
            cause,
        );
    }
}

#[test]
fn row_markdown_requires_a_row_key_field() {
    refuses(
        &format!("{HEAD}{DOC}  view\n    main\n      column\n        for block in doc.blocks key=1000 - block.id\n{MARKDOWN}"),
        "key is not a row field path; use a field of the Markdown row as the key",
    );
}

#[test]
fn row_markdown_names_a_component_derive() {
    let component = "component Blocks\n  props\n    answer: Document\n  derive local = answer\n  view\n    column\n      for block in local.blocks key=block.id\n        text block.body markup=\"markdown\"\n";
    refuses(
        &format!("{HEAD}{DOC}  view\n    main\n      Blocks(answer=doc)\n{component}"),
        "list comes from derive local",
    );
}

#[test]
fn row_markdown_names_the_condition_that_refuses_publication() {
    let ordinary = "  view\n    main\n      column\n";
    let row = |subject: &str| format!("        for block in {subject} key=block.id\n{MARKDOWN}");
    for (declaration, subject, cause) in [
        (
            "  state blocks: Block[] = []\n",
            "blocks",
            "list comes from state",
        ),
        (
            "  derive blocks = [Block(id=1, body=\"read\", visible=true)]\n",
            "blocks",
            "list comes from derive blocks",
        ),
        (
            DOC,
            "doc.blocks.filter(b => b.visible)",
            "list passes through a filter",
        ),
        (DOC, "doc.blocks.map(b => b)", "list uses a call"),
        (
            "  resource doc = document() when false as shape Document\n",
            "doc.blocks",
            "resource has a gate",
        ),
    ] {
        refuses(
            &format!("{HEAD}{declaration}{ordinary}{}", row(subject)),
            cause,
        );
    }
    let fetched = "source document() as shape Document\n  url \"https://reader.example/doc\"\n";
    refuses(
        &format!("{fetched}{HEAD}{DOC}{ordinary}{}", row("doc.blocks")),
        "resource answer is not baked",
    );
    refuses(
        &format!("{HEAD}{DOC}  view\n    list virtualized=true estimated-item-height=20 height=100\n      for block in doc.blocks key=block.id\n        text block.body markup=\"markdown\"\n"),
        "list is windowed",
    );
    refuses(
        &format!("{HEAD}{DOC}{ordinary}        for block in doc.blocks key=block.id\n          text `${{block.body}}!` markup=\"markdown\"\n"),
        "text is not a row field path",
    );
    refuses(
        &format!("{HEAD}{DOC}{ordinary}        match some(doc)\n          case some(answer)\n            for block in answer.blocks key=block.id\n              text block.body markup=\"markdown\"\n          case none\n            text \"Empty\"\n"),
        "list comes from a match binding",
    );
    let component = "component Blocks\n  props\n    answer: Document\n  view\n    column\n      for block in answer.blocks key=block.id\n        text block.body markup=\"markdown\"\n";
    refuses(
        &format!("{HEAD}{DOC}  view\n    main\n      Blocks(answer=doc)\n{component}"),
        "list comes from a component property",
    );
    refuses(
        &format!("{HEAD}{DOC}  view\n    main\n      for outer in doc.blocks key=outer.id\n        column\n          for block in doc.blocks key=block.id\n            text block.body markup=\"markdown\"\n"),
        "list is nested in another loop",
    );
}
