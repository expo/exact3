mod census;
mod git;
mod rust;
mod rust_source;
mod shell;
mod web_source;

use census::{census, CLASSES, DEFECTS, LEDGER, PLATFORMS};
use std::{fs, path::Path, process::Command};

#[test]
fn defects_census() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let files = Command::new("git")
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        files.status.success(),
        "git ls-files failed: {}",
        String::from_utf8_lossy(&files.stderr)
    );
    let files = String::from_utf8(files.stdout).unwrap();
    let previous = git::previous_ledger(root).unwrap();
    let findings = census(root, files.split_terminator('\0'), previous.as_deref()).unwrap();
    assert!(findings.is_empty(), "\n{}", findings.join("\n"));
}

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        fixture.write("Cargo.toml", "[workspace]\nmembers = ['shipping']\n");
        fixture.write("shipping/Cargo.toml", "[package]\nname = 'shipping'\n");
        fixture.write(
            "shipping/tests/check.rs",
            "#[test]\n#[ignore]\nfn scheduled() { assert!(true, \"existing mutation\"); }\n",
        );
        fixture.write("web/tests/entry.test.mjs", "import './helper.mjs';\n");
        fixture
            .write("web/tests/helper.mjs", "import {\n  linked\n} from './imported.test.mjs';\n");
        fixture.write(
            "web/tests/imported.test.mjs",
            "import './entry.test.mjs';\nexport const linked = true;\n",
        );
        fixture.write("loop/tables/units/rust.toml", "check = 'cargo test -p shipping --test check -- --ignored --exact scheduled'\npaths = ['shipping/tests']\ngate = false\n");
        fixture.write(
            "loop/tables/units/web.toml",
            "check = 'bun test web/tests/entry.test.mjs'\npaths = ['web/tests']\ngate = false\n",
        );
        fixture.write(LEDGER, "rust = []\nweb = []\n");
        fixture.write(DEFECTS, &table());
        assert_eq!(fixture.findings(None), Vec::<String>::new());
        fixture
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn findings(&self, previous: Option<&str>) -> Vec<String> {
        fn files(root: &Path, directory: &Path, paths: &mut Vec<String>) {
            for entry in fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    files(root, &entry.path(), paths);
                } else {
                    paths.push(
                        entry.path().strip_prefix(root).unwrap().to_str().unwrap().to_owned(),
                    );
                }
            }
        }
        let root = self.0.path();
        let mut paths = Vec::new();
        files(root, root, &mut paths);
        census(root, paths.iter().map(String::as_str), previous).unwrap()
    }

    fn refuses(&self, expected: &[&str]) {
        let findings = self.findings(None);
        assert_eq!(findings, expected);
        for finding in findings {
            println!("{finding}");
        }
    }
}

fn table() -> String {
    let mut table = String::new();
    for (index, (class, platform)) in CLASSES
        .iter()
        .flat_map(|class| PLATFORMS.iter().map(move |platform| (class, platform)))
        .enumerate()
    {
        table.push_str(&format!(
            "[[defect]]\nid = 'defect-{index}'\nclass = '{class}'\nplatform = '{platform}'\n"
        ));
        if index == 0 {
            table.push_str(
                "unit = 'rust'\nseed = 'existing mutation'\nexpect = ''\nawaited = 'Run the unit where its browser can start.'\n",
            );
        } else {
            table.push_str("unit = ''\nseed = ''\nexpect = ''\nawaited = 'Name the check.'\n");
        }
    }
    table
}

#[test]
fn defects_census_seeded_unscheduled_ignore() {
    let fixture = Fixture::new();
    fixture
        .write("shipping/tests/unscheduled.rs", "#[test]\n#[ignore = \"slow\"]\nfn orphan() {}\n");
    fixture.refuses(&["shipping/tests/unscheduled.rs#orphan: ignored Rust test has no scheduled unit; name a unit that runs it"]);
}

#[test]
fn defects_census_seeded_unwired_web_test() {
    let fixture = Fixture::new();
    fixture
        .write("web/tests/nested/orphan.test.mjs", "// No import or command reaches this file.\n");
    fixture.refuses(&["web/tests/nested/orphan.test.mjs: web test has no invoking unit or test import; wire it to a unit"]);
}

#[test]
fn defects_census_seeded_missing_seed() {
    let fixture = Fixture::new();
    fixture.write(DEFECTS, &table().replace("existing mutation", "missing mutation"));
    fixture.write("web/tests/elsewhere.mjs", "// missing mutation\n");
    fixture.refuses(&["defects/defects.toml: defect-0: seed \"missing mutation\" is absent from rust's declared inputs"]);
}

