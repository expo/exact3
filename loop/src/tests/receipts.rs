use super::*;

pub(crate) fn fixture(block: bool) -> Repo {
    let repo = Repo::new();
    repo.write("data/leaf.txt", "input\n");
    repo.write_units(&format!(
        r#"---
check = "test -s leaf/src/lib.rs"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["data/leaf.txt"]
---
check = "test -s app/src/lib.rs"
gate = true
budget_ms = 1000
package = "app"
block_on_dependency_change = {block}
---
check = "true"
gate = false
package = "spare"
"#
    ));
    repo.commit();
    repo
}

pub(crate) fn all(repo: &Repo) -> Verdict {
    let mut options = repo.options();
    options.all = true;
    let verdict = gate(&options);
    assert!(verdict.passed, "{verdict:?}");
    verdict
}

fn reuse(verdict: &Verdict) -> Vec<bool> {
    let mut passes: Vec<_> = verdict.passed_units.iter().collect();
    passes.sort_by_key(|p| &p.unit);
    passes.iter().map(|p| p.reused).collect()
}

#[test]
fn disjoint_inputs_invalidate_only_their_reader() {
    let repo = fixture(false);
    assert_eq!(reuse(&all(&repo)), [false, false]);
    repo.write("leaf/src/lib.rs", &format!("{PASSING}\n"));
    assert_eq!(reuse(&all(&repo)), [false, true]);
}

#[test]
fn unread_prose_and_another_package_reuse_both_receipts() {
    let repo = fixture(false);
    all(&repo);
    for path in ["notes.md", "spare/untracked.txt"] {
        repo.write(path, "unread\n");
        assert_eq!(reuse(&all(&repo)), [true, true], "{path}");
        repo.command(&["git", "add", path]);
        assert_eq!(reuse(&all(&repo)), [true, true], "staged {path}");
    }
}

#[test]
fn undeclared_nonprose_invalidates_every_receipt() {
    undeclared("shared/input.txt");
}

#[test]
fn an_unnamed_local_dependency_invalidates_every_receipt() {
    undeclared("spare/src/lib.rs");
}

fn undeclared(path: &str) {
    let repo = fixture(false);
    if path.starts_with("spare/") {
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = ['leaf', 'app']\nexclude = ['spare']\nresolver = '2'\n",
        );
        repo.write("leaf/Cargo.toml", "[package]\nname = 'leaf'\nversion = '0.1.0'\nedition = '2021'\n[dependencies]\nspare = { path = '../spare' }\n");
        let table = repo.units_text();
        repo.write_units(table.rsplit_once("---").unwrap().0);
    }
    repo.write(path, "before\n");
    repo.command(&["cargo", "generate-lockfile", "--offline"]);
    repo.commit();
    assert_eq!(reuse(&all(&repo)), [false, false]);
    repo.write(path, "after\n");
    let changed = repo.gate();
    assert!(changed.passed, "{changed:?}");
    assert!(changed.widened.is_some(), "{changed:?}");
    assert_eq!(reuse(&changed), [false, false], "{path}");
    assert_eq!(reuse(&repo.gate()), [true, true]);
}

#[test]
fn a_clone_reuses_identical_inputs_but_refuses_a_byte_change() {
    let repo = fixture(false);
    all(&repo);
    let clone = tempfile::tempdir().unwrap();
    repo.command(&[
        "git",
        "clone",
        "-q",
        repo.directory.path().to_str().unwrap(),
        clone.path().to_str().unwrap(),
    ]);
    crate::test_environment::isolate_cargo(clone.path());
    let mut options = repo.options();
    options.root = clone.path().into();
    options.all = true;
    let first = gate(&options);
    assert!(first.passed, "{first:?}");
    assert_eq!(reuse(&first), [true, true]);
    fs::write(clone.path().join("leaf/src/lib.rs"), format!("{PASSING}\n")).unwrap();
    let changed = gate(&options);
    assert!(changed.passed, "{changed:?}");
    assert_eq!(reuse(&changed), [false, true]);
}

