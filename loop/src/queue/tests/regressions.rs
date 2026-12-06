use super::*;

fn trust_units(repo: &Repo) {
    let table = fs::read_to_string(repo.directory.path().join("owners.toml")).unwrap();
    repo.write(
        "owners.toml",
        &table
            .replace("path = \"loop\"\nowner = \"fixture\"", "path = \"loop\"\nowner = \"table\""),
    );
    repo.write("loop/tables/units/global.toml", "check = 'true'\ngate = false\npaths = ['leaf']\n");
    repo.commit();
    let base = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &base]);
}

fn unit(package: &str, check: &str) -> String {
    format!("package='{package}'\ncheck='{check}'\ngate=true\nbudget_ms=1000\n")
}

#[test]
fn unowned_path_can_land_with_recorded_override_and_new_owner() {
    let (repo, mut options, _) = setup();
    let table = fs::read_to_string(repo.directory.path().join("owners.toml")).unwrap();
    repo.write("new/value.txt", "new\n");
    repo.write("owners.toml", &format!("{table}\n[[owner]]\npath='new'\nowner='fixture'\n"));
    repo.commit();
    let refused = submit(&options);
    assert!(refused.failures[0].reason.starts_with("ownership:"), "{refused:?}");
    options.owner_override = Some("The new directory receives its first owner.".into());
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(result.qualification.unwrap()).unwrap()).unwrap();
    assert!(
        record["overridden_rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r.as_str().unwrap().contains("new/value.txt")),
        "{record}"
    );
    assert_eq!(record["owner_override"], options.owner_override.unwrap());
}

#[test]
fn removed_package_row_uses_the_main_manifest() {
    let (repo, options, _) = setup();
    repo.write("loop/tables/units/package-test.toml", &unit("spare", "cargo test -p spare"));
    trust_units(&repo);
    repo.write("Cargo.toml", "[workspace]\nmembers=['leaf','app']\nresolver='2'\n");
    repo.command(&["git", "rm", "-qr", "spare"]);
    repo.command(&["git", "rm", "loop/tables/units/package-test.toml"]);
    repo.command(&["cargo", "generate-lockfile", "--offline"]);
    repo.commit();
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert!(
        result
            .authorized_rows
            .iter()
            .any(|r| r
                == "loop/tables/units/package-test.toml: owners.toml row spare allows fixture"),
        "{result:?}"
    );
}

#[test]
fn branch_only_package_resolves_without_callers_manifest() {
    let (repo, options, _) = setup();
    trust_units(&repo);
    repo.write("spare/new/Cargo.toml", "[package]\nname='new-package'\nversion='0.1.0'\n");
    repo.write("spare/new/src/lib.rs", "pub fn value() {}\n");
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers=['leaf','app','spare','spare/new']\nresolver='2'\n",
    );
    repo.write(
        "loop/tables/units/package-test.toml",
        &unit("new-package", "cargo test -p new-package"),
    );
    repo.command(&["cargo", "generate-lockfile", "--offline"]);
    repo.commit();
    let base = git(repo.directory.path(), &["rev-parse", "main"]).unwrap();
    repo.command(&["git", "checkout", "--detach", &base]);
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert!(
        result
            .authorized_rows
            .iter()
            .any(|r| r.contains("package-test.toml: owners.toml row spare allows fixture")),
        "{result:?}"
    );
}

#[test]
fn dirty_caller_manifest_cannot_reassign_a_foreign_package_row() {
    let (repo, options, _) = setup();
    let owners = fs::read_to_string(repo.directory.path().join("owners.toml"))
        .unwrap()
        .replace("path = \"spare\"\nowner = \"fixture\"", "path = \"spare\"\nowner = \"foreign\"");
    repo.write("owners.toml", &owners);
    repo.write("loop/tables/units/package-test.toml", &unit("spare", "cargo test -p spare"));
    trust_units(&repo);
    repo.write("loop/tables/units/package-test.toml", &unit("spare", "cargo test -p spare --lib"));
    repo.commit();
    repo.write("spare/Cargo.toml", "[package]\nname='disguised'\nversion='0.1.0'\n");
    repo.write("leaf/disguise/Cargo.toml", "[package]\nname='spare'\nversion='0.1.0'\n");
    repo.write("leaf/disguise/src/lib.rs", "pub fn value() {}\n");
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers=['leaf','app','spare','leaf/disguise']\nresolver='2'\n",
    );
    let result = submit(&options);
    assert!(!result.passed && result.gate.is_none(), "{result:?}");
    assert!(result.failures[0].reason.contains("row spare allows foreign"), "{result:?}");
}

#[test]
fn unresolved_unit_package_refuses_by_row_even_with_override() {
    let (repo, mut options, _) = setup();
    trust_units(&repo);
    repo.write("loop/tables/units/package-test.toml", &unit("absent", "true"));
    repo.commit();
    options.owner_override = Some("An override cannot resolve a package.".into());
    let result = submit(&options);
    assert!(result.gate.is_none(), "{result:?}");
    assert!(
        result.failures[0].reason.contains("package-test.toml")
            && result.failures[0].reason.contains("absent"),
        "{result:?}"
    );
}