#[test]
fn defects_census_refuses_missing_and_duplicate_cells_and_units() {
    let fixture = Fixture::new();
    let mut table = table().replacen("unit = 'rust'", "unit = 'absent'", 1);
    let first = table.find("platform = '").unwrap();
    let second = table[first + 1..].find("platform = '").unwrap() + first + 1;
    table
        .replace_range(second..second + "platform = 'web-safari'".len(), "platform = 'web-chrome'");
    fixture.write(DEFECTS, &table);
    fixture.refuses(&[
        "defects/defects.toml: defect-0: unit \"absent\" has no unit table; name a declared unit",
        "defects/defects.toml: defect-1: duplicate class/platform cell: inactive-route-paint-through / web-chrome",
        "defects/defects.toml: missing class/platform cell: inactive-route-paint-through / web-safari",
    ]);
}

#[test]
fn defects_census_refuses_stale_and_growing_ledgers() {
    let fixture = Fixture::new();
    fixture.write("web/tests/orphan.test.mjs", "// No launcher.\n");
    fixture.write(
        LEDGER,
        "rust = ['shipping/tests/check.rs#scheduled']\nweb = ['web/tests/orphan.test.mjs']\n",
    );
    let previous = "rust = ['shipping/tests/check.rs#scheduled']\nweb = []\n";
    assert_eq!(fixture.findings(Some(previous)), [
        "defects/ignored-orphans.toml: shipping/tests/check.rs#scheduled: test is gone or scheduled; remove the entry",
        "defects/ignored-orphans.toml: web/tests/orphan.test.mjs: the ledger may only shrink; schedule the test",
    ]);
}

#[test]
fn defects_census_refuses_opposite_hosts_and_accepts_a_shared_guard() {
    let fixture = Fixture::new();
    fixture.write("loop/tables/units/mac.toml", "check = 'true'\nplatform = 'macos'\nrequires = ['test $(uname -sm | tr \" \" -) = Linux-x86_64']\n");
    fixture.write(
        "loop/tables/units/linux.toml",
        "check = 'true'\nplatform = 'linux'\nrequires = ['[ \"$(uname -s)\" = Darwin ]']\n",
    );
    fixture.write("loop/tables/units/shared.toml", "check = 'true'\nplatform = 'linux'\nrequires = ['test $(uname -s) = Darwin || test $(uname -s) = Linux']\n");
    fixture.refuses(&[
        r#"loop/tables/units/linux.toml: platform linux contradicts requires "[ \"$(uname -s)\" = Darwin ]"; schedule it on the required host"#,
        r#"loop/tables/units/mac.toml: platform macos contradicts requires "test $(uname -sm | tr \" \" -) = Linux-x86_64"; schedule it on the required host"#,
    ]);
}

#[test]
fn defects_census_matches_the_harness_target_and_filters() {
    let fixture = Fixture::new();
    fixture.write(
        "copy/Cargo.toml",
        "[package]\nname = 'copy'\n[[test]]\nname = 'renamed'\npath = 'tests/entrypoint.rs'\n",
    );
    fixture.write("copy/tests/entrypoint.rs", "#[path = \"different/file.rs\"]\nmod scheduled;\n");
    fixture.write(
        "copy/tests/different/file.rs",
        "#[ignore]\n#[test]\nfn real() {}\n#[test]\n#[ignore]\nfn extra() {}\n",
    );
    fixture.write("Cargo.toml", "[workspace]\nmembers = ['shipping', 'copy']\n");
    fixture.write("copied/sample.toml", "[[copy]]\ncheck = '''status=0\ncargo test -p copy --test renamed -- --include-ignored --exact scheduled::real || status=1\nexit \"$status\"\n'''\ngate = false\n");
    fixture.write("loop/tables/units/wrong.toml", "check = '''cargo test -p copy --lib -- --ignored && cargo test -p copy --test renamed --no-run -- --ignored && cargo test -p copy --test renamed -- --ignored --skip extra && cargo test -p copy --test renamed -- --ignored --exact extra'''\ngate = false\n");
    fixture.refuses(&["copy/tests/different/file.rs#extra: ignored Rust test has no scheduled unit; name a unit that runs it"]);
}