#[test]
fn dependencies_invalidate_only_when_the_unit_blocks_on_them() {
    for block in [false, true] {
        let repo = fixture(block);
        all(&repo);
        repo.write("data/leaf.txt", "changed declared dependency input\n");
        assert_eq!(reuse(&all(&repo)), [false, true]);
        let selected = repo.gate();
        assert!(selected.passed, "{selected:?}");
        assert_eq!(selected.passed_units.len(), 1);
        repo.write("leaf/edit.txt", "changed dependency directory\n");
        if !block {
            // A package-directory change lists the nonblocking dependent hourly.
            let selected = repo.gate();
            assert_eq!(selected.passed_units.len(), 1, "{selected:?}");
            assert!(selected.hourly.iter().any(|u| u.command.contains("app/src")));
            assert_eq!(reuse(&all(&repo)), [true, true]);
        } else {
            let selected = repo.gate();
            assert!(selected.passed, "{selected:?}");
            assert_eq!(reuse(&selected), [false, false]);
        }
    }
}

#[test]
fn a_control_file_invalidates_every_receipt() {
    let repo = fixture(false);
    all(&repo);
    repo.write(".cargo/config.toml", "[net]\noffline = true\n");
    assert_eq!(reuse(&all(&repo)), [false, false]);
}

#[test]
fn a_dot_path_invalidates_on_an_unread_change() {
    let repo = fixture(false);
    let table = repo.units_text();
    repo.write_units(&table.replace("data/leaf.txt", "."));
    repo.commit();
    all(&repo);
    repo.write("notes.md", "changed\n");
    assert_eq!(reuse(&all(&repo)), [false, true]);
}