#[test]
fn whitespace_between_rows_requires_an_owner() {
    let owners = Owners::parse("[[owner]]\npath='p'\nowner='piece'\n[[owner]]\npath='pieces.toml'\nowner='table'\n[[shared]]\nfile='pieces.toml'\narray='piece'\nkey='path'\n").unwrap();
    let a = "[[piece]]\npath='p/a'\nceiling=2\n";
    let b = "[[piece]]\npath='p/b'\nceiling=2\n";
    let rows = owners.authorize(
        "pieces.toml",
        [Ok(format!("{a}{b}")), Ok(format!("{a}\n{b}"))],
        Some(&owners),
        || unreachable!(),
        |_, _| None,
    );
    assert!(!rows.is_empty(), "whitespace must not authorize an empty row set");
    assert!(rows[0].as_ref().unwrap().0.contains("owners.toml row p allows piece"), "{rows:?}");
}

#[test]
fn a_record_directory_becoming_unwritable_respects_the_ref_boundary() {
    use std::os::unix::fs::PermissionsExt;
    for during_ref_update in [false, true] {
        let (repo, options, before) = setup();
        for package in ["leaf", "app", "spare"] {
            repo.write(
                &format!("loop/tables/units/{package}.toml"),
                &unit(package, &format!("cargo test -p {package}")),
            );
        }
        repo.commit();
        let records = options.cache.join("qualifications");
        fs::create_dir(&records).unwrap();
        if during_ref_update {
            let hook = repo.directory.path().join(".git/hooks/reference-transaction");
            fs::write(&hook, format!("#!/bin/sh\nchmod a-w '{}'\n", records.display())).unwrap();
            fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let result = submit_with(&options, |o, submitted| {
            let run = crate::gate::integrated_gate(o, submitted, false, None, false);
            assert!(run.verdict.passed, "{run:?}");
            if !during_ref_update {
                fs::set_permissions(&records, fs::Permissions::from_mode(0o555)).unwrap();
            }
            run
        });
        fs::set_permissions(&records, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(result.passed, during_ref_update, "{result:?}");
        if during_ref_update {
            assert!(result.failures.is_empty(), "{result:?}");
            let record: serde_json::Value =
                serde_json::from_slice(&fs::read(result.qualification.unwrap()).unwrap()).unwrap();
            assert!(record["wall_ms"].is_u64(), "{record}");
        } else {
            assert!(!result.failures.is_empty() && result.landed.is_none(), "{result:?}");
            assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), before);
            assert_eq!(fs::read_dir(&records).unwrap().count(), 0);
        }
    }
}

#[test]
fn package_free_unit_uses_its_first_input_owner() {
    let (repo, options, _) = setup();
    trust_units(&repo);
    let path = "loop/tables/units/global.toml";
    repo.write(path, "check = 'true # edited'\ngate = false\npaths = ['leaf', 'loop']\n");
    repo.commit();
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert!(
        result
            .authorized_rows
            .iter()
            .any(|row| row.contains("global.toml: owners.toml row leaf allows fixture")),
        "{result:?}"
    );

    repo.command(&["git", "reset", "--hard", "main"]);
    repo.write(
        path,
        "check = 'true # table owner edits'\ngate = false\npaths = ['leaf', 'loop']\n",
    );
    repo.commit();
    let mut options = options;
    options.owner = "table".into();
    let refused = submit_with(&options, |_, _| panic!("unowned unit reached the gate"));
    assert!(
        refused.failures[0].reason.contains("global.toml: owners.toml row leaf allows fixture"),
        "{refused:?}"
    );
}

#[test]
fn a_unit_moved_on_main_uses_its_integrated_package_owner() {
    let (repo, options, _) = setup();
    let owners = fs::read_to_string(repo.directory.path().join("owners.toml")).unwrap();
    repo.write(
        "owners.toml",
        &owners.replace(
            "path = \"spare\"\nowner = \"fixture\"",
            "path = \"spare\"\nowner = \"foreign\"",
        ),
    );
    let file = "loop/tables/units/movable.toml";
    let original =
        "check = 'true'\ngate = false\npaths = ['leaf']\nreason = 'fixture'\npackage = 'leaf'\n";
    repo.write(file, original);
    trust_units(&repo);
    let base = git(repo.directory.path(), &["rev-parse", "main"]).unwrap();
    repo.write(file, &original.replace("package = 'leaf'", "package = 'spare'"));
    repo.commit();
    let main = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &main]);
    repo.command(&["git", "reset", "--hard", &base]);
    repo.write(file, &original.replace("check = 'true'", "check = 'true # edited'"));
    repo.commit();
    let result = submit_with(&options, |_, _| panic!("the former owner reached the gate"));
    assert!(
        result.failures[0].reason.contains("movable.toml: owners.toml row spare allows foreign"),
        "{result:?}"
    );
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), main);
}