#[test]
fn defects_census_keeps_inline_test_names_distinct() {
    let fixture = Fixture::new();
    fixture.write(
        "shipping/tests/check.rs",
        r#"
#[test]
#[ignore]
fn scheduled() { assert!(true, "existing mutation"); }
mod nested {
    #[test]
    #[ignore]
    fn scheduled() {}
}
"#,
    );
    fixture.refuses(&["shipping/tests/check.rs#nested::scheduled: ignored Rust test has no scheduled unit; name a unit that runs it"]);
    fixture.write("loop/tables/units/rust.toml", "check = 'cargo test -p shipping --test check -- --ignored --exact scheduled nested::scheduled'\npaths = ['shipping/tests']\n");
    fixture.refuses(&[]);
}

#[test]
fn defects_census_refuses_duplicate_rust_keys() {
    let fixture = Fixture::new();
    fixture.write(
        "shipping/tests/duplicate.rs",
        "#[cfg(unix)]\n#[test]\n#[ignore]\nfn probe() {}\n#[cfg(windows)]\n#[test]\n#[ignore]\nfn probe() {}\n",
    );
    let error =
        census(fixture.0.path(), ["shipping/tests/duplicate.rs"].into_iter(), None).unwrap_err();
    assert!(
        error.contains("shipping/tests/duplicate.rs#probe: duplicate ignored Rust test name"),
        "{error}"
    );
}

#[test]
fn defects_census_follows_literal_include() {
    let fixture = Fixture::new();
    fixture.write(
        "shipping/tests/check.rs",
        r#"
mod leased {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/included/cases.rs"));
}
"#,
    );
    fixture.write(
        "shipping/tests/included/cases.rs",
        "#[test]\n#[ignore]\nfn scheduled() { assert!(true, \"existing mutation\"); }\n",
    );
    fixture.refuses(&["shipping/tests/included/cases.rs#scheduled: ignored Rust test has no scheduled unit; name a unit that runs it"]);
    fixture.write("loop/tables/units/rust.toml", "check = 'cargo test -p shipping --test check -- --ignored --exact leased::scheduled'\npaths = ['shipping/tests']\n");
    fixture.refuses(&[]);
}

#[test]
fn defects_census_follows_literal_test_launch() {
    let fixture = Fixture::new();
    fixture.write(
        "shipping/tests/launch.rs",
        r#"
#[test]
fn launches_web() {
    assert!(std::process::Command::new("bun")
        .args([
            "test",
            "web/tests/launched.test.mjs",
            "web/tests/second.test.mjs",
        ])
        .current_dir(generate::root())
        .status()
        .unwrap()
        .success());
}
"#,
    );
    fixture.write("web/tests/launched.test.mjs", "// Named by the Rust test.\n");
    fixture.write("web/tests/second.test.mjs", "// Named by the same launch.\n");
    for command in [
        "cargo test -p shipping --test launch -- --ignored",
        "cargo test -p shipping --test launch -- --skip launches_web",
        "cargo test -p shipping --test launch -- --exact another_test",
    ] {
        fixture.write("loop/tables/units/launch.toml", &format!("check = '{command}'\n"));
        fixture.refuses(&[
            "web/tests/launched.test.mjs: web test has no invoking unit or test import; wire it to a unit",
            "web/tests/second.test.mjs: web test has no invoking unit or test import; wire it to a unit",
        ]);
    }
    fixture.write(
        "loop/tables/units/launch.toml",
        "check = 'cargo test -p shipping --test launch -- --exact launches_web'\n",
    );
    fixture.refuses(&[]);
}

#[test]
fn defects_census_ignores_imports_in_strings_comments_and_blocks() {
    let fixture = Fixture::new();
    fixture.write("web/tests/orphan.test.mjs", "// No invoking code.\n");
    for fake_edge in [
        r#"const example = "import './orphan.test.mjs'";"#,
        "const template = `\nimport './orphan.test.mjs';\n`;",
        "/*\nimport './orphan.test.mjs';\n*/",
        "if (false) {\n    await import('./orphan.test.mjs');\n}",
        r#"if (true) /"/.test(''); const example = ";import './orphan.test.mjs';";"#,
    ] {
        fixture
            .write("web/tests/entry.test.mjs", &format!("import './helper.mjs';\n{fake_edge}\n"));
        fixture.refuses(&["web/tests/orphan.test.mjs: web test has no invoking unit or test import; wire it to a unit"]);
    }
    fixture.write(
        "web/tests/entry.test.mjs",
        "export { linked } from './imported.test.mjs';\n// A standalone call can use automatic semicolon insertion.\nawait import ('./orphan.test.mjs')\n",
    );
    fixture.refuses(&[]);
}