#[test]
fn untracked_inputs_and_mode_changes_invalidate_the_reader() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture(false);
    repo.command(&["git", "config", "core.filemode", "true"]);
    all(&repo);
    repo.write("leaf/untracked.txt", "new input\n");
    assert_eq!(reuse(&all(&repo)), [false, true]);
    fs::set_permissions(
        repo.directory.path().join("leaf/src/lib.rs"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_eq!(reuse(&all(&repo)), [false, true]);
}

#[test]
fn the_queue_reuses_worktree_receipts_after_an_unrelated_main_change() {
    let repo = fixture(false);
    let owners: String = [
        ".gitignore",
        "Cargo.toml",
        "Cargo.lock",
        "leaf",
        "app",
        "spare",
        "data",
        "loop",
        "owners.toml",
        "notes.md",
    ]
    .iter()
    .map(|p| format!("[[owner]]\npath = {p:?}\nowner = \"fixture\"\n"))
    .collect();
    repo.write("owners.toml", &owners);
    repo.commit();
    repo.command(&["git", "checkout", "-qb", "lane/fixture"]);
    repo.write("leaf/edit.txt", "lane input\n");
    repo.write("app/edit.txt", "lane input\n");
    repo.commit();
    assert_eq!(reuse(&all(&repo)), [false, false]);
    let other = tempfile::tempdir().unwrap();
    repo.command(&["git", "worktree", "add", "--detach", other.path().to_str().unwrap(), "main"]);
    fs::write(other.path().join("notes.md"), "unrelated main input\n").unwrap();
    for args in
        [vec!["add", "."], vec!["-c", "commit.gpgsign=false", "commit", "-qm", "Prose holds."]]
    {
        let mut git = vec!["git", "-C", other.path().to_str().unwrap()];
        git.extend(args);
        repo.command(&git);
    }
    let parent = process::capture(other.path(), &["git", "rev-parse", "HEAD"], &[], None).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", parent.trim()]);
    repo.command(&["git", "worktree", "remove", other.path().to_str().unwrap()]);
    let result = crate::queue::submit_fixture(&crate::queue::SubmitOptions {
        root: repo.directory.path().into(),
        branch: "lane/fixture".into(),
        message: "The package inputs hold.".into(),
        owner: "fixture".into(),
        owner_override: None,
        cache: repo.cache.path().into(),
        deny: Some(repo.cache.path().join("deny.txt")),
    });
    assert!(result.passed, "{result:?}");
    assert_eq!(result.cost.units_run, 0, "{result:?}");
    assert_eq!(result.cost.units_reused, 2, "{result:?}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(result.qualification.unwrap()).unwrap()).unwrap();
    assert_eq!(record["cost"]["units_run"], 0);
    assert!(record["wall_ms"].is_u64(), "{record}");
    assert_eq!(
        process::capture(repo.directory.path(), &["git", "rev-parse", "main"], &[], None)
            .unwrap()
            .trim(),
        result.landed.unwrap()
    );
}

#[test]
fn a_tool_version_change_invalidates_the_receipt() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture(false);
    repo.write("leaf/edit.txt", "select the reader\n");
    let bin = repo.cache.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let os = if cfg!(target_os = "macos") { "sw_vers" } else { "uname" };
    let tools =
        if cfg!(target_os = "macos") { vec!["bun", os, "xcodebuild"] } else { vec!["bun", os] };
    for tool in &tools {
        let path = bin.join(tool);
        fs::write(&path, "#!/bin/sh\nprintf 'fixture-v1\\nBuild version fixture-v1\\n'\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = || {
        let output = command(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::signal_child_gate", "--nocapture"])
            .env("LOOP_SIGNAL_ROOT", repo.directory.path())
            .env("LOOP_SIGNAL_CACHE", repo.cache.path())
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(bin.clone())
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        let stdout = String::from_utf8(output.stdout).unwrap();
        stdout
            .lines()
            .filter_map(|line| line.find('{').map(|at| &line[at..]))
            .find_map(|line| serde_json::from_str::<Verdict>(line).ok())
            .expect("the child gate prints its JSON verdict, including beside test progress")
    };
    assert_eq!(reuse(&run()), [false]);
    assert_eq!(reuse(&run()), [true]);
    let mut stale = Vec::new();
    for tool in tools {
        fs::write(bin.join(tool), "#!/bin/sh\nprintf 'fixture-v1\\nBuild version fixture-v2\\n'\n")
            .unwrap();
        if reuse(&run()) != [false] {
            stale.push(tool);
        }
        assert_eq!(reuse(&run()), [true], "{tool}");
    }
    if cfg!(target_os = "macos") {
        fs::write(bin.join("xcodebuild"), "#!/bin/sh\nexit 1\n").unwrap();
        if reuse(&run()) != [false] {
            stale.push("absent xcodebuild");
        }
        assert_eq!(reuse(&run()), [true]);
    }
    assert!(stale.is_empty(), "stale receipts for {stale:?}");
}

#[test]
fn a_shared_command_runs_once_and_receipts_cover_each_units_inputs() {
    for check in ["true", "false"] {
        let repo = fixture(false);
        let table = repo.units_text();
        repo.write_units(
            &table
                .replace("test -s leaf/src/lib.rs", check)
                .replace("test -s app/src/lib.rs", check),
        );
        repo.commit();
        let mut options = repo.options();
        options.all = true;
        let result = gate(&options);
        assert_eq!(result.passed, check == "true", "{result:?}");
        assert_eq!(result.cost.units_run, 1, "{result:?}");
        if check == "true" {
            assert_eq!(repo.receipts(), 2);
            assert_eq!(reuse(&all(&repo)), [true, true]);
        } else {
            assert_eq!(repo.receipts(), 0);
            assert_eq!(result.failures.len(), 2, "{result:?}");
        }
    }
}

#[test]
fn a_copy_source_and_each_readers_declarations_are_inputs() {
    let repo = fixture(false);
    let copy = "[[copy]]\ncheck = 'test -s data/leaf.txt'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['data/leaf.txt']\n";
    repo.write("copied/leaf.toml", copy);
    repo.commit();
    all(&repo);
    repo.write("data/leaf.txt", "changed input declared by both readers\n");
    let changed = all(&repo);
    assert_eq!(changed.cost.units_run, 2, "{changed:?}");
    assert_eq!(changed.cost.units_reused, 1, "{changed:?}");
    repo.write("copied/leaf.toml", &format!("# source changed\n{copy}"));
    let changed = all(&repo);
    // Comments do not change the row the command reads.
    assert_eq!(changed.cost.units_run, 0, "{changed:?}");
    assert_eq!(changed.cost.units_reused, 3, "{changed:?}");
    let table = fs::read_to_string(repo.directory.path().join("copied/leaf.toml")).unwrap();
    repo.write("copied/leaf.toml", &table.replace("1000", "1100"));
    let changed = all(&repo);
    assert_eq!(changed.cost.units_run, 1, "{changed:?}");
    assert_eq!(changed.cost.units_reused, 2, "{changed:?}");
}

#[test]
fn a_worktree_deletion_and_its_index_removal_invalidate_the_reader() {
    let repo = fixture(false);
    repo.write("leaf/input.txt", "tracked input\n");
    repo.commit();
    all(&repo);
    fs::remove_file(repo.directory.path().join("leaf/input.txt")).unwrap();
    assert_eq!(reuse(&all(&repo)), [false, true]);
    repo.command(&["git", "add", "leaf/input.txt"]);
    assert_eq!(reuse(&all(&repo)), [false, true]);
    assert_eq!(reuse(&all(&repo)), [true, true]);
}

#[test]
fn a_declared_ignored_input_does_not_change_the_candidate_tree() {
    let repo = fixture(false);
    let input = "target/source/input.txt";
    let table = repo
        .units_text()
        .replace("test -s leaf/src/lib.rs", &format!("test -s {input}"))
        .replace("paths = [\"data/leaf.txt\"]", "paths = [\"data/leaf.txt\", \"target/source\"]")
        .replace("package = \"app\"", "package = \"app\"\npaths = [\".\"]");
    repo.write_units(&table);
    repo.commit();
    let root = repo.directory.path();
    let base = process::capture(root, &["git", "rev-parse", "HEAD"], &[], None).unwrap();
    repo.write("data/leaf.txt", "candidate edit\n");
    repo.commit();
    let clean = tempfile::tempdir().unwrap();
    repo.command(&["git", "clone", "-q", ".", clean.path().to_str().unwrap()]);
    let (integration, _) = crate::gate::tree_id(clean.path(), None).unwrap();

    repo.write(input, "installed\n");
    let mut options = repo.options();
    options.base = base.trim().to_string();
    let verdict = gate(&options);
    assert!(verdict.passed, "{verdict:?}");
    assert_eq!(
        (&verdict.changed[..], verdict.tree.as_deref()),
        (&["data/leaf.txt".to_string()][..], Some(integration.as_str())),
        "changed paths and integration tree must agree with the candidate commit"
    );
    assert_eq!(reuse(&verdict), [false, false]);
    assert_eq!(reuse(&gate(&options)), [true, true]);
    repo.write(input, "updated\n");
    let changed_input = gate(&options);
    assert!(changed_input.passed, "{changed_input:?}");
    assert_eq!(reuse(&changed_input), [false, true]);
    assert_eq!(reuse(&gate(&options)), [true, true]);

    let installed_only = repo.gate();
    assert!(installed_only.passed, "{installed_only:?}");
    assert!(installed_only.changed.is_empty());
    assert!(installed_only.passed_units.is_empty());

    repo.write("leaf/untracked.txt", "untracked\n");
    let untracked = repo.gate();
    assert!(untracked.passed, "{untracked:?}");
    assert_eq!(untracked.changed, ["leaf/untracked.txt"]);
    assert_ne!(untracked.tree.as_deref(), Some(integration.as_str()));
    fs::remove_file(root.join("leaf/untracked.txt")).unwrap();

    repo.command(&["git", "add", "-f", input]);
    repo.commit();
    repo.write(input, "tracked edit\n");
    let tracked = repo.gate();
    assert!(tracked.passed, "{tracked:?}");
    assert_eq!(tracked.changed, [input]);
}

#[test]
fn a_unit_that_changes_its_declared_ignored_input_earns_no_receipt() {
    let repo = fixture(false);
    let input = "target/source/input.txt";
    let table = repo
        .units_text()
        .replace("test -s leaf/src/lib.rs", &format!("printf changed > {input}"))
        .replace("paths = [\"data/leaf.txt\"]", "paths = [\"data/leaf.txt\", \"target/source\"]");
    repo.write_units(&table);
    repo.commit();
    repo.write("data/leaf.txt", "candidate edit\n");
    repo.write(input, "installed\n");

    let verdict = repo.gate();
    assert!(!verdict.passed, "{verdict:?}");
    assert_eq!(verdict.changed, ["data/leaf.txt"]);
    assert_eq!(verdict.failures.len(), 1, "{verdict:?}");
    assert_eq!(verdict.failures[0].unit, "tree-changed");
    assert!(verdict.failures[0].reason.contains(input), "{verdict:?}");
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn a_unit_cannot_write_another_blocking_rows_ignored_input() {
    let repo = Repo::new();
    let input = "target/generated/input.txt";
    repo.write(input, "settled\n");
    repo.write_units(&format!(
        "---\ncheck = 'printf changed > {input}'\ngate = true\nbudget_ms = 1000\npackage = 'app'\n---\ncheck = 'grep -qx settled {input}'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['{input}']\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    ));
    repo.commit();
    repo.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");

    let verdict = repo.gate();
    assert!(!verdict.passed, "{verdict:?}");
    assert_eq!(verdict.cost.units_run, 1, "{verdict:?}");
    assert_eq!(verdict.unit_times[0].unit, "row-000", "{verdict:?}");
    assert!(
        verdict.failures.iter().any(|f| f.unit == "tree-changed" && f.reason.contains(input)),
        "{verdict:?}"
    );
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn ignored_descendants_are_inputs_of_a_declared_directory() {
    let repo = Repo::new();
    repo.write(".gitignore", "target/\ndata/readings/\n");
    repo.write("data/tracked.txt", "tracked\n");
    repo.write("data/readings/ignored.txt", "settled\n");
    repo.write_units("---\ncheck = 'grep -qx settled data/readings/ignored.txt'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['data']\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    repo.commit();
    assert_eq!(all(&repo).cost.units_run, 1);
    assert_eq!(all(&repo).cost.units_reused, 1);
    let path = "data/readings/ignored.txt";
    let mut options = repo.options();
    options.all = true;
    for text in [Some("stale\n"), None] {
        if let Some(text) = text {
            repo.write(path, text);
        } else {
            fs::remove_file(repo.directory.path().join(path)).unwrap();
        }
        let result = gate(&options);
        assert_eq!(result.cost.units_reused, 0, "stale receipt after editing {path}");
        assert_eq!(result.cost.units_run, 1, "{result:?}");
        assert!(!result.passed, "{result:?}");
        assert_eq!(repo.receipts(), 1);
    }
    repo.write(path, "settled\n");
    assert_eq!(all(&repo).cost.units_reused, 1);
}

#[test]
fn ignored_links_require_a_fingerprinted_target_for_the_reader() {
    use std::os::unix::fs::symlink;

    let mut missed = Vec::new();
    for location in ["outside", "unlisted", "another reader"] {
        let repo = Repo::new();
        let outside = tempfile::tempdir().unwrap();
        let root = repo.directory.path();
        let link = "target/installed/link.txt";
        let target = match location {
            "outside" => outside.path().join("input.txt"),
            "unlisted" => root.join("target/input.txt"),
            _ => root.join("app/input.txt"),
        };
        fs::create_dir_all(root.join("target/installed")).unwrap();
        fs::write(&target, "settled\n").unwrap();
        repo.write_units(&format!(
            "---\ncheck = 'grep -qx settled {link}'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['{link}']\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
        ));
        repo.commit();
        symlink(&target, root.join(link)).unwrap();

        let mut options = repo.options();
        options.all = true;
        let first = gate(&options);
        fs::write(target, "changed\n").unwrap();
        let second = gate(&options);
        for verdict in [&first, &second] {
            if verdict.passed
                || verdict.cost.units_run != 0
                || verdict.cost.units_reused != 0
                || !verdict.failures.iter().any(|f| f.reason.contains(link))
            {
                missed.push(format!(
                    "{location}: passed = {}, ran = {}, reused = {}, failures = {:?}",
                    verdict.passed,
                    verdict.cost.units_run,
                    verdict.cost.units_reused,
                    verdict.failures
                ));
            }
        }
        if repo.receipts() > 0 {
            missed.push(format!("{location}: wrote {} receipts", repo.receipts()));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn an_ignored_link_keys_a_readers_resolved_file() {
    use std::os::unix::fs::symlink;

    let repo = Repo::new();
    let root = repo.directory.path();
    repo.write("leaf/settled.txt", "settled\n");
    repo.write("leaf/stale.txt", "stale\n");
    let link = "target/installed/link.txt";
    let choice = root.join("target/installed/choice.txt");
    fs::create_dir_all(choice.parent().unwrap()).unwrap();
    symlink("../../leaf/settled.txt", &choice).unwrap();
    symlink("choice.txt", root.join(link)).unwrap();
    let write_check = |check: &str| {
        repo.write_units(&format!(
            "---\ncheck = '{check}'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['{link}']\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
        ));
    };
    let check = format!("grep -qx settled {link}");
    write_check(&check);
    repo.commit();
    assert_eq!(all(&repo).cost.units_run, 1);
    assert_eq!(all(&repo).cost.units_reused, 1);

    fs::remove_file(&choice).unwrap();
    symlink("../../leaf/stale.txt", &choice).unwrap();
    let mut options = repo.options();
    options.all = true;
    let verdict = gate(&options);
    assert_eq!(verdict.cost.units_reused, 0, "stale receipt after resolving to another file");
    assert_eq!(verdict.cost.units_run, 1, "{verdict:?}");
    assert!(!verdict.passed, "{verdict:?}");
    assert_eq!(repo.receipts(), 1);

    fs::remove_file(&choice).unwrap();
    symlink("../../leaf/settled.txt", &choice).unwrap();
    write_check(&format!("{check} && ln -sfn ../../leaf/stale.txt target/installed/choice.txt"));
    let changed = gate(&options);
    assert_eq!(changed.cost.units_run, 1, "{changed:?}");
    assert!(!changed.passed, "{changed:?}");
    assert!(
        changed.failures.iter().any(|f| f.unit == "tree-changed" && f.reason.contains(link)),
        "{changed:?}"
    );
    assert_eq!(repo.receipts(), 1);
}

#[test]
fn ignored_workspace_control_files_key_cargo_readers() {
    let repo = Repo::new();
    let path = ".cargo/config.toml";
    let config = |setting: &str| format!("[env]\nFIXTURE_COMPILER_SETTING = {setting:?}\n");
    repo.write(".gitignore", "target/\n/.cargo/\n");
    repo.write(path, &config("settled"));
    repo.write(
        "app/src/lib.rs",
        "#[test] fn takes_setting() { assert_eq!(env!(\"FIXTURE_COMPILER_SETTING\"), \"settled\", \"fixture compiler setting\"); }\n",
    );
    repo.write_units(
        "---\ncheck = 'true # captures config'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['.cargo']\n---\ncheck = 'cargo test -p app'\ngate = true\nbudget_ms = 1000\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    repo.commit();
    assert_eq!(all(&repo).cost.units_run, 2);
    assert_eq!(all(&repo).cost.units_reused, 2);

    repo.write(path, &config("changed"));
    let mut options = repo.options();
    options.all = true;
    let verdict = gate(&options);
    assert_eq!(verdict.cost.units_reused, 0, "stale Cargo receipt: {:?}", verdict.cost);
    assert_eq!(verdict.cost.units_run, 2, "{verdict:?}");
    assert!(
        verdict.failures.iter().any(|f| f.reason.contains("fixture compiler setting")),
        "{verdict:?}"
    );
}

#[test]
fn ignored_tables_key_whole_table_readers() {
    let repo = Repo::new();
    let unit = "loop/tables/units/local.toml";
    let copy = "copied/local.toml";
    let unit_row = "check = 'true # installed'\ngate = false\npaths = ['leaf/src/lib.rs']\n";
    repo.write(".gitignore", &format!("target/\n/{unit}\n/{copy}\n"));
    repo.write_units(&format!(
        "---\ncheck = 'true # captures tables'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['{unit}', '{copy}']\n---\ncheck = 'grep -q settled {unit} && grep -q settled {copy}'\ngate = true\nbudget_ms = 1000\nwhole_tables = true\npaths = ['leaf/src/lib.rs']\n---\ncheck = 'true # app'\ngate = false\npackage = 'app'\n---\ncheck = 'true # spare'\ngate = false\npackage = 'spare'\n",
    ));
    let unit_table = format!("{unit_row}# settled\n");
    let copy_table = "fixture = 'settled'\n";
    repo.write(unit, &unit_table);
    repo.write(copy, copy_table);
    repo.commit();
    assert_eq!(all(&repo).cost.units_run, 2);
    assert_eq!(all(&repo).cost.units_reused, 2);

    let mut options = repo.options();
    options.all = true;
    let mut missed = Vec::new();
    for (path, original) in [(unit, unit_table.as_str()), (copy, copy_table)] {
        repo.write(path, &original.replace("settled", "changed"));
        let verdict = gate(&options);
        if !verdict.failures.iter().any(|f| f.unit == "row-001" && f.reason.contains("unit-failed"))
        {
            missed.push(format!("{path}: {:?}, failures = {:?}", verdict.cost, verdict.failures));
        }
        repo.write(path, original);
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn tracked_and_unignored_symlink_targets_and_package_ignored_files_key_receipts() {
    use std::os::unix::fs::symlink;

    // 1. Tracked and unignored symlinks must validate and fingerprint their target's bytes.
    let repo = Repo::new();
    let root = repo.directory.path();
    repo.write("data/target.txt", "settled\n");
    symlink("../data/target.txt", root.join("leaf/tracked-link.txt")).unwrap();
    repo.write_units(
        "---\ncheck = 'grep -qx settled leaf/tracked-link.txt'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\npaths = ['data/target.txt']\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    repo.commit();
    assert_eq!(all(&repo).cost.units_run, 1);
    assert_eq!(all(&repo).cost.units_reused, 1);

    // Editing the symlink target must invalidate the tracked symlink reader's receipt.
    repo.write("data/target.txt", "broken\n");
    let mut options = repo.options();
    options.all = true;
    let edited = gate(&options);
    assert!(!edited.passed, "{edited:?}");
    assert_eq!(edited.cost.units_reused, 0, "stale receipt after symlink target edit");
    assert_eq!(edited.cost.units_run, 1);
    repo.write("data/target.txt", "settled\n");
    assert_eq!(all(&repo).cost.units_reused, 1);

    // A tracked symlink pointing to an undeclared target must be refused rather than silently
    // fingerprinting only the literal link text.
    repo.write("app/secret.txt", "settled\n");
    symlink("../app/secret.txt", root.join("leaf/unlisted-link.txt")).unwrap();
    repo.commit();
    let refused = gate(&options);
    assert!(!refused.passed, "{refused:?}");
    assert!(
        refused.failures.iter().any(|f| f.reason.contains("leaf/unlisted-link.txt")),
        "{refused:?}"
    );
    fs::remove_file(root.join("leaf/unlisted-link.txt")).unwrap();
    repo.command(&["git", "rm", "-q", "leaf/unlisted-link.txt"]);
    repo.commit();

    // 2. Ignored files inside a blocking unit's package directory (with no explicit `paths`)
    //    must enter Snapshot::extra, key receipts, and trip tree-changed on mutation.
    let pkg_repo = Repo::new();
    pkg_repo.write(".gitignore", "target/\nleaf/ignored.txt\n");
    pkg_repo.write("leaf/ignored.txt", "settled\n");
    pkg_repo.write_units(
        "---\ncheck = 'grep -qx settled leaf/ignored.txt'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    pkg_repo.commit();
    assert_eq!(all(&pkg_repo).cost.units_run, 1);
    assert_eq!(all(&pkg_repo).cost.units_reused, 1);

    pkg_repo.write("leaf/ignored.txt", "broken\n");
    let mut pkg_opts = pkg_repo.options();
    pkg_opts.all = true;
    let broken = gate(&pkg_opts);
    assert!(!broken.passed, "{broken:?}");
    assert_eq!(
        broken.cost.units_reused, 0,
        "stale receipt after editing ignored file in blocking package directory"
    );
    assert_eq!(broken.cost.units_run, 1);
}
