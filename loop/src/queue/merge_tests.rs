use super::tests::{setup, submit};
use super::*;

#[test]
fn squash_uses_configured_operator_identity() {
    let (repo, options, _) = setup();
    repo.command(&[
        "git",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "user.name=Candidate",
        "commit",
        "--amend",
        "--reset-author",
        "--no-edit",
        "-q",
    ]);
    repo.command(&["git", "config", "user.name", "Operator"]);
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let identity = git(repo.directory.path(), &["show", "-s", "--format=%an|%cn", "main"]).unwrap();
    assert_eq!(identity, "Operator|Operator");
}

#[test]
fn unit_files_merge_in_both_parent_orders() {
    let attributes =
        fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../.gitattributes")).unwrap();
    let a = "loop/tables/units/leaf-check.toml";
    let b = "loop/tables/units/spare-check.toml";
    let original = "check = 'true'\n\ngate = false\n\npaths = ['leaf']\n\nreason = 'original'\n";
    let reason = original.replace("'original'", "'changed'");
    let paths = original.replace("['leaf']", "['spare']");
    let measured = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tables/units/loop-operation.toml"
    ))
    .unwrap();
    let command = measured.replace("--test operation", "--test operation --no-fail-fast");
    let reading = measured.lines().find(|line| line.starts_with("measured_ms = ")).unwrap();
    let remeasured = measured.replace(reading, &format!("{reading}0"));
    assert_ne!(command, measured);
    assert_ne!(remeasured, measured);
    let spare = original.replace("check = 'true'", "check = 'true # spare'");
    for (base, left, right, conflict, count) in [
        (measured.as_str(), Some((a, &*command)), Some((a, &*remeasured)), true, 0),
        ("", Some((a, original)), Some((b, &*spare)), false, 2),
        (original, Some((a, &*reason)), None, true, 0),
        (
            original,
            Some((a, &*reason)),
            Some((a, &*paths.replace("'original'", "'other'"))),
            true,
            0,
        ),
        (original, Some((a, &*reason)), Some((a, &*paths)), false, 1),
    ] {
        let repo = crate::tests::Repo::new();
        let root = repo.directory.path();
        repo.write(".gitattributes", &attributes);
        if !base.is_empty() {
            repo.write(a, base);
        }
        repo.commit();
        for (name, change) in [("left", left), ("right", right)] {
            repo.command(&["git", "checkout", "-qb", name, "main"]);
            if let Some((file, text)) = change {
                repo.write(file, text);
            } else {
                repo.command(&["git", "rm", a]);
            }
            repo.commit();
        }
        for (first, second) in [("left", "right"), ("right", "left")] {
            repo.command(&["git", "checkout", "-q", first]);
            let source = git(root, &["rev-parse", first]).unwrap();
            let queue = capture(
                root,
                &["git", "merge-tree", "--write-tree", first, second],
                &[("GIT_ATTR_SOURCE", Path::new(&source))],
                None,
            );
            let merge = git(root, &["-c", "commit.gpgsign=false", "merge", "--no-commit", second]);
            assert_eq!(queue.is_err(), conflict, "{queue:?}");
            assert_eq!(merge.is_err(), conflict, "{merge:?}");
            if !conflict {
                assert_eq!(queue.unwrap().trim(), git(root, &["write-tree"]).unwrap());
                let units = crate::units::Units::load(root, None).unwrap();
                let actual: Vec<_> = units.units.iter().filter(|u| !u.gate()).collect();
                assert_eq!(actual.len(), count);
                assert_eq!(actual[0].id, "leaf-check");
                if count == 1 {
                    assert_eq!(actual[0].paths, ["spare"]);
                    assert!(fs::read_to_string(root.join(a)).unwrap().contains("'changed'"));
                } else {
                    assert_eq!(actual[1].id, "spare-check");
                }
            }
            repo.command(&["git", "merge", "--abort"]);
        }
    }
}
