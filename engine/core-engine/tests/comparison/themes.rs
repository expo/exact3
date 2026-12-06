//! A theme's colour entries named by text colour, through both engines: a fixed hex
//! entry is admitted wherever a literal colour is; an entry that varies, overrides a role
//! or is no hex literal is refused with the plan.
use super::generated::{compiled, Outcome, Tally};

const ENTRIES: &[&str] = &[
    "#1d4ed8  scheme=fixed",
    "#1d4ed880  scheme=fixed",
    "#1D4ED8  scheme=fixed",
    "blue  scheme=fixed",
    "#1d4ed8",
    "rgb(0 136 255 / 0.12)  scheme=fixed",
    "light-dark(#111111, #eeeeee)",
    "-exact-label",
];

/// Each use of the entry `ink`, with the node edits address when it is a field.
fn uses() -> Vec<(&'static str, String, usize)> {
    vec![
        (
            "text",
            "    text \"words\" color=\"ink\" testId=\"label\"".into(),
            0,
        ),
        (
            "inherited",
            "    column color=\"ink\"\n      text \"words\"\n      text \"more\"".into(),
            0,
        ),
        (
            "button",
            "    button color=\"ink\"\n      text \"Press\"".into(),
            0,
        ),
        (
            "field",
            "    input value=draft input=edit color=\"ink\" aria-label=\"Draft\" testId=\"label\""
                .into(),
            2,
        ),
        ("unused", "    text \"words\" testId=\"label\"".into(), 0),
    ]
}

fn plan(entry: &str, view: &str) -> Option<exact_plan::Plan> {
    let dir = tempfile::tempdir().unwrap();
    let source = format!(
        "component App\n  state draft = \"\"\n  action edit(v: string)\n    draft = v\n  view\n{view}\n"
    );
    std::fs::write(dir.path().join("app.contract"), &source).unwrap();
    let forma = format!("forma themed\n\ntheme\n  ink = {entry}\n");
    std::fs::write(dir.path().join("app.forma"), forma).unwrap();
    contract::compile_path(&dir.path().join("app.contract")).ok()
}

#[test]
fn fixed_theme_colours_publish_the_same_scene_in_both_engines() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            let mut tally = Tally::default();
            for entry in ENTRIES {
                for (name, view, edits) in uses() {
                    let outcome = match plan(entry, &view) {
                        Some(p) => compiled(p, edits, &[]),
                        None => Outcome::Uncompiled,
                    };
                    tally.note(&format!("theme\t{name}\t{entry}"), outcome);
                }
            }
            println!("{}", tally.lines);
            let failures = tally.check("theme", 0);
            assert!(failures.is_empty(), "{}", failures.join("\n"));
            let held = tally.equal + tally.unit;
            assert!(held >= 35, "{held} theme cases equal or within the unit");
            let contextual: usize = tally
                .refused
                .iter()
                .filter(|(keys, _)| keys.contains("theme.contextual"))
                .map(|(_, n)| n)
                .sum();
            assert!(contextual >= 4, "{:?}", tally.refused);
            // Each case's outcome by name, so that no admitted case trades for another.
            let pinned: Vec<String> = tally
                .lines
                .lines()
                .map(|l| {
                    let mut f = l.splitn(4, '\t');
                    let (_, name, entry) = (f.next(), f.next().unwrap(), f.next().unwrap());
                    let rest = f.next().unwrap_or("");
                    let (class, detail) = rest.split_once('\t').unwrap_or((rest, ""));
                    let detail = if class == "refused" { detail } else { "" };
                    format!("{name}\t{entry}\t{class} {detail}")
                        .trim()
                        .to_string()
                })
                .collect();
            // Regenerate themes.tsv only on a cause.
            super::super::ledger::check_ledger(&pinned.join("\n"), include_str!("themes.tsv"))
                .unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}