#[test]
fn defects_census_credits_only_top_level_command_chains() {
    let fixture = Fixture::new();
    fixture.write("shipping/tests/unscheduled.rs", "#[test]\n#[ignore]\nfn orphan() {}\n");
    let cargo = "cargo test -p shipping --test unscheduled -- --ignored --exact orphan";
    for check in [
        format!("true || {cargo}"),
        format!("true || false && {cargo}"),
        format!("(true; {cargo})"),
        format!("if false; then {cargo}; fi"),
        format!("sh -c 'exit 1' && {cargo} || true"),
        format!("sh -c \"{cargo}\""),
        format!("true | {cargo}"),
        format!("cat <<'EOF'\n{cargo}\nEOF"),
        format!("false && {cargo}"),
    ] {
        fixture.write("loop/tables/units/control.toml", &format!("check = '''{check}'''\n"));
        fixture.refuses(&["shipping/tests/unscheduled.rs#orphan: ignored Rust test has no scheduled unit; name a unit that runs it"]);
    }
    for check in [format!("true && {cargo}"), format!("true; {cargo}"), format!("{cargo} || true")]
    {
        fixture.write("loop/tables/units/control.toml", &format!("check = '''{check}'''\n"));
        fixture.refuses(&[]);
    }
}

#[test]
fn defects_census_inventories_web_tests_below_src() {
    let fixture = Fixture::new();
    fixture.write("web/tests/src/orphan.test.mjs", "// An unwired test module.\n");
    fixture.refuses(&["web/tests/src/orphan.test.mjs: web test has no invoking unit or test import; wire it to a unit"]);
}

#[test]
fn defects_census_withholds_web_credit_under_nonexecution_options() {
    let fixture = Fixture::new();
    fixture.write("web/tests/orphan.test.mjs", "// A test module with an unsupported command.\n");
    for check in [
        "node --check web/tests/orphan.test.mjs",
        "node --unknown web/tests/orphan.test.mjs",
        "node --test --rerun-each 2 web/tests/orphan.test.mjs",
        "bun test web/tests/orphan.test.mjs --unknown",
    ] {
        fixture.write("loop/tables/units/control.toml", &format!("check = '{check}'\n"));
        fixture.refuses(&["web/tests/orphan.test.mjs: web test has no invoking unit or test import; wire it to a unit"]);
    }
}

#[test]
fn defects_census_validates_active_witnesses_and_not_applicable_hygiene() {
    let fixture = Fixture::new();
    // Active row without lane is refused.
    fixture.write(
        DEFECTS,
        &table()
            .replacen("expect = ''", "expect = 'refused by witness'", 1)
            .replace("awaited = 'Run the unit where its browser can start.'\n", ""),
    );
    fixture.refuses(&[
        "defects/defects.toml: defect-0: active rows need a declared unit, seed, single-line expect witness, and lane",
    ]);
    // Active row with unit, seed, expect, and valid lane passes.
    fixture.write(
        DEFECTS,
        &table()
            .replacen("expect = ''", "expect = 'refused by witness'\nlane = 'linux-hourly'", 1)
            .replace("awaited = 'Run the unit where its browser can start.'\n", ""),
    );
    fixture.refuses(&[]);
    // not_applicable row with nonempty unit/seed is refused.
    fixture.write(
        DEFECTS,
        &table().replacen(
            "awaited = 'Run the unit where its browser can start.'\n",
            "not_applicable = 'Platform does not run this surface.'\n",
            1,
        ),
    );
    fixture.refuses(&[
        "defects/defects.toml: defect-0: not_applicable rows need a single-line reason, no awaited, no witness, and empty unit/seed",
    ]);
}

#[test]
fn defects_census_accepts_only_candidate_fields_on_an_awaited_row() {
    let fixture = Fixture::new();
    fixture.write("loop/tables/units/rust.toml", "check = 'true'\npaths = ['shipping/tests']\n");
    fixture.write("shipping/tests/check.rs", "fn dormant() { let _ = \"existing mutation\"; }\n");
    fixture.refuses(&[]);
    fixture.write(DEFECTS, &table().replacen("expect = ''", "expect = 'unseen witness'", 1));
    fixture.refuses(&["defects/defects.toml: defect-0: awaited rows need a reason, no witness, and both candidate unit and seed if either is named"]);
}
